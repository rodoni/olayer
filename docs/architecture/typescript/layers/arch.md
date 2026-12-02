# SDK TS Component: Layer Manager (`sdk/ts/src/layers`)

The **Layer Manager** manages visual layer order (*z-index*), visibility and per-layer opacity, dispatching visible layers to the WebGL2 static and Canvas 2D dynamic phases. It does not itself cache a static framebuffer or suppress static-layer callbacks when the camera is unchanged.

---

## 1. Responsibilities
* **Stack Composition:** Organize static layers (base map, terrain mesh, elevation contours, borders, airways) and dynamic layers (weather radar, air traffic, distance rings).
* **Render-phase separation:**
  * **Static phase (WebGL2):** `LayerManager.renderStaticLayers` dispatches visible static layers on each controller render frame. Individual layers such as terrain may retain mesh buffers and rebuild only when their inputs change; there is no shared static framebuffer cache.
  * **Dynamic phase (Canvas 2D):** Visible dynamic layers are dispatched on rendered controller frames (the controller targets up to 60 FPS while active).
* **Visualization Lifecycle:** Encapsulate and trigger the rendering triggers of child layers in an ordered manner.

---

## 2. Interfaces and Class Structure

```typescript
/**
 * Abstract interface for all Olayer layers.
 */
export abstract class Layer {
  public id: string;
  public visible: boolean = true;
  public opacity: number = 1.0;

  constructor(id: string) {
    this.id = id;
  }

  /**
   * Dispatched in the static WebGL2 phase on controller render frames.
   * Implementations may cache geometry; LayerManager does not suppress calls on unchanged cameras.
   */
  public abstract renderStatic(gl: WebGL2RenderingContext, viewProjMatrix: Float32Array): void;

  /**
   * Called to draw quick dynamic overlays using the Canvas 2D context.
   * Triggered in every active tactical frame (up to 60 FPS).
   */
  public abstract renderDynamic(ctx: CanvasRenderingContext2D, currentTime: number): void;
}

/**
 * Coordinator of the Olayer visual layer stack.
 */
export class LayerManager {
  private layers: Layer[] = [];

  /**
   * Inserts a new layer into the visualization stack.
   */
  public addLayer(layer: Layer): void;

  /**
   * Removes a layer by ID.
   */
  public removeLayer(id: string): boolean;

  /**
   * Reorders the relative positioning of a layer in the stack.
   */
  public reorderLayer(id: string, newIndex: number): void;

  /**
   * Returns all loaded layers.
   */
  public getLayers(): Layer[];

  /**
   * Iterates and renders visible WebGL static layers.
   */
  public renderStaticLayers(gl: WebGL2RenderingContext, viewProjMatrix: Float32Array): void;

  /**
   * Iterates and renders visible Canvas 2D dynamic layers.
   */
  public renderDynamicLayers(ctx: CanvasRenderingContext2D, currentTime: number): void;
}
```

### 2.1 Terrain and altitude-aware layers

`TerrainLayer` samples `WasmTerrainEngine` and renders the elevation mesh. It supports `hypsometric`, `hillshade`, `slope`, `hybrid`, and `textured` modes. Elevation, slope, hillshade intensity, and geospatial UVs are carried as vertex attributes so the fragment shader can switch style without changing terrain data. In textured/hybrid modes it can load one XYZ imagery tile and drape it over the mesh. `TerrainContourLayer` applies marching squares to the same samples and renders isolines above the mesh. Both layers invalidate their cached geometry when the camera, projection, DEM, render mode, imagery tile, or vertical exaggeration changes.

Terrain mesh and contour rendering are intentionally disabled in camera view mode `2D`; flat 2D projections render cartographic layers without vertical relief geometry.

`TerrainLayer.setHillshade` configures sun azimuth and altitude. `setElevationRange` controls the hypsometric normalization range. The current palette is shader-defined and does not yet upload arbitrary user palettes or imagery textures.

Object-producing layers do not implement terrain lookup themselves. `TrajectoryRibbonLayer` and `VolumetricAirspaceLayer` can receive an `AltitudeResolver` callback and an `AltitudeMode`; the callback is normally `OlayerController.resolveAltitude`. This keeps altitude policy outside WebGL shaders and preserves `Absolute` as the default.
