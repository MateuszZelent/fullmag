"use client";

import {
  Component,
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
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type AnalyzeModuleId,
  type AnalyzeModuleRegistry,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
import type { KernelApi } from "@/kernel/types";
import type { AnalysisFieldOverlayPhaseClock } from "@/kernel/visualization/AnalysisFieldOverlayPhaseClock";
import {
  getActiveWebglContextCount,
  subscribeWebglContextCount,
} from "@/kernel/visualization/webglContextTracker";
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
import { LiveSessionAnalysisWorkbench } from "./LiveSessionAnalysisWorkbench";
import { SpatialModeViewerPane } from "./SpatialModeViewerPane";

export {
  extractErrorMessage,
  loadAnalyzePluginState,
  resolveAnalyzeStudioLayout,
  type AnalyzePluginLoadState,
  type AnalyzeStudioLayoutPlan,
} from "./analyzeStudioHostModel";

export interface PluginErrorBoundaryProps {
  readonly moduleId: AnalyzeModuleId;
  readonly moduleLabel: string;
  readonly children: ReactNode;
  readonly onError?: (error: Error, moduleId: AnalyzeModuleId) => void;
}

interface PluginErrorBoundaryState {
  readonly caughtError: Error | null;
}

/**
 * Isolated per-plugin React ErrorBoundary so a runtime crash inside one
 * Analyze module never crashes the Control Room shell or blocks other modules.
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
    if (prevProps.moduleId !== this.props.moduleId && this.state.caughtError !== null) {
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
            detail={this.props.moduleId}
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
  readonly registry?: AnalyzeModuleRegistry;
  readonly datasetRegistry?: DerivedDatasetRegistry;
  readonly phaseClock?: AnalysisFieldOverlayPhaseClock | null;
  readonly className?: string;
  readonly onPluginError?: (error: Error, moduleId: AnalyzeModuleId) => void;
  readonly onRoiBoxSelect?: (roiBox: [number, number, number, number] | null) => void;
}

const ANALYZE_SURFACE_STYLE: CSSProperties = {
  ["--fm-workspace-surface" as string]: "analyze",
};

/**
 * Thin, 100% physics-free host for the Mauve Analyze Studio.
 *
 * Responsibilities:
 *   1. Lazily loads the active `AnalyzeModulePlugin` solely via `ANALYZE_MODULE_REGISTRY.loadPlugin(activeModuleId)`.
 *   2. Wraps every plugin workspace in an isolated `PluginErrorBoundary` + `loading` state.
 *   3. Exclusively owns the Master–Detail `ResizablePanelGroup` between `plugin.CenterWorkspace`
 *      and the pure-Canvas2D `SpatialModeViewerPane` (`[Charts | Analyze 2D | Analyze 3D]` ×
 *      `[Solo | + 2D | + 3D | A vs B]`), keeping `ViewportTabHost` strictly Live-only.
 */
export function AnalyzeStudioHost({
  kernel = null,
  store,
  registry = ANALYZE_MODULE_REGISTRY,
  datasetRegistry: explicitDatasetRegistry,
  phaseClock,
  className,
  onPluginError,
  onRoiBoxSelect,
}: AnalyzeStudioHostProps = {}) {
  const activeStore = useAnalysisContextStore(store ?? kernel?.analysisContext);
  const datasetRegistry = useDerivedDatasetRegistry(
    explicitDatasetRegistry ?? kernel?.derivedDatasets,
  );
  const resolvedPhaseClock = phaseClock ?? kernel?.analysisFieldOverlay?.phaseClock ?? null;
  const sessionMode = useWorkspaceSessionMode();

  const activeModuleId = useAnalysisContextSelector((s) => s.activeModuleId, {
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

  const hasLiveKernel = Boolean(
    kernel &&
      typeof kernel === "object" &&
      "selection" in kernel &&
      kernel.selection &&
      "resources" in kernel &&
      kernel.resources &&
      "api" in kernel &&
      kernel.api,
  );
  const showLiveSessionWorkbench =
    hasLiveKernel &&
    sessionMode === "live-session" &&
    activeSource === null &&
    activeModuleId === "analysis.runs";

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

  const [reloadNonce, setReloadNonce] = useState(0);
  const cachedPlugin = registry.getLoadedPlugin(activeModuleId) ?? null;
  const [asyncLoadState, setAsyncLoadState] = useState<AnalyzePluginLoadState | null>(null);

  useEffect(() => {
    if (cachedPlugin) return;
    let cancelled = false;
    void loadAnalyzePluginState(registry, activeModuleId).then((result) => {
      if (cancelled) return;
      setAsyncLoadState(result);
    });

    return () => {
      cancelled = true;
    };
  }, [activeModuleId, cachedPlugin, registry, reloadNonce]);

  const loadState: AnalyzePluginLoadState = cachedPlugin
    ? { status: "ready", moduleId: activeModuleId, plugin: cachedPlugin, error: null }
    : asyncLoadState && asyncLoadState.moduleId === activeModuleId
      ? asyncLoadState
      : { status: "loading", moduleId: activeModuleId, plugin: null, error: null };

  const moduleLabel =
    manifest?.label ??
    (loadState.status === "ready" ? loadState.plugin.label : null) ??
    formatAnalyzeModuleFallbackLabel(activeModuleId);

  const SyncController =
    loadState.status === "ready" && loadState.moduleId === activeModuleId
      ? loadState.plugin.SyncController ?? null
      : null;

  const activePluginCommands =
    loadState.status === "ready" && loadState.moduleId === activeModuleId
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
    if (showLiveSessionWorkbench && kernel) {
      return (
        <PluginErrorBoundary
          key="live-session-workbench"
          moduleId={activeModuleId}
          moduleLabel={moduleLabel}
          onError={onPluginError}
        >
          <div className="fm-analyze-studio__master" data-analyze-plugin-master={activeModuleId}>
            <LiveSessionAnalysisWorkbench kernel={kernel} />
          </div>
        </PluginErrorBoundary>
      );
    }

    if (loadState.status === "loading" || loadState.moduleId !== activeModuleId) {
      return (
        <div className="fm-analyze-studio__scroll">
          <AnalyzeStateNotice
            detail={activeModuleId}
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
            detail={activeModuleId}
            message={loadState.error}
            onAction={handleRetryLoad}
            state="error"
            title={`Unable to load ${moduleLabel}`}
          />
        </div>
      );
    }

    const CenterWorkspace = loadState.plugin.CenterWorkspace;
    return (
      <PluginErrorBoundary
        key={activeModuleId}
        moduleId={activeModuleId}
        moduleLabel={moduleLabel}
        onError={onPluginError}
      >
        <div className="fm-analyze-studio__master" data-analyze-plugin-master={activeModuleId}>
          <CenterWorkspace
            moduleId={activeModuleId}
            splitMode={splitMode}
            viewSurface={viewSurface}
          />
        </div>
      </PluginErrorBoundary>
    );
  };

  const handleRoiBoxSelect = useCallback(
    (roiBox: [number, number, number, number] | null) => {
      activeStore.patchFocus({ roiBox: roiBox ?? undefined });
      onRoiBoxSelect?.(roiBox);
    },
    [activeStore, onRoiBoxSelect],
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
      // Stack charts above spatial detail when the center stage is narrower
      // than 720px so neither pane is crushed into a ~240px sliver.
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
    </div>
  );
}
