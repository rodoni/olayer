import { describe, expect, it } from "vitest";
import { buildWcs1GetCoverageUrl } from "../index";
import { buildWcsGetCoverageUrl, buildWfsGetFeatureUrl, buildWmsGetMapUrl } from "./ogc";

describe("OGC request builders", () => {
  it("builds an escaped WMS request", () => {
    const url = buildWmsGetMapUrl({ endpoint: "https://example.test/ows", layers: "roads & water", crs: "EPSG:4326", bounds: [1, 2, 3, 4], width: 256, height: 128 });
    expect(url).toContain("SERVICE=WMS&REQUEST=GetMap");
    expect(url).toContain("LAYERS=roads%20%26%20water");
  });

  it("serializes EPSG:4326 WMS 1.3 axis order without mutating canonical bounds", () => {
    const bounds = [10, 20, 30, 40] as const;
    const url = buildWmsGetMapUrl({ endpoint: "https://example.test/ows", layers: "roads", crs: "epsg:4326", bounds, width: 1, height: 1 });
    expect(url).toContain("BBOX=20%2C10%2C40%2C30");
    expect(bounds).toEqual([10, 20, 30, 40]);
  });

  it("builds WFS and WCS requests with repeated parameters", () => {
    const wfs = buildWfsGetFeatureUrl({ endpoint: "https://example.test/wfs", typeName: "roads", crs: "EPSG:3857", bbox: [0, 1, 2, 3], count: 10 });
    const wcs = buildWcsGetCoverageUrl({ endpoint: "https://example.test/wcs", coverageId: "elevation", crs: "EPSG:4326", bounds: [0, 1, 2, 3], width: 64, height: 32 });
    expect(wfs).toContain("BBOX=0%2C1%2C2%2C3%2CEPSG%3A3857&COUNT=10");
    expect(wcs).toContain("SUBSET=x%280%2C2%29&SUBSET=y%281%2C3%29");
  });

  it("builds opt-in WCS 1.0 CRS84 longitude/latitude requests without changing WCS 2", () => {
    const options = {
      endpoint: "https://example.test/wcs?token=1#view",
      coverageId: "z",
      bounds: { west: -25, south: 50, east: -24.9, north: 50.1 },
      width: 16,
      height: 16,
    };
    expect(buildWcs1GetCoverageUrl(options)).toBe(
      "https://example.test/wcs?token=1&SERVICE=WCS&REQUEST=GetCoverage&VERSION=1.0.0&COVERAGE=z&CRS=OGC%3ACRS84&BBOX=-25%2C50%2C-24.9%2C50.1&WIDTH=16&HEIGHT=16&FORMAT=GeoTIFF_Float#view",
    );
    expect(buildWcsGetCoverageUrl({ ...options, bounds: [-25, 50, -24.9, 50.1], crs: "EPSG:4326" })).toContain("VERSION=2.0.1&COVERAGEID=z");
  });

  it("rejects ambiguous WCS 1 endpoints and unbounded CRS84 requests", () => {
    const valid = { endpoint: "https://example.test/wcs", coverageId: "z", bounds: { west: -25, south: 50, east: -24.9, north: 50.1 }, width: 16, height: 16 };
    for (const query of ["VERSION=2.0.1", "ser%76ice=WCS", "SUBSET=x(0,1)", "RESPONSE_CRS=EPSG:3857", "RESX=2", "RESY=2", "token=1;VERSION=2.0.1"]) {
      expect(() => buildWcs1GetCoverageUrl({ ...valid, endpoint: `${valid.endpoint}?${query}` })).toThrowError(TypeError);
    }
    for (const bounds of [
      { west: -25, south: 50, east: 181, north: 51 },
      { west: -25, south: 50, east: -24, north: 91 },
      { west: -25, south: 50, east: Number.NaN, north: 51 },
    ]) {
      expect(() => buildWcs1GetCoverageUrl({ ...valid, bounds })).toThrowError(RangeError);
    }
    for (const [width, height] of [[0, 16], [8193, 1], [8192, 8192]]) {
      expect(() => buildWcs1GetCoverageUrl({ ...valid, width, height })).toThrowError(RangeError);
    }
    expect(buildWcs1GetCoverageUrl({ ...valid, width: 8192, height: 1024 })).toContain("WIDTH=8192&HEIGHT=1024");
  });

  it("makes WFS BBOX axis order explicit for EPSG:4326", () => {
    const bounds = [-48, -24, -46.5, -23] as const;
    const xyUrl = buildWfsGetFeatureUrl({
      endpoint: "https://example.test/wfs",
      typeName: "stations",
      crs: "EPSG:4326",
      bbox: bounds,
    });
    const explicitXyUrl = buildWfsGetFeatureUrl({
      endpoint: "https://example.test/wfs",
      typeName: "stations",
      crs: "EPSG:4326",
      bbox: bounds,
      bboxAxisOrder: "xy",
    });
    const crsAxisUrl = buildWfsGetFeatureUrl({
      endpoint: "https://example.test/wfs",
      typeName: "stations",
      crs: "EPSG:4326",
      bbox: bounds,
      bboxAxisOrder: "crs",
    });

    expect(xyUrl).toContain("BBOX=-48%2C-24%2C-46.5%2C-23%2CEPSG%3A4326");
    expect(explicitXyUrl).toContain("BBOX=-48%2C-24%2C-46.5%2C-23%2CEPSG%3A4326");
    expect(crsAxisUrl).toContain("BBOX=-24%2C-48%2C-23%2C-46.5%2CEPSG%3A4326");
    for (const crs of [
      "urn:ogc:def:crs:EPSG::4326",
      "urn:x-ogc:def:crs:EPSG:4326",
      "http://www.opengis.net/def/crs/EPSG/0/4326",
      "http://www.opengis.net/gml/srs/epsg.xml#4326",
    ]) {
      const aliasUrl = buildWfsGetFeatureUrl({
        endpoint: "https://example.test/wfs",
        typeName: "stations",
        crs,
        bbox: bounds,
        bboxAxisOrder: "crs",
      });
      expect(aliasUrl).toContain("BBOX=-24%2C-48%2C-23%2C-46.5%2C");
    }
    expect(bounds).toEqual([-48, -24, -46.5, -23]);
  });

  it("rejects invalid dimensions and bounds", () => {
    expect(() => buildWmsGetMapUrl({ endpoint: "https://example.test", layers: "roads", crs: "EPSG:4326", bounds: [2, 1, 0, 3], width: 1, height: 1 })).toThrowError(RangeError);
    expect(() => buildWcsGetCoverageUrl({ endpoint: "https://example.test", coverageId: "elevation", crs: "EPSG:4326", bounds: [0, 1, 2, 3], width: 0, height: 1 })).toThrowError(RangeError);
  });

  it("appends canonical query before fragments and escapes RFC3986 punctuation", () => {
    const url = buildWfsGetFeatureUrl({ endpoint: "https://example.test/wfs?tenant=one#map", typeName: "roads!'()*", crs: "EPSG:4326" });
    expect(url).toContain("?tenant=one&SERVICE=WFS");
    expect(url).toContain("TYPENAMES=roads%21%27%28%29%2A");
    expect(url.endsWith("#map")).toBe(true);
  });

  it("rejects dimensions exceeding the canonical Rust u32 contract", () => {
    expect(() => buildWcsGetCoverageUrl({ endpoint: "https://example.test", coverageId: "elevation", crs: "EPSG:4326", bounds: [0, 1, 2, 3], width: 2 ** 32, height: 1 })).toThrowError(RangeError);
  });
});
