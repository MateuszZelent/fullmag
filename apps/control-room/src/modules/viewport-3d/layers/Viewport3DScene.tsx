"use client";

import type { LivePhaseUniform } from "@/kernel/visualization/livePhaseUniform";
import type { TextureOverlayModel } from "@/shared/domain/analysis/textureOverlay";
import { TextureTracksLayer } from "./TextureTracksLayer";
import { Viewport3DMeshPreviewContext } from "./Viewport3DInteractionWireframe.model";
import { Viewport3DFramePerformance } from "./Viewport3DFramePerformance";
import type { Viewport3DFrameRateChannel } from "../viewport3dFrameRate";
import { Viewport3DComplexPhaseInvalidator } from "./Viewport3DComplexPhaseInvalidator";

import type { RequestDiagnosticsController } from "@/kernel/api/RequestDiagnosticsController";
import type { VisualizationStateResource } from "@/kernel/api/apiTypes";
import type { PlanarMonitorFramePreview } from "@/kernel/workspace/planarMonitorFramePreview";
import type { SessionResourceIdentity } from "@/kernel/resources/sessionResourceIdentity";
import type { DecodedFieldVector, DecodedTopology } from "@/kernel/api/codecs";
import { resolveCanonicalQuantityId } from "@/kernel/api/quantityIds";
import {
  viewport3DAirboxLayerEnabledFromBrowserConfig,
  viewport3DBoundsLayersEnabledFromBrowserConfig,
  viewport3DCanvasLifecycleProbeEnabledFromBrowserConfig,
  viewport3DClipLayersEnabledFromBrowserConfig,
  viewport3DDimensionFrameEnabledFromBrowserConfig,
  viewport3DDimensionFrameLabelsEnabledFromBrowserConfig,
  viewport3DDimensionFrameLinesEnabledFromBrowserConfig,
  viewport3DDimensionFrameMajorLinesEnabledFromBrowserConfig,
  viewport3DDimensionFrameMinorLinesEnabledFromBrowserConfig,
  viewport3DFdmCuboidLayerEnabledFromBrowserConfig,
  viewport3DMeshSizeHighlightLayerEnabledFromBrowserConfig,
  viewport3DOverlayLayersEnabledFromBrowserConfig,
  viewport3DOrientationHudEnabledFromBrowserConfig,
  viewport3DPrimitiveObjectLayerEnabledFromBrowserConfig,
  viewport3DSceneLayersEnabledFromBrowserConfig,
  viewport3DTopologyMeshLayerEnabledFromBrowserConfig,
  viewport3DVectorLayersEnabledFromBrowserConfig,
} from "@/kernel/browserFullmagConfig";
import { OrthographicCamera, PerspectiveCamera } from "@react-three/drei";
import { useFrame, useThree } from "@react-three/fiber";
import {
  useCallback,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type RefObject,
} from "react";
import {
  Raycaster,
  Vector3,
  Vector2,
  type OrthographicCamera as ThreeOrthographicCamera,
  type PerspectiveCamera as ThreePerspectiveCamera,
} from "three";

import { visualizationObjectIdForMeshPartLike } from "@/kernel/selection/selectionTypes";
import {
  AIRBOX_VISUALIZATION_TARGET,
  type VisualizationTargetRef,
  type VisualizationTargetSettings,
} from "@/kernel/visualization/ObjectVisualizationController";
import type { ModeCompositionFieldLayerSnapshotMap } from "@/kernel/visualization/ModeCompositionFieldLayerController";
import type { PeriodicOverlayModel } from "@/shared/domain/mesh/periodicOverlayModel";

import type {
  FdmNativeLayerRenderView,
  FdmMultilayerAirboxRenderView,
  FdmGridRenderDomain,
  FemManifestRenderDomain,
  Viewport3DMeshPart,
  Viewport3DPartSelection,
} from "../viewport3dDomainAdapter";
import type { HysteresisReplayGlyphModel } from "../model/viewport3DTargets";
import type {
  Viewport3DInspectSample,
  Viewport3DInspectScreenPosition,
} from "../viewport3dInspect";
import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import { useViewport3DWorkerRuntime } from "../viewport3dWorkerRuntime";
import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import type {
  Viewport3DBounds,
  Viewport3DFieldRenderModel,
  Viewport3DTopologyRenderModel,
  Viewport3DTopologyPartRenderModel,
} from "../viewport3dRenderModel";
import { buildViewport3DRenderableMeshPartKey } from "../viewport3dRenderModel";
import type { Viewport3DMeshSizeHighlightModel } from "../viewport3dMeshSizeHighlight";
import type { ScalarColorBuffer } from "../viewport3dFieldMapping";
import {
  isViewport3DTopologyRenderable,
  type Viewport3DTopologyFreshness,
} from "../viewport3dTopologyStaleness";
import type {
  Viewport3DMagnetizationTexturePreview,
  Viewport3DPrimitiveObject,
  Viewport3DPrimitiveRenderModel,
} from "../viewport3dPrimitiveModel";
import type {
  Viewport3DCameraProjection,
  Viewport3DCameraState,
  Viewport3DDimensionFrameAnnotation,
  Viewport3DDimensionFrameDensity,
  Viewport3DDimensionFrameMode,
  Viewport3DRotationMode,
  Viewport3DScaleUnitMode,
} from "../viewport3dStore";
import { DEFAULT_VIEWPORT_3D_CAMERA_STATE, useViewport3DAppearance } from "../viewport3dStore";
import {
  DEFAULT_VIEWPORT_3D_CAMERA_FOV_DEGREES,
  resolveViewport3DCameraFovDegrees,
} from "../viewport3dCameraFov";
import type { Viewport3DColors } from "../viewport3dTypes";
import type { VectorFieldLayerVectorStyle } from "./VectorFieldLayer.model";
import { DimensionFrameLayer } from "./DimensionFrameLayer";
import { hasMeaningfulDimensionFrameBounds } from "./dimensionFrameModel";
import { Viewport3DBackground } from "./Viewport3DBackground";
import { Viewport3DCaptureSource } from "./Viewport3DCaptureSource";
import { useViewportHudRegions } from "../orientation/useViewportHudRegions";
import { OrientationHudLayer } from "../orientation/OrientationHudLayer";
import { CameraController, OrbitCameraControls, VIEWPORT_3D_WORLD_UP } from "./CameraControls";
import { ORTHOGRAPHIC_FIT_MARGIN, resolveViewport3DCameraFit, type Viewport3DCameraChange, type Viewport3DOrbitDebugAngles } from "./CameraControls.model";
import { CanvasLifecycleProbe } from "./CanvasLifecycleProbe";
import { resolveViewport3DCameraDepthRange } from "./viewport3DCameraClip";
import {
  AirboxLayer,
  DomainBoxLayer,
  FdmMultilayerAirboxBoundsLayer,
  FdmUniverseOutsideSupportLayer,
  SelectionHighlightLayer,
} from "./BoundsLayers";
import { FallbackTopologyMeshLayer } from "./FallbackTopologyMeshLayer";
import type { Viewport3DVisibleColorScaleStore } from "../model/viewport3DVisibleColorScaleStore";
import type { Viewport3DOrbitDebugStore } from "../model/viewport3DOrbitDebugStore";
import { useViewport3DFrameCommitQueue } from "./Viewport3DFrameCommitQueueContext";
import { TopologyMeshLayer } from "./TopologyMeshLayer";
import { MeshSizeHighlightLayer } from "./MeshSizeHighlightLayer";
import {
  RegionOverlayLayer,
  type RegionOverlaySelection,
} from "./RegionOverlayLayer";
import { RegionMeshOverlayLayer } from "./RegionMeshOverlayLayer";
import { PeriodicPairsOverlayLayer } from "./PeriodicPairsOverlayLayer";
import {
  useViewport3DRegionOverlayModels,
  type Viewport3DRegionOverlayBuildStatus,
} from "../region-overlays/useViewport3DRegionOverlayModels";
import { PostProcessingLayer } from "./PostProcessingLayer";
import { resolveViewport3DTargetRenderPlan } from "./viewport3DTargetRenderPlan";
import { shaderUsesVertexColors } from "./viewport3DLayerSettings";
import { Array3DInstancedPreviewLayer } from "./Array3DInstancedPreviewLayer";
import { GhostCutterOverlayLayer } from "./GhostCutterOverlayLayer";
import { PrimitiveObjectLayer } from "./PrimitiveObjectLayer";
import { buildFdmPointPositions, FdmCuboidLayer, type FdmCuboidInstanceModel } from "./FdmCuboidLayer";
import { createFdmInspectClearArbitrator, resolveFdmCuboidGeometryScopeInstanceOrdinals } from "./FdmCuboidLayer.model";
import { resolveFdmCuboidPassPlan } from "./fdmCuboidPasses";
import { VectorGlyphDerivedBufferCacheProvider } from "./vectorGlyphDerivedBufferRuntime";
import { ArtifactFieldLayer } from "./ArtifactFieldLayer";
import type { ArtifactFieldOverlayModel } from "../model/artifactFieldOverlayModel";
import { AntennaFieldLayer } from "./AntennaFieldLayer";
import type { AntennaFieldOverlayModel } from "../model/antennaFieldOverlayModel";
import type { SavedAntennaSourceModel } from "../model/savedAntennaSourceModel";
import { SavedAntennaSourceLayer } from "./SavedAntennaSourceLayer";
import { HysteresisReplayGlyphLayer } from "./HysteresisReplayGlyphLayer";
import { Viewport3DLightingRig } from "./Viewport3DLightingRig";
import {
  ClipPlaneFramePreviewLayer,
  ClipPlaneLayer,
  PlanarMonitorFramePreviewLayer,
} from "./ClipPlaneLayer";
import { TrimCutawayLayer } from "./TrimCutawayLayer";
import { isTargetAffectedByViewport3DTrim } from "../viewport3dTrimModel";
import { useViewport3DTrimAndPeelState } from "../viewport3dStore";
import { PlanarMonitorFacePicker } from "./PlanarMonitorFacePicker";
import { PlanarMonitorNormalHandle } from "./PlanarMonitorNormalHandle";
import { PlanarMonitorRotationRings } from "./PlanarMonitorRotationRings";
import { pickRegionOverlayFromRay } from "./regionOverlayPicking";
import type { ClipPlaneIntersectionMarkerBuffers } from "./clipPlaneModel";
import {
  buildRegionOverlayModels,
  type RegionMeshOverlayOwnerPart,
  type RegionOverlayInput,
} from "./regionOverlayModel";
import {
  regionOverlayModeShowsAuthored,
  regionOverlayModeShowsRealized,
  type RegionOverlayMode,
} from "../regionOverlayMode";
import {
  getViewport3DVisualProfile,
  type Viewport3DVisualProfileId,
} from "../viewport3dVisualProfile";
import { resolveViewport3DMaterialProfile } from "./viewport3DMaterialProfile";
import { clampNumber, sameTuple3 } from "../viewport3dMath";
import {
  cancelViewport3DCameraGesture,
  createViewport3DCameraGestureRef,
  viewport3DCameraGestureEpoch,
} from "./viewport3DCameraGesture";
import type { Viewport3DRenderAdoptionRegistry } from "../model/viewport3DRenderAdoptionRegistry";
import type { FdmUniverseOutsideSupportOverlayModel } from "../model/fdmUniverseOverlay";
import {
  partitionRenderedFdmTargetViews,
  type Viewport3DFdmTargetRenderView,
} from "../model/viewport3DFdmTargetViews";
import type { FdmAirboxPassPlan } from "./fdmAirboxPassPlan";
import type { Viewport3DVectorBuildReference } from "../viewport3dRenderModel";
import { FrozenSpinsOverlay } from "./FrozenSpinsOverlay";
import { type FrozenSpinsOverlayModel } from "./FrozenSpinsOverlay.model";
import {
  Viewport3DMoveToolLayer,
  type GizmoTransformPatch,
  type Translation3,
} from "../MoveObjectGizmo";
import {
  getActiveLiveTextureSurfaceKey,
  resolveActiveAuthoredTextureSurfaceObjectIds,
  Viewport3DTextureTransformLayer,
  type Viewport3DTextureTransformModel,
} from "../TextureTransformGizmo";
import {
  getTextureDraftBridgeSnapshot,
  isTextureGizmoHandleModeActive,
  subscribeTextureDraftBridge,
  type TextureInspectorDraftBinding,
} from "@/shared/domain/magnetization-texture/textureDraftBridge";

import { VortexCoreOverlayLayer, type VortexCoreOverlayModel } from "./VortexCoreOverlayLayer";
import { SpatialFftModeLayer } from "./SpatialFftModeLayer";
import type { SpatialFftOverlayModel } from "./useSpatialFftOverlay";

const EMPTY_REGION_OVERLAYS: readonly RegionOverlayInput[] = [];

interface Viewport3DSceneProps {
  artifactFieldOverlay?: ArtifactFieldOverlayModel | null;
  antennaFieldOverlay?: AntennaFieldOverlayModel | null;
  savedAntennaSourceModel?: SavedAntennaSourceModel | null;
  adoptionRegistry?: Viewport3DRenderAdoptionRegistry;
  sessionIdentity?: SessionResourceIdentity | null;
  bounds: Viewport3DBounds | null;
  cameraOrthographicScale: number | null;
  cameraProjection: Viewport3DCameraProjection;
  cameraFov?: number;
  cameraState: Viewport3DCameraState;
  colors: Viewport3DColors;
  clip: VisualizationStateResource["clip"] | null;
  clipFrameRotationDegrees: number;
  clipIntersectionMarkers: ClipPlaneIntersectionMarkerBuffers | null;
  crossSectionFrameClip: VisualizationStateResource["clip"] | null;
  crossSectionFrameRotationDegrees: number;
  planarMonitorFramePreview: PlanarMonitorFramePreview | null;
  dimensionFrameAnnotation?: Viewport3DDimensionFrameAnnotation;
  dimensionFrameDensity: Viewport3DDimensionFrameDensity;
  dimensionFrameMode: Viewport3DDimensionFrameMode;
  fdmLaneActive: boolean;
  frameRateChannel?: Viewport3DFrameRateChannel;
  airboxSettings: VisualizationTargetSettings;
  fdmDomain: FdmGridRenderDomain | null;
  fdmAirboxInstanceModel: FdmCuboidInstanceModel | null | undefined;
  fdmAirboxPassPlan: FdmAirboxPassPlan;
  fdmAirboxFieldVector: DecodedFieldVector | null | undefined;
  fdmAirboxVectorGlyphColors: ScalarColorBuffer | null;
  fdmAirboxVectorBuildReference: Viewport3DVectorBuildReference | null;
  fdmAirboxVectorSegments: Float32Array | null;
  fdmMultilayerAirboxView: FdmMultilayerAirboxRenderView | null;
  /** Authored Universe box, the multilayer Airbox extent until a carrier is published. */
  fdmMultilayerAirboxAuthoredBounds: Viewport3DBounds | null;
  fdmMultilayerAirboxBuildError: string | null;
  fdmMultilayerAirboxBuildKey: string | null;
  fdmMultilayerAirboxBuildStatus: string;
  fdmUniverseOutsideSupport: FdmUniverseOutsideSupportOverlayModel | null;
  fdmInstanceModel: FdmCuboidInstanceModel | null | undefined;
  frozenSpinsOverlayModel: FrozenSpinsOverlayModel | null;
  frozenSpinsOverlayVisible: boolean;
  availableQuantityIds?: ReadonlySet<string> | null;
  fdmNativeLayerViews: readonly FdmNativeLayerRenderView[];
  fdmTargetViews: readonly Viewport3DFdmTargetRenderView[];
  fdmSettings: VisualizationTargetSettings;
  fdmSurfaceColors: ScalarColorBuffer | null;
  fdmVectorColors: ScalarColorBuffer | null;
  fdmVectorGlyphColors: ScalarColorBuffer | null;
  fdmVectorSegments: Float32Array | null;
  femDomain: FemManifestRenderDomain;
  fieldModel: Viewport3DFieldRenderModel | null;
  hysteresisReplayGlyphModel: HysteresisReplayGlyphModel | null;
  fitRevision: number;
  fitSelection?: boolean;
  getObjectSettings: (
    object: Viewport3DPrimitiveObject,
  ) => VisualizationTargetSettings;
  getPartSettings: (part: Viewport3DMeshPart) => VisualizationTargetSettings;
  magnetizationTexturePreviews: Map<
    string,
    Viewport3DMagnetizationTexturePreview
  >;
  mechanicalDisplacementField?: DecodedFieldVector | null;
  maxVectorGlyphs: number;
  meshQualityColors: ScalarColorBuffer | null;
  meshQualityOverlayVisible: boolean;
  modeCompositionFieldLayers: ModeCompositionFieldLayerSnapshotMap;
  modeCompositionId: string | null;
  modeCompositionPhaseUniformByLayerId: ReadonlyMap<string, LivePhaseUniform>;
  /** Notifies after every complex display phase change (overlay or mode layers). */
  subscribeComplexPhaseFrames?: ((listener: () => void) => () => void) | null;
  meshRegionOverlayParts: readonly RegionMeshOverlayOwnerPart[];
  meshRegionOverlays: readonly RegionOverlayInput[];
  periodicOverlayModel: PeriodicOverlayModel | null;
  meshSizeHighlightModel: Viewport3DMeshSizeHighlightModel | null;
  onCameraChange: (
    camera: Viewport3DCameraChange,
    epoch?: number,
  ) => Promise<void> | void;
  onCameraInteractionEnd?: (epoch?: number) => void;
  onCameraInteractionStart?: (epoch?: number) => void;
  onCaptureFrameReady?: () => void;
  onSelectObject: (
    object: Viewport3DPrimitiveObject,
    modifiers?: { ctrlKey?: boolean; metaKey?: boolean; shiftKey?: boolean },
  ) => void;
  onSelectPlanarMonitor: (monitorId: string, isDraft: boolean) => void;
  cadPickingActive?: boolean;
  onSelectRegion: (selection: RegionOverlaySelection) => void;
  onSelectDomain: () => void;
  onSelectFdmTarget: (target: VisualizationTargetRef) => void;
  onSelectFdmUniverseOutsideSupport: () => void;
  onSelectFdmCell?: (instanceId: number) => void;
  onSelectPart: (selection: Viewport3DPartSelection) => void;
  onMoveCommit: (
    objectId: string,
    translation: Translation3,
    baseRevision: number,
  ) => Promise<boolean | void> | boolean | void;
  onTransformPatchCommit?: (
    objectId: string,
    patch: GizmoTransformPatch,
    baseRevision: number,
  ) => Promise<boolean | void> | boolean | void;
  selectedOperandId?: string | null;
  onBeginGesture?: () => boolean;
  onMoveGestureActiveChange?: (active: boolean) => void;
  moveToolObjectId: string | null;
  moveDraftResetRevision: number;
  orbitDebugAngles: Viewport3DOrbitDebugAngles;
  orbitDebugCommitRevision: number;
  orbitDebugRevision: number;
  orbitDebugStore?: Viewport3DOrbitDebugStore;
  fallbackSettings: VisualizationTargetSettings;
  savedViewportActive: boolean;
  savedFieldIdentity?: string | null;
  visibleColorScaleStore?: Viewport3DVisibleColorScaleStore;
  primitiveModel: Viewport3DPrimitiveRenderModel | null;
  resetCameraRevision: number;
  requestDiagnostics: RequestDiagnosticsController;
  resourceFrameKey: string;
  regionOverlayMode: RegionOverlayMode;
  regionOverlays: readonly RegionOverlayInput[];
  rotationMode: Viewport3DRotationMode;
  selectionBounds: Viewport3DBounds | null;
  selectedObjectId: string | null;
  selectedRegionId: string | null;
  textureTransformModel: Viewport3DTextureTransformModel;
  tracker: Viewport3DResourceTracker;
  topologyFreshness: Viewport3DTopologyFreshness;
  topologyIndexStatus: "idle" | "building" | "ready" | "unavailable";
  topology: DecodedTopology | null | undefined;
  topologyModel: Viewport3DTopologyRenderModel<Viewport3DMeshPart> | null;
  topologyRevision: number | string | null;
  vectorColorMode: string;
  vectorScale: number;
  vectorStyle: VectorFieldLayerVectorStyle;
  visualizationRevision: number | null;
  hslReferenceVisible: boolean;
  inspectEnabled: boolean;
  onInspectClear?: () => void;
  onInspectSample?: (
    sample: Viewport3DInspectSample,
    screenPosition: Viewport3DInspectScreenPosition,
  ) => void;
  scaleLabelsVisible: boolean;
  scaleUnitMode: Viewport3DScaleUnitMode;
  viewCubeVisible: boolean;
  visualProfileId: Viewport3DVisualProfileId;
  qualityProfileId?: Viewport3DVisualProfileId;
  vortexCoreOverlay?: VortexCoreOverlayModel | null;
  textureTracksOverlay?: TextureOverlayModel | null;
  onSelectTextureTrack?: (trackId: string, additive: boolean) => void;
  spatialFftOverlay?: SpatialFftOverlayModel | null;
}

interface Viewport3DViewportSize {
  height: number;
  width: number;
}

interface Viewport3DOrthographicCameraFrame {
  bottom: number;
  left: number;
  right: number;
  top: number;
  zoom: number;
}

interface Viewport3DCameraClip {
  far: number;
  near: number;
}

type Viewport3DProjectionCamera =
  | ThreeOrthographicCamera
  | ThreePerspectiveCamera;

export function shouldApplyViewport3DProjectionCameraClip({
  camera,
  clip,
  previous,
}: {
  camera: Viewport3DProjectionCamera;
  clip: Viewport3DCameraClip;
  previous: {
    camera: Viewport3DProjectionCamera;
    clip: Viewport3DCameraClip;
  } | null;
}): boolean {
  return Boolean(
    !previous ||
      previous.camera !== camera ||
      previous.clip.near !== clip.near ||
      previous.clip.far !== clip.far,
  );
}

const FALLBACK_GRID_SIZE = 1e-6;

/**
 * Resolve the initial scene camera against the actual domain bounds.
 *
 * The persisted default camera is FEM-sized (micrometre scale). FDM domains
 * are commonly nanometre-scale, so handing that default directly to the
 * active Three camera leaves the structured grid effectively invisible. A
 * real user camera remains authoritative; only the untouched application
 * default is replaced by the bounds fit.
 */
export function resolveViewport3DEffectiveCameraState({
  bounds,
  cameraState,
  fovDegrees = DEFAULT_VIEWPORT_3D_CAMERA_FOV_DEGREES,
  aspect = 1,
}: {
  bounds: Viewport3DBounds | null;
  cameraState: Viewport3DCameraState;
  fovDegrees?: number;
  aspect?: number;
}): Viewport3DCameraState {
  if (
    !bounds ||
    !sameTuple3(cameraState.position, DEFAULT_VIEWPORT_3D_CAMERA_STATE.position) ||
    !sameTuple3(cameraState.target, DEFAULT_VIEWPORT_3D_CAMERA_STATE.target)
  ) {
    return cameraState;
  }

  const fit = resolveViewport3DCameraFit(bounds, { aspect, fovDegrees });
  return {
    position: fit.position,
    target: fit.target,
    up: VIEWPORT_3D_WORLD_UP,
  };
}

export function resolveViewport3DProjectionCameraClip(
  bounds: Viewport3DBounds | null,
  cameraState?: Viewport3DCameraState,
  {
    aspect = 1,
    fovDegrees = DEFAULT_VIEWPORT_3D_CAMERA_FOV_DEGREES,
  }: { aspect?: number; fovDegrees?: number } = {},
): Viewport3DCameraClip {
  if (!cameraState) {
    const fit = resolveViewport3DCameraFit(bounds, { aspect, fovDegrees });
    return { near: fit.near, far: fit.far };
  }

  const position = new Vector3(...cameraState.position);
  const forward = new Vector3(...cameraState.target).sub(position);
  const distance = forward.length();
  return resolveViewport3DCameraDepthRange(bounds, position, forward, distance);
}

export function resolveViewport3DOrthographicZoom(
  bounds: Viewport3DBounds | null,
  viewportSize: Viewport3DViewportSize,
  cameraState?: Viewport3DCameraState,
  orthographicScale?: number | null,
): number {
  const width = Math.max(2, viewportSize.width);
  const height = Math.max(2, viewportSize.height);
  if (
    typeof orthographicScale === "number" &&
    Number.isFinite(orthographicScale) &&
    orthographicScale > 0
  ) {
    return clampNumber(height / orthographicScale, 1e-3, 1e12);
  }

  const fitSize = resolveViewport3DOrthographicFitSize(bounds, cameraState);
  return clampNumber(
    Math.min(width / (fitSize.width * ORTHOGRAPHIC_FIT_MARGIN), height / (fitSize.height * ORTHOGRAPHIC_FIT_MARGIN)),
    1e-3,
    1e12,
  );
}

export function resolveViewport3DOrthographicCameraFrame(
  bounds: Viewport3DBounds | null,
  viewportSize: Viewport3DViewportSize,
  cameraState?: Viewport3DCameraState,
  orthographicScale?: number | null,
): Viewport3DOrthographicCameraFrame {
  const width = Math.max(2, viewportSize.width);
  const height = Math.max(2, viewportSize.height);

  return {
    bottom: -height / 2,
    left: -width / 2,
    right: width / 2,
    top: height / 2,
    zoom: resolveViewport3DOrthographicZoom(
      bounds,
      { height, width },
      cameraState,
      orthographicScale,
    ),
  };
}

function resolveViewport3DOrthographicFitSize(
  bounds: Viewport3DBounds | null,
  cameraState: Viewport3DCameraState | undefined,
): { height: number; width: number } {
  const fallbackSpan = bounds
    ? Math.max(...bounds.size, bounds.radius * 2, 1e-12)
    : FALLBACK_GRID_SIZE;
  if (!bounds || !cameraState) {
    return { height: fallbackSpan, width: fallbackSpan };
  }

  const basis = resolveViewport3DOrthographicBasis(cameraState);
  if (!basis) {
    return { height: fallbackSpan, width: fallbackSpan };
  }

  const target = new Vector3(...cameraState.target);
  const halfSize = bounds.size.map((value) => Math.max(0, value) / 2) as [
    number,
    number,
    number,
  ];
  let maxX = 0;
  let maxY = 0;

  for (const xSign of [-1, 1]) {
    for (const ySign of [-1, 1]) {
      for (const zSign of [-1, 1]) {
        const corner = new Vector3(
          bounds.center[0] + halfSize[0] * xSign,
          bounds.center[1] + halfSize[1] * ySign,
          bounds.center[2] + halfSize[2] * zSign,
        ).sub(target);
        maxX = Math.max(maxX, Math.abs(corner.dot(basis.right)));
        maxY = Math.max(maxY, Math.abs(corner.dot(basis.up)));
      }
    }
  }

  return {
    height: Math.max(maxY * 2, 1e-12),
    width: Math.max(maxX * 2, 1e-12),
  };
}

function resolveViewport3DOrthographicBasis(
  cameraState: Viewport3DCameraState,
): { right: Vector3; up: Vector3 } | null {
  const forward = new Vector3(...cameraState.target).sub(
    new Vector3(...cameraState.position),
  );
  if (forward.lengthSq() <= 0) return null;
  forward.normalize();

  const rawUp = new Vector3(...cameraState.up);
  if (rawUp.lengthSq() <= 0) return null;
  rawUp.normalize();

  const right = new Vector3().crossVectors(forward, rawUp);
  if (right.lengthSq() <= 0) return null;
  right.normalize();

  const up = new Vector3().crossVectors(right, forward);
  if (up.lengthSq() <= 0) return null;
  up.normalize();

  return { right, up };
}

export function applyViewport3DPerspectiveCameraPose(
  camera: ThreePerspectiveCamera,
  cameraState: Viewport3DCameraState,
  near: number,
  far: number,
  fov: number,
): void {
  camera.up.set(...cameraState.up);
  camera.position.set(...cameraState.position);
  camera.lookAt(...cameraState.target);
  camera.near = near;
  camera.far = far;
  camera.fov = fov;
  camera.updateProjectionMatrix();
  camera.updateMatrix();
  camera.updateMatrixWorld();
}

export function applyViewport3DOrthographicCameraPose(
  camera: ThreeOrthographicCamera,
  cameraState: Viewport3DCameraState,
  near: number,
  far: number,
): void {
  camera.up.set(...cameraState.up);
  camera.position.set(...cameraState.position);
  camera.lookAt(...cameraState.target);
  camera.near = near;
  camera.far = far;
  camera.updateProjectionMatrix();
  camera.updateMatrix();
  camera.updateMatrixWorld();
}

export function scheduleViewport3DProjectionRenderFrames({
  frameHost = typeof window === "undefined" ? null : window,
  invalidate,
  tracker,
}: {
  frameHost?:
    | Pick<Window, "cancelAnimationFrame" | "requestAnimationFrame">
    | null;
  invalidate: () => void;
  tracker: Pick<Viewport3DResourceTracker, "recordDirtyFrame">;
}): () => void {
  tracker.recordDirtyFrame("camera-projection");
  invalidate();

  if (!frameHost) return () => undefined;

  const frameId = frameHost.requestAnimationFrame(() => {
    tracker.recordDirtyFrame("camera-projection-followup");
    invalidate();
  });

  return () => frameHost.cancelAnimationFrame(frameId);
}

export const VIEWPORT_3D_MODEL_LAYER_FINAL_STAGE = 3;

export interface Viewport3DModelLayerStageVisibility {
  authoredRegionOverlays: boolean;
  baseGeometry: boolean;
  fieldDrivenLayers: boolean;
  hysteresisReplayGlyphs: boolean;
  meshSizeHighlight: boolean;
  primitiveObjects: boolean;
  realizedRegionOverlays: boolean;
}

export interface Viewport3DAirboxFrameState {
  airboxVectorsVisible: boolean;
  airboxWireframeVisible: boolean;
}

export function resolveViewport3DAirboxFrameState({
  fdmAirboxInstanceModel,
  fdmAirboxPassPlan,
  fdmAirboxVectorSegments,
  fdmCuboidLayerEnabled,
  fdmLaneActive,
  multilayerAirboxView,
  sceneLayersEnabled,
  stageVisibility,
  vectorLayersEnabled,
}: {
  fdmAirboxInstanceModel: Pick<FdmCuboidInstanceModel, "count"> | null | undefined;
  fdmAirboxPassPlan: FdmAirboxPassPlan;
  fdmAirboxVectorSegments: Float32Array | null;
  fdmCuboidLayerEnabled: boolean;
  fdmLaneActive: boolean;
  multilayerAirboxView: {
    model: Pick<FdmCuboidInstanceModel, "count"> | null | undefined;
    settings: Pick<
      VisualizationTargetSettings,
      | "boundsVisible"
      | "pointsVisible"
      | "shaderVisible"
      | "vectorsVisible"
      | "visible"
      | "wireframeVisible"
    >;
    vectorSegments: Float32Array | null;
  } | null;
  sceneLayersEnabled: boolean;
  stageVisibility: Viewport3DModelLayerStageVisibility;
  vectorLayersEnabled: boolean;
}): Viewport3DAirboxFrameState {
  const sharedCarrierVisible =
    sceneLayersEnabled &&
    stageVisibility.baseGeometry &&
    fdmCuboidLayerEnabled;
  const multilayerPassPlan = multilayerAirboxView
    ? resolveFdmCuboidPassPlan(multilayerAirboxView.settings)
    : null;
  const multilayerCarrierVisible = Boolean(
    sharedCarrierVisible &&
      multilayerAirboxView?.model &&
      multilayerAirboxView.model.count > 0 &&
      multilayerAirboxView.settings.visible &&
      multilayerPassPlan?.needsCellModel,
  );
  const singleGridCarrierVisible = Boolean(
    sharedCarrierVisible &&
      fdmLaneActive &&
      fdmAirboxInstanceModel &&
      fdmAirboxInstanceModel.count > 0 &&
      fdmAirboxPassPlan.needsInactiveCellGeometry,
  );
  const singleGridVectorCarrierVisible = Boolean(
    sharedCarrierVisible &&
      fdmLaneActive &&
      fdmAirboxPassPlan.needsVectorAnchors &&
      (fdmAirboxVectorSegments?.length ?? 0) > 0,
  );

  return {
    airboxVectorsVisible: Boolean(
      vectorLayersEnabled &&
        ((multilayerCarrierVisible &&
          stageVisibility.fieldDrivenLayers &&
          multilayerPassPlan?.needsVectors &&
          (multilayerAirboxView?.vectorSegments?.length ?? 0) > 0) ||
          singleGridVectorCarrierVisible),
    ),
    airboxWireframeVisible: Boolean(
      (multilayerCarrierVisible &&
        multilayerPassPlan?.needsSurfaceInstances &&
        multilayerAirboxView?.settings.wireframeVisible) ||
        (singleGridCarrierVisible && fdmAirboxPassPlan.needsSurfaceInstances),
    ),
  };
}

export function resolveNextViewport3DModelLayerStage(stage: number): number {
  return Math.min(
    Math.max(0, Math.floor(stage)) + 1,
    VIEWPORT_3D_MODEL_LAYER_FINAL_STAGE,
  );
}

export function resolveViewport3DModelLayerStageVisibility(
  stage: number,
): Viewport3DModelLayerStageVisibility {
  const safeStage = Math.max(0, Math.floor(stage));
  const baseGeometry = safeStage >= 1;
  const fieldDrivenLayers = safeStage >= 2;
  const finalLayers = safeStage >= VIEWPORT_3D_MODEL_LAYER_FINAL_STAGE;
  return {
    authoredRegionOverlays: finalLayers,
    baseGeometry,
    fieldDrivenLayers,
    hysteresisReplayGlyphs: finalLayers,
    meshSizeHighlight: finalLayers,
    primitiveObjects: true,
    realizedRegionOverlays: finalLayers,
  };
}

export interface Viewport3DAuthoredRegionOverlayVisibilityInput {
  readonly hasMeshBackedRegionOverlays: boolean;
  readonly overlayLayersEnabled: boolean;
  readonly realizedBuildStatus: Viewport3DRegionOverlayBuildStatus;
  readonly regionOverlayMode: RegionOverlayMode;
  readonly stageVisible: boolean;
}

export function resolveAuthoredRegionOverlayVisibility({
  hasMeshBackedRegionOverlays,
  overlayLayersEnabled,
  realizedBuildStatus,
  regionOverlayMode,
  stageVisible,
}: Viewport3DAuthoredRegionOverlayVisibilityInput): boolean {
  if (!stageVisible || !overlayLayersEnabled) return false;
  if (
    regionOverlayModeShowsAuthored(
      regionOverlayMode,
      hasMeshBackedRegionOverlays,
    )
  ) {
    return true;
  }
  return (
    regionOverlayMode === "auto" &&
    hasMeshBackedRegionOverlays &&
    (realizedBuildStatus === "pending" ||
      realizedBuildStatus === "stale-visible")
  );
}

export function resolveViewport3DModelLayerStageKey({
  primitiveModel,
  topologyModel,
}: {
  fdmAirboxInstanceModel?: Viewport3DSceneProps["fdmAirboxInstanceModel"];
  fdmMultilayerAirboxView?: Viewport3DSceneProps["fdmMultilayerAirboxView"];
  fdmNativeLayerViews?: Viewport3DSceneProps["fdmNativeLayerViews"];
  fdmTargetViews?: Viewport3DSceneProps["fdmTargetViews"];
  primitiveModel: Viewport3DSceneProps["primitiveModel"];
  topologyModel: Viewport3DSceneProps["topologyModel"];
}): string {
  return [
    topologyModel?.meshGenerationId ?? "no-mesh-generation",
    topologyModel?.meshRevision ?? "no-mesh-revision",
    topologyModel?.nodeCount ?? 0,
    topologyModel?.magneticParts.length ?? 0,
    topologyModel?.airboxParts.length ?? 0,
    primitiveModel?.sceneRevision ?? "no-scene-revision",
    primitiveModel?.objects.length ?? 0,
  ].join(":");
}

export interface Viewport3DModelLayerStageState {
  readonly resetKey: string;
  readonly stage: number;
}

export function resolveNextViewport3DModelLayerStageState({
  current,
  hasCompatibleContent = false,
  nextResetKey,
}: {
  current: Viewport3DModelLayerStageState;
  hasCompatibleContent?: boolean;
  nextResetKey: string;
}): {
  didReset: boolean;
  next: Viewport3DModelLayerStageState;
} {
  if (current.resetKey === nextResetKey) {
    return {
      didReset: false,
      next: current,
    };
  }
  if (!hasCompatibleContent) {
    return {
      didReset: true,
      next: {
        resetKey: nextResetKey,
        stage: 0,
      },
    };
  }
  return {
    didReset: false,
    next: {
      resetKey: nextResetKey,
      stage: current.stage,
    },
  };
}

export function useViewport3DModelLayerStage({
  hasCompatibleContent = false,
  resetKey,
  tracker,
}: {
  hasCompatibleContent?: boolean;
  resetKey: string;
  tracker: Viewport3DResourceTracker;
}): number {
  const invalidate = useBatchedInvalidate("frame-commit");
  const [stageState, setStageState] = useState<Viewport3DModelLayerStageState>(
    () => ({
      resetKey,
      stage: 0,
    }),
  );
  const stage = stageState.stage;

  useEffect(() => {
    if (
      stageState.resetKey === resetKey &&
      stageState.stage >= VIEWPORT_3D_MODEL_LAYER_FINAL_STAGE
    ) {
      return undefined;
    }
    if (typeof window === "undefined") return undefined;

    let cancelled = false;
    // idle-audit-allow-one-shot-raf: mount the next model-layer stage after the current demand frame.
    const frameId = window.requestAnimationFrame(() => {
      if (cancelled) return;
      if (stageState.resetKey !== resetKey) {
        const transition = resolveNextViewport3DModelLayerStageState({
          current: stageState,
          hasCompatibleContent,
          nextResetKey: resetKey,
        });
        if (transition.didReset) {
          tracker.recordDirtyFrame("model-layer-stage-reset");
        }
        setStageState(transition.next);
        invalidate();
        return;
      }

      tracker.recordDirtyFrame("model-layer-stage");
      setStageState((current) => {
        const currentStage =
          current.resetKey === resetKey ? current.stage : 0;
        return {
          resetKey,
          stage: resolveNextViewport3DModelLayerStage(currentStage),
        };
      });
      invalidate();
    });

    return () => {
      cancelled = true;
      window.cancelAnimationFrame(frameId);
    };
  }, [hasCompatibleContent, invalidate, resetKey, stageState, tracker]);

  return stage;
}

function Viewport3DProjectionStack({
  bounds,
  cameraFov = DEFAULT_VIEWPORT_3D_CAMERA_FOV_DEGREES,
  cameraClip,
  cameraGestureRef,
  cameraState,
  fitRevision,
  fitSelectionBounds,
  onCameraChange,
  orthographicCameraFrame,
  orthographicCameraRef,
  perspectiveCameraRef,
  resetCameraRevision,
  tracker,
}: Pick<
  Viewport3DSceneProps,
  | "bounds"
  | "cameraFov"
  | "cameraState"
  | "fitRevision"
  | "onCameraChange"
  | "resetCameraRevision"
  | "tracker"
> & {
  cameraClip: Viewport3DCameraClip;
  cameraGestureRef: ReturnType<typeof createViewport3DCameraGestureRef>;
  fitSelectionBounds: Viewport3DBounds | null;
  orthographicCameraFrame: Viewport3DOrthographicCameraFrame;
  orthographicCameraRef: RefObject<ThreeOrthographicCamera | null>;
  perspectiveCameraRef: RefObject<ThreePerspectiveCamera | null>;
}) {
  return (
    <>
      <OrthographicCamera
        key="viewport-3d-orthographic-camera"
        ref={orthographicCameraRef}
        bottom={orthographicCameraFrame.bottom}
        left={orthographicCameraFrame.left}
        near={cameraClip.near}
        far={cameraClip.far}
        right={orthographicCameraFrame.right}
        top={orthographicCameraFrame.top}
        up={VIEWPORT_3D_WORLD_UP}
        zoom={orthographicCameraFrame.zoom}
      />
      <PerspectiveCamera
        key="viewport-3d-perspective-camera"
        ref={perspectiveCameraRef}
        far={cameraClip.far}
        fov={cameraFov}
        near={cameraClip.near}
        up={VIEWPORT_3D_WORLD_UP}
      />
      <CameraController
        bounds={bounds}
        cameraGestureRef={cameraGestureRef}
        cameraState={cameraState}
        fitRevision={fitRevision}
        fitSelectionBounds={fitSelectionBounds}
        onCameraChange={onCameraChange}
        resetCameraRevision={resetCameraRevision}
        tracker={tracker}
      />
    </>
  );
}

function Viewport3DOverlayLayerStack({
  hudViewCubeVisible,
  hudHslVisible,
  airboxSettings,
  bounds,
  cameraProjection,
  cameraState,
  clip,
  clipFrameRotationDegrees,
  clipIntersectionMarkers,
  colors,
  crossSectionFrameClip,
  crossSectionFrameRotationDegrees,
  planarMonitorFramePreview,
  dimensionFrameAnnotation,
  dimensionFrameDensity,
  dimensionFrameMode,
  fdmAirboxPassPlan,
  fdmDomain,
  fdmMultilayerAirboxAuthoredBounds,
  fdmMultilayerAirboxView,
  fdmUniverseOutsideSupport,
  fdmSettings,
  materialProfile,
  onSelectDomain,
  onSelectFdmTarget,
  onSelectFdmUniverseOutsideSupport,
  onSelectPlanarMonitor,
  cadPickingActive,
  onPlanarHandleGestureActiveChange,
  scaleLabelsVisible,
  scaleUnitMode,
  selectionBounds,
  tracker,
}: { onPlanarHandleGestureActiveChange?: (active: boolean) => void } & Pick<
  Viewport3DSceneProps,
  | "airboxSettings"
  | "bounds"
  | "cameraProjection"
  | "cameraState"
  | "clip"
  | "clipFrameRotationDegrees"
  | "clipIntersectionMarkers"
  | "colors"
  | "crossSectionFrameClip"
  | "crossSectionFrameRotationDegrees"
  | "planarMonitorFramePreview"
  | "dimensionFrameAnnotation"
  | "dimensionFrameDensity"
  | "dimensionFrameMode"
  | "fdmAirboxPassPlan"
  | "fdmDomain"
  | "fdmMultilayerAirboxAuthoredBounds"
  | "fdmMultilayerAirboxView"
  | "fdmUniverseOutsideSupport"
  | "fdmSettings"
  | "onSelectDomain"
  | "onSelectFdmTarget"
  | "onSelectFdmUniverseOutsideSupport"
  | "onSelectPlanarMonitor"
  | "cadPickingActive"
  | "scaleLabelsVisible"
  | "scaleUnitMode"
  | "selectionBounds"
  | "tracker"
> & {
  materialProfile: ReturnType<typeof resolveViewport3DMaterialProfile>;
  hudViewCubeVisible: boolean;
  hudHslVisible: boolean;
}) {
  const appearance = useViewport3DAppearance();
  const reservedHudRegions = useViewportHudRegions(hudViewCubeVisible, hudHslVisible);
  if (!viewport3DOverlayLayersEnabledFromBrowserConfig()) return null;

  return (
    <>
      {viewport3DClipLayersEnabledFromBrowserConfig() && clip?.enabled ? (
        <ClipPlaneLayer
          bounds={bounds}
          clip={clip}
          frameRotationDegrees={clipFrameRotationDegrees}
          intersectionMarkers={clipIntersectionMarkers}
          colors={colors}
          tracker={tracker}
        />
      ) : null}
      {viewport3DClipLayersEnabledFromBrowserConfig() &&
      crossSectionFrameClip?.enabled &&
      !clip?.enabled &&
      !planarMonitorFramePreview ? (
        <ClipPlaneFramePreviewLayer
          bounds={bounds}
          clip={crossSectionFrameClip}
          colors={colors}
          frameRotationDegrees={crossSectionFrameRotationDegrees}
          tracker={tracker}
        />
      ) : null}
      {viewport3DClipLayersEnabledFromBrowserConfig() &&
      planarMonitorFramePreview &&
      !clip?.enabled ? (
        <>
          <PlanarMonitorFramePreviewLayer
            colors={colors}
            onSelect={onSelectPlanarMonitor}
            preview={planarMonitorFramePreview}
            tracker={tracker}
          />
          {!cadPickingActive && (
            <>
              <PlanarMonitorNormalHandle
                colors={colors}
                onGestureActiveChange={onPlanarHandleGestureActiveChange}
                preview={planarMonitorFramePreview}
              />
              <PlanarMonitorRotationRings
                colors={colors}
                onGestureActiveChange={onPlanarHandleGestureActiveChange}
                preview={planarMonitorFramePreview}
              />
            </>
          )}
        </>
      ) : null}
      {!cadPickingActive && <PlanarMonitorFacePicker />}
      {viewport3DBoundsLayersEnabledFromBrowserConfig() ? (
        <>
          <DomainBoxLayer
            bounds={
              fdmUniverseOutsideSupport?.magneticSupportBounds ??
              fdmDomain?.bounds ??
              bounds
            }
            boundsOpacityPercent={fdmSettings.boundsOpacityPercent}
            boundsVisible={fdmSettings.boundsVisible}
            colors={colors}
            onSelectDomain={onSelectDomain}
          />
          <FdmUniverseOutsideSupportLayer
            colors={colors}
            model={
              fdmAirboxPassPlan.needsExtentOverlay
                ? fdmUniverseOutsideSupport
                : null
            }
            onSelect={onSelectFdmUniverseOutsideSupport}
            settings={airboxSettings}
            tracker={tracker}
          />
          <FdmMultilayerAirboxBoundsLayer
            authoredSettings={airboxSettings}
            authoredUniverseBounds={fdmMultilayerAirboxAuthoredBounds}
            colors={colors}
            onSelect={() => {
              onSelectFdmTarget(
                fdmMultilayerAirboxView?.target ?? AIRBOX_VISUALIZATION_TARGET,
              );
            }}
            tracker={tracker}
            view={fdmMultilayerAirboxView}
          />
          <SelectionHighlightLayer
            bounds={selectionBounds}
            colors={colors}
            materialProfile={materialProfile}
            tracker={tracker}
          />
        </>
      ) : null}
      {viewport3DDimensionFrameEnabledFromBrowserConfig() &&
      hasMeaningfulDimensionFrameBounds(bounds) ? (
        <DimensionFrameLayer
          annotation={dimensionFrameAnnotation}
          originMode={appearance.dimensionOrigin}
          gridOpacity={appearance.gridOpacity}
          reservedHudRegions={reservedHudRegions}
          bounds={bounds}
          cameraProjection={cameraProjection}
          cameraState={cameraState}
          colors={colors}
          density={dimensionFrameDensity}
          labelsVisible={
            scaleLabelsVisible &&
            viewport3DDimensionFrameLabelsEnabledFromBrowserConfig()
          }
          majorLinesVisible={
            viewport3DDimensionFrameLinesEnabledFromBrowserConfig() &&
            viewport3DDimensionFrameMajorLinesEnabledFromBrowserConfig()
          }
          materialProfile={materialProfile}
          mode={dimensionFrameMode}
          minorLinesVisible={
            viewport3DDimensionFrameLinesEnabledFromBrowserConfig() &&
            viewport3DDimensionFrameMinorLinesEnabledFromBrowserConfig()
          }
          tracker={tracker}
          unitMode={scaleUnitMode}
        />
      ) : null}
    </>
  );
}

export function hasActiveViewport3DFemFieldData(
  fieldModel: Viewport3DFieldRenderModel | null | undefined,
): boolean {
  if (!fieldModel) return false;
  if (fieldModel.analysisOverlayActive) return true;
  if (fieldModel.scalarColors) return true;
  if (fieldModel.fullVectorSegments?.length) return true;
  for (const entry of fieldModel.scalarColorsByMode.values()) {
    if (entry) return true;
  }
  for (const partModes of fieldModel.scalarColorsByPartAndMode.values()) {
    for (const entry of partModes.values()) {
      if (entry) return true;
    }
  }
  if (fieldModel.partVectorSegments) {
    for (const segments of fieldModel.partVectorSegments.values()) {
      if (segments?.length) return true;
    }
  }
  for (const pass of fieldModel.targetPasses.values()) {
    if (
      pass.surface?.scalarColors ||
      pass.vectors?.segments?.length ||
      pass.vectors?.complexGlyphs
    ) {
      return true;
    }
  }
  return false;
}

export function suppressVisualizationSettingsForLiveTextureEdit(
  settings: VisualizationTargetSettings,
  objectId: string | null | undefined,
  liveEditingTextureObjectId: string | null,
): VisualizationTargetSettings {
  if (
    !liveEditingTextureObjectId ||
    !objectId ||
    objectId !== liveEditingTextureObjectId
  ) {
    return settings;
  }
  if (!settings.shaderVisible && !settings.vectorsVisible) {
    return settings;
  }
  return {
    ...settings,
    shaderVisible: false,
    vectorsVisible: false,
  };
}

export function resolveViewport3DLiveFieldCoveredObjectIds({
  fdmCuboidLayerEnabled,
  fdmNativeLayerViews,
  fdmTargetViews,
  fieldModel,
  primitiveModel,
  savedViewportActive,
}: {
  fdmCuboidLayerEnabled: boolean;
  fdmNativeLayerViews: readonly FdmNativeLayerRenderView[];
  fdmTargetViews: readonly Viewport3DFdmTargetRenderView[];
  fieldModel: Viewport3DFieldRenderModel | null | undefined;
  primitiveModel: Viewport3DPrimitiveRenderModel | null | undefined;
  savedViewportActive: boolean;
}): ReadonlySet<string> {
  const ids = new Set<string>();
  if (savedViewportActive) return ids;

  // FDM cuboid lane: collect objects from quantitative target/native-layer views.
  if (fdmCuboidLayerEnabled) {
    for (const view of fdmTargetViews) {
      if (view.surfaceColors || view.vectorSegments?.length) {
        if (
          view.ownerTarget.kind === "object" &&
          view.ownerTarget.id.startsWith("object:")
        ) {
          ids.add(view.ownerTarget.id.slice("object:".length));
        }
      }
    }
    for (const view of fdmNativeLayerViews) {
      if (
        (view.surfaceColors && view.model && view.model.count > 0) ||
        Boolean(view.vectorSegments?.length)
      ) {
        ids.add(view.domain.objectId);
      }
    }
  }

  // FEM lane: only cover objects when fieldModel actually carries live field
  // colors or an active analysis overlay (an empty shell must not suppress
  // authored magnetization overlays).
  if (primitiveModel && hasActiveViewport3DFemFieldData(fieldModel)) {
    for (const obj of primitiveModel.objects) {
      ids.add(obj.objectId);
    }
  }

  return ids;
}

function visibleFdmSurface(settings: VisualizationTargetSettings): boolean {
  return settings.visible && settings.shaderVisible && settings.surfaceOpacityPercent > 0;
}

function fdmTargetObjectId(view: Viewport3DFdmTargetRenderView): string | null {
  const owner = view.ownerTarget;
  return owner.kind === "object" && owner.id.startsWith("object:")
    ? owner.id.slice("object:".length)
    : null;
}

function fdmTargetSurfaceOrdinals(view: Viewport3DFdmTargetRenderView): Uint32Array {
  return resolveFdmCuboidGeometryScopeInstanceOrdinals(
    view.settings.geometryScope,
    view.instanceOrdinals,
    view.surfaceInstanceOrdinals,
  ) ?? view.instanceOrdinals;
}

export function resolveViewport3DFdmSurfaceObjectIds(
  nativeViews: readonly FdmNativeLayerRenderView[],
  targetViews: readonly Viewport3DFdmTargetRenderView[],
): ReadonlySet<string> {
  const ids = new Set<string>();
  for (const view of nativeViews) {
    if (view.model && view.model.count > 0 && visibleFdmSurface(view.settings)) {
      ids.add(view.domain.objectId);
    }
  }
  for (const view of targetViews) {
    const objectId = fdmTargetObjectId(view);
    if (objectId && visibleFdmSurface(view.settings) && fdmTargetSurfaceOrdinals(view).length) {
      ids.add(objectId);
    }
  }
  return ids;
}

export function resolveViewport3DFdmTextureColors({
  binding,
  model,
  objectId,
  ordinals,
  settings,
  surfaceColors,
  textureModel,
}: {
  binding: TextureInspectorDraftBinding | null;
  model: FdmCuboidInstanceModel | null;
  objectId: string | null;
  ordinals?: Uint32Array;
  settings: VisualizationTargetSettings;
  surfaceColors: ScalarColorBuffer | null;
  textureModel: Viewport3DTextureTransformModel;
}): ScalarColorBuffer | null {
  if (
    !objectId || !visibleFdmSurface(settings) ||
    resolveCanonicalQuantityId(settings.activeQuantityId) !== "m" ||
    settings.surfaceColorSource !== "orientation" || settings.shaderColorMode !== "orientation"
  ) {
    return surfaceColors;
  }
  const liveBinding = binding?.previewDraft && binding.target.objectId === objectId &&
    binding.draft.sourceMode !== "field-file" ? binding : null;
  if (!liveBinding && (surfaceColors || !textureModel.hasAuthoredMagnetization(objectId))) {
    return surfaceColors;
  }
  const positionsWorld = buildFdmPointPositions(model, "full", ordinals);
  if (!positionsWorld) return surfaceColors;
  const colors = textureModel.sampleSurfaceColors({ liveBinding, objectId, positionsWorld });
  return colors
    ? { colors, colorMode: "orientation", quantityId: "m", range: { min: -1, max: 1 } }
    : surfaceColors;
}

export function resolveViewport3DRealizedFdmObjectIds({
  fdmNativeLayerViews,
  fdmTargetViews,
}: {
  fdmNativeLayerViews: readonly FdmNativeLayerRenderView[];
  fdmTargetViews: readonly Viewport3DFdmTargetRenderView[];
}): ReadonlySet<string> {
  const objectIds = new Set(
    fdmTargetViews.flatMap((view) =>
      view.ownerTarget.kind === "object" &&
      view.ownerTarget.id.startsWith("object:")
        ? [view.ownerTarget.id.slice("object:".length)]
        : [],
    ),
  );
  for (const view of fdmNativeLayerViews) {
    // The layout can arrive before the asynchronous native cuboid build. Keep
    // the primitive preview until the replacement has a non-empty model to
    // render; otherwise the primitive disappears during the build handoff.
    // Once the user hides the layer or switches to vectors-only (Surface/
    // Wireframe/Points all off), the native layer still owns this object so
    // turning Surface off does not pop the authored primitive/texture back in.
    const surfaceGeometryRequested = view.settings
      ? view.settings.visible &&
        (view.settings.shaderVisible ||
          view.settings.wireframeVisible ||
          view.settings.pointsVisible)
      : true;
    if (
      (view.model && view.model.count > 0) ||
      Boolean(view.vectorSegments?.length) ||
      !surfaceGeometryRequested
    ) {
      objectIds.add(view.domain.objectId);
    }
  }
  return objectIds;
}

/**
 * Returns object IDs whose realized FEM mesh part is currently rendering a visible
 * surface (so AuthoredMagnetizationPersistentSurface yields without leaving bodies
 * invisible in field-free Geometry mode where effective part shaderVisible is false).
 */
export function resolveViewport3DFemSurfaceObjectIds({
  enabled,
  getPartSettings,
  primitiveModel,
  topologyFreshness,
  topologyModel,
}: {
  enabled: boolean;
  getPartSettings: (part: Viewport3DMeshPart) => VisualizationTargetSettings;
  primitiveModel: Viewport3DPrimitiveRenderModel | null;
  topologyFreshness: Viewport3DTopologyFreshness;
  topologyModel: Viewport3DTopologyRenderModel<Viewport3DMeshPart> | null;
}): ReadonlySet<string> | undefined {
  if (
    !enabled ||
    topologyFreshness !== "current" ||
    !topologyModel?.magneticParts?.length ||
    !primitiveModel?.objects.length
  ) {
    return undefined;
  }
  const ids = new Set<string>();
  for (const object of primitiveModel.objects) {
    const candidateIds = [
      object.objectId,
      object.objectId.endsWith("_geom")
        ? object.objectId.slice(0, -5)
        : `${object.objectId}_geom`,
    ];
    const hasRenderableFemSurface = topologyModel.magneticParts.some((partModel) => {
      if ((partModel.surfaceIndices?.length ?? 0) < 3) return false;
      if (
        !candidateIds.some(
          (id) => id === partModel.part.object_id || id === partModel.part.geometry_id,
        )
      ) {
        return false;
      }
      const partSettings = getPartSettings(partModel.part);
      return partSettings.visible && partSettings.shaderVisible;
    });
    if (hasRenderableFemSurface) {
      ids.add(object.objectId);
    }
  }
  return ids.size > 0 ? ids : undefined;
}

/** A manifest alone does not establish that replacement geometry can render. */
export function resolveViewport3DRealizedTopologyObjectIds({
  enabled,
  committedParts,
  primitiveModel,
  topologyModel,
  topologyFreshness,
}: {
  enabled: boolean;
  committedParts: ReadonlySet<Viewport3DTopologyPartRenderModel<Viewport3DMeshPart>>;
  primitiveModel: Viewport3DPrimitiveRenderModel | null;
  topologyModel: Viewport3DTopologyRenderModel<Viewport3DMeshPart> | null;
  topologyFreshness: Viewport3DTopologyFreshness;
}): ReadonlySet<string> {
  const ids = new Set<string>();
  if (!enabled || topologyFreshness !== "current" || !topologyModel?.positions.length) return ids;
  for (const object of primitiveModel?.objects ?? []) {
    if (object.meshState !== "mesh-ready") continue;
    const aliases = new Set([object.objectId, object.objectId.endsWith("_geom")
      ? object.objectId.slice(0, -5) : object.objectId + "_geom"]);
    const parts = topologyModel.magneticParts.filter(({ part }) =>
      (part.object_id != null && aliases.has(part.object_id)) ||
      (part.geometry_id != null && aliases.has(part.geometry_id)),
    );
    if (parts.length > 0 && parts.every((part) => committedParts.has(part) && (part.surfaceIndices?.length ?? 0) >= 3)) {
      ids.add(object.objectId);
    }
  }
  return ids;
}

function Viewport3DModelLayerStack({
  adoptionRegistry,
  sessionIdentity,
  airboxSettings,
  bounds,
  clip,
  colors,
  fallbackSettings,
  fdmDomain,
  fdmAirboxPassPlan,
  fdmAirboxFieldVector,
  fdmAirboxInstanceModel,
  fdmAirboxVectorGlyphColors,
  fdmAirboxVectorBuildReference,
  fdmAirboxVectorSegments,
  fdmMultilayerAirboxView,
  fdmLaneActive,
  fdmNativeLayerViews: rawFdmNativeLayerViews,
  fdmTargetViews: rawFdmTargetViews,
  fieldModel,
  hysteresisReplayGlyphModel,
  getObjectSettings,
  getPartSettings,
  inspectEnabled,
  magnetizationTexturePreviews,
  mechanicalDisplacementField,
  materialProfile,
  meshQualityColors,
  meshQualityOverlayVisible,
  modeCompositionFieldLayers,
  modeCompositionId,
  modeCompositionPhaseUniformByLayerId,
  meshRegionOverlayParts,
  meshRegionOverlays,
  periodicOverlayModel,
  meshSizeHighlightModel,
  onInspectClear,
  onInspectSample,
  onMoveCommit,
  onTransformPatchCommit,
  onBeginGesture,
  moveToolObjectId,
  moveDraftResetRevision,
  onMoveGestureActiveChange,
  onSelectDomain,
  onSelectFdmTarget,
  onSelectFdmUniverseOutsideSupport,
  onSelectFdmCell,
  onSelectObject,
  onSelectPart,
  onSelectRegion,
  cadPickingActive,
  primitiveModel,
  regionOverlayMode,
  regionOverlays,
  selectedObjectId,
  selectedOperandId,
  selectedRegionId,
  selectionBounds,
  textureTransformModel,
  topologyFreshness,
  topology,
  topologyModel,
  topologyRevision,
  tracker,
  vectorColorMode,
  vectorScale,
  vectorStyle,
  visualizationRevision,
  fdmCuboidLayerEnabled,
  sceneLayersEnabled,
  savedViewportActive,
  stageVisibility,
  meshReadyFallbackObjectIds,
  onRenderableMeshPartChange,
}: Pick<
  Viewport3DSceneProps,
  | "adoptionRegistry"
  | "sessionIdentity"
  | "airboxSettings"
  | "bounds"
  | "clip"
  | "colors"
  | "fallbackSettings"
  | "fdmDomain"
  | "fdmAirboxPassPlan"
  | "fdmAirboxFieldVector"
  | "fdmAirboxInstanceModel"
  | "fdmAirboxVectorGlyphColors"
  | "fdmAirboxVectorBuildReference"
  | "fdmAirboxVectorSegments"
  | "fdmMultilayerAirboxView"
  | "fdmLaneActive"
  | "fdmNativeLayerViews"
  | "fdmTargetViews"
  | "fieldModel"
  | "getObjectSettings"
  | "getPartSettings"
  | "hysteresisReplayGlyphModel"
  | "magnetizationTexturePreviews"
  | "mechanicalDisplacementField"
  | "meshQualityColors"
  | "meshQualityOverlayVisible"
  | "modeCompositionFieldLayers"
  | "modeCompositionId"
  | "modeCompositionPhaseUniformByLayerId"
  | "meshRegionOverlayParts"
  | "meshRegionOverlays"
  | "periodicOverlayModel"
  | "meshSizeHighlightModel"
  | "inspectEnabled"
  | "onInspectClear"
  | "onInspectSample"
  | "onMoveCommit"
  | "onTransformPatchCommit"
  | "selectedOperandId"
  | "onBeginGesture"
  | "onMoveGestureActiveChange"
  | "moveToolObjectId"
  | "moveDraftResetRevision"
  | "onSelectDomain"
  | "onSelectFdmTarget"
  | "onSelectFdmUniverseOutsideSupport"
  | "onSelectFdmCell"
  | "onSelectObject"
  | "onSelectPart"
  | "onSelectRegion"
  | "cadPickingActive"
  | "primitiveModel"
  | "regionOverlayMode"
  | "regionOverlays"
  | "selectedObjectId"
  | "selectedRegionId"
  | "selectionBounds"
  | "textureTransformModel"
  | "topology"
  | "topologyFreshness"
  | "topologyModel"
  | "topologyRevision"
  | "tracker"
  | "vectorColorMode"
  | "vectorScale"
  | "vectorStyle"
  | "visualizationRevision"
> & {
  meshReadyFallbackObjectIds: ReadonlySet<string>;
  onRenderableMeshPartChange: (
    renderableGeometryKey: string,
    ready: boolean,
  ) => void;
  fdmCuboidLayerEnabled: boolean;
  materialProfile: ReturnType<typeof resolveViewport3DMaterialProfile>;
  savedViewportActive: boolean;
  sceneLayersEnabled: boolean;
  stageVisibility: Viewport3DModelLayerStageVisibility;
}) {
  const hasMeshBackedRegionOverlays = meshRegionOverlays.length > 0;
  const overlayLayersEnabled = viewport3DOverlayLayersEnabledFromBrowserConfig();
  const realizedRegionOverlaysVisible =
    regionOverlayModeShowsRealized(
      regionOverlayMode,
      hasMeshBackedRegionOverlays,
    ) &&
    stageVisibility.realizedRegionOverlays &&
    overlayLayersEnabled;
  const realizedRegionOverlayModels = useViewport3DRegionOverlayModels({
    enabled: realizedRegionOverlaysVisible,
    magneticParts: meshRegionOverlayParts,
    regions: meshRegionOverlays,
    selectedObjectId,
    selectedRegionId,
    topology,
    topologyRevision,
  });
  const realizedRegionOverlayBuildStatus = realizedRegionOverlaysVisible
    ? realizedRegionOverlayModels.status
    : "disabled";

  const [committedTopologyParts, setCommittedTopologyParts] = useState<
    ReadonlySet<Viewport3DTopologyPartRenderModel<Viewport3DMeshPart>>
  >(() => new Set());
  const onTopologyGeometryReady = useCallback((
    part: Viewport3DTopologyPartRenderModel<Viewport3DMeshPart>, ready: boolean,
  ) => {
    setCommittedTopologyParts((previous) => {
      if (previous.has(part) === ready) return previous;
      const next = new Set(previous);
      if (ready) next.add(part);
      else next.delete(part);
      return next;
    });
  }, []);
  const topologyLayerEnabled = !savedViewportActive && !fdmLaneActive &&
    viewport3DTopologyMeshLayerEnabledFromBrowserConfig();
  const activeLiveTextureSurfaceKey = useSyncExternalStore(
    subscribeTextureDraftBridge,
    getActiveLiveTextureSurfaceKey,
    getActiveLiveTextureSurfaceKey,
  );
  const liveEditingTextureObjectId =
    !savedViewportActive &&
    activeLiveTextureSurfaceKey &&
    activeLiveTextureSurfaceKey !== "__selected__"
      ? activeLiveTextureSurfaceKey
      : null;

  // When an analytical live Magnetic Texture draft is open on an object,
  // suppress stale discretized FDM/FEM surfaces and vectors on that object so
  // ONLY the live texture surface preview + live texture vectors render (keeping
  // GPU buffers mounted for zero-cost restore when editing ends).
  const fdmNativeLayerViews = useMemo(
    () =>
      !liveEditingTextureObjectId
        ? rawFdmNativeLayerViews
        : rawFdmNativeLayerViews.map((view) =>
            view.domain.objectId === liveEditingTextureObjectId
              ? {
                  ...view,
                  settings: suppressVisualizationSettingsForLiveTextureEdit(
                    view.settings,
                    view.domain.objectId,
                    liveEditingTextureObjectId,
                  ),
                }
              : view,
          ),
    [liveEditingTextureObjectId, rawFdmNativeLayerViews],
  );
  const fdmTargetViews = useMemo(
    () => {
      const adjusted = !liveEditingTextureObjectId
        ? rawFdmTargetViews
        : rawFdmTargetViews.map((view) => {
            const targetObjectId =
              view.ownerTarget.kind === "object" &&
              view.ownerTarget.id.startsWith("object:")
                ? view.ownerTarget.id.slice("object:".length)
                : null;
            return targetObjectId === liveEditingTextureObjectId
              ? {
                  ...view,
                  settings: suppressVisualizationSettingsForLiveTextureEdit(
                    view.settings,
                    targetObjectId,
                    liveEditingTextureObjectId,
                  ),
                }
              : view;
          });
      return partitionRenderedFdmTargetViews(adjusted);
    },
    [liveEditingTextureObjectId, rawFdmTargetViews],
  );
  const effectiveGetPartSettings = useCallback(
    (part: Viewport3DMeshPart) =>
      suppressVisualizationSettingsForLiveTextureEdit(
        getPartSettings(part),
        visualizationObjectIdForMeshPartLike(part),
        liveEditingTextureObjectId,
      ),
    [getPartSettings, liveEditingTextureObjectId],
  );

  const realizedObjectIds = useMemo(() => {
    const ids = new Set(resolveViewport3DRealizedTopologyObjectIds({
      enabled: topologyLayerEnabled && stageVisibility.baseGeometry,
      committedParts: committedTopologyParts,
      primitiveModel,
      topologyModel,
      topologyFreshness,
    }));
    if (fdmCuboidLayerEnabled && stageVisibility.baseGeometry) {
      for (const id of resolveViewport3DRealizedFdmObjectIds({
        fdmNativeLayerViews: rawFdmNativeLayerViews,
        fdmTargetViews: rawFdmTargetViews,
      })) ids.add(id);
    }
    return ids;
  }, [committedTopologyParts, topologyLayerEnabled, stageVisibility.baseGeometry, primitiveModel, topologyModel,
    topologyFreshness, fdmCuboidLayerEnabled, rawFdmNativeLayerViews, rawFdmTargetViews]);

  // Set of objectIds currently covered by an active live discretized solver field.
  // Used by Viewport3DTextureTransformLayer to suppress the static authored
  // magnetization overlay when live simulation results are being rendered.
  const liveFieldCoveredObjectIds = useMemo(
    () =>
      resolveViewport3DLiveFieldCoveredObjectIds({
        fdmCuboidLayerEnabled,
        fdmNativeLayerViews: rawFdmNativeLayerViews,
        fdmTargetViews: rawFdmTargetViews,
        fieldModel,
        primitiveModel,
        savedViewportActive,
      }),
    [fdmCuboidLayerEnabled, rawFdmTargetViews, rawFdmNativeLayerViews, fieldModel, savedViewportActive, primitiveModel],
  );

  const textureBinding = useSyncExternalStore(
    subscribeTextureDraftBridge,
    () => getTextureDraftBridgeSnapshot().activeBinding,
    () => null,
  );
  const stagedMeshQualityOverlayVisible =
    stageVisibility.fieldDrivenLayers && meshQualityOverlayVisible;
  const activeQualityHeatmapVisible =
    stagedMeshQualityOverlayVisible && Boolean(meshQualityColors);
  const showFdmSurfaces = fdmCuboidLayerEnabled && stageVisibility.baseGeometry && !savedViewportActive;
  const fdmSurfaceObjectIds = useMemo(() => showFdmSurfaces
    ? resolveViewport3DFdmSurfaceObjectIds(fdmNativeLayerViews, fdmTargetViews)
    : undefined,
  [showFdmSurfaces, fdmNativeLayerViews, fdmTargetViews]);
  const femSurfaceObjectIds = useMemo(
    () =>
      resolveViewport3DFemSurfaceObjectIds({
        enabled: topologyLayerEnabled,
        getPartSettings: effectiveGetPartSettings,
        primitiveModel,
        topologyFreshness,
        topologyModel,
      }),
    [
      effectiveGetPartSettings,
      primitiveModel,
      topologyFreshness,
      topologyLayerEnabled,
      topologyModel,
    ],
  );
  const authoredTextureSurfaceObjectIds = useMemo(
    () =>
      resolveActiveAuthoredTextureSurfaceObjectIds({
        activeLiveSurfaceKey: activeLiveTextureSurfaceKey,
        fdmSurfaceObjectIds,
        femSurfaceObjectIds,
        getObjectSettings,
        liveFieldCoveredObjectIds,
        meshQualityOverlayVisible: activeQualityHeatmapVisible,
        primitiveModel,
        savedViewportActive,
        selectedObjectId,
        textureTransformModel,
      }),
    [
      activeLiveTextureSurfaceKey,
      activeQualityHeatmapVisible,
      fdmSurfaceObjectIds,
      femSurfaceObjectIds,
      getObjectSettings,
      liveFieldCoveredObjectIds,
      primitiveModel,
      savedViewportActive,
      selectedObjectId,
      textureTransformModel,
    ],
  );
  const fdmTextureColors = useMemo(() => {
    const colorsByTarget = new Map<string, ScalarColorBuffer | null>();
    if (!showFdmSurfaces) return colorsByTarget;
    for (const view of fdmNativeLayerViews) {
      colorsByTarget.set(view.target.id, resolveViewport3DFdmTextureColors({
        binding: textureBinding, model: view.model, objectId: view.domain.objectId,
        settings: view.settings, surfaceColors: view.surfaceColors, textureModel: textureTransformModel,
      }));
    }
    for (const view of fdmTargetViews) {
      colorsByTarget.set(view.target.id, resolveViewport3DFdmTextureColors({
        binding: textureBinding, model: view.sourceModel, objectId: fdmTargetObjectId(view),
        ordinals: fdmTargetSurfaceOrdinals(view), settings: view.settings,
        surfaceColors: view.surfaceColors, textureModel: textureTransformModel,
      }));
    }
    return colorsByTarget;
  }, [showFdmSurfaces, fdmNativeLayerViews, fdmTargetViews, textureBinding, textureTransformModel]);
  const { trim: trimState, dynamicCameraPeel: peelState } =
    useViewport3DTrimAndPeelState();
  const globalClipActive = Boolean(clip?.enabled);
  const fdmTargetTrimById = useMemo(() => {
    const map = new Map<
      string,
      { cutOpen: boolean; peelActive: boolean; peelAlphaActive: boolean; trimActive: boolean }
    >();
    for (const view of fdmTargetViews) {
      const resolved = isTargetAffectedByViewport3DTrim({
        objectId: fdmTargetObjectId(view),
        peel: peelState,
        selectedObjectId,
        trim: trimState,
      });
      const sealedByFdmCap = Boolean(
        resolved.trimActive &&
          trimState.showCap &&
          view.sourceModel.boundaryCoverage !== "sampled" &&
          !resolved.peelActive,
      );
      map.set(view.target.id, {
        ...resolved,
        cutOpen:
          globalClipActive ||
          resolved.peelActive ||
          (resolved.trimActive && !sealedByFdmCap),
        peelAlphaActive: resolved.peelActive && peelState.style === "alpha",
      });
    }
    return map;
  }, [fdmTargetViews, globalClipActive, peelState, selectedObjectId, trimState]);

  if (!sceneLayersEnabled) return null;

  const authoredRegionOverlaysVisible = resolveAuthoredRegionOverlayVisibility({
    hasMeshBackedRegionOverlays,
    overlayLayersEnabled,
    realizedBuildStatus: realizedRegionOverlayBuildStatus,
    regionOverlayMode,
    stageVisible: stageVisibility.authoredRegionOverlays,
  });
  const fdmAirboxMeshSettings = fdmLaneActive && airboxSettings
    ? {
        ...airboxSettings,
        boundsVisible: false,
        shaderVisible: false,
      }
    : null;

  return (
    <>
      {authoredRegionOverlaysVisible && !cadPickingActive ? (
        <RegionOverlayNativePickingLayer
          onSelectRegion={onSelectRegion}
          regions={regionOverlays}
          selectedObjectId={selectedObjectId}
          selectedRegionId={selectedRegionId}
        />
      ) : null}
      {fdmCuboidLayerEnabled ? (
        <group visible={stageVisibility.baseGeometry}>
          {fdmNativeLayerViews.map((view) => {
            const targetTrim = isTargetAffectedByViewport3DTrim({
              objectId: view.domain.objectId,
              peel: peelState,
              selectedObjectId,
              trim: trimState,
            });
            const sealedByNativeCap = Boolean(
              targetTrim.trimActive &&
                trimState.showCap &&
                view.model?.boundaryCoverage !== "sampled" &&
                !targetTrim.peelActive,
            );
            const nativeCutOpen =
              globalClipActive ||
              targetTrim.peelActive ||
              (targetTrim.trimActive && !sealedByNativeCap);
            return (
              <FdmCuboidLayer
                adoptionRegistry={adoptionRegistry}
                carrierId={view.target.id}
                colors={colors}
                cutOpen={nativeCutOpen}
                peelAlphaActive={targetTrim.peelActive && peelState.style === "alpha"}
                peelApply={targetTrim.peelActive}
                trimApply={targetTrim.trimActive}
                sessionIdentity={sessionIdentity}
                fieldVector={view.fieldVector}
                mechanicalDisplacementField={mechanicalDisplacementField}
                instanceModel={view.model}
                inspectEnabled={false}
                inspectQuantityId={view.settings.activeQuantityId}
                key={view.target.id}
                materialProfile={materialProfile}
                onSelectDomain={onSelectDomain}
                onSelectTarget={() => onSelectFdmTarget(view.target)}
                onSelectFdmCell={undefined}
                onSelectRegion={undefined}
                regionOverlays={EMPTY_REGION_OVERLAYS}
                selectedObjectId={selectedObjectId}
                selectedRegionId={selectedRegionId}
                settings={view.settings}
                surfaceColors={fdmTextureColors.get(view.target.id) ?? view.surfaceColors}
                tracker={tracker}
                vectorBuildReference={view.vectorBuildReference}
                vectorColorMode={view.settings.vectorColorMode ?? vectorColorMode}
                vectorGlyphColors={view.vectorGlyphColors?.colors ?? null}
                vectorSegments={view.vectorSegments}
                vectorStyle={vectorStyle}
              />
            );
          })}
          {fdmMultilayerAirboxView ? (
            <FdmCuboidLayer
              adoptionRegistry={adoptionRegistry}
              carrierId={fdmMultilayerAirboxView.target.id}
              colors={colors}
              cutOpen={
                globalClipActive ||
                (trimState.mode !== "off" && trimState.scope === "scene") ||
                (peelState.enabled && peelState.scope === "scene")
              }
              peelAlphaActive={peelState.enabled && peelState.scope === "scene" && peelState.style === "alpha"}
              peelApply={peelState.enabled && peelState.scope === "scene"}
              trimApply={trimState.mode !== "off" && trimState.scope === "scene"}
              sessionIdentity={sessionIdentity}
              fieldVector={fdmMultilayerAirboxView.fieldVector}
              instanceModel={fdmMultilayerAirboxView.model}
              inspectEnabled={false}
              inspectQuantityId={fdmMultilayerAirboxView.settings.activeQuantityId}
              key={fdmMultilayerAirboxView.target.id}
              materialProfile={materialProfile}
              onSelectDomain={onSelectDomain}
              onSelectTarget={() =>
                onSelectFdmTarget(fdmMultilayerAirboxView.target)
              }
              onSelectFdmCell={undefined}
              onSelectRegion={undefined}
              regionOverlays={EMPTY_REGION_OVERLAYS}
              selectedObjectId={selectedObjectId}
              selectedRegionId={selectedRegionId}
              settings={fdmMultilayerAirboxView.settings}
              surfaceColors={fdmMultilayerAirboxView.surfaceColors}
              tracker={tracker}
              vectorColorMode={fdmMultilayerAirboxView.settings.vectorColorMode}
              vectorGlyphColors={
                fdmMultilayerAirboxView.vectorGlyphColors?.colors ?? null
              }
              vectorSegments={fdmMultilayerAirboxView.vectorSegments}
              vectorBuildReference={
                fdmMultilayerAirboxView.vectorBuildReference
              }
              vectorStyle={vectorStyle}
            />
          ) : null}
          {fdmTargetViews.map((view) => (
            <FdmCuboidLayer
              adoptionRegistry={adoptionRegistry}
              carrierId={view.target.id}
              colors={colors}
              cutOpen={fdmTargetTrimById.get(view.target.id)?.cutOpen ?? false}
              peelAlphaActive={
                fdmTargetTrimById.get(view.target.id)?.peelAlphaActive ?? false
              }
              peelApply={fdmTargetTrimById.get(view.target.id)?.peelActive ?? false}
              trimApply={fdmTargetTrimById.get(view.target.id)?.trimActive ?? false}
              sessionIdentity={sessionIdentity}
              fieldVector={view.fieldVector}
              mechanicalDisplacementField={mechanicalDisplacementField}
              geometryScopeInstanceOrdinals={view.surfaceInstanceOrdinals}
              instanceModel={view.sourceModel}
              instanceOrdinals={view.instanceOrdinals}
              inspectEnabled={inspectEnabled}
              inspectQuantityId={view.settings.activeQuantityId}
              key={view.target.id}
              materialProfile={materialProfile}
              onInspectClear={onInspectClear}
              onInspectSample={onInspectSample}
              onSelectDomain={onSelectDomain}
              onSelectTarget={() => onSelectFdmTarget(view.target)}
              onSelectFdmCell={view.target.kind === "object" && !inspectEnabled ? undefined : onSelectFdmCell}
              onSelectRegion={onSelectRegion}
              regionOverlays={
                authoredRegionOverlaysVisible
                  ? regionOverlays
                  : EMPTY_REGION_OVERLAYS
              }
              selectedObjectId={selectedObjectId}
              selectedRegionId={selectedRegionId}
              settings={view.settings}
              surfaceColors={fdmTextureColors.get(view.target.id) ?? view.surfaceColors}
              tracker={tracker}
              vectorColorMode={vectorColorMode}
              vectorBuildReference={view.vectorBuildReference}
              vectorGlyphColors={view.vectorGlyphColors?.colors ?? null}
              vectorSegments={view.vectorSegments}
              vectorStyle={vectorStyle}
            />
          ))}
        </group>
      ) : null}
      {fdmCuboidLayerEnabled &&
      fdmAirboxPassPlan.needsInactiveCellGeometry && fdmAirboxMeshSettings ? (
        <group visible={stageVisibility.baseGeometry}>
          <FdmCuboidLayer
            adoptionRegistry={adoptionRegistry}
            carrierId="fdm-universe-outside-support"
            colors={colors}
            cutOpen={
              globalClipActive ||
              (trimState.mode !== "off" && trimState.scope === "scene") ||
              (peelState.enabled && peelState.scope === "scene")
            }
            peelAlphaActive={
              peelState.enabled &&
              peelState.scope === "scene" &&
              peelState.style === "alpha"
            }
            peelApply={peelState.enabled && peelState.scope === "scene"}
            trimApply={trimState.mode !== "off" && trimState.scope === "scene"}
            sessionIdentity={sessionIdentity}
            fieldVector={fdmAirboxFieldVector}
            vectorGlyphColors={fdmAirboxVectorGlyphColors?.colors ?? null}
            instanceModel={fdmAirboxInstanceModel}
            inspectEnabled={false}
            inspectQuantityId="m"
            materialProfile={materialProfile}
            onSelectDomain={onSelectFdmUniverseOutsideSupport}
            regionOverlays={EMPTY_REGION_OVERLAYS}
            settings={fdmAirboxMeshSettings}
            surfaceColors={null}
            tracker={tracker}
            vectorColorMode={fdmAirboxMeshSettings.vectorColorMode}
            vectorBuildReference={fdmAirboxVectorBuildReference}
            vectorSegments={fdmAirboxVectorSegments}
            vectorStyle={vectorStyle}
          />
        </group>
      ) : null}
      {!fdmLaneActive &&
      viewport3DAirboxLayerEnabledFromBrowserConfig() ? (
        <group visible={stageVisibility.baseGeometry}>
          <AirboxLayer
            adoptionRegistry={adoptionRegistry}
            colors={colors}
            sessionIdentity={sessionIdentity}
            fieldModel={fieldModel}
            materialProfile={materialProfile}
            onSelectPart={onSelectPart}
            settings={airboxSettings}
            topologyModel={topologyModel}
            topologyFreshness={topologyFreshness}
            tracker={tracker}
            vectorColorMode={vectorColorMode}
            vectorStyle={vectorStyle}
          />
        </group>
      ) : null}
      {stageVisibility.primitiveObjects &&
      viewport3DPrimitiveObjectLayerEnabledFromBrowserConfig() ? (
        <>
          <PrimitiveObjectLayer
            colors={colors}
            cutOpenAll={globalClipActive}
            getObjectSettings={getObjectSettings}
            materialProfile={materialProfile}
            onSelectObject={onSelectObject}
            primitiveModel={primitiveModel}
            meshReadyFallbackObjectIds={meshReadyFallbackObjectIds}
            realizedObjectIds={realizedObjectIds}
            selectedObjectId={selectedObjectId}
            suppressedSolidObjectIds={authoredTextureSurfaceObjectIds}
            tracker={tracker}
          />
          <Array3DInstancedPreviewLayer
            colors={colors}
            primitiveModel={primitiveModel}
            selectedObjectId={selectedObjectId}
            suppressedSolidObjectIds={authoredTextureSurfaceObjectIds}
            tracker={tracker}
          />
          <GhostCutterOverlayLayer
            colors={colors}
            primitiveModel={primitiveModel}
            selectedObjectId={selectedObjectId}
            selectedOperandId={selectedOperandId}
            tracker={tracker}
          />
        </>
      ) : null}
      <Viewport3DMoveToolLayer
        moveDraftResetRevision={moveDraftResetRevision}
        moveToolObjectId={moveToolObjectId}
        onCommit={onMoveCommit}
        onTransformPatchCommit={onTransformPatchCommit}
        onBeginGesture={onBeginGesture}
        onGestureActiveChange={onMoveGestureActiveChange}
        primitiveModel={primitiveModel}
        selectedObjectId={selectedObjectId}
      />
      <Viewport3DTextureTransformLayer
        onGestureActiveChange={onMoveGestureActiveChange}
        onSelectObject={onSelectObject}
        primitiveModel={primitiveModel}
        selectedObjectId={selectedObjectId}
        textureTransformModel={textureTransformModel}
        tracker={tracker}
        savedViewportActive={savedViewportActive}
        getObjectSettings={getObjectSettings}
        liveFieldCoveredObjectIds={liveFieldCoveredObjectIds}
        fdmSurfaceObjectIds={fdmSurfaceObjectIds}
        femSurfaceObjectIds={femSurfaceObjectIds}
        meshQualityOverlayVisible={activeQualityHeatmapVisible}
      />
      <TrimCutawayLayer
        authoredTextureSurfaceObjectIds={authoredTextureSurfaceObjectIds}
        bounds={bounds}
        colors={colors}
        fallbackSettings={fallbackSettings}
        fdmDomain={fdmDomain}
        fdmNativeLayerViews={fdmNativeLayerViews}
        fdmTargetViews={fdmTargetViews}
        fdmTextureColors={fdmTextureColors}
        fieldModel={fieldModel}
        getObjectSettings={getObjectSettings}
        getPartSettings={effectiveGetPartSettings}
        materialProfile={materialProfile}
        mechanicalDisplacementField={mechanicalDisplacementField}
        meshQualityColors={meshQualityColors}
        meshQualityOverlayVisible={stagedMeshQualityOverlayVisible}
        modeCompositionFieldLayers={modeCompositionFieldLayers}
        modeCompositionId={modeCompositionId}
        modeCompositionPhaseUniformByLayerId={modeCompositionPhaseUniformByLayerId}
        onGestureActiveChange={onMoveGestureActiveChange}
        primitiveModel={primitiveModel}
        realizedObjectIds={realizedObjectIds}
        savedViewportActive={savedViewportActive}
        selectedObjectId={selectedObjectId}
        selectionBounds={selectionBounds}
        textureTransformModel={textureTransformModel}
        topology={topology}
        topologyModel={topologyModel}
        tracker={tracker}
      />
      {topologyLayerEnabled ? (
        <group visible={stageVisibility.baseGeometry}>
          <TopologyMeshLayer
            authoredTextureSurfaceObjectIds={authoredTextureSurfaceObjectIds}
            cutOpen={globalClipActive}
            onGeometryReady={onTopologyGeometryReady}
            replacementObjectIds={realizedObjectIds}
            selectedObjectId={selectedObjectId}
            adoptionRegistry={adoptionRegistry}
            colors={colors}
            primitiveModel={primitiveModel}
            sessionIdentity={sessionIdentity}
            fieldModel={fieldModel}
            getPartSettings={effectiveGetPartSettings}
            materialProfile={materialProfile}
            magnetizationTexturePreviews={magnetizationTexturePreviews}
            mechanicalDisplacementField={mechanicalDisplacementField}
            meshQualityColors={meshQualityColors}
            meshQualityOverlayVisible={stagedMeshQualityOverlayVisible}
            modeCompositionFieldLayers={modeCompositionFieldLayers}
            modeCompositionId={modeCompositionId}
            modeCompositionPhaseUniformByLayerId={modeCompositionPhaseUniformByLayerId}
            onSelectPart={onSelectPart}
            onRenderableGeometryChange={onRenderableMeshPartChange}
            renderableGeometryStageVisible={stageVisibility.baseGeometry}
            tracker={tracker}
            topologyFreshness={topologyFreshness}
            topologyModel={topologyModel}
            vectorColorMode={vectorColorMode}
            vectorScale={vectorScale}
            vectorStyle={vectorStyle}
          />
        </group>
      ) : null}
      {realizedRegionOverlaysVisible ? (
        <RegionMeshOverlayLayer
          models={realizedRegionOverlayModels.models}
          onSelectRegion={onSelectRegion}
          selectedObjectId={selectedObjectId}
          targetVisualizationRevision={visualizationRevision}
          topologyRevision={topologyRevision}
          tracker={tracker}
        />
      ) : null}
      <PeriodicPairsOverlayLayer model={periodicOverlayModel} tracker={tracker} />
      {authoredRegionOverlaysVisible ? (
        <RegionOverlayLayer
          onSelectRegion={onSelectRegion}
          regions={regionOverlays}
          selectedObjectId={selectedObjectId}
          selectedRegionId={selectedRegionId}
        />
      ) : null}
      {stageVisibility.meshSizeHighlight &&
      viewport3DMeshSizeHighlightLayerEnabledFromBrowserConfig() ? (
        <MeshSizeHighlightLayer
          colors={colors}
          model={meshSizeHighlightModel}
          tracker={tracker}
        />
      ) : null}
      {stageVisibility.hysteresisReplayGlyphs ? (
        <HysteresisReplayGlyphLayer
          bounds={bounds}
          glyphModel={hysteresisReplayGlyphModel}
          tracker={tracker}
        />
      ) : null}
    </>
  );
}

function RegionOverlayNativePickingLayer({
  onSelectRegion,
  regions,
  selectedObjectId,
  selectedRegionId,
}: {
  onSelectRegion: (selection: RegionOverlaySelection) => void;
  regions: readonly RegionOverlayInput[];
  selectedObjectId: string | null;
  selectedRegionId: string | null;
}) {
  const { camera, gl } = useThree();
  const regionPickModels = useMemo(
    () =>
      buildRegionOverlayModels(regions, {
        selectedObjectId,
        selectedRegionId,
      }),
    [regions, selectedObjectId, selectedRegionId],
  );
  const handleSelectRegion = useEffectEvent(onSelectRegion);

  useEffect(() => {
    if (regionPickModels.length === 0) return undefined;

    const canvas = gl.domElement;
    const pointer = new Vector2();
    const raycaster = new Raycaster();
    const handlePointerDown = (event: PointerEvent) => {
      if (event.button !== 0) return;
      const rect = canvas.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      pointer.set(
        ((event.clientX - rect.left) / rect.width) * 2 - 1,
        -((event.clientY - rect.top) / rect.height) * 2 + 1,
      );
      raycaster.setFromCamera(pointer, camera);
      const pickedRegion = pickRegionOverlayFromRay(
        raycaster.ray,
        regionPickModels,
      );
      if (!pickedRegion) return;

      event.preventDefault();
      event.stopImmediatePropagation();
      handleSelectRegion(pickedRegion);
    };

    canvas.addEventListener("pointerdown", handlePointerDown, { capture: true });
    return () => {
      canvas.removeEventListener("pointerdown", handlePointerDown, {
        capture: true,
      });
    };
  }, [camera, gl, regionPickModels]);

  return null;
}

function Viewport3DInteractionAndHudStack({
  quantitativeDataVisible,
  onCaptureFrameReady,
  bounds,
  cameraGestureRef,
  cameraOrthographicScale,
  cameraProjection,
  cameraState,
  colors,
  hslReferenceVisible,
  onCameraChange,
  onCameraInteractionEnd,
  onCameraInteractionStart,
  orbitDebugStore,
  orbitDebugAngles,
  orbitDebugCommitRevision,
  orbitDebugRevision,
  rotationMode,
  selectedObjectId,
  tracker,
  viewCubeVisible,
  moveGestureActive,
}: Pick<
  Viewport3DSceneProps,
  | "bounds"
  | "cameraOrthographicScale"
  | "cameraProjection"
  | "cameraState"
  | "colors"
  | "hslReferenceVisible"
  | "onCameraChange"
  | "onCameraInteractionEnd"
  | "onCameraInteractionStart"
  | "onCaptureFrameReady"
  | "orbitDebugStore"
  | "orbitDebugAngles"
  | "orbitDebugCommitRevision"
  | "orbitDebugRevision"
  | "rotationMode"
  | "selectedObjectId"
  | "tracker"
  | "viewCubeVisible"
> & {
  cameraGestureRef: ReturnType<typeof createViewport3DCameraGestureRef>;
  moveGestureActive: boolean;
  quantitativeDataVisible: boolean;
}) {
  const textureBridge = useSyncExternalStore(
    subscribeTextureDraftBridge,
    getTextureDraftBridgeSnapshot,
    getTextureDraftBridgeSnapshot,
  );
  const gizmoRotateLocked = isTextureGizmoHandleModeActive(
    textureBridge,
    selectedObjectId,
  );

  return (
    <>
      <OrbitCameraControls
        bounds={bounds}
        cameraGestureRef={cameraGestureRef}
        cameraOrthographicScale={cameraOrthographicScale}
        cameraProjection={cameraProjection}
        cameraState={cameraState}
        orbitDebugAngles={orbitDebugAngles}
        orbitDebugCommitRevision={orbitDebugCommitRevision}
        orbitDebugRevision={orbitDebugRevision}
        onCameraChange={onCameraChange}
        onCameraInteractionEnd={onCameraInteractionEnd}
        onCameraInteractionStart={onCameraInteractionStart}
        orbitDebugStore={orbitDebugStore}
        tracker={tracker}
        interactionBlocked={moveGestureActive || textureBridge.gestureActive}
        rotateLocked={gizmoRotateLocked}
        rotationMode={rotationMode}
      />
      {viewport3DOrientationHudEnabledFromBrowserConfig() ? (
        <OrientationHudLayer
          cameraGestureRef={cameraGestureRef}
          colors={colors}
          hslReferenceVisible={hslReferenceVisible}
          onCameraChange={onCameraChange}
          onCameraInteractionEnd={onCameraInteractionEnd}
          onCameraInteractionStart={onCameraInteractionStart}
          rotationMode={rotationMode}
          tracker={tracker}
          viewCubeVisible={viewCubeVisible}
        />
      ) : null}
      <PostProcessingLayer onFrameReady={onCaptureFrameReady} quantitativeDataVisible={quantitativeDataVisible} sceneSpan={Math.max(...(bounds?.size ?? [1, 1, 1]))} />
    </>
  );
}

function useViewport3DRenderAdoptionFrame({
  adoptionRegistry,
  airboxFrameState,
  resourceFrameKey,
  tracker,
  visualizationRevision,
}: {
  adoptionRegistry?: Viewport3DRenderAdoptionRegistry;
  airboxFrameState: Viewport3DAirboxFrameState;
  resourceFrameKey: string;
  tracker: Viewport3DResourceTracker;
  visualizationRevision: number | null;
}) {
  const frameCommitQueue =
    useViewport3DFrameCommitQueue<Viewport3DAirboxFrameState>();
  const invalidate = useBatchedInvalidate("frame-commit");
  const frameIdRef = useRef<number | null>(null);
  const frameCommitGenerationRef = useRef(0);
  const pendingFrameCommitRef = useRef(false);
  const markFrameDirty = useEffectEvent(
    (reason: "render-adoption" | "resources-updated") => {
      tracker.recordDirtyFrame(reason);
      frameCommitGenerationRef.current += 1;
      pendingFrameCommitRef.current = true;
      invalidate();
    },
  );
  useEffect(() => {
    markFrameDirty("resources-updated");
  }, [resourceFrameKey, visualizationRevision]);
  useEffect(() => {
    if (!adoptionRegistry) return;
    return adoptionRegistry.subscribeActive(() => markFrameDirty("render-adoption"));
  }, [adoptionRegistry]);
  useFrame(() => {
    if (
      !pendingFrameCommitRef.current ||
      frameIdRef.current !== null ||
      typeof window === "undefined"
    ) {
      return;
    }
    const frameCommitGeneration = frameCommitGenerationRef.current;
    const frameState = airboxFrameState;
    const revision = visualizationRevision;
    pendingFrameCommitRef.current = false;
    // This nested RAF runs after the current R3F render, so the ACK describes
    // frame state that has already reached the canvas.
    frameIdRef.current = window.requestAnimationFrame(() => {
      frameIdRef.current = null;
      if (frameCommitGeneration !== frameCommitGenerationRef.current) {
        pendingFrameCommitRef.current = true;
        invalidate();
        return;
      }
      if (revision === null) return;
      frameCommitQueue?.enqueue({ frameState, revision });
    });
  });
  useEffect(() => () => {
    pendingFrameCommitRef.current = false;
    frameCommitGenerationRef.current += 1;
    if (frameIdRef.current !== null && typeof window !== "undefined") {
      window.cancelAnimationFrame(frameIdRef.current);
      frameIdRef.current = null;
    }
  }, []);
}

export function Viewport3DScene({
  artifactFieldOverlay,
  antennaFieldOverlay,
  savedAntennaSourceModel,
  adoptionRegistry,
  sessionIdentity,
  bounds,
  cameraOrthographicScale,
  cameraProjection,
  cameraFov = DEFAULT_VIEWPORT_3D_CAMERA_FOV_DEGREES,
  cameraState,
  colors,
  fdmAirboxFieldVector,
  clip,
  clipFrameRotationDegrees,
  clipIntersectionMarkers,
  crossSectionFrameClip,
  crossSectionFrameRotationDegrees,
  planarMonitorFramePreview,
  dimensionFrameAnnotation,
  dimensionFrameDensity,
  dimensionFrameMode,
  fdmLaneActive,
  fdmAirboxInstanceModel,
  fdmAirboxPassPlan,
  airboxSettings,
  fdmDomain,
  fdmUniverseOutsideSupport,
  fdmAirboxVectorGlyphColors,
  fdmAirboxVectorBuildReference,
  fdmAirboxVectorSegments,
  fdmMultilayerAirboxAuthoredBounds,
  fdmMultilayerAirboxView,
  fdmNativeLayerViews,
  fdmTargetViews,
  fdmSettings,
  femDomain,
  fallbackSettings,
  frozenSpinsOverlayModel,
  frozenSpinsOverlayVisible,
  fieldModel,
  fitRevision,
  fitSelection,
  getObjectSettings,
  getPartSettings,
  hysteresisReplayGlyphModel,
  magnetizationTexturePreviews,
  mechanicalDisplacementField,
  meshQualityColors,
  meshQualityOverlayVisible,
  modeCompositionFieldLayers,
  modeCompositionId,
  modeCompositionPhaseUniformByLayerId,
  subscribeComplexPhaseFrames,
  meshRegionOverlayParts,
  meshRegionOverlays,
  periodicOverlayModel,
  meshSizeHighlightModel,
  onCameraChange,
  onCameraInteractionEnd,
  onCameraInteractionStart,
  orbitDebugStore,
  frameRateChannel,
  onCaptureFrameReady,
  onSelectObject,
  onSelectDomain,
  onSelectFdmTarget,
  onSelectFdmUniverseOutsideSupport,
  onSelectPlanarMonitor,
  onSelectFdmCell,
  onSelectPart,
  onSelectRegion,
  cadPickingActive,
  orbitDebugAngles,
  orbitDebugCommitRevision,
  orbitDebugRevision,
  savedViewportActive,
  savedFieldIdentity,
  visibleColorScaleStore,
  primitiveModel,
  regionOverlayMode,
  regionOverlays,
  resetCameraRevision,
  requestDiagnostics,
  resourceFrameKey,
  rotationMode,
  selectionBounds,
  selectedObjectId,
  selectedOperandId,
  selectedRegionId,
  textureTransformModel,
  tracker,
  topology,
  topologyFreshness,
  topologyIndexStatus,
  topologyModel,
  topologyRevision,
  vectorColorMode,
  vectorScale,
  vectorStyle,
  visualizationRevision,
  hslReferenceVisible,
  inspectEnabled,
  onInspectClear,
  onInspectSample,
  onMoveCommit,
  onTransformPatchCommit,
  onBeginGesture,
  onMoveGestureActiveChange,
  moveToolObjectId,
  moveDraftResetRevision,
  scaleLabelsVisible,
  scaleUnitMode,
  viewCubeVisible,
  visualProfileId,
  qualityProfileId,
  vortexCoreOverlay = null,
  textureTracksOverlay = null,
  onSelectTextureTrack,
  spatialFftOverlay = null,
}: Viewport3DSceneProps) {
  // The renderer reconciles separately and may still run worker-producing
  // effects while the enclosing DOM viewport is being removed.
  useViewport3DWorkerRuntime();
  const appearance = useViewport3DAppearance();
  const invalidate = useBatchedInvalidate("camera");
  const setThreeState = useThree((state) => state.set);
  const viewportSize = useThree((state) => state.size);
  const resolvedCameraFov = resolveViewport3DCameraFovDegrees(cameraFov);
  const cameraAspect = viewportSize.width / Math.max(viewportSize.height, 1);
  const fitFov = cameraProjection === "perspective"
    ? resolvedCameraFov : DEFAULT_VIEWPORT_3D_CAMERA_FOV_DEGREES;
  const fitAspect = cameraProjection === "perspective" ? cameraAspect : 1;
  const orthographicCameraRef = useRef<ThreeOrthographicCamera>(null);
  const perspectiveCameraRef = useRef<ThreePerspectiveCamera>(null);
  const appliedCameraClipRef = useRef<{
    camera: Viewport3DProjectionCamera;
    clip: Viewport3DCameraClip;
  } | null>(null);
  const cameraGestureRef = useMemo(() => createViewport3DCameraGestureRef(), []);
  useEffect(() => () => {
    const epoch = viewport3DCameraGestureEpoch(cameraGestureRef);
    // Cancel rather than dispose: StrictMode can replay effects with this ref.
    if (cancelViewport3DCameraGesture(cameraGestureRef, epoch)) {
      onCameraInteractionEnd?.(epoch);
    }
  }, [cameraGestureRef, onCameraInteractionEnd]);
  const [moveGestureActive, setMoveGestureActive] = useState(false);
  const simplifiedMesh = useRef(false);
  const meshPreviewEnabled = appearance.interactionMeshMode !== "off";
  const meshPreview = useMemo(() => ({
    enabled: meshPreviewEnabled,
    simplified: simplifiedMesh,
  }), [meshPreviewEnabled]);
  const [renderableMeshPartKeys, setRenderableMeshPartKeys] = useState<
    ReadonlySet<string>
  >(() => new Set());
  const onRenderableMeshPartChange = useCallback(
    (key: string, ready: boolean) => {
      setRenderableMeshPartKeys((current) => {
        if (current.has(key) === ready) return current;
        const next = new Set(current);
        if (ready) next.add(key);
        else next.delete(key);
        return next;
      });
    },
    [],
  );
  const meshReadyFallbackObjectParts = useMemo(() => {
    const fallbackParts = new Map<string, readonly string[]>();
    if (
      savedViewportActive ||
      fdmLaneActive ||
      (topologyIndexStatus !== "building" && topologyIndexStatus !== "ready") ||
      !isViewport3DTopologyRenderable(topologyFreshness) ||
      !primitiveModel ||
      !topologyModel
    ) {
      return fallbackParts;
    }

    const topologyPartsById = new Map(
      topologyModel.magneticParts.map(
        (partModel) => [partModel.part.id, partModel] as const,
      ),
    );
    for (const object of primitiveModel.objects) {
      const objectSettings = getObjectSettings(object);
      if (!objectSettings.visible) continue;
      const objectPartIds = femDomain.objectPartIds.get(object.objectId) ?? [];
      const fallbackPartIds = new Set<string>();
      let anyFemPartRenderable = false;
      for (const partId of objectPartIds) {
        const partModel = topologyPartsById.get(partId);
        if (!partModel) continue;
        const partSettings = getPartSettings(partModel.part);
        if (!partSettings.visible) continue;
        const surfaceActive = partSettings.shaderVisible;
        const wireframeActive = partSettings.wireframeVisible;
        if (!surfaceActive && !wireframeActive) continue;
        anyFemPartRenderable = true;
        if (topologyIndexStatus === "ready") {
          const wireframeIndices =
            partSettings.wireframeGeometryScope === "full"
              ? partModel.volumeEdgeIndices
              : partModel.edgeIndices;
          const matchingIndexReady =
            (surfaceActive && Boolean(partModel.surfaceIndices?.length)) ||
            (wireframeActive && Boolean(wireframeIndices?.length));
          if (!matchingIndexReady) continue;
        }
        fallbackPartIds.add(partId);
      }
      if (fallbackPartIds.size > 0) {
        fallbackParts.set(object.objectId, [...fallbackPartIds]);
      } else if (!anyFemPartRenderable && objectSettings.primitiveVisible === true) {
        // MO-9b: in field-free Geometry mode (before solver run), effective part
        // shaderVisible is false while resolveViewport3DPrimitiveVisualizationSettings
        // enables primitiveVisible=true. Admit the object to fallback preview so
        // untextured magnetic bodies stay visibly shaded inside the airbox (and
        // textured bodies render via AuthoredMagnetizationPersistentSurface without
        // coplanar overlap via suppressedSolidObjectIds).
        fallbackParts.set(object.objectId, objectPartIds);
      }
    }
    return fallbackParts;
  }, [
    fdmLaneActive,
    femDomain.objectPartIds,
    getObjectSettings,
    getPartSettings,
    primitiveModel,
    savedViewportActive,
    topologyFreshness,
    topologyIndexStatus,
    topologyModel,
  ]);
  const meshReadyFallbackObjectIds = useMemo(() => {
    const fallbackObjectIds = new Set<string>();
    for (const [objectId, partIds] of meshReadyFallbackObjectParts) {
      // A primitive represents the whole authored object. Remove it as soon
      // as any matching active part has uploaded, avoiding surface overlap.
      const hasUploadedPart = partIds.some((partId) =>
        renderableMeshPartKeys.has(
          buildViewport3DRenderableMeshPartKey(
            partId,
            topologyModel,
            sessionIdentity,
          ),
        ),
      );
      if (!hasUploadedPart) fallbackObjectIds.add(objectId);
    }
    return fallbackObjectIds;
  }, [
    meshReadyFallbackObjectParts,
    renderableMeshPartKeys,
    sessionIdentity,
    topologyModel,
  ]);
  const handleMoveGestureActiveChange = useCallback((active: boolean) => {
    onMoveGestureActiveChange?.(active);
    setMoveGestureActive(active);
  }, [onMoveGestureActiveChange]);
  const inspectClearArbitrator = useMemo(
    () =>
      createFdmInspectClearArbitrator({
        // idle-audit-allow-one-shot-raf: coalesce pointer-inspection clear/sample callbacks.
        cancelFrame: (frame) => window.cancelAnimationFrame(frame),
        onClear: () => onInspectClear?.(),
        requestFrame: (callback) => window.requestAnimationFrame(callback),
      }),
    [onInspectClear],
  );
  useEffect(
    () => () => inspectClearArbitrator.dispose(),
    [inspectClearArbitrator],
  );
  const handleArbitratedInspectSample = useMemo(
    () =>
      (
        sample: Viewport3DInspectSample,
        screenPosition: Viewport3DInspectScreenPosition,
      ) => {
        inspectClearArbitrator.sample();
        onInspectSample?.(sample, screenPosition);
      },
    [inspectClearArbitrator, onInspectSample],
  );
  // This is only the stable pre-resource fallback. CameraController applies
  // the actual FOV/aspect-aware fit and persists it through the camera owner.
  // FOV alone must not generate a new fallback pose.
  const effectiveCameraState = useMemo(
    () => resolveViewport3DEffectiveCameraState({ bounds, cameraState }),
    [bounds, cameraState],
  );
  const cameraClip = useMemo(
    () =>
      resolveViewport3DProjectionCameraClip(bounds, effectiveCameraState, {
        aspect: fitAspect,
        fovDegrees: fitFov,
      }),
    [bounds, fitAspect, effectiveCameraState, fitFov],
  );
  const orthographicCameraFrame = useMemo(
    () =>
      resolveViewport3DOrthographicCameraFrame(
        bounds,
        viewportSize,
        effectiveCameraState,
        cameraOrthographicScale,
      ),
    [bounds, cameraOrthographicScale, effectiveCameraState, viewportSize],
  );
  const visualProfile = useMemo(
    () => getViewport3DVisualProfile(qualityProfileId ?? visualProfileId),
    [qualityProfileId, visualProfileId],
  );
  const materialProfile = useMemo(
    () => resolveViewport3DMaterialProfile(visualProfile, appearance),
    [visualProfile, appearance],
  );
  const modelLayerStageKey = useMemo(
    () =>
      resolveViewport3DModelLayerStageKey({
        primitiveModel,
        topologyModel,
      }),
    [primitiveModel, topologyModel],
  );
  const hasCompatibleContent = fdmLaneActive
    ? fdmTargetViews.length > 0 || fdmNativeLayerViews.length > 0
    : Boolean(
        topologyModel && isViewport3DTopologyRenderable(topologyFreshness),
      );
  const modelLayerStage = useViewport3DModelLayerStage({
    hasCompatibleContent,
    resetKey: modelLayerStageKey,
    tracker,
  });
  const stageVisibility = useMemo(
    () => resolveViewport3DModelLayerStageVisibility(modelLayerStage),
    [modelLayerStage],
  );
  const sceneLayersEnabled = viewport3DSceneLayersEnabledFromBrowserConfig();
  const fdmCuboidLayerEnabled =
    viewport3DFdmCuboidLayerEnabledFromBrowserConfig();
  const vectorLayersEnabled = viewport3DVectorLayersEnabledFromBrowserConfig();
  const airboxFrameState = useMemo(
    () =>
      resolveViewport3DAirboxFrameState({
        fdmAirboxInstanceModel,
        fdmAirboxPassPlan,
        fdmAirboxVectorSegments,
        fdmCuboidLayerEnabled,
        fdmLaneActive,
        multilayerAirboxView: fdmMultilayerAirboxView,
        sceneLayersEnabled,
        stageVisibility,
        vectorLayersEnabled,
      }),
    [
      fdmAirboxInstanceModel,
      fdmAirboxPassPlan,
      fdmAirboxVectorSegments,
      fdmCuboidLayerEnabled,
      fdmLaneActive,
      fdmMultilayerAirboxView,
      sceneLayersEnabled,
      stageVisibility,
      vectorLayersEnabled,
    ],
  );

  useViewport3DRenderAdoptionFrame({
    adoptionRegistry,
    airboxFrameState,
    resourceFrameKey,
    tracker,
    visualizationRevision,
  });

  useLayoutEffect(() => {
    if (cameraProjection === "orthographic") {
      const activeCamera = orthographicCameraRef.current;
      if (!activeCamera) return;
      setThreeState({ camera: activeCamera });
      applyViewport3DOrthographicCameraPose(
        activeCamera,
        effectiveCameraState,
        cameraClip.near,
        cameraClip.far,
      );
    } else {
      const activeCamera = perspectiveCameraRef.current;
      if (!activeCamera) return;
      setThreeState({ camera: activeCamera });
      applyViewport3DPerspectiveCameraPose(
        activeCamera,
        effectiveCameraState,
        cameraClip.near,
        cameraClip.far,
        resolvedCameraFov,
      );
    }
    return scheduleViewport3DProjectionRenderFrames({ invalidate, tracker });
    // Camera pose is applied only on projection change or mount — not on every
    // camera state update.  OrbitControls owns the live camera position during
    // interaction; re-applying React state on every debounced update would
    // overwrite the current OrbitControls position and cause visible "rewind".
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cameraProjection, invalidate, setThreeState, tracker]);

  useLayoutEffect(() => {
    if (cameraProjection !== "perspective") return;
    const activeCamera = perspectiveCameraRef.current;
    if (!activeCamera) return;
    activeCamera.fov = resolvedCameraFov;
    activeCamera.updateProjectionMatrix();
    tracker.recordDirtyFrame("camera-fov");
    invalidate();
  }, [cameraProjection, invalidate, resolvedCameraFov, tracker]);

  // Bounds/resource changes still need to refresh clipping, but updating the
  // clip planes must not re-apply the declarative pose while OrbitControls is
  // moving the live camera.
  useLayoutEffect(() => {
    const activeCamera =
      cameraProjection === "orthographic"
        ? orthographicCameraRef.current
        : perspectiveCameraRef.current;
    if (!activeCamera) return;
    if (
      !shouldApplyViewport3DProjectionCameraClip({
        camera: activeCamera,
        clip: cameraClip,
        previous: appliedCameraClipRef.current,
      })
    ) {
      return;
    }
    activeCamera.near = cameraClip.near;
    activeCamera.far = cameraClip.far;
    activeCamera.updateProjectionMatrix();
    appliedCameraClipRef.current = { camera: activeCamera, clip: cameraClip };
    tracker.recordDirtyFrame("camera-clip");
    invalidate();
  }, [cameraClip, cameraProjection, invalidate, tracker]);

  const quantitativeSettingsActive = (settings: VisualizationTargetSettings) => {
    const plan = resolveViewport3DTargetRenderPlan(settings, materialProfile);
    return (plan.surface.visible && plan.surface.opacity > 0 && shaderUsesVertexColors(settings)) ||
      (vectorLayersEnabled && plan.vectors.visible && plan.vectors.opacity > 0);
  };
  const quantitativeFdmViewActive = (view: {
    settings: VisualizationTargetSettings;
    surfaceColors: ScalarColorBuffer | null;
    vectorSegments: Float32Array | null;
  }) => {
    const plan = resolveViewport3DTargetRenderPlan(view.settings, materialProfile);
    return (plan.surface.visible && plan.surface.opacity > 0 && Boolean(view.surfaceColors) && shaderUsesVertexColors(view.settings)) ||
      (vectorLayersEnabled && plan.vectors.visible && plan.vectors.opacity > 0 && Boolean(view.vectorSegments?.length));
  };
  // FEM layers may retain an uploaded field while its successor is loading. Protect those
  // channels conservatively; a loaded model with all data channels hidden is not sufficient.
  const femDataChannelsActive = Boolean(fieldModel) && (
    (savedViewportActive && quantitativeSettingsActive(fallbackSettings)) ||
    (!savedViewportActive && !fdmLaneActive && (
      topologyModel?.magneticParts.some(({ part }) => quantitativeSettingsActive(getPartSettings(part))) ||
      (airboxSettings && quantitativeSettingsActive(airboxSettings))
    ))
  );
  const quantitativeDataVisible = Boolean(
    (artifactFieldOverlay?.settings.visible && (
      (artifactFieldOverlay.settings.shaderVisible && artifactFieldOverlay.surface?.triangles?.length &&
        (!artifactFieldOverlay.scalar || shaderUsesVertexColors(artifactFieldOverlay.settings))) ||
      (!artifactFieldOverlay.scalar && artifactFieldOverlay.settings.vectorsVisible && artifactFieldOverlay.vectorSegments?.length)
    )) ||
    (antennaFieldOverlay?.count && (antennaFieldOverlay.intent.points ||
      (antennaFieldOverlay.intent.surface && antennaFieldOverlay.surfaceTriangles?.length) ||
      (antennaFieldOverlay.intent.vectors && antennaFieldOverlay.vectorSegments?.length))) ||
    (sceneLayersEnabled && stageVisibility.baseGeometry && (
      (fdmCuboidLayerEnabled && (fdmTargetViews.some(quantitativeFdmViewActive) ||
        fdmNativeLayerViews.some(quantitativeFdmViewActive) ||
        (fdmMultilayerAirboxView && quantitativeFdmViewActive(fdmMultilayerAirboxView)) ||
        (fdmAirboxPassPlan.needsInactiveCellGeometry && airboxSettings && vectorLayersEnabled &&
          airboxSettings.visible && airboxSettings.vectorsVisible && fdmAirboxVectorSegments?.length))) ||
      femDataChannelsActive ||
      (meshQualityOverlayVisible && meshQualityColors && stageVisibility.fieldDrivenLayers) ||
      Array.from(modeCompositionFieldLayers.values()).some((snapshot) => snapshot.field !== null)
    ))
  );

  return (
    <Viewport3DMeshPreviewContext.Provider value={meshPreview}>
      <Viewport3DFramePerformance
        cameraGesture={cameraGestureRef}
        channel={frameRateChannel}
        mode={appearance.interactionMeshMode}
        moveGestureActive={moveGestureActive}
        showFps={appearance.showFps}
        simplifiedRef={simplifiedMesh}
      />
    <VectorGlyphDerivedBufferCacheProvider tracker={tracker}>
      <ArtifactFieldLayer adoptionRegistry={adoptionRegistry} model={artifactFieldOverlay ?? null} colors={colors} tracker={tracker} sessionIdentity={sessionIdentity ?? null} />
      <AntennaFieldLayer model={antennaFieldOverlay ?? null} colors={colors} tracker={tracker} sessionIdentity={sessionIdentity ?? null} />
      <SavedAntennaSourceLayer model={savedAntennaSourceModel ?? null} colors={colors} tracker={tracker} />
      <Viewport3DBackground colors={colors} mode={appearance.backgroundMode} strength={appearance.backgroundStrength} tracker={tracker} />
      <Viewport3DCaptureSource bounds={bounds} />
      <Viewport3DComplexPhaseInvalidator subscribe={subscribeComplexPhaseFrames} />
      <Viewport3DLightingRig profileId={qualityProfileId ?? visualProfileId} appearance={appearance} bounds={bounds} tracker={tracker} />
      {viewport3DCanvasLifecycleProbeEnabledFromBrowserConfig() ? (
        <CanvasLifecycleProbe diagnostics={requestDiagnostics} tracker={tracker} />
      ) : null}
      <Viewport3DProjectionStack
        bounds={bounds}
        cameraFov={resolvedCameraFov}
        cameraClip={cameraClip}
        cameraGestureRef={cameraGestureRef}
        cameraState={cameraState}
        fitRevision={fitRevision}
        fitSelectionBounds={fitSelection ? selectionBounds : null}
        onCameraChange={onCameraChange}
        orthographicCameraFrame={orthographicCameraFrame}
        orthographicCameraRef={orthographicCameraRef}
        perspectiveCameraRef={perspectiveCameraRef}
        resetCameraRevision={resetCameraRevision}
        tracker={tracker}
      />
      <Viewport3DOverlayLayerStack
        hudViewCubeVisible={viewCubeVisible}
        hudHslVisible={hslReferenceVisible}
        bounds={bounds}
        cameraProjection={cameraProjection}
        cameraState={effectiveCameraState}
        clip={clip}
        clipFrameRotationDegrees={clipFrameRotationDegrees}
        clipIntersectionMarkers={clipIntersectionMarkers}
        colors={colors}
        crossSectionFrameClip={crossSectionFrameClip}
        crossSectionFrameRotationDegrees={crossSectionFrameRotationDegrees}
        planarMonitorFramePreview={planarMonitorFramePreview}
        dimensionFrameAnnotation={dimensionFrameAnnotation}
        dimensionFrameDensity={dimensionFrameDensity}
        dimensionFrameMode={visualProfileId === "capture" && !appearance.exportAnnotations ? "off" : dimensionFrameMode}
        fdmAirboxPassPlan={fdmAirboxPassPlan}
        fdmDomain={fdmDomain}
        fdmMultilayerAirboxAuthoredBounds={fdmMultilayerAirboxAuthoredBounds}
        fdmMultilayerAirboxView={fdmMultilayerAirboxView}
        fdmUniverseOutsideSupport={fdmUniverseOutsideSupport}
        airboxSettings={airboxSettings}
        fdmSettings={fdmSettings}
        materialProfile={materialProfile}
        onSelectDomain={onSelectDomain}
        onSelectFdmTarget={onSelectFdmTarget}
        onSelectFdmUniverseOutsideSupport={onSelectFdmUniverseOutsideSupport}
        onSelectPlanarMonitor={onSelectPlanarMonitor}
        cadPickingActive={cadPickingActive}
        onPlanarHandleGestureActiveChange={handleMoveGestureActiveChange}
        scaleLabelsVisible={scaleLabelsVisible}
        scaleUnitMode={scaleUnitMode}
        selectionBounds={selectionBounds}
        tracker={tracker}
      />
      <Viewport3DModelLayerStack
        adoptionRegistry={adoptionRegistry}
        sessionIdentity={sessionIdentity}
        airboxSettings={airboxSettings}
        bounds={bounds}
        clip={clip}
        colors={colors}
        fallbackSettings={fallbackSettings}
        fdmDomain={fdmDomain}
        fdmLaneActive={fdmLaneActive}
        fdmAirboxFieldVector={fdmAirboxFieldVector}
        fdmAirboxInstanceModel={fdmAirboxInstanceModel}
        fdmAirboxPassPlan={fdmAirboxPassPlan}
        fdmAirboxVectorGlyphColors={fdmAirboxVectorGlyphColors}
        fdmAirboxVectorBuildReference={fdmAirboxVectorBuildReference}
        fdmAirboxVectorSegments={fdmAirboxVectorSegments}
        fdmMultilayerAirboxView={fdmMultilayerAirboxView}
        fdmCuboidLayerEnabled={fdmCuboidLayerEnabled}
        fdmNativeLayerViews={fdmNativeLayerViews}
        fdmTargetViews={fdmTargetViews}
        fieldModel={fieldModel}
        inspectEnabled={inspectEnabled}
        getObjectSettings={getObjectSettings}
        getPartSettings={getPartSettings}
        hysteresisReplayGlyphModel={hysteresisReplayGlyphModel}
        magnetizationTexturePreviews={magnetizationTexturePreviews}
        mechanicalDisplacementField={mechanicalDisplacementField}
        materialProfile={materialProfile}
        meshQualityColors={meshQualityColors}
        meshQualityOverlayVisible={meshQualityOverlayVisible}
        modeCompositionFieldLayers={modeCompositionFieldLayers}
        modeCompositionId={modeCompositionId}
        modeCompositionPhaseUniformByLayerId={modeCompositionPhaseUniformByLayerId}
        meshRegionOverlayParts={meshRegionOverlayParts}
        meshRegionOverlays={meshRegionOverlays}
        periodicOverlayModel={periodicOverlayModel}
        meshSizeHighlightModel={meshSizeHighlightModel}
        onInspectClear={inspectClearArbitrator.clear}
        onInspectSample={handleArbitratedInspectSample}
        onMoveCommit={onMoveCommit}
        onTransformPatchCommit={onTransformPatchCommit}
        selectedOperandId={selectedOperandId}
        onBeginGesture={onBeginGesture}
        moveToolObjectId={moveToolObjectId}
        moveDraftResetRevision={moveDraftResetRevision}
        onMoveGestureActiveChange={handleMoveGestureActiveChange}
        onSelectDomain={onSelectDomain}
        onSelectFdmTarget={onSelectFdmTarget}
        onSelectFdmUniverseOutsideSupport={onSelectFdmUniverseOutsideSupport}
        onSelectFdmCell={onSelectFdmCell}
        onSelectObject={onSelectObject}
        onSelectPart={onSelectPart}
        onSelectRegion={onSelectRegion}
        cadPickingActive={cadPickingActive}
        primitiveModel={primitiveModel}
        regionOverlayMode={regionOverlayMode}
        regionOverlays={regionOverlays}
        selectedObjectId={selectedObjectId}
        selectedRegionId={selectedRegionId}
        selectionBounds={selectionBounds}
        textureTransformModel={textureTransformModel}
        sceneLayersEnabled={sceneLayersEnabled}
        savedViewportActive={savedViewportActive}
        stageVisibility={stageVisibility}
        topology={topology}
        topologyFreshness={topologyFreshness}
        topologyModel={topologyModel}
        topologyRevision={topologyRevision}
        tracker={tracker}
        meshReadyFallbackObjectIds={meshReadyFallbackObjectIds}
        onRenderableMeshPartChange={onRenderableMeshPartChange}
        vectorColorMode={vectorColorMode}
        vectorScale={vectorScale}
        vectorStyle={vectorStyle}
        visualizationRevision={visualizationRevision}
      />
      {savedViewportActive &&
      stageVisibility.baseGeometry &&
      sceneLayersEnabled &&
      viewport3DTopologyMeshLayerEnabledFromBrowserConfig() ? (
        <group>
          <FallbackTopologyMeshLayer
            colors={colors}
            colorScopeKey={savedFieldIdentity}
            visibleColorScaleStore={visibleColorScaleStore}
            femDomain={femDomain}
            fallbackSettings={fallbackSettings}
            fieldModel={fieldModel}
            materialProfile={materialProfile}
            meshQualityColors={null}
            onSelectDomain={() => undefined}
            onSelectPart={() => undefined}
            sessionIdentity={sessionIdentity}
            topologyModel={topologyModel}
            tracker={tracker}
            vectorColorMode={vectorColorMode}
            vectorStyle={vectorStyle}
          />
        </group>
      ) : null}
      {frozenSpinsOverlayVisible && frozenSpinsOverlayModel ? (
        <FrozenSpinsOverlay
          color={
            frozenSpinsOverlayModel.current
              ? colors.danger ?? colors.accentStrong ?? colors.accent
              : colors.textSecondary ?? colors.wire
          }
          model={frozenSpinsOverlayModel}
          tracker={tracker}
        />
      ) : null}
      {vortexCoreOverlay ? (
        <VortexCoreOverlayLayer
          colors={colors}
          model={vortexCoreOverlay}
          tracker={tracker}
        />
      ) : null}
      {textureTracksOverlay ? (
        <TextureTracksLayer
          colors={colors}
          model={textureTracksOverlay}
          onSelectTrack={onSelectTextureTrack}
          tracker={tracker}
        />
      ) : null}
      {spatialFftOverlay ? (
        <SpatialFftModeLayer
          colors={colors}
          model={spatialFftOverlay}
          tracker={tracker}
        />
      ) : null}
      <Viewport3DInteractionAndHudStack
        quantitativeDataVisible={quantitativeDataVisible}
        onCaptureFrameReady={onCaptureFrameReady}
        bounds={bounds}
        cameraGestureRef={cameraGestureRef}
        cameraOrthographicScale={cameraOrthographicScale}
        cameraProjection={cameraProjection}
        cameraState={cameraState}
        colors={colors}
        hslReferenceVisible={hslReferenceVisible}
        orbitDebugAngles={orbitDebugAngles}
        orbitDebugCommitRevision={orbitDebugCommitRevision}
        orbitDebugRevision={orbitDebugRevision}
        onCameraChange={onCameraChange}
        onCameraInteractionEnd={onCameraInteractionEnd}
        onCameraInteractionStart={onCameraInteractionStart}
        orbitDebugStore={orbitDebugStore}
        rotationMode={rotationMode}
        selectedObjectId={selectedObjectId}
        tracker={tracker}
        viewCubeVisible={viewCubeVisible}
        moveGestureActive={moveGestureActive}
      />
    </VectorGlyphDerivedBufferCacheProvider>
    </Viewport3DMeshPreviewContext.Provider>
  );
}
