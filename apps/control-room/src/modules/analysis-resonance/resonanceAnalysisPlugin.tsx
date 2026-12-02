"use client";

import { useEffect, useMemo, useState, type JSX } from "react";
import { Activity } from "lucide-react";

import {
  analysisContextStore,
  derivedDatasetRegistry,
  useAnalysisContextSelector,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import { FieldFrequencyMapCard } from "./components/FieldFrequencyMapCard";
import { FmrSusceptibilityCard } from "./components/FmrSusceptibilityCard";
import { GilbertLinewidthCard } from "./components/GilbertLinewidthCard";
import { ResonanceLeftPanel } from "./components/ResonanceLeftPanel";
import { RESONANCE_RIGHT_TOOL_PANELS } from "./components/ResonanceRightToolPanels";
import { resolveResonanceBundle } from "./resonanceModel";
import { resonanceModuleStore, useResonanceSelector } from "./resonanceStore";

function ResonanceCenterWorkspace(_props: AnalyzeModuleWorkspaceProps): JSX.Element {
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const [registryRev, setRegistryRev] = useState(0);

  useEffect(() => derivedDatasetRegistry.subscribe(() => setRegistryRev((n) => n + 1)), []);

  const material = useResonanceSelector((s) => s.material);
  const antennaPreset = useResonanceSelector((s) => s.antennaPreset);
  const antennaConfig = useResonanceSelector((s) => s.antennaConfig);
  const useAntennaReweighting = useResonanceSelector((s) => s.useAntennaReweighting);
  const fitModel = useResonanceSelector((s) => s.fitModel);
  const fitChannel = useResonanceSelector((s) => s.fitChannel);
  const cursorWindowGHz = useResonanceSelector((s) => s.cursorWindowGHz);

  const bundle = useMemo(
    () => {
      void registryRev;
      return resolveResonanceBundle({
        activeSource,
        activeDerivedDatasetId,
        registry: derivedDatasetRegistry,
        material,
        analyticOverlayEnabled,
        antennaPreset,
        antennaConfig,
        useAntennaReweighting,
        fitModel,
        fitChannel,
        cursorWindowGHz,
      });
    },
    [
      activeDerivedDatasetId,
      activeSource,
      analyticOverlayEnabled,
      antennaConfig,
      antennaPreset,
      cursorWindowGHz,
      fitChannel,
      fitModel,
      material,
      registryRev,
      useAntennaReweighting,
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
      <FmrSusceptibilityCard bundle={bundle} />
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(320px, 1fr))",
          gap: "var(--fm-space-3)",
          minInlineSize: 0,
        }}
      >
        <FieldFrequencyMapCard bundle={bundle} />
        <GilbertLinewidthCard bundle={bundle} />
      </div>
    </div>
  );
}

export const resonanceAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.resonance",
  label: "FMR & Resonance",
  icon: Activity,
  order: 30,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "fmr_spectrum",
    "fmr_field_map",
    "folder_sweep_map",
    "folder_overlay_bundle",
    "eigen_spectrum",
  ],
  supportsBatchFolder: true,
  LeftPanel: ResonanceLeftPanel,
  CenterWorkspace: ResonanceCenterWorkspace,
  RightToolPanels: RESONANCE_RIGHT_TOOL_PANELS,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  commands: [
    {
      id: "analysis.resonance.toggle-analytic-guides",
      title: "Toggle Analytic Kittel & Gilbert Guides",
      group: "analysis.resonance",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        const next = !analysisContextStore.get().analyticOverlayEnabled;
        analysisContextStore.setAnalyticOverlayEnabled(next);
        return { status: "completed" };
      },
    },
    {
      id: "analysis.resonance.toggle-fit-model",
      title: "Switch Lorentzian / Dyson Peak Fit",
      group: "analysis.resonance",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        const cur = resonanceModuleStore.get().fitModel;
        resonanceModuleStore.patchState({
          fitModel: cur === "lorentzian" ? "dyson" : "lorentzian",
        });
        return { status: "completed" };
      },
    },
  ],
};

export default resonanceAnalysisPlugin;
