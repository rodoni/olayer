# SDK TS Component: Map Data Stack (`sdk/ts/src/map_provider`)

The **TS Map Provider layer** executes browser I/O for cartographic data using TypeScript OGC request adapters aligned with the pure Rust Map Core contracts. The current browser runtime constructs its WMS/WMTS/WFS/WCS URLs in TypeScript; it does not call the Rust facade for each runtime request. It supports raster and vector data from GeoServer/GeoWebCache and terrain elevations, decoupling network I/O from real-time rendering.

The provider owns `fetch`, browser decoding, cancellation, retries, cache eviction and WebGL/WASM upload. Native providers use the Rust Map Core builders directly. `olayer-wasm` exposes the versioned JSON wire-v1 Map Core facade (request building, bounded capabilities summary and model validation), while the browser provider keeps TypeScript runtime adapters. Direct generated TypeScript classes for all Map Core Rust structs are not currently published. See the [Map Core architecture](../../map-core.md).

---

## 1. Responsibilities
* **Data Source Management (`MapDataSource`):** Owns source-specific load/unload/cache operations. Runtime request builders are the TypeScript OGC adapters aligned with Map Core, not calls into Rust for every browser request.
* **OGC Runtime Adapters:** Execute the implemented bounded WMS image, WMTS tile, WFS feature and WCS coverage paths through browser APIs; format/mode support remains per source.
* **Terrain Paging and Loading (DTED):** `TerrainTileSource.loadTile(lat, lon)` is caller-driven. A URL resolver enables async fetch/retry/deduplication; camera-visible tile selection is not automatically performed by this source class.
* **COG/GeoTIFF Injection:** Separate COG/GeoTIFF/WCS1 adapters may fetch or accept raster bytes and pass supported subsets to `WasmTerrainEngine`; the engine/decoder's format bounds remain in the terrain guide.
* **Bounded Source Caches:** Terrain/source caches enforce per-source entry/byte limits and LRU where implemented. This is not a single universal provider cache or a guarantee that every source has the same policy.
* **Parallel asynchronous consumption:** Control asynchronous HTTP loading and in-flight/cache behavior. A general browser-worker decoding pipeline is not implied by the current providers.

---

## 2. Interfaces and Class Structure

```typescript
/**
 * Common interface for all map data providers and repositories.
 */
export interface MapDataSource {
  id: string;
  loadTile(x: number, y: number, z?: number, options?: TileRequestOptions): Promise<void>;
  unloadTile(x: number, y: number, z: number): void;
  clearCache(): void;
  getCacheStats?(): TileCacheStats;
}

export interface TileRequestOptions {
  signal?: AbortSignal;
  maxRetries?: number;
}

export interface TileCacheStats {
  items: number;
  bytes: number;
  hits: number;
  misses: number;
  evictions: number;
}

/**
 * Dynamic provider for Digital Terrain Elevation Data (DTED) tiles.
 */
export class TerrainTileSource implements MapDataSource {
  public id: string = "terrain_dted";
  private terrainCache: Map<string, Uint8Array> = new Map();
  private terrainEngine: any; // WasmTerrainEngine instance

  constructor(terrainEngine: any);

  /**
   * Downloads a DTED tile via HTTP and transfers it through the WASM boundary into the Core terrain cache.
   */
  public loadTile(lat: number, lon: number, _unused?: number, options?: TileRequestOptions): Promise<void>;

  /**
   * Removes the tile from the JS cache and unloads from the WebAssembly heap.
   */
  public unloadTile(lat: number, lon: number, _unused?: number): void;

  /**
   * Clears cache and deallocates everything from the WASM heap.
   */
  public clearCache(): void;
  public getCacheStats(): TileCacheStats;
}

/**
 * Provider for a Cloud-Optimized GeoTIFF or standard GeoTIFF elevation raster.
 */
export class CogTerrainSource implements MapDataSource {
  public id: string;
  constructor(id: string, terrainEngine: any, url: string);
  public loadTile(_x: number, _y: number, _z?: number, options?: TileRequestOptions): Promise<void>;
  public unloadTile(_x: number, _y: number, _z?: number): void;
  public clearCache(): void;
}

/**
 * Provider for vector map files (Mapbox Vector Tiles - MVT) from GeoServer.
 */
export class VectorTileSource implements MapDataSource {
  public id: string = "geoserver_mvt";
  
  public loadTile(x: number, y: number, z: number, options?: TileRequestOptions): Promise<void>;
  public unloadTile(x: number, y: number, z: number): void;
  public clearCache(): void;
  public getCacheStats(): TileCacheStats;
}

/**
 * Provider for rasterized image tiles (WMTS / OpenStreetMap).
 */
export class RasterTileSource implements MapDataSource {
  public id: string = "wmts_raster";

  public loadTile(x: number, y: number, z: number, options?: TileRequestOptions): Promise<void>;
  public unloadTile(x: number, y: number, z: number): void;
  public clearCache(): void;
  public getCacheStats(): TileCacheStats;
}
```

---

## 3. OGC and Display-Mode Boundary

```mermaid
graph LR
    TS[TS Map Provider] --> URL[TypeScript OGC request builders]
    URL --> TS
    Host[SDK consumer] --> TS
    TS --> HTTP[Browser fetch / Image]
    HTTP --> OGC[WMS / WMTS / WFS / WCS Server]
    TS --> R2[2D renderer]
    TS --> R25[2.5D terrain renderer]
    TS --> R3[3D ECEF globe renderer]
    Host -->|Optional JSON wire-v1 API| WASM[olayer-wasm facade]
    WASM --> MC[olayer-map-core Rust crate]
    MC -.->|contract/fixture alignment, not runtime TS dependency| URL
```

The TypeScript provider constructs its runtime URLs in TypeScript; it does not invoke the Rust facade for every request. The public JSON wire-v1 API is an optional SDK operation. Map Core and TypeScript request builders are kept aligned by shared fixtures and contract tests. Changing between 2D, 2.5D and 3D must not silently reinterpret request CRS/axis order; tessellation, coordinate conversion, visibility and rendering are separate boundaries.

## 4. Memory Management Flow (LRU Eviction)

```mermaid
sequenceDiagram
    autonumber
    participant Camera as Camera Engine
    participant MDS as TerrainTileSource
    participant WASM as WasmTerrainEngine
    participant Network as HTTP File Server

    Camera->>MDS: Camera changed (New area exposed)
    MDS->>MDS: Checks tile cache limit (Max: 9)
    alt Cache is full (e.g., size = 9)
        MDS->>MDS: Identifies oldest key (LRU)
        MDS->>WASM: unload_tile(oldLat, oldLon)
        MDS->>MDS: Deletes from local Map cache
        Note over MDS, WASM: Memory freed in WASM
    end
    MDS->>Network: fetch(dted_tile_url)
    Network-->>MDS: Binary buffer (.dt0)
    MDS->>WASM: load_tile(bytes) (linear-memory transfer)
    MDS->>MDS: Adds to local Map cache
```
