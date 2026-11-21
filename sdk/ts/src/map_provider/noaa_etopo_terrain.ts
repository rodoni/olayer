import type { WasmTerrainEngine } from "olayer-wasm";
import { buildWcs1GetCoverageUrl } from "./ogc";
import type { Crs84LonLatBounds } from "./ogc";
import { decodeWcs1GeoTiff, Wcs1GeoTiffError } from "./wcs1_geotiff";
import type { Wcs1GeoTiffGrid } from "./wcs1_geotiff";
import { throwIfAborted } from "./tile_cache";

const BED_ENDPOINT = "https://www.ngdc.noaa.gov/thredds/wcs/global/ETOPO2022/15s/15s_bed_elev_netcdf/ETOPO_2022_v1_15s_N60W030_bed.nc";
const GEOID_ENDPOINT = "https://www.ngdc.noaa.gov/thredds/wcs/global/ETOPO2022/15s/15s_geoid_netcdf/ETOPO_2022_v1_15s_N60W030_geoid.nc";
const MAX_WCS1_BYTES = 64 * 1024 * 1024;

export interface Wcs1ByteReader {
  /** Implementations must enforce maxBytes while reading, not only after allocation. */
  fetchBytes(url: string, signal: AbortSignal | undefined, maxBytes: number): Promise<Uint8Array>;
}

interface EtopoEllipsoidalGrid {
  /** Node-centre bounds in degrees for the WASM EPSG:4326 boundary. */
  readonly boundsDegrees: Float64Array;
  readonly width: number;
  readonly height: number;
  readonly samples: Float64Array;
}

/** Combines only exactly colocated, complete EGM2008 bed and EGM2008 geoid grids.
 * The caller must separately establish that each grid came from the named NOAA product.
 */
function pairNoaaEtopoGrids(bed: Wcs1GeoTiffGrid, geoid: Wcs1GeoTiffGrid): EtopoEllipsoidalGrid {
  if (bed.width !== geoid.width || bed.height !== geoid.height ||
    !bed.bounds.every((corner, i) => corner === geoid.bounds[i])) {
    throw new Wcs1GeoTiffError("NOAA bed and geoid response grids do not coincide");
  }
  const [west, south, east, north] = bed.bounds;
  if (west < -30 || south < 45 || east > -15 || north > 60 || bed.width < 2 || bed.height < 2 ||
    bed.nodata === null || geoid.nodata === null) {
    throw new Wcs1GeoTiffError("NOAA response is outside product bounds or lacks NoData metadata");
  }
  const heights = new Float64Array(bed.samples.length);
  if (heights.length !== geoid.samples.length || heights.length !== bed.width * bed.height) {
    throw new Wcs1GeoTiffError("NOAA response sample count does not match dimensions");
  }
  for (let i = 0; i < heights.length; i++) {
    const orthometric = bed.samples[i];
    const undulation = geoid.samples[i];
    if (orthometric === undefined || undulation === undefined || !Number.isFinite(orthometric) ||
      !Number.isFinite(undulation) || orthometric === bed.nodata || undulation === geoid.nodata ||
      orthometric === geoid.nodata || undulation === bed.nodata) {
      throw new Wcs1GeoTiffError("NOAA response contains missing or ambiguous samples");
    }
    const ellipsoidal = orthometric + undulation;
    if (!Number.isFinite(ellipsoidal)) throw new Wcs1GeoTiffError("NOAA ellipsoidal height overflowed");
    heights[i] = ellipsoidal;
  }
  const halfWidth = (east - west) / bed.width / 2;
  const halfHeight = (north - south) / bed.height / 2;
  return {
    boundsDegrees: new Float64Array([
      west + halfWidth,
      south + halfHeight,
      east - halfWidth,
      north - halfHeight,
    ]),
    width: bed.width,
    height: bed.height,
    samples: heights,
  };
}

/** Fixed-product NOAA ETOPO2022 `N60W030` WCS 1.0 terrain source.
 * Only complete, matching response grids are installed, never uncorrected bed heights.
 */
export class NoaaEtopoTerrainSource {
  #generation = 0;
  readonly #request: { readonly bounds: Crs84LonLatBounds; readonly width: number; readonly height: number };

  public constructor(
    public readonly id: string,
    private readonly engine: Pick<WasmTerrainEngine, "load_elevation_grid" | "unload_elevation_grid">,
    private readonly reader: Wcs1ByteReader,
    request: { readonly bounds: Crs84LonLatBounds; readonly width: number; readonly height: number },
  ) {
    const { bounds, width, height } = request;
    if (bounds.west < -30 || bounds.east > -15 || bounds.south < 45 || bounds.north > 60) {
      throw new RangeError("NOAA request exceeds N60W030 product footprint");
    }
    buildWcs1GetCoverageUrl({ endpoint: BED_ENDPOINT, coverageId: "z", bounds, width, height });
    this.#request = { bounds: { west: bounds.west, south: bounds.south, east: bounds.east, north: bounds.north }, width, height };
  }

  /** @throws {Wcs1GeoTiffError} If either response is malformed, missing or misregistered. */
  public async load(signal?: AbortSignal): Promise<void> {
    const generation = ++this.#generation;
    const { bounds, width, height } = this.#request;
    const bedUrl = buildWcs1GetCoverageUrl({ endpoint: BED_ENDPOINT, coverageId: "z", bounds, width, height });
    const geoidUrl = buildWcs1GetCoverageUrl({ endpoint: GEOID_ENDPOINT, coverageId: "z", bounds, width, height });
    const bedBytes = await this.reader.fetchBytes(bedUrl, signal, MAX_WCS1_BYTES);
    throwIfAborted(signal);
    if (generation !== this.#generation) return;
    if (bedBytes.byteLength > MAX_WCS1_BYTES) throw new Wcs1GeoTiffError("NOAA bed response exceeds byte limit");
    const geoidBytes = await this.reader.fetchBytes(geoidUrl, signal, MAX_WCS1_BYTES);
    throwIfAborted(signal);
    if (generation !== this.#generation) return;
    if (geoidBytes.byteLength > MAX_WCS1_BYTES) throw new Wcs1GeoTiffError("NOAA geoid response exceeds byte limit");
    const bed = decodeWcs1GeoTiff(bedBytes);
    const geoid = decodeWcs1GeoTiff(geoidBytes);
    const [west, south, east, north] = bed.bounds;
    const dx = (east - west) / bed.width;
    const dy = (north - south) / bed.height;
    const rounding = 16 * Number.EPSILON * 180;
    if (west > bounds.west + rounding || east < bounds.east - rounding ||
      south > bounds.south + rounding || north < bounds.north - rounding ||
      bounds.west - west > dx + rounding || east - bounds.east > dx + rounding ||
      bounds.south - south > dy + rounding || north - bounds.north > dy + rounding) {
      throw new Wcs1GeoTiffError("NOAA response does not cover requested region within one pixel");
    }
    const grid = pairNoaaEtopoGrids(bed, geoid);
    throwIfAborted(signal);
    if (generation !== this.#generation) return;
    this.engine.load_elevation_grid(this.id, 4326, grid.boundsDegrees, grid.width, grid.height, grid.samples);
  }

  public unload(): void {
    ++this.#generation;
    this.engine.unload_elevation_grid(this.id);
  }
}
