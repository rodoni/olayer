# WCS elevation integration

Decoded WCS elevation grids can now drive the same terrain engine used for imagery, terrain meshes and altitude resolution in both SDKs. Switching between 2D, 2.5D and 3D does not download the coverage again. 2D remains flat; terrain-draped 2.5D uses projected coordinates and sampled height; 3D uses sampled height in ECEF.

## Supported grid contract

This increment supports the existing JSON scalar grid response: `{"width":3,"height":3,"samples":[...],"nodata":-9999}`. The request explicitly uses `FORMAT=application/json`. This is the SDK's JSON adapter contract, not a universal WCS response format; the service must support it. Native decoded `Coverage` values can also be installed directly.

- Bounds are `[west,south,east,north]`, in degrees for EPSG:4326 and metres for EPSG:3857/EPSG:900913. Other CRSs are rejected.
- Rows run north to south, columns west to east. Samples are **nodes**, with the outer nodes on the bounds. A one-node axis is constant across the extent. Cell-centred rasters require an explicit registration conversion first.
- Heights must be metres **above the ellipsoid**. Select an elevation coverage and convert other vertical datums/units before installation. Scientific values are not automatically interpreted as heights.
- Interpolation occurs in the grid's source CRS. Only samples with nonzero interpolation weights contribute. A contributing nodata sentinel produces unknown elevation, including at an overlapping older terrain source. Use `get_elevation_status` to preserve this state; the legacy scalar elevation getters retain their existing zero fallback.
- Grids are validated for finite values, ordered bounds, dimensions and sample count, with a limit of 16,777,216 nodes per grid in browser and native JSON paths (plus the 64 MiB response/decode-byte limit). NaN nodata sentinels are unsupported; use a finite sentinel.
- Each source owns a string identifier. Installation replaces that identifier atomically after validation. Latest installations take precedence over older grids and DTED/RGB/GeoTIFF sources. The engine bounds the number of grids using its configured cache capacity (default 64); oldest installations are evicted first.
- Unloading removes only the named grid. Clearing all terrain removes grids too. Unknown values leave holes in draped WMS geometry.

## Browser

```ts
import { OgcHttpClient, WcsRasterSource, WcsTerrainSource } from "olayer-sdk";

const terrain = new WcsTerrainSource("elevation", controller.terrainEngine,
  new WcsRasterSource(new OgcHttpClient(), {
    endpoint: "/ows", coverageId: "elevation", crs: "EPSG:4326",
    bounds: [-2, -1, 2, 1], width: 3, height: 3,
  }));
await terrain.load(abortController.signal);
controller.triggerActive();
// WmsLayer must use { drapeTerrain: true } to sample loaded terrain.
// Before freeing the controller:
terrain.unload();
```

`load` retains the previous grid on failure, accepts cancellation, and ignores obsolete completions after a newer load or `unload`. Source identifiers must be unique within an engine. Unload sources before freeing their engine. Bounds/options are snapshotted by `WcsRasterSource`; decoded dimensions must match the request.

## Native and C

```rust,ignore
// WcsCoverageSource<T>, with an injected NativeOgcClient<T>:
source.load_json_terrain(&controller.terrain, "elevation")?;
// Or install a previously decoded Coverage:
olayer_native::install_wcs_terrain(&controller.terrain, "elevation", coverage)?;
// Rebuild WMS geometry after terrain changes (drape_terrain: true).
controller.terrain.unload_elevation_grid("elevation");
```

`fetch_json` now requests JSON instead of TIFF. JSON nodata metadata is preserved; conflicting configured/response sentinels, mismatched request/bounds CRS and mismatched dimensions are rejected. Failed installation leaves the existing grid intact.

Scientific WCS wire support is deliberately narrow and explicit:

| Adapter | Accepted payload | Registration/semantics | Limits and rejections |
|---|---|---|---|
| Browser JSON scalar grid | One JSON numeric sample per node; UInt8, UInt16, Int16, Float32 or Float64 interpretation | Caller-selected node/cell-center registration, units and vertical reference | 64 MiB body and 16,777,216 samples; non-finite/out-of-declared-range values rejected |
| Native JSON scalar grid | Same one-sample JSON shape and sample types | Same explicit registration/unit/datum conversion boundary | 64 MiB body and 16,777,216 samples; converted output remains finite |
| Native TIFF scalar grid | First IFD, top-left Gray/GrayA/RGB/RGBA, UInt8/UInt16/Int16/Float32/Float64 sample format | Single-channel decoder uses one band; `fetch_tiff_band(index)` selects a channel explicitly. Request bounds/nodata supplied by caller; TIFF geospatial metadata is not inferred | 64 MiB input, 8,192 pixels/side and 8,388,608 samples; CMYK/palette, rotated/reflected orientation and unsupported sample formats rejected |
| Native PNG/JPEG image-to-coverage adapter | Exact single-band UInt8 or UInt16 luminance only | No automatic band selection or unit/datum interpretation | 8,192 pixels/side and 64 MiB decoder allocation; RGB/RGBA-to-luminance, signed, float and width conversion rejected |

TIFF decoding is a bounded scalar subset, not general GeoTIFF support: `fetch_tiff_band` selects a zero-based channel, but TIFF georeferencing/registration, vertical datum and nodata metadata are not inferred. The browser `ImageBitmap` WCS path is for visual imagery and is not a numeric/scientific sample decoder. Use the JSON scalar-grid adapter for browser elevation until an explicit sample-preserving numeric browser codec is implemented.

`WcsTerrainSource` accepts an optional explicit interpretation: `registration: "node" | "cell-center"`, `unit: "metre" | "international-foot" | "us-survey-foot"`, and `verticalReference: "ellipsoidal" | "orthometric"`. The default remains north-up node samples, metres and ellipsoidal height. Cell-center registration shifts multi-sample grid bounds inward by half a cell; one-sample axes remain constant over the declared extent. Orthometric values require an injected synchronous geoid provider returning undulation `N` in metres; conversion is `h = H + N`. Missing/nonfinite correction or conversion failure rejects the load before replacing the installed grid. Nodata sentinels remain unscaled and unknown.

The native adapter exposes the equivalent `CoverageTerrainInterpretation` and `GeoidUndulationProvider` through `install_wcs_terrain_with_interpretation`. Both integrations keep the scientific `Coverage` DTO unchanged and perform vertical adaptation only at the explicit terrain-install boundary. They do not infer units or datums from format strings or metadata labels.

The generated C header exposes `olayer_terrain_engine_load_elevation_grid` and `olayer_terrain_engine_unload_elevation_grid`. Load takes an EPSG code, four bounds, width/height, north-up f64 samples and an optional finite nodata sentinel. It returns 0 on success, -1 for invalid pointer/length inputs and -2 for invalid grid data. WASM exposes the equivalent `load_elevation_grid`/`unload_elevation_grid` methods; status queries serialize unknown height as `null`.

## Verification and remaining work

`tests/fixtures/wcs/elevation.json` supplies a shared local coverage. `tests/fixtures/wcs/terrain-interpretation.json` is consumed by native and real-WASM tests to compare cell-center registration, feet conversion, geoid undulation and nodata. Other tests exercise decoding, request format, terrain installation, all display dimensions, replacement and cleanup. Core tests cover orientation, weighted interpolation, Mercator coordinates and cache limits. C-FFI tests check installation, nodata and removal. Browser and native WMS pixel tests now use WCS elevation for terrain draping:

```sh
cargo test --workspace --exclude olayer-desktop-demo
cargo test -p olayer-native wms_image_renders_into_offscreen_pixels_in_all_modes -- --ignored --nocapture
cd sdk/ts
npm run test:run
npm run typecheck
npm run test:wms:browser
```

WFS points, lines and polygon outlines now use this terrain through the [feature layer](wfs.md). Optional [polygon fills](wfs.md) also sample this terrain. Broader WCS format/registration/datum adapters, adaptive terrain coverage, advanced transparency and production manual visual checks remain follow-up work. Sampled terrain/imagery/feature occlusion is documented in [shared depth integration](depth.md). The phase-5 status remains partial.
