"use client";

import {
  Component,
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type ErrorInfo,
  type ReactNode,
} from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  selectActiveAnalyticalModel,
  selectActiveFolder,
  selectActiveInstance,
  selectActiveSolverResult,
  selectActiveSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type AnalyzeModuleId,
  type AnalyzeModuleRegistry,
  type AnalyzeWorkspaceStore,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import { analysisSurfaceForSelectionKind } from "@/kernel/analysis-modules/analysisSurfaceRouting";
import { useAnalyzeShellState } from "@/kernel/layout/analyzeShellState";
import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
import { useSelectionSelector } from "@/kernel/selection/useSelection";
import type { KernelApi } from "@/kernel/types";
import { useAnalysisWorkspaceSelector } from "@/kernel/workspace/useAnalysisWorkspace";
import type { AnalysisFieldOverlayPhaseClock } from "@/kernel/visualization/AnalysisFieldOverlayPhaseClock";
import {
  getActiveWebglContextCount,
  subscribeWebglContextCount,
} from "@/kernel/visualization/webglContextTracker";
import { FftFieldRendererContext } from "@/shared/analysis/FftSpatialModeView";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/shared/ui/Resizable";
import { cn } from "@/shared/utils/className";

import { AnalyzeStateNotice } from "./AnalyzeStateNotice";
import {
  extractErrorMessage,
  loadAnalyzePluginState,
  resolveAnalyzeStudioLayout,
  type AnalyzePluginLoadState,
} from "./analyzeStudioHostModel";
import { formatAnalyzeModuleFallbackLabel } from "./analyzeTopBarModel";
import { FftFieldRenderer } from "./FftFieldRenderer";
import { SpatialModeViewerPane } from "./SpatialModeViewerPane";
import { AnalyzeCenterFallbackStage } from "./workspace/AnalyzeCenterFallbackStage";
import { AnalyticalModelLibraryDialog } from "./workspace/AnalyticalModelLibraryDialog";
import { SolverResultStageWorkspace } from "./workspace/SolverResultStageWorkspace";
import { AnalyzeSolverResultsSync } from "./workspace/useAnalyzeSolverResultsSync";

export {
  extractErrorMessage,
  loadAnalyzePluginState,
  resolveAnalyzeStudioLayout,
  type AnalyzePluginLoadState,
  type AnalyzeStudioLayoutPlan,
} from "./analyzeStudioHostModel";

export interface PluginErrorBoundaryProps {
  readonly moduleId: AnalyzeModuleId;
  readonly instanceId?: string | null;
  readonly moduleLabel: string;
  readonly children: ReactNode;
  readonly onError?: (error: Error, moduleId: AnalyzeModuleId) => void;
}

interface PluginErrorBoundaryState {
  readonly caughtError: Error | null;
}

/**
 * Isolated per-instance/per-plugin React ErrorBoundary so a runtime crash inside one
 * Analyze instance never crashes the Control Room shell, tree, catalog, or sibling instances.
 */
export class PluginErrorBoundary extends Component<
  PluginErrorBoundaryProps,
  PluginErrorBoundaryState
> {
  override state: PluginErrorBoundaryState = { caughtError: null };

  static getDerivedStateFromError(error: Error): PluginErrorBoundaryState {
    return { caughtError: error };
  }

  override componentDidCatch(error: Error, _info: ErrorInfo): void {
    this.props.onError?.(error, this.props.moduleId);
  }

  override componentDidUpdate(prevProps: PluginErrorBoundaryProps): void {
    if (
      (prevProps.moduleId !== this.props.moduleId ||
        prevProps.instanceId !== this.props.instanceId) &&
      this.state.caughtError !== null
    ) {
      this.setState({ caughtError: null });
    }
  }

  private readonly handleReset = (): void => {
    this.setState({ caughtError: null });
  };

  override render(): ReactNode {
    if (this.state.caughtError) {
      return (
        <div className="fm-analyze-studio__scroll">
          <AnalyzeStateNotice
            actionLabel="Retry module"
            detail={this.props.instanceId ?? this.props.moduleId}
            message={extractErrorMessage(this.state.caughtError)}
            onAction={this.handleReset}
            state="error"
            title={`${this.props.moduleLabel} failed to render`}
          />
        </div>
      );
    }
    return this.props.children;
  }
}

export interface AnalyzeStudioHostProps {
  readonly kernel?: KernelApi | null;
  readonly store?: AnalysisContextStore;
  readonly workspaceStore?: AnalyzeWorkspaceStore;
  readonly registry?: AnalyzeModuleRegistry;
  readonly datasetRegistry?: DerivedDatasetRegistry;
  readonly phaseClock?: AnalysisFieldOverlayPhaseClock | null;
  readonly className?: string;
  readonly onPluginError?: (error: Error, moduleId: AnalyzeModuleId) => void;
  readonly onRoiBoxSelect?: (roiBox: [number, number, number, number] | null) => void;
}

const LiveSessionAnalysisWorkbench = lazy(async () => ({
  default: (await import("./LiveSessionAnalysisWorkbench")).LiveSessionAnalysisWorkbench,
}));

/** Only an explicit Results selection owns a live plot. Stored chart preferences never open it. */
function ExplorerResultWorkspace({
  kernel,
  children,
  onPluginError,
}: Pick<AnalyzeStudioHostProps, "onPluginError"> & {
  readonly kernel: KernelApi;
  readonly children: ReactNode;
}) {
  const selection = useSelectionSelector(current => current);
  const surface = useAnalysisWorkspaceSelector(({ activeSurface, focusedChartId }) => {
    const { kind, moduleSource, ref } = selection;
    // The point and its parent share one live chart. Keep it mounted while the
    // inspector changes, without letting a click in Quick Chart open Results.
    if (moduleSource === "analysis-plots" && ref?.type === "frequency-domain") return activeSurface;
    if (focusedChartId && (
      (moduleSource === "analysis-plots" && ref?.type === "analysis-chart-point") ||
      (moduleSource === "inspector" && ref?.type === "analysis-chart")
    ) && ref.chartId === focusedChartId) return activeSurface;
    return kind?.startsWith("results.") ? analysisSurfaceForSelectionKind(kind) : null;
  });
  if (!surface) return children;

  return (
    <PluginErrorBoundary
      key={surface}
      moduleId="analysis.runs"
      moduleLabel="Results"
      onError={onPluginError}
    >
      <div className="fm-analyze-studio__master" data-analyze-selection-kind="explorer-result">
        <Suspense fallback={<AnalyzeStateNotice message="Loading result…" state="loading" />}>
          <LiveSessionAnalysisWorkbench kernel={kernel} />
        </Suspense>
      </div>
    </PluginErrorBoundary>
  );
}

const ANALYZE_SURFACE_STYLE: CSSProperties = {
  ["--fm-workspace-surface" as string]: "analyze",
};

/**
 * Thin, 100% physics-free host for the Modular Mauve Analyze Studio (Spec 36).
 *
 * Responsibilities:
 *   1. Routes center stage from `AnalyzeWorkspaceStore.selection` (empty landing,
 *      Data Source overview, Folder summary, Analytical Model card, or selected Instance).
 *   2. Lazily loads the selected instance's plugin via `ANALYZE_MODULE_REGISTRY.loadPlugin(...)`
 *      inside a per-`instanceId` `PluginErrorBoundary`, isolating legacy-bridge instances
 *      without sharing mutable draft params between instances.
 *   3. Exclusively owns the Master–Detail `ResizablePanelGroup` between center workspace
 *      and pure-Canvas2D `SpatialModeViewerPane` (0 extra WebGL contexts; `viewport-3d`
 *      remains the sole WebGL context).
 */
export function AnalyzeStudioHost({
  kernel = null,
  store,
  workspaceStore,
  registry = ANALYZE_MODULE_REGISTRY,
  datasetRegistry: explicitDatasetRegistry,
  phaseClock,
  className,
  onPluginError,
  onRoiBoxSelect,
}: AnalyzeStudioHostProps = {}) {
  const sessionMode = useWorkspaceSessionMode();
  const explorerOpen = useAnalyzeShellState((s) => s.leftDrawerView === "explorer");
  const activeStore = useAnalysisContextStore(store ?? kernel?.analysisContext);
  const workspace = useAnalyzeWorkspaceStore(workspaceStore ?? kernel?.analyzeWorkspace);
  const datasetRegistry = useDerivedDatasetRegistry(
    explicitDatasetRegistry ?? kernel?.derivedDatasets,
  );
  const resolvedPhaseClock = phaseClock ?? kernel?.analysisFieldOverlay?.phaseClock ?? null;

  const workspaceState = useAnalyzeWorkspaceSelector((s) => s, { store: workspace });
  const selectedInstance = useMemo(
    () => selectActiveInstance(workspaceState),
    [workspaceState],
  );
  const selectedSource = useMemo(
    () =>
      workspaceState.selection.kind === "source"
        ? selectActiveSource(workspaceState)
        : null,
    [workspaceState],
  );
  const selectedSolverResult = useMemo(
    () => selectActiveSolverResult(workspaceState),
    [workspaceState],
  );
  const selectedFolder = useMemo(
    () => selectActiveFolder(workspaceState),
    [workspaceState],
  );
  const selectedModel = useMemo(
    () => selectActiveAnalyticalModel(workspaceState),
    [workspaceState],
  );

  const contextModuleId = useAnalysisContextSelector((s) => s.activeModuleId, {
    store: activeStore,
  });
  const activeSource = useAnalysisContextSelector((s) => s.activeSource, {
    store: activeStore,
  });
  const viewSurface = useAnalysisContextSelector((s) => s.viewSurface, {
    store: activeStore,
  });
  const splitMode = useAnalysisContextSelector((s) => s.splitMode, {
    store: activeStore,
  });
  const spatialOverlay = useAnalysisContextSelector((s) => s.spatialOverlay ?? null, {
    store: activeStore,
  });

  const activeModuleId: AnalyzeModuleId = selectedInstance
    ? selectedInstance.moduleId
    : selectedModel
      ? "analysis.analytical-study"
      : selectedSolverResult
        ? selectedSolverResult.stage.targetModuleId
        : contextModuleId;

  const definition = useSyncExternalStore(
    useCallback((listener) => registry.subscribe(listener), [registry]),
    useCallback(() => registry.getDefinition(activeModuleId) ?? null, [registry, activeModuleId]),
    useCallback(() => registry.getDefinition(activeModuleId) ?? null, [registry, activeModuleId]),
  );
  const manifest = useSyncExternalStore(
    useCallback((listener) => registry.subscribe(listener), [registry]),
    useCallback(() => registry.getManifest(activeModuleId) ?? null, [registry, activeModuleId]),
    useCallback(() => registry.getManifest(activeModuleId) ?? null, [registry, activeModuleId]),
  );
  const activeWebglContexts = useSyncExternalStore(
    subscribeWebglContextCount,
    getActiveWebglContextCount,
    getActiveWebglContextCount,
  );

  // The live Results Explorer owns its existing chart surface only when the studio
  // has no explicit workspace selection. A saved result does not need a current scene.
  const allowExplorerResult =
    explorerOpen &&
    sessionMode === "live-session" &&
    !workspaceState.documentOwnerKey?.startsWith("analyze-tab:") &&
    workspaceState.selection.kind === "none" &&
    activeSource === null &&
    contextModuleId === "analysis.runs";
  const shouldLoadPlugin =
    selectedInstance !== null ||
    selectedModel !== null ||
    (workspaceState.selection.kind === "none" &&
      workspaceState.instances.length === 0 &&
      workspaceState.sources.length === 0 &&
      workspaceState.solverResults.length === 0 &&
      (activeSource !== null || activeModuleId !== "analysis.runs"));

  const [reloadNonce, setReloadNonce] = useState(0);
  const cachedPlugin = shouldLoadPlugin
    ? (registry.getLoadedPlugin(activeModuleId) ?? null)
    : null;
  const [asyncLoadState, setAsyncLoadState] = useState<AnalyzePluginLoadState | null>(null);

  useEffect(() => {
    if (!shouldLoadPlugin || cachedPlugin) return;
    let cancelled = false;
    void loadAnalyzePluginState(registry, activeModuleId).then((result) => {
      if (cancelled) return;
      setAsyncLoadState(result);
    });

    return () => {
      cancelled = true;
    };
  }, [activeModuleId, cachedPlugin, registry, reloadNonce, shouldLoadPlugin]);

  const loadState: AnalyzePluginLoadState = cachedPlugin
    ? { status: "ready", moduleId: activeModuleId, plugin: cachedPlugin, error: null }
    : asyncLoadState && asyncLoadState.moduleId === activeModuleId
      ? asyncLoadState
      : { status: "loading", moduleId: activeModuleId, plugin: null, error: null };

  const moduleLabel =
    selectedInstance?.label ??
    selectedModel?.label ??
    definition?.title ??
    manifest?.label ??
    (loadState.status === "ready" ? loadState.plugin.label : null) ??
    formatAnalyzeModuleFallbackLabel(activeModuleId);

  const SyncController =
    shouldLoadPlugin && loadState.status === "ready" && loadState.moduleId === activeModuleId
      ? loadState.plugin.SyncController ?? null
      : null;

  const activePluginCommands =
    shouldLoadPlugin && loadState.status === "ready" && loadState.moduleId === activeModuleId
      ? loadState.plugin.commands
      : null;

  // Register lazy Analyze plugin commands into the kernel CommandRegistry while active.
  useEffect(() => {
    const commandRegistry = kernel?.commands;
    if (!commandRegistry || !activePluginCommands || activePluginCommands.length === 0) {
      return;
    }
    const ownedIds: string[] = [];
    for (const cmd of activePluginCommands) {
      if (!commandRegistry.get(cmd.id)) {
        commandRegistry.register(cmd);
        ownedIds.push(cmd.id);
      }
    }
    return () => {
      for (const id of ownedIds) {
        commandRegistry.unregister(id);
      }
    };
  }, [activePluginCommands, kernel?.commands]);

  const spatialCapabilities =
    (loadState.status === "ready" ? loadState.plugin.spatialCapabilities : null) ??
    definition?.spatialCapabilities ??
    manifest?.spatialCapabilities ??
    null;

  const layoutPlan = useMemo(
    () => resolveAnalyzeStudioLayout(viewSurface, splitMode, spatialCapabilities),
    [viewSurface, splitMode, spatialCapabilities],
  );

  const handleRetryLoad = useCallback(() => {
    setReloadNonce((n) => n + 1);
  }, []);

  const renderMasterWorkspace = () => {
    // Disjoint selection center views
    if (workspaceState.selection.kind === "solver-result" && selectedSolverResult) {
      const boundSource =
        workspaceState.sources.find(
          (s) => s.id === selectedSolverResult.stage.sourceId,
        ) ?? null;
      return (
        <div
          className="fm-analyze-studio__master"
          data-analyze-selection-kind="solver-result"
        >
          <SolverResultStageWorkspace
            activeProductId={selectedSolverResult.productId}
            contextStore={activeStore}
            kernel={kernel}
            registry={registry}
            source={boundSource}
            stage={selectedSolverResult.stage}
            workspace={workspace}
          />
        </div>
      );
    }

    if (workspaceState.selection.kind === "source" && selectedSource) {
      return (
        <div className="fm-analyze-studio__master" data-analyze-selection-kind="source">
          <AnalyzeCenterFallbackStage
            contextStore={activeStore}
            registry={registry}
            selectedSource={selectedSource}
            state={workspaceState}
            workspace={workspace}
          />
        </div>
      );
    }

    if (workspaceState.selection.kind === "folder" && selectedFolder) {
      return (
        <div className="fm-analyze-studio__master" data-analyze-selection-kind="folder">
          <AnalyzeCenterFallbackStage
            contextStore={activeStore}
            registry={registry}
            selectedFolder={selectedFolder}
            state={workspaceState}
            workspace={workspace}
          />
        </div>
      );
    }

    if (!shouldLoadPlugin) {
      const entry = (
        <div className="fm-analyze-studio__master" data-analyze-selection-kind="none">
          <AnalyzeCenterFallbackStage
            contextStore={activeStore}
            registry={registry}
            state={workspaceState}
            workspace={workspace}
          />
        </div>
      );
      return allowExplorerResult && kernel ? (
        <ExplorerResultWorkspace kernel={kernel} onPluginError={onPluginError}>
          {entry}
        </ExplorerResultWorkspace>
      ) : entry;
    }

    if (loadState.status === "loading" || loadState.moduleId !== activeModuleId) {
      return (
        <div className="fm-analyze-studio__scroll">
          <AnalyzeStateNotice
            detail={
              selectedInstance?.instanceId ??
              selectedModel?.modelInstanceId ??
              activeModuleId
            }
            message={`Loading ${moduleLabel} workspace...`}
            state="loading"
            title={`Loading ${moduleLabel}`}
          />
        </div>
      );
    }

    if (loadState.status === "error") {
      return (
        <div className="fm-analyze-studio__scroll">
          <AnalyzeStateNotice
            actionLabel="Retry load"
            detail={
              selectedInstance?.instanceId ??
              selectedModel?.modelInstanceId ??
              activeModuleId
            }
            message={loadState.error}
            onAction={handleRetryLoad}
            state="error"
            title={`Unable to load ${moduleLabel}`}
          />
        </div>
      );
    }

    const CenterWorkspace = loadState.plugin.CenterWorkspace;
    const boundaryKey = selectedInstance
      ? `inst:${selectedInstance.instanceId}:${activeModuleId}`
      : selectedModel
        ? `model:${selectedModel.modelInstanceId}:${activeModuleId}`
        : activeModuleId;
    return (
      <PluginErrorBoundary
        instanceId={
          selectedInstance?.instanceId ?? selectedModel?.modelInstanceId ?? null
        }
        key={boundaryKey}
        moduleId={activeModuleId}
        moduleLabel={moduleLabel}
        onError={onPluginError}
      >
        <div
          className="fm-analyze-studio__master"
          data-analyze-instance-id={selectedInstance?.instanceId ?? undefined}
          data-analyze-model-instance-id={selectedModel?.modelInstanceId ?? undefined}
          data-analyze-plugin-master={activeModuleId}
        >
          <FftFieldRendererContext.Provider value={FftFieldRenderer}>
            <CenterWorkspace
              instanceId={selectedInstance?.instanceId}
              modelInstanceId={selectedModel?.modelInstanceId}
              moduleId={activeModuleId}
              splitMode={splitMode}
              viewSurface={viewSurface}
            />
          </FftFieldRendererContext.Provider>
        </div>
      </PluginErrorBoundary>
    );
  };

  const handleRoiBoxSelect = useCallback(
    (roiBox: [number, number, number, number] | null) => {
      activeStore.patchFocus({ roiBox: roiBox ?? undefined });
      if (selectedInstance) {
        workspace.updateInstanceDraft(selectedInstance.instanceId, {
          targetScope: roiBox
            ? { kind: "spatial_roi", roiBox }
            : { kind: "entire_domain" },
        });
      }
      onRoiBoxSelect?.(roiBox);
    },
    [activeStore, onRoiBoxSelect, selectedInstance, workspace],
  );

  const renderSpatialDetail = (spatialMode: "2d" | "3d" | "compare-ab") => (
    <div className="fm-analyze-studio__detail" data-analyze-spatial-detail={spatialMode}>
      <SpatialModeViewerPane
        datasetRegistry={datasetRegistry}
        mode={spatialMode}
        onRoiBoxSelect={handleRoiBoxSelect}
        overlaySpec={spatialOverlay}
        phaseClock={resolvedPhaseClock}
        roiBrushingEnabled={spatialCapabilities?.supportsRoiBrushing !== false}
        store={activeStore}
      />
    </div>
  );

  const studioRootRef = useRef<HTMLDivElement | null>(null);
  const [compactVerticalSplit, setCompactVerticalSplit] = useState(false);

  useEffect(() => {
    const el = studioRootRef.current;
    if (!el || typeof ResizeObserver !== "function") return;
    const ro = new ResizeObserver((entries) => {
      const w = entries[0]?.contentRect.width ?? 0;
      if (w <= 0) return;
      setCompactVerticalSplit((prev) => {
        if (!prev && w < 700) return true;
        if (prev && w > 760) return false;
        return prev;
      });
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const splitDirection = compactVerticalSplit ? "vertical" : "horizontal";

  return (
    <div
      className={cn("fm-analyze-studio", className)}
      data-analyze-instance-id={selectedInstance?.instanceId ?? undefined}
      data-analyze-layout={layoutPlan.kind}
      data-analyze-module-id={activeModuleId}
      data-analyze-split-direction={splitDirection}
      data-analyze-split-mode={splitMode}
      data-analyze-view-surface={viewSurface}
      data-webgl-contexts={String(activeWebglContexts)}
      data-workspace-surface="analyze"
      ref={studioRootRef}
      style={ANALYZE_SURFACE_STYLE}
    >
      {SyncController ? (
        <div data-analyze-sync-controller={activeModuleId} hidden>
          <PluginErrorBoundary
            instanceId={selectedInstance?.instanceId ?? null}
            key={`analyze-sync-controller:${activeModuleId}`}
            moduleId={activeModuleId}
            moduleLabel={moduleLabel}
            onError={onPluginError}
          >
            <SyncController />
          </PluginErrorBoundary>
        </div>
      ) : null}
      <div className="fm-analyze-studio__stage">
        {layoutPlan.kind === "charts-solo" ? (
          renderMasterWorkspace()
        ) : layoutPlan.kind === "spatial-solo" ? (
          renderSpatialDetail(layoutPlan.spatialMode)
        ) : (
          // Keep the group mounted when ResizeObserver changes orientation so its
          // plugin workspaces and WebGL canvas do not get torn down and recreated.
          <ResizablePanelGroup
            autoSaveId={`fullmag-analyze-studio:master-detail:v2:${splitDirection}:${layoutPlan.spatialMode}`}
            className="fm-analyze-studio__split-group"
            direction={splitDirection}
            panelCount={2}
          >
            <ResizablePanel
              defaultSize={
                compactVerticalSplit ? "52%" : `${layoutPlan.masterDefaultSize}%`
              }
              id="analyze-master"
              minSize={compactVerticalSplit ? "28%" : "28%"}
            >
              {renderMasterWorkspace()}
            </ResizablePanel>
            <ResizableHandle
              aria-label="Resize charts and spatial viewer"
              className={cn(
                compactVerticalSplit
                  ? "fm-resize-handle--horizontal fm-analyze-studio__resize-handle fm-analyze-studio__resize-handle--horizontal"
                  : "fm-resize-handle--vertical fm-analyze-studio__resize-handle",
              )}
            />
            <ResizablePanel
              defaultSize={
                compactVerticalSplit ? "48%" : `${layoutPlan.detailDefaultSize}%`
              }
              id="analyze-spatial-detail"
              minSize="24%"
            >
              {renderSpatialDetail(layoutPlan.spatialMode)}
            </ResizablePanel>
          </ResizablePanelGroup>
        )}
      </div>
      <AnalyzeSolverResultsSync kernel={kernel} workspace={workspace} />
      <AnalyticalModelLibraryDialog
        contextStore={activeStore}
        derivedRegistry={datasetRegistry}
        workspaceStore={workspace}
      />
    </div>
  );
}
