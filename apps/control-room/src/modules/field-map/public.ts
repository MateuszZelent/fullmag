export {
  StandalonePlanarFieldViewer,
  type StandaloneColorbarCorner,
  type StandalonePlanarFieldViewerProps,
  type StandalonePlanarPlane,
} from "./StandalonePlanarFieldViewer";
export {
  PlanarColorLegend,
  type PlanarColorbarLayout,
  type PlanarColorRangeMode,
  type PlanarColorRangeUpdate,
} from "./components/PlanarColorLegend";
export {
  PlanarTextureOverlay,
  type PlanarTextureOverlayProps,
} from "./components/PlanarTextureOverlay";
export { fieldMapManifest } from "./manifest";
export { usePlanarSamplingState } from "./hooks/usePlanarSamplingState";
export {
  fieldMapDisplayStore,
  useFieldMapDisplayOptions,
  useFieldMapMeshTruncated,
  useFieldMapProfileCursorFraction,
  type PlanarDisplayOptionsSnapshot,
  type PlanarMeshTruncationInfo,
} from "./model/fieldMapDisplayStore";
export {
  applyActivePlanarLayerUpdate,
  buildActivePlanarLayerUpdate,
  resolveActivePlanarFieldLayer,
  resolveActivePlanarFieldSpec,
  type ActivePlanarFieldSpec,
} from "./model/activePlanarLayer";
export {
  PLANAR_ASPECT_MODES,
  PLANAR_CONTOUR_LEVELS_DEFAULT,
  PLANAR_CONTOUR_LEVELS_MAX,
  PLANAR_CONTOUR_LEVELS_MIN,
  THIN_FILM_ASPECT_THRESHOLD,
  clampContourLevels,
  formatPlanarAspectModeLabel,
  resolveEffectiveRasterSmoothing,
  resolvePlanarAspectFactor,
  shouldSuggestThinFilmAspect,
  type PlanarAspectMode,
  type PlanarRasterSmoothingMode,
} from "@/kernel/visualization/planarSectionModel";
