"use client";

import {
  Box,
  Camera,
  ChevronDown,
  CircleDashed,
  Download,
  Film,
  Grid3X3,
  MoveUpRight,
  Palette,
  Pause,
  Play,
  RotateCcw,
  Sparkles,
} from "lucide-react";
import {
  useCallback,
  useContext,
  useEffect,
  useEffectEvent,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ComponentPropsWithRef,
  type MouseEventHandler,
  type PointerEventHandler,
  type ReactNode,
} from "react";

import { KernelContext } from "@/kernel/KernelContext";
import { useInstanceTabHidden } from "@/kernel/layout/instanceTabVisibility";
import { publishTextureOverlaySelection } from "@/kernel/resources/textureInteraction";
import { projectTextureOverlayToPlane, texturePlaneCoordinate } from "@/shared/domain/analysis/textureSpatialGeometry";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import {
  DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE,
  hasStudyResultProjectsApi,
  loadSavedStudyStageResultIntoCache,
  savedStudyStageResultPayloadLeaseId,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalysisRunCatalogSelector,
  useDerivedDatasetRegistry,
  type ActiveResultFieldPlane,
  type ActiveResultFieldRef,
  type AnalysisContextStore,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import { AnalysisFieldOverlayPhaseClock } from "@/kernel/visualization/AnalysisFieldOverlayPhaseClock";
import { resolveSpatialModeFieldRequestIdentity, spatialModeFieldFetchKey } from "./spatialModeFieldIdentity";
import {
  PlanarTextureOverlay,
  StandalonePlanarFieldViewer,
} from "@/modules/field-map/public";
import {
  buildTextureOverlayModel,
  renderTextureOverlay2DToCanvas,
  type TextureOverlaySpec,
  type TextureOverlayThemePalette,
} from "@/shared/domain/analysis/textureOverlay";
import {
  captureStandaloneViewport3DCanvas,
  captureStandaloneViewport3DPng,
  StandaloneFieldViewport3D,
} from "@/modules/viewport-3d/public";
import { useThemeRevision } from "@/shared/charts/useThemeRevision";
import { formatBlochWavevector } from "@/shared/domain/analysis/eigenWavevector";
import {
  captureElementCanvasesPng,
  captureElementCanvasesToCanvas,
  downloadBlob,
  exportAnimatedModeSequence,
  resolvePlotPngFilename,
  waitForAnimationFrames,
  type PlotExportMode,
} from "@/shared/export-3d";
import {
  Plot3DExportDialog,
  type Plot3DExportDialogAnimationConfig,
  type Plot3DExportDialogModel3DConfig,
  type Plot3DExportDialogPngConfig,
} from "@/shared/export-3d/Plot3DExportDialog";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/shared/ui/ContextMenu";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import {
  prepareModeChordCut,
  sliceComplexMode2D,
  type ModeChordCutResult,
  type ModeComponentSelector,
  type ModeScalarRepresentation,
} from "@/shared/domain/analysis/modeDiagnostics";
import { asDecodedComplexFieldVector } from "@/kernel/api/codecs/fieldVectorCodec";
import {
  fetchRunScopedMesh,
  fetchRunScopedVectorField,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { cn } from "@/shared/utils/className";
import { DIRECTION_COLORMAP, isDirectionColormap } from "@/shared/visualization/directionColor";
import { blochDisplay, type BlochPeriods, repeatBlochSlice } from "./blochWaveSlice";

import { AnalyzeStateNotice } from "./AnalyzeStateNotice";
import { DispersionPlaybackControls, type WaveSpeed } from "./DispersionPlaybackControls";
import {
  buildSpatialModeGeometry3D,
  LivePhaseField3D,
  LivePhasePlanarField,
  LivePhaseSlider,
  type SpatialModeProjection,
  type SpatialModeRangeSelection,
} from "./SpatialModeLivePhase";
import {
  exportSpatialMode3DModelFile,
  suggestedSpatialModeFilenameStem,
  summarizeSpatialMode3DExport,
  type SpatialMode3DExportInput,
} from "./spatialModeExport";
import {
  computeAspectFittedViewport,
  computeModeSliceDifference,
  computeSharedCompareColorRange,
  formatFrequencyGHz,
  isCircularNanodiskGeometry,
  mapCanvasDragToRoiBox,
  renderModeChordCutToCanvas,
  renderModeDifferenceToCanvas,
  renderSpatialMode2DToCanvas,
  resolveDominantVectorComponent,
  resolveSpatialFieldDataFromPayload,
  resolveSpatialThemeColors,
  rotateModeVectorPhase,
  spatialFieldFromDecodedComplex,
  spatialFieldFromDecodedRealVector,
  toComplexMode3DSource,
  type SpatialClipAxis,
  type SpatialModeFieldData,
  type SpatialModeViewerMode,
} from "./spatialModeViewerModel";

export {
  buildSpatialSliceAndChord,
  computeAspectFittedViewport,
  computeModeSliceDifference,
  DEFAULT_SPATIAL_3D_CAMERA,
  DEFAULT_SPATIAL_THEME_COLORS,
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
  spatialFieldFromSavedStudyResult,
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
  type SpatialRegularGridFieldData,
} from "./spatialModeViewerModel";

export interface SpatialModeViewerPaneProps {
  readonly mode: SpatialModeViewerMode;
  readonly store?: AnalysisContextStore;
  readonly datasetRegistry?: DerivedDatasetRegistry;
  readonly phaseClock?: AnalysisFieldOverlayPhaseClock | null;
  readonly dispersionDirection?: string;
  readonly primaryFieldRef?: ActiveResultFieldRef | null;
  readonly secondaryFieldRef?: ActiveResultFieldRef | null;
  readonly primaryData?: SpatialModeFieldData | null;
  readonly secondaryData?: SpatialModeFieldData | null;
  readonly overlaySpec?: TextureOverlaySpec | null;
  readonly roiBrushingEnabled?: boolean;
  readonly onRoiBoxSelect?: (roiBox: [number, number, number, number] | null) => void;
  readonly className?: string;
}

const REPRESENTATIONS: readonly {
  readonly id: ModeScalarRepresentation;
  readonly label: string;
}[] = [
  { id: "amplitude", label: "|m̃|" },
  { id: "phase", label: "Phase" },
  { id: "phasor", label: "Phasor" },
  { id: "chirality", label: "s₃" },
];

const PLANES: readonly ActiveResultFieldPlane[] = ["xy", "xz", "yz"];
const CLIP_AXES: readonly SpatialClipAxis[] = ["z", "y", "x"];

type ChordSampler = (phaseRad: number) => ModeChordCutResult;

// Reuse the most recent chord
// for the canvas and the live readout, regardless of which subscriber runs first.
function createChordSampler(extract: ChordSampler): ChordSampler {
  let latest: { phaseRad: number; chord: ModeChordCutResult } | undefined;
  return (phaseRad) => {
    if (!latest || latest.phaseRad !== phaseRad) {
      latest = { phaseRad, chord: extract(phaseRad) };
    }
    return latest.chord;
  };
}

function LiveChordZeroCrossings({
  clock,
  sample,
}: {
  readonly clock: AnalysisFieldOverlayPhaseClock;
  readonly sample: ChordSampler;
}) {
  const subscribe = useCallback((listener: () => void) => clock.subscribe(listener), [clock]);
  const crossings = () => sample(clock.uniform.value).zeroCrossings;
  const count = useSyncExternalStore(subscribe, crossings, crossings);
  return <strong>{count}</strong>;
}

function Spatial3DContextStage({
  children,
  onContextMenu,
  ...props
}: ComponentPropsWithRef<"div"> & { readonly children: ReactNode }) {
  const rightButton = useRef<{ x: number; y: number; moved: boolean } | null>(null);

  const onPointerDownCapture = useCallback<PointerEventHandler<HTMLDivElement>>((event) => {
    rightButton.current =
      event.button === 2 ? { x: event.clientX, y: event.clientY, moved: false } : null;
  }, []);
  const onPointerMoveCapture = useCallback<PointerEventHandler<HTMLDivElement>>((event) => {
    const start = rightButton.current;
    if (
      start &&
      (event.buttons & 2) !== 0 &&
      Math.hypot(event.clientX - start.x, event.clientY - start.y) > 4
    ) {
      start.moved = true;
    }
  }, []);
  // OrbitControls suppresses the native menu on the canvas in the target/bubble phase.
  const onContextMenuCapture = useCallback<MouseEventHandler<HTMLDivElement>>(
    (event) => {
      const wasDrag = event.button === 2 && rightButton.current?.moved;
      rightButton.current = null;
      if (wasDrag) event.preventDefault();
      else onContextMenu?.(event);
    },
    [onContextMenu],
  );

  return (
    <div
      {...props}
      onContextMenuCapture={onContextMenuCapture}
      onPointerDownCapture={onPointerDownCapture}
      onPointerMoveCapture={onPointerMoveCapture}
    >
      {children}
    </div>
  );
}

function useResolvedSpatialField(
  ref: ActiveResultFieldRef | null,
  explicitData: SpatialModeFieldData | null | undefined,
  datasetRegistry: DerivedDatasetRegistry,
  api: ControlRoomApi | null | undefined,
  activeLiveRunId: string | null,
): {
  readonly data: SpatialModeFieldData | null;
  readonly loading: boolean;
  readonly error: string | null;
} {
  const [fetched, setFetched] = useState<{
    readonly key: string;
    readonly data: SpatialModeFieldData | null;
    readonly loading: boolean;
    readonly error: string | null;
  }>({ key: "", data: null, loading: false, error: null });

  const cachedSync = useMemo(() => {
    if (explicitData) return explicitData;
    if (!ref) return null;
    if (ref.payloadLeaseId) {
      const leased = datasetRegistry.getPayload(ref.payloadLeaseId);
      const resolved = resolveSpatialFieldDataFromPayload(leased, ref);
      if (resolved) return resolved;
    }
    return resolveSpatialFieldDataFromPayload(null, ref);
  }, [datasetRegistry, explicitData, ref]);

  const fieldRequest = useMemo(
    () => (ref ? resolveSpatialModeFieldRequestIdentity(ref) : null),
    [ref],
  );

  const fetchKey = useMemo(() => {
    if (!ref || cachedSync) return "";
    if (ref.studyStageResult && hasStudyResultProjectsApi(api)) {
      return `study-result:${savedStudyStageResultPayloadLeaseId(ref.studyStageResult)}`;
    }
    if (!ref.runId || !fieldRequest?.quantityId) return "";
    return spatialModeFieldFetchKey(ref, fieldRequest);
  }, [api, cachedSync, fieldRequest, ref]);

  useEffect(() => {
    if (!fetchKey || !ref) return;
    const controller = new AbortController();
    let active = true;

    const loadAsync = async () => {
      try {
        if (ref.studyStageResult && hasStudyResultProjectsApi(api)) {
          const loaded = await loadSavedStudyStageResultIntoCache(
            api,
            ref.studyStageResult,
            { datasetRegistry, signal: controller.signal },
          );
          if (!active || controller.signal.aborted) return;
          const resolved = resolveSpatialFieldDataFromPayload(loaded.payload, ref);
          setFetched({
            key: fetchKey,
            data: resolved,
            loading: false,
            error: resolved
              ? null
              : "Saved Study stage result could not be decoded for spatial display.",
          });
          return;
        }
        if (!ref.runId || !fieldRequest?.quantityId) return;
        const isAnalysisComplexField = fieldRequest.isComplex;
        const preferFemMidpoints = ref.discretization === "fem" &&
          fieldRequest.quantityId.startsWith("analysis:frequency-response:frequency-");
        const liveSessionScopeKey = api?.getSessionScopeKey?.() ?? null;
        const isTargetActiveLiveRun =
          ref.runId === "current" ||
          ref.runId === "run:current" ||
          (activeLiveRunId !== null && ref.runId === activeLiveRunId);
        const useLiveSessionApi =
          !ref.folderPath &&
          !ref.projectId &&
          !ref.generationId &&
          isAnalysisComplexField &&
          typeof api?.data?.fields?.vector === "function" &&
          Boolean(liveSessionScopeKey) &&
          isTargetActiveLiveRun;
        let decoded = null;
        if (useLiveSessionApi && api) {
          const liveVec = await api.data.fields.vector(
            fieldRequest.quantityId,
            {
              component: fieldRequest.component ?? "full",
              scope_kind: fieldRequest.scopeKind,
              ...(fieldRequest.scopeId ? { scope_id: fieldRequest.scopeId } : {}),
              ...(fieldRequest.snapshotId ? { snapshot_id: fieldRequest.snapshotId } : {}),
              ...(fieldRequest.stageId ? { stage_id: fieldRequest.stageId } : {}),
              ...(fieldRequest.phaseRad != null ? { phase_rad: fieldRequest.phaseRad } : {}),
              ...(fieldRequest.view ? { view: fieldRequest.view } : {}),
            },
            {
              sessionScopeKey: liveSessionScopeKey ?? undefined,
              signal: controller.signal,
              ...(preferFemMidpoints ? { preferFemMidpoints } : {}),
            },
          );
          decoded = liveVec.status === "ready" ? (liveVec.data ?? null) : null;
        } else {
          const fieldResp = await fetchRunScopedVectorField(
            {
              runId: ref.runId,
              quantityId: fieldRequest.quantityId,
              ...(preferFemMidpoints ? { preferFemMidpoints } : {}),
              ...(fieldRequest.view ? { view: fieldRequest.view } : {}),
              folderPath: ref.folderPath,
              projectId: ref.projectId,
              stageId: fieldRequest.stageId,
              snapshotId: fieldRequest.snapshotId,
              component: fieldRequest.component,
              scopeKind: fieldRequest.scopeKind,
              scopeId: fieldRequest.scopeId,
              phaseRad: fieldRequest.phaseRad,
              ...(ref.generationId ? { artifactGenerationId: ref.generationId } : {}),
              decode: true,
            },
            api ? { api } : undefined,
            { signal: controller.signal },
          );
          decoded = fieldResp.decoded ?? null;
        }
        let topology = null;
        if (ref.discretization === "fem") {
          try {
            if (useLiveSessionApi && api && typeof api.data?.domain?.topology === "function") {
              const topoRes = await api.data.domain.topology({
                sessionScopeKey: liveSessionScopeKey ?? undefined,
                signal: controller.signal,
              });
              topology = topoRes.status === "ready" ? (topoRes.data ?? null) : null;
              if (!topology && typeof api.meshing?.sharedDomainTopology === "function") {
                const sharedRes = await api.meshing.sharedDomainTopology({
                  sessionScopeKey: liveSessionScopeKey ?? undefined,
                  signal: controller.signal,
                });
                topology = sharedRes.status === "ready" ? (sharedRes.data ?? null) : null;
              }
            } else {
              const meshResp = await fetchRunScopedMesh(
                {
                  runId: ref.runId,
                  quantityId: fieldRequest.quantityId,
                  folderPath: ref.folderPath,
                  projectId: ref.projectId,
                  stageId: fieldRequest.stageId,
                  snapshotId: fieldRequest.snapshotId,
                  scopeKind: fieldRequest.scopeKind,
                  scopeId: fieldRequest.scopeId,
                  ...(ref.generationId ? { artifactGenerationId: ref.generationId } : {}),
                  decode: true,
                },
                api ? { api } : undefined,
                { signal: controller.signal },
              );
              topology = meshResp.decoded ?? null;
            }
          } catch (meshErr) {
            if (!active || controller.signal.aborted) return;
            const meshMessage =
              meshErr instanceof Error
                ? meshErr.message
                : "FEM mesh topology fetch failed.";
            setFetched({
              key: fetchKey,
              data: null,
              loading: false,
              error: `FEM mesh topology unavailable (${meshMessage}) — refusing to substitute a synthetic regular grid.`,
            });
            return;
          }
          if (!topology || topology.nodeCount <= 0) {
            if (!active || controller.signal.aborted) return;
            setFetched({
              key: fetchKey,
              data: null,
              loading: false,
              error:
                "FEM mesh topology is missing or empty — refusing to substitute a synthetic regular grid.",
            });
            return;
          }
        }
        if (!active || controller.signal.aborted) return;
        if (decoded) {
          const isComplex =
            "dtype" in decoded && (decoded as { dtype?: string }).dtype === "complex128";
          const decodedComplex = isComplex
            ? (decoded as unknown as Parameters<typeof spatialFieldFromDecodedComplex>[0])
            : isAnalysisComplexField
              ? asDecodedComplexFieldVector(decoded)
              : null;
          const resolved = decodedComplex
            ? spatialFieldFromDecodedComplex(decodedComplex, topology, {
                label: ref.label,
                frequencyHz: ref.frequencyHz,
              })
            : spatialFieldFromDecodedRealVector(decoded, topology, {
                label: ref.label,
                frequencyHz: ref.frequencyHz,
              });
          if (ref.payloadLeaseId) {
            datasetRegistry.putPayload(ref.payloadLeaseId, resolved);
          }
          setFetched({ key: fetchKey, data: resolved, loading: false, error: null });
        } else {
          setFetched({
            key: fetchKey,
            data: null,
            loading: false,
            error: "Run-scoped field buffer did not contain decodable spatial samples.",
          });
        }
      } catch (err) {
        if (!active || controller.signal.aborted) return;
        const message =
          err instanceof Error ? err.message : "Failed to load spatial field samples.";
        setFetched({ key: fetchKey, data: null, loading: false, error: message });
      }
    };

    void loadAsync();
    return () => {
      active = false;
      controller.abort();
    };
  }, [activeLiveRunId, api, datasetRegistry, fetchKey, fieldRequest, ref]);

  const rawData = cachedSync ?? (fetchKey && fetched.key === fetchKey ? fetched.data : null);
  const phase = ref?.phaseAlignmentRad ?? 0;
  const aligned = useMemo(() => rawData && phase !== 0
    ? { ...rawData, vector: rotateModeVectorPhase(rawData.vector, phase) }
    : rawData, [rawData, phase]);
  if (cachedSync) {
    return { data: aligned, loading: false, error: null };
  }
  if (!fetchKey) {
    return { data: null, loading: false, error: null };
  }
  if (fetched.key === fetchKey) {
    return { data: aligned, loading: fetched.loading, error: fetched.error };
  }
  return { data: null, loading: true, error: null };
}

/**
 * Shared spatial eigenmode & time-series field viewer for Analyze Studio:
 *   - `Analyze 2D`: powered by the exact live 2D planar engine (`StandalonePlanarFieldViewer`
 *     wrapping `PlanarSurface`, `PlanarAxes`, `PlanarColorLegend`, Marching Squares contours,
 *     vector glyphs, and streamlines) plus a docked 1D chord cut profile.
 *   - `Analyze 3D`: powered by the exact live 3D Three.js/R3F WebGL engine
 *     (`StandaloneFieldViewport3D` wrapping `Viewport3DCanvas`, `Viewport3DLightingRig`,
 *     `ClipPlaneLayer`, Scientific/Presentation PBR shaders, and instanced 3D arrows),
 *     automatically releasing WebGL when its Analyze tab is hidden.
 *   - `Mode A vs B`: side-by-side + Diff view enforcing strict `1:1` aspect ratio
 *     for circular nanodisks.
 */
export function SpatialModeViewerPane({
  mode,
  store: explicitStore,
  datasetRegistry: explicitDatasetRegistry,
  phaseClock: sharedPhaseClock = null,
  dispersionDirection,
  primaryFieldRef: primaryFieldRefProp,
  secondaryFieldRef: secondaryFieldRefProp,
  primaryData: primaryDataProp,
  secondaryData: secondaryDataProp,
  overlaySpec: overlaySpecProp,
  roiBrushingEnabled = false,
  onRoiBoxSelect,
  className,
}: SpatialModeViewerPaneProps) {
  const store = useAnalysisContextStore(explicitStore);
  const datasetRegistry = useDerivedDatasetRegistry(explicitDatasetRegistry);
  const kernel = useContext(KernelContext);
  const storePrimaryRef = useAnalysisContextSelector((s) => s.activeResultFieldRef, { store });
  const storeSecondaryRef = useAnalysisContextSelector((s) => s.secondaryResultFieldRef, { store });
  const storeSpatialOverlay = useAnalysisContextSelector((s) => s.spatialOverlay ?? null, { store });
  const effectiveOverlaySpec =
    overlaySpecProp !== undefined ? overlaySpecProp : storeSpatialOverlay;
  const analyticOnlyNotice = useAnalysisContextSelector((s) => s.analyticOnlyNotice, { store });
  const analyticOnlyNoticeMessage = useAnalysisContextSelector(
    (s) => s.analyticOnlyNoticeMessage,
    { store },
  );
  const spatialViz = useAnalysisContextSelector((s) => s.spatialVisualization, { store });
  const availableSpatialQuantities = useAnalysisContextSelector(
    (s) => s.availableSpatialQuantities,
    { store },
  );

  const primaryRef = primaryFieldRefProp !== undefined ? primaryFieldRefProp : storePrimaryRef;
  const secondaryRef =
    secondaryFieldRefProp !== undefined ? secondaryFieldRefProp : storeSecondaryRef;

  const activeLiveRunId = useAnalysisRunCatalogSelector(
    (s) => s.activeSessionRunId,
  );

  const primaryResolved = useResolvedSpatialField(
    primaryRef,
    primaryDataProp,
    datasetRegistry,
    kernel?.api,
    activeLiveRunId,
  );
  const secondaryResolved = useResolvedSpatialField(
    secondaryRef,
    secondaryDataProp,
    datasetRegistry,
    kernel?.api,
    activeLiveRunId,
  );

  const activeQuantity = useMemo(() => {
    if (availableSpatialQuantities.length === 0) return null;
    return (
      availableSpatialQuantities.find((q) => q.id === spatialViz.selectedQuantityId) ??
      availableSpatialQuantities[0] ??
      null
    );
  }, [availableSpatialQuantities, spatialViz.selectedQuantityId]);
  const isScalarQuantity = activeQuantity ? !activeQuantity.vector : false;

  const [representation, setRepresentation] = useState<ModeScalarRepresentation>(
    primaryRef?.representation ?? "amplitude",
  );
  const [chordAxis, setChordAxis] = useState<"u" | "v">("u");
  const [chordFraction, setChordFraction] = useState<number>(0.5);
  const [isPlaying, setIsPlaying] = useState<boolean>(false);
  const [waveSpeed, setWaveSpeed] = useState<WaveSpeed>("1");
  const isDispersion = Boolean(dispersionDirection);
  const tabHidden = useInstanceTabHidden();
  // The clock owns the displayed phase. This component must not hold it in state:
  // playback would then render the whole pane on every animation frame.
  const [localPhaseClock] = useState(() => new AnalysisFieldOverlayPhaseClock());
  // Saved fields and hysteresis steps are real. On the shared clock they would be
  // scaled by cos(phase) left there by a previously viewed mode.
  const [zeroPhaseClock] = useState(() => new AnalysisFieldOverlayPhaseClock());
  const isSavedRealField = primaryRef?.sourceKind === "saved-field";
  const phaseClock = isSavedRealField
    ? zeroPhaseClock
    : primaryRef?.sourceKind === "hysteresis-step"
      ? localPhaseClock
      : (sharedPhaseClock ?? localPhaseClock);
  const [cameraResetNonce, setCameraResetNonce] = useState<number>(0);
  const [roiBrushArmed, setRoiBrushArmed] = useState<boolean>(false);
  const [roiDragRect, setRoiDragRect] = useState<{
    readonly startX: number;
    readonly startY: number;
    readonly curX: number;
    readonly curY: number;
    readonly width: number;
    readonly height: number;
  } | null>(null);
  const roiStageRef = useRef<HTMLDivElement | null>(null);
  const toolbarRef = useRef<HTMLDivElement | null>(null);

  // Sync representation when switching to a newly selected eigenmode / frequency ref
  // OR when an Analyze right tool panel updates `activeResultFieldRef.representation`,
  // while preserving shared 2D/3D inspector controls when scrubbing saved time frames.
  const [prevPrimaryKey, setPrevPrimaryKey] = useState<string | null>(
    primaryRef ? `${primaryRef.id}:${primaryRef.representation}` : null,
  );
  const nextPrimaryKey = primaryRef ? `${primaryRef.id}:${primaryRef.representation}` : null;
  if (nextPrimaryKey !== prevPrimaryKey) {
    setPrevPrimaryKey(nextPrimaryKey);
    if (primaryRef && primaryRef.sourceKind !== "saved-field") {
      setRepresentation(primaryRef.representation);
    }
  }

  // Keep local representation synced when the user switches component in the shared 2D/3D inspector
  const [prevVizComp, setPrevVizComp] = useState(spatialViz.component);
  if (spatialViz.component !== prevVizComp) {
    setPrevVizComp(spatialViz.component);
    if (spatialViz.component === "magnitude" || spatialViz.component === "direction") {
      if (isDispersion) setIsPlaying(false);
      setRepresentation(isScalarQuantity ? "phasor" : "amplitude");
    } else {
      setRepresentation("phasor");
    }
  }

  const appliedTexturePlaneKey = useRef<string | null>(null);
  useEffect(() => {
    const key = effectiveOverlaySpec?.interactionKey;
    if (!key) { appliedTexturePlaneKey.current = null; return; }
    if (appliedTexturePlaneKey.current === key || !primaryResolved.data ||
        primaryRef?.sourceId !== effectiveOverlaySpec?.sourceId || !effectiveOverlaySpec) return;
    appliedTexturePlaneKey.current = key;
    const support = effectiveOverlaySpec.support;
    const coordinate = texturePlaneCoordinate(support);
    const field = primaryResolved.data;
    const axis = support.plane === "xy" ? 2 : support.plane === "xz" ? 1 : 0;
    let min = Infinity, max = -Infinity;
    if (field.kind === "fdm-grid" && field.bounds) {
      min = field.bounds[axis * 2]; max = field.bounds[axis * 2 + 1];
    } else if (field.kind === "fem-surface") {
      for (let i = axis; i < field.positions.length; i += 3) {
        const v = field.positions[i];
        if (Number.isFinite(v)) { min = Math.min(min, v); max = Math.max(max, v); }
      }
    }
    const fraction = Number.isFinite(min) && Number.isFinite(max) && max > min &&
      coordinate >= min && coordinate <= max ? (coordinate - min) / (max - min) : null;
    store.patchSpatialVisualization({plane:support.plane, ...(fraction != null ? {sliceFraction:fraction} : {})});
  }, [effectiveOverlaySpec, primaryRef?.sourceId, primaryResolved.data, store]);

  const plane = spatialViz.plane;
  const sliceFraction = spatialViz.sliceFraction;
  const showNodes = spatialViz.showContours;
  const showArrows = isScalarQuantity ? false : spatialViz.showArrows;
  const showWireframe = spatialViz.surfaceRenderStyle3D !== "surface";
  const clipAxis = spatialViz.clipAxis;
  const clipEnabled = spatialViz.clipEnabled;
  const clipFraction = clipEnabled ? spatialViz.clipPositionPercent / 100 : 1.0;

  const effectiveRepresentation: ModeScalarRepresentation =
    primaryRef?.sourceKind === "saved-field"
      ? isScalarQuantity
        ? "phasor"
        : spatialViz.component === "magnitude" || spatialViz.component === "direction"
          ? "amplitude"
          : representation === "phase" || representation === "chirality"
            ? representation
            : "phasor"
      : representation;

  const effectiveComponent: ModeComponentSelector | undefined = isScalarQuantity
    ? "z"
    : spatialViz.component === "x" ||
        spatialViz.component === "y" ||
        spatialViz.component === "z"
      ? spatialViz.component
      : primaryRef?.component;

  const effectiveColormap: string =
    effectiveRepresentation === "phase"
      ? "twilight"
      : !isScalarQuantity && spatialViz.component === "direction"
        ? DIRECTION_COLORMAP
        : spatialViz.colormap;

  const explicitRange = useMemo<readonly [number, number] | null>(() => {
    if (
      spatialViz.rangeMode === "manual" &&
      spatialViz.rangeMin != null &&
      spatialViz.rangeMax != null &&
      spatialViz.rangeMax > spatialViz.rangeMin
    ) {
      return [spatialViz.rangeMin, spatialViz.rangeMax];
    }
    return null;
  }, [spatialViz.rangeMax, spatialViz.rangeMin, spatialViz.rangeMode]);

  const sliceResolution = useMemo(() => {
    const requested =
      spatialViz.planarQuality === "export"
        ? Math.max(spatialViz.resolutionWidth, 96)
        : spatialViz.resolutionWidth;
    return Math.max(16, Math.min(160, Math.round(requested)));
  }, [spatialViz.planarQuality, spatialViz.resolutionWidth]);

  const chordHostRef = useRef<HTMLDivElement | null>(null);
  const compareAHostRef = useRef<HTMLDivElement | null>(null);
  const compareBHostRef = useRef<HTMLDivElement | null>(null);
  const compareDiffHostRef = useRef<HTMLDivElement | null>(null);
  const chordCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const compareACanvasRef = useRef<HTMLCanvasElement | null>(null);
  const compareBCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const compareDiffCanvasRef = useRef<HTMLCanvasElement | null>(null);

  const unitSlice = useMemo(() => {
    if (!primaryResolved.data) return null;
    return sliceComplexMode2D(
      toComplexMode3DSource(primaryResolved.data),
      plane,
      sliceFraction,
      sliceResolution,
    );
  }, [plane, primaryResolved.data, sliceFraction, sliceResolution]);

  const [selectedPeriods, setSelectedPeriods] = useState<BlochPeriods | null>(null);
  const waveK = primaryResolved.data?.kind === "fdm-grid" ? primaryResolved.data.blochKRadPerM : null;
  const { wave, periods, primarySlice } = useMemo(() => {
    if (mode !== "2d" || plane !== "xy" || !unitSlice || !waveK || !Math.hypot(waveK[0], waveK[1])) {
      return { wave: null, periods: 1, primarySlice: unitSlice };
    }
    const display = blochDisplay(unitSlice, waveK);
    const count: BlochPeriods = selectedPeriods && display.options.includes(selectedPeriods)
      ? selectedPeriods
      : effectiveRepresentation === "phasor" || effectiveRepresentation === "phase"
        ? display.defaultPeriods
        : 1;
    return { wave: display, periods: count, primarySlice: repeatBlochSlice(unitSlice, waveK, count) };
  }, [effectiveRepresentation, mode, plane, selectedPeriods, unitSlice, waveK]);

  const secondarySlice = useMemo(() => {
    if (!secondaryResolved.data) return null;
    return sliceComplexMode2D(
      toComplexMode3DSource(secondaryResolved.data),
      plane,
      sliceFraction,
      sliceResolution,
    );
  }, [plane, secondaryResolved.data, sliceFraction, sliceResolution]);

  const isSquareNanodisk = useMemo(
    () =>
      Boolean(effectiveOverlaySpec?.enforceIsotropicAspect) ||
      isCircularNanodiskGeometry(primaryResolved.data, primarySlice) ||
      isCircularNanodiskGeometry(secondaryResolved.data, secondarySlice),
    [
      effectiveOverlaySpec?.enforceIsotropicAspect,
      primaryResolved.data,
      primarySlice,
      secondaryResolved.data,
      secondarySlice,
    ],
  );

  // Build validated 2D & 3D texture overlay models (strictly guarded against source/revision mismatch)
  const primarySourceId = primaryRef?.sourceId;
  const primaryRevision = primaryRef?.fieldRevision ?? primaryRef?.datasetRevision ?? null;
  const overlayModel2D = useMemo(() => {
    if (!effectiveOverlaySpec || !primarySlice || primarySourceId !== effectiveOverlaySpec.sourceId ||
        effectiveOverlaySpec.support.plane !== plane) return null;
    const coordinate = texturePlaneCoordinate(effectiveOverlaySpec.support);
    if (Math.abs(primarySlice.sliceCoordinate - coordinate) > Math.max(1e-15, Math.abs(coordinate)*1e-12)) return null;
    const model = buildTextureOverlayModel(effectiveOverlaySpec, {
      activeSourceId:effectiveOverlaySpec.sourceId,
      activeRevision:primaryRevision,
      phaseTauRad:phaseClock.uniform.value, modeSliceForDynamicContour:primarySlice,
    });
    return projectTextureOverlayToPlane(model, plane);
  }, [effectiveOverlaySpec, plane, phaseClock.uniform.value, primarySourceId, primaryRevision, primarySlice]);

  const overlayModel3D = useMemo(() => {
    if (!effectiveOverlaySpec || mode !== "3d" || primaryRef?.sourceId !== effectiveOverlaySpec.sourceId) return null;
    const rawSpan =
      primaryResolved.data?.kind === "fdm-grid" && primaryResolved.data.bounds
        ? Math.max(
            Math.abs(primaryResolved.data.bounds[1] - primaryResolved.data.bounds[0]),
            Math.abs(primaryResolved.data.bounds[3] - primaryResolved.data.bounds[2]),
            Math.abs(primaryResolved.data.bounds[5] - primaryResolved.data.bounds[4]),
          )
        : primarySlice
          ? Math.max(
              Math.abs(primarySlice.uMax - primarySlice.uMin),
              Math.abs(primarySlice.vMax - primarySlice.vMin),
            )
          : 0;
    const worldCoordScale = rawSpan > 0 && rawSpan <= 0.1 ? 1e6 : 1;
    return buildTextureOverlayModel(
      {
        ...effectiveOverlaySpec,
        support: {
          ...effectiveOverlaySpec.support,
          worldCoordScale,
        },
      },
      {
        activeSourceId: primaryRef?.sourceId ?? null,
        activeRevision: primaryRef?.fieldRevision ?? primaryRef?.datasetRevision ?? null,
        phaseTauRad: phaseClock.uniform.value,
        modeSliceForDynamicContour: primarySlice,
      },
    );
  }, [
    effectiveOverlaySpec,
    mode,
    phaseClock.uniform.value,
    primaryRef?.datasetRevision,
    primaryRef?.fieldRevision,
    primaryRef?.sourceId,
    primaryResolved.data,
    primarySlice,
  ]);

  const projection = useMemo<SpatialModeProjection>(
    () => ({
      representation: effectiveRepresentation,
      component: effectiveComponent,
      phasorConvention: primaryRef?.phasorConvention,
      isScalarQuantity,
    }),
    [effectiveComponent, effectiveRepresentation, isScalarQuantity, primaryRef?.phasorConvention],
  );
  const rangeSelection: SpatialModeRangeSelection = {
    mode: spatialViz.rangeMode,
    min: spatialViz.rangeMin,
    max: spatialViz.rangeMax,
  };

  const chordAtPhase = useMemo(() => {
    if (mode !== "2d" || !primarySlice) return null;
    return createChordSampler(
      prepareModeChordCut(primarySlice, chordAxis, chordFraction, primaryResolved.data?.m0Dir, {
        component: effectiveComponent ?? "transverse_1",
        phasorConvention: primaryRef?.phasorConvention ?? "exp_minus_i_omega_t",
      }),
    );
  }, [
    chordAxis,
    chordFraction,
    effectiveComponent,
    mode,
    primaryRef?.phasorConvention,
    primaryResolved.data?.m0Dir,
    primarySlice,
  ]);

  // Only phase-independent metadata (compatibility, overlap, gauge) is read from
  // this result; the canvas draws the difference at the displayed phase.
  const compareDifference = useMemo(() => {
    if (mode !== "compare-ab" || !primarySlice || !secondarySlice) return null;
    const m0Dir = primaryResolved.data?.m0Dir ?? [0, 0, 1];
    const alignGlobalPhase =
      primaryRef?.sourceKind === "eigen-mode" && secondaryRef?.sourceKind === "eigen-mode";
    return computeModeSliceDifference(
      primarySlice,
      secondarySlice,
      effectiveRepresentation,
      0,
      m0Dir,
      {
        component: effectiveComponent ?? "transverse_1",
        phasorConvention: primaryRef?.phasorConvention ?? "exp_minus_i_omega_t",
        m0DirB: secondaryResolved.data?.m0Dir ?? m0Dir,
        phasorConventionB:
          secondaryRef?.phasorConvention ?? primaryRef?.phasorConvention ?? "exp_minus_i_omega_t",
        alignGlobalPhase,
      },
    );
  }, [
    effectiveComponent,
    effectiveRepresentation,
    mode,
    primaryRef?.phasorConvention,
    primaryRef?.sourceKind,
    primaryResolved.data?.m0Dir,
    primarySlice,
    secondaryRef?.phasorConvention,
    secondaryRef?.sourceKind,
    secondaryResolved.data?.m0Dir,
    secondarySlice,
  ]);

  // Draw docked 1D chord cut (in 2D mode) and Mode A vs B comparison canvases
  const themeRevision = useThemeRevision();

  useEffect(() => {
    if (!roiBrushArmed) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setRoiDragRect(null);
        setRoiBrushArmed(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [roiBrushArmed]);

  // Roving tabindex fallback for `focusgroup="toolbar wrap"` when native focusgroup is unavailable.
  useEffect(() => {
    const bar = toolbarRef.current;
    if (!bar || typeof HTMLElement === "undefined" || "focusGroup" in HTMLElement.prototype) {
      return;
    }
    const getItems = () =>
      Array.from(bar.querySelectorAll<HTMLButtonElement>("button:not(:disabled)"));
    const items = getItems();
    if (items.length === 0) return;
    if (!items.some((b) => b.tabIndex === 0)) {
      items.forEach((b, i) => {
        b.tabIndex = i === 0 ? 0 : -1;
      });
    }
    const onFocusIn = (event: FocusEvent) => {
      const target = event.target;
      const current = getItems();
      if (!(target instanceof HTMLButtonElement) || !current.includes(target)) return;
      current.forEach((b) => {
        b.tabIndex = b === target ? 0 : -1;
      });
    };
    const onKeyDown = (event: KeyboardEvent) => {
      const current = getItems();
      const idx = current.findIndex((b) => b === document.activeElement);
      if (idx < 0 || current.length === 0) return;
      const rtl = getComputedStyle(bar).direction === "rtl";
      let nextIdx = -1;
      if (event.key === "ArrowRight") {
        nextIdx = (idx + (rtl ? -1 : 1) + current.length) % current.length;
      } else if (event.key === "ArrowLeft") {
        nextIdx = (idx + (rtl ? 1 : -1) + current.length) % current.length;
      } else if (event.key === "Home") {
        nextIdx = 0;
      } else if (event.key === "End") {
        nextIdx = current.length - 1;
      }
      if (nextIdx >= 0) {
        event.preventDefault();
        current.forEach((b, i) => {
          b.tabIndex = i === nextIdx ? 0 : -1;
        });
        current[nextIdx]?.focus();
      }
    };
    bar.addEventListener("focusin", onFocusIn);
    bar.addEventListener("keydown", onKeyDown);
    return () => {
      bar.removeEventListener("focusin", onFocusIn);
      bar.removeEventListener("keydown", onKeyDown);
    };
  }, [mode, primaryRef?.sourceKind]);

  const drawAuxiliaryCanvases = useCallback(
    (phaseRad: number, resizeOnly = false) => {
      if (mode === "3d") return;
      const m0Dir = primaryResolved.data?.m0Dir ?? [0, 0, 1];
      const themeColors = resolveSpatialThemeColors(
        chordCanvasRef.current ?? compareACanvasRef.current,
      );

      const prepareHiDpiCanvas = (
        canvas: HTMLCanvasElement,
        host: HTMLElement | null,
        fallbackW: number,
        fallbackH: number,
      ): { ctx: CanvasRenderingContext2D; width: number; height: number } | null => {
        const ctx = canvas.getContext("2d");
        if (!ctx) return null;
        const measureEl = host ?? canvas;
        const rect = measureEl.getBoundingClientRect();
        const cssW = Math.max(1, Math.round(rect.width > 1 ? rect.width : fallbackW));
        const cssH = Math.max(1, Math.round(rect.height > 1 ? rect.height : fallbackH));
        const dpr = typeof window !== "undefined" ? Math.min(2, window.devicePixelRatio || 1) : 1;
        const backingW = Math.round(cssW * dpr);
        const backingH = Math.round(cssH * dpr);
        if (resizeOnly && canvas.width === backingW && canvas.height === backingH) return null;
        if (canvas.width !== backingW || canvas.height !== backingH) {
          canvas.width = backingW;
          canvas.height = backingH;
        }
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        return { ctx, width: cssW, height: cssH };
      };

      if (chordAtPhase) {
        const chordCanvas = chordCanvasRef.current;
        const prepared = chordCanvas
          ? prepareHiDpiCanvas(chordCanvas, chordHostRef.current, 380, 76)
          : null;
        if (prepared) {
          renderModeChordCutToCanvas(
            prepared.ctx,
            chordAtPhase(phaseRad),
            prepared.width,
            prepared.height,
            themeColors,
          );
        }
        return;
      }

      if (mode === "compare-ab" && primarySlice) {
        // Use a single shared color range for Mode A and Mode B in `auto` mode so identical
        // color saturation represents equal physical magnitude across both compared modes.
        const sharedCompareRange =
          secondarySlice && spatialViz.rangeMode === "auto"
            ? computeSharedCompareColorRange(
                primarySlice,
                secondarySlice,
                effectiveRepresentation,
                phaseRad,
                m0Dir,
                {
                  componentA: effectiveComponent,
                  componentB: secondaryRef?.component ?? effectiveComponent,
                  phasorConventionA: primaryRef?.phasorConvention,
                  phasorConventionB: secondaryRef?.phasorConvention,
                  m0DirB: secondaryResolved.data?.m0Dir ?? m0Dir,
                },
              )
            : null;
        const effectiveCompareRangeMode = sharedCompareRange ? "manual" : spatialViz.rangeMode;
        const effectiveCompareRange = sharedCompareRange ?? explicitRange;

        const overlayPalette: TextureOverlayThemePalette = {
          accent: themeColors.roiStrokeCss,
          polarityPositive: themeColors.roiStrokeCss,
          polarityNegative: themeColors.chordImStrokeCss,
          polarityNeutral: themeColors.arrowStrokeCss,
          selectedStroke: themeColors.roiStrokeCss,
          contourStroke: themeColors.chordReStrokeCss,
          ringStroke: themeColors.wireframeStrokeCss,
          labelBackground: themeColors.backdropCss,
          labelText: themeColors.arrowStrokeCss,
          labelBorder: themeColors.wireframeStrokeCss,
        };
        const liveCompareOverlayA =
          effectiveOverlaySpec && effectiveOverlaySpec.support.plane === plane
            ? buildTextureOverlayModel(effectiveOverlaySpec, {
                activeSourceId: primaryRef?.sourceId ?? null,
                activeRevision: primaryRef?.fieldRevision ?? primaryRef?.datasetRevision ?? null,
                phaseTauRad: phaseRad,
                modeSliceForDynamicContour: primarySlice,
              })
            : null;

        const canvasA = compareACanvasRef.current;
        const prepA = canvasA
          ? prepareHiDpiCanvas(canvasA, compareAHostRef.current, 220, 200)
          : null;
        if (prepA) {
          renderSpatialMode2DToCanvas(prepA.ctx, primarySlice, {
            width: prepA.width,
            height: prepA.height,
            representation: effectiveRepresentation,
            phaseRad,
            component: effectiveComponent,
            phasorConvention: primaryRef?.phasorConvention,
            m0Dir,
            colormap: effectiveColormap,
            rangeMode: effectiveCompareRangeMode,
            explicitRange: effectiveCompareRange,
            showColor: spatialViz.showColor,
            rasterOpacity: spatialViz.rasterOpacity,
            showNodes,
            showArrows: false,
            forceSquare: isSquareNanodisk,
            theme: themeColors,
          });
          if (liveCompareOverlayA) {
            const fitBoxA = computeAspectFittedViewport(
              prepA.width,
              prepA.height,
              primarySlice.uMax - primarySlice.uMin,
              primarySlice.vMax - primarySlice.vMin,
              isSquareNanodisk,
              6,
            );
            renderTextureOverlay2DToCanvas(
              prepA.ctx,
              liveCompareOverlayA,
              [primarySlice.uMin, primarySlice.uMax, primarySlice.vMin, primarySlice.vMax],
              fitBoxA,
              overlayPalette,
            );
          }
        }

        if (secondarySlice) {
          const liveCompareOverlayB =
            effectiveOverlaySpec && effectiveOverlaySpec.support.plane === plane
              ? buildTextureOverlayModel(effectiveOverlaySpec, {
                  activeSourceId: secondaryRef?.sourceId ?? primaryRef?.sourceId ?? null,
                  activeRevision:
                    secondaryRef?.fieldRevision ??
                    secondaryRef?.datasetRevision ??
                    primaryRef?.fieldRevision ??
                    primaryRef?.datasetRevision ??
                    null,
                  phaseTauRad: phaseRad,
                  modeSliceForDynamicContour: secondarySlice,
                })
              : null;
          const canvasB = compareBCanvasRef.current;
          const prepB = canvasB
            ? prepareHiDpiCanvas(canvasB, compareBHostRef.current, 220, 200)
            : null;
          if (prepB) {
            renderSpatialMode2DToCanvas(prepB.ctx, secondarySlice, {
              width: prepB.width,
              height: prepB.height,
              representation: effectiveRepresentation,
              phaseRad,
              component: secondaryRef?.component ?? effectiveComponent,
              phasorConvention: secondaryRef?.phasorConvention,
              m0Dir: secondaryResolved.data?.m0Dir ?? m0Dir,
              colormap: effectiveColormap,
              rangeMode: effectiveCompareRangeMode,
              explicitRange: effectiveCompareRange,
              showColor: spatialViz.showColor,
              rasterOpacity: spatialViz.rasterOpacity,
              showNodes,
              showArrows: false,
              forceSquare: isSquareNanodisk,
              theme: themeColors,
            });
            if (liveCompareOverlayB) {
              const fitBoxB = computeAspectFittedViewport(
                prepB.width,
                prepB.height,
                secondarySlice.uMax - secondarySlice.uMin,
                secondarySlice.vMax - secondarySlice.vMin,
                isSquareNanodisk,
                6,
              );
              renderTextureOverlay2DToCanvas(
                prepB.ctx,
                liveCompareOverlayB,
                [secondarySlice.uMin, secondarySlice.uMax, secondarySlice.vMin, secondarySlice.vMax],
                fitBoxB,
                overlayPalette,
              );
            }
          }

          const diffCanvas = compareDiffCanvasRef.current;
          const prepDiff = diffCanvas
            ? prepareHiDpiCanvas(diffCanvas, compareDiffHostRef.current, 220, 200)
            : null;
          if (prepDiff) {
            const alignGlobalPhase =
              primaryRef?.sourceKind === "eigen-mode" && secondaryRef?.sourceKind === "eigen-mode";
            const diff = computeModeSliceDifference(
              primarySlice,
              secondarySlice,
              effectiveRepresentation,
              phaseRad,
              m0Dir,
              {
                component: effectiveComponent ?? "transverse_1",
                phasorConvention: primaryRef?.phasorConvention ?? "exp_minus_i_omega_t",
                m0DirB: secondaryResolved.data?.m0Dir ?? m0Dir,
                phasorConventionB:
                  secondaryRef?.phasorConvention ?? primaryRef?.phasorConvention ?? "exp_minus_i_omega_t",
                alignGlobalPhase,
              },
            );
            renderModeDifferenceToCanvas(prepDiff.ctx, diff, {
              width: prepDiff.width,
              height: prepDiff.height,
              domainWidth: primarySlice.uMax - primarySlice.uMin,
              domainHeight: primarySlice.vMax - primarySlice.vMin,
              forceSquare: isSquareNanodisk,
              theme: themeColors,
            });
          }
        }
      }
    },
    [
      chordAtPhase,
      effectiveColormap,
      effectiveComponent,
      effectiveOverlaySpec,
      effectiveRepresentation,
      explicitRange,
      isSquareNanodisk,
      mode,
      plane,
      primaryRef?.datasetRevision,
      primaryRef?.fieldRevision,
      primaryRef?.phasorConvention,
      primaryRef?.sourceId,
      primaryRef?.sourceKind,
      primaryResolved.data?.m0Dir,
      primarySlice,
      secondaryRef?.component,
      secondaryRef?.datasetRevision,
      secondaryRef?.fieldRevision,
      secondaryRef?.phasorConvention,
      secondaryRef?.sourceId,
      secondaryRef?.sourceKind,
      secondaryResolved.data?.m0Dir,
      secondarySlice,
      showNodes,
      spatialViz.rangeMode,
      spatialViz.rasterOpacity,
      spatialViz.showColor,
    ],
  );

  // The host elements outlive FFT peak and eigenmode changes. A ResizeObserver
  // reports an initial size on every subscription. Feeding those reports back
  // through React state can repeatedly recreate the slices and the observer.
  const redrawResizedCanvases = useEffectEvent(() => {
    drawAuxiliaryCanvases(phaseClock.uniform.value, true);
  });
  const hasPrimaryCanvas = Boolean(primarySlice) && mode !== "3d";
  const hasSecondaryCanvas = mode === "compare-ab" && Boolean(secondarySlice);
  const hasDifferenceCanvas = hasSecondaryCanvas && compareDifference?.compatible !== false;
  useEffect(() => {
    if (!hasPrimaryCanvas || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => redrawResizedCanvases());
    const hosts = [
      mode === "2d" ? chordHostRef.current : compareAHostRef.current,
      hasSecondaryCanvas ? compareBHostRef.current : null,
      hasDifferenceCanvas ? compareDiffHostRef.current : null,
    ];
    for (const host of hosts) if (host) observer.observe(host);
    return () => observer.disconnect();
  }, [hasDifferenceCanvas, hasPrimaryCanvas, hasSecondaryCanvas, mode]);

  useEffect(() => {
    void themeRevision;
    drawAuxiliaryCanvases(phaseClock.uniform.value);
  }, [drawAuxiliaryCanvases, phaseClock, themeRevision]);

  useEffect(
    () => phaseClock.subscribe(() => drawAuxiliaryCanvases(phaseClock.uniform.value)),
    [drawAuxiliaryCanvases, phaseClock],
  );

  // Advancing the clock invalidates pending raster work. Large wave maps
  // must be allowed to finish the current frame before requesting another.
  const waveFramePending = useRef(false);
  const acknowledgeWaveFrame = useCallback(() => {
    waveFramePending.current = false;
  }, []);
  const waitForWaveRaster = (wave !== null || (isDispersion && mode === "2d")) && (spatialViz.showColor || showNodes);

  // Harmonic phase playback never auto-starts (`isPlaying` defaults to `false`).
  // When OS `(prefers-reduced-motion: reduce)` is active, an explicit user click
  // on Play still runs on demand at a gentler angular cadence.
  useEffect(() => {
    if (!isPlaying) return;
    if (isSavedRealField || tabHidden) return;

    const reducedMotion =
      typeof window !== "undefined" &&
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let rafId = 0;
    let lastTime = typeof performance !== "undefined" ? performance.now() : Date.now();
    // The projected mode already contains exp(-i k·r). Both signs advance in positive time.
    const omegaRadPerSec = isDispersion
      ? Math.PI * Number(waveSpeed) * (reducedMotion ? 0.5 : 1)
      : reducedMotion ? Math.PI * 0.6 : Math.PI * 1.4;

    waveFramePending.current = false;
    const tick = (now: number) => {
      // A detached or resized surface can drop its acknowledgment.
      if (!waveFramePending.current || now - lastTime >= 500) {
        const dt = Math.min(0.1, Math.max(0, (now - lastTime) / 1000));
        lastTime = now;
        waveFramePending.current = waitForWaveRaster;
        phaseClock.setLivePhaseRad(
          (phaseClock.uniform.value + omegaRadPerSec * dt) % (Math.PI * 2),
        );
      }
      rafId = requestAnimationFrame(tick);
    };

    rafId = requestAnimationFrame(tick);
    return () => {
      cancelAnimationFrame(rafId);
      phaseClock.clearLivePhase(phaseClock.uniform.value);
    };
  }, [isDispersion, isPlaying, isSavedRealField, phaseClock, tabHidden, waitForWaveRaster, waveSpeed]);

  // Amplitude |m̃| and Stokes chirality s_3 are strictly phase-invariant, so
  // clicking Play or scrubbing φ automatically switches to the harmonic Phasor
  // representation (and a signed axis component) so the standing/traveling wave
  // visibly oscillates.
  const ensurePhaseAnimatedRepresentation = useCallback(() => {
    if (primaryRef?.sourceKind === "saved-field") return;
    if (effectiveRepresentation === "amplitude" || effectiveRepresentation === "chirality" ||
        ((waveK || isDispersion) && effectiveRepresentation === "phase")) {
      setRepresentation("phasor");
      if (primaryRef) {
        store.setActiveResultFieldRef({
          ...primaryRef,
          representation: "phasor",
        });
      }
      if (spatialViz.component === "magnitude" || spatialViz.component === "direction") {
        store.patchSpatialVisualization({
          component: resolveDominantVectorComponent(primaryResolved.data),
        });
      }
    }
  }, [
    effectiveRepresentation,
    primaryRef,
    primaryResolved.data,
    spatialViz.component,
    store,
    waveK,
    isDispersion,
  ]);

  const handleTogglePhasePlayback = useCallback(() => {
    if (!isPlaying) ensurePhaseAnimatedRepresentation();
    setIsPlaying(!isPlaying);
  }, [ensurePhaseAnimatedRepresentation, isPlaying]);

  const handlePhaseSliderChange = useCallback(
    (nextPhase: number) => {
      setIsPlaying(false);
      ensurePhaseAnimatedRepresentation();
      phaseClock.clearLivePhase(nextPhase);
    },
    [ensurePhaseAnimatedRepresentation, phaseClock],
  );

  const stageContainerRef = useRef<HTMLDivElement | null>(null);
  const [exportDialogMode, setExportDialogMode] = useState<PlotExportMode | null>(null);
  const [exportPhaseRad, setExportPhaseRad] = useState(0);
  // Export the phase that was displayed when the dialog opened.
  const openExportDialog = useCallback(
    (nextMode: PlotExportMode) => {
      setExportPhaseRad(phaseClock.uniform.value);
      setExportDialogMode(nextMode);
    },
    [phaseClock],
  );

  const exportQuantityId = activeQuantity?.id ?? primaryRef?.quantityId ?? "m";
  const exportCanonicalUnit = activeQuantity?.unit ?? "1";

  // Build 3D export geometry only while the dialog is open, so browsing and
  // playback never pay for it.
  const exportGeometry3D = useMemo(
    () =>
      exportDialogMode !== null && primaryResolved.data
        ? buildSpatialModeGeometry3D(primaryResolved.data, projection, exportPhaseRad).geometry
        : null,
    [exportDialogMode, exportPhaseRad, primaryResolved.data, projection],
  );

  const spatial3DExportInput = useMemo<SpatialMode3DExportInput | null>(() => {
    if (!primaryResolved.data || !exportGeometry3D) return null;
    return {
      data: primaryResolved.data,
      geometry: exportGeometry3D,
      fieldRef: primaryRef,
      quantityId: exportQuantityId,
      canonicalUnit: exportCanonicalUnit,
      component: isScalarQuantity ? "magnitude" : spatialViz.component,
      colormap: effectiveColormap,
      isScalarQuantity,
      isSavedRealField,
      representation: effectiveRepresentation,
      phaseRad: exportPhaseRad,
      explicitRange,
      showArrows,
      showWireframe,
    };
  }, [
    effectiveColormap,
    effectiveRepresentation,
    explicitRange,
    exportCanonicalUnit,
    exportGeometry3D,
    isSavedRealField,
    exportPhaseRad,
    exportQuantityId,
    isScalarQuantity,
    primaryRef,
    primaryResolved.data,
    showArrows,
    showWireframe,
    spatialViz.component,
  ]);

  const spatial3DExportSummary = useMemo(
    () => (spatial3DExportInput ? summarizeSpatialMode3DExport(spatial3DExportInput) : null),
    [spatial3DExportInput],
  );

  const suggestedExportStem = useMemo(() => {
    if (!primaryResolved.data) return `fullmag-analyze-${mode}`;
    return suggestedSpatialModeFilenameStem(
      {
        data: primaryResolved.data,
        fieldRef: primaryRef,
        quantityId: exportQuantityId,
      },
      mode,
    );
  }, [exportQuantityId, mode, primaryRef, primaryResolved.data]);

  const spatialPngExportConfig = useMemo<Plot3DExportDialogPngConfig>(
    () => ({
      annotationsLabel:
        mode === "3d"
          ? "Include HUD & color scale legend"
          : mode === "compare-ab"
            ? "Include Mode A / B / Diff labels"
            : "Include axes & color scale legend",
      showAlignToAxis: mode === "3d",
      disabledReason: !primaryResolved.data ? "Wait for the spatial field to finish loading." : null,
      onExportPng: async (pngOptions) => {
        const container = stageContainerRef.current;
        if (!container) {
          throw new Error("PNG export failed: spatial viewer surface is unavailable.");
        }
        const blob =
          mode === "3d"
            ? await captureStandaloneViewport3DPng(container, {
                background: pngOptions.background,
                scale: pngOptions.scale,
                annotations: pngOptions.annotations,
                alignToAxis: pngOptions.alignToAxis,
              })
            : await captureElementCanvasesPng(container, {
                background: pngOptions.background,
                scale: pngOptions.scale,
                annotations: pngOptions.annotations,
              });
        downloadBlob(blob, resolvePlotPngFilename(pngOptions.filename, suggestedExportStem));
      },
    }),
    [mode, primaryResolved.data, suggestedExportStem],
  );

  const spatialAnimationExportConfig = useMemo<Plot3DExportDialogAnimationConfig | null>(() => {
    if (isSavedRealField) return null;
    const baseLabel = primaryRef?.label ?? primaryResolved.data?.label ?? exportQuantityId;
    const baseFreq = formatFrequencyGHz(primaryRef?.frequencyHz ?? primaryResolved.data?.frequencyHz);
    const titleOverlayText = baseFreq ? `${baseLabel} · ${baseFreq}` : baseLabel;

    return {
      summaryMeta: `${mode === "3d" ? "3D WebGL view" : mode === "compare-ab" ? "Compare A/B view" : "2D slice view"} · ${titleOverlayText}`,
      defaultFormat: "mp4",
      defaultScale: 1,
      annotationsLabel:
        mode === "3d"
          ? "Include HUD & color scale legend"
          : mode === "compare-ab"
            ? "Include Mode A / B / Diff labels"
            : "Include axes & color scale legend",
      supportsPhaseIndicator: true,
      supportsAnimatedGlbHint: Boolean(spatial3DExportSummary?.canAnimate),
      disabledReason: !primaryResolved.data ? "Wait for the spatial mode to finish loading." : null,
      onExportAnimation: async (animOptions) => {
        const container = stageContainerRef.current;
        if (!container) {
          throw new Error("Animation export failed: spatial viewer surface is unavailable.");
        }
        const prevPlaying = isPlaying;
        const prevRepresentation = representation;
        const prevComponent = spatialViz.component;
        const prevPhase = phaseClock.uniform.value;
        let didChangeRepresentation = false;
        let didChangeComponent = false;

        setIsPlaying(false);
        if (effectiveRepresentation === "amplitude" || effectiveRepresentation === "chirality") {
          setRepresentation("phasor");
          didChangeRepresentation = true;
          if (spatialViz.component === "magnitude" || spatialViz.component === "direction") {
            store.patchSpatialVisualization({
              component: resolveDominantVectorComponent(primaryResolved.data),
            });
            didChangeComponent = true;
          }
        }

        try {
          const result = await exportAnimatedModeSequence({
            format: animOptions.format,
            fps: animOptions.fps,
            durationSeconds: animOptions.durationSeconds,
            includePhaseIndicator: animOptions.includePhaseIndicator,
            titleOverlay: animOptions.includeAnnotations ? titleOverlayText : null,
            filename: animOptions.filename,
            fallbackStem: suggestedExportStem,
            signal: animOptions.signal,
            onProgress: animOptions.onProgress,
            renderPhaseFrame: async (phaseRad, frameIndex) => {
              phaseClock.clearLivePhase(phaseRad);
              const settleFrames =
                frameIndex === 0 && (didChangeRepresentation || didChangeComponent) ? 3 : 2;
              await waitForAnimationFrames(settleFrames, animOptions.signal);
              if (mode === "3d") {
                return captureStandaloneViewport3DCanvas(container, {
                  background: "view",
                  scale: animOptions.scale,
                  annotations: animOptions.includeAnnotations,
                });
              }
              return captureElementCanvasesToCanvas(container, {
                background: "view",
                scale: animOptions.scale,
                annotations: animOptions.includeAnnotations,
              });
            },
          });
          downloadBlob(result.blob, result.filename);
        } finally {
          phaseClock.clearLivePhase(prevPhase);
          if (didChangeRepresentation) {
            setRepresentation(prevRepresentation);
          }
          if (didChangeComponent) {
            store.patchSpatialVisualization({ component: prevComponent });
          }
          if (prevPlaying) {
            setIsPlaying(true);
          }
        }
      },
    };
  }, [
    effectiveRepresentation,
    isSavedRealField,
    exportQuantityId,
    isPlaying,
    mode,
    phaseClock,
    primaryRef?.frequencyHz,
    primaryRef?.label,
    primaryResolved.data,
    representation,
    spatial3DExportSummary?.canAnimate,
    spatialViz.component,
    store,
    suggestedExportStem,
  ]);

  const spatialModel3DExportConfig = useMemo<Plot3DExportDialogModel3DConfig | null>(() => {
    if (!primaryResolved.data) {
      if (mode !== "3d") return null;
      return {
        disabledReason: "Wait for the 3D spatial field to finish loading.",
        onExport3D: async () => {
          throw new Error("3D spatial field is not ready.");
        },
      };
    }
    if (!spatial3DExportInput || !spatial3DExportSummary) {
      return {
        disabledReason: "Wait for the 3D spatial field to finish loading.",
        onExport3D: async () => {
          throw new Error("3D spatial field is not ready.");
        },
      };
    }
    return {
      summaryBadges: [
        { label: spatial3DExportSummary.discretizationLabel, accent: true },
        { label: exportQuantityId },
        ...(spatial3DExportSummary.canAnimate ? [{ label: "Animated GLB ready" }] : []),
      ],
      summaryMeta: spatial3DExportSummary.summaryMeta,
      warnings: spatial3DExportSummary.warnings,
      toggles: [
        {
          id: "includeAxesAndHud",
          label: "Include 3D X/Y/Z axes, ticks & scale (PPTX)",
          description:
            "Embed solid 3D X/Y/Z coordinate axes, numeric ticks, and colorbar legend into GLB/glTF for PowerPoint & Blender.",
          defaultChecked: true,
          hideForFormats: ["vtu", "vtu_zip"],
        },
        {
          id: "includeVectors",
          label: "Include vector arrows",
          labelForVtk: "Include vector field data",
          description: "Embed 3D arrow glyphs for the active vector field.",
          descriptionForVtk: "Write 3-component vector arrays to the VTK dataset.",
          defaultChecked: spatial3DExportSummary.hasVectors && showArrows,
          disabled: !spatial3DExportSummary.hasVectors,
        },
        {
          id: "includeWireframe",
          label: "Include mesh edges",
          description: "Overlay mesh edges on the exported 3D surface.",
          defaultChecked: showWireframe,
        },
        ...(spatial3DExportSummary.canAnimate
          ? [
              {
                id: "animate",
                label: "Animate mode phase (animated GLB / glTF)",
                description:
                  "Export a full harmonic phase cycle animation (surfaces & 60 fps 3D arrows for PowerPoint & Blender). Automatically uses Phasor representation.",
                defaultChecked: effectiveRepresentation === "phasor" || isPlaying,
                hideForFormats: ["vtu" as const],
              },
            ]
          : []),
      ],
      onExport3D: async (req) => {
        await exportSpatialMode3DModelFile(spatial3DExportInput, {
          format: req.format,
          filename: req.filename,
          includeVectors: Boolean(req.toggles.includeVectors),
          includeWireframe: Boolean(req.toggles.includeWireframe),
          includeAxesAndHud: req.toggles.includeAxesAndHud !== false,
          animate: Boolean(req.toggles.animate),
          signal: req.signal,
        });
      },
    };
  }, [
    effectiveRepresentation,
    exportQuantityId,
    isPlaying,
    mode,
    primaryResolved.data,
    showArrows,
    showWireframe,
    spatial3DExportInput,
    spatial3DExportSummary,
  ]);

  // Review Focus #4: Analytic-only click notice when no simulated spatial eigenmode exists
  if (primaryRef === null && !primaryResolved.data) {
    if (analyticOnlyNotice) {
      return (
        <section
          aria-label="Spatial mode viewer"
          className={cn("fm-spatial-viewer", className)}
          data-spatial-mode={mode}
        >
          <div className="fm-spatial-viewer__body">
            <AnalyzeStateNotice
              message={analyticOnlyNoticeMessage ?? DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE}
              provenance="analytic-model"
              state="missing"
              title="Analytic dispersion / spectroscopy point"
            />
          </div>
        </section>
      );
    }

    return (
      <section
        aria-label="Spatial mode viewer"
        className={cn("fm-spatial-viewer", className)}
        data-spatial-mode={mode}
      >
        <div className="fm-spatial-viewer__body">
          <AnalyzeStateNotice
            message="Select an eigenmode, driven frequency peak, hysteresis field step, or trajectory slice to inspect its 2D/3D spatial profile."
            state="missing"
            title="No spatial field selected"
          />
        </div>
      </section>
    );
  }

  const titleLabel =
    primaryRef?.label ??
    primaryResolved.data?.label ??
    (mode === "compare-ab" ? "Mode A vs B" : mode === "3d" ? "Analyze 3D" : "Analyze 2D");
  const freqBadge = formatFrequencyGHz(primaryRef?.frequencyHz ?? primaryResolved.data?.frequencyHz);
  const kBadge =
    primaryRef?.wavevectorLabel ??
    (primaryRef?.kVectorRadPerM ? formatBlochWavevector(primaryRef.kVectorRadPerM) : null);
  const secondaryKBadge =
    secondaryRef?.wavevectorLabel ??
    (secondaryRef?.kVectorRadPerM ? formatBlochWavevector(secondaryRef.kVectorRadPerM) : null);
  const discretizationTag =
    primaryResolved.data?.kind === "fem-surface"
      ? primaryResolved.data.midpointMapSha256 ? "FEM surface · P2 edge samples"
        : primaryResolved.data.quadraticExport ? "FEM surface · Vertex samples only" : "FEM surface"
      : primaryResolved.data?.kind === "fdm-grid"
        ? "FDM grid"
        : primaryRef?.discretization?.toUpperCase() ?? "Field";

  const quantityId = activeQuantity?.id ?? primaryRef?.quantityId ?? "m";
  const canonicalUnit = activeQuantity?.unit ?? "1";
  const effectiveViewerComponent: "direction" | "x" | "y" | "z" | "magnitude" =
    isScalarQuantity || effectiveRepresentation === "amplitude"
      ? "magnitude"
      : spatialViz.component;

  return (
    <section
      aria-label={`Spatial mode viewer (${mode})`}
      className={cn("fm-spatial-viewer", className)}
      data-circular-nanodisk={isSquareNanodisk ? "true" : "false"}
      data-spatial-engine={mode === "3d" ? "live-viewport-3d" : mode === "2d" ? "live-planar-2d" : "compare-ab"}
      data-spatial-mode={mode}
    >
      <header className="fm-spatial-viewer__header">
        <div className="fm-spatial-viewer__title-group">
          <h3 className="fm-spatial-viewer__title" title={titleLabel}>
            {titleLabel}
          </h3>
          {freqBadge ? <span className="fm-spatial-viewer__meta">{freqBadge}</span> : null}
          {kBadge ? (
            <span className="fm-spatial-viewer__meta" data-slot="spatial-viewer-k-badge">
              {kBadge}
            </span>
          ) : null}
          <span className="fm-spatial-viewer__meta">{discretizationTag}</span>
        </div>

        <div
          aria-label="Mode visualization controls"
          className="fm-spatial-viewer__controls"
          ref={toolbarRef}
          role="toolbar"
          {...({ focusgroup: "toolbar wrap" } as Record<string, string>)}
        >
          {!isSavedRealField ? (
            <div aria-label="Scalar representation" className="fm-spatial-viewer__seg" role="group">
              {REPRESENTATIONS.map((item) => (
                <button
                  aria-pressed={effectiveRepresentation === item.id}
                  className="fm-spatial-viewer__seg-btn"
                  key={item.id}
                  onClick={() => {
                    if ((waveK || isDispersion) && item.id !== "phasor") setIsPlaying(false);
                    setRepresentation(item.id);
                    if (primaryRef) {
                      store.setActiveResultFieldRef({
                        ...primaryRef,
                        representation: item.id,
                      });
                    }
                    if (item.id === "amplitude") {
                      store.patchSpatialVisualization({ component: "magnitude" });
                    } else if (
                      item.id === "phasor" &&
                      (spatialViz.component === "magnitude" || spatialViz.component === "direction")
                    ) {
                      store.patchSpatialVisualization({
                        component: resolveDominantVectorComponent(primaryResolved.data),
                      });
                    }
                  }}
                  type="button"
                >
                  {item.label}
                </button>
              ))}
            </div>
          ) : null}

          {mode !== "3d" ? (
            <div aria-label="Slice plane" className="fm-spatial-viewer__seg" role="group">
              {PLANES.map((p) => (
                <button
                  aria-pressed={plane === p}
                  className="fm-spatial-viewer__seg-btn"
                  key={p}
                  onClick={() => store.patchSpatialVisualization({ plane: p })}
                  type="button"
                >
                  {p.toUpperCase()}
                </button>
              ))}
            </div>
          ) : (
            <div aria-label="3D clip axis" className="fm-spatial-viewer__seg" role="group">
              {CLIP_AXES.map((axis) => (
                <button
                  aria-pressed={clipEnabled && clipAxis === axis}
                  className="fm-spatial-viewer__seg-btn"
                  key={axis}
                  onClick={() =>
                    store.patchSpatialVisualization({
                      clipAxis: axis,
                      clipEnabled: !(clipEnabled && clipAxis === axis),
                      clipPositionPercent:
                        spatialViz.clipPositionPercent >= 99 ? 50 : spatialViz.clipPositionPercent,
                    })
                  }
                  type="button"
                >
                  Clip {axis.toUpperCase()}
                </button>
              ))}
            </div>
          )}

          <span
            aria-orientation="vertical"
            className="fm-spatial-viewer__sep"
            role="separator"
          />

          <div aria-label="Display layers" className="fm-spatial-viewer__layers" role="group">
            {mode !== "compare-ab" ? (
              <button
                aria-disabled={isScalarQuantity ? "true" : undefined}
                aria-pressed={showArrows}
                className="fm-spatial-viewer__seg-btn fm-spatial-viewer__layer-btn"
                onClick={() => {
                  if (isScalarQuantity) return;
                  store.patchSpatialVisualization({ showArrows: !spatialViz.showArrows });
                }}
                title={
                  isScalarQuantity
                    ? "Vectors require a 3-component vector quantity"
                    : "Toggle vector arrows (on/off)"
                }
                type="button"
              >
                <MoveUpRight aria-hidden="true" size={11} />
                <span>Vectors</span>
              </button>
            ) : null}

            {mode !== "3d" ? (
              <button
                aria-pressed={showNodes}
                className="fm-spatial-viewer__seg-btn fm-spatial-viewer__layer-btn"
                onClick={() =>
                  store.patchSpatialVisualization({ showContours: !spatialViz.showContours })
                }
                title="Toggle nodal contour lines (on/off)"
                type="button"
              >
                <CircleDashed aria-hidden="true" size={11} />
                <span>Contours</span>
              </button>
            ) : (
              <>
                <button
                  aria-pressed={showWireframe}
                  className="fm-spatial-viewer__seg-btn fm-spatial-viewer__layer-btn"
                  onClick={() => {
                    const nextStyle =
                      spatialViz.surfaceRenderStyle3D === "surface" ? "surface+edges" : "surface";
                    store.patchSpatialVisualization({
                      surfaceRenderStyle3D: nextStyle,
                      showMesh: nextStyle !== "surface",
                      showColor: true,
                    });
                  }}
                  title="Toggle mesh edges overlay (on/off)"
                  type="button"
                >
                  <Grid3X3 aria-hidden="true" size={11} />
                  <span>Mesh</span>
                </button>
                <button
                  aria-pressed={spatialViz.amplitudeAlpha3D}
                  className="fm-spatial-viewer__seg-btn fm-spatial-viewer__layer-btn"
                  onClick={() =>
                    store.patchSpatialVisualization({
                      amplitudeAlpha3D: !spatialViz.amplitudeAlpha3D,
                    })
                  }
                  title="Amplitude Alpha: opacity proportional to mode amplitude (0 amplitude is transparent)"
                  type="button"
                >
                  <Sparkles aria-hidden="true" size={11} />
                  <span>Alpha</span>
                </button>
              </>
            )}
          </div>

          <span
            aria-orientation="vertical"
            className="fm-spatial-viewer__sep"
            role="separator"
          />

          <div aria-label="View actions" className="fm-spatial-viewer__actions" role="group">
            {mode !== "compare-ab" ? (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <button
                    aria-label="Colorbar placement and visibility"
                    className="fm-spatial-viewer__seg-btn fm-spatial-viewer__action-btn"
                    title="Configure colorbar (hide, dock outside, or floating overlay)"
                    type="button"
                  >
                    <Palette aria-hidden="true" size={11} />
                    <span>Colorbar</span>
                    <ChevronDown aria-hidden="true" size={11} />
                  </button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuLabel>Colorbar</DropdownMenuLabel>
                  <DropdownMenuCheckboxItem
                    checked={spatialViz.colorbarVisible}
                    onCheckedChange={(checked) =>
                      store.patchSpatialVisualization({ colorbarVisible: Boolean(checked) })
                    }
                  >
                    Show colorbar
                  </DropdownMenuCheckboxItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuLabel>Layout</DropdownMenuLabel>
                  <DropdownMenuRadioGroup
                    value={spatialViz.colorbarLayout}
                    onValueChange={(value) => {
                      if (
                        value === "docked-right" ||
                        value === "docked-bottom" ||
                        value === "floating"
                      ) {
                        store.patchSpatialVisualization({
                          colorbarVisible: true,
                          colorbarLayout: value,
                        });
                      }
                    }}
                  >
                    <DropdownMenuRadioItem value="docked-right">
                      Embedded · Right (outside)
                    </DropdownMenuRadioItem>
                    <DropdownMenuRadioItem value="docked-bottom">
                      Embedded · Bottom (outside)
                    </DropdownMenuRadioItem>
                    <DropdownMenuRadioItem value="floating">
                      Floating (Flow · draggable)
                    </DropdownMenuRadioItem>
                  </DropdownMenuRadioGroup>
                  {spatialViz.colorbarLayout === "floating" ? (
                    <>
                      <DropdownMenuSeparator />
                      <DropdownMenuLabel>Floating corner</DropdownMenuLabel>
                      <DropdownMenuRadioGroup
                        value={spatialViz.colorbarFloatingCorner}
                        onValueChange={(value) => {
                          if (
                            value === "top-right" ||
                            value === "top-left" ||
                            value === "bottom-right" ||
                            value === "bottom-left"
                          ) {
                            store.patchSpatialVisualization({
                              colorbarVisible: true,
                              colorbarFloatingCorner: value,
                            });
                          }
                        }}
                      >
                        <DropdownMenuRadioItem value="top-right">Top right</DropdownMenuRadioItem>
                        <DropdownMenuRadioItem value="top-left">Top left</DropdownMenuRadioItem>
                        <DropdownMenuRadioItem value="bottom-right">Bottom right</DropdownMenuRadioItem>
                        <DropdownMenuRadioItem value="bottom-left">Bottom left</DropdownMenuRadioItem>
                      </DropdownMenuRadioGroup>
                    </>
                  ) : null}
                </DropdownMenuContent>
              </DropdownMenu>
            ) : null}

            {mode === "3d" ? (
              <>
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <button
                      aria-label="Export 3D spatial view"
                      className="fm-spatial-viewer__seg-btn fm-spatial-viewer__action-btn"
                      disabled={!primaryResolved.data}
                      title="Export PNG, MP4/GIF animation, or 3D model (animated GLB, glTF, VTK)"
                      type="button"
                    >
                      <Download aria-hidden="true" size={11} />
                      <span>Export</span>
                      <ChevronDown aria-hidden="true" size={11} />
                    </button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    <DropdownMenuLabel>Export 3D view</DropdownMenuLabel>
                    <DropdownMenuItem onSelect={() => openExportDialog("png")}>
                      <Camera aria-hidden="true" size={13} />
                      Export PNG (2D)…
                    </DropdownMenuItem>
                    {!isSavedRealField ? (
                      <DropdownMenuItem onSelect={() => openExportDialog("animation")}>
                        <Film aria-hidden="true" size={13} />
                        Export Animation (MP4, GIF)…
                      </DropdownMenuItem>
                    ) : null}
                    <DropdownMenuItem onSelect={() => openExportDialog("3d")}>
                      <Box aria-hidden="true" size={13} />
                      Export 3D model (animated GLB, glTF, VTK)…
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
                <button
                  aria-label="Reset 3D camera"
                  className="fm-spatial-viewer__seg-btn fm-spatial-viewer__action-btn"
                  onClick={() => setCameraResetNonce((n) => n + 1)}
                  title="Reset camera"
                  type="button"
                >
                  <RotateCcw aria-hidden="true" size={11} />
                </button>
              </>
            ) : (
              <>
                {roiBrushingEnabled && primaryResolved.data?.kind === "fdm-grid" && onRoiBoxSelect ? (
                  <button
                    aria-label="Toggle 2D ROI box brush"
                    aria-pressed={roiBrushArmed}
                    className="fm-spatial-viewer__seg-btn fm-spatial-viewer__layer-btn"
                    onClick={() => {
                      setRoiBrushArmed((v) => !v);
                      setRoiDragRect(null);
                    }}
                    title="Click to arm ROI brush, then drag on the 2D map (Esc to cancel)"
                    type="button"
                  >
                    <span>{roiBrushArmed ? "ROI: Drag…" : "Brush ROI"}</span>
                  </button>
                ) : null}
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <button
                      aria-label="Export 2D spatial view"
                      className="fm-spatial-viewer__seg-btn fm-spatial-viewer__action-btn"
                      disabled={!primaryResolved.data}
                      title="Export PNG, MP4/GIF animation, or animated 3D GLB"
                      type="button"
                    >
                      <Download aria-hidden="true" size={11} />
                      <span>Export</span>
                      <ChevronDown aria-hidden="true" size={11} />
                    </button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    <DropdownMenuLabel>Export spatial view</DropdownMenuLabel>
                    <DropdownMenuItem onSelect={() => openExportDialog("png")}>
                      <Camera aria-hidden="true" size={13} />
                      Export PNG (2D)…
                    </DropdownMenuItem>
                    {!isSavedRealField ? (
                      <DropdownMenuItem onSelect={() => openExportDialog("animation")}>
                        <Film aria-hidden="true" size={13} />
                        Export Animation (MP4, GIF)…
                      </DropdownMenuItem>
                    ) : null}
                    {primaryResolved.data ? (
                      <DropdownMenuItem onSelect={() => openExportDialog("3d")}>
                        <Box aria-hidden="true" size={13} />
                        Export 3D model (animated GLB, glTF, VTK)…
                      </DropdownMenuItem>
                    ) : null}
                  </DropdownMenuContent>
                </DropdownMenu>
              </>
            )}
          </div>
        </div>
      </header>

      {dispersionDirection && !isSavedRealField && (
        <DispersionPlaybackControls
          clock={phaseClock}
          direction={dispersionDirection}
          playing={isPlaying}
          speed={waveSpeed}
          onToggle={handleTogglePhasePlayback}
          onPhase={handlePhaseSliderChange}
          onSpeed={setWaveSpeed}
        />
      )}

      <div className="fm-spatial-viewer__body" ref={stageContainerRef}>
        {primaryResolved.loading ? (
          <AnalyzeStateNotice
            compact
            message="Decoding spatial field buffer…"
            state="loading"
          />
        ) : primaryResolved.error ? (
          primaryRef?.sourceKind === "eigen-mode" &&
          (primaryResolved.error.includes("mode_field_not_saved") ||
            primaryResolved.error.includes("spectrum-only")) ? (
            <AnalyzeStateNotice
              compact
              message={`Spatial mode field was not saved for ${primaryRef.label} (spectrum-only mode). Select a mode with a saved 3D spatial profile or include its index in study.save("mode", indices=...).`}
              state="missing"
            />
          ) : (
            <AnalyzeStateNotice compact message={primaryResolved.error} state="error" />
          )
        ) : !primaryResolved.data ? (
          <AnalyzeStateNotice
            compact
            message={
              primaryRef?.sourceKind === "eigen-mode" && !primaryRef.quantityId
                ? `Spatial mode field was not saved for ${primaryRef.label} (spectrum-only mode). Select a mode with a saved spatial profile or include its index in study.save("mode", indices=...).`
                : "Field reference is active, awaiting spatial sample payload from run data-plane."
            }
            state={primaryRef?.sourceKind === "eigen-mode" && !primaryRef.quantityId ? "missing" : "partial"}
          />
        ) : mode === "compare-ab" ? (
          <div className="fm-spatial-viewer__compare-grid">
            <div className="fm-spatial-viewer__compare-cell">
              <div className="fm-spatial-viewer__compare-label">
                <span>Mode A: {primaryRef?.label ?? "Primary"}</span>
                {freqBadge ? <span>{freqBadge}</span> : null}
                {kBadge ? <span>{kBadge}</span> : null}
              </div>
              <div
                className={cn(
                  "fm-spatial-viewer__compare-canvas-box",
                  isSquareNanodisk && "fm-spatial-viewer__compare-canvas-box--square",
                )}
                ref={compareAHostRef}
              >
                <canvas
                  aria-label="Mode A spatial map"
                  className="fm-spatial-viewer__canvas fm-spatial-viewer__canvas--fill"
                  height={200}
                  ref={compareACanvasRef}
                  width={220}
                />
              </div>
            </div>

            <div className="fm-spatial-viewer__compare-cell">
              <div className="fm-spatial-viewer__compare-label">
                <span>Mode B: {secondaryRef?.label ?? "Not selected"}</span>
                {formatFrequencyGHz(secondaryRef?.frequencyHz ?? secondaryResolved.data?.frequencyHz) ? (
                  <span>
                    {formatFrequencyGHz(
                      secondaryRef?.frequencyHz ?? secondaryResolved.data?.frequencyHz,
                    )}
                  </span>
                ) : null}
                {secondaryKBadge ? <span>{secondaryKBadge}</span> : null}
              </div>
              {secondarySlice ? (
                <div
                  className={cn(
                    "fm-spatial-viewer__compare-canvas-box",
                    isSquareNanodisk && "fm-spatial-viewer__compare-canvas-box--square",
                  )}
                  ref={compareBHostRef}
                >
                  <canvas
                    aria-label="Mode B spatial map"
                    className="fm-spatial-viewer__canvas fm-spatial-viewer__canvas--fill"
                    height={200}
                    ref={compareBCanvasRef}
                    width={220}
                  />
                </div>
              ) : (
                <AnalyzeStateNotice
                  compact
                  message="Pin or click a second mode in the overlap matrix to compare A vs B."
                  state="missing"
                  title="Select Mode B"
                />
              )}
            </div>

            <div className="fm-spatial-viewer__compare-cell fm-spatial-viewer__compare-cell--diff">
              <div className="fm-spatial-viewer__compare-label">
                <span>Slice difference (A − B)</span>
                {compareDifference?.compatible ? (
                  <span>
                    {compareDifference.overlapCellCount} shared cells · nearest-neighbor sampling
                    {compareDifference.appliedGlobalPhaseGaugeRad != null ? " · global phase aligned" : ""}
                  </span>
                ) : null}
              </div>
              {secondarySlice ? (
                compareDifference?.compatible === false ? (
                  <AnalyzeStateNotice
                    compact
                    message={compareDifference.incompatibilityReason ?? "Slices are physically incompatible for subtraction."}
                    state="partial"
                    title="Incompatible for A − B"
                  />
                ) : (
                  <div
                    className={cn(
                      "fm-spatial-viewer__compare-canvas-box",
                      isSquareNanodisk && "fm-spatial-viewer__compare-canvas-box--square",
                    )}
                    ref={compareDiffHostRef}
                  >
                    <canvas
                      aria-label="Mode A minus B spatial difference"
                      className="fm-spatial-viewer__canvas fm-spatial-viewer__canvas--fill"
                      height={200}
                      ref={compareDiffCanvasRef}
                      width={220}
                    />
                  </div>
                )
              ) : (
                <AnalyzeStateNotice
                  compact
                  message="Difference field activates once both Mode A and Mode B are loaded."
                  state="missing"
                  title="Awaiting Mode B"
                />
              )}
            </div>
          </div>
        ) : mode === "2d" && primarySlice ? (
          <>
            <div
              className="fm-spatial-viewer__stage"
              ref={roiStageRef}
              style={{ position: "relative" }}
            >
              <LivePhasePlanarField
                clock={phaseClock}
                m0Dir={primaryResolved.data.m0Dir}
                projection={projection}
                range={rangeSelection}
                includeWorldVectors={showArrows || spatialViz.showStreamlines || isDirectionColormap(effectiveColormap)}
                sampleKey={`${primaryRef?.id ?? "field"}:${plane}:${sliceFraction.toFixed(3)}:${effectiveRepresentation}:${effectiveComponent ?? "auto"}:${periods}`}
                slice={primarySlice}
              >
                {(inputs, viewerRangeProps) => (
                  <StandalonePlanarFieldViewer
                    bounds={inputs.bounds}
                    canonicalUnit={canonicalUnit}
                    colorbarFloatingCorner={spatialViz.colorbarFloatingCorner}
                    colorbarLayout={spatialViz.colorbarLayout}
                    colorbarVisible={spatialViz.colorbarVisible}
                    colormap={effectiveColormap}
                    component={effectiveViewerComponent}
                    fieldOverlayContent={
                      overlayModel2D ? (
                        <PlanarTextureOverlay
                          model={overlayModel2D}
                          onSelectTrack={(id, additive) => publishTextureOverlaySelection(overlayModel2D, id, additive)}
                          viewportBoundsUvM={inputs.bounds}
                        />
                      ) : null
                    }
                    mask={inputs.mask}
                    plane={plane}
                    quantityId={quantityId}
                    rangeMax={viewerRangeProps.rangeMax}
                    rangeMin={viewerRangeProps.rangeMin}
                    rangeMode={viewerRangeProps.rangeMode}
                    rangeOverride={viewerRangeProps.rangeOverride}
                    rasterOpacity={spatialViz.rasterOpacity}
                    resolution={inputs.resolution}
                    sampleIdentity={inputs.sampleIdentity}
                    onFrameRendered={waitForWaveRaster ? acknowledgeWaveFrame : undefined}
                    scalar={inputs.scalar}
                    showArrows={showArrows}
                    showColor={spatialViz.showColor}
                    showContours={showNodes}
                    showStreamlines={!isScalarQuantity && spatialViz.showStreamlines}
                    sliceCoordinate={inputs.sliceCoordinate}
                    targetLabel={titleLabel}
                    vectorBudget={spatialViz.vectorBudget}
                    vectorScale={spatialViz.vectorScale}
                    vectorStyle={{
                      color: spatialViz.vectorMonochromeColor,
                      colorMode: spatialViz.vectorColorMode,
                      lengthMode: spatialViz.vectorLengthMode,
                      opacity: spatialViz.vectorOpacity,
                      thickness: spatialViz.vectorThickness,
                    }}
                    worldVectors={inputs.worldVectors}
                    onColorbarHide={() =>
                      store.patchSpatialVisualization({ colorbarVisible: false })
                    }
                    onColorbarLayoutChange={(nextLayout) =>
                      store.patchSpatialVisualization({
                        colorbarVisible: true,
                        colorbarLayout: nextLayout,
                      })
                    }
                    onColormapChange={(nextColormap) =>
                      store.patchSpatialVisualization({ colormap: nextColormap })
                    }
                    onRangeChange={(next) =>
                      store.patchSpatialVisualization({
                        rangeMode: next.mode,
                        rangeMin: next.min,
                        rangeMax: next.max,
                      })
                    }
                  />
                )}
              </LivePhasePlanarField>
              {roiBrushingEnabled &&
              roiBrushArmed &&
              onRoiBoxSelect &&
              primaryResolved.data?.kind === "fdm-grid" ? (
                <div
                  aria-label="2D spatial ROI brush overlay"
                  data-slot="spatial-roi-brush-overlay"
                  style={{
                    position: "absolute",
                    inset: 0,
                    cursor: "crosshair",
                    zIndex: 12,
                  }}
                  onPointerDown={(event) => {
                    if (event.button !== 0) return;
                    const rect = event.currentTarget.getBoundingClientRect();
                    const x = event.clientX - rect.left;
                    const y = event.clientY - rect.top;
                    event.currentTarget.setPointerCapture(event.pointerId);
                    setRoiDragRect({
                      startX: x,
                      startY: y,
                      curX: x,
                      curY: y,
                      width: rect.width,
                      height: rect.height,
                    });
                  }}
                  onPointerMove={(event) => {
                    if (!roiDragRect) return;
                    const rect = event.currentTarget.getBoundingClientRect();
                    setRoiDragRect({
                      ...roiDragRect,
                      curX: Math.max(0, Math.min(rect.width, event.clientX - rect.left)),
                      curY: Math.max(0, Math.min(rect.height, event.clientY - rect.top)),
                    });
                  }}
                  onPointerCancel={() => {
                    setRoiDragRect(null);
                  }}
                  onPointerUp={(event) => {
                    if (!roiDragRect || primaryResolved.data?.kind !== "fdm-grid") {
                      setRoiDragRect(null);
                      return;
                    }
                    const rect = event.currentTarget.getBoundingClientRect();
                    const endX = Math.max(0, Math.min(rect.width, event.clientX - rect.left));
                    const endY = Math.max(0, Math.min(rect.height, event.clientY - rect.top));
                    const mapped = mapCanvasDragToRoiBox(
                      [roiDragRect.startX, roiDragRect.startY],
                      [endX, endY],
                      { x: 0, y: 0, width: Math.max(1, rect.width), height: Math.max(1, rect.height) },
                      primaryResolved.data.nx,
                      primaryResolved.data.ny,
                    );
                    setRoiDragRect(null);
                    if (mapped) {
                      onRoiBoxSelect(mapped);
                      setRoiBrushArmed(false);
                    }
                  }}
                >
                  {roiDragRect ? (
                    <div
                      style={{
                        position: "absolute",
                        left: Math.min(roiDragRect.startX, roiDragRect.curX),
                        top: Math.min(roiDragRect.startY, roiDragRect.curY),
                        width: Math.abs(roiDragRect.curX - roiDragRect.startX),
                        height: Math.abs(roiDragRect.curY - roiDragRect.startY),
                        border: "1.5px dashed var(--fm-analyze-accent)",
                        backgroundColor: "color-mix(in srgb, var(--fm-analyze-accent) 16%, transparent)",
                        pointerEvents: "none",
                      }}
                    />
                  ) : null}
                </div>
              ) : null}
            </div>

            {chordAtPhase ? (
              <div className="fm-spatial-viewer__chord">
                <div className="fm-spatial-viewer__chord-header">
                  <span>
                    1D Chord Cut (<span className="fm-spatial-viewer__sym">Re</span> /{" "}
                    <span className="fm-spatial-viewer__sym">{waveK ? "φ + 90°" : "Im"}</span> / |m̃|) · Zero crossings:{" "}
                    <LiveChordZeroCrossings clock={phaseClock} sample={chordAtPhase} />
                  </span>
                  <div className="fm-spatial-viewer__controls">
                    <button
                      aria-pressed={chordAxis === "u"}
                      className="fm-spatial-viewer__seg-btn"
                      onClick={() => setChordAxis("u")}
                      type="button"
                    >
                      Horizontal
                    </button>
                    <button
                      aria-pressed={chordAxis === "v"}
                      className="fm-spatial-viewer__seg-btn"
                      onClick={() => setChordAxis("v")}
                      type="button"
                    >
                      Vertical
                    </button>
                    <input
                      aria-label="Chord cut position"
                      className="fm-spatial-viewer__slider"
                      max={1}
                      min={0}
                      onChange={(e) => setChordFraction(Number(e.target.value))}
                      step={0.02}
                      type="range"
                      value={chordFraction}
                    />
                  </div>
                </div>
                <div className="fm-spatial-viewer__chord-host" ref={chordHostRef}>
                  <canvas
                    aria-label="1D chord cut profile"
                    className="fm-spatial-viewer__chord-canvas"
                    height={76}
                    ref={chordCanvasRef}
                    width={380}
                  />
                </div>
              </div>
            ) : null}
          </>
        ) : mode === "3d" ? (
          <ContextMenu modal={false}>
            <ContextMenuTrigger asChild>
              <Spatial3DContextStage className="fm-spatial-viewer__stage">
                <LivePhaseField3D
                  clock={phaseClock}
                  field={primaryResolved.data}
                  projection={projection}
                  range={rangeSelection}
                >
                  {(geometry, viewerRangeProps) => (
                    <StandaloneFieldViewport3D
                      amplitudeAlpha={spatialViz.amplitudeAlpha3D}
                      cameraResetNonce={cameraResetNonce}
                      canonicalUnit={canonicalUnit}
                      clipAxis={clipAxis}
                      clipEnabled={clipEnabled}
                      clipFlipped={spatialViz.clipFlipped}
                      clipPositionPercent={spatialViz.clipPositionPercent}
                      colorbarFloatingCorner={spatialViz.colorbarFloatingCorner}
                      colorbarLayout={spatialViz.colorbarLayout}
                      colorbarVisible={spatialViz.colorbarVisible}
                      colormap={effectiveColormap}
                      component={effectiveViewerComponent}
                      geometry={geometry}
                      qualityProfile={spatialViz.qualityProfile3D}
                      quantityId={quantityId}
                      rangeMax={viewerRangeProps.rangeMax}
                      rangeMin={viewerRangeProps.rangeMin}
                      rangeMode={viewerRangeProps.rangeMode}
                      rangeOverride={viewerRangeProps.rangeOverride}
                      rasterOpacity={spatialViz.rasterOpacity}
                      renderMode={spatialViz.renderMode3D}
                      showArrows={showArrows}
                      showColor={spatialViz.showColor}
                      surfaceRenderStyle={spatialViz.surfaceRenderStyle3D}
                      targetLabel={titleLabel}
                      textureOverlay={overlayModel3D}
                      onSelectTextureTrack={(id, additive) => publishTextureOverlaySelection(overlayModel3D, id, additive)}
                      vectorBudget={spatialViz.vectorBudget}
                      vectorColorMode={spatialViz.vectorColorMode}
                      vectorLengthMode={spatialViz.vectorLengthMode}
                      vectorMonochromeColor={spatialViz.vectorMonochromeColor}
                      vectorOpacity={spatialViz.vectorOpacity}
                      vectorScale={spatialViz.vectorScale}
                      vectorThickness={spatialViz.vectorThickness}
                      onColorbarHide={() =>
                        store.patchSpatialVisualization({ colorbarVisible: false })
                      }
                      onColorbarLayoutChange={(nextLayout) =>
                        store.patchSpatialVisualization({
                          colorbarVisible: true,
                          colorbarLayout: nextLayout,
                        })
                      }
                      onColormapChange={(nextColormap) =>
                        store.patchSpatialVisualization({ colormap: nextColormap })
                      }
                      onRangeChange={(next) =>
                        store.patchSpatialVisualization({
                          rangeMode: next.mode,
                          rangeMin: next.min,
                          rangeMax: next.max,
                        })
                      }
                    />
                  )}
                </LivePhaseField3D>
              </Spatial3DContextStage>
            </ContextMenuTrigger>
            <ContextMenuContent>
              <ContextMenuItem onSelect={() => openExportDialog("png")}>
                <Camera aria-hidden="true" size={14} />
                Export PNG (2D)…
              </ContextMenuItem>
              {!isSavedRealField ? (
                <ContextMenuItem onSelect={() => openExportDialog("animation")}>
                  <Film aria-hidden="true" size={14} />
                  Export Animation (MP4, GIF)…
                </ContextMenuItem>
              ) : null}
              <ContextMenuItem onSelect={() => openExportDialog("3d")}>
                <Box aria-hidden="true" size={14} />
                Export 3D model (animated GLB)…
              </ContextMenuItem>
            </ContextMenuContent>
          </ContextMenu>
        ) : null}
      </div>

      <footer className="fm-spatial-viewer__footer">
        {!isSavedRealField && !isDispersion ? (
          <div className="fm-spatial-viewer__slider-row">
            <button
              aria-label={isPlaying ? "Pause phase animation" : "Play phase animation"}
              aria-pressed={isPlaying}
              className="fm-spatial-viewer__seg-btn"
              onClick={handleTogglePhasePlayback}
              title={
                isPlaying
                  ? "Pause harmonic phase animation"
                  : effectiveRepresentation === "amplitude" || effectiveRepresentation === "chirality"
                    ? "Switch to Phasor and animate harmonic phase φ"
                    : "Play harmonic phase animation"
              }
              type="button"
            >
              {isPlaying ? <Pause aria-hidden="true" size={11} /> : <Play aria-hidden="true" size={11} />}
              <span>{wave ? (isPlaying ? "Pause" : "Play wave") : "φ"}</span>
            </button>
            <LivePhaseSlider clock={phaseClock} onChange={handlePhaseSliderChange} />
          </div>
        ) : null}

        {wave ? (
          <div className="fm-spatial-viewer__controls">
            <div className="fm-spatial-viewer__seg" role="group" aria-label="Bloch cells in xy">
              {wave.options.map((n) => (
                <button
                  aria-label={`Show ${n} × ${n} Bloch cells`}
                  aria-pressed={periods === n}
                  className="fm-spatial-viewer__seg-btn"
                  key={n}
                  onClick={() => setSelectedPeriods(n)}
                  type="button"
                >
                  {n}×{n}
                </button>
              ))}
            </div>
            <span
              className="fm-spatial-viewer__meta"
              title="Bloch wavelength along k and phase step to the next cell along +x and +y"
            >
              λ<sub>B</sub> {Number(wave.wavelengthUm.toPrecision(4))} µm · Δφ ({wave.phaseXDeg}°, {wave.phaseYDeg}°)
            </span>
          </div>
        ) : null}

        {mode === "3d" ? (
          <div className="fm-spatial-viewer__slider-row">
            <span>Clip</span>
            <input
              aria-label="3D clip plane position"
              className="fm-spatial-viewer__slider"
              max={1}
              min={0.05}
              onChange={(e) => {
                const frac = Number(e.target.value);
                store.patchSpatialVisualization({
                  clipEnabled: frac < 0.995,
                  clipPositionPercent: Math.round(frac * 100),
                });
              }}
              step={0.02}
              type="range"
              value={clipFraction}
            />
            <span>{Math.round(clipFraction * 100)}%</span>
          </div>
        ) : (
          <div className="fm-spatial-viewer__slider-row">
            <span>Slice</span>
            <input
              aria-label="2D slice plane position"
              className="fm-spatial-viewer__slider"
              max={1}
              min={0}
              onChange={(e) =>
                store.patchSpatialVisualization({ sliceFraction: Number(e.target.value) })
              }
              step={0.02}
              type="range"
              value={sliceFraction}
            />
            <span>{Math.round(sliceFraction * 100)}%</span>
          </div>
        )}
      </footer>

      {exportDialogMode !== null ? (
        <Plot3DExportDialog
          animationConfig={spatialAnimationExportConfig}
          description={`${titleLabel}${freqBadge ? ` · ${freqBadge}` : ""} · ${discretizationTag}`}
          initialMode={exportDialogMode}
          model3DConfig={spatialModel3DExportConfig}
          onOpenChange={(open) => {
            if (!open) setExportDialogMode(null);
          }}
          open
          pngConfig={spatialPngExportConfig}
          suggestedFilenameStem={suggestedExportStem}
          title={mode === "3d" ? "Export 3D Spatial Mode" : "Export 2D Spatial Mode"}
        />
      ) : null}
    </section>
  );
}
