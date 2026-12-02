# Architecture: Native Map Data Stack

This document details the architectural design and technical specification of the **Native Map Data Stack** component of the Olayer Native SDK.

---

## 1. Overview

The **Native Map Provider layer** groups source-specific I/O and cache adapters of the Native SDK. It uses transport-independent `olayer-map-core` contracts where a source needs OGC requests. Concrete sources cover different subsets; this is not one uniform WMS/WMTS/WFS/WCS implementation.

Network/file access, decoding, retries and cache ownership live at individual provider/source boundaries; CRS mathematics and OGC request construction remain in Core/Map Core. The concrete `GeoserverWmtsSource` has a bounded worker thread. Do not generalize that worker lifecycle to every native provider or decoder.

```mermaid
graph LR
    MC[Map Core / OGC Requests] -->|Typed requests| MP[Native Map Provider]
    HTTP[(HTTP / GeoServer)] -->|WMS / WMTS / WFS / WCS| MP
    Disk[(Local Disk)] -->|DTED / GeoTIFF| MP
    MP -->|Decoded data| TE[TerrainEngine / Renderers]
    Feed[1Hz Radar Feed] -->|Target Ingestion| IE[InterpolationEngine]
```

---

## 2. Data Source Abstraction (`MapDataSource`)

The native stack uses a generic `MapDataSource` trait to register multiple providers (terrain, raster, vector) behind a unified registry:
```rust
pub trait MapDataSource {
    fn id(&self) -> &str;
    fn clear_cache(&mut self);
    fn cache_size(&self) -> usize;
}
```
* `NativeMapDataStack` holds a `HashMap<String, Box<dyn MapDataSource>>` and provides:
  * `register_source(source: Box<dyn MapDataSource>) -> Result<(), String>`
  * `get_source(id: &str) -> Option<&dyn MapDataSource>`
  * `clear_cache()` — clears all registered sources.
  * `get_cache_size() -> usize` — aggregate cache size.
  * `GeoserverWmtsSource` uses a bounded LRU cache, deduplicates pending requests,
    rejects stale completions after cache clear, and shuts down its worker on drop.

---

## 3. OGC Provider Responsibilities

The native provider uses separate adapters over shared request contracts:

| Adapter | Result | 2D | 2.5D | 3D |
|---|---|---|---|---|
| WMS | decoded image | plane | draped texture | globe texture |
| WMTS | decoded tile | tile mesh | terrain texture | ECEF tile mesh |
| WFS | feature collection | projected vectors | terrain vectors | ECEF/billboards |
| WCS | raster coverage | overlay | elevation/grid | elevation/volume |

These are possible representations, not a promise that every adapter/service is validated in every view mode. `WmsMapSource`, `WfsFeatureSource` and WCS sources/decoders exist for bounded paths; `GeoserverWmtsSource` is the concrete asynchronous cached WMTS tile source. The rendering adapters have separate tests/acceptance scopes. New sources must use Map Core request/CRS/tile-matrix rules rather than duplicating them.

## 4. Terrain Ingestion (DTED)

Unlike the WebAssembly version (which consumes elevation tiles via HTTP requests managed by TypeScript), the Native SDK performs local and direct disk readings:
* **Format:** Supports reading of standard binary DTED files (Level 0, 1, or 2).
* **Spatial grid:** The SDK reads the UHL file header, extracts the tile's latitude/longitude, and passes the raw binary buffer to the Core's `TerrainEngine` through [load_tile](../../../../core/src/terrain).
* **Direct helpers:** `NativeMapDataStack` provides backward-compatible helpers:
  * `load_dted_file(path: &str, terrain: &mut TerrainEngine) -> Result<(), String>`
  * `load_dted_buffer(buffer: &[u8], terrain: &mut TerrainEngine) -> Result<(), String>`
* **Concrete source:** `TerrainDataSource` wraps a `TerrainEngine` and tracks loaded tiles so it can implement `clear_cache` and `cache_size`:
  * `load_file(path: &str) -> Result<(), String>`
  * `load_buffer(buffer: &[u8]) -> Result<(), String>`
  * `unload_tile(lat_deg: i32, lon_deg: i32) -> bool`
   * `get_elevation(lat_deg: f64, lon_deg: f64) -> Result<f64, String>`
* **GeoServer WMTS source:** `GeoserverWmtsSource` fetches and decodes raster
  tiles on a worker thread, deduplicates pending keys, bounds the decoded pixel
  cache, and terminates the worker when the final clone is dropped.
* **Demo integration:** The native demo can install fixture buffers or the checksum-verified, source-derived NOAA bed/geoid subset. This is sample/host wiring, not a provider-owned universal data-paging policy or live WCS conformance claim.

---

## 5. Dynamic Target Ingestion (Radar Feed)

Aircraft telemetry packets in the airspace (usually received from radar or ADS-B feeds at a frequency of 1 Hz) are injected into the system:
* **Dead Reckoning Setup:** The current state (latitude, longitude, height, speed, heading, and timestamp) is sent to the `InterpolationEngine` via [update_target](../../../../core/src/interpolator).
* **Update:** In [main.rs](../../../../sdk/native/demo/src/main.rs), a timer simulates position updates every second, updating the corresponding geodetic physical model.

---

## 6. C-FFI Integration for Host Systems

For C/C++ hosts, selected engine operations and Map Core wire-v1 JSON calls are exposed through `unsafe extern "C"` functions in [c_ffi_bridge](../../../../sdk/native/src/c_ffi_bridge). Each pointer-taking export has an explicit safety contract; the Rust APIs remain direct safe Rust calls.

* **Load Terrain:** `olayer_terrain_engine_load_tile`
* **Unload Terrain:** `olayer_terrain_engine_unload_tile`
* **Update Target:** `olayer_interpolator_update`
