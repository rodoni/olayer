import init from "olayer-wasm";
export default init;

// Export WASM Bindings for easy access
export {
  WasmTerrainEngine,
  WasmInterpolationEngine,
  WasmProjection,
  WasmCameraState,
  WasmProjectionType,
  WasmLatLon,
  WasmTileKey,
  WasmStyleRegistry,
  WasmSymbolRegistry,
  WasmAeronauticalDataset,
  WasmSigmetDataset,
  WasmVolumetricMesh,
  WasmRibbonMesh,
  parse_aixm_51,
  parse_geojson_aviation,
  generate_wind_barb_geometry,
  dbz_to_rgba,
  colorize_dbz_grid,
  generate_isolines,
  generate_airspace_volume_mesh,
  generate_trajectory_ribbon_mesh,
  triangulate_polygon_rings,
  decode_mapbox_rgb,
  decode_terrarium_rgb,
  decode_rgb_elevation,
  map_build_request_json,
  map_parse_capabilities_json,
  map_validate_model_json,
} from "olayer-wasm";

// Export SDK Controller
export { OlayerController } from "./controller";
export type { OlayerConfig, OlayerMetrics } from "./controller";
export type { AltitudeMode, AltitudeUnknownPolicy, AltitudeResolver } from "./types/altitude";
export type { TerrainRenderMode, HillshadeOptions } from "./layers/terrain";

// Export SDK Layer System
export {
  Layer,
  LayerManager,
  TileLayer,
  WmsLayer,
  WfsLayer,
  TerrainLayer,
  TerrainContourLayer,
  VectorTileLayer,
  AeronauticalLayer,
  WeatherRadarLayer,
  WindBarbsLayer,
  SigmetLayer,
  VolumetricAirspaceLayer,
  TrajectoryRibbonLayer,
} from "./layers";
export type { TerrainLodOptions, TerrainLodResult } from "./layers/terrain_mesh";
export type {
  WfsColor,
  WfsMatchPriority,
  WfsPaint,
  WfsPredicate,
  WfsScalar,
  WfsStyleRule,
  WfsStyleSheet,
} from "./layers/wfs_style";
export type {
  WmsLayerOptions,
  WfsLayerOptions,
  WfsMeshOptions,
  AeronauticalLayerOptions,
  WeatherRadarLayerOptions,
  RadarPaletteType,
  RadarGridData,
  WindBarbsLayerOptions,
  WindStation,
  SigmetLayerOptions,
  VolumetricAirspaceOptions,
  AirspaceMeshRecord,
  TrajectoryRibbonOptions,
  TrajectoryRibbonRecord,
} from "./layers";

// Export Data Managers and Providers
export { DataManager, TerrainTileSource, RgbTerrainSource, CogTerrainSource } from "./map_provider";
export type { RgbTerrainEncoding, RgbTerrainSourceOptions } from "./map_provider";
export { RasterTileSource } from "./map_provider/raster";
export { VectorTileSource } from "./map_provider/vector";
export type { VectorFeature, VectorGeometryType, VectorCoordinates, VectorTileSourceOptions } from "./map_provider/vector";
export { MapDataStack } from "./map_provider/stack";
export type { MapDataSource, TileCacheStats, TileRequestOptions } from "./map_provider/datasource";
export { buildWmtsTileUrl } from "./map_provider/wmts";
export type { WmtsTile, WmtsTileRequestOptions } from "./map_provider/wmts";
export { buildWcs1GetCoverageUrl, buildWcsGetCoverageUrl, buildWfsGetFeatureUrl, buildWmsGetMapUrl } from "./map_provider/ogc";
export type { Crs84LonLatBounds, OgcBounds, Wcs1CoverageRequestOptions, WcsCoverageRequestOptions, WfsFeatureRequestOptions, WmsMapRequestOptions } from "./map_provider/ogc";
export { NoaaEtopoTerrainSource } from "./map_provider/noaa_etopo_terrain";
export type { Wcs1ByteReader } from "./map_provider/noaa_etopo_terrain";
export { decodeWcs1GeoTiff, Wcs1GeoTiffError } from "./map_provider/wcs1_geotiff";
export type { Wcs1GeoTiffGrid } from "./map_provider/wcs1_geotiff";
export { OgcCoverageLimitError, OgcHttpClient, OgcHttpError, OgcImageDecodeError, OgcResponseLimitError, OgcTimeoutError } from "./map_provider/ogc_client";
export type { OgcClientOptions, WcsJsonCoverage, WfsFeature, WfsFeatureCollection } from "./map_provider/ogc_client";
export { WcsRasterSource, WfsVectorSource, WmsMapSource } from "./map_provider/ogc_sources";
export type { WmsMapImage, WmsWrappedMapRequestOptions } from "./map_provider/ogc_sources";
export { uploadOgcBitmapTexture } from "./map_provider/webgl";


// Export Renderers and Texture Atlas
export { WebGLRenderer } from "./renderer/gpu";
export { CPURenderer } from "./renderer/cpu";
export type { InterpolatedTarget } from "./renderer/cpu";
export { LabelAntiClutterEngine, OctantDirection } from "./renderer/declutter";
export type { DeclutterTargetInput, SolvedLabelPlacement } from "./renderer/declutter";
export { TextureAtlasManager } from "./renderer/atlas";
export type { SymbolUV } from "./renderer/atlas";

// Export Tactical Aeronautical Measurement Tools (GIS-PROP-003)
export { TacticalToolsManager, SnailTrailTracker } from "./tools";
export type {
  LatLonCoords,
  RblMeasurement,
  PplTick,
  PplLeader,
  TurnDirection,
  HoldingPatternConfig,
  IlsConeConfig,
  IlsGeometry,
  RangeRingsConfig,
  HistoryDot,
} from "./tools";
export { WcsTerrainSource } from "./map_provider/wcs_terrain";
export type { GeoidUndulationProvider, WcsElevationInterpretation, WcsElevationUnit, WcsGridRegistration, WcsVerticalReference } from "./map_provider/wcs_terrain";
