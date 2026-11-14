import { afterEach, describe, expect, it, vi } from "vitest";
import { OgcHttpClient, OgcHttpError } from "./ogc_client";
import { WcsRasterSource, WfsVectorSource, WmsMapSource } from "./ogc_sources";

afterEach(() => vi.unstubAllGlobals());

describe("OGC sources", () => {
  it("loads WFS features through the shared request builder", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ type: "FeatureCollection", features: [] }))));
    const source = new WfsVectorSource(new OgcHttpClient({ maxRetries: 0 }), {
      endpoint: "https://example.test/wfs",
      typeName: "roads",
      crs: "EPSG:4326",
    });
    expect((await source.load()).features).toHaveLength(0);
    vi.unstubAllGlobals();
  });

  it("loads WCS JSON coverage through the shared request builder", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ width: 1, height: 1, samples: [42] }))));
    const source = new WcsRasterSource(new OgcHttpClient({ maxRetries: 0 }), {
      endpoint: "https://example.test/wcs",
      coverageId: "elevation",
      crs: "EPSG:4326",
      bounds: [0, 0, 1, 1],
      width: 1,
      height: 1,
    });
    expect((await source.loadJson()).samples).toEqual([42]);
    vi.unstubAllGlobals();
  });

  it("fetches crossing WMS patches, composes one bounded atlas and records pixel U ranges", async () => {
    let requestedWidth = 0;
    const closedWidths: number[] = [];
    const drawCalls: Array<readonly [number, number, number, number]> = [];
    class FakeOffscreenCanvas {
      static last: FakeOffscreenCanvas | null = null;
      public readonly context = { drawImage: (bitmap: ImageBitmap, x: number, _y: number, width: number, height: number) => {
        drawCalls.push([bitmap.width, x, width, height]);
      } };
      public constructor(public readonly width: number, public readonly height: number) { FakeOffscreenCanvas.last = this; }
      public getContext(): typeof this.context { return this.context; }
    }
    const bitmap = (width: number, height: number): ImageBitmap => ({
      width, height, colorSpace: "srgb", premultiplyAlpha: "default", flipY: false,
      close: () => closedWidths.push(width),
    });
    vi.stubGlobal("OffscreenCanvas", FakeOffscreenCanvas);
    vi.stubGlobal("fetch", vi.fn(async (input: string | URL | Request) => {
      const url = new URL(typeof input === "string" ? input : input instanceof URL ? input.href : input.url);
      requestedWidth = Number(url.searchParams.get("WIDTH"));
      return new Response(new Uint8Array([1, 2, 3]));
    }));
    vi.stubGlobal("createImageBitmap", vi.fn(async (source: unknown) => source instanceof FakeOffscreenCanvas
      ? bitmap(source.width, source.height)
      : bitmap(requestedWidth, 2)));
    const source = new WmsMapSource(new OgcHttpClient({ maxRetries: 0 }), {
      endpoint: "https://example.test/wms", layers: "coast", crs: "EPSG:4326",
      wrappedExtent: { westDegrees: 170, southDegrees: -10, eastDegrees: -170, northDegrees: 10 },
      width: 4, height: 2,
    });
    const result = await source.load();
    expect("wrappedExtent" in result).toBe(true);
    if (!("wrappedExtent" in result)) throw new Error("Expected wrapped WMS atlas response");
    expect(result.bitmap.width).toBe(4);
    expect(result.bitmap.height).toBe(2);
    expect(result.patchURanges).toEqual([[0, 0.5], [0.5, 1]]);
    expect(drawCalls).toEqual([[2, 0, 2, 2], [2, 2, 2, 2]]);
    expect(closedWidths).toEqual([2, 2]);
    result.bitmap.close();
  });

  it("closes earlier WMS patch bitmaps when a later wrapped request fails", async () => {
    let requestCount = 0;
    const closedWidths: number[] = [];
    const bitmap = (width: number, height: number): ImageBitmap => ({
      width, height, colorSpace: "srgb", premultiplyAlpha: "default", flipY: false,
      close: () => closedWidths.push(width),
    });
    vi.stubGlobal("OffscreenCanvas", class {
      public constructor(public readonly width: number, public readonly height: number) {}
      public getContext(): null { return null; }
    });
    vi.stubGlobal("fetch", vi.fn(async () => {
      requestCount += 1;
      return requestCount === 1 ? new Response(new Uint8Array([1])) : new Response("failed", { status: 503 });
    }));
    vi.stubGlobal("createImageBitmap", vi.fn(async () => bitmap(2, 2)));
    const source = new WmsMapSource(new OgcHttpClient({ maxRetries: 0 }), {
      endpoint: "https://example.test/wms", layers: "coast", crs: "EPSG:4326",
      wrappedExtent: { westDegrees: 170, southDegrees: -10, eastDegrees: -170, northDegrees: 10 },
      width: 4, height: 2,
    });
    await expect(source.load()).rejects.toBeInstanceOf(OgcHttpError);
    expect(requestCount).toBe(2);
    expect(closedWidths).toEqual([2]);
  });
  it("rejects conflicting WFS CRS and malformed property arrays", async () => {
    const source = new WfsVectorSource(new OgcHttpClient({ maxRetries: 0 }), {
      endpoint: "https://example.test/wfs", typeName: "roads", crs: "EPSG:4326",
    });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ type: "FeatureCollection", crs: { type: "name", properties: { name: "EPSG:3857" } }, features: [] }))));
    await expect(source.load()).rejects.toThrow("CRS");
    for (const name of ["EPSG:4326", "urn:ogc:def:crs:EPSG::4326", "http://www.opengis.net/def/crs/EPSG/0/4326"]) {
      vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ type: "FeatureCollection", crs: { type: "name", properties: { name } }, features: [] }))));
      expect((await source.load()).crs).toBe("EPSG:4326");
    }
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ type: "FeatureCollection", features: [{ type: "Feature", geometry: null, properties: [] }] }))));
    await expect(source.load()).rejects.toThrow("properties");
    vi.unstubAllGlobals();
  });

});
