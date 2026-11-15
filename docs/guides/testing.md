# Testing and validation

Build WASM before installing/running the TypeScript SDK, as described in [getting started](../getting-started/README.md). Commands below are the maintained verification entry points; counts/timings vary with the checkout and environment.

## Rust without a desktop window

From the repository root:

```sh
cargo test --workspace --exclude olayer-desktop-demo
cargo clippy --workspace --exclude olayer-desktop-demo --all-targets
cargo fmt --all --check
```

Core and Map Core tests cover pure math/contracts. Native tests cover adapters, geometry and C-FFI. Rust workspace tests include pure WASM-crate tests; browser-specific wasm-bindgen tests are separate. The desktop demo is excluded from headless operations.

Native builds regenerate [the C header](../../sdk/native/libolayer_native.h). CI verifies that it matches the committed artifact. Existing Clippy warnings are not equivalent to a warnings-as-errors gate.

## TypeScript and WASM

With `sdk/ts` as the working directory:

```sh
npm run test:run
npm run typecheck
npm run build
```

For wasm-bindgen browser tests, use `sdk/ts/wasm`:

```sh
wasm-pack test --headless --chrome
```

Vitest tests that use real WASM initialize it synchronously, for example:

```ts
import { initSync } from "olayer-wasm";
import { readFileSync } from "node:fs";
initSync({ module: readFileSync("wasm/pkg/olayer_wasm_bg.wasm") });
```

## GPU integration checks

From the repository root, with a headless WGPU adapter available:

```sh
cargo test -p olayer-native -- --ignored --nocapture
```

The explicitly ignored native GPU checks cover WMS, WFS outlines, polygon fills/holes, per-feature WFS paint snapshots, shared terrain/imagery/feature depth, and translucent volumetric depth participation. Mesa software rendering can supply the adapter. These are distinct from the ordinary headless unit-test run.

With `sdk/ts` as the working directory:

```sh
npm run test:wms:browser
npm run test:wfs:browser
npm run test:wfs-fill:browser
npm run test:depth:browser
npm run test:volumetric:browser
npm run test:package
```

The `test:*:browser` commands start a local Vite server and headless Chrome through Puppeteer. They use local assets under [the shared fixtures](../../tests/fixtures), not a live GeoServer. `test:package` packs and installs the SDK in an isolated consumer, checks generated types and exercises ESM/CommonJS WASM initialization. Browser tests need permission to open a local port and launch a browser. See the [map guides](maps/README.md) for each scenario and its limits.

## Phase 5 production visual acceptance

Automated WebGL/WGPU pixel tests are not a substitute for interactive visual acceptance. The Phase 5 browser/native production-scene checklist remains pending until it has been inspected on an environment with real WMS/WFS/WCS/terrain sources and a usable native graphics device. Record the environment, selected scenes, view modes, and any rejected or degraded data here before changing the roadmap status.

Best-effort environment check on 2026-11-14:

- The first demo run used headless Chrome with SwiftShader at 1440×960 in stereographic 2D, 2.5D, and 3D. It rendered OSM tiles and simulated radar targets, but rejected the configured 5400×3600 `23S48_ZN.tif` because it exceeds Core's 16,777,216-sample limit, then fell back to synthetic DTED.
- A temporary 4000×3000 resampling of the real São Paulo GeoTIFF source (12,000,000 samples, 48,000,728 bytes) preserved the source bounds and NoData sentinel. The derivative was accepted by the unmodified Core parser under its normal sample cap and served only to the browser/offscreen runs; neither source nor derived data is in the repository.
- Headless Chrome with SwiftShader at 1440×960 rendered the browser demo in stereographic 2D, 2.5D, and 3D with that real terrain, the live terrestris `SRTM30-Colored` WMS (`https://ows.terrestris.de/osm/service`), and a live HydroShare WFS station query. The WFS response contained 44 Brazil station features. I inspected all three screenshots. The 3D interaction also fetched the two real WMS patches crossing the antimeridian and rendered the resulting atlas. The final run had no WMS/WFS failures or JavaScript exceptions; the absent `/favicon.ico` produced a harmless 404. Images were temporary and are not checked in.
- The live WFS query exposed a CRS omission in `WfsRequestBuilder`: its BBOX values had no CRS identifier, so GeoServer interpreted projected metres in the feature type's default CRS and returned no features. Rust and TypeScript builders now append the explicit BBOX CRS and expose an explicit axis-order choice: the default preserves the API's `[minX, minY, maxX, maxY]` tuple, while the CRS mode serializes EPSG:4326 in latitude/longitude authority order. Contract tests cover both forms; the live HydroShare request verified the default XY form returns features. HydroShare only accepts `application/json`, so this run selected that documented output format explicitly.
- The live 3D pan also exposed camera-longitude normalization crossing `+π`. The browser controller now normalizes every 3D pan back into `[-π, π)` before updating its projection. Pure boundary/multiple-turn tests pass, and the live date-line pan completed at approximately `-177.5°` with the WMS wrapped atlas still rendered.
- Native headless WGPU frames were rendered and inspected on llvmpipe with the same real DEM, live WMS imagery, and the 44-feature WFS collection: a 2.5D draped local scene, a 3D global WMS globe, and a live wrapped-WMS dateline scene.
- `WGPU_BACKEND=vulkan cargo test -p olayer-native -- --ignored` passed all 8 headless GPU pixel tests, including wrapped WMS, WFS, shared-depth, and volumetric scenes. Mesa emitted EGL/DRI2/Zink warnings, but the offscreen tests exited successfully.
- A public HydroShare WCS 2.0.1 endpoint was reachable and returned bounded TIFF coverages. The sample `oahu_dem_WGS84` advertises `GRAY_INDEX` with `W.m-2.Sr-1`, not a trustworthy elevation unit, and its spatial axes are `Lat`/`Long`; a bounded GetCoverage succeeded with those explicit axes and no size scaling. It was not used as terrain, and the current generic x/y-plus-size source request was not validated against this service. Do not infer height units from the layer name. A target WCS elevation coverage with declared vertical units/datum and a compatible explicit axis/size request is still needed for production terrain sign-off.

Follow-up on 2026-11-15:

- WSLg's native demo window **can** be captured from the Windows host via `msrdc`/`user32.dll` and `System.Drawing`, despite X11 root capture returning `BadMatch`. Captures of the native 1280×720 HUD/map window were obtained with the real São Paulo DEM in the default projection, 2.5D and 3D startup configurations. The earlier statement that no capture path exists was superseded by this discovery. The screenshots are temporary and not checked in as complete acceptance evidence.
- The native demo now accepts a bounded local GeoTIFF via `OLAYER_TERRAIN_GEOTIFF` (64 MiB file limit; normal Core sample limit), optional `OLAYER_VIEW_MODE` (`Stereographic`, `LCC`, `Mercator`, `2.5D`, `3D`) and an opt-in WMTS URL/layer pair (`OLAYER_WMTS_URL`, `OLAYER_WMTS_LAYER`). When both WMTS overrides are set, the demo registers the source, enables tile requests, and opens its WMTS status panel. Defaults remain unchanged. A subsequent review caught tile requests incorrectly tied to the visible WMTS panel; requests now run from the frame update even when the panel is collapsed or HUD hidden, with a UI-independent regression test. A live `ne:world` HydroShare WMTS tile was independently retrieved with the demo's EPSG:900913 query convention, but the interactive demo's WMTS tile visibility was not conclusively confirmed; WSLg input/foreground handling was intermittent. The native offscreen renderer's live WMS/WFS evidence remains separate from this demo attempt.
- To reproduce the native real-data attempt, produce a bounded GeoTIFF within both the 64 MiB file and Core sample limits, then set `OLAYER_TERRAIN_GEOTIFF=/absolute/path/to/terrain.tif`, `OLAYER_WMTS_URL=https://geoserver.hydroshare.org/geoserver/gwc/service/wmts`, `OLAYER_WMTS_LAYER=ne:world`, and optionally `OLAYER_VIEW_MODE=2.5D` before `cargo run -p olayer-desktop-demo`. These live-service settings are examples, not a checked-in dataset or a guarantee that an external WMTS service will remain available.
- Native interactive resize/minimize, map/HUD compositing with confirmed live WMTS, and full production WCS elevation interpretation still lack sign-off. The available HydroShare WCS coverage declares radiance, not elevation units. A target WCS service with explicit trustworthy vertical units/datum and a repeatable native interaction/capture environment are required before Phase 5 can be marked complete.
- A separate public USGS 3DEP WCS 2.0.1 (`DEP3Elevation`) advertises a float32 coverage with `x y` EPSG:3857 spatial axes, but its `DescribeCoverage` band unit is `unknown`. The service's REST description identifies the 3DEP bare-earth DEM yet does not declare a vertical datum/unit for that individual WCS response. It was not installed as metrically interpreted terrain; a documented unit/datum assignment remains necessary.

These checks extend the browser and native-renderer evidence, but they do **not** pass the complete Phase 5 interactive production visual acceptance gate. Record the remaining verified source and interaction results before changing the roadmap status.

## Symbols and performance

With `tools/symbol-compiler` as the working directory:

```sh
npm ci
npm test
```

From the repository root:

```sh
cargo bench -p olayer-core
cargo bench -p olayer-native --bench grid_generation
```

Record toolchain, hardware and scenarios alongside benchmark results. Historical sample timings are not performance guarantees. The [performance workflow](../../.github/workflows/performance.yml) provides the repository's scheduled benchmark command set.

## Documentation

```sh
python3 tools/check-docs.py
```

This checks local paths, Markdown heading anchors and documents reachable from the [documentation index](../README.md). It does not fetch external URLs or execute code snippets. The [CI workflow](../../.github/workflows/ci.yml) is the source for configured CI jobs; it uses Node 24 and checks Rust formatting, TypeScript contracts and SDK declaration/bundle generation alongside tests.
