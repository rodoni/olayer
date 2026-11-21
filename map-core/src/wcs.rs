use crate::errors::{INVALID_COVERAGE_DIMENSIONS, INVALID_WCS};
use std::convert::TryFrom;

#[derive(Debug, Clone, PartialEq)]
pub struct Coverage {
    pub bounds: BoundingBox,
    pub width: u32,
    pub height: u32,
    pub sample_type: crate::CoverageSampleType,
    pub nodata: Option<f64>,
    pub samples: Box<[f64]>,
}

impl Coverage {
    pub fn validate(self) -> Result<Self, MapError> {
        let expected = self.width.checked_mul(self.height).ok_or_else(|| {
            MapError::new(INVALID_COVERAGE_DIMENSIONS, "coverage dimensions overflow")
        })?;
        let expected = usize::try_from(expected).map_err(|_| {
            MapError::new(
                INVALID_COVERAGE_DIMENSIONS,
                "coverage dimensions exceed addressable memory",
            )
        })?;
        if expected == 0 || self.samples.len() != expected {
            return Err(MapError::new(
                INVALID_COVERAGE_DIMENSIONS,
                "sample count does not match dimensions",
            ));
        }
        Ok(self)
    }
}
use crate::{BoundingBox, CoordinateReferenceSystem, MapError, QueryParameter, UrlParts};

/// A validated geographic extent in explicit CRS84 longitude/latitude order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crs84LonLatBounds {
    west: f64,
    south: f64,
    east: f64,
    north: f64,
}

impl Crs84LonLatBounds {
    /// # Errors
    /// Returns `INVALID_WCS` for nonfinite, unordered or out-of-range degrees.
    pub fn new(west: f64, south: f64, east: f64, north: f64) -> Result<Self, MapError> {
        if ![west, south, east, north].iter().all(|v| v.is_finite())
            || !(-180.0..=180.0).contains(&west)
            || !(-180.0..=180.0).contains(&east)
            || !(-90.0..=90.0).contains(&south)
            || !(-90.0..=90.0).contains(&north)
            || west >= east
            || south >= north
        {
            return Err(MapError::new(
                INVALID_WCS,
                "invalid CRS84 longitude/latitude bounds",
            ));
        }
        Ok(Self {
            west,
            south,
            east,
            north,
        })
    }

    pub fn west(self) -> f64 {
        self.west
    }
    pub fn south(self) -> f64 {
        self.south
    }
    pub fn east(self) -> f64 {
        self.east
    }
    pub fn north(self) -> f64 {
        self.north
    }
}

/// An opt-in WCS 1.0.0 CRS84 request. Requested dimensions do not establish
/// the returned grid's dimensions, extent, registration, or NoData semantics.
#[derive(Debug, Clone, PartialEq)]
pub struct Wcs1GetCoverageRequest {
    endpoint: UrlParts,
    coverage_id: String,
    bounds: Crs84LonLatBounds,
    width: u32,
    height: u32,
}

impl Wcs1GetCoverageRequest {
    pub fn coverage_id(&self) -> &str {
        &self.coverage_id
    }
    pub fn bounds(&self) -> Crs84LonLatBounds {
        self.bounds
    }
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Serializes WCS 1.0.0 `GeoTIFF_Float` with longitude/latitude CRS84 bounds.
    pub fn url(&self) -> String {
        self.endpoint.url(&[
            QueryParameter::new("SERVICE", "WCS"),
            QueryParameter::new("REQUEST", "GetCoverage"),
            QueryParameter::new("VERSION", "1.0.0"),
            QueryParameter::new("COVERAGE", &self.coverage_id),
            QueryParameter::new("CRS", "OGC:CRS84"),
            QueryParameter::new(
                "BBOX",
                format!(
                    "{},{},{},{}",
                    self.bounds.west, self.bounds.south, self.bounds.east, self.bounds.north
                ),
            ),
            QueryParameter::new("WIDTH", self.width.to_string()),
            QueryParameter::new("HEIGHT", self.height.to_string()),
            QueryParameter::new("FORMAT", "GeoTIFF_Float"),
        ])
    }
}

/// Builds explicit CRS84 WCS 1.0.0 requests without changing the WCS 2.x API.
#[derive(Debug, Clone)]
pub struct Wcs1RequestBuilder {
    endpoint: UrlParts,
    coverage_id: String,
    bounds: Option<Crs84LonLatBounds>,
    width: u32,
    height: u32,
}

impl Wcs1RequestBuilder {
    pub fn new(endpoint: UrlParts, coverage_id: impl Into<String>) -> Self {
        Self {
            endpoint,
            coverage_id: coverage_id.into(),
            bounds: None,
            width: 0,
            height: 0,
        }
    }

    pub fn bounds(mut self, bounds: Crs84LonLatBounds) -> Self {
        self.bounds = Some(bounds);
        self
    }

    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// # Errors
    /// Rejects absent bounds, blank coverage IDs, zero dimensions, sides above
    /// 8,192, grids above 8,388,608 requested pixels and conflicting query keys.
    /// The response must be independently georeferenced.
    pub fn get_coverage(self) -> Result<Wcs1GetCoverageRequest, MapError> {
        if self.coverage_id.trim().is_empty() {
            return Err(MapError::new(INVALID_WCS, "coverage identifier is empty"));
        }
        const MAX_SIDE: u32 = 8_192;
        const MAX_PIXELS: u32 = 8_388_608;
        if self.width == 0
            || self.height == 0
            || self.width > MAX_SIDE
            || self.height > MAX_SIDE
            || self
                .width
                .checked_mul(self.height)
                .is_none_or(|n| n > MAX_PIXELS)
        {
            return Err(MapError::new(
                INVALID_COVERAGE_DIMENSIONS,
                "requested coverage exceeds the bounded grid dimensions",
            ));
        }
        for component in [&self.endpoint.base, &self.endpoint.path] {
            if let Some((_, query_and_fragment)) = component.split_once('?') {
                let query = query_and_fragment.split('#').next().unwrap_or_default();
                if query.contains(';') {
                    return Err(MapError::new(
                        INVALID_WCS,
                        "endpoint query has an ambiguous parameter separator",
                    ));
                }
                for parameter in query.split('&') {
                    let key = parameter.split('=').next().unwrap_or_default();
                    // Reject encoded names rather than guessing how a remote server decodes them.
                    if key.contains('%')
                        || [
                            "service",
                            "request",
                            "version",
                            "coverage",
                            "coverageid",
                            "crs",
                            "response_crs",
                            "subsettingcrs",
                            "subset",
                            "size",
                            "bbox",
                            "width",
                            "height",
                            "resx",
                            "resy",
                            "format",
                            "interpolation",
                        ]
                        .iter()
                        .any(|name| key.eq_ignore_ascii_case(name))
                    {
                        return Err(MapError::new(
                            INVALID_WCS,
                            "endpoint contains conflicting or ambiguous query keys",
                        ));
                    }
                }
            }
        }
        let bounds = self
            .bounds
            .ok_or_else(|| MapError::new(INVALID_WCS, "bounds are required"))?;
        Ok(Wcs1GetCoverageRequest {
            endpoint: self.endpoint,
            coverage_id: self.coverage_id,
            bounds,
            width: self.width,
            height: self.height,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WcsGetCoverageRequest {
    pub endpoint: UrlParts,
    pub coverage_id: String,
    pub crs: CoordinateReferenceSystem,
    pub bounds: BoundingBox,
    pub width: u32,
    pub height: u32,
    pub format: String,
}
impl WcsGetCoverageRequest {
    pub fn url(&self) -> String {
        self.endpoint.url(&[
            QueryParameter::new("SERVICE", "WCS"),
            QueryParameter::new("REQUEST", "GetCoverage"),
            QueryParameter::new("VERSION", "2.0.1"),
            QueryParameter::new("COVERAGEID", &self.coverage_id),
            QueryParameter::new(
                "SUBSET",
                format!("x({},{})", self.bounds.min_x, self.bounds.max_x),
            ),
            QueryParameter::new(
                "SUBSET",
                format!("y({},{})", self.bounds.min_y, self.bounds.max_y),
            ),
            QueryParameter::new("SUBSETTINGCRS", self.crs.authority_code()),
            QueryParameter::new("FORMAT", &self.format),
            QueryParameter::new("SIZE", format!("x({})", self.width)),
            QueryParameter::new("SIZE", format!("y({})", self.height)),
        ])
    }
}
#[derive(Debug, Clone)]
pub struct WcsRequestBuilder {
    endpoint: UrlParts,
    coverage_id: String,
    crs: Option<CoordinateReferenceSystem>,
    bounds: Option<BoundingBox>,
    width: u32,
    height: u32,
    format: String,
}
impl WcsRequestBuilder {
    pub fn new(endpoint: UrlParts, coverage_id: impl Into<String>) -> Self {
        Self {
            endpoint,
            coverage_id: coverage_id.into(),
            crs: None,
            bounds: None,
            width: 0,
            height: 0,
            format: "image/tiff".into(),
        }
    }
    pub fn crs(mut self, value: CoordinateReferenceSystem) -> Self {
        self.crs = Some(value);
        self
    }
    pub fn bounds(mut self, value: BoundingBox) -> Self {
        self.bounds = Some(value);
        self
    }
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }
    pub fn format(mut self, value: impl Into<String>) -> Self {
        self.format = value.into();
        self
    }
    pub fn get_coverage(self) -> Result<WcsGetCoverageRequest, MapError> {
        if self.coverage_id.is_empty() {
            return Err(MapError::new(INVALID_WCS, "coverage identifier is empty"));
        }
        if self.width == 0 || self.height == 0 {
            return Err(MapError::new(
                INVALID_COVERAGE_DIMENSIONS,
                "coverage dimensions must be non-zero",
            ));
        }
        let crs = self
            .crs
            .ok_or_else(|| MapError::new(INVALID_WCS, "CRS is required"))?;
        let bounds = self
            .bounds
            .ok_or_else(|| MapError::new(INVALID_WCS, "bounds are required"))?;
        if bounds.crs != crs {
            return Err(MapError::new(
                INVALID_WCS,
                "bounds CRS conflicts with request CRS",
            ));
        }
        Ok(WcsGetCoverageRequest {
            endpoint: self.endpoint,
            coverage_id: self.coverage_id,
            crs,
            bounds,
            width: self.width,
            height: self.height,
            format: self.format,
        })
    }
}
