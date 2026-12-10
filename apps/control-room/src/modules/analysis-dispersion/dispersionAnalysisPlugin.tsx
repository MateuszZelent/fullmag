"use client";

import { useCallback, useContext, useEffect, useMemo, useState, useSyncExternalStore, type JSX } from "react";
import { Waves } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  analysisContextStore,
  findCatalogRunForSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalysisRunCatalogSelector,
  useDerivedDatasetRegistry,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import {
  deriveModalPublicationUiState,
  ModalPublicationStatusBanner,
} from "@/modules/inspector/public";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { BlochDispersionBandCard } from "./components/BlochDispersionBandCard";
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
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const analysisContext = useAnalysisContextStore();
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const analyticOnlyNotice = useAnalysisContextSelector((s) => s.analyticOnlyNotice);
  const analyticOnlyNoticeMessage = useAnalysisContextSelector((s) => s.analyticOnlyNoticeMessage);
  const activeSessionScopeKey = useSyncExternalStore(
    useCallback(
      (cb) =>
        kernelApi?.subscribeSessionScope
          ? kernelApi.subscribeSessionScope(() => cb())
          : () => {},
      [kernelApi],
    ),
    useCallback(() => kernelApi?.getSessionScopeKey?.() ?? null, [kernelApi]),
    useCallback(() => null, []),
  );
  const [registryRev, setRegistryRev] = useState(0);
  const nativeFourierSpectrum = useDispersionSelector((s) => s.nativeFourierSpectrum);
  const nativeBlochDispersion = useDispersionSelector((s) => s.nativeBlochDispersion);

  useEffect(() => derivedRegistry.subscribe(() => setRegistryRev((n) => n + 1)), [derivedRegistry]);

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
  const ridgeSnrThresholdDb = useDispersionSelector((s) => s.ridgeSnrThresholdDb);
  const suppressRidgeCutoffArtifacts = useDispersionSelector((s) => s.suppressRidgeCutoffArtifacts);

  const nativeFourierGrid = useMemo(
    () => (nativeFourierSpectrum ? buildFourierDispersionHeatmap(nativeFourierSpectrum) : null),
    [nativeFourierSpectrum],
  );
  const nativeBlochPoints = useMemo(
    () =>
      nativeBlochDispersion
        ? nativeBlochDispersion.modes.map((m) => ({
            kCoordRadPerUm: m.kCoordRadPerUm,
            kzRadPerUm: m.kVectorRadPerM[2] * 1e-6,
            kyRadPerUm: m.kVectorRadPerM[1] * 1e-6,
            freqGHz: m.frequencyGHz,
            intensity: 1,
          }))
        : undefined,
    [nativeBlochDispersion],
  );

  const bundle = useMemo(
    () => {
      void registryRev;
      return resolveDispersionBundle({
        activeSource,
        activeDerivedDatasetId,
        registry: derivedRegistry,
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
        nativeBlochPoints,
        nativeBlochModeCount: nativeBlochDispersion?.modes.length ?? null,
        nativeBlochKPointCount: nativeBlochDispersion?.samples.length ?? null,
        api: kernelApi,
        sessionScopeKey: activeSessionScopeKey,
        ridgeSnrThresholdDb,
        suppressRidgeCutoffArtifacts,
      });
    },
    [
      activeDerivedDatasetId,
      activeSessionScopeKey,
      activeSource,
      analyticOverlayEnabled,
      angleDeg,
      derivedRegistry,
      f0GHz,
      kernelApi,
      material,
      nativeBlochDispersion,
      nativeBlochPoints,
      nativeFourierGrid,
      nativeFourierSpectrum,
      pathKind,
      registryRev,
      ridgeSnrThresholdDb,
      showPssw,
      suppressRidgeCutoffArtifacts,
      uiRegime,
    ],
  );

  const activeCatalogRun = useAnalysisRunCatalogSelector((s) =>
    findCatalogRunForSource(s.runs, activeSource, s),
  );
  const catalogRevision = useAnalysisRunCatalogSelector((s) => s.revision);
  const windowDiagnostics = useDispersionSelector((s) => s.windowDiagnostics);
  const apiBaseUrl =
    kernelApi && typeof kernelApi.getBaseUrl === "function"
      ? kernelApi.getBaseUrl()
      : "";
  const activeSourceRunId =
    activeSource && (activeSource.kind === "saved-run" || activeSource.kind === "active-study")
      ? activeSource.runId
      : null;
  const expectedDiagSourceKey = `${apiBaseUrl}::${activeSessionScopeKey ?? ""}::${activeSourceId ?? "__current_session__"}::${activeSourceRunId ?? ""}::r${catalogRevision}`;
  const scopedWindowCompleteness =
    windowDiagnostics.sourceKey === expectedDiagSourceKey
      ? windowDiagnostics.completeness
      : null;

  const effectiveModeCount = nativeFourierSpectrum
    ? nativeFourierSpectrum.modes.length
    : (activeCatalogRun?.mode_count ??
        (bundle.hasSimulated2DGrid || Boolean(bundle.simulated1DHeatmap) ? 1 : 0));
  const publicationUiState = deriveModalPublicationUiState(
    activeCatalogRun,
    effectiveModeCount,
  );
  const analyticBadgeOverride =
    publicationUiState === "publication_failed" && bundle.isAnalyticModel
      ? "ANALYTIC MODEL (no published simulation modes)"
      : null;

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
        moduleTitle="Dispersion"
        catalogRun={activeCatalogRun}
        modeCount={effectiveModeCount}
        spectrumConfirmed={
          Boolean(nativeFourierSpectrum) ||
          Boolean(scopedWindowCompleteness) ||
          activeCatalogRun?.mode_count === 0
        }
        windowCompleteness={scopedWindowCompleteness}
        hasAnalyticOverlayFallback={bundle.isAnalyticModel}
      />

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
          <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
            <Badge variant="warning">{analyticBadgeOverride ?? "ANALYTIC MODEL"}</Badge>
            <span>{analyticOnlyNoticeMessage}</span>
          </div>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => analysisContext.setAnalyticOnlyNotice(false)}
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

      {!nativeFourierSpectrum && nativeBlochDispersion && (
        <BlochDispersionBandCard payload={nativeBlochDispersion} />
      )}

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 320px), 1fr))",
          gap: "var(--fm-space-3)",
          minInlineSize: 0,
        }}
      >
        <Dispersion3DCanvas bundle={bundle} analyticBadgeLabel={analyticBadgeOverride} />
        <Ifc2DCanvas bundle={bundle} analyticBadgeLabel={analyticBadgeOverride} />
      </div>

      <Dispersion1DCutCard
        bundle={bundle}
        analyticBadgeLabel={analyticBadgeOverride}
        nativeFourierGrid={nativeFourierGrid}
        nativeFourierSpectrum={nativeFourierSpectrum}
      />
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
      run: (context) => {
        const store = context.analysisContext ?? analysisContextStore;
        const next = !store.get().analyticOverlayEnabled;
        store.setAnalyticOverlayEnabled(next);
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
