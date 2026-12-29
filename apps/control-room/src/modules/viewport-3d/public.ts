/**
 * Public viewport integration surface for kernel and sibling modules.
 * Internal render/runtime modules remain private to viewport-3d.
 */

export {
  acquireViewport3DWorkerRuntime,
  getViewport3DWorkerRuntimeSnapshot,
} from "./viewport3dWorkerRuntime";
export { viewport3DFieldUpdateHoldActive } from "./viewport3dFieldUpdateHold";
export { manifestRenderableCarriers } from "./viewport3dDomainAdapter";
export { captureRegisteredViewport3DThumbnail } from "./viewport3dThumbnailRegistry";
export type {
  Viewport3DThumbnail,
  Viewport3DThumbnailColouring,
} from "./viewport3dThumbnail";
export {
  useViewport3DArtifactInspectionPresentation,
  type Viewport3DArtifactInspectionPresentation,
  useViewport3DRenderedScalarRange,
  type Viewport3DRenderedScalarRange,
  type Viewport3DRenderedScalarRangeQuery,
  useViewport3DRenderedVectorAdoption,
} from "./viewport3dStore";
export type { Viewport3DTargetVectorAdoptionPresentation } from "./model/viewport3DVectorAdoptionPresentation";
export {
  useViewport3DAppearance,
  useViewport3DAppearanceDiagnostics,
} from "./viewport3dStore";
export type {
  Viewport3DAppearanceDiagnostics,
  Viewport3DAppearancePreferences,
  Viewport3DAppearanceSection,
  Viewport3DEffectDiagnostic,
} from "./viewport3dAppearancePreferences";
export { VIEW_DIRECTION_COMMANDS } from "./viewport3dViewDirections";

export {
  openViewport3DExportInspector,
  setViewport3DExportMode,
  setViewport3DInspectorContext,
  setViewport3DInspectorSection,
  useViewport3DExportVisited,
  useViewport3DInspectorContext,
  useViewport3DInspectorDestination,
  useViewport3DInspectorVisited,
  type Viewport3DExportMode,
  type Viewport3DInspectorContext,
} from "./viewport3dInspectorState";

export {
  Viewport3DExportPanelOutlet,
  Viewport3DInspectorOutlet,
} from "./components/Viewport3DInspectorOutlet";
export {
  Viewport3DVisualizationModeControl,
  type Viewport3DVisualizationMode,
  type Viewport3DVisualizationModeControlProps,
} from "./components/Viewport3DVisualizationModeControl";
export {
  Viewport3DQualityControl,
  type Viewport3DQualityControlProps,
} from "./components/Viewport3DQualityControl";

export {
  prepareBernsteinDisplay,
  prepareQuadraticSelection,
  type QuadraticGeometryExport,
} from "./viewport3dQuadraticSelection";
export { SessionPreviewViewport } from "./SessionPreviewViewport";
export {
  buildTopologySurfaceIndicesForElements,
  quadraticSliceTetrahedra,
  quadraticSurfaceIndices,
} from "./viewport3dTopologyIndexModel";
export {
  captureStandaloneViewport3DCanvas,
  captureStandaloneViewport3DPng,
  StandaloneFieldViewport3D,
  type StandaloneField3DGeometry,
  type StandaloneFieldViewport3DProps,
} from "./StandaloneFieldViewport3D";
export type { Viewport3DImageCaptureOptions } from "./viewport3dImageExport";
