"use client";

import { ResonanceSpinDiodeSection } from "./components/SpinDiodeSpectrumCard";

import { useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type JSX } from "react";
import { Activity } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";

import {
  analysisContextStore,
  mapProductKindToDatasetKind,
  useAnalysisContextSelector,
  useDerivedDatasetRegistry,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import type { AntennaCouplingModeInput } from "@/shared/domain/analysis/spectroscopyFitting";
import {
  fetchRunScopedDatasetItems,
  fetchRunScopedDatasets,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { FieldFrequencyMapCard } from "./components/FieldFrequencyMapCard";
import { FmrSusceptibilityCard } from "./components/FmrSusceptibilityCard";
import { GilbertLinewidthCard } from "./components/GilbertLinewidthCard";
import { ResonanceLeftPanel } from "./components/ResonanceLeftPanel";
import { RESONANCE_RIGHT_TOOL_PANELS } from "./components/ResonanceRightToolPanels";
import {
  extractAntennaModesFromEigenPayload,
  resolveResonanceBundle,
} from "./resonanceModel";
import { resonanceModuleStore, useResonanceSelector } from "./resonanceStore";

function ResonanceCenterWorkspace(_props: AnalyzeModuleWorkspaceProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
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
  const [nativeEigenModes, setNativeEigenModes] = useState<{
    readonly sourceId: string | null;
    readonly modes: readonly AntennaCouplingModeInput[];
  }>({ sourceId: null, modes: [] });

  useEffect(() => derivedRegistry.subscribe(() => setRegistryRev((n) => n + 1)), [derivedRegistry]);

  const prevSourceIdRef = useRef<string | null>(activeSource?.id ?? null);
  useEffect(() => {
    const nextId = activeSource?.id ?? null;
    if (prevSourceIdRef.current !== nextId) {
      prevSourceIdRef.current = nextId;
      resonanceModuleStore.clearTransientSelection();
    }
  }, [activeSource?.id]);

  // Load native eigen_spectrum modes for saved-run / active-study so Virtual Antenna / mu-BLS
  // operates on simulated modes whenever published by the solver.
  useEffect(() => {
    if (!activeSource || (activeSource.kind !== "saved-run" && activeSource.kind !== "active-study")) {
      return;
    }
    const pinnedSourceId = activeSource.id;
    const runId = activeSource.runId;
    const folderPath = activeSource.kind === "saved-run" ? activeSource.folderPath : undefined;
    const projectId = activeSource.kind === "saved-run" ? activeSource.projectId : undefined;
    const query =
      folderPath || projectId
        ? {
            ...(folderPath ? { folder_path: folderPath } : {}),
            ...(projectId ? { project_id: projectId } : {}),
          }
        : undefined;
    const controller = new AbortController();
    let alive = true;

    const clientTarget = { ...(kernelApi ? { api: kernelApi } : {}), sessionless: true };
    void fetchRunScopedDatasets(runId, query, clientTarget, { signal: controller.signal })
      .then(async (catalog) => {
        if (!alive || controller.signal.aborted) return;
        const eigenDs = (catalog?.items ?? []).find(
          (ds) =>
            mapProductKindToDatasetKind(ds.product_kind, ds.title ?? "") === "eigen_spectrum" ||
            ds.product_kind === "modal_eigen",
        );
        if (!eigenDs) {
          setNativeEigenModes({ sourceId: pinnedSourceId, modes: [] });
          return;
        }
        const page = await fetchRunScopedDatasetItems(
          runId,
          eigenDs.dataset_id,
          { ...query, limit: 200 },
          clientTarget,
          { signal: controller.signal },
        );
        if (!alive || controller.signal.aborted) return;
        const parsed = extractAntennaModesFromEigenPayload({ modes: page?.items ?? [] });
        setNativeEigenModes({ sourceId: pinnedSourceId, modes: parsed });
      })
      .catch(() => {
        if (!alive || controller.signal.aborted) return;
        setNativeEigenModes({ sourceId: pinnedSourceId, modes: [] });
      });

    return () => {
      alive = false;
      controller.abort();
    };
  }, [activeSource, kernelApi]);

  const material = useResonanceSelector((s) => s.material);
  const antennaPreset = useResonanceSelector((s) => s.antennaPreset);
  const antennaConfig = useResonanceSelector((s) => s.antennaConfig);
  const useAntennaReweighting = useResonanceSelector((s) => s.useAntennaReweighting);
  const fitModel = useResonanceSelector((s) => s.fitModel);
  const fitChannel = useResonanceSelector((s) => s.fitChannel);
  const cursorWindowGHz = useResonanceSelector((s) => s.cursorWindowGHz);

  const scopedNativeModes =
    activeSource && nativeEigenModes.sourceId === activeSource.id && nativeEigenModes.modes.length > 0
      ? nativeEigenModes.modes
      : undefined;

  const bundle = useMemo(
    () => {
      void registryRev;
      return resolveResonanceBundle({
        activeSource,
        activeDerivedDatasetId,
        registry: derivedRegistry,
        material,
        analyticOverlayEnabled,
        antennaPreset,
        antennaConfig,
        useAntennaReweighting,
        fitModel,
        fitChannel,
        cursorWindowGHz,
        api: kernelApi,
        sessionScopeKey: activeSessionScopeKey,
        ...(scopedNativeModes ? { simulatedModes: scopedNativeModes } : {}),
      });
    },
    [
      activeDerivedDatasetId,
      activeSessionScopeKey,
      activeSource,
      analyticOverlayEnabled,
      antennaConfig,
      antennaPreset,
      cursorWindowGHz,
      derivedRegistry,
      fitChannel,
      fitModel,
      kernelApi,
      material,
      registryRev,
      scopedNativeModes,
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
      <ResonanceSpinDiodeSection />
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
      shortTitle: "Analytic Guides",
      group: "analysis.resonance",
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
      id: "analysis.resonance.toggle-fit-model",
      title: "Switch Lorentzian / Dyson Peak Fit",
      shortTitle: "Lorentz / Dyson",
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
