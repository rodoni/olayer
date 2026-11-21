/** The intentionally narrow, independent WCS 1.0 classic GeoTIFF response contract. */
export interface Wcs1GeoTiffGrid {
  readonly width: number;
  readonly height: number;
  readonly epsg: 4326;
  /** Actual outer pixel corners, in CRS84 west/south/east/north order. */
  readonly bounds: readonly [number, number, number, number];
  /** The exact Float32 sentinel, widened to number; null only when the tag is absent. */
  readonly nodata: number | null;
  /** Row-major samples widened exactly from Float32; callers own this mutable buffer. */
  readonly samples: Float64Array;
}

/** Invalid, unsupported, or unsafe classic GeoTIFF input. */
export class Wcs1GeoTiffError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "Wcs1GeoTiffError";
  }
}

const MAX_BYTES = 64 * 1024 * 1024;
const MAX_SIDE = 8192;
const MAX_SAMPLES = 8_388_608;
const REQUIRED = [256, 257, 258, 259, 262, 273, 277, 278, 279, 339, 33550, 33922, 34735] as const;
const KNOWN = new Set<number>([254, 274, 284, ...REQUIRED, 34264, 42113]);
const UNSUPPORTED_LAYOUT_TAGS: ReadonlySet<number> = new Set([317, 322, 323, 324, 325]);
const TYPE_SIZES = new Map<number, number>([[2, 1], [3, 2], [4, 4], [12, 8]]);

interface Entry {
  readonly type: number;
  readonly count: number;
  readonly start: number;
}

function fail(reason: string): never {
  throw new Wcs1GeoTiffError(reason);
}

function range(start: number, size: number, length: number): number {
  if (!Number.isSafeInteger(start) || !Number.isSafeInteger(size) || start < 0 || size < 0 || start > length || size > length - start) {
    return fail("TIFF offset or length exceeds response");
  }
  return start + size;
}

/**
 * Decode only classic uncompressed, single-band Float32 PixelIsArea EPSG:4326 GeoTIFF.
 * The response is parsed independently of requested dimensions; no SDK installation occurs.
 *
 * @param input - Complete TIFF response bytes (at most 64 MiB), optionally a Uint8Array view.
 * @returns Validated metadata and a new row-major Float64Array sample grid.
 * @throws {Wcs1GeoTiffError} On malformed, unsupported, nonfinite or over-limit data.
 * @example
 * ```ts
 * const grid = decodeWcs1GeoTiff(responseBytes);
 * const { width, height, bounds, samples } = grid;
 * ```
 */
export function decodeWcs1GeoTiff(input: ArrayBuffer | Uint8Array): Wcs1GeoTiffGrid {
  const bytes = input instanceof Uint8Array ? input : new Uint8Array(input);
  if (bytes.byteLength > MAX_BYTES || bytes.byteLength < 8) fail("Invalid TIFF response length");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const little = bytes[0] === 73 && bytes[1] === 73;
  if (!little && !(bytes[0] === 77 && bytes[1] === 77)) fail("Unsupported TIFF byte order");
  const u16 = (offset: number): number => { range(offset, 2, view.byteLength); return view.getUint16(offset, little); };
  const u32 = (offset: number): number => { range(offset, 4, view.byteLength); return view.getUint32(offset, little); };
  if (u16(2) !== 42) fail("Only classic TIFF is supported");
  const ifd = u32(4);
  const count = u16(ifd);
  const end = range(ifd, 2 + count * 12 + 4, bytes.byteLength);
  if (u32(end - 4) !== 0) fail("Only a single first IFD is supported");
  const reserved: Array<readonly [number, number]> = [[0, 8], [ifd, end]];
  const entries = new Map<number, Entry>();
  for (let i = 0; i < count; i++) {
    const offset = ifd + 2 + i * 12;
    const tag = u16(offset);
    const type = u16(offset + 2);
    const elements = u32(offset + 4);
    if (entries.has(tag)) fail("Duplicate TIFF tag");
    if (UNSUPPORTED_LAYOUT_TAGS.has(tag)) fail("Tiled or predicted TIFF layout is unsupported");
    if (!KNOWN.has(tag)) continue; // Nonessential TIFF metadata may use private tag types.
    if (tag === 34264) fail("ModelTransformation is unsupported");
    const unit = TYPE_SIZES.get(type);
    if (unit === undefined || elements === 0 || elements > Math.floor(MAX_BYTES / unit)) fail("Unsupported TIFF field type or count");
    const validCount = tag === 273 || tag === 279 ? elements <= MAX_SIDE
      : tag === 34735 ? elements <= 24
      : tag === 42113 ? elements <= 128
      : tag === 33550 ? elements === 3
      : tag === 33922 ? elements === 6
      : elements === 1;
    if (!validCount) fail("Unsupported TIFF tag element count");
    const size = elements * unit;
    const start = size <= 4 ? offset + 8 : u32(offset + 8);
    const fieldEnd = range(start, size, bytes.byteLength);
    if (size > 4) reserved.push([start, fieldEnd]);
    entries.set(tag, { type, count: elements, start });
  }
  for (let i = 2; i < reserved.length; i++) {
    const current = reserved[i];
    if (current === undefined) fail("Missing TIFF metadata range");
    if (reserved.slice(0, i).some(([start, finish]) => current[0] < finish && start < current[1])) {
      fail("Overlapping TIFF metadata");
    }
  }
  const entry = (tag: number, type: number): Entry => {
    const found = entries.get(tag);
    if (found?.type !== type) return fail(`Missing or unsupported TIFF tag ${tag}`);
    return found;
  };
  for (const tag of REQUIRED) if (!entries.has(tag)) fail(`Missing TIFF tag ${tag}`);
  const values = (tag: number, type: 3 | 4 | 12): number[] => {
    const field = entry(tag, type);
    const result: number[] = [];
    const stride = TYPE_SIZES.get(type) ?? 0;
    for (let i = 0; i < field.count; i++) {
      const offset = field.start + i * stride;
      result.push(type === 3 ? u16(offset) : type === 4 ? u32(offset) : view.getFloat64(offset, little));
    }
    return result;
  };
  const scalar = (tag: number, type: 3 | 4): number => {
    const result = values(tag, type);
    if (result.length !== 1) return fail(`Invalid scalar TIFF tag ${tag}`);
    return result[0] ?? fail("Missing scalar value");
  };
  const shortOrLong = (tag: number): number => {
    const field = entries.get(tag);
    if (field?.type !== 3 && field?.type !== 4) return fail(`Missing or unsupported TIFF tag ${tag}`);
    return scalar(tag, field.type);
  };
  const shortOrLongValues = (tag: number): number[] => {
    const field = entries.get(tag);
    if (field?.type !== 3 && field?.type !== 4) return fail(`Missing or unsupported TIFF tag ${tag}`);
    return values(tag, field.type);
  };
  const width = shortOrLong(256);
  const height = shortOrLong(257);
  if (width < 1 || height < 1 || width > MAX_SIDE || height > MAX_SIDE || width > Math.floor(MAX_SAMPLES / height)) {
    fail("GeoTIFF dimensions exceed bounded scalar grid");
  }
  if (scalar(258, 3) !== 32 || scalar(259, 3) !== 1 || scalar(262, 3) !== 1 ||
      scalar(277, 3) !== 1 || (entries.has(284) && scalar(284, 3) !== 1) || scalar(339, 3) !== 3) {
    fail("Only uncompressed single-band IEEE Float32 black-is-zero TIFF is supported");
  }
  const subfile = entries.get(254);
  if (subfile !== undefined && shortOrLong(254) !== 2) fail("Unsupported NewSubfileType");
  if (entries.has(274) && shortOrLong(274) !== 1) fail("Rotated or reflected TIFF is unsupported");
  const rows = shortOrLong(278);
  if (rows < 1) fail("Invalid RowsPerStrip");
  const strips = Math.ceil(height / rows);
  const offsets = shortOrLongValues(273);
  const lengths = shortOrLongValues(279);
  if (offsets.length !== strips || lengths.length !== strips) fail("Wrong strip count");
  const keys = values(34735, 3);
  if (keys.length < 4 || keys[0] !== 1 || keys[1] !== 1 || keys[2] !== 0 || keys.length !== 4 + (keys[3] ?? 0) * 4) fail("Invalid GeoKey directory");
  const foundKeys = new Map<number, number>();
  for (let i = 4; i < keys.length; i += 4) {
    const id = keys[i];
    const location = keys[i + 1];
    const amount = keys[i + 2];
    const value = keys[i + 3];
    if (id === undefined || value === undefined || foundKeys.has(id)) fail("Duplicate or invalid GeoKey");
    if (location !== 0 || amount !== 1) fail("Unsupported external or multi-value GeoKey");
    foundKeys.set(id, value);
  }
  if (foundKeys.get(1024) !== 2 || foundKeys.get(1025) !== 1 || foundKeys.get(2048) !== 4326 ||
      (foundKeys.has(2051) && foundKeys.get(2051) !== 8901) ||
      (foundKeys.has(2054) && foundKeys.get(2054) !== 9102) ||
      foundKeys.size !== 3 + Number(foundKeys.has(2051)) + Number(foundKeys.has(2054))) {
    fail("Only geographic EPSG:4326 PixelIsArea is supported");
  }
  const scale = values(33550, 12);
  const tie = values(33922, 12);
  if (scale.length !== 3 || tie.length !== 6 || ![...scale, ...tie].every(Number.isFinite) ||
      (scale[0] ?? 0) <= 0 || (scale[1] ?? 0) <= 0 || scale[2] !== 0 || tie[2] !== 0 || tie[5] !== 0) fail("Invalid pixel scale or tiepoint");
  const west = (tie[3] ?? 0) - (tie[0] ?? 0) * (scale[0] ?? 0);
  const north = (tie[4] ?? 0) + (tie[1] ?? 0) * (scale[1] ?? 0);
  const east = west + width * (scale[0] ?? 0);
  const south = north - height * (scale[1] ?? 0);
  if (![west, south, east, north].every(Number.isFinite) || west < -180 || east > 180 || south < -90 || north > 90 || west >= east || south >= north) {
    fail("Invalid geographic corner bounds");
  }
  let nodata: number | null = null;
  if (entries.has(42113)) {
    const field = entry(42113, 2);
    if (field.count > 128) fail("Invalid GDAL_NODATA ASCII");
    const tagBytes = bytes.subarray(field.start, field.start + field.count);
    const terminated = tagBytes[tagBytes.length - 1] === 0;
    const textBytes = terminated ? tagBytes.subarray(0, -1) : tagBytes;
    if (textBytes.includes(0)) fail("Invalid GDAL_NODATA ASCII");
    const text = new TextDecoder("ascii").decode(textBytes);
    if (!/^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/.test(text)) fail("Invalid GDAL_NODATA numeric text");
    const parsed = Math.fround(Number(text));
    if (!Number.isFinite(parsed)) fail("GDAL_NODATA must fit Float32");
    nodata = parsed;
  }
  const stripsToDecode: Array<{ readonly offset: number; readonly count: number; readonly rowStart: number }> = [];
  const used = [...reserved];
  for (let i = 0; i < strips; i++) {
    const offset = offsets[i] ?? fail("Missing strip offset");
    const length = lengths[i] ?? fail("Missing strip length");
    const rowStart = i * rows;
    const sampleCount = Math.min(rows, height - rowStart) * width;
    if (length !== sampleCount * 4) fail("Strip does not contain exactly its declared rows");
    const stripEnd = range(offset, length, bytes.byteLength);
    used.push([offset, stripEnd]);
    stripsToDecode.push({ offset, count: sampleCount, rowStart });
  }
  used.sort(([left], [right]) => left - right);
  for (let i = 1; i < used.length; i++) {
    const previous = used[i - 1];
    const current = used[i];
    if (previous === undefined || current === undefined || current[0] < previous[1]) {
      fail("Strip overlaps TIFF metadata or another strip");
    }
  }
  const samples = new Float64Array(width * height);
  for (const { offset, count, rowStart } of stripsToDecode) {
    for (let j = 0; j < count; j++) {
      const value = view.getFloat32(offset + j * 4, little);
      if (!Number.isFinite(value)) fail("Nonfinite Float32 sample");
      // Comparison is against the value actually read from the Float32 sample,
      // not the original decimal ASCII, which may have a different binary value.
      samples[rowStart * width + j] = nodata !== null && value === nodata ? nodata : value;
    }
  }
  return { width, height, epsg: 4326, bounds: [west, south, east, north], nodata, samples };
}
