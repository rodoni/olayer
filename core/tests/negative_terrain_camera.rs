use olayer_core::camera::CameraState;
use olayer_core::geodesy::{ellipsoid::Ellipsoid, lla_to_ecef, LatLon};
use olayer_core::projections::{Projection, WebMercator};

fn clip(matrix: &[f32; 16], point: [f32; 3]) -> [f32; 4] {
    std::array::from_fn(|row| {
        matrix[row] * point[0]
            + matrix[row + 4] * point[1]
            + matrix[row + 8] * point[2]
            + matrix[row + 12]
    })
}

#[test]
fn perspective_camera_targets_its_center_height_for_bathymetry() {
    let projection = WebMercator::new(Ellipsoid::wgs84()).unwrap();
    let center = LatLon::from_degrees(50.05, -24.95, 0.0);
    let camera = CameraState::with_attitude(
        center,
        1000.0,
        0.0,
        35.0_f64.to_radians(),
        0.0,
        1.0,
        1_000_000.0,
    );
    let mut bathymetry_camera = camera;
    bathymetry_camera.center.height = -3446.0;
    let (east, north) = projection.project(&center).unwrap();
    let east = east as f32;
    let north = north as f32;
    let sea_level = clip(
        &camera.get_25d_view_proj_matrix(&projection).unwrap(),
        [east, north, 0.0],
    );
    let sea_floor = clip(
        &bathymetry_camera
            .get_25d_view_proj_matrix(&projection)
            .unwrap(),
        [east, north, -3446.0],
    );
    for (at_sea, at_floor) in sea_level.into_iter().zip(sea_floor) {
        assert!(
            (at_sea - at_floor).abs() < 1.0,
            "focal height changed clip coordinates: {at_sea} vs {at_floor}"
        );
    }
}

#[test]
fn globe_camera_near_plane_keeps_local_bathymetry_visible_at_high_zoom() {
    let center = LatLon::from_degrees(50.05, -24.95, -3446.0);
    let position = lla_to_ecef(&center, &Ellipsoid::wgs84());
    for (heading, pitch, roll) in [(0.0, 0.0, 0.0), (0.35, 0.3, -0.2)] {
        let camera =
            CameraState::with_attitude(center, 1000.0, heading, pitch, roll, 1.0, 1_000_000.0);
        let clip = clip(
            &camera.get_3d_view_proj_matrix().unwrap(),
            [position.x as f32, position.y as f32, position.z as f32],
        );
        assert!(
            clip[3] > 0.0 && clip[2] >= -clip[3] && clip[2] <= clip[3],
            "bathymetry at high zoom must survive globe clipping: {clip:?}"
        );
        assert!(
            clip[0].abs() / clip[3] < 0.005 && clip[1].abs() / clip[3] < 0.005,
            "nonpolar focal point must remain centered under combined attitude: {clip:?}"
        );
    }
}

#[test]
fn globe_camera_rejects_zoom_beyond_representable_local_altitude() {
    let center = LatLon::from_degrees(50.05, -24.95, -3446.0);
    let camera = CameraState::with_attitude(center, 20_000.0, 0.0, 0.0, 0.0, 1.0, 1_000_000.0);
    assert!(matches!(
        camera.get_3d_view_proj_matrix(),
        Err(olayer_core::camera::CameraError::InvalidProjectionValue {
            name: "camera altitude"
        })
    ));
}
