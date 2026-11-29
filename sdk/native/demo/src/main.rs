use olayer_core::geodesy::LatLon;
use olayer_core::projections::{
    LambertConformalConic, Projection, ProjectionError, Stereographic, WebMercator,
};
use olayer_map_core::{
    BoundingBox, CoordinateReferenceSystem, Crs84LonLatBounds, ImageFormat, MapImage, UrlParts,
};
use olayer_native::map_provider::{
    ogc::{NativeOgcClient, OgcTransport, UreqTransport},
    sources::WmsMapSource,
    wcs1_terrain::NoaaEtopoBedGeoidSource,
    NativeMapDataError,
};
use olayer_native::wgpu_cpu_vertex_pipeline::{screen_size_in_points, ProjectionViewport};
use olayer_native::wgpu_gpu_pipeline::{
    wms::{WgpuWmsImage, WmsMeshOptions},
    TerrainStyle,
};
use olayer_native::{
    project_lla_to_screen, MapDataSource, NativeController, NativeLayerManager, NativeMapDataStack,
    RasterTileUpload, WgpuCpuVertexPipeline, WgpuGpuPipeline,
};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::num::{NonZeroU32, NonZeroUsize};
use std::path::Path;
use std::sync::Arc;
use winit::{
    event::{ElementState, Event, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::EventLoop,
    window::WindowBuilder,
};

mod sim;
mod tiles;
mod ui;

use sim::SimulatedTarget;

const MAP_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MAX_DEMO_GEOTIFF_BYTES: usize = 64 * 1024 * 1024;
const MAX_OFFLINE_NOAA_TIFF_BYTES: usize = 1024 * 1024;
const NOAA_BED_WCS_URL: &str = "https://www.ngdc.noaa.gov/thredds/wcs/global/ETOPO2022/15s/15s_bed_elev_netcdf/ETOPO_2022_v1_15s_N60W030_bed.nc";
const NOAA_GEOID_WCS_URL: &str = "https://www.ngdc.noaa.gov/thredds/wcs/global/ETOPO2022/15s/15s_geoid_netcdf/ETOPO_2022_v1_15s_N60W030_geoid.nc";
const NOAA_BED_DERIVED_SHA256: &str =
    "557ee464e781d3e46ee30db6bfef6fd65cd50060cf86f0d383265c7401808ea6";
const NOAA_GEOID_DERIVED_SHA256: &str =
    "e4f9a154efc3b8dddbe2c2e39a1f0400f73cb0b37101c5e0c31a16dbad4b36b5";
const DEFAULT_WMTS_URL: &str = "http://localhost:8080/geoserver/gwc/service/wmts";
const DEFAULT_WMTS_LAYER: &str = "olayer:world_map";

fn configured_wmts_value(value: Option<String>, default: &str) -> String {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn configured_wmts_fixed_zoom(value: Option<std::ffi::OsString>) -> std::io::Result<Option<u32>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let zoom = raw
        .to_str()
        .and_then(|text| text.parse::<u32>().ok())
        .filter(|zoom| *zoom <= 18)
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "OLAYER_WMTS_FIXED_ZOOM must be an integer in 0..=18",
            )
        })?;
    Ok(Some(zoom))
}

fn configured_profile_viewport_meters(
    value: Option<std::ffi::OsString>,
) -> std::io::Result<Option<f64>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let meters = raw
        .to_str()
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|meters| meters.is_finite() && (5_000.0..=1_000_000.0).contains(meters))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "OLAYER_PROFILE_VIEWPORT_METERS must be finite and within 5000..=1000000",
            )
        })?;
    Ok(Some(meters))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileWorkload {
    Unspecified,
    Pan,
    Zoom,
    Resize,
}

impl ProfileWorkload {
    fn label(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Pan => "pan",
            Self::Zoom => "zoom",
            Self::Resize => "resize",
        }
    }
}

fn configured_profile_workload(
    value: Option<std::ffi::OsString>,
) -> std::io::Result<ProfileWorkload> {
    match value.as_deref().and_then(std::ffi::OsStr::to_str) {
        None if value.is_none() => Ok(ProfileWorkload::Unspecified),
        Some("pan") => Ok(ProfileWorkload::Pan),
        Some("zoom") => Ok(ProfileWorkload::Zoom),
        Some("resize") => Ok(ProfileWorkload::Resize),
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "OLAYER_PROFILE_WORKLOAD must be pan, zoom or resize",
        )),
    }
}

fn has_wmts_overrides(url: Option<&str>, layer: Option<&str>) -> bool {
    matches!(
        (url, layer),
        (Some(url), Some(layer)) if !url.trim().is_empty() && !layer.trim().is_empty()
    )
}

fn configured_projection_name(value: Option<String>) -> std::io::Result<String> {
    let projection_name = configured_wmts_value(value, "Stereographic");
    match projection_name.as_str() {
        "Stereographic" | "LCC" | "Mercator" | "2.5D" | "3D" => Ok(projection_name),
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "OLAYER_VIEW_MODE must be Stereographic, LCC, Mercator, 2.5D, or 3D",
        )),
    }
}

fn apply_view_attitude(controller: &mut NativeController, mode: &str) {
    // Match the browser controller's default 2.5D oblique camera. Without a
    // pitch the native perspective map looks top-down, like a flat 2D map.
    match mode {
        "2.5D" => {
            controller.camera.pitch = 35.0_f64.to_radians();
            controller.camera.roll = 0.0;
        }
        "3D" => {}
        _ => {
            controller.camera.pitch = 0.0;
            controller.camera.roll = 0.0;
        }
    }
}

fn configured_noaa_wcs1(value: Option<std::ffi::OsString>) -> std::io::Result<bool> {
    match value {
        None => Ok(false),
        Some(value) if value.to_str() == Some("1") => Ok(true),
        Some(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "OLAYER_TERRAIN_NOAA_WCS1 must be 1 when set",
        )),
    }
}

fn configured_noaa_wms_alpha(value: Option<std::ffi::OsString>) -> std::io::Result<u8> {
    let Some(value) = value else {
        return Ok(128);
    };
    let value = value.into_string().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "OLAYER_NOAA_WMS_OPACITY must be valid Unicode and a number from 0 to 1",
        )
    })?;
    let opacity: f64 = value.parse().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "OLAYER_NOAA_WMS_OPACITY must be a number from 0 to 1",
        )
    })?;
    if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "OLAYER_NOAA_WMS_OPACITY must be a number from 0 to 1",
        ));
    }
    Ok((opacity * 255.0).round() as u8)
}

fn configured_noaa_wms(value: Option<std::ffi::OsString>) -> std::io::Result<bool> {
    match value {
        None => Ok(false),
        Some(value) if value.to_str() == Some("1") => Ok(true),
        Some(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "OLAYER_TERRAIN_NOAA_WMS must be 1 when set",
        )),
    }
}

fn configured_noaa_wms_fixture(value: Option<std::ffi::OsString>) -> std::io::Result<bool> {
    match value {
        None => Ok(false),
        Some(value) if value.to_str() == Some("1") => Ok(true),
        Some(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "OLAYER_NOAA_WMS_FIXTURE must be 1 when set",
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixtureView {
    Combined,
    TerrainOnly,
    WmsOnly,
}

fn configured_fixture_view(
    value: Option<std::ffi::OsString>,
) -> std::io::Result<Option<FixtureView>> {
    let view = match value.as_deref().and_then(std::ffi::OsStr::to_str) {
        None if value.is_none() => return Ok(None),
        Some("combined") => FixtureView::Combined,
        Some("terrain") => FixtureView::TerrainOnly,
        Some("wms") => FixtureView::WmsOnly,
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "OLAYER_NOAA_FIXTURE_VIEW must be combined, terrain or wms",
            ));
        }
    };
    Ok(Some(view))
}

fn apply_fixture_view(layers: &mut NativeLayerManager, view: FixtureView) {
    layers.show_terrain_mesh = view != FixtureView::WmsOnly;
    layers.show_terrain = view != FixtureView::TerrainOnly;
}

fn high_contrast_wms_image(bounds: BoundingBox) -> MapImage {
    const SIDE: usize = 256;
    let mut pixels = vec![0_u8; SIDE * SIDE * 4];
    for (index, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        let (x, y) = (index % SIDE, index / SIDE);
        let rgba = if (112..144).contains(&x) && (112..144).contains(&y) {
            [0, 0, 0, 0]
        } else {
            match (x < SIDE / 2, y < SIDE / 2) {
                (true, true) => [255, 0, 0, 255],
                (false, true) => [0, 255, 0, 255],
                (true, false) => [0, 0, 255, 255],
                (false, false) => [255, 255, 0, 255],
            }
        };
        pixel.copy_from_slice(&rgba);
    }
    MapImage {
        pixels: pixels.into_boxed_slice(),
        width: NonZeroU32::new(256).expect("fixed fixture side is nonzero"),
        height: NonZeroU32::new(256).expect("fixed fixture side is nonzero"),
        format: ImageFormat::Png,
        crs: bounds.crs,
        bounds,
    }
}

fn terrain_elevation_range(noaa_wcs1: bool) -> (f32, f32) {
    if noaa_wcs1 {
        // The selected ETOPO bed subset is deep Atlantic bathymetry, not land relief.
        (-3600.0, -3000.0)
    } else {
        (0.0, 2500.0)
    }
}

fn focus_camera_on_terrain(controller: &mut NativeController) {
    if let Ok(height) = controller.terrain.get_elevation(
        controller.camera.center.lat.to_degrees(),
        controller.camera.center.lon.to_degrees(),
    ) {
        // Retain the last valid focal plane outside the local NOAA tile;
        // snapping to sea level on a single unknown sample jumps the camera.
        controller.camera.center.height = height;
    }
}

fn install_noaa_pair<T: OgcTransport>(
    controller: &mut NativeController,
    transport: T,
    max_bytes: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let limit = NonZeroUsize::new(max_bytes).ok_or("NOAA response byte limit must be nonzero")?;
    let source = NoaaEtopoBedGeoidSource::new(
        NativeOgcClient::new(transport, limit),
        Crs84LonLatBounds::new(-25.0, 50.0, -24.9, 50.1)?,
        16,
        16,
    )?;
    source.install(&controller.terrain, "noaa-etopo")?;
    focus_camera_on_terrain(controller);
    Ok(())
}

fn hud_scroll_max_height(screen_height_points: f32) -> f32 {
    if screen_height_points.is_finite() {
        (screen_height_points - 72.0).max(1.0)
    } else {
        0.0
    }
}

fn read_bounded(reader: impl Read, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let sentinel_limit = u64::try_from(max_bytes)
        .ok()
        .and_then(|max_bytes| max_bytes.checked_add(1))
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid byte limit")
        })?;
    let mut bytes = Vec::new();
    reader.take(sentinel_limit).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "GeoTIFF exceeds the native demo byte limit",
        ));
    }
    Ok(bytes)
}

fn verify_noaa_tiff_hash(bytes: &[u8], expected: &str) -> std::io::Result<()> {
    if format!("{:x}", Sha256::digest(bytes)) != expected {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "offline NOAA derivative checksum differs from the reviewed source pair",
        ));
    }
    Ok(())
}

struct OfflineNoaaTransport {
    bed: Box<[u8]>,
    geoid: Box<[u8]>,
}

impl OfflineNoaaTransport {
    fn from_directory(directory: &Path) -> std::io::Result<Self> {
        let read_product = |name: &str, expected: &str| -> std::io::Result<Box<[u8]>> {
            let bytes = read_bounded(
                std::fs::File::open(directory.join(name))?,
                MAX_OFFLINE_NOAA_TIFF_BYTES,
            )?;
            verify_noaa_tiff_hash(&bytes, expected)?;
            Ok(bytes.into_boxed_slice())
        };
        Ok(Self {
            bed: read_product(
                "etopo-N60W030-bed-source-derived.tif",
                NOAA_BED_DERIVED_SHA256,
            )?,
            geoid: read_product(
                "etopo-N60W030-geoid-source-derived.tif",
                NOAA_GEOID_DERIVED_SHA256,
            )?,
        })
    }
}

impl OgcTransport for OfflineNoaaTransport {
    fn get(&self, url: &str) -> Result<Vec<u8>, NativeMapDataError> {
        self.get_bounded(url, MAX_OFFLINE_NOAA_TIFF_BYTES)
    }

    fn get_bounded(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>, NativeMapDataError> {
        let product = if url.starts_with(NOAA_BED_WCS_URL) {
            &self.bed
        } else if url.starts_with(NOAA_GEOID_WCS_URL) {
            &self.geoid
        } else {
            return Err(NativeMapDataError::OgcTransport(
                "offline NOAA transport received an unexpected source URL".into(),
            ));
        };
        if product.len() > max_bytes {
            return Err(NativeMapDataError::ResponseTooLarge { max_bytes });
        }
        Ok(product.to_vec())
    }
}

fn request_visible_tiles(
    visible_keys: &std::collections::HashSet<String>,
    mut request: impl FnMut(u32, u32, u32),
) {
    for key in visible_keys {
        let mut parts = key.split('/');
        if let (Some(z), Some(x), Some(y), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        {
            if let (Ok(z), Ok(x), Ok(y)) = (z.parse(), x.parse(), y.parse()) {
                request(x, y, z);
            }
        }
    }
}

fn remaining_frame_delay(
    frame_budget: std::time::Duration,
    elapsed: std::time::Duration,
) -> std::time::Duration {
    frame_budget.saturating_sub(elapsed)
}

fn target_frame_budget(target_fps: u32, active: bool) -> std::time::Duration {
    if target_fps == 0 {
        return std::time::Duration::ZERO;
    }
    let period = std::time::Duration::from_secs_f64(1.0 / f64::from(target_fps));
    // Windows timer wakeups often overshoot sub-20ms sleeps. Lead the active
    // 60Hz deadline by 2ms to counter measured scheduler jitter.
    if cfg!(windows) && active {
        period.saturating_sub(std::time::Duration::from_millis(2))
    } else {
        period
    }
}

fn frame_percentiles(
    samples: &mut [std::time::Duration],
) -> (std::time::Duration, std::time::Duration) {
    samples.sort_unstable();
    let count = samples.len();
    (
        samples[(count - 1) / 2],
        samples[(count * 95).div_ceil(100) - 1],
    )
}

fn perf_resize_slot(size: (u32, u32)) -> Option<usize> {
    match size {
        (1000, 650) => Some(0),
        (1100, 700) => Some(1),
        (1280, 720) => Some(2),
        _ => None,
    }
}

const MAX_PENDING_RESIZE_EVENTS: usize = 128;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingResize {
    width: u32,
    height: u32,
    started: std::time::Instant,
}

fn drain_presented_resize_events(
    pending: &mut std::collections::VecDeque<PendingResize>,
    presented_size: (u32, u32),
    completed: &mut Vec<PendingResize>,
) {
    completed.clear();
    let queued = pending.len();
    for _ in 0..queued {
        let Some(resize) = pending.pop_front() else {
            break;
        };
        if (resize.width, resize.height) == presented_size {
            completed.push(resize);
        } else {
            pending.push_back(resize);
        }
    }
}

fn enqueue_resize_event(
    pending: &mut std::collections::VecDeque<PendingResize>,
    dropped_by_size: &mut [u64; 3],
    resize: PendingResize,
) -> Option<PendingResize> {
    let dropped = if pending.len() == MAX_PENDING_RESIZE_EVENTS {
        pending.pop_front()
    } else {
        None
    };
    if let Some(event) = dropped {
        if let Some(slot) = perf_resize_slot((event.width, event.height)) {
            dropped_by_size[slot] = dropped_by_size[slot].saturating_add(1);
        }
    }
    pending.push_back(resize);
    dropped
}

struct PresentIntervalCollector {
    samples: Vec<std::time::Duration>,
    last_present: Option<std::time::Instant>,
    previous_active: Option<bool>,
    previous_size: Option<(u32, u32)>,
    window_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PresentIntervalReport {
    window_id: u64,
    active: bool,
    size: (u32, u32),
    p50: std::time::Duration,
    p95: std::time::Duration,
}

impl PresentIntervalCollector {
    fn new() -> Self {
        Self {
            samples: Vec::with_capacity(120),
            last_present: None,
            previous_active: None,
            previous_size: None,
            window_id: 0,
        }
    }

    fn observe(
        &mut self,
        now: std::time::Instant,
        active: bool,
        size: (u32, u32),
    ) -> Option<PresentIntervalReport> {
        if self.previous_active != Some(active) || self.previous_size != Some(size) {
            self.samples.clear();
            self.last_present = None;
            self.previous_active = Some(active);
            self.previous_size = Some(size);
        }
        if let Some(previous) = self.last_present {
            self.samples.push(now.duration_since(previous));
        }
        self.last_present = Some(now);
        if self.samples.len() < 120 {
            return None;
        }

        let (p50, p95) = frame_percentiles(&mut self.samples);
        self.window_id = self.window_id.saturating_add(1);
        self.samples.clear();
        Some(PresentIntervalReport {
            window_id: self.window_id,
            active,
            size,
            p50,
            p95,
        })
    }
}

fn create_map_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    // A view retains its texture; clamp the initial allocation for zero-sized windows.
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("Map Depth Texture"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MAP_DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn projection_for_selection(
    name: &str,
    center: LatLon,
) -> Result<Option<Box<dyn Projection + Send + Sync>>, ProjectionError> {
    let ellipsoid = olayer_core::geodesy::ellipsoid::Ellipsoid::wgs84();
    match name {
        "Stereographic" => Ok(Some(Box::new(Stereographic::new(
            center.lat, center.lon, ellipsoid,
        )?))),
        "LCC" => Ok(Some(Box::new(LambertConformalConic::new(
            -20.0f64.to_radians(),
            -25.0f64.to_radians(),
            center.lat,
            center.lon,
            ellipsoid,
        )?))),
        "Mercator" | "2.5D" => Ok(Some(Box::new(WebMercator::new(ellipsoid)?))),
        "3D" => Ok(None),
        _ => Ok(None),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::init();
    let event_loop = EventLoop::new()?;
    let window = Arc::new(
        WindowBuilder::new()
            .with_title("Olayer GIS ATC - Desktop Demo")
            .with_inner_size(winit::dpi::PhysicalSize::new(1280, 720))
            .build(&event_loop)?,
    );

    // Setup wgpu - prefer DX12 on Windows to bypass Vulkan overlay hook issues, all backends on non-Windows
    let backends = if cfg!(target_os = "windows") {
        wgpu::Backends::DX12
    } else {
        wgpu::Backends::all()
    };
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        ..Default::default()
    });
    let surface = instance.create_surface(window.clone())?;
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        force_fallback_adapter: false,
    }))
    .ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no compatible WGPU adapter found",
        )
    })?;
    log::info!("Native WGPU adapter: {:?}", adapter.get_info());

    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: None,
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
        },
        None,
    ))?;

    let size = window.inner_size();
    let mut config = surface
        .get_default_config(&adapter, size.width, size.height)
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "surface does not support the initial window size",
            )
        })?;
    if size.width > 0 && size.height > 0 {
        surface.configure(&device, &config);
    }
    let mut map_depth_view = create_map_depth_view(&device, config.width, config.height);

    // Setup egui
    let egui_ctx = egui::Context::default();
    let mut egui_state = egui_winit::State::new(
        egui_ctx.clone(),
        egui_ctx.viewport_id(),
        &window,
        None,
        None,
    );
    let mut egui_renderer = egui_wgpu::Renderer::new(&device, config.format, None, 1);

    // Initialize Native SDK Components
    let noaa_wcs1 = configured_noaa_wcs1(std::env::var_os("OLAYER_TERRAIN_NOAA_WCS1"))?;
    let noaa_offline_dir = std::env::var_os("OLAYER_NOAA_OFFLINE_DIR");
    if noaa_offline_dir.is_some() && !noaa_wcs1 {
        return Err("OLAYER_NOAA_OFFLINE_DIR requires OLAYER_TERRAIN_NOAA_WCS1=1".into());
    }
    let noaa_wms_enabled = configured_noaa_wms(std::env::var_os("OLAYER_TERRAIN_NOAA_WMS"))?;
    let noaa_wms_alpha = configured_noaa_wms_alpha(std::env::var_os("OLAYER_NOAA_WMS_OPACITY"))?;
    let noaa_wms_fixture =
        configured_noaa_wms_fixture(std::env::var_os("OLAYER_NOAA_WMS_FIXTURE"))?;
    let fixture_view = configured_fixture_view(std::env::var_os("OLAYER_NOAA_FIXTURE_VIEW"))?;
    let profile_viewport_meters =
        configured_profile_viewport_meters(std::env::var_os("OLAYER_PROFILE_VIEWPORT_METERS"))?;
    if noaa_wms_enabled && !noaa_wcs1 {
        return Err("OLAYER_TERRAIN_NOAA_WMS requires OLAYER_TERRAIN_NOAA_WCS1=1".into());
    }
    if noaa_wms_fixture && (!noaa_wms_enabled || noaa_offline_dir.is_none()) {
        return Err("OLAYER_NOAA_WMS_FIXTURE=1 requires the NOAA WMS toggle and a verified OLAYER_NOAA_OFFLINE_DIR".into());
    }
    if fixture_view.is_some() && !noaa_wms_fixture {
        return Err("OLAYER_NOAA_FIXTURE_VIEW requires OLAYER_NOAA_WMS_FIXTURE=1".into());
    }
    if noaa_wcs1 && std::env::var_os("OLAYER_TERRAIN_GEOTIFF").is_some() {
        return Err(
            "OLAYER_TERRAIN_NOAA_WCS1 and OLAYER_TERRAIN_GEOTIFF are mutually exclusive".into(),
        );
    }
    let (sp_lat, sp_lon) = if noaa_wcs1 {
        (50.05f64.to_radians(), -24.95f64.to_radians())
    } else {
        (-23.62f64.to_radians(), -46.65f64.to_radians())
    };
    let mut controller = NativeController::new(sp_lat, sp_lon)?;
    controller.camera.aspect_ratio = f64::from(size.width) / f64::from(size.height);
    controller.camera.viewport_base_meters =
        profile_viewport_meters.unwrap_or(if noaa_wms_enabled {
            50_000.0
        } else {
            1_000_000.0
        });

    let mut layer_manager = NativeLayerManager::new();
    if let Some(view) = fixture_view {
        apply_fixture_view(&mut layer_manager, view);
        log::info!("High-contrast WMS fixture view: {view:?}");
    }
    let mut map_data_stack = NativeMapDataStack::new();
    let mut gpu_pipeline =
        WgpuGpuPipeline::with_depth(&device, config.format, Some(MAP_DEPTH_FORMAT));
    let cpu_pipeline = WgpuCpuVertexPipeline::new();

    if noaa_wcs1 {
        if let Some(directory) = noaa_offline_dir {
            let transport = OfflineNoaaTransport::from_directory(Path::new(&directory))?;
            install_noaa_pair(&mut controller, transport, MAX_OFFLINE_NOAA_TIFF_BYTES)?;
            log::info!("Loaded pinned NOAA source-derived bed/geoid TIFFs, not WCS responses");
        } else {
            let agent = ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(30))
                .redirects(0)
                .build();
            install_noaa_pair(
                &mut controller,
                UreqTransport::new(agent),
                MAX_DEMO_GEOTIFF_BYTES,
            )?;
        }
    } else if let Some(path) = std::env::var_os("OLAYER_TERRAIN_GEOTIFF") {
        let file = std::fs::File::open(path)?;
        let bytes = read_bounded(file, MAX_DEMO_GEOTIFF_BYTES)?;
        controller.terrain.clear_all();
        controller
            .terrain
            .load_geotiff_tile(&bytes)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    } else {
        // Load mock DTED Level 0 tiles for São Paulo TMA area using MapDataStack.
        for lat in -25i32..=-22i32 {
            for lon in -48i32..=-45i32 {
                let lat_str = format!("{:02}0000{}", lat.abs(), if lat < 0 { "S" } else { "N" });
                let lon_str = format!("{:03}0000{}", lon.abs(), if lon < 0 { "W" } else { "E" });

                // Build mock DTED Level 0 binary tile
                let col_size = 11 + 100 * 2;
                let total_size = 3428 + 100 * col_size;
                let mut data = vec![32u8; total_size];
                data[0..4].copy_from_slice(b"UHL1");
                data[4..12].copy_from_slice(format!("{: <8}", lon_str).as_bytes());
                data[12..20].copy_from_slice(format!("{: <8}", lat_str).as_bytes());
                data[20..24].copy_from_slice(b"0300");
                data[24..28].copy_from_slice(b"0300");
                data[47..51].copy_from_slice(b"0100");
                data[51..55].copy_from_slice(b"0100");

                let mut offset = 3428;
                for c in 0..100 {
                    data[offset] = 0xAA;
                    let val_offset = offset + 7;
                    for r in 0..100 {
                        let lat_fraction = r as f64 / 100.0;
                        let lon_fraction = c as f64 / 100.0;
                        let elevation = (500.0
                            + 400.0
                                * (lat_fraction * std::f64::consts::PI * 4.0).sin()
                                * (lon_fraction * std::f64::consts::PI * 4.0).cos())
                            as i16;
                        let be = elevation.to_be_bytes();
                        let idx = val_offset + r * 2;
                        data[idx] = be[0];
                        data[idx + 1] = be[1];
                    }
                    let checksum_end = offset + 7 + 100 * 2;
                    let checksum = data[offset..checksum_end]
                        .iter()
                        .fold(0u32, |sum, byte| sum.wrapping_add(u32::from(*byte)));
                    data[checksum_end..checksum_end + 4].copy_from_slice(&checksum.to_be_bytes());
                    offset += col_size;
                }

                map_data_stack
                    .load_dted_buffer(&data, &mut controller.terrain)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
            }
        }
    }

    // App state
    let mut simulated_targets: Vec<SimulatedTarget> = Vec::new();
    let mut selected_target_id: Option<Arc<str>> = None;
    let mut projection_name = configured_projection_name(std::env::var("OLAYER_VIEW_MODE").ok())?;
    if projection_name == "3D" {
        controller.view_mode = "3D".to_owned();
        if noaa_wcs1 {
            // The pinned NOAA demo contains only a small local footprint. The
            // default camera zoom (1×) frames the whole globe, making that
            // terrain patch effectively invisible in the initial 3D view.
            controller.camera.zoom = 1000.0;
        }
    } else if projection_name != "Stereographic" {
        let projection = projection_for_selection(&projection_name, controller.camera.center)?
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("could not initialize projection {projection_name}"),
                )
            })?;
        controller.projection = projection;
        controller.view_mode = if projection_name == "2.5D" {
            "2.5D".to_owned()
        } else {
            "2D".to_owned()
        };
        apply_view_attitude(&mut controller, &projection_name);
    }
    log::info!(
        "Native view={} pitch_deg={:.1} WMS alpha cap={} viewport_base_meters={}",
        controller.view_mode,
        controller.camera.pitch.to_degrees(),
        noaa_wms_alpha,
        controller.camera.viewport_base_meters
    );

    let mut noaa_wms_gpu = if noaa_wms_enabled {
        let crs = CoordinateReferenceSystem::epsg(4326)?;
        let bounds = BoundingBox::new(-25.0, 49.99583333333334, -24.9, 50.10416666666667, crs)?;
        let mut image = if noaa_wms_fixture {
            log::info!("Using in-memory high-contrast WMS fixture (not NOAA imagery)");
            high_contrast_wms_image(bounds)
        } else {
            let agent = ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(30))
                .redirects(0)
                .build();
            let client = NativeOgcClient::new(
                UreqTransport::new(agent),
                NonZeroUsize::new(16 * 1024 * 1024).expect("nonzero fixed WMS limit"),
            );
            WmsMapSource::new(
            client,
            UrlParts::new(
                "https://gis.ngdc.noaa.gov/arcgis/services/DEM_mosaics/DEM_all/ImageServer/WMSServer",
                "",
            ),
            "DEM_all:ColorHillshade",
            crs,
            bounds,
            NonZeroU32::new(256).expect("nonzero fixed WMS width"),
            NonZeroU32::new(256).expect("nonzero fixed WMS height"),
        )
            .fetch()?
        };
        for rgba in image.pixels.as_chunks_mut::<4>().0 {
            rgba[3] = rgba[3].min(noaa_wms_alpha);
        }
        Some(WgpuWmsImage::new_with_surface_offset(
            &device,
            &queue,
            &gpu_pipeline,
            &image,
            &controller,
            WmsMeshOptions {
                subdivisions: 32,
                drape_terrain: true,
            },
            25.0,
        )?)
    } else {
        None
    };
    let mut noaa_wms_mesh_key = (
        controller.view_mode.clone(),
        projection_name.clone(),
        controller.camera.center.lat.to_bits(),
        controller.camera.center.lon.to_bits(),
        controller.camera.zoom.to_bits(),
        controller.camera.rotation.to_bits(),
        controller.camera.pitch.to_bits(),
        controller.camera.roll.to_bits(),
    );

    // GeoServer Integration State
    let wmts_url_override = std::env::var("OLAYER_WMTS_URL").ok();
    let wmts_layer_override = std::env::var("OLAYER_WMTS_LAYER").ok();
    let auto_connect_wmts =
        has_wmts_overrides(wmts_url_override.as_deref(), wmts_layer_override.as_deref());
    let mut geoserver_url = configured_wmts_value(wmts_url_override, DEFAULT_WMTS_URL);
    let mut geoserver_layer = configured_wmts_value(wmts_layer_override, DEFAULT_WMTS_LAYER);
    let mut geoserver_source = if auto_connect_wmts {
        let source =
            controller.create_geoserver_source("geoserver", &geoserver_url, &geoserver_layer);
        map_data_stack.register_source(Box::new(source.clone()))?;
        Some(source)
    } else {
        None
    };
    let fixed_zoom = configured_wmts_fixed_zoom(std::env::var_os("OLAYER_WMTS_FIXED_ZOOM"))?;
    let mut tile_zoom: u32 = fixed_zoom.unwrap_or(10);
    let mut auto_zoom = fixed_zoom.is_none();
    let mut auto_fetch_tiles = auto_connect_wmts;
    let mut terrain_exaggeration = 1.0f32;
    let mut terrain_render_mode = 0u32;
    let mut terrain_azimuth = 315.0f32;
    let mut terrain_taws_altitude = 1200.0f32;
    let mut terrain_contour_interval = 0.0f32;
    let mut egui_tile_textures: std::collections::HashMap<String, egui::TextureHandle> =
        std::collections::HashMap::new();

    // Mouse drag state
    let mut is_dragging = false;
    let mut last_mouse_pos = egui::Pos2::ZERO;
    let mut is_right_click_or_shift = false;

    // Initial grid rebuild
    gpu_pipeline.rebuild_grid_buffers(&controller, &device, &queue);
    gpu_pipeline.rebuild_terrain_buffers(&controller, &device, &queue, terrain_exaggeration);

    // Dynamic radar update ticker
    let start_time = std::time::Instant::now();
    let mut last_radar_update = std::time::Instant::now();
    let mut frame_count = 0;
    let mut last_fps_calculation = std::time::Instant::now();
    let mut calculated_fps = 0.0;
    // Opt-in, bounded CPU-side present interval telemetry. This measures
    // application pacing (including deliberate idle throttling), not GPU work.
    // Collecting 120 samples supports the 5B-P per-run minimum without retaining
    // unbounded timing history.
    let profile_frames =
        std::env::var_os("OLAYER_PROFILE_FRAMES").as_deref() == Some(std::ffi::OsStr::new("1"));
    let profile_workload =
        configured_profile_workload(std::env::var_os("OLAYER_PROFILE_WORKLOAD"))?;
    let mut present_intervals = PresentIntervalCollector::new();
    let mut pending_resizes = std::collections::VecDeque::with_capacity(16);
    let mut presented_resizes = Vec::with_capacity(16);
    let mut resize_latency_samples: [Vec<std::time::Duration>; 3] =
        std::array::from_fn(|_| Vec::with_capacity(10));
    let mut resize_observation_counts = [0_u64; 3];
    let mut dropped_resize_events = [0_u64; 3];
    let mut completed_resize_batches = [0_u64; 3];
    let mut has_presented_initial_frame = false;
    if profile_frames {
        log::info!(
            "Native performance run pid={} workload={}",
            std::process::id(),
            profile_workload.label()
        );
    }

    // Hook loop
    event_loop.run(move |event, window_target| {
        match event {
            Event::AboutToWait => {
                window.request_redraw();
            }
            Event::LoopExiting => {
                if profile_frames && profile_workload == ProfileWorkload::Resize {
                    for (slot, size) in [(0, (1000, 650)), (1, (1100, 700)), (2, (1280, 720))] {
                        let samples = &mut resize_latency_samples[slot];
                        if dropped_resize_events[slot] > 0 {
                            log::warn!(
                                "Native resize run incomplete pid={} workload={} size={}x{} observations={} complete_p95_batches={} dropped_events={} trailing_samples_not_included={}",
                                std::process::id(),
                                profile_workload.label(),
                                size.0,
                                size.1,
                                resize_observation_counts[slot],
                                completed_resize_batches[slot],
                                dropped_resize_events[slot],
                                samples.len()
                            );
                        } else if completed_resize_batches[slot] > 0 {
                            log::info!(
                                "Native resize run coverage pid={} workload={} size={}x{} observations={} complete_p95_batches={} trailing_samples_not_included={}",
                                std::process::id(),
                                profile_workload.label(),
                                size.0,
                                size.1,
                                resize_observation_counts[slot],
                                completed_resize_batches[slot],
                                samples.len()
                            );
                        } else {
                            log::warn!(
                                "Native resize run incomplete pid={} workload={} size={}x{} observations={} (need at least one complete batch of 10)",
                                std::process::id(),
                                profile_workload.label(),
                                size.0,
                                size.1,
                                resize_observation_counts[slot]
                            );
                        }
                    }
                }
            }
            Event::WindowEvent { event, .. } => {
                let r = egui_state.on_window_event(&window, &event);
                if r.consumed {
                    return;
                }

                match event {
                    WindowEvent::CloseRequested => window_target.exit(),
                    WindowEvent::Resized(new_size) => {
                        if new_size.width > 0 && new_size.height > 0 {
                            let resize_started = std::time::Instant::now();
                            config.width = new_size.width;
                            config.height = new_size.height;
                            surface.configure(&device, &config);
                            map_depth_view = create_map_depth_view(&device, config.width, config.height);
                            controller.camera.aspect_ratio =
                                f64::from(new_size.width) / f64::from(new_size.height);
                            log::info!(
                                "Native resize client={}x{} surface={}x{} depth={}x{} aspect={:.4}",
                                new_size.width,
                                new_size.height,
                                config.width,
                                config.height,
                                config.width,
                                config.height,
                                controller.camera.aspect_ratio
                            );
                            gpu_pipeline.invalidate_terrain_cache();
                            if has_presented_initial_frame {
                                if let Some(dropped) = enqueue_resize_event(
                                    &mut pending_resizes,
                                    &mut dropped_resize_events,
                                    PendingResize {
                                        width: new_size.width,
                                        height: new_size.height,
                                        started: resize_started,
                                    },
                                ) {
                                    log::warn!(
                                        "Dropped pending resize measurement pid={} size={}x{} drops_for_size={}",
                                        std::process::id(),
                                        dropped.width,
                                        dropped.height,
                                        perf_resize_slot((dropped.width, dropped.height))
                                            .map(|slot| dropped_resize_events[slot])
                                            .unwrap_or(0)
                                    );
                                }
                            } else if profile_frames {
                                log::info!(
                                    "Ignoring startup surface resize {}x{} before first present",
                                    new_size.width,
                                    new_size.height
                                );
                            }
                            controller.trigger_active();
                            window.request_redraw();
                        }
                    }
                    WindowEvent::RedrawRequested => {
                        let frame_started = std::time::Instant::now();
                        let window_size = window.inner_size();
                        if window_size.width == 0 || window_size.height == 0 {
                            return;
                        }
                        let pixels_per_point = egui_ctx.pixels_per_point();
                        let Some(screen_size) = screen_size_in_points(
                            config.width,
                            config.height,
                            pixels_per_point,
                        ) else {
                            log::warn!("Skipping frame because egui returned an invalid DPI scale");
                            return;
                        };
                        // FPS meter
                        frame_count += 1;
                        let elapsed = last_fps_calculation.elapsed();
                        if elapsed.as_secs_f32() >= 0.5 {
                            calculated_fps = frame_count as f32 / elapsed.as_secs_f32();
                            frame_count = 0;
                            last_fps_calculation = std::time::Instant::now();
                        }

                        // Simulated radar updates at 1 Hz
                        if last_radar_update.elapsed().as_secs_f32() >= 1.0 {
                            let current_time = start_time.elapsed().as_secs_f64();
                            sim::update_simulated_targets(&mut simulated_targets, &mut controller, current_time, 1.0);
                            last_radar_update = std::time::Instant::now();
                        }

                        // Render Frame
                        let current_time = start_time.elapsed().as_secs_f64();
                        let interpolated_targets = controller.interpolator.interpolate_all(current_time).unwrap_or_default();

                        // Dynamically adjust tile zoom based on camera viewport width to keep the resolution appropriate
                        if auto_zoom {
                            tile_zoom = tiles::ideal_tile_zoom(&controller);
                        }

                        // Calculate visible tile keys in the viewport
                        let visible_keys = tiles::compute_visible_tile_keys(&controller, tile_zoom);

                        // Tile requests are independent of the HUD panel's visibility.
                        if auto_fetch_tiles {
                            if let Some(source) = geoserver_source.as_ref() {
                                request_visible_tiles(&visible_keys, |x, y, z| {
                                    source.load_tile(x, y, z)
                                });
                            }
                        }

                        // Sync loaded tiles from GeoServer source to GPU textures
                        if let Some(ref source) = geoserver_source {
                            let keys = source.get_cached_keys();
                            for key in keys {
                                if visible_keys.contains(&key) && !gpu_pipeline.has_raster_tile(&key) {
                                    let parts: Vec<&str> = key.split('/').collect();
                                    if parts.len() == 3 {
                                        if let (Ok(z), Ok(x), Ok(y)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>(), parts[2].parse::<u32>()) {
                                            if source.has_tile(x, y, z) {
                                                if let Some(pixels) = source.get_tile_pixels(x, y, z) {
                                                    if let Err(error) = gpu_pipeline.upload_raster_tile(RasterTileUpload {
                                                    device: &device,
                                                    queue: &queue,
                                                    key: &key,
                                                    pixels: &pixels,
                                                    x,
                                                    y,
                                                    z,
                                                    controller: &controller,
                                                    }) {
                                                        log::warn!("Skipping invalid raster tile {key}: {error:?}");
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // egui rendering context
                        let raw_input = egui_state.take_egui_input(&window);
                        egui_ctx.begin_frame(raw_input);

                        // HUD UI Panel
                        if layer_manager.show_hud {
                            egui::Window::new("🌍 Olayer Desktop SDK")
                                .default_width(340.0)
                                .resizable(false)
                                .show(&egui_ctx, |ui| {
                                    egui::ScrollArea::vertical()
                                        .max_height(hud_scroll_max_height(
                                            ui.ctx().screen_rect().height(),
                                        ))
                                        .show(ui, |ui| {
                                    ui.label("Radar Hybrid Visualization Engine (Rust + WGPU)");
                                    ui.separator();

                                    ui.horizontal(|ui| {
                                        ui.label("Projection:");
                                        let old_proj = projection_name.clone();
                                        egui::ComboBox::from_id_source("proj_select")
                                            .selected_text(&projection_name)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(&mut projection_name, "Stereographic".to_string(), "Stereographic Azimuthal (Radar)");
                                                ui.selectable_value(&mut projection_name, "LCC".to_string(), "Lambert Conformal Conic (En-Route)");
                                                ui.selectable_value(&mut projection_name, "Mercator".to_string(), "Web Mercator (Macro)");
                                                ui.selectable_value(&mut projection_name, "2.5D".to_string(), "2.5D Perspective Map");
                                                ui.selectable_value(&mut projection_name, "3D".to_string(), "3D Virtual Globe");
                                            });

                                        if projection_name != old_proj {
                                            match projection_for_selection(
                                                &projection_name,
                                                controller.camera.center,
                                            ) {
                                                Ok(Some(projection)) => {
                                                    controller.projection = projection;
                                                    controller.view_mode = if projection_name == "2.5D" {
                                                        "2.5D".to_string()
                                                    } else {
                                                        "2D".to_string()
                                                    };
                                                }
                                                Ok(None) if projection_name == "3D" => {
                                                    controller.view_mode = "3D".to_string();
                                                }
                                                Ok(None) => {}
                                                Err(error) => {
                                                    log::warn!("Failed to activate projection {projection_name}: {error}");
                                                    projection_name = old_proj;
                                                    return;
                                                }
                                            }
                                            apply_view_attitude(&mut controller, &projection_name);
                                            gpu_pipeline.invalidate_terrain_cache();
                                            gpu_pipeline.rebuild_grid_buffers(&controller, &device, &queue);
                                            gpu_pipeline.rebuild_terrain_buffers(&controller, &device, &queue, terrain_exaggeration);
                                            gpu_pipeline.rebuild_raster_tile_buffers(&device, &controller);
                                            controller.trigger_active();
                                        }
                                    });

                                    ui.separator();
                                    ui.label("Layer Toggles:");
                                    ui.checkbox(&mut layer_manager.show_grid, "Show Geodetic Grid");
                                    ui.checkbox(&mut layer_manager.show_targets, "Show Radar Targets");
                                    ui.checkbox(&mut layer_manager.show_terrain_mesh, "Render Terrain Mesh");
                                    ui.checkbox(&mut layer_manager.show_terrain, "Show Raster Map");
                                      if noaa_wms_enabled {
                                          ui.label("Terrain exaggeration fixed at 1× for NOAA WMS draping");
                                      } else if ui.add(egui::Slider::new(&mut terrain_exaggeration, 0.0..=5.0).text("Terrain exaggeration")).changed() {
                                          gpu_pipeline.rebuild_terrain_buffers(&controller, &device, &queue, terrain_exaggeration);
                                      }
                                     egui::ComboBox::from_label("Terrain visualization")
                                         .selected_text(match terrain_render_mode {
                                             1 => "Hillshade",
                                             2 => "Slope map",
                                             3 => "Hybrid hillshade",
                                             4 => "TAWS / CFIT Alert",
                                             _ => "Hypsometric tint",
                                         })
                                         .show_ui(ui, |ui| {
                                             ui.selectable_value(&mut terrain_render_mode, 0, "Hypsometric tint");
                                             ui.selectable_value(&mut terrain_render_mode, 1, "Hillshade");
                                             ui.selectable_value(&mut terrain_render_mode, 2, "Slope map");
                                             ui.selectable_value(&mut terrain_render_mode, 3, "Hybrid hillshade");
                                             ui.selectable_value(&mut terrain_render_mode, 4, "TAWS / CFIT Alert");
                                         });
                                     if terrain_render_mode == 4 {
                                         ui.add(egui::Slider::new(&mut terrain_taws_altitude, 0.0..=4000.0).text("TAWS ref alt (m)"));
                                     }
                                     ui.add(egui::Slider::new(&mut terrain_azimuth, 0.0..=360.0).text("Hillshade azimuth"));
                                     ui.add(egui::Slider::new(&mut terrain_contour_interval, 0.0..=500.0).text("Contour interval (0=off)"));

                                    ui.separator();
                                     egui::CollapsingHeader::new("🗺️ GeoServer WMTS Connection")
                                         .default_open(auto_connect_wmts)
                                         .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label("Base URL:");
                                            ui.text_edit_singleline(&mut geoserver_url);
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("Layer:");
                                            ui.text_edit_singleline(&mut geoserver_layer);
                                        });

                                        if geoserver_source.is_none() {
                                            if ui.button("⚡ Connect / Register WMTS").clicked() {
                                                let source = controller.create_geoserver_source("geoserver", &geoserver_url, &geoserver_layer);
                                                let _ = map_data_stack.register_source(Box::new(source.clone()));
                                                geoserver_source = Some(source);
                                            }
                                        } else {
                                            ui.colored_label(egui::Color32::from_rgb(0, 230, 118), "✓ Registered in MapDataStack");

                                            ui.separator();

                                            // Tile settings
                                            ui.horizontal(|ui| {
                                                ui.checkbox(&mut auto_zoom, "Auto Zoom");
                                                if !auto_zoom {
                                                    ui.label("Zoom Level:");
                                                    ui.add(egui::Slider::new(&mut tile_zoom, 0..=18));
                                                } else {
                                                    ui.label(format!("(Auto Level: {})", tile_zoom));
                                                }
                                            });

                                            // Calculate current tile coordinates based on camera center
                                            let center_lat = controller.camera.center.lat;
                                            let center_lon = controller.camera.center.lon;
                                            let (tx, ty) = tiles::latlon_to_tile(center_lat, center_lon, tile_zoom);

                                            ui.label("Centered Tile (OSM/WMTS):");
                                            ui.label("  • Matrix Set: EPSG:900913");
                                            ui.label(format!("  • TileMatrix: EPSG:900913:{}", tile_zoom));
                                            ui.label(format!("  • TileCol (X): {}", tx));
                                            ui.label(format!("  • TileRow (Y): {}", ty));
                                            ui.checkbox(&mut auto_fetch_tiles, "Auto-Request visible tiles");

                                             let Some(source) = geoserver_source.as_ref() else {
                                                 return;
                                             };

                                            ui.horizontal(|ui| {
                                                if ui.button("📥 Request Visible Tiles").clicked() {
                                                    request_visible_tiles(&visible_keys, |x, y, z| {
                                                        source.load_tile(x, y, z)
                                        });
                        }
                                                if ui.button("🗑 Clear Cache").clicked() {
                                                    let mut source_mut = source.clone();
                                                    source_mut.clear_cache();
                                                    egui_tile_textures.clear();
                                                    gpu_pipeline.clear_raster_tiles();
                                                }
                                            });

                                            // Check tile status
                                            let tile_key = format!("{}/{}/{}", tile_zoom, tx, ty);
                                             let is_loaded = source.has_tile(tx, ty, tile_zoom);

                                             if is_loaded {
                                                 ui.colored_label(egui::Color32::from_rgb(0, 230, 118), "Status: Loaded in Memory");

                                                 // Load into egui texture if not already done
                                                 egui_tile_textures.retain(|key, _| key == &tile_key);
                                                 if !egui_tile_textures.contains_key(&tile_key) {
                                                     if let Some(pixels) = source.get_tile_pixels(tx, ty, tile_zoom) {
                                                         egui_tile_textures.insert(
                                                             tile_key.clone(),
                                                             egui_ctx.load_texture(
                                                                 format!("tile_{tile_key}"),
                                                                 egui::ColorImage::from_rgba_unmultiplied([256, 256], &pixels),
                                                                 Default::default(),
                                                             ),
                                                         );
                                                     }
                                                 }

                                                 // Draw the tile preview
                                                 ui.separator();
                                                 ui.label("Preview (256x256):");
                                                 if let Some(texture) = egui_tile_textures.get(&tile_key) {
                                                     ui.image(texture);
                                                 }
                                            } else {
                                                ui.colored_label(egui::Color32::from_rgb(255, 179, 0), "Status: Idle / Loading...");
                                            }

                                            ui.separator();
                                            ui.label(format!("Memory Cache size: {} tiles", source.cache_size()));
                                            let stats = source.cache_stats();
                                            ui.label(format!(
                                                "WMTS queued: {} | cache hits: {} | evictions: {}",
                                                stats.queued_requests, stats.cache_hits, stats.evictions
                                            ));
                                        }
                                    });

                                    ui.separator();
                                    if ui.button("🛰️ Inject Radar Target").clicked() {
                                        let callsigns = ["TAM", "GLO", "AZU", "TAP", "AAL"];
                                        let id = format!("{}{}", callsigns[rand::random::<usize>() % callsigns.len()], rand::random::<u32>() % 900 + 100);
                                        let offset = (15.0 + rand::random::<f64>() * 80.0) * 1000.0 / 6378137.0;
                                        let angle = rand::random::<f64>() * 2.0 * std::f64::consts::PI;
                                        let lat = sp_lat + offset * angle.cos();
                                        let lon = sp_lon + offset * angle.sin();
                                        let alt = 1000.0 + rand::random::<f64>() * 6000.0;
                                        let speed = 180.0 + rand::random::<f64>() * 70.0;
                                        let heading = rand::random::<f64>() * 2.0 * std::f64::consts::PI;

                                        let target = SimulatedTarget { id: Arc::from(id), lat, lon, alt, speed, heading };
                                        let _ = controller.interpolator.update_target(olayer_core::interpolator::TargetState {
                                            id: target.id.to_string(),
                                            last_position: LatLon::new(target.lat, target.lon, target.alt),
                                            speed_mps: target.speed,
                                            track_heading_rad: target.heading,
                                            vertical_rate_mps: 0.0,
                                            last_ping_time: current_time,
                                        });
                                        simulated_targets.push(target);
                                        controller.trigger_active();
                                    }

                                    if ui.button("🗑️ Clear Targets").clicked() {
                                        for t in &simulated_targets {
                                            controller.interpolator.remove_target(&t.id);
                                        }
                                        simulated_targets.clear();
                                        selected_target_id = None;
                                        controller.trigger_active();
                                    }

                                     ui.separator();
                                     ui.label(format!("Frame Rate: {:.1} FPS", calculated_fps));
                                     ui.label(format!("Active Targets: {}", interpolated_targets.len()));
                                   });
                                    });
                        }

                        // Recompute after HUD input so a projection selection takes effect immediately.
                        let view_proj_matrix = if controller.view_mode == "3D" {
                            controller.camera.get_3d_view_proj_matrix()
                        } else if controller.view_mode == "2.5D" {
                            controller
                                .camera
                                .get_25d_view_proj_matrix(controller.projection.as_ref())
                        } else {
                            controller
                                .camera
                                .get_2d_view_proj_matrix(controller.projection.as_ref())
                        };
                        let Ok(view_proj_matrix) = view_proj_matrix else {
                            log::warn!("Skipping frame because the view-projection matrix is invalid");
                            let _discarded_frame = egui_ctx.end_frame();
                            window.request_redraw();
                            return;
                        };

                        queue.write_buffer(
                            &gpu_pipeline.uniform_buffer,
                            0,
                            bytemuck::cast_slice(&view_proj_matrix),
                        );
                        queue.write_buffer(
                            &gpu_pipeline.uniform_buffer,
                            256,
                            bytemuck::cast_slice(&[0.0f32, 0.8f32, 0.4f32, 0.8f32]),
                        );
                        let (min_elevation, max_elevation) = terrain_elevation_range(noaa_wcs1);
                        gpu_pipeline.set_terrain_style(
                            &queue,
                            &TerrainStyle {
                                mode: terrain_render_mode,
                                min_elevation,
                                max_elevation,
                                aircraft_altitude: terrain_taws_altitude,
                                light_azimuth_deg: terrain_azimuth,
                                light_altitude_deg: 45.0,
                                contour_interval: terrain_contour_interval,
                            },
                        );

                        // Draw aircraft targets on the egui painter
                        let painter = egui_ctx.layer_painter(egui::LayerId::background());

                        if layer_manager.show_targets {
                            let simulated_speeds: std::collections::HashMap<String, f64> = simulated_targets
                                .iter()
                                .map(|st| (st.id.to_string(), st.speed))
                                .collect();
                            let viewport = ProjectionViewport {
                                view_mode: &controller.view_mode,
                                camera: &controller.camera,
                                projection: controller.projection.as_ref(),
                                view_proj_matrix: &view_proj_matrix,
                                screen_size,
                            };

                            cpu_pipeline.draw_targets(
                                &painter,
                                &interpolated_targets,
                                &selected_target_id,
                                &viewport,
                                &simulated_speeds,
                            );
                        }

                        // Flight Profile Panel
                        if let Some(ref selected_id) = selected_target_id {
                            if let Some(target) = interpolated_targets
                                .iter()
                                .find(|t| t.id.as_str() == selected_id.as_ref())
                            {
                                egui::TopBottomPanel::bottom("flight_profile")
                                    .resizable(false)
                                    .default_height(140.0)
                                    .show(&egui_ctx, |ui| {
                                        ui::draw_flight_profile(ui, &mut controller, target, selected_id);
                                    });
                            }
                        }

                        // egui end frame
                        let full_output = egui_ctx.end_frame();
                        let paint_jobs = egui_ctx.tessellate(full_output.shapes, full_output.pixels_per_point);

                        // The exact camera key rebuilds on pan, zoom, resize, and projection changes.
                        gpu_pipeline.rebuild_terrain_buffers(
                            &controller,
                            &device,
                            &queue,
                            terrain_exaggeration,
                        );

                        // Upload egui textures to GPU
                        for (id, image_delta) in &full_output.textures_delta.set {
                            egui_renderer.update_texture(&device, &queue, *id, image_delta);
                        }

                        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("Render Encoder") });

                        // Update egui screen resources
                        let screen_descriptor = egui_wgpu::ScreenDescriptor {
                            size_in_pixels: [config.width, config.height],
                            pixels_per_point: full_output.pixels_per_point,
                        };

                        let cmd_buffers = egui_renderer.update_buffers(
                            &device,
                            &queue,
                            &mut encoder,
                            &paint_jobs,
                            &screen_descriptor,
                        );

                        if let Some(wms) = noaa_wms_gpu.as_mut() {
                            let current_wms_mesh_key = (
                                controller.view_mode.clone(),
                                projection_name.clone(),
                                controller.camera.center.lat.to_bits(),
                                controller.camera.center.lon.to_bits(),
                                controller.camera.zoom.to_bits(),
                                controller.camera.rotation.to_bits(),
                                controller.camera.pitch.to_bits(),
                                controller.camera.roll.to_bits(),
                            );
                            if current_wms_mesh_key != noaa_wms_mesh_key {
                                if let Err(error) = wms.rebuild(&device, &controller) {
                                    log::error!("NOAA WMS overlay geometry rebuild failed: {error}");
                                    noaa_wms_gpu = None;
                                } else {
                                    noaa_wms_mesh_key = current_wms_mesh_key;
                                }
                            }
                        }

                        let current_texture = match surface.get_current_texture() {
                            Ok(texture) => texture,
                            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                                surface.configure(&device, &config);
                                window.request_redraw();
                                return;
                            }
                            Err(wgpu::SurfaceError::Timeout) => {
                                log::warn!("Timed out acquiring the swapchain texture");
                                window.request_redraw();
                                return;
                            }
                            Err(wgpu::SurfaceError::OutOfMemory) => {
                                log::error!("GPU is out of memory; closing the demo");
                                window_target.exit();
                                return;
                            }
                        };
                        let view = current_texture.texture.create_view(&wgpu::TextureViewDescriptor::default());

                        // Map geometry shares depth; egui uses a separate color-only pass.
                        {
                            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("Map Render Pass"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: &view,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.08, g: 0.09, b: 0.12, a: 1.0 }),
                                        store: wgpu::StoreOp::Store,
                                    },
                                })],
                                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                                    view: &map_depth_view,
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Clear(1.0),
                                        store: wgpu::StoreOp::Store,
                                    }),
                                    stencil_ops: None,
                                }),
                                timestamp_writes: None,
                                occlusion_query_set: None,
                            });

                             // Draw sampled terrain mesh in WGPU
                             if layer_manager.show_terrain_mesh {
                                 gpu_pipeline.render_terrain(&mut render_pass);
                             }

                             // Draw Raster Map Tiles in WGPU
                              if layer_manager.show_terrain {
                                  gpu_pipeline.render_raster_tiles(&mut render_pass, &visible_keys);
                                  if let Some(wms) = &noaa_wms_gpu {
                                      wms.render(&gpu_pipeline, &mut render_pass);
                                  }
                              }

                             // Draw Grid Lines in WGPU
                             if layer_manager.show_grid {
                                 gpu_pipeline.render(&mut render_pass);
                             }
                        }

                        {
                            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("UI Render Pass"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: &view,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                })],
                                depth_stencil_attachment: None,
                                timestamp_writes: None,
                                occlusion_query_set: None,
                            });
                            egui_renderer.render(&mut render_pass, &paint_jobs, &screen_descriptor);
                        }

                        // Submit
                        queue.submit(cmd_buffers.into_iter().chain(std::iter::once(encoder.finish())));
                        current_texture.present();
                        has_presented_initial_frame = true;

                        drain_presented_resize_events(
                            &mut pending_resizes,
                            (config.width, config.height),
                            &mut presented_resizes,
                        );
                        for resize in presented_resizes.drain(..) {
                            let (width, height) = (resize.width, resize.height);
                            let latency = resize.started.elapsed();
                            log::info!(
                                "Native first presented frame after resize pid={} workload={} {}x{} latency_ms={:.2}",
                                std::process::id(),
                                profile_workload.label(),
                                width,
                                height,
                                latency.as_secs_f64() * 1000.0
                            );
                            if profile_frames {
                                if let Some(slot) = perf_resize_slot((width, height)) {
                                    resize_observation_counts[slot] =
                                        resize_observation_counts[slot].saturating_add(1);
                                    log::info!(
                                        "Native resize sample pid={} workload={} size={}x{} observation={} latency_ms={:.2}",
                                        std::process::id(),
                                        profile_workload.label(),
                                        width,
                                        height,
                                        resize_observation_counts[slot],
                                        latency.as_secs_f64() * 1000.0
                                    );
                                    let samples = &mut resize_latency_samples[slot];
                                    samples.push(latency);
                                    if samples.len() == 10 {
                                        if dropped_resize_events[slot] == 0 {
                                            let (p50, p95) = frame_percentiles(samples);
                                            log::info!(
                                                    "Native resize first-present distribution pid={} workload={} n=10 total={} drops=0 size={}x{} p50_ms={:.2} p95_ms={:.2}",
                                                    std::process::id(),
                                                    profile_workload.label(),
                                                    resize_observation_counts[slot],
                                                width,
                                                height,
                                                p50.as_secs_f64() * 1000.0,
                                                p95.as_secs_f64() * 1000.0
                                            );
                                            completed_resize_batches[slot] =
                                                completed_resize_batches[slot].saturating_add(1);
                                        } else {
                                            log::warn!(
                                                "Native resize distribution incomplete pid={} workload={} size={}x{} observations={} dropped={}",
                                                std::process::id(),
                                                profile_workload.label(),
                                                width,
                                                height,
                                                resize_observation_counts[slot],
                                                dropped_resize_events[slot]
                                            );
                                        }
                                        samples.clear();
                                    }
                                }
                            }
                        }

                        if profile_frames {
                            let now = std::time::Instant::now();
                            let active = controller.check_active();
                            if let Some(report) = present_intervals.observe(
                                now,
                                active,
                                (config.width, config.height),
                            ) {
                                log::info!(
                                                "Native present intervals pid={} workload={} window={} n=120 p50_ms={:.2} p95_ms={:.2} active={} size={}x{}",
                                                std::process::id(),
                                                profile_workload.label(),
                                                report.window_id,
                                    report.p50.as_secs_f64() * 1000.0,
                                    report.p95.as_secs_f64() * 1000.0,
                                    report.active,
                                    report.size.0,
                                    report.size.1
                                );
                                if let Some(source) = geoserver_source.as_ref() {
                                    let stats = source.cache_stats();
                                    log::info!(
                                        "WMTS cache queued={} hits={} evictions={} cpu_tiles={} gpu_tiles={}",
                                        stats.queued_requests,
                                        stats.cache_hits,
                                        stats.evictions,
                                        source.cache_size(),
                                        gpu_pipeline.loaded_gpu_tiles.len()
                                    );
                                    let terrain = gpu_pipeline.terrain_cache_stats();
                                    log::info!(
                                        "Terrain cache hits={} rebuilds={}",
                                        terrain.hits,
                                        terrain.rebuilds
                                    );
                                }
                            }
                        }

                        for id in &full_output.textures_delta.free {
                            egui_renderer.free_texture(id);
                        }

                        // Loop scheduling for active (60 FPS) vs idle (15 FPS)
                        let target_fps = controller.get_target_fps();
                        let frame_budget =
                            target_frame_budget(target_fps, controller.check_active());
                        // Rendering already used some of this frame's budget.
                        // Sleeping for the *entire* interval adds render time
                        // to the target duration and cannot reach 60 FPS.
                        std::thread::sleep(remaining_frame_delay(frame_budget, frame_started.elapsed()));
                        window.request_redraw();
                    }
                    WindowEvent::CursorMoved { position, .. } => {
                        let pixels_per_point = egui_ctx.pixels_per_point();
                        let current_pos = egui::pos2(
                            position.x as f32 / pixels_per_point,
                            position.y as f32 / pixels_per_point,
                        );
                        if is_dragging {
                            let dx = current_pos.x - last_mouse_pos.x;
                            let dy = current_pos.y - last_mouse_pos.y;
                            controller.trigger_active();

                            if controller.view_mode == "3D" {
                                if is_right_click_or_shift {
                                    controller.camera.rotation = (controller.camera.rotation - dx as f64 * 0.005) % (2.0 * std::f64::consts::PI);
                                    controller.camera.pitch = (controller.camera.pitch + dy as f64 * 0.005).clamp(-std::f64::consts::FRAC_PI_2 + 0.01, std::f64::consts::FRAC_PI_2 - 0.01);
                                } else {
                                    controller.camera.center.lon = (controller.camera.center.lon - dx as f64 * 0.005) % (2.0 * std::f64::consts::PI);
                                    controller.camera.center.lat = (controller.camera.center.lat + dy as f64 * 0.005).clamp(-std::f64::consts::FRAC_PI_2 + 0.01, std::f64::consts::FRAC_PI_2 - 0.01);
                                    if noaa_wcs1 { focus_camera_on_terrain(&mut controller); }
                                    controller.projection.update_center(controller.camera.center.lat, controller.camera.center.lon);
                                }
                            } else if controller.view_mode == "2.5D" && is_right_click_or_shift {
                                controller.camera.rotation = (controller.camera.rotation - dx as f64 * 0.005) % (2.0 * std::f64::consts::PI);
                                controller.camera.pitch = (controller.camera.pitch + dy as f64 * 0.005).clamp(-std::f64::consts::FRAC_PI_2 + 0.01, std::f64::consts::FRAC_PI_2 - 0.01);
                            } else if controller.view_mode == "2D" && is_right_click_or_shift {
                                controller.camera.rotation = (controller.camera.rotation - dx as f64 * 0.005) % (2.0 * std::f64::consts::PI);
                            } else {
                                // Pan camera in planar meters
                                if let Ok(cx_cy) = controller.projection.project(&controller.camera.center) {
                                    let aspect = controller.camera.aspect_ratio as f32;
                                    let w_meters = (controller.camera.viewport_base_meters / controller.camera.zoom) as f32;
                                    let h_meters = w_meters / aspect;
                                    let Some(screen_size) = screen_size_in_points(
                                        config.width,
                                        config.height,
                                        egui_ctx.pixels_per_point(),
                                    ) else {
                                        return;
                                    };
                                    let meters_px_x = w_meters / screen_size.x;
                                    let meters_px_y = h_meters / screen_size.y;

                                    let cos_theta = (-controller.camera.rotation).cos() as f32;
                                    let sin_theta = (-controller.camera.rotation).sin() as f32;
                                    let rx = dx * cos_theta - dy * sin_theta;
                                    let ry = dx * sin_theta + dy * cos_theta;

                                    let new_cx = cx_cy.0 - rx as f64 * meters_px_x as f64;
                                    let new_cy = cx_cy.1 + ry as f64 * meters_px_y as f64;

                                    if let Ok(lla) = controller.projection.unproject(new_cx, new_cy) {
                                        controller.camera.center = lla;
                                        if noaa_wcs1 { focus_camera_on_terrain(&mut controller); }
                                        controller.projection.update_center(lla.lat, lla.lon);
                                        gpu_pipeline.rebuild_grid_buffers(&controller, &device, &queue);
                                        gpu_pipeline.rebuild_raster_tile_buffers(&device, &controller);
                                    }
                                }
                            }
                            last_mouse_pos = current_pos;
                        }
                    }
                    WindowEvent::MouseInput { state, button, .. } => {
                        let is_pressed = state == ElementState::Pressed;
                        if button == MouseButton::Left || button == MouseButton::Right {
                            is_dragging = is_pressed;
                            is_right_click_or_shift = button == MouseButton::Right || egui_ctx.input(|i| i.modifiers.shift);
                            if is_pressed {
                                // Handle click selection on aircraft
                                let mouse_pos = egui_ctx.input(|i| i.pointer.interact_pos().unwrap_or(egui::Pos2::ZERO));
                                last_mouse_pos = mouse_pos;
                                controller.trigger_active();

                                let view_proj_matrix = if controller.view_mode == "3D" {
                                    controller.camera.get_3d_view_proj_matrix()
                                } else if controller.view_mode == "2.5D" {
                                    controller.camera.get_25d_view_proj_matrix(controller.projection.as_ref())
                                } else {
                                    controller.camera.get_2d_view_proj_matrix(controller.projection.as_ref())
                                };
                                let Ok(view_proj_matrix) = view_proj_matrix else {
                                    log::warn!("Skipping target selection because the projection matrix is invalid");
                                    return;
                                };
                                let Some(screen_size) = screen_size_in_points(
                                    config.width,
                                    config.height,
                                    egui_ctx.pixels_per_point(),
                                ) else {
                                    return;
                                };

                                let mut nearest_target: Option<Arc<str>> = None;
                                let mut min_dist = 15.0f32;
                                for t in &simulated_targets {
                                    if let Some(pos) = project_lla_to_screen(
                                        t.lat,
                                        t.lon,
                                        t.alt,
                                        &ProjectionViewport {
                                            view_mode: &controller.view_mode,
                                            camera: &controller.camera,
                                            projection: controller.projection.as_ref(),
                                            view_proj_matrix: &view_proj_matrix,
                                            screen_size,
                                        },
                                    ) {
                                        let dist = pos.distance(mouse_pos);
                                        if dist < min_dist {
                                            min_dist = dist;
                                            nearest_target = Some(t.id.clone());
                                        }
                                    }
                                }
                                if nearest_target.is_some() {
                                    selected_target_id = nearest_target;
                                } else if mouse_pos.x > 360.0 { // click outside control panel clears selection
                                    selected_target_id = None;
                                }
                            }
                        }
                    }
                    WindowEvent::MouseWheel { delta, .. } => {
                        controller.trigger_active();
                        let scroll = match delta {
                            MouseScrollDelta::LineDelta(_, y) => y,
                            MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 100.0,
                        };
                        let factor = if scroll > 0.0 { 1.1f64 } else { 0.9f64 };
                        controller.camera.zoom = (controller.camera.zoom * factor).clamp(0.02, 1000.0);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::io::{Cursor, ErrorKind};
    use std::time::Duration;

    use super::tiles;
    use super::{
        apply_fixture_view, apply_view_attitude, configured_fixture_view, configured_noaa_wcs1,
        configured_noaa_wms, configured_noaa_wms_alpha, configured_noaa_wms_fixture,
        configured_profile_viewport_meters, configured_profile_workload,
        configured_projection_name, configured_wmts_fixed_zoom, configured_wmts_value,
        drain_presented_resize_events, enqueue_resize_event, focus_camera_on_terrain,
        frame_percentiles, has_wmts_overrides, high_contrast_wms_image, hud_scroll_max_height,
        perf_resize_slot, read_bounded, remaining_frame_delay, request_visible_tiles,
        target_frame_budget, terrain_elevation_range, verify_noaa_tiff_hash, FixtureView,
        OfflineNoaaTransport, PendingResize, PresentIntervalCollector, ProfileWorkload,
        MAX_PENDING_RESIZE_EVENTS, NOAA_BED_WCS_URL, NOAA_GEOID_WCS_URL,
    };
    use olayer_native::map_provider::{ogc::OgcTransport, NativeMapDataError};

    #[test]
    fn fixed_wms_fixture_has_distinct_geographic_quadrants_and_transparent_center() {
        let crs = olayer_map_core::CoordinateReferenceSystem::epsg(4326).unwrap();
        let bounds = olayer_map_core::BoundingBox::new(
            -25.0,
            49.99583333333334,
            -24.9,
            50.10416666666667,
            crs,
        )
        .unwrap();
        let image = high_contrast_wms_image(bounds);
        assert_eq!(image.bounds, bounds);
        assert_eq!((image.width.get(), image.height.get()), (256, 256));
        assert_eq!(image.pixels.len(), 256 * 256 * 4);
        let pixel = |x: usize, y: usize| &image.pixels[(y * 256 + x) * 4..][..4];
        assert_eq!(pixel(0, 0), &[255, 0, 0, 255]);
        assert_eq!(pixel(255, 0), &[0, 255, 0, 255]);
        assert_eq!(pixel(0, 255), &[0, 0, 255, 255]);
        assert_eq!(pixel(255, 255), &[255, 255, 0, 255]);
        assert_eq!(pixel(127, 127), &[0, 0, 0, 0]);
        assert_eq!(pixel(16, 16), &[255, 0, 0, 255]);
    }

    #[test]
    fn fixture_is_explicit_opt_in() {
        assert!(!configured_noaa_wms_fixture(None).unwrap());
        assert!(configured_noaa_wms_fixture(Some("1".into())).unwrap());
        assert_eq!(
            configured_noaa_wms_fixture(Some("0".into()))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn fixture_views_keep_terrain_and_wms_independent() {
        assert_eq!(configured_fixture_view(None).unwrap(), None);
        for (name, terrain, raster) in [
            ("combined", true, true),
            ("terrain", true, false),
            ("wms", false, true),
        ] {
            let view = configured_fixture_view(Some(name.into())).unwrap().unwrap();
            let mut layers = olayer_native::NativeLayerManager::new();
            apply_fixture_view(&mut layers, view);
            assert_eq!(
                (layers.show_terrain_mesh, layers.show_terrain),
                (terrain, raster)
            );
        }
        assert_eq!(
            configured_fixture_view(Some("combined".into())).unwrap(),
            Some(FixtureView::Combined)
        );
        assert_eq!(
            configured_fixture_view(Some("unknown".into()))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidInput
        );
    }
    use olayer_native::NativeController;

    #[test]
    fn switching_to_25d_sets_oblique_camera_and_2d_resets_it() {
        let mut controller = NativeController::new(0.0, 0.0).unwrap();
        apply_view_attitude(&mut controller, "2.5D");
        assert_eq!(controller.camera.pitch, 35.0_f64.to_radians());
        assert_eq!(controller.camera.roll, 0.0);
        apply_view_attitude(&mut controller, "2D");
        assert_eq!(controller.camera.pitch, 0.0);
        controller.camera.pitch = 0.1;
        apply_view_attitude(&mut controller, "3D");
        assert_eq!(controller.camera.pitch, 0.1);
    }

    #[test]
    fn noaa_wms_opacity_is_opt_in_and_bounded() {
        assert_eq!(configured_noaa_wms_alpha(None).unwrap(), 128);
        assert_eq!(configured_noaa_wms_alpha(Some("0".into())).unwrap(), 0);
        assert_eq!(configured_noaa_wms_alpha(Some("0.8".into())).unwrap(), 204);
        assert_eq!(configured_noaa_wms_alpha(Some("1".into())).unwrap(), 255);
        for invalid in ["-0.1", "1.1", "NaN", "inf", "abc"] {
            assert_eq!(
                configured_noaa_wms_alpha(Some(invalid.into()))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::InvalidInput
            );
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            let invalid_unicode = std::ffi::OsString::from_wide(&[0xd800]);
            assert_eq!(
                configured_noaa_wms_alpha(Some(invalid_unicode))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn frame_pacing_accounts_for_render_time_without_underflow() {
        let budget = Duration::from_millis(16);
        assert_eq!(
            remaining_frame_delay(budget, Duration::from_millis(4)),
            Duration::from_millis(12)
        );
        assert_eq!(
            remaining_frame_delay(budget, Duration::from_millis(20)),
            Duration::ZERO
        );
    }

    #[test]
    fn active_budget_reserves_windows_timer_jitter_without_changing_idle_target() {
        let active = target_frame_budget(60, true);
        let idle = target_frame_budget(15, false);
        assert!(active > Duration::from_millis(14));
        assert!(active < Duration::from_millis(15));
        assert!(idle > Duration::from_millis(66));
        assert!(idle < Duration::from_millis(67));
        assert_eq!(target_frame_budget(0, true), Duration::ZERO);
    }

    #[test]
    fn frame_percentiles_use_sorted_nearest_rank() {
        let mut samples: Vec<_> = (1..=120).rev().map(Duration::from_millis).collect();
        assert_eq!(
            frame_percentiles(&mut samples),
            (Duration::from_millis(60), Duration::from_millis(114))
        );
        let sixty_fps_budget = Duration::from_secs_f64(1.0 / 60.0);
        assert!(sixty_fps_budget > Duration::from_millis(16));
        assert!(sixty_fps_budget < Duration::from_millis(17));
        assert_eq!(perf_resize_slot((1000, 650)), Some(0));
        assert_eq!(perf_resize_slot((1100, 700)), Some(1));
        assert_eq!(perf_resize_slot((1280, 720)), Some(2));
        assert_eq!(perf_resize_slot((1920, 1080)), None);
    }

    #[test]
    fn profile_workload_label_is_bounded_to_acceptance_scenarios() {
        assert_eq!(
            configured_profile_workload(None).unwrap(),
            ProfileWorkload::Unspecified
        );
        assert_eq!(
            configured_profile_workload(Some("pan".into())).unwrap(),
            ProfileWorkload::Pan
        );
        assert_eq!(
            configured_profile_workload(Some("zoom".into())).unwrap(),
            ProfileWorkload::Zoom
        );
        assert_eq!(
            configured_profile_workload(Some("resize".into())).unwrap(),
            ProfileWorkload::Resize
        );
        assert_eq!(
            configured_profile_workload(Some("other".into()))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn present_interval_windows_never_mix_activity_or_resolutions() {
        let mut collector = PresentIntervalCollector::new();
        let start = std::time::Instant::now();
        let mut report = None;
        for frame in 0..=120 {
            report =
                collector.observe(start + Duration::from_millis(frame * 16), true, (1280, 720));
        }
        let first = report.unwrap();
        assert_eq!(first.window_id, 1);
        assert_eq!(first.size, (1280, 720));
        assert!(first.active);
        assert_eq!(first.p95, Duration::from_millis(16));

        for frame in 0..120 {
            assert!(collector
                .observe(
                    start + Duration::from_millis(2_000 + frame * 20),
                    true,
                    (1000, 650),
                )
                .is_none());
        }
        let resized = collector
            .observe(start + Duration::from_millis(4_400), true, (1000, 650))
            .unwrap();
        assert_eq!(resized.window_id, 2);
        assert_eq!(resized.size, (1000, 650));
        assert_eq!(resized.p95, Duration::from_millis(20));

        assert!(collector
            .observe(start + Duration::from_millis(5_000), false, (1000, 650))
            .is_none());
        for frame in 1..=120 {
            report = collector.observe(
                start + Duration::from_millis(5_000 + frame * 66),
                false,
                (1000, 650),
            );
        }
        let idle = report.unwrap();
        assert_eq!(idle.window_id, 3);
        assert!(!idle.active);
        assert_eq!(idle.size, (1000, 650));
        assert_eq!(idle.p95, Duration::from_millis(66));
    }

    #[test]
    fn resize_samples_wait_for_a_presented_matching_size_without_overwriting_events() {
        let start = std::time::Instant::now();
        let mut pending = std::collections::VecDeque::from([
            PendingResize {
                width: 1000,
                height: 650,
                started: start,
            },
            PendingResize {
                width: 1100,
                height: 700,
                started: start + Duration::from_millis(2),
            },
            PendingResize {
                width: 1000,
                height: 650,
                started: start + Duration::from_millis(4),
            },
        ]);
        let mut completed = Vec::with_capacity(3);
        drain_presented_resize_events(&mut pending, (1100, 700), &mut completed);
        assert_eq!(completed.len(), 1);
        assert_eq!((completed[0].width, completed[0].height), (1100, 700));
        assert_eq!(pending.len(), 2);
        drain_presented_resize_events(&mut pending, (1000, 650), &mut completed);
        assert_eq!(completed.len(), 2);
        assert!(completed
            .iter()
            .all(|sample| (sample.width, sample.height) == (1000, 650)));
        assert!(pending.is_empty());
    }

    #[test]
    fn resize_queue_overflow_is_visible_for_the_dropped_target_size() {
        let start = std::time::Instant::now();
        let mut pending = std::collections::VecDeque::with_capacity(16);
        let mut dropped_by_size = [0_u64; 3];
        for index in 0..MAX_PENDING_RESIZE_EVENTS {
            assert!(enqueue_resize_event(
                &mut pending,
                &mut dropped_by_size,
                PendingResize {
                    width: 1000,
                    height: 650,
                    started: start + Duration::from_millis(index as u64),
                }
            )
            .is_none());
        }
        let dropped = enqueue_resize_event(
            &mut pending,
            &mut dropped_by_size,
            PendingResize {
                width: 1100,
                height: 700,
                started: start + Duration::from_secs(1),
            },
        );
        assert_eq!(pending.len(), MAX_PENDING_RESIZE_EVENTS);
        assert_eq!(dropped.unwrap().width, 1000);
        assert_eq!(dropped_by_size, [1, 0, 0]);
    }

    #[test]
    fn bounded_geotiff_read_accepts_limit() {
        let bytes = read_bounded(Cursor::new([1, 2, 3, 4]), 4).unwrap();
        assert_eq!(bytes, [1, 2, 3, 4]);
    }

    #[test]
    fn bounded_geotiff_read_rejects_one_byte_over_limit() {
        let error = read_bounded(Cursor::new([1, 2, 3, 4]), 3).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn wmts_configuration_uses_defaults_for_missing_or_blank_values() {
        assert_eq!(configured_wmts_value(None, "default"), "default");
        assert_eq!(
            configured_wmts_value(Some("  \t".to_owned()), "default"),
            "default"
        );
    }

    #[test]
    fn wmts_configuration_trims_explicit_values() {
        assert_eq!(
            configured_wmts_value(Some(" https://example.test/wmts ".to_owned()), "default"),
            "https://example.test/wmts"
        );
    }

    #[test]
    fn native_demo_autoconnects_only_when_both_wmts_overrides_are_nonempty() {
        assert!(has_wmts_overrides(
            Some("https://example.test/wmts"),
            Some("ne:world")
        ));
        assert!(!has_wmts_overrides(Some("https://example.test/wmts"), None));
        assert!(!has_wmts_overrides(Some("  "), Some("ne:world")));
    }

    #[test]
    fn visible_tiles_are_requested_independently_of_hud_state() {
        let keys = HashSet::from(["8/93/147".to_owned(), "8/94/147".to_owned()]);
        let mut received = Vec::new();
        request_visible_tiles(&keys, |x, y, z| received.push((x, y, z)));
        received.sort_unstable();
        assert_eq!(received, [(93, 147, 8), (94, 147, 8)]);
    }

    #[test]
    fn fixed_sao_paulo_wmts_viewport_selects_cacheable_tiles() {
        let mut controller =
            NativeController::new((-23.62_f64).to_radians(), (-46.65_f64).to_radians()).unwrap();
        controller.camera.viewport_base_meters = 1_000_000.0;
        controller.camera.pitch = 35.0_f64.to_radians();
        controller.view_mode = "2.5D".into();
        controller.camera.aspect_ratio = 1280.0 / 720.0;
        let keys = tiles::compute_visible_tile_keys(&controller, 4);
        assert_eq!(
            keys,
            HashSet::from([
                "4/5/8".to_owned(),
                "4/5/9".to_owned(),
                "4/6/8".to_owned(),
                "4/6/9".to_owned(),
            ])
        );
    }

    #[test]
    fn noaa_performance_fixture_wmts_tile_count_by_zoom() {
        let mut controller =
            NativeController::new(50.05_f64.to_radians(), (-24.95_f64).to_radians()).unwrap();
        controller.view_mode = "2.5D".into();
        controller.camera.aspect_ratio = 1280.0 / 720.0;
        controller.camera.pitch = 35.0_f64.to_radians();
        controller.camera.viewport_base_meters =
            configured_profile_viewport_meters(Some("30000".into()))
                .unwrap()
                .unwrap();
        let keys = tiles::compute_visible_tile_keys(&controller, 10);
        assert_eq!(
            keys,
            HashSet::from([
                "10/440/346".to_owned(),
                "10/440/347".to_owned(),
                "10/441/346".to_owned(),
                "10/441/347".to_owned(),
            ])
        );
        assert_eq!(configured_profile_viewport_meters(None).unwrap(), None);
        for invalid in ["NaN", "4999", "1000001", "abc"] {
            assert_eq!(
                configured_profile_viewport_meters(Some(invalid.into()))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn fixed_wmts_zoom_is_opt_in_and_bounded() {
        assert_eq!(configured_wmts_fixed_zoom(None).unwrap(), None);
        assert_eq!(
            configured_wmts_fixed_zoom(Some("4".into())).unwrap(),
            Some(4)
        );
        assert_eq!(
            configured_wmts_fixed_zoom(Some("18".into())).unwrap(),
            Some(18)
        );
        for raw in ["-1", "19", "abc", "1.5"] {
            assert_eq!(
                configured_wmts_fixed_zoom(Some(raw.into()))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn native_demo_view_mode_uses_validated_startup_selection() {
        assert_eq!(configured_projection_name(None).unwrap(), "Stereographic");
        assert_eq!(
            configured_projection_name(Some(" 3D ".to_owned())).unwrap(),
            "3D"
        );
        assert_eq!(
            configured_projection_name(Some("2.5D".to_owned())).unwrap(),
            "2.5D"
        );
        assert_eq!(
            configured_projection_name(Some("invalid".to_owned()))
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
    }

    #[test]
    fn noaa_wcs1_demo_is_explicit_opt_in() {
        assert!(!configured_noaa_wcs1(None).unwrap());
        assert!(configured_noaa_wcs1(Some("1".into())).unwrap());
        assert_eq!(
            configured_noaa_wcs1(Some("true".into()))
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput,
        );
    }

    #[test]
    fn noaa_wms_overlay_is_independently_opted_in() {
        assert!(!configured_noaa_wms(None).unwrap());
        assert!(configured_noaa_wms(Some("1".into())).unwrap());
        assert_eq!(
            configured_noaa_wms(Some("yes".into())).unwrap_err().kind(),
            ErrorKind::InvalidInput,
        );
    }

    #[test]
    fn pinned_offline_pair_rejects_modified_bytes_and_unexpected_urls() {
        assert!(verify_noaa_tiff_hash(
            b"hello",
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        )
        .is_ok());
        assert_eq!(
            verify_noaa_tiff_hash(
                b"hellO",
                "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
            )
            .unwrap_err()
            .kind(),
            ErrorKind::InvalidData,
        );
        let transport = OfflineNoaaTransport {
            bed: vec![1, 2].into_boxed_slice(),
            geoid: vec![3].into_boxed_slice(),
        };
        assert_eq!(
            transport.get_bounded(NOAA_BED_WCS_URL, 2).unwrap(),
            vec![1, 2]
        );
        assert_eq!(
            transport.get_bounded(NOAA_GEOID_WCS_URL, 1).unwrap(),
            vec![3]
        );
        assert!(matches!(
            transport.get_bounded(NOAA_BED_WCS_URL, 1),
            Err(NativeMapDataError::ResponseTooLarge { max_bytes: 1 }),
        ));
        assert!(matches!(
            transport.get("https://example.test/wcs"),
            Err(NativeMapDataError::OgcTransport(_)),
        ));
    }

    #[test]
    fn bathymetric_wcs_scene_uses_a_negative_elevation_palette() {
        assert_eq!(terrain_elevation_range(false), (0.0, 2500.0));
        assert_eq!(terrain_elevation_range(true), (-3600.0, -3000.0));
    }

    #[test]
    fn bathymetric_camera_focus_tracks_known_and_missing_terrain() {
        use olayer_core::terrain::{ElevationGrid, ElevationGridCrs};

        let mut controller =
            super::NativeController::new(50.05_f64.to_radians(), -24.95_f64.to_radians()).unwrap();
        let grid = ElevationGrid::new(
            ElevationGridCrs::Geographic,
            [
                -25.0_f64.to_radians(),
                50.0_f64.to_radians(),
                -24.9_f64.to_radians(),
                50.1_f64.to_radians(),
            ],
            2,
            2,
            vec![-3446.0; 4].into_boxed_slice(),
            None,
        )
        .unwrap();
        controller
            .terrain
            .load_elevation_grid("etopo".to_owned(), grid);
        focus_camera_on_terrain(&mut controller);
        assert_eq!(controller.camera.center.height, -3446.0);
        controller.camera.center.lon = -24.0_f64.to_radians();
        focus_camera_on_terrain(&mut controller);
        assert_eq!(controller.camera.center.height, -3446.0);
    }

    #[test]
    fn hud_scroll_area_leaves_window_margin_and_handles_invalid_size() {
        assert_eq!(hud_scroll_max_height(650.0), 578.0);
        assert_eq!(hud_scroll_max_height(72.0), 1.0);
        assert_eq!(hud_scroll_max_height(20.0), 1.0);
        assert_eq!(hud_scroll_max_height(f32::NAN), 0.0);
    }
}
