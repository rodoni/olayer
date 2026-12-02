# SDK TS Component: Render Pipelines & Texture Atlas (`sdk/ts/src/renderer`)

The current TypeScript renderer uses WebGL2 for static terrain/map meshes and Canvas 2D for dynamic target/label drawing. `TextureAtlasManager` is a WebGL2 symbol-registration utility exposed by the controller. This document distinguishes that implemented path from GPU instancing/framebuffer-cache design targets.

---

## 1. Current responsibilities and status
* **GPU Render Pipeline (`WebGLRenderer`):**
  * Compile WebGL2 shaders.
  * Upload data and geographic positioning of the cartographic grid.
  * Bind $4 \times 4$ projection/view matrices and draw static map/terrain meshes for supported view modes.
* **CPU Render Pipeline (`CPURenderer`):**
  * The controller's Canvas 2D path draws dynamic targets, data blocks and heading vectors on eligible animation frames.
  * Project WGS84 target coordinates to screen coordinates $(X,Y)$ using controller matrices.
  * Execute **Anti-cluttering (anti-overlap)** algorithms to keep labels readable.
* **Texture Atlas Manager (`TextureAtlasManager`):**
  * Can register procedural/WASM/SVG/PNG symbols into a WebGL2 texture and exposes UVs/texture to host consumers.
  * The controller constructs and exposes the atlas, but the current dynamic target loop uses Canvas 2D; atlas registration does not imply that targets use GPU billboards or instancing.

`LayerManager.renderStaticLayers` dispatches visible static layers when the controller renders a frame. Individual layers can cache their own geometry/resources and rebuild only when inputs change; there is no shared framebuffer cache that guarantees static drawing only on camera changes. The current TypeScript SDK has no WebGPU backend.

### Design targets, not current guarantees

Framebuffer caching, GPU billboard rendering for dynamic targets, and `drawElementsInstanced` for thousands of aircraft remain possible future optimizations. The Native SDK's separate `wgpu`/egui renderer is documented under native architecture and is not an implemented TypeScript WebGPU path.

---

## 2. Implementation Details and Algorithms

### 2.1 Label Overlap Prevention (Anti-cluttering)
For operational air traffic control screens to maintain readability in high traffic density:
1. **Projection Fraction:** Converts interpolated 3D geodetic positions (WGS84 `LatLon`) of radar targets into screen coordinates $(X,Y)$.
2. **Label Bounding Box:** Calculates the data block rectangle (text size + speed + heading).
3. **Occupancy Mapping:** A static 2D tree or screen collision table (*Grid Collision Table*) stores rectangles of priority targets.
4. **Conflict Resolution (Alternating Offset):** If there is a conflict, the label tries to orbit around the symbol in predefined compass positions (Northeast -> Southeast -> Southwest -> Northwest). If none works, the secondary label is temporarily hidden.

---

## 3. Interfaces and Class Structure

### 3.1 WebGLRenderer
```typescript
export class WebGLRenderer {
  private gl: WebGL2RenderingContext;
  private program: WebGLProgram | null = null;
  private gridBuffer: WebGLBuffer | null = null;
  private gridLineCount = 0;

  constructor(gl: WebGL2RenderingContext);
  public rebuildGrid(projection: any, viewMode: string): void;
  public renderGrid(viewProjMatrix: Float32Array): void;
  public destroy(): void;
}
```

### 3.2 TextureAtlasManager
```typescript
export class TextureAtlasManager {
  private gl: WebGL2RenderingContext;
  private texture: WebGLTexture | null = null;
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;

  constructor(gl: WebGL2RenderingContext);
  public registerSymbol(id: string, drawFn: (ctx: CanvasRenderingContext2D) => void, width: number, height: number): SymbolUV;
  public registerWasmSymbol(id: string, registry: any, style: any): SymbolUV;
  public registerImageSymbol(id: string, src: string | HTMLImageElement, width?: number, height?: number): Promise<SymbolUV>;
  public getSymbolUV(id: string): SymbolUV | undefined;
  public getTexture(): WebGLTexture | null;
  public destroy(): void;
}
```

---

## 4. Memory Management & Lifecycle (ADR-004)

Since WebAssembly operates in a virtual machine with isolated linear memory and without Garbage Collector (GC) monitoring, the TS SDK implements strict resource freeing:

```typescript
export class OlayerController {
  // ...
  
  /**
   * Explicit destructor that must be invoked by the Host application
   * when unmounting the map component.
   */
  public destroy(): void {
    this.stopLoop();
    this.dataManager.clearCache();
    
    // Explicit deallocation on the WebAssembly Heap
    this.terrainEngine.free();
    this.interpolator.free();
    this.projection.free();
  }
}
```
Explicit disposal prevents memory leaks that could compromise the long-term stability of the ATC console.
