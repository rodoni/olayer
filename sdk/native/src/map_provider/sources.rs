use super::decoders::{
    decode_wcs_json_coverage, decode_wcs_raster_coverage, decode_wcs_tiff_band_coverage,
    decode_wfs_feature_collection, decode_wms_image,
};
use super::ogc::NativeOgcClient;
use super::NativeMapDataError;
use olayer_core::terrain::TerrainEngine;
use olayer_map_core::{
    BoundingBox, CoordinateReferenceSystem, Coverage, CoverageSampleType, FeatureCollection,
    ImageFormat, MapImage, UrlParts, VectorFormat, WcsRequestBuilder, WfsBboxAxisOrder,
    WfsRequestBuilder, WmsRequestBuilder, WrappedGeographicExtentDegrees,
};
use std::{convert::TryFrom, num::NonZeroU32};

#[derive(Debug, Clone, PartialEq)]
pub struct WmsAtlasImage {
    pub pixels: Box<[u8]>,
    pub width: NonZeroU32,
    pub height: NonZeroU32,
    pub format: ImageFormat,
    pub extent: WrappedGeographicExtentDegrees,
    pub patch_u_ranges: Box<[[f64; 2]]>,
}

#[derive(Debug, Clone)]
pub struct WmsWrappedMapSourceConfig {
    pub endpoint: UrlParts,
    pub layer: String,
    pub extent: WrappedGeographicExtentDegrees,
    pub width: u32,
    pub height: u32,
    pub format: ImageFormat,
}

/// Fetches the two ordered WMS requests for a crossing extent and composes their RGBA8 rows into one atlas.
pub struct WmsWrappedMapSource<T> {
    client: NativeOgcClient<T>,
    config: WmsWrappedMapSourceConfig,
}

impl<T: super::ogc::OgcTransport> WmsWrappedMapSource<T> {
    pub fn new(client: NativeOgcClient<T>, config: WmsWrappedMapSourceConfig) -> Self {
        Self { client, config }
    }

    pub fn fetch(&self) -> Result<WmsAtlasImage, NativeMapDataError> {
        const MAX_DIMENSION: u32 = 8_192;
        const MAX_PIXELS: u64 = 16_777_216;
        let patches = self
            .config
            .extent
            .split_at_antimeridian()
            .map_err(|error| NativeMapDataError::OgcDecode(error.to_string()))?;
        if self.config.width == 0
            || self.config.height == 0
            || self.config.width > MAX_DIMENSION
            || self.config.height > MAX_DIMENSION
            || u64::from(self.config.width)
                .checked_mul(u64::from(self.config.height))
                .is_none_or(|pixels| pixels > MAX_PIXELS)
            || (patches.len() > 1
                && self.config.width < u32::try_from(patches.len()).unwrap_or(u32::MAX))
        {
            return Err(NativeMapDataError::OgcDecode(
                "wrapped WMS atlas dimensions exceed the image budget".into(),
            ));
        }
        let mut patch_widths = Vec::with_capacity(patches.len());
        if patches.len() == 1 {
            patch_widths.push(self.config.width);
        } else {
            let split = (f64::from(self.config.width) * patches[0].u_range[1]).round();
            if !split.is_finite() || split < 1.0 || split >= f64::from(self.config.width) {
                return Err(NativeMapDataError::OgcDecode(
                    "wrapped WMS atlas cannot allocate nonzero patch widths".into(),
                ));
            }
            // SAFETY: rounded split is checked to be an integer in the 1..width-1 interval (width <= 8192).
            let first_width = split as u32;
            patch_widths.push(first_width);
            patch_widths.push(self.config.width - first_width);
        }
        if patch_widths.len() != patches.len() {
            return Err(NativeMapDataError::OgcDecode(
                "wrapped WMS patch dimensions do not match extent".into(),
            ));
        }
        let rgba_bytes = u64::from(self.config.width)
            .checked_mul(u64::from(self.config.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .and_then(|bytes| usize::try_from(bytes).ok())
            .ok_or_else(|| {
                NativeMapDataError::OgcDecode("wrapped WMS atlas byte size overflows".into())
            })?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(rgba_bytes).map_err(|error| {
            NativeMapDataError::OgcDecode(format!("cannot reserve WMS atlas: {error}"))
        })?;
        pixels.resize(rgba_bytes, 0);
        let crs = CoordinateReferenceSystem::epsg(4326)
            .map_err(|error| NativeMapDataError::OgcDecode(error.to_string()))?;
        let mut x_offset = 0_u32;
        let mut patch_u_ranges = Vec::with_capacity(patches.len());
        for (patch, patch_width) in patches.into_iter().zip(patch_widths) {
            let width = NonZeroU32::new(patch_width).ok_or_else(|| {
                NativeMapDataError::OgcDecode("wrapped WMS patch width is zero".into())
            })?;
            let height = NonZeroU32::new(self.config.height).ok_or_else(|| {
                NativeMapDataError::OgcDecode("wrapped WMS patch height is zero".into())
            })?;
            let request =
                WmsRequestBuilder::new(self.config.endpoint.clone(), self.config.layer.clone())
                    .bounds(patch.bounds)
                    .size(width, height)
                    .format(self.config.format)
                    .get_map()
                    .map_err(|error| NativeMapDataError::OgcDecode(error.to_string()))?;
            let bytes = self.client.fetch_wms(&request)?;
            let image = decode_wms_image(&bytes, self.config.format, crs, patch.bounds)?;
            if image.width != width || image.height != height {
                return Err(NativeMapDataError::OgcDecode(
                    "wrapped WMS patch dimensions do not match request".into(),
                ));
            }
            let source_row_bytes = usize::try_from(patch_width)
                .ok()
                .and_then(|w| w.checked_mul(4))
                .ok_or_else(|| {
                    NativeMapDataError::OgcDecode("wrapped WMS row byte size overflows".into())
                })?;
            let destination_x = usize::try_from(x_offset)
                .ok()
                .and_then(|x| x.checked_mul(4))
                .ok_or_else(|| {
                    NativeMapDataError::OgcDecode("wrapped WMS atlas offset overflows".into())
                })?;
            let atlas_row_bytes = usize::try_from(self.config.width)
                .ok()
                .and_then(|w| w.checked_mul(4))
                .ok_or_else(|| {
                    NativeMapDataError::OgcDecode("wrapped WMS atlas row size overflows".into())
                })?;
            for row in 0..self.config.height {
                let row = usize::try_from(row).map_err(|_| {
                    NativeMapDataError::OgcDecode("WMS row exceeds address space".into())
                })?;
                let source_start = row.checked_mul(source_row_bytes).ok_or_else(|| {
                    NativeMapDataError::OgcDecode("WMS source row offset overflows".into())
                })?;
                let destination_start = row
                    .checked_mul(atlas_row_bytes)
                    .and_then(|offset| offset.checked_add(destination_x))
                    .ok_or_else(|| {
                        NativeMapDataError::OgcDecode("WMS atlas row offset overflows".into())
                    })?;
                let source_end = source_start.checked_add(source_row_bytes).ok_or_else(|| {
                    NativeMapDataError::OgcDecode("WMS source row end overflows".into())
                })?;
                let destination_end =
                    destination_start
                        .checked_add(source_row_bytes)
                        .ok_or_else(|| {
                            NativeMapDataError::OgcDecode("WMS atlas row end overflows".into())
                        })?;
                let source_row = image.pixels.get(source_start..source_end).ok_or_else(|| {
                    NativeMapDataError::OgcDecode("WMS patch row is truncated".into())
                })?;
                let destination_row = pixels
                    .get_mut(destination_start..destination_end)
                    .ok_or_else(|| {
                        NativeMapDataError::OgcDecode(
                            "WMS atlas row is outside the allocated buffer".into(),
                        )
                    })?;
                destination_row.copy_from_slice(source_row);
            }
            let next_offset = x_offset.checked_add(patch_width).ok_or_else(|| {
                NativeMapDataError::OgcDecode("WMS atlas patch offsets overflow".into())
            })?;
            patch_u_ranges.push([
                f64::from(x_offset) / f64::from(self.config.width),
                f64::from(next_offset) / f64::from(self.config.width),
            ]);
            x_offset = next_offset;
        }
        if x_offset != self.config.width {
            return Err(NativeMapDataError::OgcDecode(
                "wrapped WMS atlas patches do not cover requested width".into(),
            ));
        }
        Ok(WmsAtlasImage {
            pixels: pixels.into_boxed_slice(),
            width: NonZeroU32::new(self.config.width)
                .ok_or_else(|| NativeMapDataError::OgcDecode("WMS atlas width is zero".into()))?,
            height: NonZeroU32::new(self.config.height)
                .ok_or_else(|| NativeMapDataError::OgcDecode("WMS atlas height is zero".into()))?,
            format: self.config.format,
            extent: self.config.extent,
            patch_u_ranges: patch_u_ranges.into_boxed_slice(),
        })
    }
}

/// Native WMS source backed by an injected OGC client.
pub struct WmsMapSource<T> {
    client: NativeOgcClient<T>,
    endpoint: UrlParts,
    layer: String,
    crs: CoordinateReferenceSystem,
    bounds: BoundingBox,
    width: NonZeroU32,
    height: NonZeroU32,
    format: ImageFormat,
}

impl<T: super::ogc::OgcTransport> WmsMapSource<T> {
    pub fn new(
        client: NativeOgcClient<T>,
        endpoint: UrlParts,
        layer: impl Into<String>,
        crs: CoordinateReferenceSystem,
        bounds: BoundingBox,
        width: NonZeroU32,
        height: NonZeroU32,
    ) -> Self {
        Self {
            client,
            endpoint,
            layer: layer.into(),
            crs,
            bounds,
            width,
            height,
            format: ImageFormat::Png,
        }
    }

    pub fn format(mut self, format: ImageFormat) -> Self {
        self.format = format;
        self
    }

    pub fn fetch(&self) -> Result<MapImage, NativeMapDataError> {
        if self.crs != self.bounds.crs {
            return Err(NativeMapDataError::OgcDecode(
                "WMS source CRS differs from its bounds".into(),
            ));
        }
        let request = WmsRequestBuilder::new(self.endpoint.clone(), self.layer.clone())
            .bounds(self.bounds)
            .size(self.width, self.height)
            .format(self.format)
            .get_map()
            .map_err(|error| NativeMapDataError::OgcDecode(error.to_string()))?;
        let bytes = self.client.fetch_wms(&request)?;
        let image = decode_wms_image(&bytes, self.format, self.crs, self.bounds)?;
        if image.width != self.width || image.height != self.height {
            return Err(NativeMapDataError::OgcDecode(
                "WMS image dimensions do not match the request".into(),
            ));
        }
        Ok(image)
    }
}

/// Native WFS source backed by an injected OGC client.
pub struct WfsFeatureSource<T> {
    client: NativeOgcClient<T>,
    endpoint: UrlParts,
    type_name: String,
    crs: CoordinateReferenceSystem,
    bbox: Option<[f64; 4]>,
    bbox_axis_order: WfsBboxAxisOrder,
    count: Option<u32>,
}

impl<T: super::ogc::OgcTransport> WfsFeatureSource<T> {
    pub fn new(
        client: NativeOgcClient<T>,
        endpoint: UrlParts,
        type_name: impl Into<String>,
        crs: CoordinateReferenceSystem,
    ) -> Self {
        Self {
            client,
            endpoint,
            type_name: type_name.into(),
            crs,
            bbox: None,
            bbox_axis_order: WfsBboxAxisOrder::Xy,
            count: None,
        }
    }

    /// Sets BBOX bounds in `[min_x, min_y, max_x, max_y]` tuple order.
    pub fn bbox(mut self, bbox: [f64; 4]) -> Self {
        self.bbox = Some(bbox);
        self
    }

    /// Selects the serialized axis order for a WFS BBOX query.
    ///
    /// [`WfsBboxAxisOrder::Crs`] applies EPSG:4326 latitude/longitude order;
    /// other supported EPSG coordinate systems remain x/y.
    pub fn bbox_axis_order(mut self, axis_order: WfsBboxAxisOrder) -> Self {
        self.bbox_axis_order = axis_order;
        self
    }

    pub fn count(mut self, count: u32) -> Self {
        self.count = Some(count);
        self
    }

    pub fn fetch(&self) -> Result<FeatureCollection, NativeMapDataError> {
        let mut builder = WfsRequestBuilder::new(self.endpoint.clone(), self.type_name.clone())
            .crs(self.crs)
            .bbox_axis_order(self.bbox_axis_order)
            .output_format(VectorFormat::GeoJson);
        if let Some(bbox) = self.bbox {
            builder = builder.bbox(bbox);
        }
        if let Some(count) = self.count {
            builder = builder.count(count);
        }
        let request = builder
            .get_feature()
            .map_err(|error| NativeMapDataError::OgcDecode(error.to_string()))?;
        let bytes = self.client.fetch_wfs(&request)?;
        decode_wfs_feature_collection(&bytes, self.crs)
    }
}

/// Native WCS source backed by an injected OGC client.
pub struct WcsCoverageSourceConfig {
    pub endpoint: UrlParts,
    pub coverage_id: String,
    pub crs: CoordinateReferenceSystem,
    pub bounds: BoundingBox,
    pub width: u32,
    pub height: u32,
    pub sample_type: CoverageSampleType,
}

pub struct WcsCoverageSource<T> {
    client: NativeOgcClient<T>,
    endpoint: UrlParts,
    coverage_id: String,
    crs: CoordinateReferenceSystem,
    bounds: BoundingBox,
    width: u32,
    height: u32,
    sample_type: CoverageSampleType,
    nodata: Option<f64>,
}

impl<T: super::ogc::OgcTransport> WcsCoverageSource<T> {
    pub fn new(client: NativeOgcClient<T>, config: WcsCoverageSourceConfig) -> Self {
        Self {
            client,
            endpoint: config.endpoint,
            coverage_id: config.coverage_id,
            crs: config.crs,
            bounds: config.bounds,
            width: config.width,
            height: config.height,
            sample_type: config.sample_type,
            nodata: None,
        }
    }

    pub fn nodata(mut self, value: f64) -> Self {
        self.nodata = Some(value);
        self
    }

    fn request(
        &self,
        format: &str,
    ) -> Result<olayer_map_core::WcsGetCoverageRequest, NativeMapDataError> {
        if self.crs != self.bounds.crs {
            return Err(NativeMapDataError::OgcDecode(
                "WCS request CRS conflicts with bounds".into(),
            ));
        }
        WcsRequestBuilder::new(self.endpoint.clone(), self.coverage_id.clone())
            .crs(self.crs)
            .bounds(self.bounds)
            .size(self.width, self.height)
            .format(format)
            .get_coverage()
            .map_err(|error| NativeMapDataError::OgcDecode(error.to_string()))
    }

    pub fn fetch_raster(&self) -> Result<Coverage, NativeMapDataError> {
        let bytes = self.client.fetch_wcs(&self.request("image/tiff")?)?;
        self.validate_dimensions(decode_wcs_raster_coverage(
            &bytes,
            self.bounds,
            self.sample_type,
            self.nodata,
        )?)
    }

    /// Fetches one scalar TIFF channel selected explicitly by its zero-based sample band.
    pub fn fetch_tiff_band(&self, band_index: u16) -> Result<Coverage, NativeMapDataError> {
        let bytes = self.client.fetch_wcs(&self.request("image/tiff")?)?;
        let coverage = decode_wcs_tiff_band_coverage(&bytes, self.bounds, self.nodata, band_index)?;
        if coverage.sample_type != self.sample_type {
            return Err(NativeMapDataError::OgcDecode(
                "selected WCS TIFF band differs from configured sample type".into(),
            ));
        }
        self.validate_dimensions(coverage)
    }

    pub fn fetch_json(&self) -> Result<Coverage, NativeMapDataError> {
        let bytes = self.client.fetch_wcs(&self.request("application/json")?)?;
        self.validate_dimensions(decode_wcs_json_coverage(
            &bytes,
            self.bounds,
            self.sample_type,
            self.nodata,
        )?)
    }
    fn validate_dimensions(&self, coverage: Coverage) -> Result<Coverage, NativeMapDataError> {
        if coverage.width != self.width || coverage.height != self.height {
            return Err(NativeMapDataError::OgcDecode(
                "WCS dimensions differ from request".into(),
            ));
        }
        Ok(coverage)
    }

    /// Fetches a JSON node grid and installs it as ellipsoidal terrain in metres.
    pub fn load_json_terrain(
        &self,
        engine: &TerrainEngine,
        id: &str,
    ) -> Result<(), NativeMapDataError> {
        super::coverage_terrain::install_wcs_terrain(engine, id, self.fetch_json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_provider::ogc::OgcTransport;
    use std::num::{NonZeroU32, NonZeroUsize};
    use std::sync::{Arc, Mutex};
    use tiff::encoder::{colortype, TiffEncoder};

    struct FakeTransport {
        response: Vec<u8>,
        url: Arc<Mutex<Option<String>>>,
    }

    impl OgcTransport for FakeTransport {
        fn get(&self, url: &str) -> Result<Vec<u8>, NativeMapDataError> {
            *self.url.lock().unwrap() = Some(url.to_owned());
            Ok(self.response.clone())
        }
    }

    struct RecordingImageTransport {
        response: Vec<u8>,
        urls: Arc<Mutex<Vec<String>>>,
    }
    impl OgcTransport for RecordingImageTransport {
        fn get(&self, url: &str) -> Result<Vec<u8>, NativeMapDataError> {
            self.urls.lock().unwrap().push(url.to_owned());
            Ok(self.response.clone())
        }
    }

    #[test]
    fn wrapped_wms_source_fetches_and_composes_the_shared_patch_fixture() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/wms/antimeridian.json"
        ))
        .unwrap();
        let extent = &fixture["crossing"];
        let mut png = Vec::new();
        image::DynamicImage::new_rgba8(2, 2)
            .write_to(
                &mut std::io::Cursor::new(&mut png),
                image::ImageOutputFormat::Png,
            )
            .unwrap();
        let urls = Arc::new(Mutex::new(Vec::new()));
        let source = WmsWrappedMapSource::new(
            NativeOgcClient::new(
                RecordingImageTransport {
                    response: png,
                    urls: urls.clone(),
                },
                NonZeroUsize::new(1024).unwrap(),
            ),
            WmsWrappedMapSourceConfig {
                endpoint: UrlParts::new("https://example.test", "ows"),
                layer: "seam".into(),
                extent: WrappedGeographicExtentDegrees {
                    west: extent["west"].as_f64().unwrap(),
                    south: extent["south"].as_f64().unwrap(),
                    east: extent["east"].as_f64().unwrap(),
                    north: extent["north"].as_f64().unwrap(),
                },
                width: 4,
                height: 2,
                format: ImageFormat::Png,
            },
        );
        let atlas = source.fetch().unwrap();
        assert_eq!(atlas.width.get(), 4);
        assert_eq!(atlas.height.get(), 2);
        assert_eq!(atlas.pixels.len(), 4 * 2 * 4);
        assert_eq!(atlas.patch_u_ranges.as_ref(), &[[0.0, 0.5], [0.5, 1.0]]);
        let requests = urls.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains("BBOX=-10%2C170%2C10%2C180"));
        assert!(requests[1].contains("BBOX=-10%2C-180%2C10%2C-170"));
        assert!(requests.iter().all(|url| url.contains("WIDTH=2")));
    }

    #[test]
    fn wcs_tiff_source_requires_and_preserves_explicit_band_selection() {
        let mut tiff_bytes = std::io::Cursor::new(Vec::new());
        {
            let mut encoder = TiffEncoder::new(&mut tiff_bytes).unwrap();
            encoder
                .write_image::<colortype::RGB8>(2, 1, &[1_u8, 10, 100, 2, 20, 200])
                .unwrap();
        }
        let bounds = BoundingBox::new(
            0.0,
            0.0,
            1.0,
            1.0,
            CoordinateReferenceSystem::epsg(4326).unwrap(),
        )
        .unwrap();
        let make_source = || {
            WcsCoverageSource::new(
                NativeOgcClient::new(
                    RecordingImageTransport {
                        response: tiff_bytes.get_ref().clone(),
                        urls: Arc::new(Mutex::new(Vec::new())),
                    },
                    NonZeroUsize::new(4096).unwrap(),
                ),
                WcsCoverageSourceConfig {
                    endpoint: UrlParts::new("https://example.test", "wcs"),
                    coverage_id: "elevation".into(),
                    crs: CoordinateReferenceSystem::epsg(4326).unwrap(),
                    bounds,
                    width: 2,
                    height: 1,
                    sample_type: CoverageSampleType::UInt8,
                },
            )
        };
        assert_eq!(
            make_source().fetch_tiff_band(2).unwrap().samples.as_ref(),
            &[100.0, 200.0]
        );
        assert!(make_source().fetch_tiff_band(3).is_err());
        assert!(make_source().fetch_raster().is_err());
    }

    #[test]
    fn wfs_source_builds_and_decodes_feature_request() {
        let requested_url = Arc::new(Mutex::new(None));
        let transport = FakeTransport {
            response: br#"{"type":"FeatureCollection","features":[]}"#.to_vec(),
            url: requested_url.clone(),
        };
        let client = NativeOgcClient::new(transport, NonZeroUsize::new(1024).unwrap());
        let source = WfsFeatureSource::new(
            client,
            UrlParts::new("https://example.test", "wfs"),
            "roads",
            CoordinateReferenceSystem::epsg(4326).unwrap(),
        )
        .count(5);
        assert!(source.fetch().unwrap().features.is_empty());
        assert!(requested_url
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .contains("REQUEST=GetFeature"));
    }

    #[test]
    fn wfs_source_can_request_epsg4326_bbox_in_crs_axis_order() {
        let requested_url = Arc::new(Mutex::new(None));
        let source = WfsFeatureSource::new(
            NativeOgcClient::new(
                FakeTransport {
                    response: br#"{"type":"FeatureCollection","features":[]}"#.to_vec(),
                    url: requested_url.clone(),
                },
                NonZeroUsize::new(1024).unwrap(),
            ),
            UrlParts::new("https://example.test", "wfs"),
            "stations",
            CoordinateReferenceSystem::epsg(4326).unwrap(),
        )
        .bbox([-48.0, -24.0, -46.5, -23.0])
        .bbox_axis_order(WfsBboxAxisOrder::Crs);

        source.fetch().unwrap();
        assert!(requested_url
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .contains("BBOX=-24%2C-48%2C-23%2C-46.5%2CEPSG%3A4326"));
    }

    #[test]
    fn wms_source_decodes_image_response() {
        let mut png = Vec::new();
        image::DynamicImage::new_rgba8(1, 1)
            .write_to(
                &mut std::io::Cursor::new(&mut png),
                image::ImageOutputFormat::Png,
            )
            .unwrap();
        let crs = CoordinateReferenceSystem::epsg(4326).unwrap();
        let bounds = BoundingBox::new(0.0, 0.0, 1.0, 1.0, crs).unwrap();
        let source = WmsMapSource::new(
            NativeOgcClient::new(
                FakeTransport {
                    response: png,
                    url: Arc::new(Mutex::new(None)),
                },
                NonZeroUsize::new(1024).unwrap(),
            ),
            UrlParts::new("https://example.test", "wms"),
            "roads",
            crs,
            bounds,
            NonZeroU32::new(1).unwrap(),
            NonZeroU32::new(1).unwrap(),
        );
        assert_eq!(source.fetch().unwrap().width.get(), 1);
    }

    #[test]
    fn wcs_source_decodes_json_coverage() {
        let requested_url = Arc::new(Mutex::new(None));
        let source = WcsCoverageSource::new(
            NativeOgcClient::new(
                FakeTransport {
                    response: br#"{"width":2,"height":1,"samples":[10,20]}"#.to_vec(),
                    url: requested_url,
                },
                NonZeroUsize::new(1024).unwrap(),
            ),
            WcsCoverageSourceConfig {
                endpoint: UrlParts::new("https://example.test", "wcs"),
                coverage_id: "elevation".into(),
                crs: CoordinateReferenceSystem::epsg(4326).unwrap(),
                bounds: BoundingBox::new(
                    0.0,
                    0.0,
                    1.0,
                    1.0,
                    CoordinateReferenceSystem::epsg(4326).unwrap(),
                )
                .unwrap(),
                width: 2,
                height: 1,
                sample_type: CoverageSampleType::Float64,
            },
        )
        .nodata(-9999.0);
        assert_eq!(source.fetch_json().unwrap().samples.as_ref(), &[10.0, 20.0]);
    }
}
