import { beforeAll, describe, expect, it } from "vitest";
import { initSync, WasmTerrainEngine } from "olayer-wasm";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { decodeWcs1GeoTiff, Wcs1GeoTiffError } from "./wcs1_geotiff";
import { NoaaEtopoTerrainSource } from "../index";

beforeAll(() => initSync({ module: readFileSync(resolve(__dirname, "../../wasm/pkg/olayer_wasm_bg.wasm")) }));

interface FixtureOptions {
  readonly little?: boolean;
  readonly width?: number;
  readonly height?: number;
  readonly rowsPerStrip?: number;
  readonly samples?: readonly number[];
  readonly nodata?: string;
  readonly nodataNullTerminated?: boolean;
  readonly scale?: readonly number[];
  readonly tie?: readonly number[];
  readonly keys?: readonly number[];
  readonly omit?: number;
  readonly duplicate?: number;
  readonly transform?: boolean;
  readonly shortDimensions?: boolean;
  readonly shortStripByteCounts?: boolean;
  readonly orientation?: number;
  readonly predictor?: boolean;
}

function fixture(options: FixtureOptions = {}): Uint8Array {
  const little = options.little ?? false;
  const width = options.width ?? 2;
  const height = options.height ?? 2;
  const rows = options.rowsPerStrip ?? 1;
  const samples = options.samples ?? [1.25, -9999, 3.5, 4.75];
  const stripCount = Math.ceil(height / rows);
  const entries: Array<{ tag: number; type: number; values: readonly number[] }> = [
    { tag: 254, type: options.shortDimensions ? 3 : 4, values: [2] },
    { tag: 256, type: options.shortDimensions ? 3 : 4, values: [width] },
    { tag: 257, type: options.shortDimensions ? 3 : 4, values: [height] },
    { tag: 258, type: 3, values: [32] },
    { tag: 259, type: 3, values: [1] },
    { tag: 262, type: 3, values: [1] },
    { tag: 273, type: 4, values: Array(stripCount).fill(0) },
    { tag: 277, type: 3, values: [1] },
    { tag: 278, type: options.shortDimensions ? 3 : 4, values: [rows] },
    { tag: 279, type: options.shortStripByteCounts ? 3 : 4, values: Array.from({ length: stripCount }, (_, i) => Math.min(rows, height - i * rows) * width * 4) },
    { tag: 284, type: 3, values: [1] },
    { tag: 339, type: 3, values: [3] },
    { tag: 33550, type: 12, values: options.scale ?? [0.25, 0.5, 0] },
    { tag: 33922, type: 12, values: options.tie ?? [0, 0, 0, -70.5, 40.25, 0] },
    { tag: 34735, type: 3, values: options.keys ?? [1, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326] },
    { tag: 42113, type: 2, values: [...new TextEncoder().encode(`${options.nodata ?? "-9999"}${options.nodataNullTerminated === false ? "" : "\0"}`)] },
  ];
  if (options.orientation !== undefined) entries.push({ tag: 274, type: 3, values: [options.orientation] });
  if (options.predictor) entries.push({ tag: 317, type: 3, values: [2] });
  if (options.transform) entries.push({ tag: 34264, type: 12, values: Array(16).fill(0) });
  if (options.omit !== undefined) entries.splice(entries.findIndex((e) => e.tag === options.omit), 1);
  if (options.duplicate !== undefined) {
    const entry = entries.find((e) => e.tag === options.duplicate);
    if (entry) entries.push(entry);
  }
  entries.sort((a, b) => a.tag - b.tag);
  const sizes = new Map([[2, 1], [3, 2], [4, 4], [12, 8]]);
  const directoryEnd = 8 + 2 + entries.length * 12 + 4;
  let cursor = directoryEnd;
  const positions = entries.map((entry) => {
    const size = (sizes.get(entry.type) ?? 0) * entry.values.length;
    if (size <= 4) return -1;
    const offset = cursor;
    cursor += size;
    return offset;
  });
  const stripStart = cursor;
  const bytes = new Uint8Array(stripStart + samples.length * 4);
  const view = new DataView(bytes.buffer);
  bytes[0] = bytes[1] = little ? 73 : 77;
  view.setUint16(2, 42, little);
  view.setUint32(4, 8, little);
  view.setUint16(8, entries.length, little);
  entries.forEach((entry, index) => {
    const base = 10 + index * 12;
    view.setUint16(base, entry.tag, little);
    view.setUint16(base + 2, entry.type, little);
    view.setUint32(base + 4, entry.values.length, little);
    const position = positions[index] ?? -1;
    const valueOffset = position < 0 ? base + 8 : position;
    if (position >= 0) view.setUint32(base + 8, position, little);
    const values = entry.tag === 273
      ? entry.values.map((_, i) => stripStart + i * rows * width * 4)
      : entry.values;
    values.forEach((value, i) => {
      const offset = valueOffset + i * (sizes.get(entry.type) ?? 0);
      if (entry.type === 2) bytes[offset] = value;
      else if (entry.type === 3) view.setUint16(offset, value, little);
      else if (entry.type === 4) view.setUint32(offset, value, little);
      else view.setFloat64(offset, value, little);
    });
  });
  samples.forEach((value, i) => view.setFloat32(stripStart + 4 * i, value, little));
  return bytes;
}

describe("opt-in WCS1 classic GeoTIFF Float32 decoder", () => {
  it("uses TIFF's contiguous default when a single-band source omits PlanarConfiguration", () => {
    const grid = decodeWcs1GeoTiff(fixture({ omit: 284, shortStripByteCounts: true }));
    expect(grid.samples).toEqual(new Float64Array([1.25, -9999, 3.5, 4.75]));
  });
  it.each([false, true])("decodes %s endian strips without request dimensions", (little) => {
    const result = decodeWcs1GeoTiff(fixture({ little, width: 2, height: 3, rowsPerStrip: 2, samples: [1.25, -9999, 3.5, 4.75, 5.5, 6.25] }));
    expect(result).toMatchObject({ width: 2, height: 3, epsg: 4326, nodata: -9999, bounds: [-70.5, 38.75, -70, 40.25] });
    expect([...result.samples]).toEqual([1.25, -9999, 3.5, 4.75, 5.5, 6.25]);
  });

  it("normalizes nodata to the exact Float32 value and retains colliding valid values", () => {
    const rounded = Math.fround(0.1);
    const result = decodeWcs1GeoTiff(fixture({ nodata: "0.1", samples: [rounded, 0.10000001, 2, 3] }));
    expect(result.nodata).toBe(rounded);
    expect(result.samples[0]).toBe(rounded);
    expect(result.samples[1]).toBe(Math.fround(0.10000001));
  });

  it("derives corners from raster tiepoint coordinates and pixel scale", () => {
    expect(decodeWcs1GeoTiff(fixture({ tie: [4, 3, 0, -70, 40, 0] })).bounds)
      .toEqual([-71, 40.5, -70.5, 41.5]);
  });

  it("rejects malformed metadata and unsafe raster layouts", () => {
    const bad: Uint8Array[] = [
      fixture({ omit: 33550 }), fixture({ duplicate: 256 }), fixture({ transform: true }),
      fixture({ keys: [1, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 2, 2048, 0, 1, 4326] }),
      fixture({ nodata: "NaN" }), fixture({ scale: [-1, 1, 0] }),
      fixture({ samples: [NaN, 1, 2, 3] }), fixture({ width: 8193 }),
      fixture({ orientation: 2 }), fixture({ predictor: true }),
      fixture({ scale: [0.25, 0.5, 1] }), fixture({ tie: [0, 0, 0, -70.5, 40.25, 1] }),
    ];
    const overlap = fixture();
    const view = new DataView(overlap.buffer);
    // StripOffsets is the seventh sorted directory entry; point into its own directory.
    view.setUint32(10 + 6 * 12 + 8, 8);
    bad.push(overlap);
    for (const data of bad) expect(() => decodeWcs1GeoTiff(data)).toThrowError(Wcs1GeoTiffError);
  });

  it("rejects truncated inputs, a second IFD and oversized byte views", () => {
    const valid = fixture();
    expect(() => decodeWcs1GeoTiff(valid.subarray(0, valid.length - 1))).toThrowError(Wcs1GeoTiffError);
    const chained = fixture();
    new DataView(chained.buffer).setUint32(8 + 2 + 16 * 12, 8);
    expect(() => decodeWcs1GeoTiff(chained)).toThrowError(Wcs1GeoTiffError);
    expect(() => decodeWcs1GeoTiff(new Uint8Array(64 * 1024 * 1024 + 1))).toThrowError(Wcs1GeoTiffError);
  });

  it("honors subarray byte offsets and rejects overlapping or short strips", () => {
    const data = fixture();
    const padded = new Uint8Array(data.length + 10);
    padded.set(data, 5);
    expect([...decodeWcs1GeoTiff(padded.subarray(5, 5 + data.length)).samples]).toEqual([1.25, -9999, 3.5, 4.75]);

    const overlap = fixture();
    const view = new DataView(overlap.buffer);
    const offsets = view.getUint32(10 + 6 * 12 + 8);
    view.setUint32(offsets + 4, view.getUint32(offsets) + 4);
    expect(() => decodeWcs1GeoTiff(overlap)).toThrowError(Wcs1GeoTiffError);

    const short = fixture();
    const shortView = new DataView(short.buffer);
    const byteCounts = shortView.getUint32(10 + 9 * 12 + 8);
    shortView.setUint32(byteCounts, 4);
    expect(() => decodeWcs1GeoTiff(short)).toThrowError(Wcs1GeoTiffError);
  });

  it("accepts a missing optional nodata tag but never infers one from samples", () => {
    const result = decodeWcs1GeoTiff(fixture({ omit: 42113 }));
    expect(result.nodata).toBeNull();
    expect(result.samples[1]).toBe(-9999);
  });

  it("accepts an explicit degrees angular GeoKey, but not a different angular unit", () => {
    const keys = [1, 1, 0, 4, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326, 2054, 0, 1, 9102];
    expect(decodeWcs1GeoTiff(fixture({ keys })).epsg).toBe(4326);
    expect(() => decodeWcs1GeoTiff(fixture({ keys: [...keys.slice(0, -1), 9101] }))).toThrowError(Wcs1GeoTiffError);
  });

  it("accepts NOAA's explicit Greenwich prime meridian and fractional Float32 NoData", () => {
    const keys = [1, 1, 0, 5, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326, 2051, 0, 1, 8901, 2054, 0, 1, 9102];
    const grid = decodeWcs1GeoTiff(fixture({ keys, shortDimensions: true, nodata: "62.63285", nodataNullTerminated: false, samples: [63.83, Math.fround(62.63285), 63.9, 63.94] }));
    expect(grid.nodata).toBe(Math.fround(62.63285));
    expect(grid.samples[1]).toBe(grid.nodata);
    expect(() => decodeWcs1GeoTiff(fixture({ keys: [...keys.slice(0, -5), 8902, ...keys.slice(-4)] }))).toThrowError(Wcs1GeoTiffError);
  });
});

describe("NOAA paired WCS1 terrain", () => {
  const bounds = { west: -25, south: 50, east: -24.9, north: 50.1 } as const;
  const raster = (samples: readonly number[], nodata: string, dimensions: { readonly width: number; readonly height: number; readonly north: number; readonly scale: number } = { width: 2, height: 2, north: 50.1, scale: 0.05 }): Uint8Array => fixture({
    keys: [1, 1, 0, 5, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326, 2051, 0, 1, 8901, 2054, 0, 1, 9102],
    shortDimensions: true, width: dimensions.width, height: dimensions.height,
    tie: [0, 0, 0, -25, dimensions.north, 0], scale: [dimensions.scale, dimensions.scale, 0],
    nodata, nodataNullTerminated: false, samples,
  });
  const bed = raster([-3510, -3510, -3510, -3510], "-3572.0");
  const geoid = raster([63.830875, 63.830875, 63.830875, 63.830875], "62.63285");

  it("installs only the paired ellipsoidal result at actual cell centres", async () => {
    const requests: string[] = [];
    const reader = { fetchBytes: async (url: string): Promise<Uint8Array> => {
      requests.push(url);
      return url.includes("15s_geoid_netcdf") ? geoid : bed;
    } };
    const engine = new WasmTerrainEngine();
    try {
      const source = new NoaaEtopoTerrainSource("etopo", engine, reader, { bounds, width: 16, height: 16 });
      await source.load();
      expect(requests).toHaveLength(2);
      expect(requests.every((url) => url.includes("VERSION=1.0.0&COVERAGE=z"))).toBe(true);
      expect(engine.get_elevation_status(50.075 * Math.PI / 180, -24.975 * Math.PI / 180).elevation_meters)
        .toBeCloseTo(-3510 + Math.fround(63.830875), 5);
      source.unload();
      expect(() => engine.get_elevation_status(50.075 * Math.PI / 180, -24.975 * Math.PI / 180)).toThrowError();
    } finally { engine.free(); }
  });

  it("preserves the prior grid when a geoid cell is missing or its response fails", async () => {
    const engine = new WasmTerrainEngine();
    const valid = { fetchBytes: async (url: string): Promise<Uint8Array> => url.includes("15s_geoid_netcdf") ? geoid : bed };
    const missing = raster([Math.fround(62.63285), 63.83, 63.83, 63.83], "62.63285");
    const invalid = { fetchBytes: async (url: string): Promise<Uint8Array> => url.includes("15s_geoid_netcdf") ? missing : bed };
    try {
      await new NoaaEtopoTerrainSource("etopo", engine, valid, { bounds, width: 16, height: 16 }).load();
      const point = engine.get_elevation_status(50.075 * Math.PI / 180, -24.975 * Math.PI / 180).elevation_meters;
      await expect(new NoaaEtopoTerrainSource("etopo", engine, invalid, { bounds, width: 16, height: 16 }).load())
        .rejects.toThrowError(Wcs1GeoTiffError);
      expect(engine.get_elevation_status(50.075 * Math.PI / 180, -24.975 * Math.PI / 180).elevation_meters).toBe(point);
    } finally { engine.free(); }
  });

  it("uses live-shaped 24×26 pixel-area responses despite requesting 16×16", async () => {
    const shape = { width: 24, height: 26, north: 50.10416666666667, scale: 1 / 240 };
    const bedSamples = Array<number>(24 * 26).fill(-3384);
    const geoidSamples = Array<number>(24 * 26).fill(63.69294);
    bedSamples[13 * 24 + 12] = -3510;
    geoidSamples[13 * 24 + 12] = 63.830875396728516;
    const liveBed = raster(bedSamples, "-3572.0", shape);
    const liveGeoid = raster(geoidSamples, "62.63285", shape);
    const engine = new WasmTerrainEngine();
    try {
      const source = new NoaaEtopoTerrainSource("etopo", engine,
        { fetchBytes: async (url: string): Promise<Uint8Array> => url.includes("15s_geoid_netcdf") ? liveGeoid : liveBed },
        { bounds, width: 16, height: 16 });
      await source.load();
      const lat = 50.10416666666667 - (13.5 / 240);
      const lon = -25 + (12.5 / 240);
      expect(engine.get_elevation_status(lat * Math.PI / 180, lon * Math.PI / 180).elevation_meters)
        .toBeCloseTo(-3446.1691246032715, 5);
      expect(() => engine.get_elevation_status(50.1 * Math.PI / 180, -25 * Math.PI / 180)).toThrowError();
    } finally { engine.free(); }
  });

  it("snapshots the request and rejects colocated but shifted response grids", async () => {
    const mutableBounds = { ...bounds };
    const request = { bounds: mutableBounds, width: 16, height: 16 };
    const urls: string[] = [];
    const reader = { fetchBytes: async (url: string): Promise<Uint8Array> => {
      urls.push(url);
      return url.includes("15s_geoid_netcdf") ? geoid : bed;
    } };
    const engine = new WasmTerrainEngine();
    try {
      const source = new NoaaEtopoTerrainSource("etopo", engine, reader, request);
      mutableBounds.west = -30;
      request.width = 0;
      await source.load();
      expect(urls).toHaveLength(2);
      expect(urls.every((url) => url.includes("BBOX=-25%2C50%2C-24.9%2C50.1&WIDTH=16"))).toBe(true);
      const shifted = raster([-3510, -3510, -3510, -3510], "-3572.0",
        { width: 2, height: 2, north: 50.15, scale: 0.05 });
      const shiftedReader = { fetchBytes: async (url: string): Promise<Uint8Array> =>
        url.includes("15s_geoid_netcdf") ? raster([63.83, 63.83, 63.83, 63.83], "62.63285",
          { width: 2, height: 2, north: 50.15, scale: 0.05 }) : shifted };
      await expect(new NoaaEtopoTerrainSource("etopo", engine, shiftedReader, { bounds, width: 16, height: 16 }).load())
        .rejects.toThrowError(Wcs1GeoTiffError);
    } finally { engine.free(); }
  });
});
