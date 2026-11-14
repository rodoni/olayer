use crate::crs::CoordinateReferenceSystem;
use crate::errors::{MapError, INVALID_BOUNDS};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WrappedGeographicExtentDegrees {
    pub west: f64,
    pub south: f64,
    pub east: f64,
    pub north: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AntimeridianBoundsPatch {
    pub bounds: BoundingBox,
    pub u_range: [f64; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
    pub crs: CoordinateReferenceSystem,
}

impl BoundingBox {
    pub fn new(
        min_x: f64,
        min_y: f64,
        max_x: f64,
        max_y: f64,
        crs: CoordinateReferenceSystem,
    ) -> Result<Self, MapError> {
        let valid = [min_x, min_y, max_x, max_y].iter().all(|v| v.is_finite())
            && min_x < max_x
            && min_y < max_y;
        if !valid {
            return Err(MapError::new(
                INVALID_BOUNDS,
                "bounds must be finite and ordered",
            ));
        }
        Ok(Self {
            min_x,
            min_y,
            max_x,
            max_y,
            crs,
        })
    }
}

impl WrappedGeographicExtentDegrees {
    /// Splits an explicitly wrapped WGS84 longitude interval into ordered non-crossing patches.
    /// Returned U ranges address one unwrapped source-image atlas. Web Mercator extents are
    /// intentionally not inferred or accepted by this geographic-only value.
    pub fn split_at_antimeridian(self) -> Result<Vec<AntimeridianBoundsPatch>, MapError> {
        let Self {
            west,
            south,
            east,
            north,
        } = self;
        if ![west, south, east, north]
            .iter()
            .all(|value| value.is_finite())
            || !(-180.0..=180.0).contains(&west)
            || !(-180.0..=180.0).contains(&east)
            || !(-90.0..=90.0).contains(&south)
            || !(-90.0..=90.0).contains(&north)
            || south >= north
            || west == east
        {
            return Err(MapError::new(
                INVALID_BOUNDS,
                "wrapped geographic bounds are invalid EPSG:4326 degrees",
            ));
        }
        let crs = CoordinateReferenceSystem::epsg(4326)
            .map_err(|error| MapError::new(INVALID_BOUNDS, error.message))?;
        if west < east {
            return Ok(vec![AntimeridianBoundsPatch {
                bounds: BoundingBox::new(west, south, east, north, crs)?,
                u_range: [0.0, 1.0],
            }]);
        }

        let first_span = 180.0 - west;
        let second_span = east + 180.0;
        let total_span = first_span + second_span;
        if total_span <= 0.0 {
            return Err(MapError::new(
                INVALID_BOUNDS,
                "wrapped longitude span must be nonzero",
            ));
        }
        let split_u = first_span / total_span;
        let mut patches = Vec::with_capacity(2);
        if first_span > 0.0 {
            patches.push(AntimeridianBoundsPatch {
                bounds: BoundingBox::new(west, south, 180.0, north, crs)?,
                u_range: [0.0, split_u],
            });
        }
        if second_span > 0.0 {
            patches.push(AntimeridianBoundsPatch {
                bounds: BoundingBox::new(-180.0, south, east, north, crs)?,
                u_range: [split_u, 1.0],
            });
        }
        Ok(patches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_finite_and_inverted_bounds() {
        let crs = CoordinateReferenceSystem::epsg(4326).unwrap();
        for values in [
            [f64::NAN, 0.0, 1.0, 1.0],
            [0.0, f64::INFINITY, 1.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 1.0, 0.0],
        ] {
            assert_eq!(
                BoundingBox::new(values[0], values[1], values[2], values[3], crs)
                    .unwrap_err()
                    .code,
                INVALID_BOUNDS
            );
        }
    }

    #[test]
    fn wrapped_geographic_bounds_split_with_contiguous_source_u_ranges() {
        let patches = WrappedGeographicExtentDegrees {
            west: 170.0,
            south: -10.0,
            east: -170.0,
            north: 10.0,
        }
        .split_at_antimeridian()
        .unwrap();
        assert_eq!(patches.len(), 2);
        assert_eq!(
            (patches[0].bounds.min_x, patches[0].bounds.max_x),
            (170.0, 180.0)
        );
        assert_eq!(
            (patches[1].bounds.min_x, patches[1].bounds.max_x),
            (-180.0, -170.0)
        );
        assert_eq!(patches[0].u_range, [0.0, 0.5]);
        assert_eq!(patches[1].u_range, [0.5, 1.0]);

        let endpoint = WrappedGeographicExtentDegrees {
            west: 180.0,
            south: -1.0,
            east: -170.0,
            north: 1.0,
        }
        .split_at_antimeridian()
        .unwrap();
        assert_eq!(endpoint.len(), 1);
        assert_eq!(endpoint[0].u_range, [0.0, 1.0]);
        assert!(WrappedGeographicExtentDegrees {
            west: 180.0,
            south: -1.0,
            east: -180.0,
            north: 1.0
        }
        .split_at_antimeridian()
        .is_err());
    }
}
