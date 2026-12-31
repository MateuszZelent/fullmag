export { default, dispersionAnalysisPlugin } from "./dispersionAnalysisPlugin";
export {
  buildDispersion3DScene,
  DEFAULT_DISPERSION_MATERIAL,
  formatScientificNumber,
  generateDispersionPythonSnippet,
  handleDispersionPointPick,
  projectNormalized3D,
  regimeDisplayLabel,
  resolveDispersionBundle,
  scientificSurfaceHsl,
  toPhysicsDispersionRegime,
  type Dispersion1DHeatmapData,
  type Dispersion1DSimulatedPoint,
  type Dispersion3DCamera,
  type DispersionMaterialConfig,
  type DispersionSelectedPoint,
  type DispersionUiRegime,
  type Projected2DPoint,
  type ProjectedDispersion3DScene,
  type ProjectedSurfaceQuad,
  type ResolveDispersionBundleInput,
  type ResolvedDispersionBundle,
} from "./dispersionModel";
export {
  createDispersionModuleStore,
  DEFAULT_DISPERSION_MODULE_STATE,
  dispersionModuleStore,
  DispersionModuleStore,
  useDispersionSelector,
  type DispersionModuleState,
} from "./dispersionStore";
export { Dispersion3DCanvas } from "./components/Dispersion3DCanvas";
export { Ifc2DCanvas } from "./components/Ifc2DCanvas";
export { Dispersion1DCutCard } from "./components/Dispersion1DCutCard";
export { DispersionLeftPanel } from "./components/DispersionLeftPanel";
export { DISPERSION_RIGHT_TOOL_PANELS } from "./components/DispersionRightToolPanels";
export {
  buildDispersion3DExportResult,
  buildDispersion3DExportTargets,
  defaultDispersionCoordinateMode,
  exportDispersion3DModelFile,
  exportDispersion3DPngFile,
  exportIfc2DPngFile,
  renderDispersion3DPngBlob,
  renderDispersion3DToContext,
  renderIfc2DToContext,
  suggestedDispersionFilenameStem,
  summarizeDispersion3DMesh,
  type Dispersion3DCoordinateMode,
  type Dispersion3DExportMeshOptions,
  type Dispersion3DExportRequest,
  type Dispersion3DMeshSummary,
} from "./dispersionExport";
export {
  HYBRIDIZATION_GRADIENT_CSS,
  clampHybridizationIndex,
  classifyHybridizationRegime,
  formatHybridizationIndex,
  interpolateHybridizationColor,
  meanHybridizationIndex,
  parseCssRgbTriplet,
  type HybridizationColorStops,
  type HybridizationRegime,
} from "./hybridizationColorScale";
export {
  buildDispersionInputBinding,
  DISPERSION_IFC_MODULE_DESCRIPTOR,
  resolveDispersionInstanceCapabilities,
  type DispersionInputOrigin,
  type DispersionViewCapabilities,
} from "./dispersionInstanceModel";
