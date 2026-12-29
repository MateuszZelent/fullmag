"use client";

import { useContext, useEffect, useMemo, useState, type JSX } from "react";
import { Atom } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";

import {
  findCatalogRunForSource,
  useAnalysisContextSelector,
  useAnalysisRunCatalogSync,
  useAnalysisRunCatalogSelector,
  useDerivedDatasetRegistry,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import { ModalPublicationStatusBanner } from "@/modules/inspector/public";
import {
  ParametricModeWorkbench,
  resolveActiveParametricCubeDatasetId,
} from "@/modules/analysis-parametric/public";
import { eigensolveBulkModeLoader } from "./bulkModeLoader";
import { EigenmodeSpectrumCard } from "./components/EigenmodeSpectrumCard";
import { EigensolveLeftPanel } from "./components/EigensolveLeftPanel";
import { EIGENSOLVE_RIGHT_TOOL_PANELS } from "./components/EigensolveRightToolPanels";
import { ModeThumbnailStrip } from "./components/ModeThumbnailStrip";
import { OverlapMatrixCard } from "./components/OverlapMatrixCard";
import { SignedStiffnessCard } from "./components/SignedStiffnessCard";
import { resolveEigensolveBundle } from "./eigensolveModel";
import {
  eigensolveModuleStore,
  resolveEigensolveSelectionForOwner,
  resolveEigensolveSourceKeys,
  useEigensolveApiScope,
  useEigensolveSelector,
} from "./eigensolveStore";
import { useEigensolveSessionSync } from "./useEigensolveSessionSync";

export function EigensolveSyncController(): null {
  useAnalysisRunCatalogSync("analysis.eigensolve");
  useEigensolveSessionSync({ syncMaterial: true });
  return null;
}

function EigensolveCenterWorkspace(_props: AnalyzeModuleWorkspaceProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const parametricCubeDatasetId = useAnalysisContextSelector(
    (s) => s.parametricCubeDatasetId ?? null,
  );
  const activeResultFieldRef = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const focus = useAnalysisContextSelector((s) => s.focus);
  const focusDatasetId = focus?.datasetId ?? null;
  const focusStageId = focus?.stageId ?? null;
  const { activeSessionId, activeSessionScopeKey } = useEigensolveApiScope(kernelApi);
  const [rev, setRev] = useState(0);

  useEffect(() => {
    const unsubReg = derivedRegistry.subscribe(() => setRev((n) => n + 1));
    const unsubLru = eigensolveBulkModeLoader.subscribe(() => setRev((n) => n + 1));
    return () => {
      unsubReg();
      unsubLru();
    };
  }, [derivedRegistry]);

  const catalogRevision = useAnalysisRunCatalogSelector((s) => s.revision);
  const { pinnedSourceId: scopedSourceKey, diagSourceKey: expectedDiagSourceKey } =
    resolveEigensolveSourceKeys({
      activeSourceId: activeSource?.id ?? null,
      api: kernelApi,
      activeSessionId,
      activeSessionScopeKey,
      focusDatasetId,
      focusStageId,
      catalogRevision,
    });
  const activeCatalogRun = useAnalysisRunCatalogSelector((s) =>
    findCatalogRunForSource(s.runs, activeSource, s),
  );
  const windowDiagnostics = useEigensolveSelector((s) => s.windowDiagnostics);
  const scopedWindowCompleteness =
    windowDiagnostics.sourceKey === expectedDiagSourceKey
      ? windowDiagnostics.completeness
      : null;
  const sortBy = useEigensolveSelector((s) => s.sortBy);
  const kSampleFilter = useEigensolveSelector((s) => s.kSampleFilter);
  const selectionOwnerKey = useEigensolveSelector((s) => s.selectionOwnerKey);
  const rawSelectedModeId = useEigensolveSelector((s) => s.selectedModeId);
  const rawComparePairIds = useEigensolveSelector((s) => s.comparePairIds);
  const { selectedModeId } = resolveEigensolveSelectionForOwner(
    {
      selectionOwnerKey,
      selectedModeId: rawSelectedModeId,
      comparePairIds: rawComparePairIds,
    },
    scopedSourceKey,
  );
  const allowClientStiffnessEstimate = useEigensolveSelector((s) => s.allowClientStiffnessEstimate);
  const material = useEigensolveSelector((s) => s.material);
  const nativeModes = useEigensolveSelector((s) => s.nativeModes);

  const scopedNativeModes =
    scopedSourceKey && nativeModes.sourceId === scopedSourceKey ? nativeModes.modes : undefined;
  const nativeStatus =
    scopedSourceKey && nativeModes.sourceId === scopedSourceKey ? nativeModes.status : "idle";
  const nativeError =
    scopedSourceKey && nativeModes.sourceId === scopedSourceKey ? nativeModes.error : null;

  const fallbackActiveRef =
    activeResultFieldRef &&
    activeResultFieldRef.sourceKind === "eigen-mode" &&
    (!activeSource || activeResultFieldRef.sourceId === activeSource.id)
      ? activeResultFieldRef
      : null;

  const bundle = useMemo(() => {
    void rev;
    void activeSessionId;
    return resolveEigensolveBundle({
      activeSource,
      activeDerivedDatasetId,
      registry: derivedRegistry,
      loader: eigensolveBulkModeLoader,
      sortBy,
      selectedModeId,
      allowClientStiffnessEstimate,
      material,
      fallbackActiveRef,
      api: kernelApi,
      ...(activeSessionScopeKey ? { cacheScope: { sessionScopeKey: activeSessionScopeKey } } : {}),
      ...(scopedNativeModes && scopedNativeModes.length > 0
        ? { explicitModes: scopedNativeModes }
        : {}),
    });
  }, [
    activeDerivedDatasetId,
    activeSessionId,
    activeSessionScopeKey,
    activeSource,
    allowClientStiffnessEstimate,
    derivedRegistry,
    fallbackActiveRef,
    kernelApi,
    material,
    rev,
    scopedNativeModes,
    selectedModeId,
    sortBy,
  ]);

  const isMultiK = bundle.spectrumContext.kind === "dispersion";
  const activeKSampleFilter =
    isMultiK &&
    kSampleFilter &&
    bundle.spectrumContext.kPoints.some((pt) => pt.sampleId === kSampleFilter)
      ? kSampleFilter
      : null;
  const visibleThumbnailModes = activeKSampleFilter
    ? bundle.sortedModes.filter(
        (m) => (m.sampleId ?? `sample-${m.sampleIndex ?? 0}`) === activeKSampleFilter,
      )
    : bundle.sortedModes;

  const resolvedParametricCubeId = useMemo(() => {
    void rev;
    return resolveActiveParametricCubeDatasetId(
      {
        activeSource,
        activeDerivedDatasetId,
        parametricCubeDatasetId,
        focus,
      },
      derivedRegistry,
    );
  }, [
    activeDerivedDatasetId,
    activeSource,
    derivedRegistry,
    focus,
    parametricCubeDatasetId,
    rev,
  ]);

  const effectiveModeCount =
    nativeStatus === "ready"
      ? bundle.sortedModes.length
      : Math.max(bundle.sortedModes.length, activeCatalogRun?.mode_count ?? 0);

  return (
    <div
      className="fm-analysis-plots"
      style={{
        display: "flex",
        flexDirection: "column",
        gap: "var(--fm-space-3)",
        minInlineSize: 0,
        scrollbarGutter: "stable",
        overscrollBehavior: "contain",
      }}
    >
      <ModalPublicationStatusBanner
        moduleTitle="Eigensolve"
        catalogRun={activeCatalogRun}
        modeCount={effectiveModeCount}
        spectrumConfirmed={nativeStatus === "ready" || activeCatalogRun?.mode_count === 0}
        windowCompleteness={scopedWindowCompleteness}
      />

      {resolvedParametricCubeId && (
        <ParametricModeWorkbench
          datasetId={resolvedParametricCubeId}
          defaultXAxis={{ kind: "sweep_axis", axisIndex: 0 }}
          runScope={
            activeSource?.kind === "saved-run"
              ? {
                  runId: activeSource.runId,
                  folderPath: activeSource.folderPath,
                  projectId: activeSource.projectId,
                }
              : null
          }
        />
      )}

      {nativeStatus === "loading" && !bundle.hasRealModes && (
        <div
          role="status"
          style={{
            padding: "var(--fm-space-2) var(--fm-space-3)",
            border: "1px solid var(--fm-border-default)",
            borderRadius: "var(--fm-radius-md)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
            color: "var(--fm-text-secondary)",
          }}
        >
          Loading saved eigenmode spectrum manifest for {activeSource?.label}…
        </div>
      )}
      {nativeStatus === "error" && !bundle.hasRealModes && nativeError && (
        <div
          role="alert"
          style={{
            padding: "var(--fm-space-2) var(--fm-space-3)",
            border: "1px solid var(--fm-danger)",
            borderRadius: "var(--fm-radius-md)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
            color: "var(--fm-danger-text)",
          }}
        >
          Could not load eigenmode spectrum: {nativeError}
        </div>
      )}

      <EigenmodeSpectrumCard
        bundle={bundle}
        loader={eigensolveBulkModeLoader}
        ownerScopeKey={scopedSourceKey}
      />

      <ModeThumbnailStrip
        modes={visibleThumbnailModes}
        ownerScopeKey={scopedSourceKey}
        selectedModeId={bundle.selectedMode?.id ?? null}
        isMultiK={isMultiK}
      />

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 320px), 1fr))",
          gap: "var(--fm-space-3)",
          minInlineSize: 0,
        }}
      >
        <SignedStiffnessCard
          stiffness={bundle.stiffness}
          selectedModeLabel={bundle.selectedMode?.label ?? null}
        />
        <OverlapMatrixCard
          bundle={bundle}
          loader={eigensolveBulkModeLoader}
          ownerScopeKey={scopedSourceKey ?? undefined}
        />
      </div>
    </div>
  );
}

export const eigensolveAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.eigensolve",
  label: "Eigensolve",
  icon: Atom,
  order: 40,
  acceptsSources: ["active-study", "saved-run"],
  acceptsDatasetKinds: ["eigen_spectrum", "parametric_cube"],
  supportsBatchFolder: false,
  SyncController: EigensolveSyncController,
  LeftPanel: EigensolveLeftPanel,
  CenterWorkspace: EigensolveCenterWorkspace,
  RightToolPanels: EIGENSOLVE_RIGHT_TOOL_PANELS,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "split-2d",
  },
  commands: [
    {
      id: "analysis.eigensolve.evict-lru",
      title: "Clear Eigenmode Vector Cache",
      shortTitle: "Clear Cache",
      group: "analysis.eigensolve",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        eigensolveBulkModeLoader.clear();
        eigensolveModuleStore.cancelBulkLoadTransfer();
        eigensolveModuleStore.patchState({ bulkLoadProgress: null });
        return { status: "completed" };
      },
    },
  ],
};

export default eigensolveAnalysisPlugin;
