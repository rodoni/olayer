import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";

// Build first via test:package. Only the tarball crosses into this consumer;
// neither workspace aliases nor workspace node_modules participate in resolution.
const sdkRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const temporaryRoot = await mkdtemp(join(tmpdir(), "olayer-package-"));
// Node cannot spawn npm.cmd as an executable without a shell on Windows.
// Invoke npm's JS CLI directly to keep arguments as separate, quoted argv.
const npmCli = process.env.npm_execpath ?? join(dirname(process.execPath), "node_modules", "npm", "bin", "npm-cli.js");
const run = (command, args, cwd = temporaryRoot) => execFileSync(command === "npm" ? process.execPath : command, command === "npm" ? [npmCli, ...args] : args, {
  cwd,
  encoding: "utf8",
  env: { ...process.env, NODE_PATH: "" },
  stdio: ["ignore", "pipe", "pipe"],
});

try {
  const manifest = JSON.parse(run("npm", ["pack", "--json", "--pack-destination", temporaryRoot], sdkRoot));
  assert.equal(manifest.length, 1);
  const [packed] = manifest;
  assert.equal(packed.name, "olayer-sdk");
  assert.equal(typeof packed.filename, "string");
  assert.equal(packed.filename, packed.filename.split("/").at(-1));
  const paths = new Set(packed.files.map((file) => file.path));
  for (const path of paths) {
    if (path.startsWith("dist/")) {
      assert.ok(path.endsWith(".d.ts") || path === "dist/olayer.js" || path === "dist/olayer.umd.cjs", `Unexpected or stale build artifact: ${path}`);
    }
  }
  for (const artifact of [
    "dist/index.d.ts", "dist/olayer.js", "dist/olayer.umd.cjs",
    "node_modules/olayer-wasm/package.json",
    "node_modules/olayer-wasm/olayer_wasm.js",
    "node_modules/olayer-wasm/olayer_wasm.d.ts",
    "node_modules/olayer-wasm/olayer_wasm_bg.wasm",
    "wasm/pkg/olayer_wasm_bg.wasm",
    "LICENSE",
  ]) {
    assert.ok(paths.has(artifact), `Missing packed artifact: ${artifact}`);
  }
  assert.ok(packed.bundled.includes("olayer-wasm"));
  const compiler = JSON.parse(await readFile(join(sdkRoot, "node_modules/typescript/package.json"), "utf8"));
  await writeFile(join(temporaryRoot, "package.json"), JSON.stringify({ private: true, type: "module" }));
  run("npm", ["install", "--ignore-scripts", "--no-audit", "--no-fund", join(temporaryRoot, packed.filename), `typescript@${compiler.version}`]);
  const installedRoot = join(temporaryRoot, "node_modules/olayer-sdk");
  assert.equal(await realpath(installedRoot), installedRoot, "Consumer must contain an installed package, not a workspace symlink");
  const wasm = await readFile(join(installedRoot, "wasm/pkg/olayer_wasm_bg.wasm"));
  assert.deepEqual([...wasm.subarray(0, 4)], [0, 97, 115, 109]);
  assert.deepEqual(wasm, await readFile(join(installedRoot, "node_modules/olayer-wasm/olayer_wasm_bg.wasm")));

  await writeFile(join(temporaryRoot, "consumer.ts"), `
import init, { WasmLatLon, WasmTerrainEngine, OlayerController, WcsTerrainSource, buildWmsGetMapUrl, map_build_request_json, map_parse_capabilities_json, map_validate_model_json } from "olayer-sdk";
import type { OlayerConfig, WmsMapRequestOptions } from "olayer-sdk";
const options = {
  endpoint: "https://example.test/wms", layers: "terrain", crs: "EPSG:4326",
  bounds: [-10, -20, 10, 20], width: 256, height: 256,
} satisfies WmsMapRequestOptions;
const url: string = buildWmsGetMapUrl(options);
const initialize: typeof init = init;
const coordinate: WasmLatLon = new WasmLatLon(0, 0, 0);
const engine: WasmTerrainEngine = new WasmTerrainEngine();
const createController = (config: OlayerConfig): OlayerController => new OlayerController(config);
const source: typeof WcsTerrainSource = WcsTerrainSource;
const buildWire: typeof map_build_request_json = map_build_request_json;
const parseCapabilities: typeof map_parse_capabilities_json = map_parse_capabilities_json;
const validateModel: typeof map_validate_model_json = map_validate_model_json;
void [url, initialize, coordinate, engine, createController, source, buildWire, parseCapabilities, validateModel];
`);
  await writeFile(join(temporaryRoot, "tsconfig.json"), JSON.stringify({
    compilerOptions: {
      target: "ES2022", module: "ESNext", moduleResolution: "Bundler",
      // wasm-bindgen exposes Symbol.dispose on owned WASM handles.
      lib: ["ES2022", "ESNext.Disposable", "DOM", "DOM.Iterable"], strict: true,
      noUncheckedIndexedAccess: true, exactOptionalPropertyTypes: true,
      noImplicitReturns: true, noFallthroughCasesInSwitch: true,
      noImplicitOverride: true, noPropertyAccessFromIndexSignature: true,
      skipLibCheck: false, noEmit: true, types: [],
    },
    files: ["consumer.ts"],
  }));
  run(process.execPath, [join(temporaryRoot, "node_modules/typescript/bin/tsc"), "--project", "tsconfig.json"]);

  await writeFile(join(temporaryRoot, "consumer.mjs"), `
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import init, * as sdk from "olayer-sdk";
const bytes = await readFile(new URL("./node_modules/olayer-sdk/wasm/pkg/olayer_wasm_bg.wasm", import.meta.url));
async function verify(api) {
  assert.equal(typeof api.default, "function");
  for (const name of ["OlayerController", "WcsTerrainSource", "WmsLayer", "WfsLayer", "map_build_request_json", "map_parse_capabilities_json", "map_validate_model_json"]) assert.equal(typeof api[name], "function");
  await api.default({ module_or_path: bytes });
  const point = new api.WasmLatLon(0.1, 0.2, 123);
  try {
    assert.equal(point.lat, 0.1);
    assert.equal(point.lon, 0.2);
    assert.equal(point.height, 123);
  } finally { point.free(); }
  const url = new URL(api.buildWmsGetMapUrl({ endpoint: "https://example.test/wms", layers: "terrain", crs: "EPSG:4326", bounds: [-10, -20, 10, 20], width: 256, height: 256 }));
  assert.equal(url.searchParams.get("BBOX"), "-20,-10,20,10");
  const wire = JSON.parse(api.map_build_request_json(JSON.stringify({ version: 1, operation: {
    kind: "wms", endpoint: { base: "https://example.test", path: "/ows?tenant=one#map" },
    layers: "roads", styles: "", bounds: { epsg: 4326, min_x: 10, min_y: 20, max_x: 30, max_y: 40 },
    width: 256, height: 128, format: "image/png", transparency: "transparent",
  } })));
  assert.equal(wire.version, 1);
  assert.equal(wire.url, "https://example.test/ows?tenant=one&SERVICE=WMS&REQUEST=GetMap&VERSION=1.3.0&LAYERS=roads&STYLES=&CRS=EPSG%3A4326&BBOX=20%2C10%2C40%2C30&WIDTH=256&HEIGHT=128&FORMAT=image%2Fpng&TRANSPARENT=true#map");
  assert.deepEqual(JSON.parse(api.map_parse_capabilities_json(new TextEncoder().encode('<WMS_Capabilities version="1.3.0"><Service><Title>Demo</Title></Service><Capability><Layer><Name>roads</Name></Layer></Capability></WMS_Capabilities>'))),
    { version: 1, service: "WMS", service_version: "1.3.0", title: "Demo", layers: ["roads"] });
  assert.deepEqual(JSON.parse(api.map_validate_model_json(JSON.stringify({ version: 1, operation: {
    kind: "coverage_scalar", bounds: { epsg: 4326, min_x: 0, min_y: 0, max_x: 1, max_y: 1 },
    width: 1, height: 1, sample_type: "Float64", samples: [4],
  } }))), { version: 1, valid: true });
  assert.throws(() => api.map_build_request_json('{"version":2,"operation":{}}'),
    (error) => error instanceof Error && error.code === "OL-CORE-MAP-0012" && error.module === "MAP");
}
assert.equal(init, sdk.default);
await verify(sdk);
await verify(createRequire(import.meta.url)("olayer-sdk"));
`);
  run(process.execPath, ["consumer.mjs"]);
  // A fresh module instance also verifies the bundled default WASM URL, not
  // just initialization using an explicitly supplied packaged binary.
  run(process.execPath, ["--input-type=module", "-e", 'import init, { WasmLatLon } from "olayer-sdk"; await init(); const p = new WasmLatLon(0, 0, 0); p.free();']);
  process.stdout.write("Package smoke passed: tarball artifacts, isolated install, strict declarations, ESM/CJS wire-v1/error contracts, explicit/default WASM initialization.\n");
} catch (error) {
  if (error instanceof Error && "stdout" in error && typeof error.stdout === "string") process.stderr.write(error.stdout);
  if (error instanceof Error && "stderr" in error && typeof error.stderr === "string") process.stderr.write(error.stderr);
  throw error;
} finally {
  await rm(temporaryRoot, { recursive: true, force: true });
}
