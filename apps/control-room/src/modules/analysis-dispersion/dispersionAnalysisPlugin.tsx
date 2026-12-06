"use client";

import { useEffect, useMemo, useState, type JSX } from "react";
import { Waves } from "lucide-react";

import {
  analysisContextStore,
  derivedDatasetRegistry,
  useAnalysisContextSelector,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Dispersion1DCutCard } from "./components/Dispersion1DCutCard";
import { Dispersion3DCanvas } from "./components/Dispersion3DCanvas";
import { DispersionLeftPanel } from "./components/DispersionLeftPanel";
import { DISPERSION_RIGHT_TOOL_PANELS } from "./components/DispersionRightToolPanels";
import { FourierDispersionSpectrumCard } from "./components/FourierDispersionSpectrumCard";
import { Ifc2DCanvas } from "./components/Ifc2DCanvas";
import {
  buildFourierDispersionHeatmap,
  resolveDispersionBundle,
} from "./dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "./dispersionStore";
import { useDispersionSessionSync } from "./useDispersionSessionSync";

function DispersionCenterWorkspace(_props: AnalyzeModuleWorkspaceProps): JSX.Element {
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const analyticOnlyNotice = useAnalysisContextSelector((s) => s.analyticOnlyNotice);
  const analyticOnlyNoticeMessage = useAnalysisContextSelector((s) => s.analyticOnlyNoticeMessage);
  const [registryRev, setRegistryRev] = useState(0);
  const nativeFourierSpectrum = useDispersionSelector((s) => s.nativeFourierSpectrum);

  useEffect(() => derivedDatasetRegistry.subscribe(() => setRegistryRev((n) => n + 1)), []);

  // Reset transient selected k* / f_0 slice whenever activeSource switches
  const activeSourceId = activeSource?.id ?? null;
  useEffect(() => {
    dispersionModuleStore.clearTransientSelection();
  }, [activeSourceId]);

  useDispersionSessionSync();

  const uiRegime = useDispersionSelector((s) => s.uiRegime);
  const material = useDispersionSelector((s) => s.material);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const f0GHz = useDispersionSelector((s) => s.f0GHz);
  const pathKind = useDispersionSelector((s) => s.pathKind);
  const angleDeg = useDispersionSelector((s) => s.angleDeg);

  const nativeFourierGrid = useMemo(
    () => (nativeFourierSpectrum ? buildFourierDispersionHeatmap(nativeFourierSpectrum) : null),
    [nativeFourierSpectrum],
  );

  const bundle = useMemo(
    () => {
      void registryRev;
      return resolveDispersionBundle({
        activeSource,
        activeDerivedDatasetId,
        registry: derivedDatasetRegistry,
        material,
        uiRegime,
        analyticOverlayEnabled,
        showPssw,
        f0GHz,
        pathKind,
        angleDeg,
        nativeFourierHeatmap: nativeFourierGrid?.heatmap1D ?? null,
        nativeFourierPoints: nativeFourierGrid?.simulated1DPoints,
        nativeFourierModeCount: nativeFourierSpectrum?.modes.length ?? null,
      });
    },
    [
      activeDerivedDatasetId,
      activeSource,
      analyticOverlayEnabled,
      angleDeg,
      f0GHz,
      material,
      nativeFourierGrid,
      nativeFourierSpectrum,
      pathKind,
      registryRev,
      showPssw,
      uiRegime,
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
      {analyticOnlyNotice && analyticOnlyNoticeMessage && (
        <div
          role="status"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: "var(--fm-space-2)",
            padding: "var(--fm-space-2) var(--fm-space-3)",
            border: "1px solid var(--fm-warning)",
            borderRadius: "var(--fm-radius-md)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
            color: "var(--fm-warning-text)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
            <Badge variant="warning">ANALYTIC MODEL</Badge>
            <span>{analyticOnlyNoticeMessage}</span>
          </div>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => analysisContextStore.setAnalyticOnlyNotice(false)}
          >
            Dismiss
          </Button>
        </div>
      )}

      {nativeFourierSpectrum && (
        <FourierDispersionSpectrumCard
          payload={nativeFourierSpectrum}
          material={material}
          physicsRegime={bundle.physicsRegime}
        />
      )}

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(320px, 1fr))",
          gap: "var(--fm-space-3)",
          minInlineSize: 0,
        }}
      >
        <Dispersion3DCanvas bundle={bundle} />
        <Ifc2DCanvas bundle={bundle} />
      </div>

      <Dispersion1DCutCard bundle={bundle} />
    </div>
  );
}

export const dispersionAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.dispersion",
  label: "Dispersion",
  icon: Waves,
  order: 20,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "dispersion_1d",
    "dispersion_2d_ifc",
    "dsf_1d",
    "dsf_3d",
    "folder_sweep_map",
    "folder_overlay_bundle",
  ],
  supportsBatchFolder: true,
  LeftPanel: DispersionLeftPanel,
  CenterWorkspace: DispersionCenterWorkspace,
  RightToolPanels: DISPERSION_RIGHT_TOOL_PANELS,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  commands: [
    {
      id: "analysis.dispersion.toggle-analytic-model",
      title: "Toggle Analytic Dispersion Model",
      shortTitle: "Analytic Model",
      group: "analysis.dispersion",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        const next = !analysisContextStore.get().analyticOverlayEnabled;
        analysisContextStore.setAnalyticOverlayEnabled(next);
        return { status: "completed" };
      },
    },
    {
      id: "analysis.dispersion.reset-camera",
      title: "Reset 3D Dispersion View",
      shortTitle: "Reset 3D View",
      group: "analysis.dispersion",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        dispersionModuleStore.patchState({ azimuthDeg: -38, elevationDeg: 28, zoom: 1.0 });
        return { status: "completed" };
      },
    },
    {
      id: "analysis.dispersion.export-png",
      title: "Export 3D Dispersion PNG",
      shortTitle: "Export PNG",
      group: "analysis.dispersion",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        dispersionModuleStore.openExportDialog("3d", "png");
        return { status: "completed" };
      },
    },
    {
      id: "analysis.dispersion.export-3d",
      title: "Export 3D Dispersion Model",
      shortTitle: "Export 3D",
      group: "analysis.dispersion",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        dispersionModuleStore.openExportDialog("3d", "3d");
        return { status: "completed" };
      },
    },
  ],
};

export default dispersionAnalysisPlugin;
