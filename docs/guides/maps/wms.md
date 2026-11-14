# WMS rendering integration

WMS images can now be rendered by the browser layer stack and the native WGPU raster pipeline. The source fetches one image; changing display dimension rebuilds geometry without changing the request or downloading the image again.

## Coordinate and terrain contract

- Bounds are `[west, south, east, north]` in CRS units. EPSG:4326 uses longitude/latitude degrees; EPSG:3857 and EPSG:900913 use Web Mercator metres.
- WMS 1.3.0 request serialization swaps EPSG:4326 bounds into latitude/longitude axis order. This corrects the previous x/y wire serialization. Applications that manually pre-swapped bounds must now supply ordinary x/y bounds.
- Image UV `(0, 0)` is the north-west corner. Rows progress southward.
- The image is tessellated into a grid (16 cells per axis by default, configurable from 1 through 64).
- 2D uses the controller projection and zero height. 2.5D uses projected x/y and terrain height when draping is enabled. 3D uses WGS84 ECEF and clips triangles to the camera-facing ellipsoid tangent plane, interpolating UVs at the horizon.
- Draping is opt-in. Without it, imagery lies at zero ellipsoidal height. With it, terrain is queried through the existing terrain engine; unknown samples leave holes. The renderer does not silently convert missing elevation to zero.
- Ordinary `bounds` remain ordered and in-domain. Browser callers with an explicit `wrappedExtent` can use `WmsMapSource` to issue at most two ordered EPSG:4326 `GetMap` requests, compose their bitmaps into a bounded atlas, then let `WmsLayer` render two same-resolution mesh patches with pixel-proportional U ranges. Atlas composition is browser-only; native exposes the shared splitter and patch-mesh builder but still needs a native source/texture atlas adapter. Neither path currently shares terrain source samples across patch builds or coordinates the adaptive terrain mesh/LOD with imagery.

The horizon test models the reference ellipsoid. Sampled terrain/imagery/feature occlusion is now covered by [shared depth integration](depth.md). Adaptive tessellation, complete globe terrain coverage and production visual validation remain follow-up work.

## Browser

```ts
import { OgcHttpClient, WmsMapSource, WmsLayer } from "olayer-sdk";

const source = new WmsMapSource(new OgcHttpClient(), {
  endpoint: "https://maps.example/ows",
  layers: "imagery",
  crs: "EPSG:4326",
  bounds: [-47, -24, -46, -23],
  width: 512,
  height: 512,
});
const layer = new WmsLayer("imagery", source, {
  subdivisions: 32,
  drapeTerrain: true,
});
// Load terrain into controller.terrainEngine before enabling draping.
await layer.load(controller.gl, abortController.signal);
controller.layerManager.addLayer(layer);
controller.triggerActive();
```

For a local geographic extent that crosses the dateline, use the explicit wrapped contract instead of unordered `bounds`:

```ts
const wrappedSource = new WmsMapSource(new OgcHttpClient(), {
  endpoint: "https://maps.example/ows",
  layers: "imagery",
  crs: "EPSG:4326",
  wrappedExtent: { westDegrees: 170, southDegrees: -10, eastDegrees: -170, northDegrees: 10 },
  width: 1024,
  height: 512,
});
const wrappedLayer = new WmsLayer("date-line-imagery", wrappedSource, { subdivisions: 32 });
await wrappedLayer.load(controller.gl, abortController.signal);
controller.layerManager.addLayer(wrappedLayer);
```

The source requests proportional widths for the two ordered BBOX halves and composes their image bitmaps into one width/height-limited atlas. Geometry patches use U ranges based on the actual pixel split, so rounded patch widths do not stretch the source image at ±180°. The service must permit both BBOX requests and browser CORS; unsupported/failed patch loads do not replace an already installed layer texture.

`WmsLayer.load` owns and closes decoded bitmaps after upload, replaces existing textures only after a successful upload, and ignores obsolete loads after another load or destruction. Call `destroy(gl)` when removing the layer; the controller also destroys its active layers during teardown. Geometry is rebuilt on each static render so projection, mode, camera, and terrain updates take effect. The layer establishes and restores depth/blend state; fully transparent pixels do not write depth. See the shared depth contract.

## Native

```rust,ignore
use olayer_native::{WgpuWmsImage, WmsMeshOptions};

let image = source.fetch()?; // WmsMapSource<T>, with injected NativeOgcClient<T>
let mut gpu_image = WgpuWmsImage::new(
    &device, &queue, &pipeline, &image, &controller,
    WmsMeshOptions { subdivisions: 32, drape_terrain: true },
)?;
// After changing the camera, projection, view mode, or loaded terrain:
gpu_image.rebuild(&device, &controller)?;
// Update pipeline.uniform_buffer with the controller's current view-projection matrix,
// then draw inside the matching color/depth pass (use WgpuGpuPipeline::with_depth):
gpu_image.render(&pipeline, &mut render_pass);
```

For a wrapped EPSG:4326 extent, use the native atlas source and matching renderer constructor. It issues each ordered BBOX request with a proportional integer width, decodes each patch as bounded RGBA8, and composes one atlas before GPU upload:

```rust,ignore
use olayer_map_core::{ImageFormat, UrlParts};
use olayer_native::{WmsWrappedMapSource, WmsWrappedMapSourceConfig, WmsWrappedExtentDegrees, WgpuWmsImage, WmsMeshOptions};

let atlas = WmsWrappedMapSource::new(
    native_ogc_client,
    WmsWrappedMapSourceConfig {
        endpoint: UrlParts::new("https://maps.example", "ows"),
        layer: "imagery".into(),
        extent: WrappedWmsExtentDegrees { west: 170.0, south: -10.0, east: -170.0, north: 10.0 },
        width: 1024,
        height: 512,
        format: ImageFormat::Png,
    },
).fetch()?;
let image = WgpuWmsImage::new_wrapped(
    &device, &queue, &pipeline, &atlas, &controller,
    WmsMeshOptions { subdivisions: 32, drape_terrain: true },
)?;
```

Atlas inputs are limited to 8192 pixels per side and 16,777,216 total pixels. Both patch requests and the atlas must succeed before a renderer handle is created. Native patch meshes currently reuse samples at the shared ±180° edge but use the explicitly supplied common fixed subdivision; coordinated adaptive terrain LOD remains pending.

Dropping `WgpuWmsImage` releases its GPU resources. The source rejects conflicting CRS metadata and responses whose decoded dimensions differ from the request. GPU upload validates RGBA byte length and device texture limits. `build_wms_mesh` is available separately for geometry inspection without a GPU.

## Reproducible verification

`tests/fixtures/wms/` contains a shared four-color PNG, geographic bounds, and a 500-metre Mapbox RGB terrain sample. These fixtures are entirely local.

```sh
cargo test --workspace --exclude olayer-desktop-demo
# Requires a headless WGPU adapter; Mesa software rendering is sufficient.
cargo test -p olayer-native wms_image_renders_into_offscreen_pixels_in_all_modes -- --ignored --nocapture
cd sdk/ts
npm run test:run
npm run typecheck
# Starts a local Vite fixture server and headless Chrome through Puppeteer.
npm run test:wms:browser
```

The native offscreen test fetches and decodes the fixture through `WmsMapSource`, uploads it once, changes display modes, draws through the raster pipeline, and reads the framebuffer. The browser test uses `WmsMapSource`, `WmsLayer`, the actual controller terrain engine, and `LayerManager`; it checks corner colors at their projected geographic locations in each mode and asserts that exactly one correctly ordered WMS request was made. Unit tests cover terrain heights and holes, image orientation, clipping, CRS conversion, cancellation, failed uploads, and cleanup.

WCS JSON coverage-to-terrain integration is documented in [the WCS terrain guide](wcs-terrain.md). The GPU pixel checks now drape imagery over the shared WCS elevation fixture. WFS point, line and polygon-outline rendering is documented in [the WFS guide](wfs.md); phase 5 remains partial.
