//! Opt-in, product-specific NOAA ETOPO2022 bed/EGM2008 geoid terrain ingestion.
//! The fixed products have WGS84 horizontal coordinates, metre-valued EGM2008
//! orthometric bed heights and metre-valued undulations: h = H + N.
use super::decoders::decode_wcs1_geotiff_scalar_coverage;
use super::ogc::{NativeOgcClient, OgcTransport};
use super::NativeMapDataError;
use olayer_core::terrain::{ElevationGrid, ElevationGridCrs, TerrainEngine};
use olayer_map_core::{Coverage, Crs84LonLatBounds, UrlParts, Wcs1RequestBuilder};
use std::convert::TryFrom;

const BED_ENDPOINT: &str = "https://www.ngdc.noaa.gov/thredds/wcs/global/ETOPO2022/15s/15s_bed_elev_netcdf/ETOPO_2022_v1_15s_N60W030_bed.nc";
const GEOID_ENDPOINT: &str = "https://www.ngdc.noaa.gov/thredds/wcs/global/ETOPO2022/15s/15s_geoid_netcdf/ETOPO_2022_v1_15s_N60W030_geoid.nc";
const COVERAGE_ID: &str = "z";
const WEST: f64 = -30.0;
const SOUTH: f64 = 45.0;
const EAST: f64 = -15.0;
const NORTH: f64 = 60.0;

/// Fixed-identity NOAA N60W030 bed/geoid WCS1 source. Supply a transport whose
/// `get_bounded` limits bytes *while reading* for production (e.g. UreqTransport).
/// Product identity and vertical datum are trusted from the pinned HTTPS service;
/// callers must prevent redirects to untrusted origins. TIFF metadata and samples
/// are independently checked, but the TIFF contains no signed product identity.
#[derive(Debug)]
pub struct NoaaEtopoBedGeoidSource<T> {
    client: NativeOgcClient<T>,
    bounds: Crs84LonLatBounds,
    width: u32,
    height: u32,
}

impl<T: OgcTransport> NoaaEtopoBedGeoidSource<T> {
    /// Constructs a request wholly inside the exact N60W030 product footprint.
    ///
    /// # Errors
    /// Rejects out-of-footprint bounds or invalid WCS1 request dimensions.
    pub fn new(
        client: NativeOgcClient<T>,
        bounds: Crs84LonLatBounds,
        width: u32,
        height: u32,
    ) -> Result<Self, NativeMapDataError> {
        if bounds.west() < WEST
            || bounds.east() > EAST
            || bounds.south() < SOUTH
            || bounds.north() > NORTH
        {
            return Err(invalid("request exceeds NOAA N60W030 footprint"));
        }
        Wcs1RequestBuilder::new(UrlParts::new(BED_ENDPOINT, ""), COVERAGE_ID)
            .bounds(bounds)
            .size(width, height)
            .get_coverage()
            .map_err(|error| invalid(error.to_string()))?;
        Ok(Self {
            client,
            bounds,
            width,
            height,
        })
    }

    /// Fetches both products and installs a single validated ellipsoidal-metre grid.
    /// Neither a missing cell nor an untagged NoData response is accepted.
    /// The response grids must agree exactly; there is no reprojection or resampling.
    ///
    /// # Errors
    /// Returns a transport, decoding or terrain error without changing installed
    /// terrain if either response is invalid or the paired conversion fails.
    pub fn install(&self, engine: &TerrainEngine, id: &str) -> Result<(), NativeMapDataError> {
        let bed = self.fetch(BED_ENDPOINT)?;
        let geoid = self.fetch(GEOID_ENDPOINT)?;
        if bed.width != geoid.width || bed.height != geoid.height || bed.bounds != geoid.bounds {
            return Err(invalid("bed and geoid response grids do not coincide"));
        }
        let bounds = bed.bounds;
        let dx = (bounds.max_x - bounds.min_x) / f64::from(bed.width);
        let dy = (bounds.max_y - bounds.min_y) / f64::from(bed.height);
        let rounding = 16.0 * f64::EPSILON * 180.0;
        if bounds.min_x < WEST
            || bounds.min_y < SOUTH
            || bounds.max_x > EAST
            || bounds.max_y > NORTH
            || bounds.min_x > self.bounds.west() + rounding
            || bounds.max_x < self.bounds.east() - rounding
            || bounds.min_y > self.bounds.south() + rounding
            || bounds.max_y < self.bounds.north() - rounding
            || self.bounds.west() - bounds.min_x > dx + rounding
            || bounds.max_x - self.bounds.east() > dx + rounding
            || self.bounds.south() - bounds.min_y > dy + rounding
            || bounds.max_y - self.bounds.north() > dy + rounding
        {
            return Err(invalid(
                "response is outside the product or requested region",
            ));
        }
        // The decoder accepts single-pixel axes, but node-centre bounds cannot
        // represent their physical pixel area with a non-degenerate node extent.
        if bed.width < 2 || bed.height < 2 {
            return Err(invalid(
                "paired terrain requires at least two pixels per axis",
            ));
        }
        let bed_missing = bed
            .nodata
            .ok_or_else(|| invalid("bed response lacks NoData tag"))?;
        let geoid_missing = geoid
            .nodata
            .ok_or_else(|| invalid("geoid response lacks NoData tag"))?;
        let width =
            usize::try_from(bed.width).map_err(|_| invalid("width exceeds address space"))?;
        let height =
            usize::try_from(bed.height).map_err(|_| invalid("height exceeds address space"))?;
        let mut heights = Vec::new();
        heights
            .try_reserve_exact(bed.samples.len())
            .map_err(|error| invalid(format!("cannot reserve terrain samples: {error}")))?;
        for (bed_height, undulation) in bed.samples.iter().zip(geoid.samples.iter()) {
            if !bed_height.is_finite()
                || !undulation.is_finite()
                || *bed_height == bed_missing
                || *undulation == geoid_missing
            {
                return Err(invalid(
                    "paired response contains a missing or ambiguous sample",
                ));
            }
            let height = bed_height + undulation;
            if !height.is_finite() {
                return Err(invalid("ellipsoidal terrain conversion overflowed"));
            }
            heights.push(height);
        }
        let node_bounds = [
            (bounds.min_x + dx / 2.0).to_radians(),
            (bounds.min_y + dy / 2.0).to_radians(),
            (bounds.max_x - dx / 2.0).to_radians(),
            (bounds.max_y - dy / 2.0).to_radians(),
        ];
        let grid = ElevationGrid::new(
            ElevationGridCrs::Geographic,
            node_bounds,
            width,
            height,
            heights.into_boxed_slice(),
            None,
        )
        .map_err(|error| invalid(error.to_string()))?;
        engine.load_elevation_grid(id.to_owned(), grid);
        Ok(())
    }

    fn fetch(&self, endpoint: &str) -> Result<Coverage, NativeMapDataError> {
        let request = Wcs1RequestBuilder::new(UrlParts::new(endpoint, ""), COVERAGE_ID)
            .bounds(self.bounds)
            .size(self.width, self.height)
            .get_coverage()
            .map_err(|error| invalid(error.to_string()))?;
        let bytes = self.client.fetch_wcs1(&request)?;
        decode_wcs1_geotiff_scalar_coverage(&bytes)
    }
}

fn invalid(message: impl Into<String>) -> NativeMapDataError {
    NativeMapDataError::InvalidTerrainData(message.into())
}
