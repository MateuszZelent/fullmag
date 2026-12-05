"use client";

import { useContext, useEffect, useMemo, useRef, useState, type JSX } from "react";
import { Atom } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";

import {
  derivedDatasetRegistry,
  useAnalysisContextSelector,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import { eigensolveBulkModeLoader } from "./bulkModeLoader";
import { EigensolveLeftPanel } from "./components/EigensolveLeftPanel";
import { EIGENSOLVE_RIGHT_TOOL_PANELS } from "./components/EigensolveRightToolPanels";
import { ModeThumbnailStrip } from "./components/ModeThumbnailStrip";
import { OverlapMatrixCard } from "./components/OverlapMatrixCard";
import { SignedStiffnessCard } from "./components/SignedStiffnessCard";
import {
  loadNativeEigenModesForSource,
  resolveEigensolveBundle,
} from "./eigensolveModel";
import {
  eigensolveModuleStore,
  INITIAL_NATIVE_EIGEN_MODES_STATE,
  useEigensolveSelector,
} from "./eigensolveStore";

function EigensolveCenterWorkspace(_props: AnalyzeModuleWorkspaceProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const [rev, setRev] = useState(0);

  useEffect(() => {
    const unsubReg = derivedDatasetRegistry.subscribe(() => setRev((n) => n + 1));
    const unsubLru = eigensolveBulkModeLoader.subscribe(() => setRev((n) => n + 1));
    return () => {
      unsubReg();
      unsubLru();
    };
  }, []);

  const prevSourceIdRef = useRef<string | null>(activeSource?.id ?? null);
  useEffect(() => {
    const nextId = activeSource?.id ?? null;
    if (prevSourceIdRef.current !== nextId) {
      prevSourceIdRef.current = nextId;
      eigensolveModuleStore.patchState({
        selectedModeId: null,
        comparePairIds: null,
      });
    }
  }, [activeSource?.id]);

  // Load native eigen_spectrum manifest/items whenever a saved-run or active-study is active
  // so opening a persisted eigensolve run works even when derivedDatasetRegistry is empty.
  useEffect(() => {
    if (!activeSource || (activeSource.kind !== "saved-run" && activeSource.kind !== "active-study")) {
      eigensolveModuleStore.patchState({ nativeModes: INITIAL_NATIVE_EIGEN_MODES_STATE });
      return;
    }
    const pinnedSourceId = activeSource.id;
    const controller = new AbortController();
    let alive = true;

    eigensolveModuleStore.patchState({
      nativeModes: {
        sourceId: pinnedSourceId,
        status: "loading",
        modes: [],
        error: null,
      },
    });

    void loadNativeEigenModesForSource(
      activeSource,
      {
        clientOptions: {
          ...(kernel?.api ? { api: kernel.api } : {}),
          sessionless: true,
        },
      },
      controller.signal,
    )
      .then((loaded) => {
        if (!alive || controller.signal.aborted) return;
        eigensolveModuleStore.patchState({
          nativeModes: {
            sourceId: pinnedSourceId,
            status: "ready",
            modes: loaded.modes,
            error: null,
          },
        });
      })
      .catch((err) => {
        if (!alive || controller.signal.aborted) return;
        const message =
          err instanceof Error ? err.message : "Failed to load eigenmode spectrum manifest.";
        eigensolveModuleStore.patchState({
          nativeModes: {
            sourceId: pinnedSourceId,
            status: "error",
            modes: [],
            error: message,
          },
        });
      });

    return () => {
      alive = false;
      controller.abort();
    };
  }, [activeSource, kernel?.api]);

  const sortBy = useEigensolveSelector((s) => s.sortBy);
  const selectedModeId = useEigensolveSelector((s) => s.selectedModeId);
  const allowClientStiffnessEstimate = useEigensolveSelector((s) => s.allowClientStiffnessEstimate);
  const material = useEigensolveSelector((s) => s.material);
  const nativeModes = useEigensolveSelector((s) => s.nativeModes);

  const scopedNativeModes =
    activeSource && nativeModes.sourceId === activeSource.id ? nativeModes.modes : undefined;
  const nativeStatus =
    activeSource && nativeModes.sourceId === activeSource.id ? nativeModes.status : "idle";
  const nativeError =
    activeSource && nativeModes.sourceId === activeSource.id ? nativeModes.error : null;

  const bundle = useMemo(() => {
    void rev;
    return resolveEigensolveBundle({
      activeSource,
      activeDerivedDatasetId,
      registry: derivedDatasetRegistry,
      loader: eigensolveBulkModeLoader,
      sortBy,
      selectedModeId,
      allowClientStiffnessEstimate,
      material,
      ...(scopedNativeModes && scopedNativeModes.length > 0
        ? { explicitModes: scopedNativeModes }
        : {}),
    });
  }, [
    activeDerivedDatasetId,
    activeSource,
    allowClientStiffnessEstimate,
    material,
    rev,
    scopedNativeModes,
    selectedModeId,
    sortBy,
  ]);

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

      <ModeThumbnailStrip
        modes={bundle.sortedModes}
        selectedModeId={bundle.selectedMode?.id ?? null}
      />

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(320px, 1fr))",
          gap: "var(--fm-space-3)",
          minInlineSize: 0,
        }}
      >
        <SignedStiffnessCard
          stiffness={bundle.stiffness}
          selectedModeLabel={bundle.selectedMode?.label ?? null}
        />
        <OverlapMatrixCard bundle={bundle} loader={eigensolveBulkModeLoader} />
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
  acceptsDatasetKinds: ["eigen_spectrum"],
  supportsBatchFolder: false,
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
        eigensolveModuleStore.patchState({ bulkLoadProgress: null });
        return { status: "completed" };
      },
    },
  ],
};

export default eigensolveAnalysisPlugin;
