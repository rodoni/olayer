import { beforeAll, describe, expect, it } from "vitest";
import { initSync, WasmTerrainEngine, lla_to_ecef } from "olayer-wasm";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { buildWmsMesh, buildWmsMeshForWrappedExtent, splitWmsAntimeridianExtent } from "./wms_mesh";
import type { WmsMeshContext, WrappedGeographicExtent } from "./wms_mesh";
import type { OgcBounds } from "../map_provider/ogc";

const scene = JSON.parse(readFileSync(resolve(__dirname, "../../../../tests/fixtures/wms/scene.json"), "utf8"));
const bounds: OgcBounds = scene.bounds;
const antimeridianFixture: unknown = JSON.parse(readFileSync(resolve(__dirname, "../../../../tests/fixtures/wms/antimeridian.json"), "utf8"));
function isRecord(value: unknown): value is Record<string, unknown> { return typeof value === "object" && value !== null && !Array.isArray(value); }
function isFiniteNumber(value: unknown): value is number { return typeof value === "number" && Number.isFinite(value); }
function extentFromFixture(name: string): WrappedGeographicExtent {
  if (!isRecord(antimeridianFixture) || !isRecord(antimeridianFixture[name])) throw new TypeError("Invalid antimeridian fixture");
  const extent = antimeridianFixture[name];
  const west = extent["west"], south = extent["south"], east = extent["east"], north = extent["north"];
  if (!isFiniteNumber(west) || !isFiniteNumber(south) || !isFiniteNumber(east) || !isFiniteNumber(north)) throw new TypeError("Invalid antimeridian fixture coordinates");
  return { westDegrees: west, southDegrees: south, eastDegrees: east, northDegrees: north };
}
const context: WmsMeshContext = {
  viewMode: "2D", centerLat: 0, centerLon: 0, zoom: 1,
  project: (lat, lon) => [lon * 6378137, lat * 6378137],
};
beforeAll(() => initSync({ module: readFileSync(resolve(__dirname, "../../wasm/pkg/olayer_wasm_bg.wasm")) }));

describe("WMS image geometry", () => {
  it("places north-west image pixels at the north-west geographic corner", () => {
    const vertices = buildWmsMesh("EPSG:4326", bounds, context, 1);
    expect(vertices.length).toBe(30);
    expect(vertices[0]).toBeCloseTo(-2 * Math.PI / 180 * 6378137, 1);
    expect(vertices[1]).toBeCloseTo(Math.PI / 180 * 6378137, 1);
    expect(Array.from(vertices.slice(3, 5))).toEqual([0, 0]);
    expect(Array.from(vertices.slice(8, 10))).toEqual([0, 1]);
  });

  it("samples actual terrain in 2.5D/3D while 2D stays flat", () => {
    const terrain = new WasmTerrainEngine();
    try {
      terrain.load_rgb_tile(0, 0, 0, "mapbox", new Uint8Array([...scene.rgbaTerrain, ...scene.rgbaTerrain, ...scene.rgbaTerrain, ...scene.rgbaTerrain]), 2, 2);
      const elevation = (lat: number, lon: number): number | null => terrain.get_elevation_status(lat, lon).elevation_meters;
      const flat = buildWmsMesh("EPSG:4326", bounds, { ...context, elevation }, 2);
      const draped = buildWmsMesh("EPSG:4326", bounds, { ...context, viewMode: "2.5D", elevation }, 2);
      expect(flat[2]).toBe(0);
      expect(draped[2]).toBeCloseTo(scene.elevation, 1);
      const globe = buildWmsMesh("EPSG:4326", bounds, { ...context, viewMode: "3D", elevation }, 2);
      const expected = lla_to_ecef(Math.PI / 180, -2 * Math.PI / 180, scene.elevation);
      for (let i = 0; i < 3; i++) expect(globe[i]).toBeCloseTo(expected[i]!, 0);
      expect(buildWmsMesh("EPSG:4326", bounds, { ...context, viewMode: "2.5D", elevation: () => null }, 2)).toHaveLength(0);
    } finally { terrain.free(); }
  });

  it("subdivides the globe and clips its far side, including camera attitude changes", () => {
    const globe = { ...context, viewMode: "3D" as const };
    expect(buildWmsMesh("EPSG:4326", bounds, globe, 16).length).toBe(16 * 16 * 6 * 5);
    expect(buildWmsMesh("EPSG:4326", [170, -1, 175, 1], globe, 4)).toHaveLength(0);
    expect(buildWmsMesh("EPSG:4326", bounds, { ...globe, pitch: Math.PI }, 4)).toHaveLength(0);
    const edge = buildWmsMesh("EPSG:4326", [65, -1, 85, 1], globe, 4);
    expect(edge.length).toBeGreaterThan(0);
    for (let i = 0; i < edge.length; i += 5) expect(edge[i]).toBeGreaterThanOrEqual(6378137 ** 2 / (6378137 + 15000000) - 1);
  });

  it("matches the shared antimeridian patch and UV-split fixture", () => {
    if (!isRecord(antimeridianFixture)) throw new TypeError("Invalid antimeridian fixture root");
    for (const [inputKey, outputKey] of [
      ["crossing", "crossingPatches"], ["westEndpoint", "westEndpointPatches"],
      ["eastEndpoint", "eastEndpointPatches"], ["nonCrossing", "nonCrossingPatches"],
    ] as const) {
      const patches = splitWmsAntimeridianExtent(extentFromFixture(inputKey));
      const expected = antimeridianFixture[outputKey];
      if (!Array.isArray(expected)) throw new TypeError("Invalid expected antimeridian patches");
      expect(patches).toHaveLength(expected.length);
      for (const [index, patch] of patches.entries()) {
        const raw = expected[index];
        if (!isRecord(raw) || !Array.isArray(raw["bounds"]) || !Array.isArray(raw["uRange"])) throw new TypeError("Invalid expected patch");
        expect(patch.bounds).toEqual(raw["bounds"]);
        expect(patch.uRange).toEqual(raw["uRange"]);
      }
    }
    const patches = buildWmsMeshForWrappedExtent(extentFromFixture("crossing"), context, 1);
    expect(patches).toHaveLength(2);
    for (const patch of patches) {
      const us = Array.from(patch.vertices).filter((_value, index) => index % 5 === 3);
      expect(Math.min(...us)).toBeGreaterThanOrEqual(patch.uRange[0]);
      expect(Math.max(...us)).toBeLessThanOrEqual(patch.uRange[1]);
    }
    expect(() => splitWmsAntimeridianExtent({ westDegrees: 180, southDegrees: -1, eastDegrees: -180, northDegrees: 1 })).toThrowError(RangeError);
  });

  it("reuses terrain samples at the ±180° edge for sibling WMS patches", () => {
    const samples = new Set<string>();
    const patches = buildWmsMeshForWrappedExtent({
      westDegrees: 170, southDegrees: -10, eastDegrees: -170, northDegrees: 10,
    }, {
      viewMode: "2.5D", centerLat: 0, centerLon: Math.PI, zoom: 1,
      project: (lat, lon) => [lon * 6_378_137, lat * 6_378_137],
      elevation: (lat, lon) => { samples.add(`${lat}/${lon}`); return 0; },
    }, 1);
    expect(patches).toHaveLength(2);
    expect(samples.size).toBe(6);
  });

  it("maps Mercator metres to the same geographic footprint", () => {
    const radius = 6378137;
    const mercator: OgcBounds = [
      bounds[0] * Math.PI / 180 * radius, Math.asinh(Math.tan(bounds[1] * Math.PI / 180)) * radius,
      bounds[2] * Math.PI / 180 * radius, Math.asinh(Math.tan(bounds[3] * Math.PI / 180)) * radius,
    ];
    expect(buildWmsMesh("EPSG:3857", mercator, context, 1)).toEqual(buildWmsMesh("EPSG:4326", bounds, context, 1));
  });

  it("rejects unsupported CRS, invalid bounds and nonfinite geometry", () => {
    expect(() => buildWmsMesh("EPSG:4978", bounds, context)).toThrow();
    expect(() => buildWmsMesh("EPSG:4326", [-181, -1, 1, 1], context)).toThrow();
    expect(() => buildWmsMesh("EPSG:4326", bounds, context, 65)).toThrow();
    expect(() => buildWmsMesh("EPSG:4326", bounds, { ...context, project: () => [NaN, 0] })).toThrow();
  });
});
