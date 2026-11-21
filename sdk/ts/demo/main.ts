import init, {
  WasmProjection,
  OlayerController,
  Layer,
  WebGLRenderer,
  CPURenderer,
  TileLayer,
  TerrainLayer,
  TerrainContourLayer,
  RasterTileSource,
  VectorTileSource,
  VectorTileLayer,
  WasmStyleRegistry,
} from "../src";
import type { AltitudeMode, InterpolatedTarget, TerrainRenderMode } from "../src";
import { applyTerrainVisibility } from "./terrain_visibility";

interface DemoLogger {
  info(message: string): void;
  error(message: string, error?: unknown): void;
}

const demoLogger: DemoLogger = {
  info: (message) => {
    const output = document.getElementById("consoleLog");
    if (output) output.textContent = `${message}\n${output.textContent}`;
  },
  error: (message, error) => {
    const detail = error instanceof Error ? error.message : String(error ?? "unknown error");
    const output = document.getElementById("consoleLog");
    if (output) output.textContent = `${message} ${detail}\n${output.textContent}`;
  },
};

function isInterpolatedTarget(value: unknown): value is InterpolatedTarget {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Record<string, unknown>;
  const position = candidate.position;
  if (typeof position !== "object" || position === null) return false;
  const coordinates = position as Record<string, unknown>;
  return typeof candidate.id === "string" &&
    typeof coordinates.lat === "number" &&
    typeof coordinates.lon === "number" &&
    typeof coordinates.height === "number" &&
    typeof candidate.heading_rad === "number";
}

function isInterpolatedTargetArray(value: unknown): value is InterpolatedTarget[] {
  return Array.isArray(value) && value.every(isInterpolatedTarget);
}

function getProjectionVersion(projection: WasmProjection): number {
  const candidate = projection as unknown as Record<string, unknown>;
  const version = candidate.version;
  return typeof version === "function" ? Number(version.call(projection)) : 0;
}

function getAtlasCanvas(atlasManager: unknown): HTMLCanvasElement | null {
  if (typeof atlasManager !== "object" || atlasManager === null) return null;
  const canvas = (atlasManager as Record<string, unknown>).atlasCanvas;
  return canvas instanceof HTMLCanvasElement ? canvas : null;
}

declare global {
  interface Window {
    olayerController?: OlayerController;
  }
}

// Pre-define coordinates for São Paulo (TMA SP) in radians
const SP_LAT_RAD = -23.62 * (Math.PI / 180);
const SP_LON_RAD = -46.65 * (Math.PI / 180);
const LOCAL_TERRAIN_FILES = ["23S48_ZN.tif", "23S465ZN.tif", "22S48_ZN.tif", "22S465ZN.tif"];

// Global State
let currentProjType = "Stereographic";
let activeProjection: WasmProjection;
let controller: OlayerController;
let gridLayer: GridLayer;
let radarLayer: RadarLayer;
let navAidLayer: NavAidLayer; // Dynamic layer for NavAids
let tileLayer: TileLayer | null = null;
let terrainLayer: TerrainLayer | null = null;
let terrainContourLayer: TerrainContourLayer | null = null;
let vectorLayer: VectorTileLayer | null = null;
let selectedTargetId: string | null = null;

// Helper to create a mock DTED Level 0 binary tile in memory
function createMockDted0(latStr: string, lonStr: string, numCols: number, numRows: number): Uint8Array {
  const colSize = 11 + numRows * 2;
  const totalSize = 3428 + numCols * colSize;
  const data = new Uint8Array(totalSize);

  // Fill header with spaces
  data.fill(32); // ASCII space

  // Set UHL1 signature
  data.set([85, 72, 76, 49], 0); // "UHL1"

  // Set longitude
  const lonPadded = lonStr.padEnd(8, " ");
  for (let i = 0; i < 8; i++) {
    data[4 + i] = lonPadded.charCodeAt(i);
  }

  // Set latitude
  const latPadded = latStr.padEnd(8, " ");
  for (let i = 0; i < 8; i++) {
    data[12 + i] = latPadded.charCodeAt(i);
  }

  // Set spacing
  data.set([48, 51, 48, 48], 20); // "0300"
  data.set([48, 51, 48, 48], 24); // "0300"

  // Set num_cols
  const colsStr = numCols.toString().padStart(4, "0");
  for (let i = 0; i < 4; i++) {
    data[47 + i] = colsStr.charCodeAt(i);
  }

  // Set num_rows
  const rowsStr = numRows.toString().padStart(4, "0");
  for (let i = 0; i < 4; i++) {
    data[51 + i] = rowsStr.charCodeAt(i);
  }

  // Write column data
  let offset = 3428;
  for (let c = 0; c < numCols; c++) {
    data[offset] = 0xAA; // Block sentinel
    const valOffset = offset + 7;
    for (let r = 0; r < numRows; r++) {
      const latFraction = r / numRows;
      const lonFraction = c / numCols;
      // Generate elevation ranging from 300m to 1200m
      const elevation = Math.round(500 + 400 * Math.sin(latFraction * Math.PI * 4) * Math.cos(lonFraction * Math.PI * 4));
      
      const idx = valOffset + r * 2;
      data[idx] = (elevation >> 8) & 0xFF;     // MSB
      data[idx + 1] = elevation & 0xFF;        // LSB
    }
    offset += colSize;
  }

  return data;
}

async function loadLocalGeoTiff(fileName: string): Promise<boolean> {
  const status = document.getElementById("terrainFileStatus");
  const url = `/@fs/home/rodoni/data/elevacao/${encodeURIComponent(fileName)}`;
  if (status) status.textContent = `Loading ${fileName}...`;
  try {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const bytes = new Uint8Array(await response.arrayBuffer());
    controller.terrainEngine.clear_all_terrain();
    const bounds = Array.from(controller.terrainEngine.load_geotiff_tile(bytes) as number[]);
    terrainLayer?.invalidateMesh();
    controller.triggerActive();
    if (status) status.textContent = `${fileName} loaded (${bounds.map(value => value.toFixed(3)).join(", ")})`;
    return true;
  } catch (error) {
    demoLogger.error(`Failed to load local GeoTIFF ${fileName}:`, error);
    if (status) status.textContent = `Could not load ${fileName}; using synthetic DTED`;
    return false;
  }
}

function loadMockDtedTerrain(): void {
  demoLogger.info("Loading mock DTED tiles...");
  for (let lat = -25; lat <= -22; lat++) {
    for (let lon = -48; lon <= -45; lon++) {
      const latStr = Math.abs(lat).toString().padStart(2, "0") + "0000" + (lat < 0 ? "S" : "N");
      const lonStr = Math.abs(lon).toString().padStart(3, "0") + "0000" + (lon < 0 ? "W" : "E");
      const tile = createMockDted0(latStr, lonStr, 100, 100);
      try {
        controller.terrainEngine.load_tile(tile);
      } catch (error) {
        demoLogger.error(`Failed to load tile for lat=${lat}, lon=${lon}:`, error);
      }
    }
  }
  demoLogger.info("Mock DTED tiles loaded successfully!");
}

function selectedAltitudeMode(): AltitudeMode {
  const value = (document.getElementById("altitudeModeSelect") as HTMLSelectElement | null)?.value;
  return (value as AltitudeMode | undefined) ?? "absolute";
}

// Draw the 2.5D vertical flight profile chart
function drawVerticalProfile(target: InterpolatedTarget, profileData: number[]): void {
  const canvas = document.getElementById("profileCanvas") as HTMLCanvasElement;
  if (!canvas) return;
  const ctx = canvas.getContext("2d");
  if (!ctx) return;

  const width = canvas.width;
  const height = canvas.height;

  // Clear
  ctx.clearRect(0, 0, width, height);

  // Parse profileData: [distance, elevation, lat, lon, height, ...]
  const numPoints = profileData.length / 5;
  if (numPoints < 2) return;

  const points: { distance: number; elevation: number; height: number }[] = [];
  let maxElev = 1000; // default min height scale in meters
  let maxDist = 1;

  for (let i = 0; i < numPoints; i++) {
    const dist = profileData[i * 5];
    const elev = profileData[i * 5 + 1];
    const ptHeight = profileData[i * 5 + 4];
    points.push({ distance: dist, elevation: elev, height: ptHeight });
    if (elev > maxElev) maxElev = elev;
    if (ptHeight > maxElev) maxElev = ptHeight;
    if (dist > maxDist) maxDist = dist;
  }

  // Add a bit of padding to Y scale
  maxElev *= 1.2;

  // Coordinate mapping helpers
  const getX = (dist: number) => (dist / maxDist) * (width - 40) + 20;
  const getY = (h: number) => height - 15 - (h / maxElev) * (height - 35);

  // Draw grid lines
  ctx.strokeStyle = "rgba(255, 255, 255, 0.05)";
  ctx.lineWidth = 1;
  for (let hStep = 0; hStep <= maxElev; hStep += 2000) {
    const y = getY(hStep);
    ctx.beginPath();
    ctx.moveTo(20, y);
    ctx.lineTo(width - 20, y);
    ctx.stroke();
    // Label
    ctx.fillStyle = "rgba(255, 255, 255, 0.3)";
    ctx.font = "8px 'Outfit', sans-serif";
    ctx.fillText(`${Math.round(hStep * 3.28084)} ft`, 2, y + 3);
  }

  // Draw terrain filled path
  ctx.beginPath();
  ctx.moveTo(getX(points[0].distance), getY(0));
  for (const p of points) {
    ctx.lineTo(getX(p.distance), getY(p.elevation));
  }
  ctx.lineTo(getX(points[points.length - 1].distance), getY(0));
  ctx.closePath();

  const terrainGrad = ctx.createLinearGradient(0, getY(maxElev), 0, height);
  terrainGrad.addColorStop(0, "rgba(141, 110, 99, 0.45)"); // Brownish terrain top
  terrainGrad.addColorStop(1, "rgba(62, 39, 35, 0.1)");
  ctx.fillStyle = terrainGrad;
  ctx.fill();

  ctx.strokeStyle = "rgba(141, 110, 99, 0.8)"; // Terrain stroke
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  ctx.moveTo(getX(points[0].distance), getY(points[0].elevation));
  for (const p of points) {
    ctx.lineTo(getX(p.distance), getY(p.elevation));
  }
  ctx.stroke();

  // Draw aircraft path (flight altitude profile)
  ctx.strokeStyle = "rgba(0, 176, 255, 0.5)";
  ctx.lineWidth = 2;
  ctx.setLineDash([4, 4]);
  ctx.beginPath();
  ctx.moveTo(getX(points[0].distance), getY(target.position.height));
  ctx.lineTo(getX(points[points.length - 1].distance), getY(target.position.height));
  ctx.stroke();
  ctx.setLineDash([]);

  // Find aircraft X position (which corresponds to 30km along the 80km path)
  const aircraftDist = 30000;
  const aircraftX = getX(aircraftDist);
  const aircraftY = getY(target.position.height);

  // Look up ground elevation under the aircraft
  let groundElev = 0;
  let minDistDiff = Infinity;
  for (const p of points) {
    const diff = Math.abs(p.distance - aircraftDist);
    if (diff < minDistDiff) {
      minDistDiff = diff;
      groundElev = p.elevation;
    }
  }

  const clearance = target.position.height - groundElev;
  const cfitHazard = clearance < 300; // < 1000 ft clearance

  // Draw clearance indicator line
  ctx.strokeStyle = cfitHazard ? "#ff1744" : "#00e676";
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  ctx.moveTo(aircraftX, aircraftY);
  ctx.lineTo(aircraftX, getY(groundElev));
  ctx.stroke();

  // Draw aircraft symbol (dot with halo)
  ctx.fillStyle = "#00b0ff";
  ctx.beginPath();
  ctx.arc(aircraftX, aircraftY, 5, 0, 2 * Math.PI);
  ctx.fill();
  ctx.strokeStyle = "#ffffff";
  ctx.lineWidth = 1;
  ctx.stroke();

  // Draw clearance text overlay
  ctx.fillStyle = cfitHazard ? "#ff1744" : "#00e676";
  ctx.font = "bold 9px 'Outfit', sans-serif";
  ctx.fillText(
    `CLEARANCE: ${Math.round(clearance * 3.28084)} FT ${cfitHazard ? "⚠️ CFIT HAZARD!" : "OK"}`,
    aircraftX + 10,
    (aircraftY + getY(groundElev)) / 2 + 3
  );

  // Draw labels
  ctx.fillStyle = "#ffffff";
  ctx.font = "bold 9px 'Outfit', sans-serif";
  ctx.fillText(`ALT: ${Math.round(target.position.height * 3.28084)} FT`, aircraftX - 30, aircraftY - 10);
}

// 1. Grid Layer (Static WebGL background)
class GridLayer extends Layer {
  private renderer: WebGLRenderer;
  private projection: WasmProjection;
  private viewMode = "2D";
  private lastVersion = 0;

  constructor(gl: WebGL2RenderingContext, projection: WasmProjection, viewMode = "2D") {
    super("static_grid");
    this.renderer = new WebGLRenderer(gl);
    this.projection = projection;
    this.viewMode = viewMode;
    this.lastVersion = getProjectionVersion(projection);
    this.renderer.rebuildGrid(this.projection, this.viewMode);
  }

  public updateProjection(newProjection: WasmProjection, viewMode: string): void {
    this.projection = newProjection;
    this.viewMode = viewMode;
    this.lastVersion = getProjectionVersion(newProjection);
    this.renderer.rebuildGrid(this.projection, this.viewMode);
  }

  public renderStatic(gl: WebGL2RenderingContext, viewProjMatrix: Float32Array): void {
    const version = getProjectionVersion(this.projection);
    if (this.lastVersion !== version) {
      this.renderer.rebuildGrid(this.projection, this.viewMode);
      this.lastVersion = version;
    }
    this.renderer.renderGrid(viewProjMatrix, this.viewMode === "3D");
  }

  public renderDynamic(ctx: CanvasRenderingContext2D, currentTime: number): void {
    // Grid has no dynamic screen overlays
  }
}

// 1.5 NavAid Layer (Dynamic Canvas 2D overlay for static navaids using compiled symbols)
interface NavAid {
  id: string;
  name: string;
  lat: number;
  lon: number;
  type: "vor" | "tacan";
}

const NAV_AIDS: NavAid[] = [
  {
    id: "CGO",
    name: "CONGONHAS VOR",
    lat: -23.6268 * Math.PI / 180,
    lon: -46.6596 * Math.PI / 180,
    type: "vor"
  },
  {
    id: "BGO",
    name: "GUARULHOS VOR",
    lat: -23.4322 * Math.PI / 180,
    lon: -46.4692 * Math.PI / 180,
    type: "vor"
  },
  {
    id: "KPS",
    name: "CAMPINAS TACAN",
    lat: -23.0074 * Math.PI / 180,
    lon: -47.1344 * Math.PI / 180,
    type: "tacan"
  }
];

class NavAidLayer extends Layer {
  private controller: OlayerController;
  public cpuRenderer: CPURenderer;

  constructor(controller: OlayerController) {
    super("dynamic_navaids");
    this.controller = controller;
    this.cpuRenderer = new CPURenderer(controller.ctx2d);
  }

  public renderStatic(gl: WebGL2RenderingContext, viewProjMatrix: Float32Array): void {
    // NavAids has no static WebGL elements
  }

  public renderDynamic(ctx: CanvasRenderingContext2D, currentTime: number): void {
    const camera = this.controller.getCameraState();
    const viewMode = this.controller.getViewMode();
    const viewProjMatrix = this.controller.currentViewProjMatrix;

    let centerXY: number[] = [0, 0];
    if (viewMode !== "3D") {
      try {
        centerXY = this.controller.projection.project(
          camera.center_lat,
          camera.center_lon,
          camera.center_height
        );
      } catch {
        camera.free();
        return;
      }
    }

    const atlasCanvas = getAtlasCanvas(this.controller.atlasManager);

    for (const na of NAV_AIDS) {
      const screenPos = this.cpuRenderer.projectToScreen(
        this.controller.projection,
        na.lat,
        na.lon,
        0.0, // height
        centerXY[0],
        centerXY[1],
        camera.zoom,
        camera.rotation,
        camera.viewport_base_meters,
        this.controller.glCanvas.width,
        this.controller.glCanvas.height,
        viewMode,
        viewProjMatrix,
        camera.center_lat,
        camera.center_lon
      );

      if (screenPos) {
        const symbolId = na.type === "vor" ? "civil:vor" : "civil:tacan";
        
        let symbolUv = this.controller.atlasManager.getSymbolUV(symbolId);
        if (!symbolUv) {
          try {
            symbolUv = this.controller.atlasManager.registerWasmSymbol(
              symbolId,
              this.controller.symbolRegistry,
              this.controller.styleRegistry
            );
          } catch (err) {
            demoLogger.error("Failed to register WASM symbol in atlas:", err);
          }
        }

        if (symbolUv && atlasCanvas) {
          const sw = symbolUv.width;
          const sh = symbolUv.height;
          ctx.save();
          ctx.translate(screenPos.x, screenPos.y);
          ctx.drawImage(
            atlasCanvas,
            symbolUv.u0 * atlasCanvas.width,
            symbolUv.v0 * atlasCanvas.height,
            sw,
            sh,
            -sw / 2,
            -sh / 2,
            sw,
            sh
          );

          // Draw station label
          ctx.fillStyle = na.type === "vor" ? "#00e676" : "#ff9100";
          ctx.font = "bold 9px 'Inter', 'Roboto', sans-serif";
          ctx.textAlign = "center";
          ctx.textBaseline = "top";
          ctx.fillText(na.id, 0, sh / 2 + 2);
          ctx.restore();
        }
      }
    }

    camera.free();
  }
}

// 2. Radar Traffic Layer (Dynamic Canvas 2D overlay)
class RadarLayer extends Layer {
  private controller: OlayerController;
  public cpuRenderer: CPURenderer;

  constructor(controller: OlayerController) {
    super("dynamic_radar_traffic");
    this.controller = controller;
    this.cpuRenderer = new CPURenderer(controller.ctx2d);
  }

  public renderStatic(gl: WebGL2RenderingContext, viewProjMatrix: Float32Array): void {
    // Traffic has no static elements
  }

  public renderDynamic(ctx: CanvasRenderingContext2D, currentTime: number): void {
    this.cpuRenderer.beginFrame();

    const camera = this.controller.getCameraState();
    const viewMode = this.controller.getViewMode();
    const viewProjMatrix = this.controller.currentViewProjMatrix;
    
    // Get camera center projected planar coordinates
    let centerXY: number[] = [0, 0];
    if (viewMode !== "3D") {
      try {
        centerXY = this.controller.projection.project(
          camera.center_lat,
          camera.center_lon,
          camera.center_height
        );
      } catch {
        camera.free();
        return;
      }
    }

    // Retrieve active targets list interpolated at currentTime
    let targets: InterpolatedTarget[] = [];
    try {
      const jsVal: unknown = this.controller.interpolator.interpolate_all(currentTime);
      if (isInterpolatedTargetArray(jsVal)) targets = jsVal;
    } catch (err) {
      demoLogger.error("Failed to interpolate targets:", err);
    }

    // Se houver tráfego ativo, mantém o controlador ativo (60 FPS) para animação suave
    if (targets.length > 0) {
      this.controller.triggerActive();
    }

    // Update target count in UI
    const targetCountEl = document.getElementById("targetCountVal");
    if (targetCountEl) {
      targetCountEl.innerText = targets.length.toString();
    }

    // Render 2.5D profile chart if a target is selected
    if (selectedTargetId) {
      const selectedTarget = targets.find(t => t.id === selectedTargetId);
      if (selectedTarget) {
        // Generate route coords from -30km to +50km
        const routeCoords: number[] = [];
        const R = 6378137.0;
        const stepMeters = 2000;
        const startDist = -30000;
        const endDist = 50000;
        const heading = selectedTarget.heading_rad ?? 0.0;
        
        for (let dist = startDist; dist <= endDist; dist += stepMeters) {
          // Calculate coordinate at offset 'dist' along the heading
          const latOffset = (dist * Math.cos(heading)) / R;
          const lonOffset = (dist * Math.sin(heading)) / (R * Math.cos(selectedTarget.position.lat));

          const sampleLat = selectedTarget.position.lat + latOffset;
          const sampleLon = selectedTarget.position.lon + lonOffset;

          // Convert to degrees for get_vertical_profile
          routeCoords.push(sampleLat * 180 / Math.PI, sampleLon * 180 / Math.PI, selectedTarget.position.height);
        }

        try {
          const profileData = this.controller.terrainEngine.get_vertical_profile(
            new Float64Array(routeCoords),
            stepMeters
          );
          if (profileData) {
            drawVerticalProfile(selectedTarget, Array.from(profileData));
          }
        } catch (err) {
          demoLogger.error("Failed to calculate vertical profile:", err);
        }
      } else {
        selectedTargetId = null;
        const panel = document.getElementById("profile-panel");
        if (panel) panel.style.display = "none";
      }
    }

    // Render each aircraft
    for (const t of targets) {
      const screenPos = this.cpuRenderer.projectToScreen(
        this.controller.projection,
        t.position.lat,
        t.position.lon,
        t.position.height,
        centerXY[0],
        centerXY[1],
        camera.zoom,
        camera.rotation,
        camera.viewport_base_meters,
        this.controller.glCanvas.width,
        this.controller.glCanvas.height,
        viewMode,
        viewProjMatrix,
        camera.center_lat,
        camera.center_lon
      );

      if (screenPos) {
        let symbolId = "civil:plane";
        if (t.id.startsWith("TAM") || t.id.startsWith("GLO")) {
          symbolId = "civil:plane";
        } else if (t.id.startsWith("AZU")) {
          symbolId = "mil:fighter";
        } else if (t.id.startsWith("COP") || t.id.startsWith("HEL")) {
          symbolId = "custom:helicopter";
        } else {
          symbolId = "civil:plane";
        }

        let symbolUv = this.controller.atlasManager.getSymbolUV(symbolId);
        if (!symbolUv) {
          try {
            symbolUv = this.controller.atlasManager.registerWasmSymbol(
              symbolId,
              this.controller.symbolRegistry,
              this.controller.styleRegistry
            );
          } catch (err) {
            demoLogger.error("Failed to register WASM symbol in atlas:", err);
          }
        }

        const atlasCanvas = getAtlasCanvas(this.controller.atlasManager);

        this.cpuRenderer.drawTarget(
          {
            id: t.id,
            position: t.position,
            heading_rad: t.heading_rad,
          },
          screenPos,
          this.controller.projection,
          centerXY[0],
          centerXY[1],
          camera.zoom,
          camera.rotation,
          camera.viewport_base_meters,
          this.controller.glCanvas.width,
          this.controller.glCanvas.height,
          t.speed_mps ?? 180.0,
          atlasCanvas,
          symbolUv,
          viewMode,
          viewProjMatrix,
          camera.center_lat,
          camera.center_lon
        );
      }
    }

    camera.free();
  }
}

// Simulated Target Feed Generator (Radar updates every 1.5s)
interface SimulatedTarget {
  id: string;
  lat: number; // radians
  lon: number; // radians
  alt: number; // meters
  inputAltitude: number; // meters before altitude-mode resolution
  speed: number; // m/s
  heading: number; // radians
}

const activeSimulatedTargets: SimulatedTarget[] = [];

function generateRandomTarget(): void {
  const callsigns = ["TAM", "GLO", "AZU", "COP", "HEL", "ARG", "TAP", "AAL", "KLM", "DLH"];
  const randomCall = callsigns[Math.floor(Math.random() * callsigns.length)] + Math.floor(100 + Math.random() * 900);
  
  // Random offset around São Paulo center (approx +-50km)
  const offsetRadiusRad = (15 + Math.random() * 80) * 1000 / 6378137.0;
  const angle = Math.random() * 2 * Math.PI;

  const lat = SP_LAT_RAD + offsetRadiusRad * Math.cos(angle);
  const lon = SP_LON_RAD + offsetRadiusRad * Math.sin(angle);
  const inputAltitude = 1000 + Math.random() * 6000; // metres above the selected reference
  let alt = inputAltitude;
  try {
    alt = controller.resolveAltitude(lat, lon, inputAltitude, selectedAltitudeMode(), "use-absolute");
  } catch {
    // Keep the source altitude when the selected terrain is not available.
  }
  const speed = 180 + Math.random() * 70; // 350-500 KT
  const heading = Math.random() * 2 * Math.PI;

  const newTarget: SimulatedTarget = {
    id: randomCall,
    lat,
    lon,
    alt,
    inputAltitude,
    speed,
    heading,
  };

  activeSimulatedTargets.push(newTarget);
  
  // Feed target ping directly to interpolator
  controller.interpolator.update_target(
    newTarget.id,
    newTarget.lat,
    newTarget.lon,
    newTarget.alt,
    newTarget.speed,
    newTarget.heading,
    0.0, // level flight
    Date.now() / 1000
  );
  
  controller.triggerActive();
}

// Rebuilds and updates map layers based on GUI selections
function updateMapLayers(): void {
  if (!controller) return;

  // 1. Remove and destroy existing custom layers
  if (tileLayer) {
    controller.layerManager.removeLayer(tileLayer.id);
    tileLayer.destroy(controller.gl);
    tileLayer = null;
  }
  if (vectorLayer) {
    controller.layerManager.removeLayer(vectorLayer.id);
    vectorLayer.destroy(controller.gl);
    vectorLayer = null;
  }
  if (terrainLayer) {
    controller.layerManager.removeLayer(terrainLayer.id);
  }
  if (terrainContourLayer) {
    controller.layerManager.removeLayer(terrainContourLayer.id);
  }

  // Also remove standard layers temporarily so we can re-add in order
  if (gridLayer) {
    controller.layerManager.removeLayer(gridLayer.id);
  }
  if (navAidLayer) {
    controller.layerManager.removeLayer(navAidLayer.id);
  }
  if (radarLayer) {
    controller.layerManager.removeLayer(radarLayer.id);
  }

  // 2. Read values from GUI
  const mapSourceSelect = document.getElementById("mapSourceSelect") as HTMLSelectElement;
  const mapSource = mapSourceSelect ? mapSourceSelect.value : "osm";
  const baseMapOpacity = controller.getViewMode() === "3D" ? 0.95 : 0.35;

  const hostInput = document.getElementById("geoserverHostInput") as HTMLInputElement;
  let host = hostInput ? hostInput.value.trim() : "http://localhost:8080/geoserver";
  host = host.replace(/\/+$/, ""); // Remove trailing slashes

  const baseLayerInput = document.getElementById("geoserverLayerInput") as HTMLInputElement;
  const baseLayerName = baseLayerInput ? baseLayerInput.value.trim() : "topp:states";

  const vectorOverlayCheckbox = document.getElementById("showVectorOverlayCheckbox") as HTMLInputElement;
  const showVector = vectorOverlayCheckbox ? vectorOverlayCheckbox.checked : false;

  const vectorLayerInput = document.getElementById("vectorLayerInput") as HTMLInputElement;
  const vectorLayerName = vectorLayerInput ? vectorLayerInput.value.trim() : "topp:states";

  syncTerrainLayerVisibility();
  updateTerrainControlsVisibility(controller.getViewMode());

  // Toggle DOM element visibility based on selections
  const geoserverConfigGroup = document.getElementById("geoserverConfigGroup");
  if (geoserverConfigGroup) {
    geoserverConfigGroup.style.display = (mapSource === "geoserver_wms" || mapSource === "geoserver_tms") ? "block" : "none";
  }

  const vectorConfigGroup = document.getElementById("vectorConfigGroup");
  if (vectorConfigGroup) {
    vectorConfigGroup.style.display = showVector ? "block" : "none";
  }

  // 3. Rebuild Base Tile Layer if configured
  if (mapSource === "osm") {
    const osmSource = new RasterTileSource(
      controller.gl,
      "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
      1000
    );
    controller.dataManager.registerSource(osmSource);
    tileLayer = new TileLayer("osm_base_map", osmSource);
    tileLayer.opacity = baseMapOpacity;
  } else if (mapSource === "geoserver_wms") {
    const wmsSource = new RasterTileSource(
      controller.gl,
      (x, y, z) => {
        // Compute EPSG:3857 Bbox for XYZ tile coordinate
        const size = 20037508.342789244 * 2;
        const numTiles = 1 << z;
        const tileSize = size / numTiles;
        const minX = -20037508.342789244 + x * tileSize;
        const maxX = minX + tileSize;
        const maxY = 20037508.342789244 - y * tileSize;
        const minY = maxY - tileSize;
        return `${host}/wms?service=WMS&version=1.1.1&request=GetMap&layers=${baseLayerName}&styles=&bbox=${minX},${minY},${maxX},${maxY}&width=256&height=256&srs=EPSG:3857&format=image/png&transparent=true`;
      },
      1000
    );
    controller.dataManager.registerSource(wmsSource);
    tileLayer = new TileLayer("geoserver_base_map", wmsSource);
    tileLayer.opacity = baseMapOpacity;
  } else if (mapSource === "geoserver_tms") {
    const tmsSource = new RasterTileSource(
      controller.gl,
      (x, y, z) => {
        const y_tms = (1 << z) - 1 - y;
        return `${host}/gwc/service/tms/1.0.0/${baseLayerName}@EPSG:900913@png/${z}/${x}/${y_tms}.png`;
      },
      1000
    );
    controller.dataManager.registerSource(tmsSource);
    tileLayer = new TileLayer("geoserver_base_map", tmsSource);
    tileLayer.opacity = baseMapOpacity;
  }

  // 4. Rebuild Vector Layer if configured
  if (showVector) {
    const vecSource = new VectorTileSource(
      (x, y, z) => {
        const y_tms = (1 << z) - 1 - y;
        return `${host}/gwc/service/tms/1.0.0/${vectorLayerName}@EPSG:900913@geojson/${z}/${x}/${y_tms}.geojson`;
      },
      1000
    );
    vectorLayer = new VectorTileLayer("geoserver_vector_layer", vecSource);
    vectorLayer.opacity = 0.7;
  }

  // 5. Add layers back to Manager in correct rendering stack order
  if (terrainLayer) {
    controller.layerManager.addLayer(terrainLayer);
  }
  if (tileLayer) {
    controller.layerManager.addLayer(tileLayer);
  }
  if (vectorLayer) {
    controller.layerManager.addLayer(vectorLayer);
  }
  if (terrainContourLayer) {
    controller.layerManager.addLayer(terrainContourLayer);
  }
  if (gridLayer) {
    controller.layerManager.addLayer(gridLayer);
  }
  if (navAidLayer) {
    controller.layerManager.addLayer(navAidLayer);
  }
  if (radarLayer) {
    controller.layerManager.addLayer(radarLayer);
  }

  // Trigger repaint
  controller.triggerActive();
}

function syncTerrainLayerVisibility(): void {
  const terrainCheckbox = document.getElementById("showTerrainCheckbox") as HTMLInputElement | null;
  const contourCheckbox = document.getElementById("showTerrainContoursCheckbox") as HTMLInputElement | null;
  applyTerrainVisibility(
    controller.getViewMode(), terrainLayer, terrainContourLayer,
    terrainCheckbox?.checked ?? true, contourCheckbox?.checked ?? true,
  );
}

// Startup execution after WASM loading
async function start() {
  // 1. Initialize WebAssembly
  demoLogger.info("Initializing WebAssembly...");
  await init();
  demoLogger.info("WebAssembly initialized successfully!");

  // 2. Set active projection
  activeProjection = WasmProjection.new_stereographic(SP_LAT_RAD, SP_LON_RAD);

  // 3. Initialize Controller
  const glCanvas = document.getElementById("glCanvas") as HTMLCanvasElement;
  const canvas2D = document.getElementById("canvas2D") as HTMLCanvasElement;

  controller = new OlayerController({
    glCanvas,
    canvas2D,
    projection: activeProjection,
    initialCenterLatRad: SP_LAT_RAD,
    initialCenterLonRad: SP_LON_RAD,
    initialZoom: 1.0,
    viewportBaseMeters: 250000.0, // 250 km base TMA size
    altitudeMode: selectedAltitudeMode(),
    altitudeUnknownPolicy: "use-absolute",
  });

  // Fetch and register compiled SVG symbols library
  try {
    const symbolsResponse = await fetch("./assets/compiled_symbols.json");
    if (!symbolsResponse.ok) {
      throw new Error(`HTTP error ${symbolsResponse.status} fetching symbols`);
    }
    const compiledSymbolsJson = await symbolsResponse.text();
    controller.symbolRegistry.register_declarative_provider(compiledSymbolsJson);
    demoLogger.info("Compiled symbols library registered successfully!");
  } catch (err) {
    demoLogger.error("Failed to load compiled symbols library:", err);
  }

  // Register custom PNG helicopter symbol in atlas
  try {
    await controller.atlasManager.registerImageSymbol(
      "custom:helicopter",
      "./assets/custom_heli.png",
      32,
      32
    );
    demoLogger.info("Custom PNG helicopter symbol registered in atlas successfully!");
  } catch (err) {
    demoLogger.error("Failed to register custom PNG helicopter symbol:", err);
  }

  const sldXml = `<?xml version="1.0" encoding="UTF-8"?>
  <StyledLayerDescriptor version="1.0.0">
      <NamedLayer>
          <Name>civil:plane</Name>
          <UserStyle>
              <FeatureTypeStyle>
                  <Rule>
                      <PointSymbolizer>
                          <Graphic>
                              <Mark>
                                  <Fill>
                                      <CssParameter name="fill">#00E676</CssParameter>
                                  </Fill>
                              </Mark>
                          </Graphic>
                      </PointSymbolizer>
                  </Rule>
              </FeatureTypeStyle>
          </UserStyle>
      </NamedLayer>
  </StyledLayerDescriptor>`;
  controller.styleRegistry = WasmStyleRegistry.parse(sldXml);

  // Set controller on window for layers to access
  window.olayerController = controller;

  // Create static grid, navaid and radar layers (independent of base map URL)
  gridLayer = new GridLayer(controller.gl, activeProjection, "2D");
  terrainLayer = new TerrainLayer("dted_terrain_mesh", 32);
  terrainLayer.opacity = 0.9;
  terrainLayer.setImageryTemplate("https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}");
  terrainContourLayer = new TerrainContourLayer("dted_terrain_contours");
  terrainContourLayer.opacity = 0.95;
  navAidLayer = new NavAidLayer(controller);
  radarLayer = new RadarLayer(controller);

  const selectedTerrainFile = (document.getElementById("terrainFileSelect") as HTMLSelectElement | null)?.value ?? LOCAL_TERRAIN_FILES[0];
  if (!(await loadLocalGeoTiff(selectedTerrainFile))) {
    loadMockDtedTerrain();
  }

  // Initialize map layers based on GUI selections
  updateMapLayers();

  // Start render loop
  controller.startLoop();

  // Populate with 5 initial planes
  for (let i = 0; i < 5; i++) {
    generateRandomTarget();
  }

  // Hook simulated radar update interval (1 Hz update rate)
  setInterval(() => {
    const R = 6378137.0;
    const timeStep = 1.0; // 1 second update interval

    for (const t of activeSimulatedTargets) {
      // Calculate new position based on speed and heading
      const latOffset = (t.speed * timeStep * Math.cos(t.heading)) / R;
      const lonOffset = (t.speed * timeStep * Math.sin(t.heading)) / (R * Math.cos(t.lat));

      t.lat += latOffset;
      t.lon += lonOffset;

      // Optional slight flight level variations
      if (Math.random() > 0.8) {
        t.alt += (Math.random() > 0.5 ? 100 : -100);
        t.alt = Math.max(200, t.alt); // Keep above ground
      }

      // Feed updated target ping
      controller.interpolator.update_target(
        t.id,
        t.lat,
        t.lon,
        t.alt,
        t.speed,
        t.heading,
        0.0,
        Date.now() / 1000
      );
    }
  }, 1000);

  // Hook UI Stats Loop (FPS)
  setInterval(() => {
    const fpsEl = document.getElementById("fpsVal");
    if (fpsEl) {
      fpsEl.innerText = `${controller.getFPS()} FPS`;
    }
  }, 500);

  // Hook Event Listeners
  document.getElementById("mapSourceSelect")?.addEventListener("change", updateMapLayers);
  document.getElementById("geoserverHostInput")?.addEventListener("input", updateMapLayers);
  document.getElementById("geoserverLayerInput")?.addEventListener("input", updateMapLayers);
  document.getElementById("showVectorOverlayCheckbox")?.addEventListener("change", updateMapLayers);
  document.getElementById("showTerrainCheckbox")?.addEventListener("change", updateMapLayers);
  document.getElementById("showTerrainContoursCheckbox")?.addEventListener("change", updateMapLayers);
  document.getElementById("vectorLayerInput")?.addEventListener("input", updateMapLayers);
  document.getElementById("terrainExaggerationRange")?.addEventListener("input", (event) => {
    const value = Number.parseFloat((event.target as HTMLInputElement).value);
    const valText = document.getElementById("terrainExaggerationVal");
    if (valText) valText.textContent = `${value.toFixed(2)}x`;
    terrainLayer?.setVerticalExaggeration(value);
    terrainContourLayer?.setVerticalExaggeration(value);
    controller.triggerActive();
  });
  document.getElementById("terrainContourIntervalRange")?.addEventListener("input", (event) => {
    const value = Number.parseFloat((event.target as HTMLInputElement).value);
    terrainContourLayer?.setInterval(value);
    if (terrainLayer) {
      terrainLayer.setContours(terrainLayer.isContoursEnabled(), value);
    }
    controller.triggerActive();
  });
  document.getElementById("shaderContoursCheckbox")?.addEventListener("change", (event) => {
    const enabled = (event.target as HTMLInputElement).checked;
    const intervalRange = document.getElementById("terrainContourIntervalRange") as HTMLInputElement | null;
    const interval = intervalRange ? Number.parseFloat(intervalRange.value) : 100;
    terrainLayer?.setContours(enabled, interval);
    controller.triggerActive();
  });
  document.getElementById("terrainRenderModeSelect")?.addEventListener("change", (event) => {
    const mode = (event.target as HTMLSelectElement).value as TerrainRenderMode;
    terrainLayer?.setRenderMode(mode);
    const tawsGroup = document.getElementById("tawsConfigGroup");
    if (tawsGroup) {
      tawsGroup.style.display = mode === "taws" ? "block" : "none";
    }
    const imageryCheckbox = document.getElementById("terrainImageryCheckbox") as HTMLInputElement | null;
    if (imageryCheckbox && (mode === "textured" || mode === "hybrid")) {
      imageryCheckbox.checked = true;
      terrainLayer?.setImageryEnabled(true);
    }
    controller.triggerActive();
  });
  document.getElementById("tawsAltitudeRange")?.addEventListener("input", (event) => {
    const value = Number.parseFloat((event.target as HTMLInputElement).value);
    const valText = document.getElementById("tawsAltitudeVal");
    if (valText) valText.textContent = `${Math.round(value)}m`;
    terrainLayer?.setTawsReferenceAltitude(value);
    controller.triggerActive();
  });
  document.getElementById("hillshadeAzimuthRange")?.addEventListener("input", (event) => {
    terrainLayer?.setHillshade({ azimuthDeg: Number.parseFloat((event.target as HTMLInputElement).value) });
    controller.triggerActive();
  });
  document.getElementById("terrainImageryCheckbox")?.addEventListener("change", (event) => {
    const enabled = (event.target as HTMLInputElement).checked;
    terrainLayer?.setImageryEnabled(enabled);
    if (enabled) {
      const modeSelect = document.getElementById("terrainRenderModeSelect") as HTMLSelectElement | null;
      if (modeSelect && modeSelect.value !== "textured" && modeSelect.value !== "hybrid") {
        modeSelect.value = "hybrid";
        terrainLayer?.setRenderMode("hybrid");
      }
    }
    controller.triggerActive();
  });
  document.getElementById("terrainImagerySourceSelect")?.addEventListener("change", (event) => {
    const key = (event.target as HTMLSelectElement).value;
    const sources: Record<string, string> = {
      esri: "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}",
      esri_topo: "https://server.arcgisonline.com/ArcGIS/rest/services/World_Topo_Map/MapServer/tile/{z}/{y}/{x}",
      carto: "https://basemaps.cartocdn.com/rastertiles/voyager/{z}/{x}/{y}@2x.png",
      osm: "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
    };
    const template = sources[key] || sources.esri;
    terrainLayer?.setImageryTemplate(template);
    controller.triggerActive();
  });
  document.getElementById("loadTerrainFileBtn")?.addEventListener("click", async () => {
    const file = (document.getElementById("terrainFileSelect") as HTMLSelectElement).value;
    await loadLocalGeoTiff(file);
  });
  document.getElementById("altitudeModeSelect")?.addEventListener("change", () => {
    controller.setAltitudeMode(selectedAltitudeMode());
    for (const target of activeSimulatedTargets) {
      try {
        target.alt = controller.resolveAltitude(target.lat, target.lon, target.inputAltitude, selectedAltitudeMode(), "use-absolute");
        controller.interpolator.update_target(target.id, target.lat, target.lon, target.alt, target.speed, target.heading, 0.0, Date.now() / 1000);
      } catch {
        // Preserve the last valid target position if terrain is unavailable.
      }
    }
    controller.triggerActive();
  });

  document.getElementById("addAircraftBtn")?.addEventListener("click", () => {
    generateRandomTarget();
  });

  document.getElementById("clearTargetsBtn")?.addEventListener("click", () => {
    for (const t of activeSimulatedTargets) {
      controller.interpolator.remove_target(t.id);
    }
    activeSimulatedTargets.length = 0;
    selectedTargetId = null;
    const panel = document.getElementById("profile-panel");
    if (panel) panel.style.display = "none";
    controller.triggerActive();
  });

  // Aircraft click handler for vertical profile select
  canvas2D.addEventListener("click", (e) => {
    const rect = canvas2D.getBoundingClientRect();
    const mouseX = e.clientX - rect.left;
    const mouseY = e.clientY - rect.top;

    let nearestTarget: InterpolatedTarget | null = null;
    let minDist = 15; // click threshold in pixels

    const camera = controller.getCameraState();
    const viewMode = controller.getViewMode();
    const viewProjMatrix = controller.currentViewProjMatrix;
    
    let centerXY: number[] = [0, 0];
    if (viewMode !== "3D") {
      try {
        centerXY = controller.projection.project(
          camera.center_lat,
          camera.center_lon,
          camera.center_height
        );
      } catch {}
    }

    let targets: InterpolatedTarget[] = [];
    try {
      const jsVal: unknown = controller.interpolator.interpolate_all(Date.now() / 1000);
      if (isInterpolatedTargetArray(jsVal)) targets = jsVal;
    } catch {}

    for (const t of targets) {
      const screenPos = radarLayer.cpuRenderer.projectToScreen(
        controller.projection,
        t.position.lat,
        t.position.lon,
        t.position.height,
        centerXY[0],
        centerXY[1],
        camera.zoom,
        camera.rotation,
        camera.viewport_base_meters,
        canvas2D.width,
        canvas2D.height,
        viewMode,
        viewProjMatrix,
        camera.center_lat,
        camera.center_lon
      );

      if (screenPos) {
        const dx = screenPos.x - mouseX;
        const dy = screenPos.y - mouseY;
        const dist = Math.sqrt(dx * dx + dy * dy);
        if (dist < minDist) {
          minDist = dist;
          nearestTarget = t;
        }
      }
    }

    camera.free();

    if (nearestTarget) {
      selectedTargetId = nearestTarget.id;
      const panel = document.getElementById("profile-panel");
      if (panel) panel.style.display = "block";
      const callsignEl = document.getElementById("profileCallsign");
      if (callsignEl) callsignEl.innerText = selectedTargetId;
    } else {
      selectedTargetId = null;
      const panel = document.getElementById("profile-panel");
      if (panel) panel.style.display = "none";
    }
  });

  const projSelect = document.getElementById("projectionSelect") as HTMLSelectElement;
  projSelect?.addEventListener("change", (e) => {
    const selected = (e.target as HTMLSelectElement).value;
    if (selected === currentProjType) return;

    const oldProj = activeProjection;
    let viewMode: "2D" | "2.5D" | "3D" = "2D";
    
    if (selected === "Stereographic") {
      activeProjection = WasmProjection.new_stereographic(SP_LAT_RAD, SP_LON_RAD);
      viewMode = "2D";
    } else if (selected === "LCC") {
      activeProjection = WasmProjection.new_lcc(
        -20 * (Math.PI / 180),
        -25 * (Math.PI / 180),
        SP_LAT_RAD,
        SP_LON_RAD
      );
      viewMode = "2D";
    } else if (selected === "Mercator") {
      activeProjection = WasmProjection.new_web_mercator();
      viewMode = "2D";
    } else if (selected === "2.5D") {
      activeProjection = WasmProjection.new_web_mercator(); // Web Mercator base for 2.5D
      viewMode = "2.5D";
    } else if (selected === "3D") {
      viewMode = "3D";
      activeProjection = WasmProjection.new_web_mercator(); // dummy projection, unused in 3D
    }

    controller.setViewMode(viewMode);
    if (tileLayer) tileLayer.opacity = viewMode === "3D" ? 0.95 : 0.35;
    Object.defineProperty(controller, "projection", { value: activeProjection, writable: false });
    gridLayer.updateProjection(activeProjection, viewMode);
    updateTerrainControlsVisibility(viewMode);
    syncTerrainLayerVisibility();
    
    // Update camera controls panel visibility
    updateCameraControlsVisibility(viewMode);

    currentProjType = selected;
    controller.triggerActive();

    if (oldProj && oldProj !== activeProjection) {
      setTimeout(() => oldProj.free(), 100);
    }
  });

  // Set up initial camera controls visibility
  updateCameraControlsVisibility("2D");

  // Zoom range input listener
  document.getElementById("zoomRange")?.addEventListener("input", (e) => {
    const val = parseFloat((e.target as HTMLInputElement).value);
    controller.setZoom(val);
  });

  document.getElementById("zoomInBtn")?.addEventListener("click", () => {
    const currentZoom = controller.getZoom();
    controller.setZoom(currentZoom * 1.3);
  });

  document.getElementById("zoomOutBtn")?.addEventListener("click", () => {
    const currentZoom = controller.getZoom();
    controller.setZoom(currentZoom / 1.3);
  });

  // Bearing range input listener
  document.getElementById("bearingRange")?.addEventListener("input", (e) => {
    const val = parseFloat((e.target as HTMLInputElement).value);
    controller.setRotation(val * Math.PI / 180);
  });

  // Pitch range input listener
  // Pitch range input listener
  document.getElementById("pitchRange")?.addEventListener("input", (e) => {
    const val = parseFloat((e.target as HTMLInputElement).value);
    controller.setPitch(val * Math.PI / 180);
  });

  // Roll range input listener
  document.getElementById("rollRange")?.addEventListener("input", (e) => {
    const val = parseFloat((e.target as HTMLInputElement).value);
    controller.setRoll(val * Math.PI / 180);
  });

  // Reset Camera button listener
  document.getElementById("resetCameraBtn")?.addEventListener("click", () => {
    controller.setZoom(1.0);
    controller.setRotation(0.0);
    const defaultPitch = controller.getViewMode() === "2.5D" ? 35 * Math.PI / 180 : 0.0;
    controller.setPitch(defaultPitch);
    controller.setRoll(0.0);
    controller.setCenter(SP_LAT_RAD, SP_LON_RAD);
    controller.triggerActive();
  });

  // Run Benchmark button listener
  document.getElementById("runBenchmarkBtn")?.addEventListener("click", () => {
    window.location.href = "./benchmark.html";
  });

  // Periodically synchronize sliders with camera state
  setInterval(syncCameraSliders, 50);
}

function updateCameraControlsVisibility(viewMode: string) {
  const ctrlZoomGroup = document.getElementById("ctrlZoomGroup");
  const ctrlBearingGroup = document.getElementById("ctrlBearingGroup");
  const ctrlPitchGroup = document.getElementById("ctrlPitchGroup");
  const ctrlRollGroup = document.getElementById("ctrlRollGroup");

  if (viewMode === "2D") {
    if (ctrlZoomGroup) ctrlZoomGroup.style.display = "block";
    if (ctrlBearingGroup) ctrlBearingGroup.style.display = "block";
    if (ctrlPitchGroup) ctrlPitchGroup.style.display = "none";
    if (ctrlRollGroup) ctrlRollGroup.style.display = "none";
  } else if (viewMode === "2.5D") {
    if (ctrlZoomGroup) ctrlZoomGroup.style.display = "block";
    if (ctrlBearingGroup) ctrlBearingGroup.style.display = "block";
    if (ctrlPitchGroup) ctrlPitchGroup.style.display = "block";
    if (ctrlRollGroup) ctrlRollGroup.style.display = "none";
  } else if (viewMode === "3D") {
    if (ctrlZoomGroup) ctrlZoomGroup.style.display = "block";
    if (ctrlBearingGroup) ctrlBearingGroup.style.display = "block";
    if (ctrlPitchGroup) ctrlPitchGroup.style.display = "block";
    if (ctrlRollGroup) ctrlRollGroup.style.display = "block";
  }
}

function updateTerrainControlsVisibility(viewMode: string): void {
  const terrainGroup = document.getElementById("terrainRenderControls");
  if (terrainGroup) terrainGroup.style.opacity = viewMode === "2D" ? "0.45" : "1";
  for (const id of [
    "showTerrainCheckbox",
    "terrainFileSelect",
    "loadTerrainFileBtn",
    "terrainExaggerationRange",
    "showTerrainContoursCheckbox",
    "terrainContourIntervalRange",
    "shaderContoursCheckbox",
    "terrainRenderModeSelect",
    "tawsAltitudeRange",
    "terrainImageryCheckbox",
    "terrainImagerySourceSelect",
    "hillshadeAzimuthRange",
  ]) {
    const element = document.getElementById(id) as HTMLInputElement | HTMLSelectElement | HTMLButtonElement | null;
    if (element) element.disabled = viewMode === "2D";
  }
}

function syncCameraSliders() {
  if (!controller) return;

  const zoom = controller.getZoom();
  const rotation = controller.getRotation(); // in radians
  const pitch = controller.getPitch();
  const roll = controller.getRoll();

  // Zoom
  const zoomRange = document.getElementById("zoomRange") as HTMLInputElement;
  const zoomValText = document.getElementById("zoomValText");
  if (zoomRange && document.activeElement !== zoomRange) {
    zoomRange.value = zoom.toFixed(2);
  }
  if (zoomValText) {
    zoomValText.innerText = `${zoom.toFixed(1)}x`;
  }

  // Bearing
  const bearingDeg = Math.round((rotation * 180 / Math.PI) % 360);
  const bearingRange = document.getElementById("bearingRange") as HTMLInputElement;
  const bearingValText = document.getElementById("bearingValText");
  if (bearingRange && document.activeElement !== bearingRange) {
    bearingRange.value = bearingDeg.toString();
  }
  if (bearingValText) {
    bearingValText.innerText = `${bearingDeg}°`;
  }

  // Pitch
  const pitchDeg = Math.round(pitch * 180 / Math.PI);
  const pitchRange = document.getElementById("pitchRange") as HTMLInputElement;
  const pitchValText = document.getElementById("pitchValText");
  if (pitchRange && document.activeElement !== pitchRange) {
    pitchRange.value = pitchDeg.toString();
  }
  if (pitchValText) {
    pitchValText.innerText = `${pitchDeg}°`;
  }

  // Roll
  const rollDeg = Math.round(roll * 180 / Math.PI);
  const rollRange = document.getElementById("rollRange") as HTMLInputElement;
  const rollValText = document.getElementById("rollValText");
  if (rollRange && document.activeElement !== rollRange) {
    rollRange.value = rollDeg.toString();
  }
  if (rollValText) {
    rollValText.innerText = `${rollDeg}°`;
  }
}

// Launch application
start().catch((err: unknown) => {
  demoLogger.error("Failed to start Olayer Demo:", err);
});
