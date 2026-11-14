import { buildWcsGetCoverageUrl, buildWfsGetFeatureUrl, buildWmsGetMapUrl } from "./ogc";
import type { OgcBounds, WcsCoverageRequestOptions, WfsFeatureRequestOptions, WmsMapRequestOptions } from "./ogc";
import { splitWmsAntimeridianExtent } from "../layers/wms_mesh";
import type { WrappedGeographicExtent } from "../layers/wms_mesh";
import { OgcHttpClient } from "./ogc_client";
import type { WcsJsonCoverage, WfsFeatureCollection } from "./ogc_client";
import { throwIfAborted } from "./tile_cache";

export type WmsMapImage =
  | {
      readonly bitmap: ImageBitmap;
      readonly crs: string;
      readonly bounds: OgcBounds;
      readonly wrappedExtent?: never;
      readonly patchURanges?: never;
    }
  | {
      readonly bitmap: ImageBitmap;
      readonly crs: "EPSG:4326";
      readonly bounds?: never;
      readonly wrappedExtent: WrappedGeographicExtent;
      readonly patchURanges: readonly (readonly [number, number])[];
    };

export interface WmsWrappedMapRequestOptions {
  readonly endpoint: string;
  readonly layers: string;
  readonly crs: "EPSG:4326";
  readonly wrappedExtent: WrappedGeographicExtent;
  readonly width: number;
  readonly height: number;
  readonly styles?: string;
  readonly format?: string;
  readonly transparent?: boolean;
}

type WmsSourceOptions = WmsMapRequestOptions | WmsWrappedMapRequestOptions;

/** A bounded WMS image, independent of the display dimension. */
export class WmsMapSource {
  readonly #client: OgcHttpClient;
  readonly #options: WmsSourceOptions;

  public constructor(client: OgcHttpClient, options: WmsSourceOptions) {
    if ("wrappedExtent" in options) {
      if (options.crs !== "EPSG:4326") throw new RangeError("Wrapped WMS requests only support EPSG:4326");
      const patches = splitWmsAntimeridianExtent(options.wrappedExtent);
      if (!Number.isInteger(options.width) || !Number.isInteger(options.height)
        || options.width < 1 || options.height < 1 || options.width > 8_192 || options.height > 8_192
        || options.width * options.height > 16_777_216
        || (patches.length === 2 && options.width < 2)) {
        throw new RangeError("Wrapped WMS atlas dimensions exceed the image budget");
      }
      for (const patch of patches) {
        buildWmsGetMapUrl({
          endpoint: options.endpoint,
          layers: options.layers,
          crs: options.crs,
          bounds: patch.bounds,
          width: Math.max(1, Math.round(options.width * (patch.uRange[1] - patch.uRange[0]))),
          height: options.height,
          ...(options.styles === undefined ? {} : { styles: options.styles }),
          ...(options.format === undefined ? {} : { format: options.format }),
          ...(options.transparent === undefined ? {} : { transparent: options.transparent }),
        });
      }
    } else {
      buildWmsGetMapUrl(options);
    }
    this.#client = client;
    this.#options = "wrappedExtent" in options
      ? { ...options, wrappedExtent: { ...options.wrappedExtent } }
      : { ...options, bounds: [...options.bounds] };
  }

  public async load(signal?: AbortSignal): Promise<WmsMapImage> {
    if ("wrappedExtent" in this.#options) return this.#loadWrapped(this.#options, signal);
    const bitmap = await this.#client.fetchImageBitmap(
      buildWmsGetMapUrl(this.#options), this.#options.format ?? "image/png", signal,
    );
    try {
      throwIfAborted(signal);
      if (bitmap.width !== this.#options.width || bitmap.height !== this.#options.height) {
        throw new RangeError("WMS image dimensions do not match the request");
      }
      return { bitmap, crs: this.#options.crs, bounds: [...this.#options.bounds] };
    } catch (error: unknown) {
      bitmap.close();
      throw error;
    }
  }

  async #loadWrapped(options: WmsWrappedMapRequestOptions, signal?: AbortSignal): Promise<WmsMapImage> {
    const patches = splitWmsAntimeridianExtent(options.wrappedExtent);
    const widths = patches.length === 1
      ? [options.width]
      : [Math.max(1, Math.min(options.width - 1, Math.round(options.width * patches[0]!.uRange[1]))), 0];
    if (patches.length === 2) widths[1] = options.width - widths[0]!;
    const bitmaps: ImageBitmap[] = [];
    let atlas: ImageBitmap | null = null;
    try {
      for (const [index, patch] of patches.entries()) {
        throwIfAborted(signal);
        const patchWidth = widths[index];
        if (patchWidth === undefined) throw new Error("Wrapped WMS patch width allocation failed");
        const url = buildWmsGetMapUrl({
          endpoint: options.endpoint,
          layers: options.layers,
          crs: options.crs,
          bounds: patch.bounds,
          width: patchWidth,
          height: options.height,
          ...(options.styles === undefined ? {} : { styles: options.styles }),
          ...(options.format === undefined ? {} : { format: options.format }),
          ...(options.transparent === undefined ? {} : { transparent: options.transparent }),
        });
        const bitmap = await this.#client.fetchImageBitmap(url, options.format ?? "image/png", signal);
        bitmaps.push(bitmap);
        if (bitmap.width !== patchWidth || bitmap.height !== options.height) {
          throw new RangeError("Wrapped WMS patch dimensions do not match the request");
        }
      }
      throwIfAborted(signal);
      let canvas: OffscreenCanvas | HTMLCanvasElement;
      if (typeof OffscreenCanvas !== "undefined") {
        canvas = new OffscreenCanvas(options.width, options.height);
      } else if (typeof document !== "undefined") {
        canvas = document.createElement("canvas");
        canvas.width = options.width;
        canvas.height = options.height;
      } else {
        throw new Error("Wrapped WMS atlas composition requires OffscreenCanvas or a browser document");
      }
      const context = canvas.getContext("2d");
      if (!context) throw new Error("Could not allocate wrapped WMS atlas canvas");
      let offset = 0;
      for (const [index, bitmap] of bitmaps.entries()) {
        const patchWidth = widths[index];
        if (patchWidth === undefined) throw new Error("Wrapped WMS atlas width allocation failed");
        context.drawImage(bitmap, offset, 0, patchWidth, options.height);
        offset += patchWidth;
      }
      if (offset !== options.width) throw new Error("Wrapped WMS atlas does not cover its requested width");
      atlas = await createImageBitmap(canvas);
      if (atlas.width !== options.width || atlas.height !== options.height) {
        throw new RangeError("Composed WMS atlas dimensions differ from the requested image");
      }
      throwIfAborted(signal);
      const patchURanges: Array<readonly [number, number]> = [];
      offset = 0;
      for (const patchWidth of widths) {
        patchURanges.push([offset / options.width, (offset + patchWidth!) / options.width]);
        offset += patchWidth!;
      }
      const result: WmsMapImage = {
        bitmap: atlas,
        crs: "EPSG:4326",
        wrappedExtent: { ...options.wrappedExtent },
        patchURanges,
      };
      atlas = null;
      return result;
    } catch (error: unknown) {
      atlas?.close();
      throw error;
    } finally {
      for (const bitmap of bitmaps) bitmap.close();
    }
  }
}

export class WfsVectorSource {
  readonly #client: OgcHttpClient;
  readonly #options: WfsFeatureRequestOptions;

  public constructor(client: OgcHttpClient, options: WfsFeatureRequestOptions) {
    buildWfsGetFeatureUrl(options);
    this.#client = client;
    this.#options = { ...options, ...(options.bbox ? { bbox: [...options.bbox] as OgcBounds } : {}) };
  }

  public get crs(): string { return this.#options.crs; }

  public async load(signal?: AbortSignal): Promise<WfsFeatureCollection> {
    const collection = await this.#client.fetchWfs(buildWfsGetFeatureUrl(this.#options), signal);
    throwIfAborted(signal);
    if (collection.crs !== undefined && collection.crs !== this.crs) {
      throw new RangeError("WFS response CRS conflicts with request");
    }
    return collection;
  }
}

export class WcsRasterSource {
  readonly #client: OgcHttpClient;
  readonly #options: WcsCoverageRequestOptions;

  public constructor(client: OgcHttpClient, options: WcsCoverageRequestOptions) {
    buildWcsGetCoverageUrl(options);
    this.#client = client;
    this.#options = { ...options, bounds: [...options.bounds] };
  }

  public get crs(): string { return this.#options.crs; }
  public get bounds(): OgcBounds { return [...this.#options.bounds]; }

  public async loadJson(signal?: AbortSignal): Promise<WcsJsonCoverage> {
    const coverage = await this.#client.fetchWcsJson(buildWcsGetCoverageUrl({
      ...this.#options, format: "application/json",
    }), signal);
    throwIfAborted(signal);
    if (coverage.width !== this.#options.width || coverage.height !== this.#options.height) {
      throw new RangeError("WCS dimensions differ from request");
    }
    return coverage;
  }

  public loadImageBitmap(signal?: AbortSignal): Promise<ImageBitmap> {
    return this.#client.fetchImageBitmap(
      buildWcsGetCoverageUrl(this.#options),
      this.#options.format ?? "image/tiff",
      signal,
    );
  }
}
