# Core architecture

Pure mathematical/domain engines in `core/`. API signatures live in the [core reference](../../reference/core.md), and [Map Core](../map-core.md) is a separate crate.

## 1. Olayer Core Component Diagram

`olayer-core` is an in-process Rust library, not a separately deployed C4 runtime container. This component view shows its public domain modules and the external SDK/interop packages that call it. Core does not manage network or disk I/O; providers/hosts pass decoded buffers or values in. `olayer-map-core` is a separate sibling crate and is not inside this diagram's Core boundary.

```mermaid
graph TB
    %% C4 node styles
    classDef external fill:#999999,stroke:#888888,color:#ffffff,stroke-width:2px;
    classDef container fill:#1168BD,stroke:#0f5ca7,color:#ffffff,stroke-width:2px;
    classDef component fill:#438DD5,stroke:#3b7cbd,color:#ffffff,stroke-width:2px;
    classDef bridge fill:#FFF9C4,stroke:#FBC02D,color:#5D4037,stroke-width:2px;
    classDef core fill:#E1F5FE,stroke:#0288D1,color:#01579B,stroke-width:2px;

    %% Runtime hosts and SDK packages
    subgraph SDK_Layers ["Host runtimes and linked SDK packages"]
        ts_sdk["📦 Olayer TS SDK<br>[TypeScript package]"]:::container
        native_sdk["📦 Olayer Native SDK<br>[Rust library package]"]:::container
        c_host["🧩 External C/C++ Host"]:::external
    end

    subgraph Interop_Packages ["Interop modules inside SDK packages"]
        wasm_bridge["🔗 Bridge WASM (wasm-bindgen)<br>[WASM Interop]"]:::bridge
        ffi_bridge["🔗 C-FFI Bridge (cbindgen)<br>[Native Interop]"]:::bridge
    end

    subgraph Olayer_Core_Library ["olayer-core Rust library"]
        %% Core components
        geodesy["📐 Geodesy Engine<br>[Component]<br>WGS84 ellipsoidal calculations and ECEF conversions."]:::core
        camera["📷 Camera Engine<br>[Component]<br>CameraState management and View-Proj matrices for 2D/2.5D/3D."]:::core
        projections["🗺️ Projections Engine<br>[Component]<br>Cartographic matrices and LCC, Stereographic, and Mercator projections."]:::core
        terrain["⛰️ Terrain Engine<br>[Component]<br>DTED/RGB/GeoTIFF/scalar-grid queries and altitude modes."]:::core
        sld_parser["📄 SLD Parser<br>[Component]<br>XML parser for Styled Layer Descriptor (OGC) styling."]:::core
        symbol_registry["🎖️ Symbol Registry<br>[Component]<br>Decoder and builder of tactical symbols (NATO/ICAO)."]:::core
        interpolator["⏱️ Target Interpolator<br>[Component]<br>State prediction and Dead Reckoning of dynamic geodetic targets."]:::core
        aero["🛫 Aeronautical Engine<br>[Component]<br>AIXM 5.1 & GeoJSON-Aviation ingestion and spatial containment."]:::core
        weather["⛈️ Weather Engine<br>[Component]<br>Radar dBZ colorizer, wind barbs, isolines, and SIGMET hazards."]:::core
        volumetric["📦 Volumetric Engine<br>[Component]<br>3D airspace polyhedrons and flight trajectory ribbons."]:::core
        declutter["🏷️ Declutter Engine<br>[Component]<br>8-octant force-directed label anti-cluttering."]:::core
    end

    %% SDK/host relationships
    ts_sdk -->|Invokes routines via JS| wasm_bridge
    native_sdk -->|Direct Rust crate calls| geodesy
    native_sdk -->|Direct Rust crate calls| camera
    native_sdk -->|Direct Rust crate calls| terrain
    c_host -->|Calls unsafe C ABI exports| ffi_bridge

    %% Core is called directly by the Rust SDK and through interop boundaries.

    %% WASM Bridge Connections
    wasm_bridge -->|Invokes / Controls| camera
    wasm_bridge -->|Injects binary / Queries| terrain
    wasm_bridge -->|Injects XML / Configures| sld_parser
    wasm_bridge -->|Queries SIDC| symbol_registry
    wasm_bridge -->|Registers / Interpolates| interpolator
    wasm_bridge -->|Parses / Queries| aero
    wasm_bridge -->|Colorizes / Contours| weather
    wasm_bridge -->|Extrudes 3D Meshes| volumetric
    wasm_bridge -->|Solves Label Layout| declutter

    %% FFI Bridge Connections
    ffi_bridge -->|Invokes / Controls| camera
    ffi_bridge -->|Injects binary / Queries| terrain
    ffi_bridge -->|Injects XML / Configures| sld_parser
    ffi_bridge -->|Queries SIDC| symbol_registry
    ffi_bridge -->|Registers / Interpolates| interpolator
    ffi_bridge -->|Parses / Queries| aero
    ffi_bridge -->|Colorizes / Contours| weather
    ffi_bridge -->|Extrudes 3D Meshes| volumetric
    ffi_bridge -->|Solves Label Layout| declutter

    %% Internal Core Dependencies
    camera -->|Requires projections| projections
    camera -->|Requires Earth models| geodesy
    projections -->|Requires Earth models| geodesy
    terrain -->|Requires LLA-ECEF conversion| geodesy
    interpolator -->|Requires distance/heading calculation| geodesy
    symbol_registry -->|Requires parsed rules| sld_parser
    aero -->|Requires polygon containment| geodesy
    weather -->|Requires polygon containment| geodesy
    volumetric -->|Requires ECEF conversion| geodesy
    declutter -->|Requires spatial math| geodesy

    linkStyle 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32 stroke:#555,stroke-width:1.5px;
```

---


## Module designs

- [geodesy](geodesy/arch.md)
- [projections](projections/arch.md)
- [camera](camera/arch.md)
- [terrain](terrain/arch.md)
- [sld](sld/arch.md)
- [symbol_registry](symbol_registry/arch.md)
- [interpolator](interpolator/arch.md)
- [aeronautical](aeronautical/arch.md)
- [weather](weather/arch.md)
- [volumetric](volumetric/arch.md)
- [declutter](declutter/arch.md)

See [terrain/altitude usage](../../guides/terrain.md), [WCS grids](../../guides/maps/wcs-terrain.md), and [shared polygon triangulation](../../guides/maps/wfs.md#polygon-fills-and-interior-holes) for current integration behavior.

## 3. Critical Core Data Flows

### 3.1 Target Projection and Drawing Pipeline
This flow illustrates how movement states are interpolated three-dimensionally on the globe and subsequently projected by the client SDK:

```mermaid
sequenceDiagram
    autonumber
    participant SDK as TS/Native SDK
    participant Inter as Target Interpolator
    participant Geo as Geodesy Engine
    participant Proj as Projections Engine
    
    SDK->>Inter: interpolate_all_with_status(time)
    loop For each registered target
        Inter->>Geo: direct(last_pos, heading, speed * dt)
        Geo-->>Inter: Interpolated_Pos (LatLon WGS84)
        Inter->>Inter: Updates altitude (last_alt + vertical_rate * dt)
    end
    Inter-->>SDK: Targets plus stale/clock-skewed/unavailable statuses
    
    Note over SDK, Proj: The SDK projects positions according to rendering needs (2D or 3D)
    SDK->>Proj: project(LatLon)
    Proj-->>SDK: Screen Coordinates (X, Y)
```

### 3.2 Vertical Alert Processing (MSAW)
This flow describes how the `Terrain Engine` calculates ground altitude on demand in $O(1)$ to emit terrain collision warnings.

```mermaid
sequenceDiagram
    autonumber
    participant SDK as TS/Native SDK
    participant Terrain as Terrain Engine
    participant Geo as Geodesy Engine

    SDK->>Terrain: calculate_clearance(latitude, longitude, aircraft_altitude, margin, policy)
    Terrain->>Terrain: Calculates Grid Index indices (Lat_Index, Lon_Index)
    alt Tile is not loaded in memory
        Terrain-->>SDK: Returns error (Missing Tile)
        SDK->>SDK: Requests DTED buffer download
    else Tile is loaded in cache
        Terrain->>Terrain: Gets elevation matrix corresponding to the Tile
        Terrain->>Geo: Converts angular fractions to metric distance
        Geo-->>Terrain: Local ellipsoidal scales
        Terrain->>Terrain: Applies Bilinear Interpolation on the 4 nearest grid points
        Terrain-->>SDK: Returns ClearanceResult (Safe / Warning)
        SDK->>SDK: Emits MSAW status
    else Unknown DTED sample
        Terrain-->>SDK: Returns ClearanceResult (Unknown) or policy error
    end
```

---

> [!NOTE]
> **Memory Management Policies:** The Core container does not have a garbage collector. In the WebAssembly environment, the TypeScript SDK must actively manage the lifecycle of Rust objects. For each instance generated by the Core via `wasm-bindgen` that goes out of scope in the SDK, the corresponding `.free()` method must be called to deallocate the linear memory.

> [!IMPORTANT]
> **Thread-Safety:** Core engines are not a substitute for host synchronization. In particular, mutable terrain/interpolator state must not be accessed concurrently without host-side locking. Native hosts should serialize writes and coordinate reads according to the owning SDK's threading model.
