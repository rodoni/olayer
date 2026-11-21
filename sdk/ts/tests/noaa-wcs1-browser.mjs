// Manual visual-acceptance harness. Screenshots are temporary evidence, not pass/fail assertions.
import puppeteer from "puppeteer";
import { createServer } from "vite";
import { readFile } from "node:fs/promises";

const outputPrefix = process.argv[2] ?? "/tmp/kilo/noaa-browser";
const offline = process.argv.includes("--offline");
const sourceDerived = process.argv.includes("--source-derived");
if (offline && sourceDerived) throw new Error("Choose one offline NOAA response mode");
const specimens = offline || sourceDerived ? {
  bed: Array.from(await readFile(sourceDerived
    ? "/tmp/kilo/etopo-N60W030-bed-source-derived.tif" : "/tmp/kilo/etopo-bed-16.tif")),
  geoid: Array.from(await readFile(sourceDerived
    ? "/tmp/kilo/etopo-N60W030-geoid-source-derived.tif" : "/tmp/kilo/etopo-geoid-16.tif")),
} : null;
const vite = await createServer({ server: { host: "127.0.0.1", port: 0, open: false } });
let browser;
try {
  await vite.listen();
  browser = await puppeteer.launch({
    headless: true,
    args: ["--no-sandbox", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"],
  });
  const page = await browser.newPage();
  await page.setViewport({ width: 1440, height: 960, deviceScaleFactor: 1 });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto(`${vite.resolvedUrls.local[0]}demo/`, { waitUntil: "domcontentloaded" });
  await page.waitForFunction(() => window.olayerController?.terrainEngine !== undefined, { timeout: 30_000 });
  await page.waitForFunction(() => {
    const status = document.querySelector("#terrainFileStatus")?.textContent ?? "";
    return status.includes("loaded") || status.includes("Could not load");
  }, { timeout: 30_000 });
  const sample = await page.evaluate(async ({ saved, sourceDerived: derivative }) => {
    const { NoaaEtopoTerrainSource, OgcHttpClient, WmsLayer, WmsMapSource } = await import("/src/index.ts");
    const controller = window.olayerController;
    const reader = saved === null
      ? new OgcHttpClient({ maxRetries: 0, maxResponseBytes: 64 * 1024 * 1024 })
      : { fetchBytes: async (url, _signal, maxBytes) => {
        const selected = url.includes("15s_bed_elev_netcdf") ? saved.bed : url.includes("15s_geoid_netcdf") ? saved.geoid : null;
        if (selected === null || selected.length > maxBytes) throw new Error("invalid saved NOAA response");
        return Uint8Array.from(selected);
      } };
    const source = new NoaaEtopoTerrainSource("live-noaa", controller.terrainEngine, reader,
      { bounds: { west: -25, south: 50, east: -24.9, north: 50.1 }, width: 16, height: 16 });
    await source.load();
    const terrainLayer = controller.layerManager.getLayers().find((layer) => layer.id === "dted_terrain_mesh");
    terrainLayer?.setElevationRange(-3600, -3000);
    const wms = new WmsLayer("noaa-wms-overlay", new WmsMapSource(
      new OgcHttpClient({ maxRetries: 0, maxResponseBytes: 16 * 1024 * 1024 }),
      { endpoint: "https://ows.terrestris.de/osm/service", layers: "OSM-WMS",
        crs: "EPSG:4326", bounds: [-25, 49.99583333333334, -24.9, 50.10416666666667],
        width: 256, height: 256, format: "image/png", transparent: true },
    ), { drapeTerrain: true });
    wms.opacity = 0.4;
    await wms.load(controller.gl);
    controller.layerManager.addLayer(wms);
    document.querySelector("#terrainFileStatus").textContent = derivative
      ? "NOAA ETOPO2022 source-derived bed + geoid loaded offline"
      : saved === null ? "NOAA ETOPO2022 live WCS bed + geoid loaded" : "NOAA ETOPO2022 saved WCS bed + geoid loaded offline";
    controller.setCenter(50.05 * Math.PI / 180, -24.95 * Math.PI / 180);
    controller.setCenterHeight(controller.terrainEngine.get_elevation_status(
      50.05 * Math.PI / 180, -24.95 * Math.PI / 180,
    ).elevation_meters);
    controller.setZoom(20);
    controller.triggerActive();
    return controller.terrainEngine.get_elevation_status(
      50.04791666666667 * Math.PI / 180, -24.94791666666667 * Math.PI / 180,
    ).elevation_meters;
  }, { saved: specimens, sourceDerived });
  const modes = ["Stereographic", "2.5D", "3D"];
  const modeResults = [];
  for (const mode of modes) {
    await page.select("#projectionSelect", mode);
    await page.waitForFunction((expected) => document.querySelector("#projectionSelect")?.value === expected, {}, mode);
    modeResults.push(await page.evaluate(() => {
      const controller = window.olayerController;
      controller.setCenter(50.05 * Math.PI / 180, -24.95 * Math.PI / 180);
      controller.setCenterHeight(controller.terrainEngine.get_elevation_status(
        50.05 * Math.PI / 180, -24.95 * Math.PI / 180,
      ).elevation_meters);
      controller.setZoom(document.querySelector("#projectionSelect")?.value === "3D" ? 1000 : 20);
      controller.triggerActive();
      return { mode: controller.getViewMode(), lat: controller.getCenterLat(), lon: controller.getCenterLon(),
        layers: controller.layerManager.getLayers().map((layer) => ({ id: layer.id, visible: layer.visible })) };
    }));
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    modeResults[modeResults.length - 1].meshHeight = await page.evaluate(() => {
      const terrain = window.olayerController.layerManager.getLayers().find((layer) => layer.id === "dted_terrain_mesh");
      return terrain?.getMeshHeightAt?.(50.05 * Math.PI / 180, -24.95 * Math.PI / 180) ?? null;
    });
    if (mode === "2.5D" && modeResults[modeResults.length - 1].meshHeight === null) {
      throw new Error("2.5D WCS terrain mesh did not cover the camera center");
    }
    await page.screenshot({ path: `${outputPrefix}-${mode}.png` });
  }
  console.log(JSON.stringify({ sample, response: sourceDerived ? "source-derived-NOAA-NetCDF" : offline ? "saved-NOAA-WCS-TIFF" : "live-NOAA-WCS", modeResults, errors, screenshots: `${outputPrefix}-{mode}.png` }));
  if (errors.length) process.exitCode = 1;
} finally {
  await browser?.close();
  await vite.close();
}
