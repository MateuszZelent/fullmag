"use client";

import { AlertTriangle, CheckCircle2, Info, Layers, RefreshCw, Sparkles } from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type JSX,
  type MutableRefObject,
} from "react";

import {
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import type {
  ParametricCubeManifestResource,
  ParametricCubeRunScope,
  ParametricModeFieldKind,
  ParametricModeFieldQuery,
  ParametricModeFieldView,
} from "@/kernel/api/apiTypes";
import type { DecodedTopology } from "@/kernel/api/codecs";
import { useOptionalKernel } from "@/kernel/KernelContext";
import {
  useParametricCubeManifestResource,
  useParametricCubeModeFieldResource,
  useParametricCubeTensorResource,
  type ParametricModeFieldConflict,
  type ParametricModeFieldLruCache,
  type ParametricModeFieldSlice,
  type ParametricModeFieldStatus,
} from "@/kernel/resources/studyRuntimeResources";
import type { DecodedParametricCube } from "@/shared/codecs/parametricCubeCodec";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { CoupledHysteresisStripCard } from "./CoupledHysteresisStripCard";
import { Parametric2DHeatmapCard } from "./Parametric2DHeatmapCard";
import { ParametricBranchChartCard } from "./ParametricBranchChartCard";
import { ParametricDimensionPivotBar } from "./ParametricDimensionPivotBar";
import {
  buildParametricModeFieldRef,
  canonicalizeTopologyFingerprint,
  cubeCellIndex,
  extract1DTrackedBranchSeries,
  extract2DParametricMap,
  extractCoupledHysteresisStrip,
  formatRetentionPolicySummary,
  isModeFieldRetained,
  listSelectableBranchOrModeIds,
  parametricModeFieldLeaseId,
  resolvePointFieldSyncOutcome,
  stepAlongTrackedBranch,
  type ModeFieldSyncInputOutcome,
  type Parametric2DMetric,
  type ParametricColorEncoding,
  type ParametricHysteresisObservable,
  type ParametricPointSelection,
  type ParametricXAxisChoice,
} from "./parametricWorkbenchModel";

export interface ParametricModeWorkbenchProps {
  /** Revision-backed parametric cube dataset ID (uses resource hooks when `cube` is omitted). */
  readonly datasetId?: string | null;
  /** Optional saved-run scope for sessionless Analyze Studio loading (`/v2/analysis/runs/{run_id}/parametric-cubes/*`). */
  readonly runScope?: ParametricCubeRunScope | null;
  /** Optional pre-decoded cube (deterministic tests or embedded direct preview). */
  readonly cube?: DecodedParametricCube | null;
  /** Optional thin JSON manifest accompanying `cube`. */
  readonly manifest?: ParametricCubeManifestResource | null;
  /** Default X-axis when opening the workbench (`sweep_axis` for Eigensolve, `k_axis` for Dispersion). */
  readonly defaultXAxis?: ParametricXAxisChoice;
  /** When true (e.g. Dispersion plugin), renders only if `k_count > 1`. */
  readonly requireKAxis?: boolean;
  /** Optional explicit `AnalysisContextStore` override. */
  readonly analysisContext?: AnalysisContextStore;
  /** Optional explicit `DerivedDatasetRegistry` override. */
  readonly derivedRegistry?: DerivedDatasetRegistry;
  /** Optional bounded `ParametricModeFieldLruCache` override. */
  readonly modeFieldCache?: ParametricModeFieldLruCache;
  /** Callback triggered when user requests on-demand materialization of an omitted mode. */
  readonly onMaterializeSingleMode?: (selection: ParametricPointSelection) => void;
  /** Callback triggered when user clicks "Re-select mesh" on a `409 stale_eigen_mode_mesh` alert. */
  readonly onReselectMesh?: () => void;
}

/**
 * Heavy decoded FMVP TypedArray buffers live strictly in this ref — NEVER in
 * React `useState` (`frontend.md` §9 / `frontend-v2-state-hygiene`).
 */
interface ModeFieldSliceRefEntry {
  readonly queryKey: string;
  readonly primary: ParametricModeFieldSlice | null;
  readonly secondary: ParametricModeFieldSlice | null;
  readonly refetch: () => void;
}

/**
 * Lightweight scalar/JSON metadata mirrored into React state for status banners
 * and triggering the publish effect. Contains zero `TypedArray` references.
 */
interface ModeFieldMetaSnapshot {
  readonly queryKey: string;
  readonly status: ParametricModeFieldStatus;
  readonly conflict: ParametricModeFieldConflict | null;
  readonly errorMessage: string | null;
  readonly topologyHash: string | null;
  readonly sliceVersion: number;
}

interface ModeFieldResourceBridgeProps {
  readonly queryKey: string;
  readonly datasetId: string;
  readonly runScope?: ParametricCubeRunScope | null;
  readonly revision: number;
  readonly primaryQuery: ParametricModeFieldQuery | null;
  readonly secondaryQuery: ParametricModeFieldQuery | null;
  readonly enabled: boolean;
  readonly cache?: ParametricModeFieldLruCache;
  readonly sliceStoreRef: MutableRefObject<ModeFieldSliceRefEntry | null>;
  readonly onMetadataChange: (meta: ModeFieldMetaSnapshot) => void;
}

function ParametricModeFieldResourceBridge({
  queryKey,
  datasetId,
  runScope,
  revision,
  primaryQuery,
  secondaryQuery,
  enabled,
  cache,
  sliceStoreRef,
  onMetadataChange,
}: ModeFieldResourceBridgeProps): null {
  const primary = useParametricCubeModeFieldResource(datasetId, revision, primaryQuery, {
    enabled,
    cache,
    runScope,
  });
  const secondary = useParametricCubeModeFieldResource(datasetId, revision, secondaryQuery, {
    enabled: Boolean(enabled && secondaryQuery !== null),
    cache,
    runScope,
  });

  const sliceVersionRef = useRef(0);
  const lastSlicesRef = useRef<{
    readonly queryKey: string;
    readonly primary: ParametricModeFieldSlice | null;
    readonly secondary: ParametricModeFieldSlice | null;
  }>({ queryKey: "", primary: null, secondary: null });

  useEffect(() => {
    const needsSecondary = secondaryQuery !== null;
    const primarySlice = primary.slice;
    const secondarySlice = needsSecondary ? secondary.slice : null;

    sliceStoreRef.current = {
      queryKey,
      primary: primarySlice,
      secondary: secondarySlice,
      refetch: () => {
        primary.refetch();
        if (needsSecondary) {
          secondary.refetch();
        }
      },
    };

    let status: ParametricModeFieldStatus;
    let conflict: ParametricModeFieldConflict | null = null;
    let errorMessage: string | null = null;

    if (needsSecondary) {
      const conflicts = [primary.conflict, secondary.conflict].filter(
        (c): c is ParametricModeFieldConflict => c !== null,
      );
      const staleConflict = conflicts.find((c) => c.kind === "stale_eigen_mode_mesh") ?? null;
      const resolvedConflict = staleConflict ?? conflicts[0] ?? null;

      if (resolvedConflict) {
        status = "conflict";
        conflict = resolvedConflict;
      } else if (primary.status === "error" || secondary.status === "error") {
        status = "error";
        errorMessage =
          primary.error?.message ??
          secondary.error?.message ??
          "Could not load complex parametric mode field pair.";
      } else if (
        primary.status === "ready" &&
        primarySlice !== null &&
        secondary.status === "ready" &&
        secondarySlice !== null
      ) {
        status = "ready";
      } else if (
        primary.status === "loading" ||
        secondary.status === "loading" ||
        primary.status === "ready" ||
        secondary.status === "ready"
      ) {
        status = "loading";
      } else {
        status = "idle";
      }
    } else {
      status = primary.status;
      conflict = primary.conflict;
      errorMessage = primary.error?.message ?? null;
    }

    if (
      status === "ready" &&
      (lastSlicesRef.current.queryKey !== queryKey ||
        lastSlicesRef.current.primary !== primarySlice ||
        lastSlicesRef.current.secondary !== secondarySlice)
    ) {
      sliceVersionRef.current += 1;
      lastSlicesRef.current = { queryKey, primary: primarySlice, secondary: secondarySlice };
    }

    onMetadataChange({
      queryKey,
      status,
      conflict,
      errorMessage,
      topologyHash: primarySlice?.topologyHash ?? secondarySlice?.topologyHash ?? null,
      sliceVersion: sliceVersionRef.current,
    });
  }, [
    onMetadataChange,
    primary,
    queryKey,
    secondary,
    secondaryQuery,
    sliceStoreRef,
  ]);

  return null;
}

interface ParametricModeWorkbenchBodyProps {
  readonly cube: DecodedParametricCube;
  readonly manifest: ParametricCubeManifestResource | null;
  readonly runScope?: ParametricCubeRunScope | null;
  readonly defaultXAxis?: ParametricXAxisChoice;
  readonly analysisContextOverride?: AnalysisContextStore;
  readonly derivedRegistryOverride?: DerivedDatasetRegistry;
  readonly modeFieldCache?: ParametricModeFieldLruCache;
  readonly onMaterializeSingleMode?: (selection: ParametricPointSelection) => void;
  readonly onReselectMesh?: () => void;
}

function resolveInitialXAxis(
  cube: DecodedParametricCube,
  defaultXAxis?: ParametricXAxisChoice,
): ParametricXAxisChoice {
  if (defaultXAxis?.kind === "k_axis" && cube.header.kCount > 1) {
    return { kind: "k_axis" };
  }
  if (
    defaultXAxis?.kind === "sweep_axis" &&
    defaultXAxis.axisIndex >= 0 &&
    defaultXAxis.axisIndex < cube.axes.length
  ) {
    return defaultXAxis;
  }
  return { kind: "sweep_axis", axisIndex: 0 };
}

function ParametricModeWorkbenchBody({
  cube,
  manifest,
  runScope = null,
  defaultXAxis,
  analysisContextOverride,
  derivedRegistryOverride,
  modeFieldCache,
  onMaterializeSingleMode,
  onReselectMesh,
}: ParametricModeWorkbenchBodyProps): JSX.Element {
  const kernel = useOptionalKernel();
  const analysisContext = useAnalysisContextStore(analysisContextOverride);
  const derivedRegistry = useDerivedDatasetRegistry(derivedRegistryOverride);
  const canUseModeFieldHook = Boolean(kernel?.api && kernel?.resources);

  const [xAxis, setXAxis] = useState<ParametricXAxisChoice>(() =>
    resolveInitialXAxis(cube, defaultXAxis),
  );
  const [fixedCaseIndex, setFixedCaseIndex] = useState(0);
  const [fixedKIndex, setFixedKIndex] = useState(0);
  const [useTrackedBranches, setUseTrackedBranches] = useState(cube.header.hasTracking);
  const [userToggledTracking, setUserToggledTracking] = useState(false);
  const [colorEncoding, setColorEncoding] = useState<ParametricColorEncoding>("branch_id");
  const [modeFieldView, setModeFieldView] = useState<ParametricModeFieldView>("real");
  const [heatmapMetric, setHeatmapMetric] = useState<Parametric2DMetric>("freq_ghz");
  const [heatmapBranchId, setHeatmapBranchId] = useState(0);
  const [hysteresisObservable, setHysteresisObservable] =
    useState<ParametricHysteresisObservable>("mx");
  const [selectedPoint, setSelectedPoint] = useState<ParametricPointSelection | null>(null);
  const [requestedFieldKind, setRequestedFieldKind] =
    useState<ParametricModeFieldKind>("eigenmode_dm");
  const [stepNotice, setStepNotice] = useState<string | null>(null);
  const [materializeCueStatus, setMaterializeCueStatus] = useState<string | null>(null);
  const [modeFieldMeta, setModeFieldMeta] = useState<ModeFieldMetaSnapshot | null>(null);
  const [femTopologyAlert, setFemTopologyAlert] = useState<{
    readonly queryKey: string;
    readonly expectedFingerprint: string;
    readonly activeFingerprint: string;
    readonly message: string;
  } | null>(null);

  const modeFieldSliceStoreRef = useRef<ModeFieldSliceRefEntry | null>(null);
  const lastPublishedLeaseRef = useRef<string | null>(null);
  const femTopologyCacheRef = useRef<{
    readonly fingerprint: string | null;
    readonly topology: DecodedTopology;
  } | null>(null);

  const effectiveUseTrackedBranches = userToggledTracking
    ? useTrackedBranches
    : cube.header.hasTracking;

  const handleUseTrackedBranchesChange = useCallback((tracked: boolean) => {
    setUserToggledTracking(true);
    setUseTrackedBranches(tracked);
  }, []);

  // Re-derive selected point metadata against current `cube` revision so partial
  // shard commits refresh `freqHz`, `branchId`, and `fieldRetained` automatically.
  const effectiveSelectedPoint = useMemo<ParametricPointSelection | null>(() => {
    if (!selectedPoint) return null;
    const { caseCount, kCount, modeCount } = cube.header;
    if (
      selectedPoint.caseIndex < 0 ||
      selectedPoint.caseIndex >= caseCount ||
      selectedPoint.kIndex < 0 ||
      selectedPoint.kIndex >= kCount ||
      selectedPoint.modeIndex < 0 ||
      selectedPoint.modeIndex >= modeCount
    ) {
      return null;
    }
    const cell = cubeCellIndex(
      selectedPoint.caseIndex,
      selectedPoint.kIndex,
      selectedPoint.modeIndex,
      kCount,
      modeCount,
    );
    const nextFreq = cube.freqHz?.[cell];
    const nextBranch = cube.branchId ? cube.branchId[cell]! : selectedPoint.modeIndex;
    const nextRetained = isModeFieldRetained(
      cube,
      selectedPoint.caseIndex,
      selectedPoint.kIndex,
      selectedPoint.modeIndex,
    );
    return {
      caseIndex: selectedPoint.caseIndex,
      kIndex: selectedPoint.kIndex,
      modeIndex: selectedPoint.modeIndex,
      branchId: nextBranch,
      freqHz: nextFreq !== undefined && Number.isFinite(nextFreq) ? nextFreq : selectedPoint.freqHz,
      fieldRetained: nextRetained,
    };
  }, [cube, selectedPoint]);

  const safeCaseIndex = Math.max(0, Math.min(cube.header.caseCount - 1, fixedCaseIndex));
  const safeKIndex = Math.max(0, Math.min(cube.header.kCount - 1, fixedKIndex));

  const effectiveXAxis = useMemo<ParametricXAxisChoice>(() => {
    if (xAxis.kind === "k_axis" && cube.header.kCount <= 1) {
      return { kind: "sweep_axis", axisIndex: 0 };
    }
    if (xAxis.kind === "sweep_axis" && xAxis.axisIndex >= cube.axes.length) {
      return { kind: "sweep_axis", axisIndex: 0 };
    }
    return xAxis;
  }, [cube.axes.length, cube.header.kCount, xAxis]);

  const branchOptions = useMemo(
    () => listSelectableBranchOrModeIds(cube, effectiveUseTrackedBranches),
    [cube, effectiveUseTrackedBranches],
  );
  const safeHeatmapBranchId = branchOptions.includes(heatmapBranchId)
    ? heatmapBranchId
    : (branchOptions[0] ?? 0);

  // Pure in-memory 60 FPS projections — zero network calls!
  const extracted1D = useMemo(
    () =>
      extract1DTrackedBranchSeries(cube, {
        xAxis: effectiveXAxis,
        fixedCaseIndex: safeCaseIndex,
        fixedKIndex: safeKIndex,
        colorEncoding,
        useTrackedBranches: effectiveUseTrackedBranches,
      }),
    [colorEncoding, cube, effectiveUseTrackedBranches, effectiveXAxis, safeCaseIndex, safeKIndex],
  );

  const show2DHeatmap = cube.header.kCount > 1 && cube.header.axis0Len > 1 && cube.header.modeCount > 0;
  const extracted2D = useMemo(
    () =>
      show2DHeatmap
        ? extract2DParametricMap(cube, {
            modeOrBranchIndex: safeHeatmapBranchId,
            useTrackedBranches: effectiveUseTrackedBranches,
            metric: heatmapMetric,
            fixedCaseIndex: safeCaseIndex,
          })
        : null,
    [cube, effectiveUseTrackedBranches, heatmapMetric, safeCaseIndex, safeHeatmapBranchId, show2DHeatmap],
  );

  const hasEquilibriumStrip = Boolean(cube.mAvg || cube.eTotalJ);
  const extractedHysteresis = useMemo(
    () =>
      hasEquilibriumStrip
        ? extractCoupledHysteresisStrip(cube, {
            observable: hysteresisObservable,
            axisIndex: effectiveXAxis.kind === "sweep_axis" ? effectiveXAxis.axisIndex : 0,
            fixedInnerSlice: safeCaseIndex,
          })
        : null,
    [cube, effectiveXAxis, hasEquilibriumStrip, hysteresisObservable, safeCaseIndex],
  );

  // Determine whether an on-demand FMVP mode-field fetch should execute
  const shouldFetchModeField = Boolean(
    canUseModeFieldHook &&
      effectiveSelectedPoint !== null &&
      (requestedFieldKind === "equilibrium_m" || effectiveSelectedPoint.fieldRetained),
  );

  // For `view === "phase"` on `eigenmode_dm`, fetch true `(real, imag)` complex
  // components so downstream 3D WebGL `atan2(im, re)` phase, amplitude masking,
  // phasor animation, and chirality are physically exact (never collapsed to {0, π}).
  const requiresComplexPair =
    requestedFieldKind === "eigenmode_dm" && modeFieldView === "phase";

  const primaryModeFieldQuery = useMemo<ParametricModeFieldQuery | null>(() => {
    if (!effectiveSelectedPoint || !shouldFetchModeField) return null;
    if (requestedFieldKind === "equilibrium_m") {
      return {
        case_index: effectiveSelectedPoint.caseIndex,
        field_kind: "equilibrium_m",
        ...(cube.topologyFingerprint
          ? { expected_topology_fingerprint: cube.topologyFingerprint }
          : {}),
      };
    }
    return {
      case_index: effectiveSelectedPoint.caseIndex,
      field_kind: "eigenmode_dm",
      k_index: effectiveSelectedPoint.kIndex,
      mode_index: effectiveSelectedPoint.modeIndex,
      view: requiresComplexPair ? "real" : modeFieldView,
      phase_rad: 0,
      ...(cube.topologyFingerprint
        ? { expected_topology_fingerprint: cube.topologyFingerprint }
        : {}),
    };
  }, [
    cube.topologyFingerprint,
    effectiveSelectedPoint,
    modeFieldView,
    requestedFieldKind,
    requiresComplexPair,
    shouldFetchModeField,
  ]);

  const secondaryModeFieldQuery = useMemo<ParametricModeFieldQuery | null>(() => {
    if (!effectiveSelectedPoint || !shouldFetchModeField || !requiresComplexPair) return null;
    return {
      case_index: effectiveSelectedPoint.caseIndex,
      field_kind: "eigenmode_dm",
      k_index: effectiveSelectedPoint.kIndex,
      mode_index: effectiveSelectedPoint.modeIndex,
      view: "imag",
      phase_rad: 0,
      ...(cube.topologyFingerprint
        ? { expected_topology_fingerprint: cube.topologyFingerprint }
        : {}),
    };
  }, [cube.topologyFingerprint, effectiveSelectedPoint, requiresComplexPair, shouldFetchModeField]);

  const activeQueryKey = useMemo(() => {
    if (!effectiveSelectedPoint || !shouldFetchModeField) return "";
    return parametricModeFieldLeaseId({
      datasetId: cube.datasetId,
      revision: cube.revision,
      fieldKind: requestedFieldKind,
      caseIndex: effectiveSelectedPoint.caseIndex,
      kIndex: effectiveSelectedPoint.kIndex,
      modeIndex: effectiveSelectedPoint.modeIndex,
      view: modeFieldView,
      phaseRad: 0,
    });
  }, [
    cube.datasetId,
    cube.revision,
    effectiveSelectedPoint,
    modeFieldView,
    requestedFieldKind,
    shouldFetchModeField,
  ]);

  const handleModeFieldMetadataChange = useCallback((next: ModeFieldMetaSnapshot) => {
    setModeFieldMeta((prev) => {
      if (
        prev &&
        prev.queryKey === next.queryKey &&
        prev.status === next.status &&
        prev.conflict === next.conflict &&
        prev.errorMessage === next.errorMessage &&
        prev.topologyHash === next.topologyHash &&
        prev.sliceVersion === next.sliceVersion
      ) {
        return prev;
      }
      return next;
    });
  }, []);

  const matchedModeFieldMeta =
    shouldFetchModeField &&
    activeQueryKey.length > 0 &&
    modeFieldMeta?.queryKey === activeQueryKey
      ? modeFieldMeta
      : null;

  const activeFemTopologyAlert =
    femTopologyAlert !== null &&
    activeQueryKey.length > 0 &&
    femTopologyAlert.queryKey === activeQueryKey
      ? femTopologyAlert
      : null;

  const modeFieldInputOutcome = useMemo<ModeFieldSyncInputOutcome>(() => {
    if (!shouldFetchModeField) {
      return { status: "idle" };
    }
    if (!matchedModeFieldMeta || matchedModeFieldMeta.status === "loading") {
      return { status: "loading" };
    }
    if (matchedModeFieldMeta.status === "ready") {
      return { status: "ready", fieldKind: requestedFieldKind };
    }
    if (matchedModeFieldMeta.status === "conflict" && matchedModeFieldMeta.conflict) {
      return { status: "conflict", conflict: matchedModeFieldMeta.conflict };
    }
    if (matchedModeFieldMeta.status === "error") {
      return {
        status: "error",
        error: matchedModeFieldMeta.errorMessage
          ? new Error(matchedModeFieldMeta.errorMessage)
          : null,
      };
    }
    return { status: "idle" };
  }, [matchedModeFieldMeta, requestedFieldKind, shouldFetchModeField]);

  const syncOutcome = useMemo(() => {
    if (activeFemTopologyAlert && effectiveSelectedPoint) {
      return resolvePointFieldSyncOutcome(
        cube,
        effectiveSelectedPoint,
        {
          status: "conflict",
          conflict: {
            kind: "stale_eigen_mode_mesh",
            payload: {
              error_code: "stale_eigen_mode_mesh",
              dataset_id: cube.datasetId,
              expected_topology_fingerprint: activeFemTopologyAlert.expectedFingerprint,
              active_viewport_topology_fingerprint: activeFemTopologyAlert.activeFingerprint,
              message: activeFemTopologyAlert.message,
            },
          },
        },
        { manifest, requestedFieldKind },
      );
    }
    return resolvePointFieldSyncOutcome(cube, effectiveSelectedPoint, modeFieldInputOutcome, {
      manifest,
      requestedFieldKind,
    });
  }, [
    activeFemTopologyAlert,
    cube,
    effectiveSelectedPoint,
    manifest,
    modeFieldInputOutcome,
    requestedFieldKind,
  ]);

  const matchedSliceVersion = matchedModeFieldMeta?.sliceVersion ?? 0;

  // Sync loaded FMVP slice -> DerivedDatasetRegistry payload lease -> analysisContextStore.setActiveResultFieldRef
  // CRITICAL (Review Focus #3): NEVER calls setActiveResultFieldRef(null) on retention omission,
  // stale mesh, or missing/mismatched FEM topology!
  useEffect(() => {
    if (
      syncOutcome.status !== "ready" ||
      syncOutcome.preserveExistingViewportField ||
      syncOutcome.blockStaleMeshRender ||
      !effectiveSelectedPoint ||
      matchedModeFieldMeta?.status !== "ready"
    ) {
      return;
    }

    const sliceEntry = modeFieldSliceStoreRef.current;
    const leaseId = activeQueryKey;
    if (!sliceEntry || sliceEntry.queryKey !== leaseId || !sliceEntry.primary) {
      return;
    }
    if (requiresComplexPair && !sliceEntry.secondary) {
      return;
    }
    if (lastPublishedLeaseRef.current === leaseId) {
      return;
    }

    const primarySlice = sliceEntry.primary;
    const secondarySlice = requiresComplexPair ? sliceEntry.secondary : null;

    let cancelled = false;
    const publishSlice = async () => {
      if (secondarySlice) {
        const pFp = canonicalizeTopologyFingerprint(primarySlice.topologyHash);
        const sFp = canonicalizeTopologyFingerprint(secondarySlice.topologyHash);
        if (
          primarySlice.field.pointCount !== secondarySlice.field.pointCount ||
          (pFp !== null && sFp !== null && pFp !== sFp)
        ) {
          setFemTopologyAlert({
            queryKey: leaseId,
            expectedFingerprint: primarySlice.topologyHash ?? cube.topologyFingerprint ?? "unknown",
            activeFingerprint: secondarySlice.topologyHash ?? "mismatch",
            message:
              "stale_eigen_mode_mesh: complex real/imag mode slices disagree on mesh size or topology fingerprint; preserving active 3D viewport buffer.",
          });
          return;
        }
      }

      const expectedFingerprint =
        primarySlice.topologyHash ?? cube.topologyFingerprint ?? null;
      const expectedCanon = canonicalizeTopologyFingerprint(expectedFingerprint);
      const isFem = manifest?.nominal_mesh?.discretization === "fem";

      let topology: DecodedTopology | null = null;
      if (isFem) {
        const cached = femTopologyCacheRef.current;
        if (
          cached &&
          (expectedCanon === null ||
            canonicalizeTopologyFingerprint(cached.fingerprint) === expectedCanon)
        ) {
          topology = cached.topology;
        }
        if (!topology && kernel?.api) {
          try {
            const scopeKey = kernel.api.getSessionScopeKey?.() ?? undefined;
            if (typeof kernel.api.data?.domain?.topology === "function") {
              const res = await kernel.api.data.domain.topology({ sessionScopeKey: scopeKey });
              if (res.status === "ready") {
                topology = res.data;
              }
            }
            if (!topology && typeof kernel.api.meshing?.sharedDomainTopology === "function") {
              const shared = await kernel.api.meshing.sharedDomainTopology({
                sessionScopeKey: scopeKey,
              });
              if (shared.status === "ready") {
                topology = shared.data;
              }
            }
          } catch {
            topology = null;
          }
        }
        if (cancelled) return;

        const hasNodeIndices = Boolean(
          primarySlice.field.nodeIndices && primarySlice.field.nodeIndices.length > 0,
        );
        const nodeCountMatches = Boolean(
          topology &&
            topology.nodeCount > 0 &&
            (hasNodeIndices
              ? topology.nodeCount >= primarySlice.field.pointCount
              : topology.nodeCount === primarySlice.field.pointCount),
        );
        const actualCanon = canonicalizeTopologyFingerprint(topology?.topologyFingerprint);
        const fingerprintMatches =
          expectedCanon === null || actualCanon === null || actualCanon === expectedCanon;

        if (!topology || !nodeCountMatches || !fingerprintMatches) {
          const reason = !topology
            ? "matching FEM domain topology is unavailable"
            : !nodeCountMatches
              ? `FEM topology nodeCount (${topology.nodeCount}) does not match mode slice pointCount (${primarySlice.field.pointCount})`
              : `FEM topology fingerprint (${topology.topologyFingerprint ?? "unknown"}) does not match mode slice (${expectedFingerprint ?? "unknown"})`;
          setFemTopologyAlert({
            queryKey: leaseId,
            expectedFingerprint: expectedFingerprint ?? "unknown",
            activeFingerprint: topology?.topologyFingerprint ?? "unavailable",
            message: `stale_eigen_mode_mesh: ${reason}. Blocked 1D fallback and preserved active 3D viewport buffer.`,
          });
          return;
        }

        femTopologyCacheRef.current = {
          fingerprint: topology.topologyFingerprint ?? expectedFingerprint,
          topology,
        };
      }
      if (cancelled) return;

      setFemTopologyAlert((prev) => (prev ? null : prev));

      // Store heavy DecodedFieldVector outside React state inside DerivedDatasetRegistry
      if (secondarySlice) {
        derivedRegistry.putPayload(leaseId, {
          realField: primarySlice.field,
          imagField: secondarySlice.field,
          topology,
        });
      } else {
        derivedRegistry.putPayload(leaseId, {
          field: primarySlice.field,
          ...(requestedFieldKind === "eigenmode_dm" ? { fieldView: modeFieldView } : {}),
          topology,
        });
      }

      const sourceId =
        analysisContext.get().activeSource?.id ?? `parametric-cube:${cube.datasetId}`;
      const fieldRef = buildParametricModeFieldRef({
        cube,
        manifest,
        selection: effectiveSelectedPoint,
        fieldKind: requestedFieldKind,
        view: modeFieldView,
        phaseRad: 0,
        sourceId,
        payloadLeaseId: leaseId,
        topologyHash: primarySlice.topologyHash,
      });

      lastPublishedLeaseRef.current = leaseId;
      analysisContext.setActiveResultFieldRef(fieldRef);
      analysisContext.patchFocus({
        datasetId: cube.datasetId,
        datasetRevision: String(cube.revision),
        parametricCubeDatasetId: cube.datasetId,
        branchId: String(effectiveSelectedPoint.branchId),
        modeId: fieldRef.modeId,
        sampleIndex: effectiveSelectedPoint.kIndex,
        pointIndex: effectiveSelectedPoint.caseIndex,
        ...(requestedFieldKind === "eigenmode_dm"
          ? { frequencyHz: effectiveSelectedPoint.freqHz }
          : {}),
        ...(fieldRef.fieldValueT !== undefined ? { fieldValueT: fieldRef.fieldValueT } : {}),
        ...(fieldRef.kVectorRadPerM
          ? {
              kRadPerM: [
                fieldRef.kVectorRadPerM[0],
                fieldRef.kVectorRadPerM[1],
              ] as readonly [number, number],
            }
          : {}),
      });
    };

    void publishSlice();
    return () => {
      cancelled = true;
    };
  }, [
    activeQueryKey,
    analysisContext,
    cube,
    derivedRegistry,
    effectiveSelectedPoint,
    kernel?.api,
    manifest,
    matchedModeFieldMeta?.status,
    matchedSliceVersion,
    modeFieldView,
    requestedFieldKind,
    requiresComplexPair,
    syncOutcome.blockStaleMeshRender,
    syncOutcome.preserveExistingViewportField,
    syncOutcome.status,
  ]);

  const resetLeaseIfExternallyOverwritten = useCallback(() => {
    if (
      lastPublishedLeaseRef.current !== null &&
      analysisContext.get().activeResultFieldRef?.payloadLeaseId !==
        lastPublishedLeaseRef.current
    ) {
      lastPublishedLeaseRef.current = null;
    }
  }, [analysisContext]);

  const handleSelectPoint = useCallback(
    (selection: ParametricPointSelection) => {
      resetLeaseIfExternallyOverwritten();
      setSelectedPoint(selection);
      setRequestedFieldKind("eigenmode_dm");
      setFixedCaseIndex(selection.caseIndex);
      setFixedKIndex(selection.kIndex);
      setStepNotice(null);
      setMaterializeCueStatus(null);
      setFemTopologyAlert((prev) => (prev ? null : prev));
    },
    [resetLeaseIfExternallyOverwritten],
  );

  const handleStepBranch = useCallback(
    (direction: -1 | 1) => {
      if (!effectiveSelectedPoint) return;
      const step = stepAlongTrackedBranch(
        cube,
        effectiveSelectedPoint,
        direction,
        effectiveXAxis,
        {
          useTrackedBranches: effectiveUseTrackedBranches,
        },
      );
      if (step.moved) {
        resetLeaseIfExternallyOverwritten();
        setSelectedPoint(step.selection);
        setRequestedFieldKind("eigenmode_dm");
        setFixedCaseIndex(step.selection.caseIndex);
        setFixedKIndex(step.selection.kIndex);
        setStepNotice(null);
        setMaterializeCueStatus(null);
        setFemTopologyAlert((prev) => (prev ? null : prev));
        return;
      }
      if (step.blockedBy === "switching_boundary") {
        const deltaText = step.boundary
          ? ` (Δm=${step.boundary.max_delta_m.toFixed(2)})`
          : "";
        setStepNotice(`Stopped at SwitchingBoundary${deltaText}`);
      } else if (step.blockedBy === "axis_bound") {
        setStepNotice("Reached axis boundary");
      } else {
        setStepNotice("No continuous branch sample at adjacent step");
      }
    },
    [
      cube,
      effectiveSelectedPoint,
      effectiveUseTrackedBranches,
      effectiveXAxis,
      resetLeaseIfExternallyOverwritten,
    ],
  );

  const handleShowEquilibriumFallback = useCallback(() => {
    if (!effectiveSelectedPoint) return;
    resetLeaseIfExternallyOverwritten();
    setRequestedFieldKind("equilibrium_m");
    setMaterializeCueStatus(null);
    setFemTopologyAlert(null);
  }, [effectiveSelectedPoint, resetLeaseIfExternallyOverwritten]);

  const canMaterializeSingleMode = Boolean(onMaterializeSingleMode);
  const handleMaterializeSingleMode = useCallback(() => {
    if (!effectiveSelectedPoint || !onMaterializeSingleMode) return;
    onMaterializeSingleMode(effectiveSelectedPoint);
    setMaterializeCueStatus(
      `Queued single-mode materialization request for case=${effectiveSelectedPoint.caseIndex}, k=${effectiveSelectedPoint.kIndex}, mode=${effectiveSelectedPoint.modeIndex}.`,
    );
  }, [effectiveSelectedPoint, onMaterializeSingleMode]);

  const canReselectMesh = Boolean(onReselectMesh);
  const handleReselectMesh = useCallback(() => {
    if (!onReselectMesh) return;
    onReselectMesh();
  }, [onReselectMesh]);

  const retentionSummary = formatRetentionPolicySummary(cube.fieldRetention);
  const fpPrefix = cube.topologyFingerprint
    ? cube.topologyFingerprint.slice(0, 18)
    : "unpinned";

  return (
    <section
      aria-label="Parametric Mode Workbench"
      className="fm-parametric-workbench"
      data-slot="parametric-mode-workbench"
    >
      {canUseModeFieldHook && shouldFetchModeField && (
        <ParametricModeFieldResourceBridge
          cache={modeFieldCache}
          datasetId={cube.datasetId}
          enabled={shouldFetchModeField}
          primaryQuery={primaryModeFieldQuery}
          queryKey={activeQueryKey}
          revision={cube.revision}
          runScope={runScope}
          secondaryQuery={secondaryModeFieldQuery}
          sliceStoreRef={modeFieldSliceStoreRef}
          onMetadataChange={handleModeFieldMetadataChange}
        />
      )}

      <header className="fm-parametric-workbench__header">
        <div className="fm-parametric-workbench__title-group">
          <Layers size={15} aria-hidden="true" data-icon />
          <h2>Parametric Mode Workbench</h2>
          <span className="fm-parametric-workbench__dataset-id">{cube.datasetId}</span>
        </div>
        <div className="fm-parametric-workbench__meta">
          <Badge variant={cube.status === "complete" ? "success" : cube.status === "partial" ? "warning" : "danger"}>
            {cube.status} · r{cube.revision}
          </Badge>
          <Badge variant="secondary">
            {cube.header.caseCount} cases · {cube.header.kCount} k · {cube.header.modeCount} modes
          </Badge>
          <Badge variant="default" title={`ModalFieldRetentionPolicy: ${retentionSummary}`}>
            Retention: {cube.fieldRetention.policy}
          </Badge>
          <span className="fm-parametric-workbench__fp" title={cube.topologyFingerprint ?? undefined}>
            mesh {fpPrefix}
          </span>
        </div>
      </header>

      <ParametricDimensionPivotBar
        colorEncoding={colorEncoding}
        cube={cube}
        fixedCaseIndex={safeCaseIndex}
        fixedKIndex={safeKIndex}
        modeFieldView={modeFieldView}
        selectedPoint={effectiveSelectedPoint}
        stepNotice={stepNotice}
        useTrackedBranches={effectiveUseTrackedBranches}
        xAxis={effectiveXAxis}
        onColorEncodingChange={setColorEncoding}
        onFixedCaseIndexChange={setFixedCaseIndex}
        onFixedKIndexChange={setFixedKIndex}
        onModeFieldViewChange={setModeFieldView}
        onStepBranch={handleStepBranch}
        onUseTrackedBranchesChange={handleUseTrackedBranchesChange}
        onXAxisChange={setXAxis}
      />

      {/* Non-destructive 409 stale_eigen_mode_mesh / FEM topology mismatch alert (blocks stale render, preserves charts) */}
      {syncOutcome.status === "stale_mesh" && (
        <div
          className="fm-parametric-banner fm-parametric-banner--danger"
          data-slot="parametric-stale-mesh-banner"
          role="alert"
        >
          <div className="fm-parametric-banner__body">
            <AlertTriangle size={15} aria-hidden="true" data-icon />
            <div className="fm-parametric-banner__copy">
              <strong>Mesh topology mismatch (stale_eigen_mode_mesh)</strong>
              <span>{syncOutcome.noticeMessage}</span>
              {syncOutcome.staleMeshDetails && (
                <span className="fm-parametric-banner__mono">
                  expected: {syncOutcome.staleMeshDetails.expectedTopologyFingerprint} · viewport:{" "}
                  {syncOutcome.staleMeshDetails.activeViewportTopologyFingerprint}
                </span>
              )}
            </div>
          </div>
          <div className="fm-parametric-banner__actions">
            <Button
              data-slot="parametric-reselect-mesh-btn"
              disabled={!canReselectMesh}
              size="sm"
              title={
                canReselectMesh
                  ? "Re-select the matching nominal mesh for this parametric cube"
                  : "Mesh re-selection is not wired in this session; re-select the matching nominal mesh in the workspace mesh panel."
              }
              variant="secondary"
              onClick={handleReselectMesh}
            >
              <RefreshCw size={13} aria-hidden="true" data-icon />
              Re-select mesh
            </Button>
          </div>
        </div>
      )}

      {/* Non-destructive Review Focus #3 retention notice (preserves active 3D WebGL buffer!) */}
      {syncOutcome.status === "omitted_by_retention" && (
        <div
          className="fm-parametric-banner fm-parametric-banner--warning"
          data-slot="parametric-retention-banner"
          role="status"
        >
          <div className="fm-parametric-banner__body">
            <Info size={15} aria-hidden="true" data-icon />
            <div className="fm-parametric-banner__copy">
              <strong>3D eigenmode omitted by retention ({syncOutcome.retentionPolicySummary})</strong>
              <span>{syncOutcome.noticeMessage}</span>
              {!canMaterializeSingleMode && (
                <span className="fm-parametric-banner__mono">
                  On-demand single-mode recomputation is not wired in this session; use Show equilibrium m₀(B) or broader field retention.
                </span>
              )}
              {materializeCueStatus && (
                <span className="fm-parametric-banner__mono">{materializeCueStatus}</span>
              )}
            </div>
          </div>
          <div className="fm-parametric-banner__actions">
            {syncOutcome.canFallbackEquilibriumM && (
              <Button
                data-slot="parametric-show-equilibrium-btn"
                size="sm"
                variant="secondary"
                onClick={handleShowEquilibriumFallback}
              >
                Show equilibrium m₀(B)
              </Button>
            )}
            {syncOutcome.showMaterializeSingleModeCue && (
              <Button
                data-slot="parametric-materialize-mode-btn"
                disabled={!canMaterializeSingleMode}
                size="sm"
                title={
                  canMaterializeSingleMode
                    ? "Request on-demand single-mode recomputation for this point"
                    : "On-demand single-mode recomputation is not yet wired in this session; use Show equilibrium m₀(B) or broader field retention."
                }
                variant="ghost"
                onClick={handleMaterializeSingleMode}
              >
                <Sparkles size={13} aria-hidden="true" data-icon />
                Materialize single mode
              </Button>
            )}
          </div>
        </div>
      )}

      {syncOutcome.status === "ready" && syncOutcome.noticeMessage && (
        <div
          className="fm-parametric-banner fm-parametric-banner--info"
          data-slot="parametric-sync-info-banner"
          role="status"
        >
          <div className="fm-parametric-banner__body">
            <CheckCircle2 size={14} aria-hidden="true" data-icon />
            <span>{syncOutcome.noticeMessage}</span>
          </div>
        </div>
      )}

      {syncOutcome.status === "error" && syncOutcome.noticeMessage && (
        <div
          className="fm-parametric-banner fm-parametric-banner--danger"
          data-slot="parametric-error-banner"
          role="alert"
        >
          <div className="fm-parametric-banner__body">
            <AlertTriangle size={14} aria-hidden="true" data-icon />
            <span>{syncOutcome.noticeMessage}</span>
          </div>
        </div>
      )}

      <ParametricBranchChartCard
        colorEncoding={colorEncoding}
        extracted={extracted1D}
        selectedPoint={effectiveSelectedPoint}
        onSelectPoint={handleSelectPoint}
        onStepBranch={handleStepBranch}
      />

      {extracted2D && (
        <Parametric2DHeatmapCard
          branchOptions={branchOptions}
          branchOrModeIndex={safeHeatmapBranchId}
          mapData={extracted2D}
          metric={heatmapMetric}
          selectedPoint={effectiveSelectedPoint}
          useTrackedBranches={effectiveUseTrackedBranches}
          onBranchOrModeChange={setHeatmapBranchId}
          onMetricChange={setHeatmapMetric}
          onSelectCell={handleSelectPoint}
        />
      )}

      {extractedHysteresis && (
        <CoupledHysteresisStripCard
          activeCaseIndex={safeCaseIndex}
          observable={hysteresisObservable}
          strip={extractedHysteresis}
          onObservableChange={setHysteresisObservable}
          onSelectCaseIndex={setFixedCaseIndex}
        />
      )}
    </section>
  );
}

function ParametricModeWorkbenchFromResources({
  datasetId,
  runScope,
  defaultXAxis,
  requireKAxis,
  analysisContext,
  derivedRegistry,
  modeFieldCache,
  onMaterializeSingleMode,
  onReselectMesh,
}: {
  readonly datasetId: string;
  readonly runScope?: ParametricCubeRunScope | null;
  readonly defaultXAxis?: ParametricXAxisChoice;
  readonly requireKAxis?: boolean;
  readonly analysisContext?: AnalysisContextStore;
  readonly derivedRegistry?: DerivedDatasetRegistry;
  readonly modeFieldCache?: ParametricModeFieldLruCache;
  readonly onMaterializeSingleMode?: (selection: ParametricPointSelection) => void;
  readonly onReselectMesh?: () => void;
}): JSX.Element | null {
  const manifestRes = useParametricCubeManifestResource(datasetId, { runScope });
  const revision = manifestRes.data?.revision ?? null;
  const tensorRes = useParametricCubeTensorResource(datasetId, revision, {
    enabled: revision !== null,
    runScope,
  });

  if (requireKAxis && manifestRes.data && manifestRes.data.k_count <= 1) {
    return null;
  }

  if (manifestRes.status === "loading" || tensorRes.status === "loading") {
    return (
      <div
        className="fm-parametric-banner fm-parametric-banner--info"
        data-slot="parametric-workbench-loading"
        role="status"
      >
        Loading parametric cube {datasetId}…
      </div>
    );
  }

  if (manifestRes.status === "error" || tensorRes.status === "error") {
    const errMsg =
      tensorRes.error?.message ??
      manifestRes.error?.message ??
      "Could not load parametric cube tensor.";
    return (
      <div
        className="fm-parametric-banner fm-parametric-banner--danger"
        data-slot="parametric-workbench-error"
        role="alert"
      >
        <AlertTriangle size={14} aria-hidden="true" data-icon />
        <span>Parametric cube error ({datasetId}): {errMsg}</span>
      </div>
    );
  }

  if (!tensorRes.data) {
    return null;
  }

  if (requireKAxis && tensorRes.data.header.kCount <= 1) {
    return null;
  }

  return (
    <ParametricModeWorkbenchBody
      key={`${runScope?.runId ?? "session"}:${tensorRes.data.datasetId}`}
      analysisContextOverride={analysisContext}
      cube={tensorRes.data}
      defaultXAxis={defaultXAxis}
      derivedRegistryOverride={derivedRegistry}
      manifest={manifestRes.data ?? null}
      modeFieldCache={modeFieldCache}
      runScope={runScope}
      onMaterializeSingleMode={onMaterializeSingleMode}
      onReselectMesh={onReselectMesh}
    />
  );
}

/**
 * Unified `Parametric Mode Workbench` (`f(B)`, `f(k)`, `f(B, k)`, coupled
 * equilibrium strip) backed by a single `FMPC01` binary tensor download and
 * bounded LRU `FMVP` 3D mode-field sync into the single Control Room WebGL viewport.
 */
export function ParametricModeWorkbench({
  datasetId = null,
  runScope = null,
  cube = null,
  manifest = null,
  defaultXAxis,
  requireKAxis = false,
  analysisContext,
  derivedRegistry,
  modeFieldCache,
  onMaterializeSingleMode,
  onReselectMesh,
}: ParametricModeWorkbenchProps): JSX.Element | null {
  const kernel = useOptionalKernel();

  if (cube) {
    if (requireKAxis && cube.header.kCount <= 1) {
      return null;
    }
    return (
      <ParametricModeWorkbenchBody
        key={`${runScope?.runId ?? "session"}:${cube.datasetId}`}
        analysisContextOverride={analysisContext}
        cube={cube}
        defaultXAxis={defaultXAxis}
        derivedRegistryOverride={derivedRegistry}
        manifest={manifest}
        modeFieldCache={modeFieldCache}
        runScope={runScope}
        onMaterializeSingleMode={onMaterializeSingleMode}
        onReselectMesh={onReselectMesh}
      />
    );
  }

  const normalizedId = datasetId?.trim() ?? "";
  if (!normalizedId || !kernel?.resources) {
    return null;
  }

  return (
    <ParametricModeWorkbenchFromResources
      analysisContext={analysisContext}
      datasetId={normalizedId}
      defaultXAxis={defaultXAxis}
      derivedRegistry={derivedRegistry}
      modeFieldCache={modeFieldCache}
      requireKAxis={requireKAxis}
      runScope={runScope}
      onMaterializeSingleMode={onMaterializeSingleMode}
      onReselectMesh={onReselectMesh}
    />
  );
}
