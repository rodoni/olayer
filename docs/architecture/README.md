# Software Architecture: Olayer
## Hybrid GIS Framework for Air Traffic Control (ATC)

This document describes the architecture and design rationale of the **Olayer** project, mapped from the requirements in the [Technical Specification](specification.md). It uses the standard **C4 levels** (System Context, Containers, Components and Code) for structural views; the sequence diagrams later in this document are supplemental process-flow illustrations, not C4 Level 4 code diagrams.

## Component documentation

- [Mathematical Core](core/README.md)
- [Map Core and provider boundaries](map-core.md)
- [TypeScript SDK](typescript/README.md)
- [Native SDK](native/README.md)

The diagrams describe responsibilities and design intent. Current usage/limitations live in the [guides](../README.md), exact signatures in the [reference](../reference/README.md), and remaining implementation work in the [roadmap](../plans/map-core.md).

---

## 1. Level 1: System Context Diagram

The context diagram describes how the Olayer framework positions itself in relation to the actors (developers and operators) and external systems of the ATC solution.

```mermaid
graph TB
    %% C4 node styles
    classDef person fill:#08427B,stroke:#073b6e,color:#ffffff,stroke-width:2px;
    classDef system fill:#1168BD,stroke:#0f5ca7,color:#ffffff,stroke-width:2px;
    classDef external fill:#999999,stroke:#888888,color:#ffffff,stroke-width:2px;

    %% Actors
    user["👩‍✈️ Air Traffic Controller<br>[End User]"]:::person
    dev["💻 Host Developer<br>[Software Engineer]"]:::person
    
    %% Main System (Olayer Boundary)
    subgraph Olayer_Boundary ["Olayer Framework"]
        olayer["🌍 Olayer GIS ATC Framework<br>[Software System]<br>GIS framework for high-performance spatial processing and projection."]:::system
    end
    
    %% Example external systems (host-selected, not deployed by this repository)
    host_app["📱 ATC Host Application<br>[Software System]<br>Client or ATC console application (Web/Desktop) that consumes Olayer."]:::system
    geoserver["🗺️ GeoServer / GeoWebCache<br>[Example External System]<br>Optional map server; not shipped or deployed by this repository."]:::external
    sensor_feed["📡 ATC Sensor Feed<br>[External System]<br>Raw data provider (ADS-B, ASTERIX, radar feeds)."]:::external
    terrain_source["🏔️ Terrain Server / Repository<br>[Example External System]<br>Optional data source; host/provider supplies network or file access."]:::external
    
    %% Relationships
    dev -->|Integrates and configures in code| host_app
    user -->|Views targets and interacts with the map| host_app
    host_app -->|Delegates GIS calculations and rendering| olayer
    host_app -->|Consumes and decodes raw data| sensor_feed
    olayer -->|Consumes map layers and styles| geoserver
    olayer -->|Consumes DTED elevation data| terrain_source

    linkStyle 0,1,2,3,4,5 stroke:#555,stroke-width:2px;
```

### Actors and Systems

GeoServer/GWC, PostGIS, sensor feeds and terrain repositories are **example integration context**, not deployment components managed by this repository. A host selects the service and passes network/file results through the SDK/provider boundary.

| Element | Type | Description |
| :--- | :--- | :--- |
| **Air Traffic Controller** | User | Final operator who uses the radar screen to monitor routes, deviations, and safety alerts. |
| **Host Developer** | User | Developer who integrates the Olayer SDK into the client application (Web or Desktop). |
| **Olayer GIS ATC Framework** | System | The project scope: framework responsible for geodetic calculations, projections, target/terrain rendering, and GIS checks. |
| **ATC Host Application** | External System | The host software (e.g., TMA approach control terminal or en-route center). Manages sockets, business rules, and general interfaces. |
| **GeoServer / GeoWebCache** | External System | Map server that centralizes geographic files (sector boundaries, airways) and distributes them in optimized chunks (Tiles). |
| **ATC Sensor Feed** | External System | Network infrastructure that injects radar or ADS-B feeds into the host application. Olayer is agnostic to this network. |
| **Terrain Server / Repository** | External System | File server or local storage that provides terrain elevation data (DTED) upon request. |

---

## 2. Level 2: Container Diagram

Olayer is designed as a hybrid framework. It combines a mathematical Rust core, a separate transport-free OGC Map Core crate, and web (WebAssembly/TypeScript) and desktop (Native) SDK packages.

In strict C4 terminology, the browser/native host processes and external services are runtime containers; the Rust `core`, `map-core`, TS SDK and native SDK shown in this logical view are linked packages/modules, not independently deployed services. The diagram groups them to show code dependencies alongside the runtime boundaries.

```mermaid
graph TB
    classDef container fill:#438DD5,stroke:#3b7cbd,color:#ffffff,stroke-width:2px;
    classDef external fill:#999999,stroke:#888888,color:#ffffff,stroke-width:2px;
    classDef host fill:#1168BD,stroke:#0f5ca7,color:#ffffff,stroke-width:2px;
    classDef core fill:#E1F5FE,stroke:#0288D1,color:#01579B,stroke-width:2px;

    subgraph Web_Browser ["Browser Environment (Web Client)"]
        host_web["📱 Host App Web<br>[TypeScript/React/Vue]"]:::host
        ts_sdk["📦 Olayer TS SDK<br>[TypeScript package in browser host]<br>WebGL2 layers, inputs, map adapters and rendering loop."]:::container
        wasm_bind["🔗 WASM Bindings<br>[Rust/JS Bridge]<br>wasm-bindgen exports and memory buffer management."]:::container
        wasm_core["⚙️ Olayer Core (Rust WASM)<br>[WASM Module]<br>Geodesy, projections, terrain and domain logic."]:::container
        map_core_web["🗺️ Browser OGC Adapters<br>[TypeScript SDK]<br>Runtime WMS, WMTS, WFS and WCS request builders aligned with Map Core contracts."]:::container
    end
    
    subgraph Desktop_OS ["Native Desktop Environment"]
        host_rust["🖥️ Native Host App<br>[Rust / C++]"]:::host
        native_sdk["📦 Olayer Native SDK<br>[Rust library in native host]<br>Native APIs and wgpu pipeline."]:::container
        rust_core["⚙️ Olayer Core (Native)<br>[Rust Library]<br>Native compilation of domain and projection logic."]:::container
        native_map_provider["🌐 Native Map Provider<br>[Rust I/O]<br>HTTP, filesystem, decode and cache adapters."]:::container
        local_disk["💽 Local DTED Storage<br>[File System]<br>DTED terrain files on local disk."]:::external
    end

    subgraph Shared_Map_Contracts ["Shared Rust Workspace Contract Crates"]
        map_core_contract["🗺️ olayer-map-core<br>[Pure Rust crate]<br>OGC DTOs/builders, CRS/tile metadata and wire-v1."]:::core
    end
    
    subgraph Map_Server_Stack ["Map Data Stack"]
        geoserver["🗺️ GeoServer + GWC<br>[GeoServer Container]<br>Provides Vector Tiles (MVT), WMTS, and SLD styles."]:::external
        postgis[("🗄️ PostgreSQL + PostGIS<br>[Database]<br>Stores spatial geographic features.")]:::external
        terrain_repo["🏔️ Static Terrain Repository<br>[Data Store]<br>Stores DTED, RGB tiles, and GeoTIFF/COG elevation data via HTTP."]:::external
    end
    
    %% Web Flows
    host_web -->|Instantiates and initializes| ts_sdk
    ts_sdk -->|Calls via JS| wasm_bind
    wasm_bind -->|Executes core routines| wasm_core
    wasm_bind -->|JSON wire-v1 facade calls| map_core_contract
    ts_sdk -->|Uses TypeScript URL builders| map_core_web
    map_core_web -->|Returns request URL| ts_sdk
    ts_sdk -->|Browser provider fetches request| geoserver
    ts_sdk -->|Downloads terrain/GeoTIFF data via HTTP| terrain_repo
    
    %% Native Flows
    host_rust -->|Imports and initializes| native_sdk
    native_sdk -->|Direct static function call| rust_core
    native_sdk -->|Uses native map provider| native_map_provider
    native_map_provider -->|Uses olayer-map-core API| map_core_contract
    native_map_provider -->|Executes HTTP requests| geoserver
    native_sdk -->|Reads terrain data from disk| local_disk

    %% Data Infrastructure
    geoserver -->|Spatial query via SQL| postgis

    linkStyle 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14 stroke:#555,stroke-width:2px;
```

### Framework Packages in the Runtime Containers

The items below are linked packages/components inside the browser or native host processes, not independently deployed C4 containers.

1. **Olayer Core (Rust - compilable to WASM and Native):**
   * **Responsibility:** All mission-critical mathematical engine. Has no direct I/O access to files or network in the WASM version (passive), processing only memory structures provided by the host layer.
   * **Technology:** Pure Rust (`f64`).
2. **Map Core / OGC Request Contracts:**
   * **Responsibility:** Pure models, CRS negotiation, tile matrices, bounding boxes and WMS/WMTS/WFS/WCS request construction. It performs no network or filesystem I/O.
   * **Technology:** Dedicated Rust workspace crate used directly by native Rust providers. Its versioned JSON wire-v1 facade is callable through the WASM and C boundaries; browser runtime providers currently use parallel TypeScript request adapters rather than generated Rust model classes.
3. **WASM Bindings (wasm-bindgen):**
   * **Responsibility:** Memory transition bridge between the JS virtual machine and the WASM linear memory. Minimizes copies using direct buffer references (`ArrayBuffer` for DTED/MVT).
   * **Technology:** `wasm-bindgen`, `js-sys`, `web-sys`.
4. **Olayer TS SDK (TypeScript):**
   * **Responsibility:** Client SDK/Framework consumed by web applications. Manages the visual `<canvas>` element lifecycle, orchestrates WebGL2 terrain/map rendering, and draws dynamic targets/labels through Canvas 2D.
   * **Technology:** TypeScript, WebGL 2.0 and Canvas 2D. A TypeScript WebGPU renderer is not currently implemented.
5. **Olayer Native SDK (Rust):**
   * **Responsibility:** Wrapper for native desktop applications. Facilitates Core usage with local rendering engines.
   * **Technology:** Rust, optionally C/C++ bindings (`cbindgen`).

---

## 3. Level 3: Component Diagram (Internals of Core and SDK)

This diagram focuses on the internal modular organization of the **Olayer Core**, **Olayer TS SDK**, and **Olayer Native SDK**, illustrating how components cooperate to perform cartographic projections, tactical aeronautical calculations, and real-time rendering.

```mermaid
graph TB
    classDef component fill:#85B3D1,stroke:#668fa7,color:#000000,stroke-dasharray: 5 5,stroke-width:2px;
    classDef coreComponent fill:#E1F5FE,stroke:#0288D1,color:#01579B,stroke-width:2px;
    classDef wasmBridge fill:#FFF9C4,stroke:#FBC02D,color:#5D4037,stroke-width:2px;
    classDef nativeComponent fill:#C8E6C9,stroke:#388E3C,color:#1B5E20,stroke-width:2px;

    subgraph TS_SDK_Comp ["TypeScript SDK (Web)"]
        ts_controller["🎮 TS Controller<br>Browser RAF loop & events"]:::component
        ts_layer_manager["🥞 TS Layer Manager<br>Composition and layer control"]:::component
        ts_map_data_stack["🌐 TS Map Provider<br>WMS/WMTS/WFS/WCS + cache"]:::component
        ts_tools["🛠️ TS Tactical Tools<br>RBL, PPL, Holding, ILS, Range Rings, Snail Trails"]:::component
        ts_gpu_pipe["🎨 WebGL2 Pipe<br>Static terrain and raster layers"]:::component
        ts_cpu_pipe["🎯 Canvas 2D Pipe<br>Dynamic targets, labels and overlays"]:::component
    end
    
    subgraph WASM_Bridge_Comp ["Web Interop"]
        wasm_bridge["🔗 Bridge WASM (wasm-bindgen)<br>TS/JS -> Rust memory bridge"]:::wasmBridge
    end

    subgraph Native_SDK_Comp ["Native SDK (Desktop)"]
        native_api["📦 Native Rust API<br>[olayer-native exports]"]:::nativeComponent
        native_controller["🎮 Native Controller<br>Camera/projection and target state"]:::nativeComponent
        native_layer_manager["🥞 Native Layer Manager<br>Native layer composition and control"]:::nativeComponent
        map_provider_native["🌐 Native Map Provider<br>WMS/WMTS/WFS/WCS + cache"]:::nativeComponent
        native_tools["🛠️ Native Tactical Tools<br>RBL, PPL, Holding, ILS, Range Rings, Snail Trails"]:::nativeComponent
        native_gpu_pipe["🎨 wgpu Pipe (Matrix)<br>Terrain/background rendering (Vulkan/Metal/DX)"]:::nativeComponent
        native_cpu_pipe["🎯 CPU/egui Target Pipeline<br>Screen projection and overlay painting"]:::nativeComponent
    end

    subgraph FFI_Bridge_Comp ["Native Interop"]
        ffi_bridge["🔗 C-FFI Bridge (cbindgen)<br>C-compatible exports for C++ Host"]:::wasmBridge
    end

    c_host["🧩 External C/C++ Host"]:::host
    native_demo_host["🖥️ Native Demo Host<br>[winit/egui integration example]"]:::host

    subgraph Map_Core_Comp ["Shared Rust Package (linked, not a runtime service)"]
        map_core_comp["🗺️ olayer-map-core<br>OGC contracts/builders and wire-v1"]:::coreComponent
    end

    subgraph Rust_Core_Comp ["Agnostic Core Modules (Rust)"]
        geodesy["📐 Geodesy Module<br>ECEF/WGS84, Height, VerticalDatum"]:::coreComponent
        camera["📷 Camera Module<br>CameraState management and View-Proj matrices for 2D/2.5D/3D"]:::coreComponent
        projections["🗺️ Projections Module<br>LCC, Stereographic, Web Mercator"]:::coreComponent
        terrain["⛰️ Terrain Engine<br>DTED/RGB/GeoTIFF/scalar grids + altitude modes"]:::coreComponent
        sld_parser["📄 SLD Parser<br>XML parser and symbol styles"]:::coreComponent
        symbol_registry["🎖️ Symbol Registry<br>Agnostic symbology registry and resolution"]:::coreComponent
        interpolator["⏱️ Target Interpolator<br>Dead Reckoning of dynamic targets"]:::coreComponent
        aeronautical["🛫 Aeronautical Module<br>AIXM/GeoJSON aviation functions"]:::coreComponent
        weather["⛈️ Weather Module<br>Radar color, wind barbs and isolines"]:::coreComponent
        volumetric["📦 Volumetric Module<br>Airspace and trajectory meshes"]:::coreComponent
        declutter["🏷️ Declutter Module<br>Label placement solver"]:::coreComponent
    end

    %% TS SDK Relationships
    ts_controller --> ts_layer_manager
    ts_layer_manager --> ts_gpu_pipe
    ts_layer_manager --> ts_cpu_pipe
    ts_map_data_stack --> ts_controller
    ts_map_data_stack --> wasm_bridge
    ts_tools --> wasm_bridge
    ts_gpu_pipe --> wasm_bridge
    ts_cpu_pipe --> wasm_bridge

    %% Native SDK Relationships
    native_demo_host --> native_controller
    native_demo_host --> native_layer_manager
    native_demo_host --> map_provider_native
    native_demo_host --> native_gpu_pipe
    native_demo_host --> native_cpu_pipe
    native_api --> native_controller
    native_api --> map_provider_native
    native_api --> native_tools
    native_layer_manager --> native_gpu_pipe
    native_layer_manager --> native_cpu_pipe
    native_tools --> geodesy
    c_host -->|Calls exported C ABI| ffi_bridge

    %% Core Connections
    wasm_bridge --> geodesy
    wasm_bridge --> camera
    wasm_bridge --> projections
    wasm_bridge --> terrain
    wasm_bridge --> sld_parser
    wasm_bridge --> symbol_registry
    wasm_bridge --> interpolator
    wasm_bridge -->|Optional JSON wire-v1 facade| map_core_comp
    
    ffi_bridge --> geodesy
    ffi_bridge --> terrain
    ffi_bridge --> interpolator
    ffi_bridge --> aero
    ffi_bridge --> weather
    ffi_bridge --> volumetric
    ffi_bridge --> declutter
    ffi_bridge --> map_core_comp
    map_provider_native -->|Direct Rust contract API| map_core_comp
    native_api --> aeronautical
    native_api --> weather
    native_api --> volumetric
    native_api --> declutter

```

### Component Details

#### 1. Rust Core Modules
* **[Geodesy Module](../../core/src/geodesy):** Provides WGS84 conversions, solvers, local frames, magnetic/spatial analysis, and validated vertical reference types (`Height`, `VerticalDatum`). It does not query terrain.
* **[Camera Module](../../core/src/camera):** Manages the three-dimensional geographic navigation state and camera attitude (center, zoom, bearing/yaw, pitch, roll) and calculates the View-Projection matrices for 2D, 2.5D, and 3D in a unified and performant manner.
* **[Projections Module](../../core/src/projections):** Contains the mathematical formulas to project three-dimensional or geodetic points onto 2D planes. Implements the equations for Stereographic, LCC, and Mercator projections.
* **[Terrain Engine](../../core/src/terrain):** Passively ingests DTED buffers, RGB elevation tiles, GeoTIFF rasters, and validated scalar grids; it samples elevation, resolves altitude modes, and calculates profiles/MSAW. Network/file acquisition is handled by source adapters. The GeoTIFF decoder is a bounded in-memory TIFF parser, not a general COG range/overview service. Visual mesh exaggeration stays outside geodetic altitude resolution.
* **[SLD Parser](../../core/src/sld):** Syntactic parser (Parser) of XML that converts the OGC SLD (Styled Layer Descriptor) standard into structured style metadata.
* **[Symbol Registry](../../core/src/symbol_registry):** Unified and agnostic symbology registry that resolves symbol codes (such as VOR or fighter jets) using simplified vector primitives generated from consolidated JSON library files.
* **[Target Interpolator](../../core/src/interpolator):** Maintains the state table of dynamic targets in 3D geodetic space. For each target, records the last known state vector. Computes interpolated positions via 3D Dead Reckoning based on system time (WGS84 LatLon and heading), completely decoupled from screen projection.
* **[Map Core / OGC Contracts](../../map-core):** Defines transport-independent WMS, WMTS, WFS and WCS request models, tile matrices, CRS metadata, coverage/feature contracts, validation and stable map error IDs. It performs no I/O.

#### 2. TypeScript SDK Components (Web Client)
* **TS Controller:** Controls the screen animation loop in the browser using `requestAnimationFrame` and manages dynamic FPS modulation (15 FPS idle / 60 FPS active).
* **TS Layer Manager:** Coordinates the layer stack (Layer Stack) on the Web, managing the optimized paint cycle with isolation of static and dynamic layers.
* **TS Map Provider:** Executes browser `fetch`, `Image`/`createImageBitmap`, abort/retry, cache and WebGL uploads for WMS, WMTS, WFS, WCS and terrain sources. Runtime URLs use TypeScript request adapters aligned with the shared Map Core contracts. The versioned Map Core JSON facade is also exported by `olayer-wasm`; direct generated TypeScript classes for every Rust model are not the provider path.
* **TS Tactical Tools:** Aviation controller measurement tools and procedural geometry generators: Range and Bearing Line (RBL / CRSR), Projected Position Leader (PPL) vectors with time ticks, racetrack holding patterns, ILS approach funnel cones, concentric range rings, and radar snail trails.
* **WebGL2 GPU Pipeline:** Renders static terrain/map layers using matrices supplied by the WASM Core. No TypeScript WebGPU backend is currently implemented.
* **Canvas 2D CPU Pipeline:** Draws dynamic targets and labels. `TextureAtlasManager` can prepare a WebGL texture for registered symbols, but a general GPU-billboard/one-call-instancing target path remains design intent rather than the current render loop.

#### 3. Native SDK Components (Desktop Client)
* **Native Controller:** Controls the native frame loop and manages local desktop window creation (using the `winit` crate or the host application's message loop).
* **Native Layer Manager:** Manages the native layer stack for visibility, blending, and repainting at the native level.
* **Native Map Provider:** Source-specific adapters execute supported HTTP/filesystem I/O and decoding while consuming Map Core request contracts. Bounded caches exist per source; a background worker is implemented for the concrete GeoServer WMTS source, not as a provider-wide decoding guarantee.
* **Native Tactical Tools:** Native Rust implementation of tactical measurement tools and procedural geometry generation (`olayer_native::tools`) with C-FFI interoperability.
* **wgpu GPU Pipeline:** Compiles pipelines and renders on the GPU (Vulkan, Metal, or DirectX 12) through the Rust `wgpu` library to draw 3D terrain and vector background maps.
* **wgpu CPU/Vertex Pipeline:** Renders dynamic targets on the desktop using instanced calls and *billboards* from a local texture atlas.

#### 4. Interoperability Layers (Bridges)
* **WASM Bridge (wasm-bindgen):** Memory transition and FFI bridge that exports Core and Tools functions to the TypeScript/JavaScript format in the browser.
* **C-FFI Bridge (cbindgen):** C-API export bridge (`libolayer_native.h`) exposing interfaces compatible with direct binding for hosts in C, C++, or other compiled languages.

---

## 4. Supplemental Sequence Diagrams (Process Flows, not C4 Level 4 Code Views)

These sequence diagrams are **illustrative logical flows**, not universal SDK call traces or exact API signatures. The host owns sensor ingestion and event/render scheduling. Browser terrain sources and native terrain sources differ; OGC runtime URLs are built by TypeScript adapters in the browser and by `olayer-map-core` in native Rust. The optional WASM Map Core facade is a separate JSON wire-v1 API. Background decoding/concurrency is source-specific, not a general promise for every provider.

### 4.1 Ping Ingestion and Dynamic Rendering Loop (FPS Throttling)

This diagram details how the system handles slow sensor data reception (usually 1 Hz) and renders it smoothly on the screen (15 to 60 FPS) using *Dead Reckoning*.

```mermaid
sequenceDiagram
    autonumber
    participant Host as Host App (TS / C++ / Rust)
    participant SDK as Olayer SDK (TS / Native)
    participant Core as Olayer Core (WASM / Native)
    participant GPU as GPU (WebGL2 / native wgpu)

    Note over Host, Core: 1. Sensor Data Ingestion (Async ~1 Hz)
    Host->>SDK: updateTarget(id, latitude, longitude, altitude, heading, speed, timestamp)
    SDK->>Core: update_target(TargetState) (Via WASM or Native Link)
    Core->>Core: Saves to state registry (Interpolator)

    Note over Host, GPU: 2. Rendering Loop (Dynamic: 15 FPS idle / 60 FPS active)
    Host->>SDK: renderFrame(currentSystemTime, cameraState)
    
    rect rgb(230, 245, 255)
        Note over SDK, Core: Matrix Channel (GPU-oriented - Background and Terrain)
        SDK->>Core: get_view_projection_matrix(cameraState)
        Core-->>SDK: Matrix4x4 (LCC / Stereographic / ECEF)
        SDK->>GPU: Update Uniform / Render Pipeline ('u_viewProjMatrix')
        SDK->>GPU: DrawInstanced / DrawElements (Background Maps & Elevations)
    end

    rect rgb(255, 245, 230)
        Note over SDK, Core: Projected Vertex Channel (CPU-oriented - Targets and Symbols)
        SDK->>Core: interpolate_all(currentSystemTime)
        Core->>Core: Calculates Dead Reckoning in 3D geodetic (WGS84 ellipsoid)
        Core-->>SDK: List of interpolated targets [id, LatLon, heading_rad]
        SDK->>Core: project(LatLon) (For each target)
        Core-->>SDK: Screen Coordinates (X, Y)
        SDK->>SDK: Resolve symbols in Texture Atlas (ICAO/NATO) and execute Anti-cluttering
        SDK->>GPU: Render symbols (Billboards and Instanced sprites) and texts
    end
```

### 4.2 Terrain Loading, Altitude Resolution and Vertical Alert Processing (MSAW)

This diagram illustrates multi-source elevation loading, explicit altitude-mode resolution, and the calculation of vertical alerts and elevation profiles, detailing the difference in data consumption between Web and Desktop.

```mermaid
sequenceDiagram
    autonumber
    participant Host as Host App (TS / C++ / Rust)
    participant SDK as Olayer SDK (TS / Native)
    participant Source as Terrain Source (HTTP / Disk)
    participant Core as Olayer Core (WASM / Native)

    Note over SDK, Source: Phase 1: Terrain Loading (On Demand)
    alt For Web Environment (TS Client)
        SDK->>Source: HTTP GET (DTED Tile)
        Source-->>SDK: ArrayBuffer (Binary data)
    else For Native Environment (Desktop Client)
        SDK->>Source: Local I/O Read (DTED file path)
        Source-->>SDK: Binary elevation buffer
    end
    SDK->>Core: load_dted_buffer(tileCoords, offset, length)
    Core->>Core: Parses DTED binary and inserts matrix into Grid Index
    Core-->>SDK: Success (Tile registered in Spatial Cache)

    Note over Host, Core: Phase 2: Real-time Alerts (MSAW)
    Host->>SDK: checkAltimetry(aircraftId)
    SDK->>Core: get_terrain_elevation(lat, lon)
    Core->>Core: O(1) access in active Grid Index cache
    Core-->>SDK: ClearanceResult (Safe / Warning / Unknown)
    SDK-->>Host: Returns MSAW status and optional clearance

    Note over Host, Core: Phase 3: Vertical Profile Generation (2.5D View)
    Host->>SDK: getFlightVerticalProfile(routePoints, samplingStep)
    SDK->>Core: compute_vertical_profile(routePoints, samplingStep)
    loop For each sampled point on the route
        Core->>Core: Queries ground altitude in DTED indexer
    end
    Core-->>SDK: Array of profile coordinates [cumulative_distance, ground_altitude]
    SDK-->>Host: Returns data for 2.5D flight profile plotting
```

---

## 5. Critical Architectural Decisions (ADRs)

The ADRs below capture rationale and target designs. They are not a claim that every optimization is implemented in every SDK; current runtime behavior is identified separately in the component/source documentation.

### ADR-001: Hybrid Rendering Pipeline (Matrices vs Vertices)
* **Context:** Drawing complex maps with geographic vectors generates millions of vertices. On the other hand, radar targets (airplanes) require fixedly rotated symbols and legible labels without 3D distortion (*Billboard* effect).
* **Decision:** The hybrid model was adopted.
  * The map background (MVT) and dense terrain are projected and rendered on the GPU using $4\times4$ matrix transformations computed in the Rust Core.
  * The airplane symbols and dynamic textual labels are projected from geodetic to 2D screen coordinates $(X,Y)$ in the Rust Core. The drawing itself occurs in a "flattened" and pixel-perfect manner on the screen, allowing efficient text anti-overlapping algorithms (anti-cluttering) on the CPU.
* **Consequence:** Excellent overall graphics performance combined with absolute readability and safety on ATC screens.

### ADR-002: Passive Resource Ingestion in Rust Core (WASM)
* **Context:** DTED terrain files and SLD styles reside on disk or external geographic servers. Code running in standard WebAssembly in browsers has severe security restrictions for native I/O (file system) and direct HTTP requests from the Rust Core could unnecessarily inflate the final binary.
* **Decision:** The Core in Rust is completely passive. It has no network drivers or disk readers. The TypeScript SDK downloads resources (MVT buffers, SLD XML files, and DTED ArrayBuffers) via native browser APIs (`fetch`) and injects the binary memory pointers into the methods exposed by WebAssembly.
* **Consequence:** Lightweight WASM binary, complete decoupling of data transport logic, and enhanced execution security.

### ADR-003: Motion Interpolation on the Client Side (Dead Reckoning)
* **Context:** Radar or ADS-B feeds arrive at the host application with intervals of 1 to 4 seconds. Updating aircraft on the screen directly at these pings will cause jerky animations and visual discomfort for controllers.
* **Decision:** Implement the kinematic estimation logic in the Core. The Host only reports the real positions with their historical timestamps. The Core performs the linear prediction calculation of the aircraft's current position based on the frame processing time and the reported speed/heading.
* **Consequence:** Continuous and smooth movement at 60 FPS, even under unstable networks or packet reception delays.

### ADR-004: WebAssembly Memory Lifecycle Management and Deallocation
* **Context:** WebAssembly (WASM) shares linear memory with JavaScript. Objects created in Rust (such as structs instantiated via `wasm-bindgen` wrapper) reside in the WASM heap and are not managed by the JavaScript Garbage Collector (GC). If the TypeScript SDK instantiates objects in Rust and loses references in JS without explicitly freeing them, the WASM memory will grow indefinitely, generating *out-of-memory* in long-duration executions (essential in ATC systems).
* **Decision:** The TypeScript SDK will implement strict lifecycle control of Rust/WASM objects.
  - Every structure created in Rust with a short lifecycle (e.g., discarded targets, quick query flight profiles) must have its `.free()` method explicitly invoked by the TS SDK.
  - For dense and variable-sized buffers (such as loaded DTED terrain grids), the SDK will manage a fixed-size cache with LRU (Least Recently Used) replacement policy. When a terrain tile is discarded from the cache, the SDK notifies the Rust Core to free the corresponding memory.
  - The Rust Core will use pre-allocated static vectors for highly dynamic data (such as the list of interpolated targets in the current frame), avoiding repeated memory allocations and deallocations at each rendering frame.
* **Consequence:** Long-term memory usage stability, predictable browser RAM consumption, and prevention of crashes due to memory exhaustion in continuous operational sessions.

### ADR-005: Display Layer Segregation and Graphics Optimization (Target: Texture Atlases & Framebuffer Cache)
* **Context:** Drawing complete maps containing millions of static GIS polygons and relief textures together with dynamic targets in real-time at 60 FPS causes high overhead on the GPU and CPU due to frequent context changes and excessive draw calls. Complex military symbols (NATO APP-6) composed of multiple sub-vectors aggravate this problem if rendered individually each frame.
* **Decision (target design):** The framework is intended to evolve toward a layer-based rendering strategy:
  - **Cycle Separation:** Cache static map/terrain render targets and redraw them only after camera/data changes. The current TS layer manager dispatches static layer methods each rendered frame; terrain/geographic mesh buffers may be cached by individual layers, but there is no general offscreen framebuffer cache.
  - **Dynamic Texture Atlas:** The TS SDK exposes a WebGL2 texture-atlas registration utility for symbols. Its existence does not imply that all target rendering currently consumes the atlas.
  - **Instancing:** A batched instanced target/billboard path is a future optimization target; the current TS dynamic targets use Canvas 2D and the native CPU/vertex pipeline draws with egui.
* **Consequence:** High frame rate (stable 60 FPS), free CPU time on the main thread for tactical processing, and very low battery/resource consumption on static monitoring panels.

### ADR-006: Importing and Resolving Custom Symbols (SVG and PNG)
* **Implementation status:** The symbol compiler and browser `TextureAtlasManager` registration utility exist. Treat GPU billboard/instanced target rendering and a single cross-renderer symbol draw path below as target design; current TS dynamic targets draw through Canvas 2D and native targets use the CPU/egui pipeline.
* **Context:** In addition to standard procedural professional symbologies (ICAO/NATO), the host application needs to inject and render custom icons provided in vector (SVG) or rasterized (PNG) formats. The framework requires a workflow that unifies these external sources and maintains rendering consistency and performance in 2D and 3D visualizations.
* **Decision:** The responsibility for importing formats was separated by asset type, optimizing performance and keeping the Rust Core/WASM lightweight:
  - **Vector Symbols (SVG):** To avoid the computational cost and heavy dependencies of XML/SVG parsing at runtime in WASM, SVG files are processed at build time using the CLI tool **`tools/symbol-compiler`**. This tool maps SVG vector elements to pure Olayer primitives in a consolidated JSON file that is fed into the Core's `DeclarativeProvider` at runtime.
  - **Rasterized Symbols (PNG/JPG):** Rasterized images do not go through the Core. PNG/JPG loading is delegated to the TypeScript SDK via the `TextureAtlasManager::registerImageSymbol` method, which uses the browser's native image loading APIs and draws pixels directly into the Texture Atlas's offscreen canvas for submission to the GPU.
  - **Future unification target:** Normalize symbol assets to UV-addressable entries so render backends can choose flat sprites or camera-facing billboards. A shared instanced GPU target pipeline is not part of the current TS/native render loops.
* **Consequence:** Full visual customization flexibility, zero overhead of heavy decoders or file interpreters in the WASM Core, and consistent high-performance rendering of thousands of simultaneous symbols.

---

## 6. Current Workspace Structure Mapped to Components

Selected current paths (not an exhaustive listing) show where the C4 component responsibilities are implemented:

```text
olayer/
├── Cargo.toml                          # Workspace root; olayer-core / olayer-map-core / SDK members
├── core/                               # olayer-core mathematical/domain library
│   └── src/
│       ├── aeronautical/               # AIXM / GeoJSON aviation logic
│       ├── camera/                     # Camera state and projection matrices
│       ├── declutter/                  # Label placement solver
│       ├── geodesy/                    # WGS84/ECEF/ENU calculations
│       ├── projections/                # LCC, stereographic and Web Mercator
│       ├── sld/                        # SLD parser and style models
│       ├── symbol_registry/            # Symbol provider and resolution
│       ├── terrain/                    # DTED/RGB/GeoTIFF/scalar-grid engine
│       ├── volumetric/                 # Airspace and trajectory geometry
│       └── weather/                    # Radar, wind and isoline logic
├── map-core/                           # Separate olayer-map-core OGC contracts crate
│   └── src/                            # CRS, bounds, tiles, requests/capabilities and wire models
├── sdk/
│   ├── native/                         # Native Rust SDK library and host examples
│   │   ├── Cargo.toml
│   │   ├── cbindgen.toml
│   │   ├── build.rs
│   │   ├── libolayer_native.h          # Generated C ABI declarations
│   │   ├── src/
│   │   │   ├── c_ffi_bridge/           # C ABI adapters
│   │   │   ├── map_provider/           # Native source-specific I/O/cache
│   │   │   ├── native_controller/
│   │   │   ├── native_layer_manager/
│   │   │   ├── tools/
│   │   │   ├── wgpu_cpu_vertex_pipeline/
│   │   │   └── wgpu_gpu_pipeline/
│   │   └── demo/                       # winit/egui/wgpu example host
│   └── ts/                             # Browser TypeScript SDK
│       ├── package.json
│       ├── src/
│       │   ├── controller/
│       │   ├── layers/
│       │   ├── map_provider/           # TypeScript OGC runtime adapters
│       │   ├── renderer/               # WebGL2 and Canvas2D
│       │   └── tools/
│       └── wasm/                       # Rust WASM crate, exports and Map Core wire-v1
└── tools/symbol-compiler/              # SVG to declarative symbol build-time utility

```

---

## Validation

Pure math, provider and GPU tests exist. See the [testing guide](../guides/testing.md) for current Windows qualification results and the [roadmap](../plans/map-core.md) for future extensions explicitly outside the bounded Phase 5 contract (such as global/polar coverage and generic WCS2 interpretation). Historical WSLg/debug performance observations are not current acceptance results.
