# Implementation roadmap

This page tracks unfinished integration and publication work. Implemented behavior is documented in [map guides](../guides/maps/README.md), [terrain/altitude](../guides/terrain.md), [architecture](../architecture/README.md) and [API reference](../reference/README.md); those contracts are not duplicated here.

## Map Core and OGC milestones

| Phase | Status | Delivered | Remaining |
|---|---|---|---|
| 0: specification | Complete | Workspace separation, transport-free boundaries and documented four-dimension review gate | No specification gate deliverable remaining; signature freeze still gates final release |
| 1: Map Core foundation | Complete | CRS/bounds/tile/format contracts and validated response models | No foundation deliverables remaining |
| 2: pure OGC builders | Complete | WMS/WMTS/WFS/WCS queries, capability parsing and invalid-input tests | No builder deliverables remaining |
| 3: native providers | Complete | Injected transports, WMS/WFS/WCS decoders/sources and WMTS adapter | Further transport policy depends on host use cases |
| 4: browser providers | Complete | Cancellable/retriable/limited client, decoders, ImageBitmap/WebGL helpers and WMS/WFS/WCS source adapters | Wire-v1 bindings are documented under Phase 6; further service codecs remain subject to supported-format policy |
| 5: 2D/2.5D/3D integration | Partial | WMS/WFS/WCS shared rendering; bounded WFS property paint rules (browser + native opt-in); sampled whole-grid LOD/report integrated with browser `TerrainLayer.setLod` and native terrain rebuilds; local antimeridian terrain sampling; shared wrapped-WGS84 splitter; browser two-request WMS atlas plus wrapped `WmsLayer`; native two-request WMS atlas source plus `WgpuWmsImage::new_wrapped`; same-resolution patch geometry, pixel-proportional U ranges, shared seam terrain samples and Rust/TS fixtures; WCS node/cell-center registration, feet/metre conversion, injected geoid correction and native TIFF sample/band support; browser/native CPU sampling of rendered triangles and mesh-aware altitude resolver helpers; native demo shared-depth pass; browser/native volumetric depth-tested, non-writing alpha pipelines; shared camera fixtures; offscreen WMS/WFS/depth/LOD/volumetric/mesh-altitude/antimeridian pixel tests | Production/manual visual acceptance in interactive browser and native demos. Full visible-globe/polar coverage, genuinely coordinated adaptive LOD across separate overlay parameterizations, and native demo placement controls remain future extensions (no corresponding current demo world-space entity) |
| 6: publication/compatibility | Complete for Map Core wire-v1 surface | Versioned pure JSON facade for WMS/WMTS/WFS/WCS requests, bounded capabilities summary and model validation; WASM coded-error wrappers; caller-buffer C exports with status/error contract; generated C header and linked external C consumer; shared Rust/WASM/C fixtures; strict isolated npm package consumer; header/declaration CI gates and unreleased compatibility notes | Registry publication/release is intentionally not performed by this implementation task |

“Complete” applies to the phase's delivered increment, not to every possible OGC service variant. Unit, provider and GPU gates are listed in the [testing guide](../guides/testing.md); test counts and historical timings are intentionally omitted.

The Phase 5 row's native-demo altitude-control follow-up is conditional: the current demo has no world-space placement entity (its simulated radar targets are egui overlays), so adding controls now would be misleading. Revisit that item when a real world-space placement workflow exists.

Closure step 4 selects and pixel-tests independent bounded resolutions for current terrain/WMS/WFS paths; the roadmap row's shared-LOD item denotes a future refinement, not a failure of that chosen acceptance contract. Production visual acceptance in step 7 remains pending. The browser demo was captured at 1440×960 with three canvases and no JavaScript exceptions, but it fell back to synthetic DTED because the configured 5400×3600 GeoTIFF exceeds Core's 16,777,216-sample limit; that is not production-data acceptance. A Wayland display exists, but the native demo was only launched under a time limit and emitted EGL/DRI2 warnings; no screen-capture utility is installed to inspect its frame. Headless browser WebGL and native WGPU pixel tests do not substitute for interactive production-demo sign-off.

The current WCS terrain subset also includes a native first-IFD, top-left TIFF scalar decoder for UInt8/UInt16/Int16/Float32/Float64. Multichannel GrayA/RGB/RGBA requires the explicit zero-based `fetch_tiff_band` API. The decoder does not infer GeoTIFF georeferencing, registration or nodata tags; the browser numeric terrain adapter remains JSON.

## Phase 5 closure plan

This is the proposed implementation order for the remaining Phase 5 scope. Phase 5 stays **Partial** until the automated gates pass and the final browser/native production-scene visual checklist is explicitly recorded. Do not broaden format claims or mark the phase complete just because one adapter/test passes. This session had a Wayland display but no screen-capture utility for inspecting it; a time-limited native-demo launch emitted EGL/DRI2 warnings, so interactive production visuals remain unsigned.

### API and invariant baseline

Keep these existing contracts stable through the follow-up increments:

- WCS scientific samples remain distinct from terrain height until an explicit `CoverageTerrainInterpretation` is supplied; no inferred unit, datum or registration.
- Terrain LOD is opt-in, whole-grid and bounded. Its report describes tested residuals only; it is not a global error bound, and unsampled ridges/nodata may remain undetected.
- `TerrainLayer.getMeshHeightAt` and `WgpuGpuPipeline::terrain_mesh_height_at` sample the last successfully rendered CPU triangle set. Holes/out-of-patch/2D return no mesh height; placement helpers preserve the core's ground fallback when that height is absent.
- `TerrainLayer.resolveAltitudeAt` and `WgpuGpuPipeline::resolve_altitude_at_mesh` pass the sampled rendered height to the core `RelativeToMesh` resolver. Integration tests cover mesh height plus input offset and nodata; the current native demo only has screen-space radar targets, so no fake mesh-placement control was added.
- Depth-tested volumetric alpha is ordered, non-depth-writing blending—not OIT. Existing `new` pipelines and sheetless WFS paint remain compatible.

### Design review dimensions

| Dimension | Phase 5 invariant / decision |
|---|---|
| **Safety and correctness** | Validate external samples and topology before installing/replacing data. Preserve nodata as unknown, never bridge a detected hole, clamp or silently reinterpret units/CRS, and keep failed mesh/style replacement atomic. Check camera/projection failures distinctly from missing terrain. |
| **API ergonomics and compatibility** | Add opt-in, named interpretation/LOD/render-pass contracts. Do not add required fields to existing public option structs, change fixed-grid defaults, silently broaden `RelativeToMesh`, or make style-sheet behavior override legacy color/fill options without an explicit sheet. |
| **Performance and allocations** | Bound decoded bytes, sample calls, grid level, triangles, draw ranges and retained CPU mesh memory. Reuse one bounded source lattice across LOD candidates; include terrain/projection/camera/LOD inputs in cache invalidation. Do not use GPU readback for mesh-height queries. |
| **Contracts and testing** | Reuse shared fixtures across Rust and TypeScript. Each geometry/provider change gets unit tests first, then rendered-pixel/native WGPU and browser WebGL checks. Use `cargo check`/targeted tests between Rust steps; run typecheck and targeted Vitest after TS steps. Manual production scenes remain a distinct final acceptance gate. |

### Atomic implementation steps

1. **Freeze a supported-data matrix — complete for the current JSON/TIFF subset.** Browser/native JSON supports one scalar per grid cell with validated declared sample types, 64 MiB bodies and 16,777,216 sample limits. Native TIFF supports first-IFD, top-left Gray/GrayA/RGB/RGBA UInt8/UInt16/Int16/Float32/Float64, capped at 64 MiB, 8,192 per side and 8,388,608 pixels; TIFF georeferencing and metadata-derived nodata are not inferred. The shared interpretation fixture compares registration, unit, geoid correction and nodata. CMYK/palette and rotated/reflected TIFF are rejected.
2. **Native TIFF scalar decoder and explicit band selection — complete for its declared subset.** Single-channel decoding preserves UInt8/UInt16/Int16/Float32/Float64; `fetch_tiff_band(index)` selects one channel explicitly from supported multichannel images and rejects invalid indexes. Browser numeric coverage remains JSON. Additional formats still require explicit sample/registration/unit/datum semantics, bounded decompression and atomic installation; no TIFF band or geospatial metadata is inferred.
3. **Partition local globe patches at the antimeridian — complete for wrapped WMS atlases.** The pure Map Core WGS84 splitter, browser two-request atlas source/`WmsLayer` integration, native two-request atlas source/`WgpuWmsImage::new_wrapped`, same-resolution patch geometry, pixel-proportional U ranges and shared seam terrain samples are implemented and fixture-tested. Both sibling patches use one common fixed subdivision. Full visible-hemisphere and polar coverage are separate. Gate passed for two-patch requests, continuous atlas UVs, no wraparound triangles and bounded atlas/source buffers.
4. **Choose an LOD policy for current overlays — retain independent bounded levels.** Browser depth tests use an 8-subdivision WMS drape over the adaptive terrain mesh; native depth tests use a 16-subdivision WMS mesh with a 32-level terrain report. Both use a sloped WCS grid and verify terrain/imagery/feature occlusion across 2D/2.5D/3D. This validates these fixtures, not arbitrary WFS-fill conformity or a universal geometric error bound. Future shared adaptive LOD is a separate increment; never refine WFS fill and outlines independently, and preserve feature ownership, holes, aggregate budgets and failed-update rollback.
5. **Mesh-height helper and caller audit — complete for current application APIs.** `TerrainLayer.resolveAltitudeAt` and `WgpuGpuPipeline::resolve_altitude_at_mesh` pass the current retained triangle sample to the core resolver, preserve source height and handle no-surface/nodata in tests. The browser/native application audit found no world-space object-placement callers; native demo targets are screen-space egui overlays. Do not add fake altitude controls to them. When a real world-space placement feature is introduced, integrate these helpers there and add a caller-level browser/native fixture.
6. **Inventory depth policy — complete for currently active pipelines.** Browser/native volumetric airspace has tested depth-test/no-write variants, native styled WFS is exercised with a depth attachment, and existing Canvas symbols/radar/wind/HUD are classified as depthless ordered screen overlays. Revisit other pipelines only when an active world-space consumer/attachment is identified. OIT and cyclic-intersection transparency remain out of scope.
7. **Run production visual acceptance — pending.** Launch browser and native demos with target WMS/WFS/WCS/terrain scenes; inspect 2D/2.5D/3D, poles/antimeridian, nodata edges, narrow ridges, transparency, resize/minimize and native HUD overlays. Record environment, scenes and limitations in the testing guide; automated fixtures do not substitute for this gate.

The current session has a Wayland display, but the native demo was only launched under a time limit and emitted EGL/DRI2/Zink warnings; no screen-capture utility is installed to inspect its rendered frame. Headless browser WebGL and native WGPU pixel tests pass; they do not provide interactive production-demo visual sign-off.

### Current step status

| Step | Status | Evidence / remaining scope |
|---|---|---|
| 1 — Supported WCS data matrix | **Complete for advertised subset** | JSON and native TIFF sample, byte, dimension, registration, unit, datum, channel and nodata limits are listed in the WCS guide; shared JSON interpretation fixture plus TIFF signed/float/band rejection tests pass. |
| 2 — Sample-preserving native TIFF | **Complete for declared subset** | Native TIFF scalar decoder and explicit band selection preserve supported values; browser numeric WCS remains JSON. Other containers, georeferencing metadata and automatic tag inference are intentionally unsupported. |
| 3 — Local antimeridian WMS atlas | **Complete for wrapped local extents** | Shared splitter, browser/native split requests, atlas composition, same-level patch meshes, U ranges, seam sample deduplication and pixel fixtures pass. Polar/full-globe coverage is separate. |
| 4 — LOD policy | **Complete for current overlays using independent bounded levels** | Browser 8-cell WMS drape vs terrain LOD, and native 16-cell WMS mesh vs 32-cell terrain LOD, are exercised on a sloped WCS fixture. This verifies fixture occlusion, not a universal geometric error bound or coordinated WFS-fill LOD. |
| 5 — Mesh-relative altitude API/caller audit | **Complete for current call sites** | Browser/native helpers feed rendered-triangle height into the core resolver; browser/native tests cover offset and nodata. No current world-space demo placement consumer exists; radar targets are screen-space. |
| 6 — Active depth policy inventory | **Complete for active pipelines** | Canvas layers are documented screen-space overlays; map, styled WFS and volumetric depth paths have state/occlusion pixel tests. OIT and new/future renderers remain separate. |
| 7 — Production visual acceptance | **Pending** | Requires interactive browser/native review. This headless environment ran deterministic WebGL/WGPU pixel suites and compiled the demo, but cannot claim manual production-scene sign-off. |

After each future atomic step: run targeted tests, then relevant package/workspace gates. Update the Phase 5 row only with the exact behavior and evidence delivered; keep it partial until the manual acceptance step is recorded.

## Binding and release work

### Publication API review gate

The published wire-v1 surface is intentionally pure: versioned WMS/WMTS/WFS/WCS URL construction, capabilities request/summary parsing, and validated response descriptors. Transport execution, authentication, renderer/cache handles, codecs, topology repair and automatic scientific-grid-to-terrain conversion are not Map Core binding responsibilities.

- **Safety:** validate boundary DTOs rather than trusting public Rust fields; reject malformed/unbounded XML, inconsistent CRS and invalid dimensions before allocation or rendering. C inputs are borrowed for the call, and outputs must have explicit ownership/capacity contracts. Do not introduce process-global last-error state.
- **API ergonomics:** expose canonical request operations and stable `OL-CORE-MAP-*` codes; distinguish general WMTS matrix metadata from XYZ convenience APIs. Preserve existing SDK adapters or record intentional behavior changes in the changelog.
- **Performance/allocations:** bound XML bytes/depth/identifier counts and transport reads before materializing complete bodies. Include bridge copies and decoded numeric samples in memory budgets.
- **Contracts/testing:** use shared fixtures for Rust/WASM/C request/error behavior, generated declaration/header consumer checks, and package imports outside workspace aliases. Run `cargo check` between atomic Rust changes and the relevant workspace/browser/GPU gates before acceptance.

The current audit identified prerequisite fixes in query/fragment handling, WMS axis serialization, legacy capabilities identification, malformed XML rejection, streaming response budgets and mesh-altitude precedence; these are addressed and covered by fixtures. Phase 6 is considered complete for the local wire-v1 API only after Rust, browser, C-consumer and package gates pass. Publishing a release or registry artifact is not part of this roadmap increment.

- The intended Map Core operations/models and stable error mapping are available through WASM and C; intentional omissions are recorded in [binding exposure](../reference/bindings.md#core-api-exposure-inventory).
- The C header and TypeScript/WASM declarations regenerate in CI; an isolated strict TypeScript package consumer and linked external C consumer exercise them.
- Changelog notes and local release compatibility gates are present; no package registry or release action is performed.
- Shared camera/projection fixtures cover attitude, poles and antimeridian in Rust and real WASM. Rust, WASM and C-FFI tests consume the same canonical WMS request fixture; the separately linked C consumer checks caller-buffer sizing, no-partial-write behavior and stable error status/code.

## Altitude follow-ups

The altitude-model/controller/binding implementation is present. Browser and native terrain renderers expose helpers that sample effective height from retained CPU triangles and feed it to the core resolver; integration tests cover mesh-relative height and nodata behavior in 2.5D/3D. Remaining work is using these APIs in application-specific object-placement workflows and adding equivalent placement controls in the native demo. The core resolver preserves its compatibility ground fallback if no mesh height is supplied. Use [the terrain guide](../guides/terrain.md) for current behavior.

## Acceptance rules

Changes must keep Core/Map Core free of network/filesystem dependencies, units/CRS explicit, unknown/nodata preserved and work/allocation bounded. Verify geometry separately from transport and rendered pixels. Compare browser/native behavior through shared fixtures. Run the relevant [workspace and GPU gates](../guides/testing.md) before treating an increment as complete.
