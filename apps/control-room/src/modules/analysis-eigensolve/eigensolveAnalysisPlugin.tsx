"use client";

import { useEffect, useMemo, useState, type JSX } from "react";
import { Atom } from "lucide-react";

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
import { resolveEigensolveBundle } from "./eigensolveModel";
import { eigensolveModuleStore, useEigensolveSelector } from "./eigensolveStore";

function EigensolveCenterWorkspace(_props: AnalyzeModuleWorkspaceProps): JSX.Element {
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

  const sortBy = useEigensolveSelector((s) => s.sortBy);
  const selectedModeId = useEigensolveSelector((s) => s.selectedModeId);
  const allowClientStiffnessEstimate = useEigensolveSelector((s) => s.allowClientStiffnessEstimate);
  const material = useEigensolveSelector((s) => s.material);

  const bundle = useMemo(
    () =>
      resolveEigensolveBundle({
        activeSource,
        activeDerivedDatasetId,
        registry: derivedDatasetRegistry,
        loader: eigensolveBulkModeLoader,
        sortBy,
        selectedModeId,
        allowClientStiffnessEstimate,
        material,
      }),
    [
      activeDerivedDatasetId,
      activeSource,
      allowClientStiffnessEstimate,
      material,
      rev,
      selectedModeId,
      sortBy,
    ],
  );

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
      title: "Clear Eigenmode Vector LRU Cache",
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
