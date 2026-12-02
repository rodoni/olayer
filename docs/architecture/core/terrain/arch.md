# Component Architecture: Terrain Engine (`core::terrain`)

This document describes the **TerrainEngine** code in `olayer-core`. The engine passively ingests DTED buffers, Mapbox/Terrarium RGBA tile samples, supported GeoTIFF buffers, and validated scalar `ElevationGrid`s. It does not fetch data or manage a generic camera-driven source scheduler; acquisition and format-specific adapters live in the SDK/provider or host. The TIFF parser accepts its bounded in-memory subset (first IFD, strips/tiles and documented formats); this does not imply COG range/overview support.

## Current scalar-grid and rendering integration

The engine also accepts validated `ElevationGrid` values and exposes a terrain revision token. Scalar grids take precedence over older formats and preserve contributing nodata as unknown; legacy scalar getters retain their zero fallback. Current terrain rendering omits unknown cells rather than drawing a sea-level/purple placeholder. See [terrain/altitude](../../../guides/terrain.md), [WCS grids](../../../guides/maps/wcs-terrain.md) and [depth](../../../guides/maps/depth.md) for current behavior.

---

## 1. Responsibilities

The **Terrain Engine** processes altimetric data passively in the Rust Core, with the following responsibilities:
1. **Passive sample/raster ingestion:** Decode DTED levels 0–2, Mapbox/Terrarium RGBA samples, supported single-band GeoTIFF data and validated scalar grids from caller-provided buffers/values. Network requests and local-file reads are outside this engine.
2. **Separate bounded stores:** DTED, RGB tiles and scalar grids use configurable LRU stores; GeoTIFF rasters use a separate FIFO with its own fixed cap. `set_cache_capacity` resizes the DTED/RGB/scalar-grid LRU stores, not the GeoTIFF FIFO.
3. **Elevation lookup precedence:** The current query checks scalar grids newest-first (a covered NoData sample remains authoritative), then DTED, RGB and GeoTIFF:
   $$\text{newest covered scalar grid} \longrightarrow \text{DTED} \longrightarrow \text{Web Mercator RGB} \longrightarrow \text{GeoTIFF}$$
4. **Bilinear Interpolation in Constant Time $O(1)$:** Estimate exact altitude at any geographic coordinate based on neighboring raster cells.
5. **Vertical Profile Generation (2.5D View):** Calculate cumulative distance, ground elevation, and coordinate path along flight routes.
6. **MSAW (Minimum Safe Altitude Warning):** Provide ultra-fast mathematical ground safety evaluation against aircraft altitude.
7. **Altitude Resolution:** Resolve object heights as absolute, clamped to ground, relative to ground, or relative to the effective mesh surface.
8. **Terrain Analysis:** Provide the elevation derivatives consumed by visual renderers for slope and hillshade. Color palettes and shader composition remain SDK responsibilities.

---

## 2. Elevation Data Formats

### 2.1 Military DTED (Levels 0, 1, 2)
DTED files divide the globe into blocks of $1^\circ \times 1^\circ$ of geographic arc. The physical structure is composed of sequential blocks in Big-Endian:
* **UHL (User Header Label):** 80 bytes with southwest corner origin and angular spacing.
* **DSI (Data Set Identification):** 648 bytes with security and DTED level metadata.
* **ACC (Accuracy Description):** 2700 bytes with horizontal/vertical accuracy descriptions.
* **Data Records:** Column-ordered elevation strips (`i16` Big-Endian) with sentinel `-32767` for null/ocean data.

### 2.2 Civil Mapbox RGB & Terrarium Tiles
Web Mercator Slippy tiles $(Z, X, Y)$ containing encoded 24-bit elevation values:
* **Mapbox Terrain-RGB:**
   $$h = -10000.0 + (R \cdot 6553.6 + G \cdot 25.6 + B \cdot 0.1)$$
* **Mapzen / Nextzen Terrarium:**
  $$h = (R \cdot 256.0 + G + B / 256.0) - 32768.0$$

### 2.3 Cloud-Optimized GeoTIFF (COG)
Supported in-memory TIFF/GeoTIFF first-IFD layouts (stripped or tiled; not random-access COG windows) with Geographic Tag extensions where supplied:
* **Tag 33550 (`ModelPixelScaleTag`):** $(\Delta x, \Delta y, \Delta z)$ angular/metric scale per pixel.
* **Tag 33922 (`ModelTiepointTag`):** Raster pixel $(I, J, K)$ to geographic $(\text{lon}_0, \text{lat}_0, z_0)$ anchor.
* **Tag 42113 (`GDAL_NODATA`):** ASCII string representation of nodata sentinel value.

---

## 3. Structure and Relationship Diagram

```mermaid
classDiagram
    direction TB

    class TerrainEngine {
        -tiles: RefCell~LruCache~TileKey, DtedTile~~
        -rgb_tiles: RefCell~LruCache~SlippyTileKey, RgbElevationTile~~
        -geotiff_tiles: RefCell~Vec~GeoTiffTile~~
        -elevation_grids: RefCell~LruCache~String, ElevationGrid~~
        +new() TerrainEngine
        +with_capacity(capacity: usize) TerrainEngine
        +set_cache_capacity(capacity: usize)
        +cache_size() usize
        +clear_cache()
        +load_tile(data: &[u8]) Result~TileKey, TerrainError~
        +unload_tile(key: &TileKey) bool
        +load_rgb_tile(z, x, y, width, height, rgba, enc) Result~SlippyTileKey, TerrainError~
        +unload_rgb_tile(key: &SlippyTileKey) bool
        +clear_rgb_cache()
        +rgb_cache_size() usize
        +load_geotiff_tile(data: &[u8]) Result~(f64, f64, f64, f64), TerrainError~
        +clear_geotiff_cache()
        +geotiff_cache_size() usize
        +clear_all()
        +get_elevation(lat_deg: f64, lon_deg: f64) Result~f64, TerrainError~
        +get_elevation_rad(lat_rad: f64, lon_rad: f64) Result~f64, TerrainError~
        +get_elevation_status(lat_rad: f64, lon_rad: f64) Result~ElevationSample, TerrainError~
        +load_elevation_grid(id: String, grid: ElevationGrid)
        +unload_elevation_grid(id: &str) bool
        +get_vertical_profile(route: &[LatLon], step_meters: f64) Result~Vec~ProfilePoint~~, TerrainError~
        +calculate_clearance(...) Result~ClearanceResult, TerrainError~
        +resolve_altitude(lat_rad, lon_rad, input_height, mode, policy, mesh_height) Result~f64, TerrainError~
    }

    class AltitudeMode {
        <<enumeration>>
        Absolute
        ClampToGround
        RelativeToGround
        RelativeToMesh
    }

    class AltitudeUnknownPolicy {
        <<enumeration>>
        Reject
        UseAbsolute
        UseZero
    }

    class TileKey {
        +lat_deg: i32
        +lon_deg: i32
    }

    class SlippyTileKey {
        +z: u32
        +x: u32
        +y: u32
        +bounds_rad() (f64, f64, f64, f64)
    }

    class DtedTile {
        +origin_lat: i32
        +origin_lon: i32
        +num_rows: usize
        +num_cols: usize
        +elevations: Vec~i16~
    }

    class RgbElevationTile {
        +key: SlippyTileKey
        +width: usize
        +height: usize
        +elevations: Vec~f32~
        +get_elevation_rad(lat_rad: f64, lon_rad: f64) Option~f64~
    }

    class GeoTiffTile {
        +width: usize
        +height: usize
        +bounds_rad: (f64, f64, f64, f64)
        +elevations: Vec~Option~f32~~
        +get_elevation_rad(lat_rad: f64, lon_rad: f64) Option~f64~
    }

    class ElevationGrid {
        +crs: ElevationGridCrs
        +bounds: [f64; 4]
        +width: usize
        +height: usize
        +samples: Box~[f64]~
        +nodata: Option~f64~
        +sample(lat, lon) Option~Option~f64~~
    }

    class TerrainError {
        <<enumeration>>
        InvalidHeader
        MalformedData
        TileNotLoaded
        RgbDecodeError
        GeoTiffError
    }

    TerrainEngine "1" *-- "*" DtedTile : stores DTED
    TerrainEngine "1" *-- "*" RgbElevationTile : stores RGB
    TerrainEngine "1" *-- "*" GeoTiffTile : stores GeoTIFF
    TerrainEngine "1" *-- "*" ElevationGrid : LRU scalar grids
    TerrainEngine ..> TerrainError : may fail with
    TerrainEngine ..> AltitudeMode : resolves using
    TerrainEngine ..> AltitudeUnknownPolicy : handles missing samples
```

---

## 4. Multi-Source Bilinear Interpolation & Sampling

For any geographic coordinate $(\phi, \lambda)$, `TerrainEngine::get_elevation_status` evaluates loaded sources in this order:
1. **Scalar `ElevationGrid`s newest first:** A covering grid is authoritative even when a contributing sample is NoData (`Some(None)`); it does not fall through and hide an unknown cell using older data.
2. **DTED:** If no grid covers the coordinate, query loaded DTED $1^\circ \times 1^\circ$ cells with bilinear interpolation over arc-second samples.
3. **RGB Slippy tiles:** If DTED does not cover it, query loaded Web Mercator RGB tiles (highest zoom $Z$); interpolate decoded samples in pixel coordinates $(u, v)$.
4. **GeoTIFF raster:** Last, query registered TIFF tile bounds and interpolate by $(col,row)$ with NoData handling.

For GeoTIFF tiles, the parser maps tiled blocks back into the global raster matrix. Compression and predictors are decoded before values are converted to elevation samples; compressed bytes are never interpreted directly as floating-point heights.

---

## 5. Vertical Profile Algorithm (2.5D Cut)

1. **Geodetic Sampling:** For each straight segment of the route, cumulative geodetic distance is calculated using Vincenty / Haversine geodesics.
2. **Step Division:** Path is discretized into uniform metric steps (e.g. $500\text{m}$).
3. **Position Interpolation:** Intermediate coordinates $(\phi_i, \lambda_i)$ are computed via direct geodetic projection.
4. **Altimetric Sampling:** The multi-source `get_elevation` engine query resolves ground altitude for each sample point.
5. **Structured Return:** Returns sequential `ProfilePoint` list containing distance, elevation, and 3D coordinate.

---

## 6. Altitude Resolution

Altitude placement is separate from raster sampling. `TerrainEngine::resolve_altitude` first obtains the ground sample when required and then applies `AltitudeMode`:

| Mode | Result |
|---|---|
| `Absolute` | Input height unchanged |
| `ClampToGround` | Ground elevation |
| `RelativeToGround` | Ground elevation plus input offset |
| `RelativeToMesh` | Mesh elevation plus input offset; ground is the fallback when no mesh height is supplied |

`AltitudeUnknownPolicy` controls missing samples. `Reject` is appropriate for safety-critical operations; `UseAbsolute` and `UseZero` are explicit compatibility fallbacks. Vertical exaggeration is visual-only and is not applied by the resolver.

---

## 7. Visual Terrain Analysis

The current SDK renderers derive two primary visual attributes from neighboring elevation samples:

- **Surface Normals:** $\vec{N} = (-dz/dx, -dz/dy, 1)$, normalized and stored per vertex for Phong fragment shading.
- **Slope:** $\arctan(\sqrt{dz/dx^2 + dz/dy^2})$, expressed in degrees.

The TypeScript `TerrainLayer` and native `WgpuGpuPipeline` support the following rendering modes via fragment shaders:
- `hypsometric`: Elevation color ramp.
- `hillshade`: Dynamic analytical illumination from configurable solar azimuth and altitude without mesh rebuild.
- `slope`: Color coding based on local gradient.
- `hybrid`: Combination of hypsometric tint and hillshade.
- `textured`: Web Mercator XYZ raster tile draping (TypeScript SDK).
- `taws`: Tactical / CFIT terrain awareness alert based on aircraft reference altitude.
- `contours`: Procedural antialiased isolines rendered directly in the fragment shader via screen-space derivatives (`fwidth`).

These values are visual products; they do not modify the elevation returned by `TerrainEngine` or the altitude resolver.
