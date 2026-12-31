"use client";

import {
  Component,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ErrorInfo,
  type ReactNode,
} from "react";
import { PanelRightClose } from "lucide-react";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYZE_NODE_INSPECTOR_TOOL_ID,
  ANALYZE_SPATIAL_INSPECTOR_TOOL_ID,
  buildDerivedDatasetOwnerKey,
  selectActiveInstance,
  spectrumViewInput,
  useAnalyzeWorkspaceSelector,
  useAnalysisContextSelector,
  useDerivedDatasetRegistry,
  type AnalyzeModuleId,
  type AnalyzeModulePlugin,
} from "@/kernel/analysis";
import { useKernel } from "@/kernel/KernelContext";
import { createCommandContext } from "@/kernel/commands/commandContext";
import {
  analyzeShellState,
  useAnalyzeShellState,
} from "@/kernel/layout/analyzeShellState";
import { useLayoutSelector } from "@/kernel/layout/useLayout";
import { workspaceNavigation } from "@/kernel/layout/workspaceNavigation";
import { isAnalyzeViewportModule } from "@/kernel/layout/ViewportTabHost.model";
import {
  useWorkspaceContentScope,
  useWorkspaceSessionMode,
} from "@/kernel/layout/WorkspaceContentScope";
import { WorkspaceRenderProfiler } from "@/kernel/performance/reactRenderProfiler";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { EMPTY_SELECTION, type Selection } from "@/kernel/selection/selectionTypes";
import {
  selectionSnapshotEquals,
  useSelectionSelector,
} from "@/kernel/selection/useSelection";
import {
  liveChartsUiStore,
  useLiveChartsUiSelector,
} from "@/modules/live-charts/public";
import {
  Viewport3DExportPanelOutlet,
  Viewport3DInspectorOutlet,
  setViewport3DInspectorContext,
  useViewport3DInspectorDestination,
} from "@/modules/viewport-3d/public";
import { Button } from "@/shared/ui/Button";
import { DropdownMenuItem } from "@/shared/ui/DropdownMenu";
import { PanelChrome, usePanelChromeControls } from "@/shared/ui/PanelFrame";

import {
  InspectorContexts,
  type InspectorContextMode,
} from "./InspectorContexts";
import { InspectorDirtySelectionGuard } from "./InspectorDirtySelectionGuard";
import {
  InspectorEditSessionProvider,
  useInspectorEditSessionStore,
  useStagedDirtyFieldCount,
} from "./InspectorEditSession";
import { resolveInspectorDescriptor } from "./inspectorDescriptor";
import { inspectorFitCommandId } from "./inspectorFitCommand";
import { resolveInspectorPanel } from "./inspectorRegistry";
import { resolveUnknownInspectorRoute } from "./inspectorRouteCatalog";
import {
  publishInspectorStagedDirtyCount,
  publishInspectorTabs,
} from "./InspectorTabState";
import { LiveChartsStudioInspector } from "./inspectors/visualizations/LiveChartsStudioInspector";
import { AnalyzeStudioInspector } from "./inspectors/results/analyze-studio/AnalyzeStudioInspector";
import {
  InspectorHostProvider,
  type InspectorHostBreadcrumbSelection,
  type InspectorHostContextValue,
} from "./template/InspectorHostContext";
import { AnalyzeSpatialVisualizationInspector } from "./visualization/AnalyzeSpatialVisualizationInspector";
import { useRightInspectorNavigation } from "./useRightInspectorNavigation";

function PendingFormBridge() {
  const { pendingForms } = useKernel();
  const store = useInspectorEditSessionStore();

  useLayoutEffect(() => {
    if (!pendingForms || !store) return;
    const owner = Symbol("inspector-pending-form");
    const sync = () => {
      const form = store.getCurrentSession();
      if (!form) {
        pendingForms.unregister(owner);
      } else if (!pendingForms.update(owner, form)) {
        pendingForms.register(owner, form);
      }
    };
    const unsubscribe = store.subscribe(sync);
    sync();
    return () => {
      unsubscribe();
      pendingForms.unregister(owner);
    };
  }, [pendingForms, store]);

  return null;
}

export default function InspectorModule() {
  return (
    <WorkspaceRenderProfiler id="InspectorModule">
      <InspectorEditSessionProvider>
        <PendingFormBridge />
        <TopLevelGuardedInspector />
      </InspectorEditSessionProvider>
    </WorkspaceRenderProfiler>
  );
}

function TopLevelGuardedInspector() {
  const kernel = useKernel();
  const navigation = workspaceNavigation(kernel);
  const readRestoreId = () => {
    const state = navigation.getSnapshot();
    return state.restore ? null : state.restoreId;
  };
  const restoreId = useSyncExternalStore(navigation.subscribe, readRestoreId, readRestoreId);
  const destination = useViewport3DInspectorDestination();
  const { context: liveContext, visited: viewVisited, exportVisited } = destination;
  const activeViewportId = useLayoutSelector(
    (layout) => layout.activeViewportMainModuleId,
  );
  const isAnalyze = isAnalyzeViewportModule(activeViewportId);
  const isLiveCharts = activeViewportId === "live-charts";
  const rightAnalyzeToolActive = useAnalyzeShellState(
    (s) => s.rightAnalyzeToolActive,
  );
  const liveChartsRightToolActive = useLiveChartsUiSelector(
    (s) => s.rightToolActive,
  );
  const analyzeModuleId = useAnalysisContextSelector((s) => s.activeModuleId, {
    store: kernel.analysisContext,
  });
  const analyzeViewSurface = useAnalysisContextSelector((s) => s.viewSurface, {
    store: kernel.analysisContext,
  });
  const analyzeSplitMode = useAnalysisContextSelector((s) => s.splitMode, {
    store: kernel.analysisContext,
  });
  const spatialVisualMode: "2d" | "3d" | null =
    isAnalyze &&
    (analyzeViewSurface === "analyze-3d" || analyzeSplitMode === "split-3d")
      ? "3d"
      : isAnalyze &&
          (analyzeViewSurface === "analyze-2d" ||
            analyzeSplitMode === "split-2d" ||
            analyzeSplitMode === "compare-ab")
        ? "2d"
        : null;

  // Automatically open the constrained 2D/3D Visualization Inspector in the right dock
  // whenever the user opens a 2D or 3D spatial view in Analyze Studio, and restore the
  // previously active analytical chart inspector when returning to Solo Charts.
  const prevSpatialModeRef = useRef<"2d" | "3d" | null>(null);
  const prevNonSpatialToolByModuleRef = useRef<Record<string, string | null>>({});
  const lastSpatialRestore = useRef(0);
  useEffect(() => {
    if (restoreId === null || navigation.getSnapshot().restore) return;
    // The rail applies the linked module and surface in a layout effect. Let
    // its selectors catch up before consuming the restore for this render.
    const active = kernel.analysisContext?.get();
    if (isAnalyze && active && (active.activeModuleId !== analyzeModuleId ||
        active.viewSurface !== analyzeViewSurface || active.splitMode !== analyzeSplitMode)) return;
    const prev = prevSpatialModeRef.current;
    prevSpatialModeRef.current = spatialVisualMode;
    const restoring = restoreId !== 0 && restoreId !== lastSpatialRestore.current;
    lastSpatialRestore.current = restoreId;
    const currentToolId = active?.activeRightToolIdByModule[analyzeModuleId] ?? null;

    if (restoring && navigation.getSnapshot().panels.tool) return;
    if (spatialVisualMode && prev !== spatialVisualMode) {
      if (currentToolId && currentToolId !== ANALYZE_SPATIAL_INSPECTOR_TOOL_ID) {
        prevNonSpatialToolByModuleRef.current[analyzeModuleId] = currentToolId;
      }
      kernel.analysisContext?.setActiveRightToolId(
        analyzeModuleId,
        ANALYZE_SPATIAL_INSPECTOR_TOOL_ID,
      );
      if (!restoring) analyzeShellState.setRightAnalyzeToolActive(true);
    } else if (
      prev !== null &&
      spatialVisualMode === null &&
      isAnalyze &&
      currentToolId === ANALYZE_SPATIAL_INSPECTOR_TOOL_ID
    ) {
      const restored =
        prevNonSpatialToolByModuleRef.current[analyzeModuleId] ??
        ANALYZE_MODULE_REGISTRY.getLoadedPlugin(analyzeModuleId)
          ?.RightToolPanels.find((panel) => panel.id !== ANALYZE_SPATIAL_INSPECTOR_TOOL_ID)
          ?.id ??
        null;
      if (restored) {
        kernel.analysisContext?.setActiveRightToolId(analyzeModuleId, restored);
      }
    }
  }, [analyzeModuleId, analyzeSplitMode, analyzeViewSurface, isAnalyze, kernel.analysisContext, navigation,
    restoreId, spatialVisualMode]);
  const dirtyFieldCount = useStagedDirtyFieldCount();
  useLayoutEffect(() => {
    publishInspectorStagedDirtyCount(dirtyFieldCount);
    return () => publishInspectorStagedDirtyCount(0);
  }, [dirtyFieldCount]);

  const projectOnly = useWorkspaceContentScope() === "project";
  const sessionMode = useWorkspaceSessionMode();
  const selection = useSelectionSelector((state) => state, {
    isEqual: selectionSnapshotEquals,
  });

  const effectiveSelection =
    projectOnly && selection.ref?.type !== "materialized-dataset"
      ? EMPTY_SELECTION
      : selection;

  const restoreSelectionTab = useCallback(() => {
    analyzeShellState.setRightAnalyzeToolActive(false);
    liveChartsUiStore.setRightToolActive(false);
    setViewport3DInspectorContext("selection");
  }, []);

  // Act on the accepted selection, including a delayed Apply/Discard.
  // A cancelled transition must leave the pinned field untouched.
  const cadRequest = effectiveSelection.kind === "object.mesh" &&
    effectiveSelection.ref?.type === "scene-object" ? effectiveSelection.ref.cadRequest : undefined;
  useEffect(() => {
    if (!cadRequest || navigation.getSnapshot().restore) return;
    kernel.visualization.clearSavedFieldPresentation();
    restoreSelectionTab();
  }, [cadRequest, kernel.visualization, navigation, restoreSelectionTab]);

  const effectiveContext: InspectorContextMode =
    isAnalyze && rightAnalyzeToolActive
      ? "analyze-tool"
      : isLiveCharts
        ? (liveChartsRightToolActive ? "live-chart-tool" : "selection")
        : liveContext;

  const handleContextChange = useCallback((next: InspectorContextMode) => {
    const pending = navigation.getSnapshot().restore;
    if (pending) navigation.cancelRestore(pending.id);
    if (next === "analyze-tool") {
      liveChartsUiStore.setRightToolActive(false);
      analyzeShellState.setRightAnalyzeToolActive(true);
      return;
    }
    if (next === "live-chart-tool") {
      analyzeShellState.setRightAnalyzeToolActive(false);
      liveChartsUiStore.setRightToolActive(true);
      return;
    }
    analyzeShellState.setRightAnalyzeToolActive(false);
    liveChartsUiStore.setRightToolActive(false);
    setViewport3DInspectorContext(next);
  }, [navigation]);

  const hasViewport3D = Boolean(kernel.modules.get("viewport-3d"));
  useRightInspectorNavigation({
    navigation,
    restoreId,
    destination,
    context: effectiveContext,
    select: handleContextChange,
    isAnalyze,
    isLiveCharts,
    canShowViewportTools: hasViewport3D && sessionMode === "live-session",
  });

  return (
    <InspectorDirtySelectionGuard
      controller={kernel.selection}
      selection={effectiveSelection}
      onRestoreSelectionTab={restoreSelectionTab}
    >
      {(guardedSelection) => (
        <InspectorContexts
          analyzeToolPanel={isAnalyze ? <AnalyzeRightToolOutlet /> : null}
          context={effectiveContext}
          dirtyFieldCount={dirtyFieldCount}
          exportPanel={
            hasViewport3D && exportVisited ? <ExportInspectorPanel /> : null
          }
          liveChartToolPanel={isLiveCharts ? <LiveChartsRightToolOutlet /> : null}
          onContextChange={handleContextChange}
          view={hasViewport3D && viewVisited ? <ViewInspectorPanel /> : null}
          viewActions={<ViewInspectorActions />}
        >
          <div className="fm-inspector__selection-host">
            <SelectionInspectorOutlet
              guardedSelection={guardedSelection}
              projectOnly={projectOnly}
              nonLiveMode={sessionMode !== "live-session"}
            />
          </div>
        </InspectorContexts>
      )}
    </InspectorDirtySelectionGuard>
  );
}

interface RightToolBoundaryProps {
  readonly panelKey: string;
  readonly children: ReactNode;
}

interface RightToolBoundaryState {
  readonly errorMessage: string | null;
}

class AnalyzeRightToolBoundary extends Component<
  RightToolBoundaryProps,
  RightToolBoundaryState
> {
  state: RightToolBoundaryState = { errorMessage: null };

  static getDerivedStateFromError(error: unknown): RightToolBoundaryState {
    return {
      errorMessage:
        error instanceof Error
          ? error.message
          : "Analyze tool panel failed to render.",
    };
  }

  componentDidCatch(_error: unknown, _info: ErrorInfo): void {
    // Isolate plugin errors so Selection Inspector & shell remain responsive.
  }

  componentDidUpdate(prevProps: RightToolBoundaryProps): void {
    if (prevProps.panelKey !== this.props.panelKey && this.state.errorMessage) {
      this.setState({ errorMessage: null });
    }
  }

  render(): ReactNode {
    if (this.state.errorMessage) {
      return (
        <div
          className="p-3 text-fm-xs text-fm-danger"
          data-analyze-right-tool-error="true"
          role="alert"
        >
          Analyze tool panel error: {this.state.errorMessage}
        </div>
      );
    }
    return this.props.children;
  }
}

function useRegistryVersion(): number {
  const versionRef = useRef(0);
  return useSyncExternalStore(
    (onStoreChange) =>
      ANALYZE_MODULE_REGISTRY.subscribe(() => {
        versionRef.current += 1;
        onStoreChange();
      }),
    () => versionRef.current,
    () => 0,
  );
}

export function AnalyzeRightToolOutlet() {
  const kernel = useKernel();
  const activeModuleId = useAnalysisContextSelector((s) => s.activeModuleId, {
    store: kernel.analysisContext,
  });
  const activeSource = useAnalysisContextSelector((s) => s.activeSource, {
    store: kernel.analysisContext,
  });
  const activeToolId = useAnalysisContextSelector(
    (s) => s.activeRightToolIdByModule[s.activeModuleId] ?? null,
    { store: kernel.analysisContext },
  );
  const viewSurface = useAnalysisContextSelector((s) => s.viewSurface, {
    store: kernel.analysisContext,
  });
  const splitMode = useAnalysisContextSelector((s) => s.splitMode, {
    store: kernel.analysisContext,
  });
  const spatialVisualMode: "2d" | "3d" | null =
    viewSurface === "analyze-3d" || splitMode === "split-3d"
      ? "3d"
      : viewSurface === "analyze-2d" ||
          splitMode === "split-2d" ||
          splitMode === "compare-ab"
        ? "2d"
        : null;
  const registryVersion = useRegistryVersion();
  const cachedPlugin = useMemo(() => {
    void registryVersion;
    return ANALYZE_MODULE_REGISTRY.getLoadedPlugin(activeModuleId) ?? null;
  }, [activeModuleId, registryVersion]);
  const [asyncState, setAsyncState] = useState<{
    moduleId: AnalyzeModuleId;
    plugin: AnalyzeModulePlugin | null;
    error: string | null;
  } | null>(null);

  useEffect(() => {
    if (cachedPlugin) return;
    let cancelled = false;
    void ANALYZE_MODULE_REGISTRY.loadPlugin(activeModuleId)
      .then((plugin) => {
        if (!cancelled) {
          setAsyncState({ moduleId: activeModuleId, plugin, error: null });
        }
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setAsyncState({
            moduleId: activeModuleId,
            plugin: null,
            error:
              error instanceof Error
                ? error.message
                : `Could not load ${activeModuleId} tools.`,
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [activeModuleId, cachedPlugin]);

  const loadedPlugin =
    cachedPlugin ?? (asyncState?.moduleId === activeModuleId ? asyncState.plugin : null);
  const loadError =
    cachedPlugin ? null : asyncState?.moduleId === activeModuleId ? asyncState.error : null;

  const derivedRegistry = useDerivedDatasetRegistry(kernel.derivedDatasets);
  const derivedVersion = useSyncExternalStore(
    useCallback((cb) => derivedRegistry.subscribe(cb), [derivedRegistry]),
    useCallback(() => derivedRegistry.listAll().length, [derivedRegistry]),
    useCallback(() => derivedRegistry.listAll().length, [derivedRegistry]),
  );

  const derivedOwnerKey = buildDerivedDatasetOwnerKey({ api: kernel.api });
  const datasetKinds = useMemo(() => {
    void derivedVersion;
    if (!activeSource) return [];
    return derivedRegistry
      .listForSource(activeSource.id, derivedOwnerKey)
      .map((item) => item.datasetKind);
  }, [activeSource, derivedOwnerKey, derivedRegistry, derivedVersion]);

  const availablePanels = useMemo(() => {
    if (!loadedPlugin) return [];
    return loadedPlugin.RightToolPanels.filter((panel) =>
      panel.availableWhen
        ? panel.availableWhen({ source: activeSource, datasetKinds })
        : true,
    );
  }, [activeSource, datasetKinds, loadedPlugin]);

  const linkedSpectrum = useAnalyzeWorkspaceSelector(
    (state) => Boolean(spectrumViewInput(selectActiveInstance(state))),
    { store: kernel.analyzeWorkspace },
  );
  const showingNodeInspector =
    linkedSpectrum || activeToolId === ANALYZE_NODE_INSPECTOR_TOOL_ID ||
    (activeToolId === null && spatialVisualMode === null);

  const showingSpatialInspector =
    spatialVisualMode !== null &&
    (activeToolId === ANALYZE_SPATIAL_INSPECTOR_TOOL_ID || activeToolId === null);

  const activePanel =
    availablePanels.find((panel) => panel.id === activeToolId) ??
    availablePanels[0] ??
    null;

  const PanelComponent = activePanel?.Component ?? null;

  return (
    <section
      aria-label={
        showingNodeInspector
          ? "Analyze Studio Inspector"
          : showingSpatialInspector
            ? `${spatialVisualMode === "3d" ? "3D" : "2D"} Visualization Analyze tool`
            : activePanel
              ? `${activePanel.label} Analyze tool`
              : "Analyze tool inspector"
      }
      className="fm-inspector-view fm-analyze-left-drawer"
      data-analyze-module-id={activeModuleId}
      data-analyze-right-tool-id={
        showingNodeInspector
          ? ANALYZE_NODE_INSPECTOR_TOOL_ID
          : showingSpatialInspector
            ? ANALYZE_SPATIAL_INSPECTOR_TOOL_ID
            : (activePanel?.id ?? "none")
      }
    >
      {showingNodeInspector ? (
        <AnalyzeRightToolBoundary panelKey="analyze-studio-node-inspector">
          <AnalyzeStudioInspector workspaceStore={kernel.analyzeWorkspace} />
        </AnalyzeRightToolBoundary>
      ) : showingSpatialInspector && spatialVisualMode ? (
        <AnalyzeRightToolBoundary
          panelKey={`${activeModuleId}:${ANALYZE_SPATIAL_INSPECTOR_TOOL_ID}:${spatialVisualMode}`}
        >
          <AnalyzeSpatialVisualizationInspector
            mode={spatialVisualMode}
            store={kernel.analysisContext}
          />
        </AnalyzeRightToolBoundary>
      ) : loadError ? (
        <div className="p-3 text-fm-xs text-fm-danger" role="alert">
          {loadError}
        </div>
      ) : PanelComponent && activePanel ? (
        <AnalyzeRightToolBoundary
          panelKey={`${activeModuleId}:${activePanel.id}`}
        >
          <PanelComponent moduleId={activeModuleId as AnalyzeModuleId} />
        </AnalyzeRightToolBoundary>
      ) : loadedPlugin ? (
        <div className="p-3 text-fm-xs text-fm-muted" role="status">
          No right tool panel is available for {loadedPlugin.label}.
        </div>
      ) : (
        <div className="p-3 text-fm-xs text-fm-muted" role="status">
          Loading Analyze tools…
        </div>
      )}
    </section>
  );
}

class LiveChartsRightToolBoundary extends Component<
  RightToolBoundaryProps,
  RightToolBoundaryState
> {
  state: RightToolBoundaryState = { errorMessage: null };

  static getDerivedStateFromError(error: unknown): RightToolBoundaryState {
    return {
      errorMessage:
        error instanceof Error
          ? error.message
          : "Live Charts tool panel failed to render.",
    };
  }

  componentDidCatch(_error: unknown, _info: ErrorInfo): void {
    // Isolate panel errors so Selection Inspector & shell remain responsive.
  }

  componentDidUpdate(prevProps: RightToolBoundaryProps): void {
    if (prevProps.panelKey !== this.props.panelKey && this.state.errorMessage) {
      this.setState({ errorMessage: null });
    }
  }

  render(): ReactNode {
    if (this.state.errorMessage) {
      return (
        <div
          className="p-3 text-fm-xs text-fm-danger"
          data-live-charts-right-tool-error="true"
          role="alert"
        >
          Live Charts tool panel error: {this.state.errorMessage}
        </div>
      );
    }
    return this.props.children;
  }
}

export function LiveChartsRightToolOutlet() {
  const navigation = workspaceNavigation(useKernel());
  const rightTool = useLiveChartsUiSelector((s) => s.rightTool);
  const selectedPaneId = useLiveChartsUiSelector((s) => s.selectedPaneId);

  return (
    <section
      aria-label="Live Charts Studio Inspector"
      className="fm-inspector-view"
      data-live-charts-right-tool={rightTool}
    >
      <LiveChartsRightToolBoundary panelKey={`${rightTool}:${selectedPaneId}`}>
        <LiveChartsStudioInspector navigation={navigation.charts} />
      </LiveChartsRightToolBoundary>
    </section>
  );
}

function ViewInspectorPanel() {
  return (
    <section aria-label="3D View Inspector" className="fm-inspector-view">
      <Viewport3DInspectorOutlet />
    </section>
  );
}

function ExportInspectorPanel() {
  return (
    <section aria-label="3D Export Inspector" className="fm-inspector-view">
      <Viewport3DExportPanelOutlet />
    </section>
  );
}

function ViewInspectorActions() {
  const kernel = useKernel();
  const chrome = usePanelChromeControls();
  const hide = () => kernel.layout.setPanelVisible("right", false);
  return (
    <PanelChrome className="fm-inspector-contexts__actions">
      <Button
        aria-label="Hide Inspector"
        size="icon"
        variant="ghost"
        onClick={() => (chrome ? chrome.hideWith(hide) : hide())}
      >
        <PanelRightClose aria-hidden="true" size={16} />
      </Button>
    </PanelChrome>
  );
}

function SelectionInspectorOutlet({
  guardedSelection,
  nonLiveMode,
  projectOnly,
}: {
  guardedSelection: Selection;
  nonLiveMode: boolean;
  projectOnly: boolean;
}) {
  const kernel = useKernel();
  const chrome = usePanelChromeControls();
  const scrollScopeKey = sessionRequestScopeKey(useSessionResourceIdentity());

  useLayoutEffect(() => {
    publishInspectorTabs([]);
    return () => publishInspectorTabs([]);
  }, []);

  const handleFocus = useCallback(() => {
    if (projectOnly || nonLiveMode) return;
    const commandId = inspectorFitCommandId(
      kernel.layout.get().activeViewportMainModuleId,
    );
    if (commandId === "field-map.fit") {
      // The 2D fit writes the planar interaction through visualization sync.
      void kernel.commands.execute(
        commandId,
        createCommandContext("inspector", kernel),
      );
      return;
    }
    void kernel.commands.execute(commandId, {
      layout: kernel.layout,
      selection: kernel.selection,
      source: "inspector",
    });
  }, [kernel, nonLiveMode, projectOnly]);

  const handleToggleVisibility = useCallback(() => {
    void kernel.commands.execute(
      "panels:inspector:toggle",
      createCommandContext("inspector", kernel, {
        sourceDetail: "inspector-header",
      }),
    );
  }, [kernel]);

  const handleSelectBreadcrumb = useCallback(
    (next: InspectorHostBreadcrumbSelection) => {
      if (!projectOnly || next.ref?.type === "materialized-dataset") {
        kernel.selection.set(next, "inspector");
      }
    },
    [kernel.selection, projectOnly],
  );

  const canInspect =
    !projectOnly || guardedSelection.ref?.type === "materialized-dataset";
  const panel = canInspect ? resolveInspectorPanel(guardedSelection) : null;
  const fallbackPanel =
    canInspect && guardedSelection.kind
      ? resolveUnknownInspectorRoute().contribution
      : null;
  const descriptor = useMemo(() => {
    const baseDescriptor = resolveInspectorDescriptor(guardedSelection);
    return {
      ...baseDescriptor,
      title: panel?.title ?? fallbackPanel?.title ?? baseDescriptor.title,
    };
  }, [fallbackPanel?.title, guardedSelection, panel?.title]);

  const hostValue = useMemo<InspectorHostContextValue>(
    () => ({
      descriptor,
      navigation: workspaceNavigation(kernel),
      scrollScopeKey: nonLiveMode || projectOnly ? null : scrollScopeKey,
      focusDisabled: projectOnly || nonLiveMode,
      onFocus: handleFocus,
      onSelectBreadcrumb: handleSelectBreadcrumb,
      onToggleVisibility: handleToggleVisibility,
    }),
    [
      descriptor,
      handleFocus,
      handleSelectBreadcrumb,
      handleToggleVisibility,
      kernel,
      nonLiveMode,
      projectOnly,
      scrollScopeKey,
    ],
  );

  const Panel = panel?.component ?? fallbackPanel?.component ?? null;

  if (Panel) {
    return (
      <InspectorHostProvider value={hostValue}>
        <Panel selection={guardedSelection} />
      </InspectorHostProvider>
    );
  }

  return (
    <section
      aria-label="Inspector"
      className="fm-inspector fm-inspector--empty"
      data-domain={descriptor.domain}
      data-inspector-owner={descriptor.ownerId}
    >
      <PanelChrome
        menuItems={<DropdownMenuItem disabled>Copy node ID</DropdownMenuItem>}
      >
        <span className="fm-panel-chrome__title">Inspector</span>
        <Button
          aria-label="Hide Inspector"
          className="fm-inspector__panel-toggle"
          data-panel-toggle="inspector"
          size="icon"
          type="button"
          variant="ghost"
          onClick={() =>
            chrome
              ? chrome.hideWith(handleToggleVisibility)
              : handleToggleVisibility()
          }
        >
          <PanelRightClose aria-hidden="true" size={16} />
        </Button>
      </PanelChrome>
      <div className="fm-inspector__empty">
        {nonLiveMode
          ? "Select an Analyze tool on the right rail or open a run/dataset to inspect details."
          : "Select an explorer node."}
      </div>
    </section>
  );
}
