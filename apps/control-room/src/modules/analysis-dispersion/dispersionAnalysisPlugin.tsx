"use client";

import { useCallback, useContext, useEffect, useMemo, useState, useSyncExternalStore, type JSX } from "react";
import { Waves } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  analysisContextStore,
  findCatalogRunForSource,
  selectActiveInstance,
  spectrumViewInput,
  useAnalyzeWorkspaceSelector,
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
import {
  ParametricModeWorkbench,
  resolveActiveParametricCubeDatasetId,
} from "@/modules/analysis-parametric/public";
import { ParentSpectrumWorkspace } from "@/shared/analysis/ParentSpectrumWorkspace";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { BlochDispersionBandCard } from "./components/BlochDispersionBandCard";
import { FdmBlochWorkbench } from "./components/FdmBlochWorkbench";
import { Dispersion1DCutCard } from "./components/Dispersion1DCutCard";
import { Dispersion3DCanvas } from "./components/Dispersion3DCanvas";
import { DispersionLeftPanel } from "./components/DispersionLeftPanel";
import { DISPERSION_RIGHT_TOOL_PANELS } from "./components/DispersionRightToolPanels";
import { FourierDispersionSpectrumCard } from "./components/FourierDispersionSpectrumCard";
import { Ifc2DCanvas } from "./components/Ifc2DCanvas";
import { ParentDispersionView } from "./components/ParentDispersionView";
import {
  getDefaultFourierDispersionHeatmap,
  formatScientificNumber,
  openDispersionFrequencySlice,
  resolveDispersionBundle,
} from "./dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "./dispersionStore";
import { DispersionSyncController, useScopedDispersionSpectra } from "./useDispersionSessionSync";

const COMPACT_PLOT_OPTIONS = [
  { label: "3D Surface", value: "surface" },
  { label: "2D IFC", value: "ifc" },
] as const;

function SourceSyncController(): JSX.Element | null {
  const hasParent = useAnalyzeWorkspaceSelector((state) => {
    const active = selectActiveInstance(state);
    return active?.moduleId === "analysis.dispersion" && (!active.sourceId || !!spectrumViewInput(active));
  });
  return hasParent ? null : <DispersionSyncController />;
}

function DispersionCenterWorkspace({ instanceId }: AnalyzeModuleWorkspaceProps): JSX.Element {
  if (instanceId === undefined) return <DispersionSourceWorkspace />;
  return (
    <ParentSpectrumWorkspace moduleId="analysis.dispersion" instanceId={instanceId} view={ParentDispersionView}>
      <DispersionSourceWorkspace />
    </ParentSpectrumWorkspace>
  );
}

function DispersionSourceWorkspace(): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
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
      <FdmBlochWorkbench api={kernelApi} source={activeSource} scope={activeSessionScopeKey}>
        <DispersionSourcePlots activeSessionScopeKey={activeSessionScopeKey} />
      </FdmBlochWorkbench>
    </div>
  );
}

function DispersionSourcePlots({ activeSessionScopeKey }: { activeSessionScopeKey: string | null }) {
  const kernelApi = useContext(KernelContext)?.api;
  const analysisContext = useAnalysisContextStore();
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const parametricCubeDatasetId = useAnalysisContextSelector(
    (s) => s.parametricCubeDatasetId ?? null,
  );
  const focus = useAnalysisContextSelector((s) => s.focus);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const analyticOnlyNotice = useAnalysisContextSelector((s) => s.analyticOnlyNotice);
  const analyticOnlyNoticeMessage = useAnalysisContextSelector((s) => s.analyticOnlyNoticeMessage);
  const [registryRev, setRegistryRev] = useState(0);
  const {
    nativeFourierSpectrum, nativeBlochDispersion, windowCompleteness, sourceKey,
  } = useScopedDispersionSpectra();
  const [compactPlot, setCompactPlot] = useState<"surface" | "ifc">("surface");

  useEffect(() => derivedRegistry.subscribe(() => setRegistryRev((n) => n + 1)), [derivedRegistry]);

  const uiRegime = useDispersionSelector((s) => s.uiRegime);
  const material = useDispersionSelector((s) => s.material);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const f0GHz = useDispersionSelector((s) => s.f0GHz);
  const pathKind = useDispersionSelector((s) => s.pathKind);
  const angleDeg = useDispersionSelector((s) => s.angleDeg);
  const ridgeSnrThresholdDb = useDispersionSelector((s) => s.ridgeSnrThresholdDb);
  const suppressRidgeCutoffArtifacts = useDispersionSelector((s) => s.suppressRidgeCutoffArtifacts);

  const nativeFourierGrid = useMemo(
    () => (nativeFourierSpectrum ? getDefaultFourierDispersionHeatmap(nativeFourierSpectrum) : null),
    [nativeFourierSpectrum],
  );
  const nativeBlochPoints = useMemo(
    () =>
      nativeBlochDispersion
        ? nativeBlochDispersion.modes.map((m) => ({
            kCoordRadPerUm: m.kCoordRadPerUm,
            kxRadPerUm: m.kVectorRadPerM[0] * 1e-6,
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

  const resolvedParametricCubeId = useMemo(() => {
    void registryRev;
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
    registryRev,
  ]);

  const activeCatalogRun = useAnalysisRunCatalogSelector((s) =>
    findCatalogRunForSource(s.runs, activeSource, s),
  );
  const effectiveModeCount = Math.max(
    nativeFourierSpectrum?.modes.length ?? 0,
    nativeBlochDispersion?.modes.length ?? 0,
    activeCatalogRun?.mode_count ?? 0,
  );
  const frequencySlice = bundle.simulatedModeSlice2D;
  const publicationUiState = deriveModalPublicationUiState(
    activeCatalogRun,
    effectiveModeCount,
  );
  const analyticBadgeOverride =
    publicationUiState === "publication_failed" && bundle.isAnalyticModel
      ? "ANALYTIC MODEL (no published simulation modes)"
      : null;

  return (
    <>
      <ModalPublicationStatusBanner
        moduleTitle="Dispersion"
        catalogRun={activeCatalogRun}
        modeCount={effectiveModeCount}
        spectrumConfirmed={
          Boolean(nativeFourierSpectrum) ||
          Boolean(nativeBlochDispersion) ||
          Boolean(windowCompleteness) ||
          activeCatalogRun?.mode_count === 0
        }
        windowCompleteness={windowCompleteness}
        hasAnalyticOverlayFallback={bundle.isAnalyticModel && bundle.analyticVisible}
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
          spectrumSampleCount={windowCompleteness?.spectrumSampleCount}
        />
      )}

      {nativeBlochDispersion && (
        <BlochDispersionBandCard
          payload={nativeBlochDispersion}
          material={material}
          physicsRegime={bundle.physicsRegime}
        />
      )}

      {resolvedParametricCubeId && (
        <ParametricModeWorkbench
          datasetId={resolvedParametricCubeId}
          defaultXAxis={{ kind: "k_axis" }}
          requireKAxis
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

      {frequencySlice && (
        <div className="fm-analysis-plots__physical-context">
          <Button
            size="sm"
            variant="secondary"
            onClick={() => {
              if (openDispersionFrequencySlice(bundle, analysisContext)) {
                analysisContext.setViewSurface("charts");
                analysisContext.setSplitMode("split-2d");
              }
            }}
          >
            Open temporal FFT slice · {formatScientificNumber(frequencySlice.focus_frequency_hz * 1e-9, 3, "GHz")}
          </Button>
        </div>
      )}

      <div className="fm-dispersion-spatial">
        <div className="fm-dispersion-spatial__controls">
          <SegmentedControl
            aria-label="Dispersion spatial plot"
            options={COMPACT_PLOT_OPTIONS}
            value={compactPlot}
            onValueChange={setCompactPlot}
          />
        </div>
        <div className="fm-dispersion-spatial__plots" data-compact-plot={compactPlot}>
          <div className="fm-dispersion-spatial__surface">
            <Dispersion3DCanvas bundle={bundle} analyticBadgeLabel={analyticBadgeOverride} />
          </div>
          <div className="fm-dispersion-spatial__ifc">
            <Ifc2DCanvas bundle={bundle} analyticBadgeLabel={analyticBadgeOverride} />
          </div>
        </div>
      </div>

      <Dispersion1DCutCard
        bundle={bundle}
        analyticBadgeLabel={analyticBadgeOverride}
        plotSourceKey={sourceKey ?? activeSource?.id ?? null}
      />
    </>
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
    "parametric_cube",
  ],
  supportsBatchFolder: true,
  LeftPanel: DispersionLeftPanel,
  CenterWorkspace: DispersionCenterWorkspace,
  SyncController: SourceSyncController,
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
