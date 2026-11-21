export type OgcBounds = readonly [minX: number, minY: number, maxX: number, maxY: number];
/** BBOX wire-order choice; `crs` reorders only recognized EPSG:4326 identifiers. */
export type WfsBboxAxisOrder = "xy" | "crs";

export interface WmsMapRequestOptions {
  readonly endpoint: string;
  readonly layers: string;
  readonly crs: string;
  /** [west, south, east, north] in CRS units; EPSG:4326 uses degrees. */
  readonly bounds: OgcBounds;
  readonly width: number;
  readonly height: number;
  readonly styles?: string;
  readonly format?: string;
  readonly transparent?: boolean;
}

export interface WfsFeatureRequestOptions {
  readonly endpoint: string;
  readonly typeName: string;
  readonly crs: string;
  /** Optional bounds in `[minX, minY, maxX, maxY]` tuple order. */
  readonly bbox?: OgcBounds;
  /** Defaults to xy; `crs` writes EPSG:4326 in latitude/longitude order. */
  readonly bboxAxisOrder?: WfsBboxAxisOrder;
  readonly outputFormat?: string;
  readonly count?: number;
}

export interface WcsCoverageRequestOptions {
  readonly endpoint: string;
  readonly coverageId: string;
  readonly crs: string;
  readonly bounds: OgcBounds;
  readonly width: number;
  readonly height: number;
  readonly format?: string;
}

/** Explicit CRS84 degrees; names specify longitude/latitude rather than EPSG:4326 axis order. */
export interface Crs84LonLatBounds {
  readonly west: number;
  readonly south: number;
  readonly east: number;
  readonly north: number;
}

export interface Wcs1CoverageRequestOptions {
  readonly endpoint: string;
  readonly coverageId: string;
  readonly bounds: Crs84LonLatBounds;
  readonly width: number;
  readonly height: number;
}

const WCS1_RESERVED_KEYS: ReadonlySet<string> = new Set([
  "service", "request", "version", "coverage", "coverageid", "crs", "response_crs",
  "subsettingcrs", "subset", "size", "bbox", "width", "height", "resx", "resy",
  "format", "interpolation",
]);

function encode(value: string): string {
  return encodeURIComponent(value).replace(/[!'()*]/g, (character) => `%${character.charCodeAt(0).toString(16).toUpperCase()}`);
}

function validateEndpoint(endpoint: string): void {
  if (endpoint.length === 0) throw new TypeError("OGC endpoint is required");
}

function validateBounds(bounds: OgcBounds): void {
  if (!bounds.every(Number.isFinite) || bounds[0] >= bounds[2] || bounds[1] >= bounds[3]) {
    throw new RangeError("OGC bounds must be finite and ordered");
  }
}

function validateDimensions(width: number, height: number): void {
  if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0 || width > 0xffff_ffff || height > 0xffff_ffff) {
    throw new RangeError("OGC dimensions must be positive u32 integers");
  }
}

function queryUrl(endpoint: string, entries: ReadonlyArray<readonly [string, string]>): string {
  validateEndpoint(endpoint);
  const query = entries.map(([key, value]) => `${key}=${encode(value)}`).join("&");
  const fragmentIndex = endpoint.indexOf("#");
  const base = fragmentIndex < 0 ? endpoint : endpoint.slice(0, fragmentIndex);
  const fragment = fragmentIndex < 0 ? "" : endpoint.slice(fragmentIndex);
  const separator = base.includes("?") ? (base.endsWith("?") || base.endsWith("&") ? "" : "&") : "?";
  return `${base}${separator}${query}${fragment}`;
}

/** Builds a deterministic WMS 1.3.0 GetMap URL. */
export function buildWmsGetMapUrl(options: WmsMapRequestOptions): string {
  validateBounds(options.bounds);
  validateDimensions(options.width, options.height);
  if (options.layers.length === 0 || options.crs.length === 0) throw new TypeError("WMS layers and CRS are required");
  const bbox = options.crs.toUpperCase() === "EPSG:4326"
    ? [options.bounds[1], options.bounds[0], options.bounds[3], options.bounds[2]]
    : options.bounds;
  return queryUrl(options.endpoint, [
    ["SERVICE", "WMS"],
    ["REQUEST", "GetMap"],
    ["VERSION", "1.3.0"],
    ["LAYERS", options.layers],
    ["STYLES", options.styles ?? ""],
    ["CRS", options.crs],
    ["BBOX", bbox.join(",")],
    ["WIDTH", String(options.width)],
    ["HEIGHT", String(options.height)],
    ["FORMAT", options.format ?? "image/png"],
    ["TRANSPARENT", String(options.transparent ?? true)],
  ]);
}

const EPSG_4326_CRS_IDENTIFIERS: ReadonlySet<string> = new Set([
  "EPSG:4326",
  "URN:OGC:DEF:CRS:EPSG::4326",
  "URN:X-OGC:DEF:CRS:EPSG:4326",
  "HTTP://WWW.OPENGIS.NET/DEF/CRS/EPSG/0/4326",
  "HTTP://WWW.OPENGIS.NET/GML/SRS/EPSG.XML#4326",
]);

function isEpsg4326(crs: string): boolean {
  return EPSG_4326_CRS_IDENTIFIERS.has(crs.trim().toUpperCase());
}

/** Builds a deterministic WFS 2.0.0 GetFeature URL. */
export function buildWfsGetFeatureUrl(options: WfsFeatureRequestOptions): string {
  if (options.typeName.length === 0 || options.crs.length === 0) throw new TypeError("WFS type name and CRS are required");
  if (options.bbox) validateBounds(options.bbox);
  if (options.count !== undefined && (!Number.isInteger(options.count) || options.count <= 0)) throw new RangeError("WFS count must be a positive integer");
  const entries: Array<readonly [string, string]> = [
    ["SERVICE", "WFS"],
    ["REQUEST", "GetFeature"],
    ["VERSION", "2.0.0"],
    ["TYPENAMES", options.typeName],
    ["SRSNAME", options.crs],
    ["OUTPUTFORMAT", options.outputFormat ?? "application/geo+json"],
  ];
  if (options.bbox) {
    const bbox = options.bboxAxisOrder === "crs" && isEpsg4326(options.crs)
      ? [options.bbox[1], options.bbox[0], options.bbox[3], options.bbox[2]]
      : options.bbox;
    entries.push(["BBOX", [...bbox, options.crs].join(",")]);
  }
  if (options.count !== undefined) entries.push(["COUNT", String(options.count)]);
  return queryUrl(options.endpoint, entries);
}

/** Builds a deterministic WCS 2.0.1 GetCoverage URL. */
export function buildWcsGetCoverageUrl(options: WcsCoverageRequestOptions): string {
  validateBounds(options.bounds);
  validateDimensions(options.width, options.height);
  if (options.coverageId.length === 0 || options.crs.length === 0) throw new TypeError("WCS coverage ID and CRS are required");
  return queryUrl(options.endpoint, [
    ["SERVICE", "WCS"],
    ["REQUEST", "GetCoverage"],
    ["VERSION", "2.0.1"],
    ["COVERAGEID", options.coverageId],
    ["SUBSET", `x(${options.bounds[0]},${options.bounds[2]})`],
    ["SUBSET", `y(${options.bounds[1]},${options.bounds[3]})`],
    ["SUBSETTINGCRS", options.crs],
    ["FORMAT", options.format ?? "image/tiff"],
    ["SIZE", `x(${options.width})`],
    ["SIZE", `y(${options.height})`],
  ]);
}

/** Constructs an opt-in WCS 1.0 `GeoTIFF_Float` URL; does not decode its response.
 * Returned grid dimensions, footprint, NoData, and vertical datum require independent validation.
 *
 * @param options - CRS84 west/south/east/north bounds and bounded requested grid size.
 * @returns Encoded WCS 1.0 GetCoverage URL.
 * @throws {TypeError} If endpoint, coverage ID or endpoint query is ambiguous.
 * @throws {RangeError} If bounds or requested dimensions are invalid.
 * @example
 * ```ts
 * buildWcs1GetCoverageUrl({ endpoint: "https://example.test/wcs", coverageId: "z",
 *   bounds: { west: -25, south: 50, east: -24.9, north: 50.1 }, width: 16, height: 16 });
 * ```
 */
export function buildWcs1GetCoverageUrl(options: Wcs1CoverageRequestOptions): string {
  validateEndpoint(options.endpoint);
  if (options.coverageId.trim().length === 0) throw new TypeError("WCS coverage ID is required");
  const { west, south, east, north } = options.bounds;
  if (![west, south, east, north].every(Number.isFinite)
    || west < -180 || east > 180 || south < -90 || north > 90
    || west >= east || south >= north) {
    throw new RangeError("WCS1 bounds must be ordered CRS84 longitude/latitude degrees");
  }
  const { width, height } = options;
  if (!Number.isInteger(width) || !Number.isInteger(height)
    || width <= 0 || height <= 0 || width > 8192 || height > 8192 || width * height > 8_388_608) {
    throw new RangeError("WCS1 requested grid exceeds bounded dimensions");
  }
  const base = options.endpoint.split("#", 1)[0] ?? "";
  const questionIndex = base.indexOf("?");
  const query = questionIndex < 0 ? "" : base.slice(questionIndex + 1);
  if (query.includes(";") || query.split("&").some((entry) => {
    const key = entry.split("=", 1)[0] ?? "";
    return key.includes("%") || WCS1_RESERVED_KEYS.has(key.toLowerCase());
  })) {
    throw new TypeError("WCS1 endpoint contains conflicting or ambiguous query keys");
  }
  return queryUrl(options.endpoint, [
    ["SERVICE", "WCS"], ["REQUEST", "GetCoverage"], ["VERSION", "1.0.0"],
    ["COVERAGE", options.coverageId], ["CRS", "OGC:CRS84"],
    ["BBOX", [west, south, east, north].join(",")],
    ["WIDTH", String(width)], ["HEIGHT", String(height)], ["FORMAT", "GeoTIFF_Float"],
  ]);
}
