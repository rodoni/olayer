import init, { WasmProjection, lla_to_ecef } from "olayer-wasm";
import { OlayerController } from "../src/controller";
import type { ViewMode } from "../src/controller";
import { WmsLayer } from "../src/layers/wms";
import { WcsTerrainSource } from "../src/map_provider/wcs_terrain";
import { WcsRasterSource, WmsMapSource } from "../src/map_provider/ogc_sources";
import { OgcHttpClient } from "../src/map_provider/ogc_client";

async function run(): Promise<string[]> {
  await init();
  const fixture = await (await fetch("/fixture-scene.json")).json();
  const errors: string[] = [];
  const controller = new OlayerController({
    glCanvas: document.querySelector<HTMLCanvasElement>("#map")!,
    canvas2D: document.querySelector<HTMLCanvasElement>("#overlay")!,
    projection: WasmProjection.new_stereographic(0, 0),
    initialCenterLatRad: 0, initialCenterLonRad: 0,
    viewportBaseMeters: 600000,
    logger: { debug: () => {}, error: (message, error) => { errors.push(`${message}: ${String(error)}`); } },
  });
  const layer = new WmsLayer("fixture", new WmsMapSource(new OgcHttpClient({ maxRetries: 0 }), {
    endpoint: "/fixture-wms", layers: "quadrants", crs: "EPSG:4326", bounds: fixture.bounds, width: 2, height: 2,
  }), { drapeTerrain: true });
  const terrain = new WcsTerrainSource("fixture-terrain", controller.terrainEngine,
    new WcsRasterSource(new OgcHttpClient({ maxRetries: 0 }), {
      endpoint: "/fixture-wcs", coverageId: "elevation", crs: "EPSG:4326", bounds: fixture.bounds, width: 3, height: 3,
    }));
  controller.layerManager.addLayer(layer);
  const results: string[] = [];
  try {
    await terrain.load();
    await layer.load(controller.gl);
    for (const mode of ["2D", "2.5D", "3D"] as ViewMode[]) {
      controller.setViewMode(mode);
      controller.setPitch(mode === "2.5D" ? 0.4 : 0);
      controller.setZoom(mode === "3D" ? 20 : 1);
      const camera = controller.getCameraState();
      const matrix = mode === "3D" ? controller.projection.get_3d_view_proj_matrix(camera)
        : mode === "2.5D" ? controller.projection.get_25d_view_proj_matrix(camera)
        : controller.projection.get_view_proj_matrix(camera);
      camera.free();
      const gl = controller.gl;
      gl.viewport(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight);
      gl.clearColor(0, 0, 0, 1);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      controller.layerManager.renderStaticLayers(gl, new Float32Array(matrix), { controller });
      if (errors.length) throw new Error(errors.join("; "));
      for (const [lonDeg, latDeg, expected] of [
        [-1.6, 0.8, [255, 0, 0]], [1.6, 0.8, [0, 255, 0]],
        [-1.6, -0.8, [0, 0, 255]], [1.6, -0.8, [255, 255, 0]],
      ] as const) {
        const lat = latDeg * Math.PI / 180, lon = lonDeg * Math.PI / 180;
        const position = mode === "3D" ? lla_to_ecef(lat, lon, fixture.elevation)
          : [...controller.projection.project(lat, lon, 0), mode === "2D" ? 0 : fixture.elevation];
        const [x, y, z] = position;
        const w = matrix[3]! * x! + matrix[7]! * y! + matrix[11]! * z! + matrix[15]!;
        const nx = (matrix[0]! * x! + matrix[4]! * y! + matrix[8]! * z! + matrix[12]!) / w;
        const ny = (matrix[1]! * x! + matrix[5]! * y! + matrix[9]! * z! + matrix[13]!) / w;
        const px = Math.floor((nx + 1) / 2 * gl.drawingBufferWidth);
        const py = Math.floor((ny + 1) / 2 * gl.drawingBufferHeight);
        const pixel = new Uint8Array(4);
        gl.readPixels(px, py, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
        if (expected.some((value, i) => Math.abs(pixel[i]! - value) > 35)) {
          throw new Error(`${mode} corner ${lonDeg},${latDeg}: expected ${expected}, got ${pixel}`);
        }
      }
      if (gl.getError() !== gl.NO_ERROR) throw new Error(`${mode}: WebGL error`);
      results.push(`${mode}: all four image corners render in the correct geographic positions`);
    }
    const wrappedLayer = new WmsLayer("wrapped-fixture", new WmsMapSource(new OgcHttpClient({ maxRetries: 0 }), {
      endpoint: "/fixture-wms-wrapped", layers: "seam", crs: "EPSG:4326",
      wrappedExtent: { westDegrees: 170, southDegrees: -10, eastDegrees: -170, northDegrees: 10 },
      width: 4, height: 2,
    }));
    controller.layerManager.addLayer(wrappedLayer);
    await wrappedLayer.load(controller.gl);
    layer.visible = false;
    controller.setCenter(0, Math.PI);
    controller.setViewMode("2D");
    controller.setZoom(0.25);
    const wrappedCamera = controller.getCameraState();
    const wrappedMatrix = controller.projection.get_view_proj_matrix(wrappedCamera);
    wrappedCamera.free();
    const gl = controller.gl;
    gl.viewport(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight);
    gl.clearColor(0, 0, 0, 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    controller.layerManager.renderStaticLayers(gl, new Float32Array(wrappedMatrix), { controller });
    for (const [lonDeg, expected] of [[172.5, [255, 0, 0]], [177.5, [0, 255, 0]], [-177.5, [255, 0, 0]], [-172.5, [0, 255, 0]]] as const) {
      const [x, y] = controller.projection.project(5 * Math.PI / 180, lonDeg * Math.PI / 180, 0);
      const w = wrappedMatrix[3]! * x! + wrappedMatrix[7]! * y! + wrappedMatrix[15]!;
      const nx = (wrappedMatrix[0]! * x! + wrappedMatrix[4]! * y! + wrappedMatrix[12]!) / w;
      const ny = (wrappedMatrix[1]! * x! + wrappedMatrix[5]! * y! + wrappedMatrix[13]!) / w;
      const px = Math.floor((nx + 1) / 2 * gl.drawingBufferWidth);
      const py = Math.floor((ny + 1) / 2 * gl.drawingBufferHeight);
      const pixel = new Uint8Array(4);
      gl.readPixels(px, py, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
      if (expected.some((value, index) => Math.abs(pixel[index]! - value) > 35)) {
        throw new Error(`Wrapped WMS longitude ${lonDeg}: expected atlas pixel ${expected}, got ${pixel}`);
      }
    }
    if (errors.length) throw new Error(errors.join("; "));
    results.push("Wrapped WMS split requests render two atlas patches with continuous U ranges");
    return results;
  } finally { terrain.unload(); controller.destroy(); }
}

run().then(results => {
  document.querySelector("#result")!.textContent = JSON.stringify({ ok: true, results });
}).catch(error => {
  document.querySelector("#result")!.textContent = JSON.stringify({ ok: false, error: String(error) });
});
