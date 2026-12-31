/**
 * Public entrypoint for `@/modules/analysis-plots/public`.
 *
 * Exports the thin, physics-free Analyze Studio host, compact single-row
 * ViewportTabHost controls, pure-Canvas2D SpatialModeViewerPane (0 WebGL),
 * and Spec 32 §7 shared state/provenance notice component.
 */

export {
  AnalyzeCalculationRunsShelf,
  type AnalyzeCalculationRunsShelfProps,
} from "@/kernel/analysis";

export {
  AnalyzeStudioHost,
  PluginErrorBoundary,
  extractErrorMessage,
  loadAnalyzePluginState,
  resolveAnalyzeStudioLayout,
  type AnalyzePluginLoadState,
  type AnalyzeStudioHostProps,
  type AnalyzeStudioLayoutPlan,
  type PluginErrorBoundaryProps,
} from "./components/AnalyzeStudioHost";

export {
  ANALYZE_SPLIT_MODE_ITEMS,
  ANALYZE_VIEW_SURFACE_ITEMS,
  AnalyzeTopBarControls,
  formatAnalyzeModuleFallbackLabel,
  resolveAnalyzeTopBarState,
  type AnalyzeTopBarControlsProps,
  type AnalyzeTopBarSplitOption,
  type AnalyzeTopBarSurfaceOption,
  type ResolvedAnalyzeTopBarState,
  type ResolvedTopBarButtonState,
} from "./components/AnalyzeTopBarControls";

export {
  DEFAULT_SPATIAL_3D_CAMERA,
  DEFAULT_SPATIAL_THEME_COLORS,
  SpatialModeViewerPane,
  buildSpatialSliceAndChord,
  computeAspectFittedViewport,
  computeModeSliceDifference,
  extractSurfaceTrianglesFromTopology,
  formatCssRgb,
  formatFrequencyGHz,
  formatPhaseDegrees,
  formatSignedScientific,
  isCircularNanodiskGeometry,
  mapCanvasDragToRoiBox,
  renderModeChordCutToCanvas,
  renderModeDifferenceToCanvas,
  renderSpatialMode2DToCanvas,
  renderSpatialMode3DToCanvas,
  resolveDominantVectorComponent,
  resolveSpatialFieldDataFromPayload,
  resolveSpatialThemeColors,
  sampleModeColorRgb,
  spatialFemSurfaceFromTopology,
  spatialFieldFromDecodedComplex,
  spatialFieldFromDecodedRealVector,
  spatialRegularGridFromModeSlice2D,
  spatialRegularGridFromModeVolume3D,
  toComplexMode3DSource,
  type AspectViewportBox,
  type Canvas2DRenderSurfaceLike,
  type ModeSliceDifferenceResult,
  type Spatial2DRenderOptions,
  type Spatial2DRenderSummary,
  type Spatial3DCameraState,
  type Spatial3DRenderOptions,
  type Spatial3DRenderSummary,
  type SpatialCanvasThemeColors,
  type SpatialClipAxis,
  type SpatialFemSurfaceFieldData,
  type SpatialModeFieldData,
  type SpatialModeViewerMode,
  type SpatialModeViewerPaneProps,
  type SpatialRegularGridFieldData,
} from "./components/SpatialModeViewerPane";

export {
  ANALYZE_PROVENANCE_METADATA,
  ANALYZE_STATE_METADATA,
  AnalyzeProvenanceTag,
  AnalyzeStateNotice,
  formatAnalyzeStateNotice,
  type AnalyzeProvenanceBadge,
  type AnalyzeProvenanceMetadata,
  type AnalyzeProvenanceTagProps,
  type AnalyzeStateKind,
  type AnalyzeStateMetadata,
  type AnalyzeStateNoticeProps,
  type FormattedAnalyzeStateNotice,
} from "./components/AnalyzeStateNotice";

export {
  AnalyzeTreePanel,
  type AnalyzeTreePanelProps,
} from "./components/workspace/AnalyzeTreePanel";

export {
  buildAnalyzeTreeProjection,
  computeNextTreeRowIndex,
  formatInstanceStatusLabel,
  type AnalyzeTreeFlatRow,
  type AnalyzeTreeProjection,
  type AnalyzeTreeRowKind,
  type AnalyzeTreeSectionProjection,
} from "./components/workspace/analyzeTreeModel";

export {
  AnalyzeCatalogPanel,
  type AnalyzeCatalogPanelProps,
} from "./components/workspace/AnalyzeCatalogPanel";

export {
  ANALYZE_CATALOG_CATEGORY_LABELS,
  buildAnalyzeCatalogGroups,
  filterCatalogAnalyticalModels,
  filterCatalogTemplates,
  type AnalyzeCatalogCategoryGroup,
  type EvaluatedCatalogModuleItem,
} from "./components/workspace/analyzeCatalogModel";

export { AnalysisPlotsView, type AnalysisPlotsViewProps } from "./AnalysisPlotsView";
export { analysisPlotsManifest } from "./manifest";
export {
  buildSpatialMode3DExportResult,
  buildSpatialMode3DExportTargets,
  exportSpatialMode3DModelFile,
  suggestedSpatialModeFilenameStem,
  summarizeSpatialMode3DExport,
  type SpatialMode3DExportInput,
  type SpatialMode3DExportRequest,
  type SpatialMode3DExportSummary,
} from "./components/spatialModeExport";
