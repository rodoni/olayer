//! Georeferenced WMS images using the existing native raster pipeline.
use super::{wrap_longitude_radians, RasterVertex, WgpuGpuPipeline};
use crate::map_provider::sources::WmsAtlasImage;
use crate::native_controller::NativeController;
use olayer_core::geodesy::{ellipsoid::Ellipsoid, lla_to_ecef, LatLon};
use olayer_map_core::{
    AntimeridianBoundsPatch, BoundingBox, MapImage, WrappedGeographicExtentDegrees,
};
use std::{collections::HashMap, fmt};
use wgpu::util::DeviceExt;

const A: f64 = 6_378_137.0;
const B: f64 = 6_356_752.314_245_179;

/// Explicit WGS84 extent in degrees; west greater than east crosses ±180°.
pub type WrappedWmsExtentDegrees = WrappedGeographicExtentDegrees;

/// Ordered non-crossing patch and horizontal interval in the source-image atlas.
pub type WmsAntimeridianPatch = AntimeridianBoundsPatch;

#[derive(Debug, Clone, PartialEq)]
pub struct WmsAntimeridianMeshPatch {
    pub bounds: BoundingBox,
    pub u_range: [f64; 2],
    pub vertices: Vec<RasterVertex>,
}

/// Split a WGS84 longitude interval into at most two ordered bounds without changing
/// the general `BoundingBox` contract or inferring a wrapped Web Mercator extent.
pub fn split_wms_antimeridian_extent(
    extent: WrappedWmsExtentDegrees,
) -> Result<Vec<WmsAntimeridianPatch>, WmsRenderError> {
    extent
        .split_at_antimeridian()
        .map_err(|error| invalid(&error.to_string()))
}

/// Builds two same-resolution patches for a wrapped WGS84 extent. The returned
/// U coordinates address one atlas whose two image portions are placed by `u_range`.
pub fn build_wms_mesh_for_wrapped_extent(
    extent: WrappedWmsExtentDegrees,
    controller: &NativeController,
    options: WmsMeshOptions,
) -> Result<Vec<WmsAntimeridianMeshPatch>, WmsRenderError> {
    build_wms_mesh_for_wrapped_extent_with_elevation(extent, controller, options, |lat, lon| {
        controller
            .terrain
            .get_elevation_status(lat, lon)
            .ok()?
            .elevation_meters
    })
}

fn build_wms_mesh_for_wrapped_extent_with_elevation(
    extent: WrappedWmsExtentDegrees,
    controller: &NativeController,
    options: WmsMeshOptions,
    mut sample_elevation: impl FnMut(f64, f64) -> Option<f64>,
) -> Result<Vec<WmsAntimeridianMeshPatch>, WmsRenderError> {
    let patches = split_wms_antimeridian_extent(extent)?;
    if !(1..=64).contains(&options.subdivisions) {
        return Err(invalid("WMS subdivisions must be 1..=64"));
    }
    let side = usize::try_from(options.subdivisions + 1)
        .map_err(|_| invalid("WMS sample lattice exceeds addressable memory"))?;
    let estimated_samples = side
        .checked_mul(side)
        .and_then(|count| count.checked_mul(patches.len()))
        .ok_or_else(|| invalid("WMS sample lattice size overflows"))?;
    let mut samples = HashMap::with_capacity(estimated_samples);
    patches
        .into_iter()
        .map(|patch| {
            let mut vertices = build_mesh(patch.bounds, controller, options, 0.0, |lat, lon| {
                let normalized_lon = wrap_longitude_radians(lon);
                let key = (lat.to_bits(), normalized_lon.to_bits());
                *samples
                    .entry(key)
                    .or_insert_with(|| sample_elevation(lat, normalized_lon))
            })?;
            let [u_start, u_end] = patch.u_range;
            for vertex in &mut vertices {
                vertex.tex_coords[0] =
                    (u_start + f64::from(vertex.tex_coords[0]) * (u_end - u_start)) as f32;
            }
            Ok(WmsAntimeridianMeshPatch {
                bounds: patch.bounds,
                u_range: patch.u_range,
                vertices,
            })
        })
        .collect()
}

/// Remaps the geographic splitter's proportional U ranges to atlas pixel ranges
/// (which may differ slightly because patch widths are rounded to integer pixels).
pub fn remap_wms_patch_atlas_u(
    patches: &mut [WmsAntimeridianMeshPatch],
    atlas_ranges: &[[f64; 2]],
) -> Result<(), WmsRenderError> {
    if patches.len() != atlas_ranges.len()
        || patches.is_empty()
        || atlas_ranges[0][0] != 0.0
        || atlas_ranges.last().map(|range| range[1]) != Some(1.0)
        || atlas_ranges.iter().any(|range| {
            !range.iter().all(|value| value.is_finite())
                || range[0] < 0.0
                || range[0] >= range[1]
                || range[1] > 1.0
        })
        || atlas_ranges
            .windows(2)
            .any(|ranges| ranges[0][1] != ranges[1][0])
    {
        return Err(invalid(
            "wrapped WMS atlas U ranges must be contiguous and cover [0,1]",
        ));
    }
    for (patch, atlas_range) in patches.iter_mut().zip(atlas_ranges) {
        let source_span = patch.u_range[1] - patch.u_range[0];
        if source_span <= 0.0 {
            return Err(invalid("wrapped WMS patch source U range is degenerate"));
        }
        for vertex in &mut patch.vertices {
            let local_u = (f64::from(vertex.tex_coords[0]) - patch.u_range[0]) / source_span;
            vertex.tex_coords[0] =
                (atlas_range[0] + local_u * (atlas_range[1] - atlas_range[0])) as f32;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct WmsMeshOptions {
    /// Grid cells per axis, 1..=64. Defaults to 16.
    pub subdivisions: u32,
    /// Sample controller terrain in 2.5D/3D; unknown samples leave holes.
    pub drape_terrain: bool,
}
impl Default for WmsMeshOptions {
    fn default() -> Self {
        Self {
            subdivisions: 16,
            drape_terrain: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WmsRenderError(pub String);
impl fmt::Display for WmsRenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for WmsRenderError {}

fn invalid(message: &str) -> WmsRenderError {
    WmsRenderError(message.to_owned())
}

fn validate_bounds(bounds: BoundingBox) -> Result<(), WmsRenderError> {
    let (x_limit, y_limit) = match bounds.crs.epsg_code() {
        4326 => (180.0, 90.0),
        3857 | 900913 => (std::f64::consts::PI * A, std::f64::consts::PI * A),
        _ => return Err(invalid("unsupported WMS image CRS")),
    };
    if ![bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y]
        .iter()
        .all(|v| v.is_finite())
        || bounds.min_x >= bounds.max_x
        || bounds.min_y >= bounds.max_y
        || bounds.min_x < -x_limit
        || bounds.max_x > x_limit
        || bounds.min_y < -y_limit
        || bounds.max_y > y_limit
    {
        return Err(invalid(
            "WMS image bounds are outside the supported CRS domain",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct ClipVertex {
    attributes: [f64; 5],
    visibility: f64,
}

fn clipped_triangle(triangle: [ClipVertex; 3], output: &mut Vec<RasterVertex>) {
    let mut polygon = Vec::with_capacity(4);
    for i in 0..3 {
        let a = triangle[i];
        let b = triangle[(i + 1) % 3];
        if a.visibility >= 0.0 {
            polygon.push(a);
        }
        if (a.visibility >= 0.0) != (b.visibility >= 0.0) {
            let t = a.visibility / (a.visibility - b.visibility);
            polygon.push(ClipVertex {
                attributes: std::array::from_fn(|axis| {
                    a.attributes[axis] + t * (b.attributes[axis] - a.attributes[axis])
                }),
                visibility: 0.0,
            });
        }
    }
    for i in 1..polygon.len().saturating_sub(1) {
        for vertex in [polygon[0], polygon[i], polygon[i + 1]] {
            output.push(RasterVertex {
                position: std::array::from_fn(|axis| vertex.attributes[axis] as f32),
                tex_coords: [vertex.attributes[3] as f32, vertex.attributes[4] as f32],
            });
        }
    }
}

pub(super) fn globe_eye(controller: &NativeController) -> [f64; 3] {
    let camera = &controller.camera;
    let altitude = 15_000_000.0 / camera.zoom;
    // The view matrix positions the camera at the focal ECEF point plus the
    // inverse-oriented altitude vector. Rotating a full earth-radius vector
    // here would incorrectly shift the horizon when pitch/roll are nonzero.
    let mut eye_offset = [0.0, 0.0, altitude];
    for (axis, angle) in [
        (1, -camera.roll),
        (0, -camera.pitch),
        (2, camera.rotation),
        (0, std::f64::consts::FRAC_PI_2 - camera.center.lat),
        (2, camera.center.lon + std::f64::consts::FRAC_PI_2),
    ] {
        let a = (axis + 1) % 3;
        let b = (axis + 2) % 3;
        let (x, y) = (eye_offset[a], eye_offset[b]);
        eye_offset[a] = angle.cos() * x - angle.sin() * y;
        eye_offset[b] = angle.sin() * x + angle.cos() * y;
    }
    let center = lla_to_ecef(&camera.center, &Ellipsoid::wgs84());
    [
        center.x + eye_offset[0],
        center.y + eye_offset[1],
        center.z + eye_offset[2],
    ]
}

/// Builds north-up textured triangles in projected metres or ECEF metres.
/// Bounds remain x/y (longitude/latitude for EPSG:4326), independently of WMS wire axis order.
/// Rebuild after projection, camera, terrain, or display-mode changes.
pub fn build_wms_mesh(
    bounds: BoundingBox,
    controller: &NativeController,
    options: WmsMeshOptions,
) -> Result<Vec<RasterVertex>, WmsRenderError> {
    build_wms_mesh_with_surface_offset(bounds, controller, options, 0.0)
}

/// Builds a WMS mesh with a bounded render-only terrain surface offset.
///
/// This offset biases imagery toward the viewer to reduce depth fighting. It
/// does not change terrain samples, source heights, or the underlying grid.
///
/// # Errors
/// Returns an error for an invalid bound, subdivision count, camera, terrain
/// sample, or offset outside the finite `0..=10_000` metre contract.
pub fn build_wms_mesh_with_surface_offset(
    bounds: BoundingBox,
    controller: &NativeController,
    options: WmsMeshOptions,
    terrain_surface_offset_meters: f64,
) -> Result<Vec<RasterVertex>, WmsRenderError> {
    build_mesh(
        bounds,
        controller,
        options,
        terrain_surface_offset_meters,
        |lat, lon| {
            controller
                .terrain
                .get_elevation_status(lat, lon)
                .ok()?
                .elevation_meters
        },
    )
}

fn build_mesh(
    bounds: BoundingBox,
    controller: &NativeController,
    options: WmsMeshOptions,
    terrain_surface_offset_meters: f64,
    mut elevation: impl FnMut(f64, f64) -> Option<f64>,
) -> Result<Vec<RasterVertex>, WmsRenderError> {
    validate_bounds(bounds)?;
    if !(1..=64).contains(&options.subdivisions) {
        return Err(invalid("WMS subdivisions must be 1..=64"));
    }
    if !terrain_surface_offset_meters.is_finite()
        || !(0.0..=10_000.0).contains(&terrain_surface_offset_meters)
    {
        return Err(invalid(
            "WMS terrain surface offset must be finite and in 0..=10000 metres",
        ));
    }
    if !matches!(controller.view_mode.as_str(), "2D" | "2.5D" | "3D") {
        return Err(invalid("unsupported WMS display dimension"));
    }
    let camera = &controller.camera;
    if ![
        camera.center.lat,
        camera.center.lon,
        camera.zoom,
        camera.rotation,
        camera.pitch,
        camera.roll,
    ]
    .iter()
    .all(|v| v.is_finite())
        || camera.zoom <= 0.0
    {
        return Err(invalid("WMS camera must be finite with positive zoom"));
    }
    let globe = controller.view_mode == "3D";
    let ellipsoid = Ellipsoid::wgs84();
    let eye = globe_eye(controller);
    let n = options.subdivisions as usize;
    let mut vertices = Vec::with_capacity((n + 1) * (n + 1));
    for row in 0..=n {
        let v = row as f64 / n as f64;
        let y = bounds.max_y - v * (bounds.max_y - bounds.min_y);
        for column in 0..=n {
            let u = column as f64 / n as f64;
            let x = bounds.min_x + u * (bounds.max_x - bounds.min_x);
            let (lat, lon) = if bounds.crs.epsg_code() == 4326 {
                (y.to_radians(), x.to_radians())
            } else {
                ((y / A).sinh().atan(), x / A)
            };
            let height = if controller.view_mode == "2D" || !options.drape_terrain {
                Some(0.0)
            } else {
                elevation(lat, lon)
            };
            let Some(height) = height else {
                vertices.push(None);
                continue;
            };
            let surface_height = if controller.view_mode != "2D" && options.drape_terrain {
                height + terrain_surface_offset_meters
            } else {
                height
            };
            let position = if globe {
                let ecef = lla_to_ecef(&LatLon::new(lat, lon, surface_height), &ellipsoid);
                [ecef.x, ecef.y, ecef.z]
            } else {
                let (x, y) = controller
                    .projection
                    .project(&LatLon::new(lat, lon, 0.0))
                    .map_err(|_| invalid("WMS mesh projection failed"))?;
                [x, y, surface_height]
            };
            if !position
                .iter()
                .all(|v| v.is_finite() && (*v as f32).is_finite())
                || !height.is_finite()
            {
                return Err(invalid("WMS mesh projection or elevation is not finite"));
            }
            vertices.push(Some(ClipVertex {
                attributes: [position[0], position[1], position[2], u, v],
                visibility: if globe {
                    (position[0] * eye[0] + position[1] * eye[1]) / (A * A)
                        + position[2] * eye[2] / (B * B)
                        - 1.0
                } else {
                    1.0
                },
            }));
        }
    }
    let mut output = Vec::with_capacity(n * n * 6);
    for row in 0..n {
        for column in 0..n {
            let a = row * (n + 1) + column;
            let b = a + n + 1;
            for [a, b, c] in [[a, b, a + 1], [a + 1, b, b + 1]] {
                if let (Some(a), Some(b), Some(c)) = (vertices[a], vertices[b], vertices[c]) {
                    clipped_triangle([a, b, c], &mut output);
                }
            }
        }
    }
    Ok(output)
}

/// GPU-owned image. Drop to release resources; fetch it once and rebuild geometry as the view changes.
pub struct WgpuWmsImage {
    two_d: bool,
    has_transparency: bool,
    bounds: BoundingBox,
    wrapped_extent: Option<WrappedWmsExtentDegrees>,
    patch_u_ranges: Option<Box<[[f64; 2]]>>,
    options: WmsMeshOptions,
    terrain_surface_offset_meters: f64,
    bind_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    vertex_count: u32,
}

fn create_wms_gpu_resources(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &WgpuGpuPipeline,
    pixels: &[u8],
    width: u32,
    height: u32,
    vertices: &[RasterVertex],
) -> Result<(wgpu::BindGroup, wgpu::Buffer, u32), WmsRenderError> {
    let expected = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| invalid("WMS image dimensions overflow RGBA byte length"))?;
    if u64::try_from(pixels.len())
        .map_err(|_| invalid("WMS image byte length exceeds address space"))?
        != expected
    {
        return Err(invalid("WMS image is not packed RGBA8"));
    }
    if width == 0
        || height == 0
        || width > device.limits().max_texture_dimension_2d
        || height > device.limits().max_texture_dimension_2d
    {
        return Err(invalid("WMS image dimensions exceed GPU texture limits"));
    }
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("WMS image/atlas"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let bytes_per_row = width
        .checked_mul(4)
        .ok_or_else(|| invalid("WMS row byte length overflows"))?;
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: Some(height),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("WMS image bind group"),
        layout: &pipeline.raster_bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&pipeline.raster_sampler),
            },
        ],
    });
    let vertex_count = u32::try_from(vertices.len())
        .map_err(|_| invalid("WMS mesh vertex count exceeds GPU draw limits"))?;
    Ok((
        bind_group,
        WgpuWmsImage::buffer(device, vertices),
        vertex_count,
    ))
}

impl WgpuWmsImage {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &WgpuGpuPipeline,
        image: &MapImage,
        controller: &NativeController,
        options: WmsMeshOptions,
    ) -> Result<Self, WmsRenderError> {
        Self::new_with_surface_offset(device, queue, pipeline, image, controller, options, 0.0)
    }

    /// Creates an unwrapped WMS image with a bounded, render-only terrain
    /// surface offset. The offset is not applied to the imagery or source data.
    ///
    /// # Errors
    /// Returns an error if image dimensions, texture data, geometry or offset
    /// validation fails.
    pub fn new_with_surface_offset(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &WgpuGpuPipeline,
        image: &MapImage,
        controller: &NativeController,
        options: WmsMeshOptions,
        terrain_surface_offset_meters: f64,
    ) -> Result<Self, WmsRenderError> {
        if image.crs != image.bounds.crs {
            return Err(invalid("WMS image CRS differs from its bounds"));
        }
        let width = image.width.get();
        let height = image.height.get();
        let vertices = build_wms_mesh_with_surface_offset(
            image.bounds,
            controller,
            options,
            terrain_surface_offset_meters,
        )?;
        let (bind_group, vertex_buffer, vertex_count) = create_wms_gpu_resources(
            device,
            queue,
            pipeline,
            &image.pixels,
            width,
            height,
            &vertices,
        )?;
        Ok(Self {
            two_d: controller.view_mode == "2D",
            has_transparency: image.pixels.chunks_exact(4).any(|rgba| rgba[3] < 255),
            bounds: image.bounds,
            wrapped_extent: None,
            patch_u_ranges: None,
            options,
            terrain_surface_offset_meters,
            bind_group,
            vertex_buffer,
            vertex_count,
        })
    }

    /// Creates a WMS atlas image already fetched/composed from two ordered EPSG:4326 patches.
    pub fn new_wrapped(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &WgpuGpuPipeline,
        image: &WmsAtlasImage,
        controller: &NativeController,
        options: WmsMeshOptions,
    ) -> Result<Self, WmsRenderError> {
        if image.width.get() > 16_384
            || image.height.get() > 16_384
            || image.patch_u_ranges.is_empty()
            || image.patch_u_ranges.len() > 2
        {
            return Err(invalid(
                "WMS atlas dimensions/patch count exceed supported limits",
            ));
        }
        let patches = build_wms_mesh_for_wrapped_extent(image.extent, controller, options)?;
        if patches.len() != image.patch_u_ranges.len() {
            return Err(invalid(
                "WMS atlas patch ranges do not match geometry patches",
            ));
        }
        let mut vertices = Vec::new();
        let vertex_capacity = patches
            .iter()
            .try_fold(0_usize, |sum, patch| sum.checked_add(patch.vertices.len()))
            .ok_or_else(|| invalid("WMS atlas geometry vertex count overflows"))?;
        vertices
            .try_reserve_exact(vertex_capacity)
            .map_err(|error| invalid(&format!("cannot allocate WMS atlas geometry: {error}")))?;
        for (mut patch, atlas_range) in patches.into_iter().zip(image.patch_u_ranges.iter()) {
            let geometry_range = patch.u_range;
            if !atlas_range[0].is_finite()
                || !atlas_range[1].is_finite()
                || atlas_range[0] < 0.0
                || atlas_range[0] >= atlas_range[1]
                || atlas_range[1] > 1.0
            {
                return Err(invalid(
                    "WMS atlas U ranges must be finite, ordered and within [0,1]",
                ));
            }
            let geometry_span = geometry_range[1] - geometry_range[0];
            if geometry_span <= 0.0 {
                return Err(invalid("WMS geometry U range is degenerate"));
            }
            for vertex in &mut patch.vertices {
                let local_u = (f64::from(vertex.tex_coords[0]) - geometry_range[0]) / geometry_span;
                vertex.tex_coords[0] =
                    (atlas_range[0] + local_u * (atlas_range[1] - atlas_range[0])) as f32;
            }
            vertices.extend(patch.vertices);
        }
        let first_patch = split_wms_antimeridian_extent(image.extent)?
            .into_iter()
            .next()
            .ok_or_else(|| invalid("WMS wrapped extent has no geometry patches"))?;
        let (bind_group, vertex_buffer, vertex_count) = create_wms_gpu_resources(
            device,
            queue,
            pipeline,
            &image.pixels,
            image.width.get(),
            image.height.get(),
            &vertices,
        )?;
        Ok(Self {
            two_d: controller.view_mode == "2D",
            has_transparency: image.pixels.chunks_exact(4).any(|rgba| rgba[3] < 255),
            bounds: first_patch.bounds,
            wrapped_extent: Some(image.extent),
            patch_u_ranges: Some(image.patch_u_ranges.to_vec().into_boxed_slice()),
            options,
            terrain_surface_offset_meters: 0.0,
            bind_group,
            vertex_buffer,
            vertex_count,
        })
    }

    fn buffer(device: &wgpu::Device, vertices: &[RasterVertex]) -> wgpu::Buffer {
        // wgpu requires a nonzero buffer even when unknown terrain hides the entire image.
        let empty = [RasterVertex {
            position: [0.0; 3],
            tex_coords: [0.0; 2],
        }];
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("WMS mesh"),
            contents: bytemuck::cast_slice(if vertices.is_empty() {
                &empty
            } else {
                vertices
            }),
            usage: wgpu::BufferUsages::VERTEX,
        })
    }

    pub fn rebuild(
        &mut self,
        device: &wgpu::Device,
        controller: &NativeController,
    ) -> Result<(), WmsRenderError> {
        self.rebuild_with_surface_offset(device, controller, self.terrain_surface_offset_meters)
    }

    /// Rebuilds an unwrapped or wrapped WMS image with an explicit render-only
    /// terrain offset. Wrapped antimeridian atlases currently require zero bias.
    pub fn rebuild_with_surface_offset(
        &mut self,
        device: &wgpu::Device,
        controller: &NativeController,
        terrain_surface_offset_meters: f64,
    ) -> Result<(), WmsRenderError> {
        let vertices = if let Some(extent) = self.wrapped_extent {
            if terrain_surface_offset_meters != 0.0 {
                return Err(invalid(
                    "surface offset is not supported for wrapped WMS atlases",
                ));
            }
            let patches = build_wms_mesh_for_wrapped_extent(extent, controller, self.options)?;
            let ranges = self
                .patch_u_ranges
                .as_deref()
                .ok_or_else(|| invalid("wrapped WMS image is missing atlas U ranges"))?;
            if patches.len() != ranges.len() {
                return Err(invalid("wrapped WMS atlas ranges changed patch count"));
            }
            let mut vertices = Vec::new();
            for (mut patch, range) in patches.into_iter().zip(ranges) {
                let span = patch.u_range[1] - patch.u_range[0];
                if span <= 0.0 {
                    return Err(invalid("wrapped WMS geometry has degenerate U range"));
                }
                for vertex in &mut patch.vertices {
                    let local_u = (f64::from(vertex.tex_coords[0]) - patch.u_range[0]) / span;
                    vertex.tex_coords[0] = (range[0] + local_u * (range[1] - range[0])) as f32;
                }
                vertices.extend(patch.vertices);
            }
            vertices
        } else {
            build_wms_mesh_with_surface_offset(
                self.bounds,
                controller,
                self.options,
                terrain_surface_offset_meters,
            )?
        };
        self.vertex_buffer = Self::buffer(device, &vertices);
        self.vertex_count = u32::try_from(vertices.len())
            .map_err(|_| invalid("WMS mesh vertex count exceeds GPU draw limits"))?;
        self.two_d = controller.view_mode == "2D";
        self.terrain_surface_offset_meters = terrain_surface_offset_meters;
        Ok(())
    }

    /// Draw inside the same color render pass used by `render_raster_tiles`.
    ///
    /// For partially transparent pixels, draw opaque world geometry **before**
    /// this image so the translucent pass blends over its existing color.
    /// Draw further translucent layers in the intended back-to-front order.
    /// This uses ordered alpha blending, not order-independent transparency;
    /// an opaque draw submitted afterward can overwrite the blended color.
    pub fn render<'a>(&'a self, pipeline: &'a WgpuGpuPipeline, pass: &mut wgpu::RenderPass<'a>) {
        if self.vertex_count == 0 {
            return;
        }
        pass.set_bind_group(0, &pipeline.bind_group, &[]);
        pass.set_bind_group(1, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        if !self.two_d && self.has_transparency {
            // Filtered alpha at even a 0/255 texel boundary is fractional.
            // Write depth only where the *sampled* fragment is fully opaque;
            // blend fractional fragments afterward without changing depth.
            pass.set_pipeline(&pipeline.raster_wms_opaque_pipeline);
            pass.draw(0..self.vertex_count, 0..1);
            pass.set_pipeline(&pipeline.raster_translucent_pipeline);
        } else if self.two_d {
            pass.set_pipeline(&pipeline.raster_2d_pipeline);
        } else {
            pass.set_pipeline(&pipeline.raster_pipeline);
        }
        pass.draw(0..self.vertex_count, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_provider::{
        ogc::{NativeOgcClient, OgcTransport},
        sources::{WmsMapSource, WmsWrappedMapSource, WmsWrappedMapSourceConfig},
        NativeMapDataError,
    };
    use olayer_core::terrain::RgbElevationEncoding;
    use olayer_core::terrain::{ElevationGrid, ElevationGridCrs};
    use olayer_map_core::{CoordinateReferenceSystem, UrlParts};
    use std::{
        num::{NonZeroU32, NonZeroUsize},
        sync::{Arc, Mutex},
    };

    fn bounds() -> BoundingBox {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../../tests/fixtures/wms/scene.json"))
                .unwrap();
        let values = fixture["bounds"].as_array().unwrap();
        BoundingBox::new(
            values[0].as_f64().unwrap(),
            values[1].as_f64().unwrap(),
            values[2].as_f64().unwrap(),
            values[3].as_f64().unwrap(),
            CoordinateReferenceSystem::epsg(4326).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn noaa_25d_wms_and_terrain_edges_follow_their_bounded_lattices() {
        use olayer_core::geodesy::ellipsoid::Ellipsoid;
        use olayer_core::projections::WebMercator;

        let bounds = BoundingBox::new(
            -25.0,
            49.99583333333334,
            -24.9,
            50.10416666666667,
            CoordinateReferenceSystem::epsg(4326).unwrap(),
        )
        .unwrap();
        let mut controller =
            NativeController::new(50.05_f64.to_radians(), (-24.95_f64).to_radians()).unwrap();
        controller.projection = Box::new(WebMercator::new(Ellipsoid::wgs84()).unwrap());
        controller.view_mode = "2.5D".into();
        controller.camera.center.height = -3_446.169;
        controller.camera.viewport_base_meters = 50_000.0;
        controller.camera.aspect_ratio = 1280.0 / 720.0;
        controller.camera.pitch = 35.0_f64.to_radians();
        let dx = (bounds.max_x - bounds.min_x) / 24.0;
        let dy = (bounds.max_y - bounds.min_y) / 26.0;
        let node_bounds = [
            (bounds.min_x + dx / 2.0).to_radians(),
            (bounds.min_y + dy / 2.0).to_radians(),
            (bounds.max_x - dx / 2.0).to_radians(),
            (bounds.max_y - dy / 2.0).to_radians(),
        ];
        controller.terrain.load_elevation_grid(
            "noaa-edge-fixture".into(),
            ElevationGrid::new(
                ElevationGridCrs::Geographic,
                node_bounds,
                24,
                26,
                vec![-3_446.169; 24 * 26].into_boxed_slice(),
                None,
            )
            .unwrap(),
        );
        let terrain = WgpuGpuPipeline::generate_terrain_vertices(&controller, 1.0);
        let wms = build_wms_mesh_with_surface_offset(
            bounds,
            &controller,
            WmsMeshOptions {
                subdivisions: 32,
                drape_terrain: true,
            },
            25.0,
        )
        .unwrap();
        assert!(!terrain.is_empty() && !wms.is_empty());
        let matrix = controller
            .camera
            .get_25d_view_proj_matrix(controller.projection.as_ref())
            .unwrap();
        let envelope = |vertices: Vec<[f32; 3]>| {
            vertices.into_iter().fold(
                [
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                ],
                |mut edges, position| {
                    let p = position.map(f64::from);
                    let coordinate = |row: usize| {
                        f64::from(matrix[row]) * p[0]
                            + f64::from(matrix[row + 4]) * p[1]
                            + f64::from(matrix[row + 8]) * p[2]
                            + f64::from(matrix[row + 12])
                    };
                    let w = coordinate(3);
                    assert!(w.is_finite() && w > 0.0);
                    let x = (coordinate(0) / w + 1.0) * 640.0;
                    let y = (1.0 - coordinate(1) / w) * 360.0;
                    edges[0] = edges[0].min(x);
                    edges[1] = edges[1].min(y);
                    edges[2] = edges[2].max(x);
                    edges[3] = edges[3].max(y);
                    edges
                },
            )
        };
        let terrain_box = envelope(
            terrain
                .iter()
                .filter(|vertex| vertex.terrain_known > 0.5)
                .map(|vertex| vertex.position)
                .collect(),
        );
        let wms_box = envelope(wms.iter().map(|vertex| vertex.position).collect());
        // PixelIsArea edges lie half a 24x26 source cell beyond the node
        // domain. The independent 32-cell terrain/WMS lattices may each lose
        // an additional boundary cell when any sampled corner is unknown.
        // Project the actual retained triangles at the fixed 1280x720 camera:
        // their envelopes predict the independently captured client edges
        // (terrain x~519..761, y~187..495; WMS x~510..770, y~181..499).
        for (edges, expected) in [
            (terrain_box, [519.14, 186.66, 760.86, 495.37]),
            (wms_box, [510.15, 180.82, 769.84, 499.40]),
        ] {
            for (actual, expected) in edges.into_iter().zip(expected) {
                assert!(
                    (actual - expected).abs() < 2.0,
                    "projected fixture edge changed: actual={edges:?}, expected={expected:?}"
                );
            }
        }
        for (terrain_edge, wms_edge) in terrain_box.into_iter().zip(wms_box) {
            assert!(
                (terrain_edge - wms_edge).abs() < 10.0,
                "projected edge difference exceeds the fixed fixture's cell/lattice inset: terrain={terrain_box:?}, wms={wms_box:?}"
            );
        }
    }

    #[test]
    fn antimeridian_splitter_matches_shared_patch_and_uv_fixture() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/wms/antimeridian.json"
        ))
        .unwrap();
        for (input_name, output_name) in [
            ("crossing", "crossingPatches"),
            ("westEndpoint", "westEndpointPatches"),
            ("eastEndpoint", "eastEndpointPatches"),
            ("nonCrossing", "nonCrossingPatches"),
        ] {
            let input = &fixture[input_name];
            let extent = WrappedWmsExtentDegrees {
                west: input["west"].as_f64().unwrap(),
                south: input["south"].as_f64().unwrap(),
                east: input["east"].as_f64().unwrap(),
                north: input["north"].as_f64().unwrap(),
            };
            let patches = split_wms_antimeridian_extent(extent).unwrap();
            let expected = fixture[output_name].as_array().unwrap();
            assert_eq!(patches.len(), expected.len());
            for (patch, expected) in patches.iter().zip(expected) {
                let bounds = expected["bounds"].as_array().unwrap();
                assert_eq!(
                    [
                        patch.bounds.min_x,
                        patch.bounds.min_y,
                        patch.bounds.max_x,
                        patch.bounds.max_y
                    ],
                    [
                        bounds[0].as_f64().unwrap(),
                        bounds[1].as_f64().unwrap(),
                        bounds[2].as_f64().unwrap(),
                        bounds[3].as_f64().unwrap()
                    ]
                );
                assert_eq!(
                    patch.u_range,
                    [
                        expected["uRange"][0].as_f64().unwrap(),
                        expected["uRange"][1].as_f64().unwrap()
                    ]
                );
                assert!(patch.bounds.min_x < patch.bounds.max_x);
                assert!(patch.u_range[0] < patch.u_range[1]);
            }
        }
        let degenerate = &fixture["degenerate"];
        assert!(split_wms_antimeridian_extent(WrappedWmsExtentDegrees {
            west: degenerate["west"].as_f64().unwrap(),
            south: degenerate["south"].as_f64().unwrap(),
            east: degenerate["east"].as_f64().unwrap(),
            north: degenerate["north"].as_f64().unwrap(),
        })
        .is_err());
    }

    #[test]
    fn wrapped_meshes_keep_ordered_geometry_and_atlas_uv_ranges() {
        let mut controller = NativeController::new(0.0, std::f64::consts::PI).unwrap();
        controller.view_mode = "3D".to_string();
        let patches = build_wms_mesh_for_wrapped_extent(
            WrappedWmsExtentDegrees {
                west: 170.0,
                south: -10.0,
                east: -170.0,
                north: 10.0,
            },
            &controller,
            WmsMeshOptions {
                subdivisions: 2,
                drape_terrain: false,
            },
        )
        .unwrap();
        assert_eq!(patches.len(), 2);
        for (patch, expected_range) in patches.iter().zip([[0.0, 0.5], [0.5, 1.0]]) {
            assert!(patch.bounds.min_x < patch.bounds.max_x);
            assert_eq!(patch.u_range, expected_range);
            assert!(patch.vertices.iter().all(|vertex| {
                vertex.tex_coords[0] >= expected_range[0] as f32 - 1.0e-6
                    && vertex.tex_coords[0] <= expected_range[1] as f32 + 1.0e-6
                    && vertex
                        .position
                        .iter()
                        .all(|coordinate| coordinate.is_finite())
            }));
        }
    }

    #[test]
    fn wrapped_mesh_build_reuses_the_antimeridian_elevation_row() {
        let mut controller = NativeController::new(0.0, std::f64::consts::PI).unwrap();
        controller.view_mode = "2.5D".into();
        let mut sampled = std::collections::HashSet::new();
        let patches = build_wms_mesh_for_wrapped_extent_with_elevation(
            WrappedWmsExtentDegrees {
                west: 170.0,
                south: -10.0,
                east: -170.0,
                north: 10.0,
            },
            &controller,
            WmsMeshOptions {
                subdivisions: 1,
                drape_terrain: true,
            },
            |lat, lon| {
                sampled.insert((lat.to_bits(), lon.to_bits()));
                Some(0.0)
            },
        )
        .unwrap();
        assert_eq!(patches.len(), 2);
        // Two 2x2 patch lattices have eight queries, with the two seam vertices shared.
        assert_eq!(sampled.len(), 6);
    }

    #[test]
    #[ignore = "requires a headless WGPU adapter; run explicitly with --ignored"]
    fn wrapped_wms_atlas_renders_continuous_pixels_on_both_longitude_sides() {
        pollster::block_on(async {
            let instance = wgpu::Instance::default();
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .expect("headless WGPU adapter");
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor::default(), None)
                .await
                .unwrap();
            let pipeline = WgpuGpuPipeline::new(&device, wgpu::TextureFormat::Rgba8Unorm);
            let urls = Arc::new(Mutex::new(Vec::new()));
            let atlas = WmsWrappedMapSource::new(
                NativeOgcClient::new(
                    FixtureTransport(urls.clone()),
                    NonZeroUsize::new(4096).unwrap(),
                ),
                WmsWrappedMapSourceConfig {
                    endpoint: UrlParts::new("https://fixture.test", "wms"),
                    layer: "quadrants".into(),
                    extent: WrappedWmsExtentDegrees {
                        west: 170.0,
                        south: -10.0,
                        east: -170.0,
                        north: 10.0,
                    },
                    width: 4,
                    height: 2,
                    format: olayer_map_core::ImageFormat::Png,
                },
            )
            .fetch()
            .unwrap();
            assert_eq!(urls.lock().unwrap().len(), 2);
            let mut controller = NativeController::new(0.0, std::f64::consts::PI).unwrap();
            controller.view_mode = "2D".into();
            controller.camera.viewport_base_meters = 2_400_000.0;
            controller.camera.zoom = 1.0;
            let image = WgpuWmsImage::new_wrapped(
                &device,
                &queue,
                &pipeline,
                &atlas,
                &controller,
                WmsMeshOptions {
                    subdivisions: 16,
                    drape_terrain: false,
                },
            )
            .unwrap();
            let matrix = controller
                .camera
                .get_2d_view_proj_matrix(controller.projection.as_ref())
                .unwrap();
            queue.write_buffer(&pipeline.uniform_buffer, 0, bytemuck::cast_slice(&matrix));
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("wrapped WMS atlas pixel fixture"),
                size: wgpu::Extent3d {
                    width: 128,
                    height: 128,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("wrapped WMS atlas readback"),
                size: 128 * 128 * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let view = target.create_view(&Default::default());
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                image.render(&pipeline, &mut pass);
            }
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::ImageCopyBuffer {
                    buffer: &readback,
                    layout: wgpu::ImageDataLayout {
                        offset: 0,
                        bytes_per_row: Some(512),
                        rows_per_image: Some(128),
                    },
                },
                wgpu::Extent3d {
                    width: 128,
                    height: 128,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit(Some(encoder.finish()));
            let (send, receive) = std::sync::mpsc::channel();
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = send.send(result);
                });
            device.poll(wgpu::Maintain::Wait);
            receive.recv().unwrap().unwrap();
            let pixels = readback.slice(..).get_mapped_range();
            for (lon_deg, expected) in [
                (172.5_f64, [255, 0, 0]),
                (177.5, [0, 255, 0]),
                (-177.5, [255, 0, 0]),
                (-172.5, [0, 255, 0]),
            ] {
                let coordinate = LatLon::new(5_f64.to_radians(), lon_deg.to_radians(), 0.0);
                let (x, y) = controller.projection.project(&coordinate).unwrap();
                let clip_x = matrix[0] * x as f32 + matrix[4] * y as f32 + matrix[12];
                let clip_y = matrix[1] * x as f32 + matrix[5] * y as f32 + matrix[13];
                let clip_w = matrix[3] * x as f32 + matrix[7] * y as f32 + matrix[15];
                let px =
                    (((clip_x / clip_w + 1.0) * 0.5 * 128.0).floor() as i32).clamp(0, 127) as usize;
                let py =
                    (((1.0 - clip_y / clip_w) * 0.5 * 128.0).floor() as i32).clamp(0, 127) as usize;
                let offset = py * 512 + px * 4;
                for channel in 0..3 {
                    assert!(
                        (i32::from(pixels[offset + channel]) - expected[channel]).abs() < 40,
                        "lon {lon_deg}: expected atlas color {expected:?}, got [{}, {}, {}]",
                        pixels[offset],
                        pixels[offset + 1],
                        pixels[offset + 2]
                    );
                }
            }
        });
    }

    fn controller() -> NativeController {
        let controller = NativeController::new(0.0, 0.0).unwrap();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../../tests/fixtures/wms/scene.json"))
                .unwrap();
        let rgba: Vec<u8> = fixture["rgbaTerrain"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u8)
            .collect();
        controller
            .terrain
            .load_rgb_tile(
                0,
                0,
                0,
                2,
                2,
                &rgba.repeat(4),
                RgbElevationEncoding::MapboxRgb,
            )
            .unwrap();
        controller
    }

    struct FixtureTransport(Arc<Mutex<Vec<String>>>);
    impl OgcTransport for FixtureTransport {
        fn get(&self, url: &str) -> Result<Vec<u8>, NativeMapDataError> {
            self.0.lock().unwrap().push(url.to_owned());
            Ok(include_bytes!("../../../../tests/fixtures/wms/quadrants.png").to_vec())
        }
    }
    fn source(urls: Arc<Mutex<Vec<String>>>, width: u32) -> WmsMapSource<FixtureTransport> {
        WmsMapSource::new(
            NativeOgcClient::new(FixtureTransport(urls), NonZeroUsize::new(4096).unwrap()),
            UrlParts::new("https://fixture.test", "wms"),
            "quadrants",
            bounds().crs,
            bounds(),
            NonZeroU32::new(width).unwrap(),
            NonZeroU32::new(2).unwrap(),
        )
    }

    #[test]
    fn wms_fixture_flows_from_transport_to_all_three_display_dimensions() {
        let urls = Arc::new(Mutex::new(Vec::new()));
        let image = source(urls.clone(), 2).fetch().unwrap();
        assert_eq!(&image.pixels[0..4], &[255, 0, 0, 255]);
        let mut controller = controller();
        controller.camera.pitch = 0.0;
        let options = WmsMeshOptions {
            subdivisions: 2,
            drape_terrain: true,
        };
        let planar = build_wms_mesh(image.bounds, &controller, options).unwrap();
        assert_eq!(planar.len(), 24);
        assert_eq!(planar[0].tex_coords, [0.0, 0.0]);
        assert_eq!(planar[1].tex_coords, [0.0, 0.5]);
        assert!(planar[0].position[0] < 0.0 && planar[0].position[1] > 0.0);
        assert_eq!(planar[0].position[2], 0.0);
        controller.view_mode = "2.5D".into();
        let terrain = build_wms_mesh(image.bounds, &controller, options).unwrap();
        assert!((terrain[0].position[2] - 500.0).abs() < 0.1);
        let lifted_options = WmsMeshOptions { ..options };
        let lifted =
            build_wms_mesh_with_surface_offset(image.bounds, &controller, lifted_options, 2.0)
                .unwrap();
        assert!(
            (f64::from(lifted[0].position[2]) - f64::from(terrain[0].position[2]) - 2.0).abs()
                < 0.01
        );
        controller.view_mode = "3D".into();
        let globe = build_wms_mesh(image.bounds, &controller, options).unwrap();
        let expected = lla_to_ecef(
            &LatLon::new(1.0f64.to_radians(), -2.0f64.to_radians(), 500.0),
            &Ellipsoid::wgs84(),
        );
        for (actual, expected) in globe[0]
            .position
            .iter()
            .zip([expected.x, expected.y, expected.z])
        {
            assert!((f64::from(*actual) - expected).abs() < 0.5);
        }
        let globe_lifted =
            build_wms_mesh_with_surface_offset(image.bounds, &controller, lifted_options, 2.0)
                .unwrap();
        let surface = lla_to_ecef(
            &LatLon::new(1.0f64.to_radians(), -2.0f64.to_radians(), 502.0),
            &Ellipsoid::wgs84(),
        );
        for (actual, expected) in globe_lifted[0]
            .position
            .iter()
            .zip([surface.x, surface.y, surface.z])
        {
            assert!((f64::from(*actual) - expected).abs() < 0.5);
        }
        let requested = urls.lock().unwrap();
        assert_eq!(requested.len(), 1);
        assert!(requested[0].contains("BBOX=-1%2C-2%2C1%2C2"));
    }

    #[test]
    fn unknown_ground_leaves_holes_and_never_becomes_sea_level() {
        let mut controller = NativeController::new(0.0, 0.0).unwrap();
        controller.view_mode = "2.5D".into();
        let options = WmsMeshOptions {
            drape_terrain: true,
            ..Default::default()
        };
        assert!(build_wms_mesh(bounds(), &controller, options)
            .unwrap()
            .is_empty());
        assert!(build_mesh(bounds(), &controller, options, 0.0, |_, _| Some(f64::NAN)).is_err());
    }

    #[test]
    fn terrain_surface_offset_is_bounded_finite_and_only_lifts_draped_meshes() {
        let mut controller = controller();
        controller.view_mode = "2.5D".into();
        for invalid_offset in [-1.0, f64::NAN, f64::INFINITY, 10_001.0] {
            assert!(build_wms_mesh_with_surface_offset(
                bounds(),
                &controller,
                WmsMeshOptions::default(),
                invalid_offset,
            )
            .is_err());
        }
        let overlay_offset = WmsMeshOptions {
            drape_terrain: false,
            ..Default::default()
        };
        let flat =
            build_wms_mesh_with_surface_offset(bounds(), &controller, overlay_offset, 2.0).unwrap();
        assert!(flat.iter().all(|vertex| vertex.position[2] == 0.0));
        let draped = WmsMeshOptions {
            drape_terrain: true,
            ..Default::default()
        };
        let terrain =
            build_wms_mesh_with_surface_offset(bounds(), &controller, draped, 2.0).unwrap();
        assert!(terrain.iter().all(|vertex| vertex.position[2] > 0.0));
    }

    #[test]
    fn globe_mesh_clips_horizon_and_accounts_for_camera_attitude() {
        let mut controller = controller();
        controller.view_mode = "3D".into();
        controller.camera.pitch = 0.0;
        let far = BoundingBox::new(170.0, -1.0, 175.0, 1.0, bounds().crs).unwrap();
        assert!(build_wms_mesh(far, &controller, WmsMeshOptions::default())
            .unwrap()
            .is_empty());
        let edge = BoundingBox::new(65.0, -1.0, 85.0, 1.0, bounds().crs).unwrap();
        let visible = build_wms_mesh(edge, &controller, WmsMeshOptions::default()).unwrap();
        assert!(!visible.is_empty());
        let tangent_x = A * A / (A + 15_000_000.0);
        assert!(visible
            .iter()
            .all(|v| f64::from(v.position[0]) >= tangent_x - 1.0));
        controller.camera.pitch = std::f64::consts::PI;
        assert!(
            build_wms_mesh(bounds(), &controller, WmsMeshOptions::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn rejects_misplaced_or_mismatched_images() {
        let controller = controller();
        assert!(build_wms_mesh(
            bounds(),
            &controller,
            WmsMeshOptions {
                subdivisions: 65,
                ..Default::default()
            }
        )
        .is_err());
        let mut invalid = bounds();
        invalid.min_x = -181.0;
        assert!(build_wms_mesh(invalid, &controller, WmsMeshOptions::default()).is_err());
        invalid = bounds();
        invalid.crs = CoordinateReferenceSystem::epsg(4978).unwrap();
        assert!(build_wms_mesh(invalid, &controller, WmsMeshOptions::default()).is_err());
        assert!(source(Arc::new(Mutex::new(Vec::new())), 3).fetch().is_err());
    }

    #[test]
    #[ignore = "requires a headless WGPU adapter; run explicitly with --ignored"]
    fn wms_image_renders_into_offscreen_pixels_in_all_modes() {
        pollster::block_on(async {
            let instance = wgpu::Instance::default();
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                })
                .await
                .expect("headless WGPU adapter");
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor::default(), None)
                .await
                .unwrap();
            let pipeline = WgpuGpuPipeline::new(&device, wgpu::TextureFormat::Rgba8Unorm);
            let urls = Arc::new(Mutex::new(Vec::new()));
            let image = source(urls.clone(), 2).fetch().unwrap();
            let mut controller = NativeController::new(0.0, 0.0).unwrap();
            // Exercise WCS decoding and installation before the actual GPU draw.
            let coverage = crate::decode_wcs_json_coverage(
                include_bytes!("../../../../tests/fixtures/wcs/elevation.json"),
                bounds(),
                olayer_map_core::CoverageSampleType::Float64,
                None,
            )
            .unwrap();
            crate::install_wcs_terrain(&controller.terrain, "wcs", coverage).unwrap();
            controller.camera.pitch = 0.0;
            controller.camera.viewport_base_meters = 600_000.0;
            let mut gpu_image = WgpuWmsImage::new(
                &device,
                &queue,
                &pipeline,
                &image,
                &controller,
                WmsMeshOptions {
                    drape_terrain: true,
                    ..Default::default()
                },
            )
            .unwrap();
            for mode in ["2D", "2.5D", "3D"] {
                controller.view_mode = mode.into();
                controller.camera.zoom = if mode == "3D" { 20.0 } else { 1.0 };
                controller.camera.pitch = if mode == "2.5D" { 0.4 } else { 0.0 };
                gpu_image.rebuild(&device, &controller).unwrap();
                let matrix = match mode {
                    "3D" => controller.camera.get_3d_view_proj_matrix().unwrap(),
                    "2.5D" => controller
                        .camera
                        .get_25d_view_proj_matrix(controller.projection.as_ref())
                        .unwrap(),
                    _ => controller
                        .camera
                        .get_2d_view_proj_matrix(controller.projection.as_ref())
                        .unwrap(),
                };
                queue.write_buffer(&pipeline.uniform_buffer, 0, bytemuck::cast_slice(&matrix));
                let target = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("WMS offscreen test"),
                    size: wgpu::Extent3d {
                        width: 64,
                        height: 64,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let readback = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: 64 * 256,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                let mut encoder = device.create_command_encoder(&Default::default());
                let view = target.create_view(&Default::default());
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    gpu_image.render(&pipeline, &mut pass);
                }
                encoder.copy_texture_to_buffer(
                    target.as_image_copy(),
                    wgpu::ImageCopyBuffer {
                        buffer: &readback,
                        layout: wgpu::ImageDataLayout {
                            offset: 0,
                            bytes_per_row: Some(256),
                            rows_per_image: Some(64),
                        },
                    },
                    wgpu::Extent3d {
                        width: 64,
                        height: 64,
                        depth_or_array_layers: 1,
                    },
                );
                queue.submit(Some(encoder.finish()));
                let (sender, receiver) = std::sync::mpsc::channel();
                readback
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, move |result| {
                        sender.send(result).unwrap()
                    });
                device.poll(wgpu::Maintain::Wait);
                receiver.recv().unwrap().unwrap();
                let pixels = readback.slice(..).get_mapped_range();
                for (corner, [r, g, b]) in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]]
                    .into_iter()
                    .enumerate()
                {
                    assert!(
                        pixels.chunks(4).any(|p| (i32::from(p[0]) - r).abs() < 35
                            && (i32::from(p[1]) - g).abs() < 35
                            && (i32::from(p[2]) - b).abs() < 35),
                        "{mode}: missing corner color {corner}"
                    );
                }
            }
            assert_eq!(
                urls.lock().unwrap().len(),
                1,
                "switching dimensions must not refetch the image"
            );
        });
    }

    #[test]
    #[ignore = "requires a headless WGPU adapter; run explicitly with --ignored"]
    fn bathymetry_wms_renders_on_the_visible_globe_hemisphere() {
        pollster::block_on(async {
            let instance = wgpu::Instance::default();
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .expect("headless WGPU adapter");
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor::default(), None)
                .await
                .unwrap();
            let pipeline = WgpuGpuPipeline::with_depth(
                &device,
                wgpu::TextureFormat::Rgba8Unorm,
                Some(wgpu::TextureFormat::Depth32Float),
            );
            let mut controller =
                NativeController::new(50.05_f64.to_radians(), -24.95_f64.to_radians()).unwrap();
            controller.view_mode = "3D".into();
            controller.camera.zoom = 1000.0;
            controller.camera.aspect_ratio = 1.0;
            controller.camera.center.height = -3_400.0;
            let geographic_bounds = BoundingBox::new(
                -25.0,
                49.99583333333334,
                -24.9,
                50.10416666666667,
                CoordinateReferenceSystem::epsg(4326).unwrap(),
            )
            .unwrap();
            controller.terrain.load_elevation_grid(
                "test-bathymetry".into(),
                ElevationGrid::new(
                    ElevationGridCrs::Geographic,
                    [
                        geographic_bounds.min_x.to_radians(),
                        geographic_bounds.min_y.to_radians(),
                        geographic_bounds.max_x.to_radians(),
                        geographic_bounds.max_y.to_radians(),
                    ],
                    3,
                    3,
                    vec![-3_400.0; 9].into_boxed_slice(),
                    None,
                )
                .unwrap(),
            );
            let make_image = |rgba: [u8; 4]| MapImage {
                pixels: rgba.repeat(4).into_boxed_slice(),
                width: NonZeroU32::new(2).unwrap(),
                height: NonZeroU32::new(2).unwrap(),
                format: olayer_map_core::ImageFormat::Png,
                crs: geographic_bounds.crs,
                bounds: geographic_bounds,
            };
            let sea_level_image = make_image([0, 0, 255, 255]);
            let bathymetry_image = make_image([255, 0, 0, 255]);
            let sea_level = WgpuWmsImage::new(
                &device,
                &queue,
                &pipeline,
                &sea_level_image,
                &controller,
                WmsMeshOptions::default(),
            )
            .unwrap();
            let bathymetry = WgpuWmsImage::new_with_surface_offset(
                &device,
                &queue,
                &pipeline,
                &bathymetry_image,
                &controller,
                WmsMeshOptions {
                    subdivisions: 32,
                    drape_terrain: true,
                },
                25.0,
            )
            .unwrap();
            assert!(
                sea_level.vertex_count > 0,
                "sea-level WMS mesh should be visible"
            );
            assert!(
                bathymetry.vertex_count > 0,
                "bathymetry WMS mesh should be visible"
            );
            queue.write_buffer(
                &pipeline.uniform_buffer,
                0,
                bytemuck::cast_slice(&controller.camera.get_3d_view_proj_matrix().unwrap()),
            );
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("bathymetry WMS overlay depth regression"),
                size: wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let depth = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("bathymetry WMS overlay depth"),
                size: wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("bathymetry WMS overlay readback"),
                size: 64 * 64 * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let render = || {
                let mut encoder = device.create_command_encoder(&Default::default());
                {
                    let view = target.create_view(&Default::default());
                    let depth_view = depth.create_view(&Default::default());
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("bathymetry WMS overlay regression"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    sea_level.render(&pipeline, &mut pass);
                    bathymetry.render(&pipeline, &mut pass);
                }
                encoder.copy_texture_to_buffer(
                    target.as_image_copy(),
                    wgpu::ImageCopyBuffer {
                        buffer: &readback,
                        layout: wgpu::ImageDataLayout {
                            offset: 0,
                            bytes_per_row: Some(256),
                            rows_per_image: Some(64),
                        },
                    },
                    wgpu::Extent3d {
                        width: 64,
                        height: 64,
                        depth_or_array_layers: 1,
                    },
                );
                queue.submit(Some(encoder.finish()));
                let (sender, receiver) = std::sync::mpsc::channel();
                readback
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, move |result| {
                        sender.send(result).unwrap()
                    });
                device.poll(wgpu::Maintain::Wait);
                receiver.recv().unwrap().unwrap();
                let pixels = readback.slice(..).get_mapped_range();
                let result =
                    pixels
                        .chunks_exact(4)
                        .fold((0_usize, 0_usize), |(red, blue), rgba| {
                            (
                                red + usize::from(rgba[0] > 200 && rgba[2] < 20),
                                blue + usize::from(rgba[2] > 200 && rgba[0] < 20),
                            )
                        });
                drop(pixels);
                readback.unmap();
                result
            };
            let visible_pixels = render();
            assert!(
                visible_pixels.1 > 0,
                "sea-level imagery should cover part of the scene; red/blue={visible_pixels:?}"
            );
            assert!(
                visible_pixels.0 > 0,
                "3D bathymetry WMS must render visible red pixels; red/blue={visible_pixels:?}"
            );
        });
    }
}
