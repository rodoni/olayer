use olayer_core::geodesy::ellipsoid::Ellipsoid;
use olayer_core::projections::WebMercator;
use olayer_core::terrain::{ElevationGrid, ElevationGridCrs, TerrainEngine};
use olayer_map_core::Crs84LonLatBounds;
use olayer_native::map_provider::{
    ogc::{NativeOgcClient, OgcTransport, UreqTransport},
    wcs1_terrain::NoaaEtopoBedGeoidSource,
    NativeMapDataError,
};
use olayer_native::native_controller::NativeController;
use olayer_native::wgpu_cpu_vertex_pipeline::{project_lla_to_screen, ProjectionViewport};
use olayer_native::wgpu_gpu_pipeline::{TerrainStyle, WgpuGpuPipeline};
use std::{io::Cursor, num::NonZeroUsize};
use tiff::{
    encoder::{colortype, TiffEncoder},
    tags::Tag,
};

const KEYS: [u16; 24] = [
    1, 1, 0, 5, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326, 2051, 0, 1, 8901, 2054, 0, 1, 9102,
];

fn geotiff(value: f32, nodata: &str, north: f64, missing: bool) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut encoder = TiffEncoder::new(&mut cursor).unwrap();
        let mut image = encoder.new_image::<colortype::Gray32Float>(24, 26).unwrap();
        image
            .encoder()
            .write_tag(
                Tag::ModelPixelScaleTag,
                &[1.0 / 240.0_f64, 1.0 / 240.0, 0.0][..],
            )
            .unwrap();
        image
            .encoder()
            .write_tag(
                Tag::ModelTiepointTag,
                &[0.0_f64, 0.0, 0.0, -25.0, north, 0.0][..],
            )
            .unwrap();
        image
            .encoder()
            .write_tag(Tag::GeoKeyDirectoryTag, &KEYS[..])
            .unwrap();
        image.encoder().write_tag(Tag::GdalNodata, nodata).unwrap();
        let mut values = vec![value; 24 * 26];
        for row in 0..26_u8 {
            for column in 0..24_u8 {
                values[usize::from(row) * 24 + usize::from(column)] =
                    value + f32::from(row) * 0.5 + f32::from(column) * 0.125;
            }
        }
        if missing {
            values[13 * 24 + 12] = nodata.parse::<f32>().unwrap();
        }
        image.write_data(&values).unwrap();
    }
    cursor.into_inner()
}

struct PairTransport {
    bed: Vec<u8>,
    geoid: Vec<u8>,
    fail_geoid: bool,
}

impl OgcTransport for PairTransport {
    fn get(&self, url: &str) -> Result<Vec<u8>, NativeMapDataError> {
        assert!(url.contains("VERSION=1.0.0&COVERAGE=z&CRS=OGC%3ACRS84"));
        if url.contains("15s_geoid_netcdf") {
            if self.fail_geoid {
                return Err(NativeMapDataError::HttpRequestFailed);
            }
            Ok(self.geoid.clone())
        } else if url.contains("15s_bed_elev_netcdf") {
            Ok(self.bed.clone())
        } else {
            panic!("unexpected test source URL")
        }
    }
}

fn source(
    geoid_north: f64,
    geoid_missing: bool,
    fail_geoid: bool,
) -> NoaaEtopoBedGeoidSource<PairTransport> {
    source_with_tiepoints(50.10416666666667, geoid_north, geoid_missing, fail_geoid)
}

fn source_with_tiepoints(
    bed_north: f64,
    geoid_north: f64,
    geoid_missing: bool,
    fail_geoid: bool,
) -> NoaaEtopoBedGeoidSource<PairTransport> {
    let transport = PairTransport {
        bed: geotiff(-3510.0, "-3572.0", bed_north, false),
        geoid: geotiff(63.830875, "62.63285", geoid_north, geoid_missing),
        fail_geoid,
    };
    NoaaEtopoBedGeoidSource::new(
        NativeOgcClient::new(transport, NonZeroUsize::new(64 * 1024 * 1024).unwrap()),
        Crs84LonLatBounds::new(-25.0, 50.0, -24.9, 50.1).unwrap(),
        16,
        16,
    )
    .unwrap()
}

fn prior_grid(engine: &TerrainEngine) {
    let grid = ElevationGrid::new(
        ElevationGridCrs::Geographic,
        [
            -25.0_f64.to_radians(),
            49.9_f64.to_radians(),
            -24.8_f64.to_radians(),
            50.2_f64.to_radians(),
        ],
        2,
        2,
        vec![10.0; 4].into_boxed_slice(),
        None,
    )
    .unwrap();
    engine.load_elevation_grid("etopo".to_owned(), grid);
}

#[test]
fn paired_noaa_response_installs_actual_cell_center_grid() {
    let engine = TerrainEngine::new();
    source(50.10416666666667, false, false)
        .install(&engine, "etopo")
        .unwrap();
    let height = engine
        .get_elevation(50.04791666666667, -24.94791666666667)
        .unwrap();
    let expected = f64::from(-3510.0_f32 + 13.0 * 0.5 + 12.0 * 0.125)
        + f64::from(63.830875_f32 + 13.0 * 0.5 + 12.0 * 0.125);
    assert!((height - expected).abs() < 1e-5, "{height} vs {expected}");
    let first = engine.get_elevation(50.09791666666667, -24.99375).unwrap();
    let expected_first = f64::from(-3510.0_f32 + 0.625) + f64::from(63.830875_f32 + 0.625);
    assert!((first - expected_first).abs() < 1e-5);
    let between = engine
        .get_elevation(50.09791666666667, -24.991666666666667)
        .unwrap();
    let expected_next = f64::from(-3510.0_f32 + 0.75) + f64::from(63.830875_f32 + 0.75);
    assert!((between - (expected_first + expected_next) / 2.0).abs() < 1e-5);
    assert!(engine.get_elevation(50.1, -25.0).is_err());
}

#[test]
fn failed_pair_never_replaces_existing_terrain() {
    for (case, (north, missing, transport_failure)) in [
        (50.105, false, false),
        (50.10416666666667, true, false),
        (50.10416666666667, false, true),
    ]
    .into_iter()
    .enumerate()
    {
        let engine = TerrainEngine::new();
        prior_grid(&engine);
        let result = source(north, missing, transport_failure).install(&engine, "etopo");
        match case {
            0 => assert!(
                matches!(
                    &result,
                    Err(NativeMapDataError::InvalidTerrainData(message))
                        if message == "bed and geoid response grids do not coincide"
                ),
                "unexpected extent error: {result:?}"
            ),
            1 => assert!(
                matches!(
                    &result,
                    Err(NativeMapDataError::InvalidTerrainData(message))
                        if message == "paired response contains a missing or ambiguous sample"
                ),
                "unexpected NoData error: {result:?}"
            ),
            2 => assert!(
                matches!(&result, Err(NativeMapDataError::HttpRequestFailed)),
                "unexpected transport error: {result:?}"
            ),
            _ => unreachable!("the failure cases are listed above"),
        }
        assert!(
            (engine
                .get_elevation(50.04791666666667, -24.94791666666667)
                .unwrap()
                - 10.0)
                .abs()
                < 1e-9
        );
    }
}

#[test]
fn paired_responses_must_cover_request_without_more_than_one_pixel_overhang() {
    for north in [50.05, 50.15] {
        let engine = TerrainEngine::new();
        prior_grid(&engine);
        assert!(source_with_tiepoints(north, north, false, false)
            .install(&engine, "etopo")
            .is_err());
        let previous = engine
            .get_elevation(50.04791666666667, -24.94791666666667)
            .unwrap();
        assert!((previous - 10.0).abs() < 1e-9);
    }
}

#[test]
fn noaa_negative_terrain_generates_known_visible_25d_triangles() {
    let mut controller =
        NativeController::new(50.05_f64.to_radians(), -24.95_f64.to_radians()).unwrap();
    controller.view_mode = "2.5D".to_owned();
    controller.projection = Box::new(WebMercator::new(Ellipsoid::wgs84()).unwrap());
    controller.camera.viewport_base_meters = 1_000_000.0;
    controller.camera.zoom = 73.0;
    controller.camera.aspect_ratio = 1280.0 / 720.0;
    source(50.10416666666667, false, false)
        .install(&controller.terrain, "etopo")
        .unwrap();
    let vertices = WgpuGpuPipeline::generate_terrain_vertices(&controller, 1.0);
    let known = vertices
        .iter()
        .filter(|vertex| vertex.terrain_known == 1.0)
        .count();
    assert!(
        known > 0,
        "NOAA mesh must contain triangles with four known corners"
    );
    let matrix = controller
        .camera
        .get_25d_view_proj_matrix(controller.projection.as_ref())
        .unwrap();
    let (center_x, center_y) = controller
        .projection
        .project(&controller.camera.center)
        .unwrap();
    let center = vertices
        .iter()
        .filter(|vertex| vertex.terrain_known == 1.0)
        .min_by(|a, b| {
            let radius = |vertex: &olayer_native::wgpu_gpu_pipeline::TerrainVertex| {
                (f64::from(vertex.position[0]) - center_x)
                    .hypot(f64::from(vertex.position[1]) - center_y)
            };
            radius(a).total_cmp(&radius(b))
        })
        .unwrap();
    let [x, y, z] = center.position;
    let clip = [
        matrix[0] * x + matrix[4] * y + matrix[8] * z + matrix[12],
        matrix[1] * x + matrix[5] * y + matrix[9] * z + matrix[13],
        matrix[2] * x + matrix[6] * y + matrix[10] * z + matrix[14],
        matrix[3] * x + matrix[7] * y + matrix[11] * z + matrix[15],
    ];
    assert!(
        clip[3] > 0.0
            && clip[0].abs() <= clip[3]
            && clip[1].abs() <= clip[3]
            && (0.0..=1.0).contains(&((clip[2] + clip[3]) / (2.0 * clip[3]))),
        "known NOAA triangle vertex must be inside camera frustum: {clip:?}, known={known}"
    );
}

#[test]
fn high_zoom_globe_projects_local_bathymetry_but_culls_far_hemisphere() {
    let mut controller =
        NativeController::new(50.05_f64.to_radians(), -24.95_f64.to_radians()).unwrap();
    controller.view_mode = "3D".to_owned();
    controller.camera.zoom = 1000.0;
    controller.camera.center.height = -3446.0;
    let matrix = controller.camera.get_3d_view_proj_matrix().unwrap();
    let viewport = ProjectionViewport {
        view_mode: &controller.view_mode,
        camera: &controller.camera,
        projection: controller.projection.as_ref(),
        view_proj_matrix: &matrix,
        screen_size: egui::vec2(1280.0, 720.0),
    };
    assert!(project_lla_to_screen(
        controller.camera.center.lat,
        controller.camera.center.lon,
        -3446.0,
        &viewport
    )
    .is_some());
    assert!(project_lla_to_screen(
        controller.camera.center.lat,
        155.05_f64.to_radians(),
        0.0,
        &viewport
    )
    .is_none());
}

#[test]
#[ignore = "requires a headless WGPU adapter; run explicitly with --ignored"]
fn noaa_negative_terrain_produces_visible_offscreen_pixels() {
    for zoom in [73.0, 1000.0] {
        let visible = offscreen_noaa_visible_pixels(zoom);
        assert!(
            visible > 0,
            "NOAA negative terrain invisible at zoom {zoom}"
        );
    }
    let globe_visible = offscreen_noaa_visible_pixels_3d(1000.0);
    assert!(globe_visible > 0, "NOAA negative terrain invisible in 3D");
}

fn offscreen_noaa_visible_pixels_3d(zoom: f64) -> usize {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .expect("headless adapter");
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await
            .unwrap();
        let mut pipeline = WgpuGpuPipeline::with_depth(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            Some(wgpu::TextureFormat::Depth32Float),
        );
        let mut controller =
            NativeController::new(50.05_f64.to_radians(), -24.95_f64.to_radians()).unwrap();
        controller.view_mode = "3D".to_owned();
        controller.camera.zoom = zoom;
        controller.camera.aspect_ratio = 1.0;
        source(50.10416666666667, false, false)
            .install(&controller.terrain, "etopo")
            .unwrap();
        controller.camera.center.height = controller
            .terrain
            .get_elevation(
                controller.camera.center.lat.to_degrees(),
                controller.camera.center.lon.to_degrees(),
            )
            .unwrap();
        let matrix = controller.camera.get_3d_view_proj_matrix().unwrap();
        queue.write_buffer(&pipeline.uniform_buffer, 0, bytemuck::cast_slice(&matrix));
        pipeline.rebuild_terrain_buffers(&controller, &device, &queue, 1.0);
        pipeline.set_terrain_style(
            &queue,
            &TerrainStyle {
                mode: 0,
                min_elevation: -3600.0,
                max_elevation: -3000.0,
                aircraft_altitude: 0.0,
                light_azimuth_deg: 315.0,
                light_altitude_deg: 45.0,
                contour_interval: 0.0,
            },
        );
        let size = wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        };
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 64 * 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let color_view = color.create_view(&Default::default());
            let depth_view = depth.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("NOAA 3D bathymetry regression"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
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
            pipeline.render_terrain(&mut pass);
        }
        encoder.copy_texture_to_buffer(
            color.as_image_copy(),
            wgpu::ImageCopyBuffer {
                buffer: &readback,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(64),
                },
            },
            size,
        );
        queue.submit(Some(encoder.finish()));
        let (tx, rx) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
        device.poll(wgpu::Maintain::Wait);
        rx.recv().unwrap().unwrap();
        let visible = readback
            .slice(..)
            .get_mapped_range()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|rgba| rgba[0] != 0 || rgba[1] != 0 || rgba[2] != 0)
            .count();
        visible
    })
}

fn offscreen_noaa_visible_pixels(zoom: f64) -> usize {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .expect("headless adapter");
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await
            .unwrap();
        let mut pipeline = WgpuGpuPipeline::with_depth(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            Some(wgpu::TextureFormat::Depth32Float),
        );
        let mut controller =
            NativeController::new(50.05_f64.to_radians(), -24.95_f64.to_radians()).unwrap();
        controller.view_mode = "2.5D".to_owned();
        controller.projection = Box::new(WebMercator::new(Ellipsoid::wgs84()).unwrap());
        controller.camera.viewport_base_meters = 1_000_000.0;
        controller.camera.zoom = zoom;
        controller.camera.aspect_ratio = 1.0;
        source(50.10416666666667, false, false)
            .install(&controller.terrain, "etopo")
            .unwrap();
        controller.camera.center.height = controller
            .terrain
            .get_elevation(
                controller.camera.center.lat.to_degrees(),
                controller.camera.center.lon.to_degrees(),
            )
            .unwrap();
        let matrix = controller
            .camera
            .get_25d_view_proj_matrix(controller.projection.as_ref())
            .unwrap();
        queue.write_buffer(&pipeline.uniform_buffer, 0, bytemuck::cast_slice(&matrix));
        pipeline.rebuild_terrain_buffers(&controller, &device, &queue, 1.0);
        pipeline.set_terrain_style(
            &queue,
            &TerrainStyle {
                mode: 0,
                min_elevation: -3600.0,
                max_elevation: -3000.0,
                aircraft_altitude: 0.0,
                light_azimuth_deg: 315.0,
                light_altitude_deg: 45.0,
                contour_interval: 0.0,
            },
        );
        let size = wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        };
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 64 * 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let color_view = color.create_view(&Default::default());
            let depth_view = depth.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("NOAA bathymetry regression"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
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
            pipeline.render_terrain(&mut pass);
        }
        encoder.copy_texture_to_buffer(
            color.as_image_copy(),
            wgpu::ImageCopyBuffer {
                buffer: &readback,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(64),
                },
            },
            size,
        );
        queue.submit(Some(encoder.finish()));
        let (tx, rx) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
        device.poll(wgpu::Maintain::Wait);
        rx.recv().unwrap().unwrap();
        let bytes = readback.slice(..).get_mapped_range();
        let visible = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|rgba| rgba[0] != 0 || rgba[1] != 0 || rgba[2] != 0)
            .count();
        visible
    })
}

#[test]
#[ignore = "requires the live NOAA ETOPO2022 WCS 1.0 service"]
fn live_noaa_pair_installs_colocated_ellipsoidal_sample() {
    let client = NativeOgcClient::new(
        UreqTransport::new(
            ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(30))
                .redirects(0)
                .build(),
        ),
        NonZeroUsize::new(64 * 1024 * 1024).unwrap(),
    );
    let source = NoaaEtopoBedGeoidSource::new(
        client,
        Crs84LonLatBounds::new(-25.0, 50.0, -24.9, 50.1).unwrap(),
        16,
        16,
    )
    .unwrap();
    let engine = TerrainEngine::new();
    source.install(&engine, "etopo").unwrap();
    let height = engine
        .get_elevation(50.04791666666667, -24.94791666666667)
        .unwrap();
    assert!(
        (height - (-3510.0 + 63.830875396728516)).abs() < 0.02,
        "{height}"
    );
}
