"use client";

import { AlertTriangle, CheckCircle2, Info, Layers, RefreshCw, Sparkles } from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type JSX,
} from "react";

import {
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import type {
  ParametricCubeManifestResource,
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
  type ParametricModeFieldLruCache,
  type ParametricModeFieldResourceResult,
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
  extract1DTrackedBranchSeries,
  extract2DParametricMap,
  extractCoupledHysteresisStrip,
  formatRetentionPolicySummary,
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

interface ModeFieldResourceBridgeProps {
  readonly queryKey: string;
  readonly datasetId: string;
  readonly revision: number;
  readonly query: ParametricModeFieldQuery | null;
  readonly enabled: boolean;
  readonly cache?: ParametricModeFieldLruCache;
  readonly onSnapshot: (queryKey: string, result: ParametricModeFieldResourceResult) => void;
}

function ParametricModeFieldResourceBridge({
  queryKey,
  datasetId,
  revision,
  query,
  enabled,
  cache,
  onSnapshot,
}: ModeFieldResourceBridgeProps): null {
  const result = useParametricCubeModeFieldResource(datasetId, revision, query, {
    enabled,
    cache,
  });

  useEffect(() => {
    onSnapshot(queryKey, result);
  }, [onSnapshot, queryKey, result]);

  return null;
}

interface ParametricModeWorkbenchBodyProps {
  readonly cube: DecodedParametricCube;
  readonly manifest: ParametricCubeManifestResource | null;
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
  const [modeFieldSnapshot, setModeFieldSnapshot] = useState<{
    readonly queryKey: string;
    readonly result: ParametricModeFieldResourceResult;
  } | null>(null);

  const lastPublishedLeaseRef = useRef<string | null>(null);
  const femTopologyCacheRef = useRef<{
    readonly fingerprint: string | null;
    readonly topology: DecodedTopology;
  } | null>(null);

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
    () => listSelectableBranchOrModeIds(cube, useTrackedBranches),
    [cube, useTrackedBranches],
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
        useTrackedBranches,
      }),
    [colorEncoding, cube, effectiveXAxis, safeCaseIndex, safeKIndex, useTrackedBranches],
  );

  const show2DHeatmap = cube.header.kCount > 1 && cube.header.axis0Len > 1 && cube.header.modeCount > 0;
  const extracted2D = useMemo(
    () =>
      show2DHeatmap
        ? extract2DParametricMap(cube, {
            modeOrBranchIndex: safeHeatmapBranchId,
            useTrackedBranches,
            metric: heatmapMetric,
            fixedCaseIndex: safeCaseIndex,
          })
        : null,
    [cube, heatmapMetric, safeCaseIndex, safeHeatmapBranchId, show2DHeatmap, useTrackedBranches],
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
      selectedPoint !== null &&
      (requestedFieldKind === "equilibrium_m" || selectedPoint.fieldRetained),
  );

  const modeFieldQuery = useMemo<ParametricModeFieldQuery | null>(() => {
    if (!selectedPoint || !shouldFetchModeField) return null;
    if (requestedFieldKind === "equilibrium_m") {
      return {
        case_index: selectedPoint.caseIndex,
        field_kind: "equilibrium_m",
        ...(cube.topologyFingerprint
          ? { expected_topology_fingerprint: cube.topologyFingerprint }
          : {}),
      };
    }
    return {
      case_index: selectedPoint.caseIndex,
      field_kind: "eigenmode_dm",
      k_index: selectedPoint.kIndex,
      mode_index: selectedPoint.modeIndex,
      view: modeFieldView,
      phase_rad: 0,
      ...(cube.topologyFingerprint
        ? { expected_topology_fingerprint: cube.topologyFingerprint }
        : {}),
    };
  }, [cube.topologyFingerprint, modeFieldView, requestedFieldKind, selectedPoint, shouldFetchModeField]);

  const activeQueryKey = useMemo(() => {
    if (!selectedPoint || !shouldFetchModeField) return "";
    return parametricModeFieldLeaseId({
      datasetId: cube.datasetId,
      revision: cube.revision,
      fieldKind: requestedFieldKind,
      caseIndex: selectedPoint.caseIndex,
      kIndex: selectedPoint.kIndex,
      modeIndex: selectedPoint.modeIndex,
      view: modeFieldView,
      phaseRad: 0,
    });
  }, [
    cube.datasetId,
    cube.revision,
    modeFieldView,
    requestedFieldKind,
    selectedPoint,
    shouldFetchModeField,
  ]);

  const handleModeFieldSnapshot = useCallback(
    (queryKey: string, result: ParametricModeFieldResourceResult) => {
      setModeFieldSnapshot({ queryKey, result });
    },
    [],
  );

  const matchedModeFieldResult =
    shouldFetchModeField &&
    activeQueryKey.length > 0 &&
    modeFieldSnapshot?.queryKey === activeQueryKey
      ? modeFieldSnapshot.result
      : null;

  const modeFieldInputOutcome = useMemo<ModeFieldSyncInputOutcome>(() => {
    if (!shouldFetchModeField) {
      return { status: "idle" };
    }
    if (!matchedModeFieldResult || matchedModeFieldResult.status === "loading") {
      return { status: "loading" };
    }
    if (matchedModeFieldResult.status === "ready" && matchedModeFieldResult.slice) {
      return { status: "ready", fieldKind: requestedFieldKind };
    }
    if (matchedModeFieldResult.status === "conflict" && matchedModeFieldResult.conflict) {
      return { status: "conflict", conflict: matchedModeFieldResult.conflict };
    }
    if (matchedModeFieldResult.status === "error") {
      return { status: "error", error: matchedModeFieldResult.error };
    }
    return { status: "idle" };
  }, [matchedModeFieldResult, requestedFieldKind, shouldFetchModeField]);

  const syncOutcome = useMemo(
    () =>
      resolvePointFieldSyncOutcome(cube, selectedPoint, modeFieldInputOutcome, {
        manifest,
        requestedFieldKind,
      }),
    [cube, manifest, modeFieldInputOutcome, requestedFieldKind, selectedPoint],
  );

  // Sync loaded FMVP slice -> DerivedDatasetRegistry payload lease -> analysisContextStore.setActiveResultFieldRef
  // CRITICAL (Review Focus #3): NEVER calls setActiveResultFieldRef(null) on retention omission or stale mesh!
  useEffect(() => {
    if (
      syncOutcome.status !== "ready" ||
      syncOutcome.preserveExistingViewportField ||
      syncOutcome.blockStaleMeshRender ||
      !selectedPoint ||
      !matchedModeFieldResult?.slice
    ) {
      return;
    }

    const slice = matchedModeFieldResult.slice;
    const leaseId = activeQueryKey;
    if (lastPublishedLeaseRef.current === leaseId) {
      return;
    }

    let cancelled = false;
    const publishSlice = async () => {
      const expectedFingerprint = slice.topologyHash ?? cube.topologyFingerprint ?? null;
      let topology: DecodedTopology | null =
        femTopologyCacheRef.current?.fingerprint === expectedFingerprint
          ? femTopologyCacheRef.current.topology
          : null;
      const isFem = manifest?.nominal_mesh?.discretization === "fem";
      if (isFem && !topology && kernel?.api) {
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
          if (topology) {
            femTopologyCacheRef.current = {
              fingerprint: expectedFingerprint,
              topology,
            };
          }
        } catch {
          // Keep null topology fallback cleanly without crashing sync.
        }
      }
      if (cancelled) return;

      // Store heavy DecodedFieldVector outside React state inside DerivedDatasetRegistry
      derivedRegistry.putPayload(leaseId, {
        field: slice.field,
        topology,
      });

      const sourceId =
        analysisContext.get().activeSource?.id ?? `parametric-cube:${cube.datasetId}`;
      const fieldRef = buildParametricModeFieldRef({
        cube,
        manifest,
        selection: selectedPoint,
        fieldKind: requestedFieldKind,
        view: modeFieldView,
        phaseRad: 0,
        sourceId,
        payloadLeaseId: leaseId,
        topologyHash: slice.topologyHash,
      });

      lastPublishedLeaseRef.current = leaseId;
      analysisContext.setActiveResultFieldRef(fieldRef);
      analysisContext.patchFocus({
        datasetId: cube.datasetId,
        datasetRevision: String(cube.revision),
        parametricCubeDatasetId: cube.datasetId,
        branchId: String(selectedPoint.branchId),
        modeId: fieldRef.modeId,
        sampleIndex: selectedPoint.kIndex,
        pointIndex: selectedPoint.caseIndex,
        ...(requestedFieldKind === "eigenmode_dm"
          ? { frequencyHz: selectedPoint.freqHz }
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
    kernel?.api,
    manifest,
    matchedModeFieldResult?.slice,
    modeFieldView,
    requestedFieldKind,
    selectedPoint,
    syncOutcome.blockStaleMeshRender,
    syncOutcome.preserveExistingViewportField,
    syncOutcome.status,
  ]);

  const handleSelectPoint = useCallback(
    (selection: ParametricPointSelection) => {
      if (
        lastPublishedLeaseRef.current !== null &&
        analysisContext.get().activeResultFieldRef?.payloadLeaseId !==
          lastPublishedLeaseRef.current
      ) {
        lastPublishedLeaseRef.current = null;
      }
      setSelectedPoint(selection);
      setRequestedFieldKind("eigenmode_dm");
      setFixedCaseIndex(selection.caseIndex);
      setFixedKIndex(selection.kIndex);
      setStepNotice(null);
      setMaterializeCueStatus(null);
    },
    [analysisContext],
  );

  const handleStepBranch = useCallback(
    (direction: -1 | 1) => {
      if (!selectedPoint) return;
      const step = stepAlongTrackedBranch(cube, selectedPoint, direction, effectiveXAxis, {
        useTrackedBranches,
      });
      if (step.moved) {
        setSelectedPoint(step.selection);
        setRequestedFieldKind("eigenmode_dm");
        setFixedCaseIndex(step.selection.caseIndex);
        setFixedKIndex(step.selection.kIndex);
        setStepNotice(null);
        setMaterializeCueStatus(null);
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
    [cube, effectiveXAxis, selectedPoint, useTrackedBranches],
  );

  const handleShowEquilibriumFallback = useCallback(() => {
    if (!selectedPoint) return;
    setRequestedFieldKind("equilibrium_m");
    setMaterializeCueStatus(null);
  }, [selectedPoint]);

  const handleMaterializeSingleMode = useCallback(() => {
    if (!selectedPoint) return;
    if (onMaterializeSingleMode) {
      onMaterializeSingleMode(selectedPoint);
    }
    setMaterializeCueStatus(
      `Queued single-mode materialization request for case=${selectedPoint.caseIndex}, k=${selectedPoint.kIndex}, mode=${selectedPoint.modeIndex}.`,
    );
  }, [onMaterializeSingleMode, selectedPoint]);

  const handleReselectMesh = useCallback(() => {
    if (onReselectMesh) {
      onReselectMesh();
      return;
    }
    matchedModeFieldResult?.refetch();
  }, [matchedModeFieldResult, onReselectMesh]);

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
          query={modeFieldQuery}
          queryKey={activeQueryKey}
          revision={cube.revision}
          onSnapshot={handleModeFieldSnapshot}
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
        selectedPoint={selectedPoint}
        stepNotice={stepNotice}
        useTrackedBranches={useTrackedBranches}
        xAxis={effectiveXAxis}
        onColorEncodingChange={setColorEncoding}
        onFixedCaseIndexChange={setFixedCaseIndex}
        onFixedKIndexChange={setFixedKIndex}
        onModeFieldViewChange={setModeFieldView}
        onStepBranch={handleStepBranch}
        onUseTrackedBranchesChange={setUseTrackedBranches}
        onXAxisChange={setXAxis}
      />

      {/* Non-destructive 409 stale_eigen_mode_mesh alert (blocks stale render, preserves charts) */}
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
              size="sm"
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
                size="sm"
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
        selectedPoint={selectedPoint}
        onSelectPoint={handleSelectPoint}
        onStepBranch={handleStepBranch}
      />

      {extracted2D && (
        <Parametric2DHeatmapCard
          branchOptions={branchOptions}
          branchOrModeIndex={safeHeatmapBranchId}
          mapData={extracted2D}
          metric={heatmapMetric}
          selectedPoint={selectedPoint}
          useTrackedBranches={useTrackedBranches}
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
  defaultXAxis,
  requireKAxis,
  analysisContext,
  derivedRegistry,
  modeFieldCache,
  onMaterializeSingleMode,
  onReselectMesh,
}: {
  readonly datasetId: string;
  readonly defaultXAxis?: ParametricXAxisChoice;
  readonly requireKAxis?: boolean;
  readonly analysisContext?: AnalysisContextStore;
  readonly derivedRegistry?: DerivedDatasetRegistry;
  readonly modeFieldCache?: ParametricModeFieldLruCache;
  readonly onMaterializeSingleMode?: (selection: ParametricPointSelection) => void;
  readonly onReselectMesh?: () => void;
}): JSX.Element | null {
  const manifestRes = useParametricCubeManifestResource(datasetId);
  const revision = manifestRes.data?.revision ?? null;
  const tensorRes = useParametricCubeTensorResource(datasetId, revision, {
    enabled: revision !== null,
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
      key={tensorRes.data.datasetId}
      analysisContextOverride={analysisContext}
      cube={tensorRes.data}
      defaultXAxis={defaultXAxis}
      derivedRegistryOverride={derivedRegistry}
      manifest={manifestRes.data ?? null}
      modeFieldCache={modeFieldCache}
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
        key={cube.datasetId}
        analysisContextOverride={analysisContext}
        cube={cube}
        defaultXAxis={defaultXAxis}
        derivedRegistryOverride={derivedRegistry}
        manifest={manifest}
        modeFieldCache={modeFieldCache}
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
      onMaterializeSingleMode={onMaterializeSingleMode}
      onReselectMesh={onReselectMesh}
    />
  );
}
