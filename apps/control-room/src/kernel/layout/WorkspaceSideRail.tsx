"use client";

import {
  Activity,
  Box,
  Crosshair,
  Database,
  Download,
  FileCheck,
  Gauge,
  GitBranch,
  History,
  LayoutGrid,
  ListTree,
  Move3d,
  Plus,
  ShieldCheck,
  SlidersHorizontal,
  Table2,
  type LucideIcon,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
} from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYZE_NODE_INSPECTOR_TOOL_ID,
  ANALYZE_SPATIAL_INSPECTOR_TOOL_ID,
  buildDerivedDatasetOwnerKey,
  selectActiveInstance,
  spectrumViewInput,
  useAnalysisContextSelector,
  useAnalyzeWorkspaceSelector,
  useDerivedDatasetRegistry,
} from "@/kernel/analysis";
import {
  EXPLORER_TABS,
  setExplorerActiveTab,
  useExplorerStoreSelector,
} from "@/modules/explorer/public";
import {
  useProblemsProjection,
  type ProblemProjectionRow,
} from "@/modules/footer/public";
import {
  setInspectorActiveTab,
  useInspectorActiveTab,
  useInspectorStagedDirtyCount,
  useInspectorTabs,
} from "@/modules/inspector/public";
import {
  isBuiltinLiveChartPaneKey,
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartsLeftTab,
  type LiveChartsRightTool,
  type LiveChartsViewTab,
} from "@/modules/live-charts/public";
import {
  setViewport3DInspectorContext,
  useViewport3DInspectorContext,
} from "@/modules/viewport-3d/public";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/shared/ui/Tooltip";
import { useToolbarRovingFocus } from "@/shared/ui/useToolbarRovingFocus";

import { useSessionErrorCount } from "../diagnostics/sessionErrorStore";
import { useKernel } from "../KernelContext";
import { useSessionStatusSelector } from "../resources/useSessionStatus";
import { liveChartsWorkspaceStore } from "../workspace/liveChartsWorkspace";
import { analyzeShellState, useAnalyzeShellState } from "./analyzeShellState";
import { useLayoutSelector } from "./useLayout";
import {
  isAnalyzeViewportModule,
  isLiveChartsViewportModule,
} from "./ViewportTabHost.model";
import { useWorkspaceSessionMode } from "./WorkspaceContentScope";
import { workspaceNavigation } from "./workspaceNavigation";
import {
  buildLeftRailZones,
  buildRightRailZones,
  type RailItemTone,
} from "./WorkspaceSideRail.model";

const CHART_TABS: readonly LiveChartsViewTab[] = [
  "overview", "magnetization", "energy", "convergence", "custom", "hysteresis", "fmr",
];

const INSPECTOR_TAB_ICONS: Record<string, LucideIcon> = {
  data: Database,
  diagnostics: Activity,
  evidence: FileCheck,
  geometry: Box,
  history: History,
  overview: LayoutGrid,
  placement: Move3d,
  policy: ShieldCheck,
  properties: SlidersHorizontal,
  provenance: GitBranch,
  quality: Gauge,
};

const LIVE_CHARTS_LEFT_ICONS: Record<LiveChartsLeftTab, LucideIcon> = {
  explorer: Database,
  windows: LayoutGrid,
  entries: Table2,
};

const LIVE_CHARTS_RIGHT_ICONS: Record<LiveChartsRightTool, LucideIcon> = {
  inspector: SlidersHorizontal,
  measure: Crosshair,
  export: Download,
};

interface RenderableRailItem {
  readonly id: string;
  readonly label: string;
  readonly active: boolean;
  readonly disabled: boolean;
  readonly disabledReason: string | null;
  readonly dirtyCount?: number;
  readonly errorCount?: number;
  readonly icon: LucideIcon;
  readonly tone: RailItemTone;
  readonly onSelect: () => void;
}

const RAIL_TOOLBAR_ITEM_SELECTOR = "button.fm-side-rail__item";
const EMPTY_PROBLEM_ROWS: readonly ProblemProjectionRow[] = [];

interface LeftRailLiveErrorScope {
  readonly activeSessionId: string | null;
  readonly problemRows: readonly ProblemProjectionRow[];
}

function LeftRailSessionErrorBridge({
  onChange,
}: {
  onChange: (scope: LeftRailLiveErrorScope) => void;
}) {
  const activeSessionId = useSessionStatusSelector(
    (resource) => resource.data?.session?.session_id ?? null,
  );
  const problemsProjection = useProblemsProjection({
    enabled: Boolean(activeSessionId),
    includeGeometryDiagnostics: false,
    includeResourceGaps: false,
  });
  const problemRows = activeSessionId
    ? problemsProjection.rows
    : EMPTY_PROBLEM_ROWS;

  useEffect(() => {
    onChange({ activeSessionId, problemRows });
  }, [activeSessionId, onChange, problemRows]);

  return null;
}

function useAnalyzeModuleRegistryRevision(): number {
  return useSyncExternalStore(
    useCallback((onStoreChange) => ANALYZE_MODULE_REGISTRY.subscribe(onStoreChange), []),
    () => ANALYZE_MODULE_REGISTRY.getRevision(),
    () => ANALYZE_MODULE_REGISTRY.getRevision(),
  );
}

/**
 * Contextual vertical icon side rails (Call D + Spec §§4.4–4.5 + MWG `toolbar`):
 * - Left Rail (3 zones): `Model` | `<hr>` | Live (`Resources | Live charts | Helper`) OR Analyze (Mauve `ANALYZE_MODULE_REGISTRY` + `+` popover) | `<hr>` | `Jobs | Diagnostics | Errors`
 * - Right Rail (2 zones): `Selection` (+ dynamic `tab:*`) | `<hr>` | Live (`3D View | Export`) OR Analyze (Mauve active plugin `RightToolPanels[]`)
 */
export function WorkspaceSideRail({ side }: { side: "left" | "right" }) {
  const kernel = useKernel();
  const navigation = workspaceNavigation(kernel);
  const sessionMode = useWorkspaceSessionMode();
  const panelVisible = useLayoutSelector((layout) => layout.panelVisible);
  const activeViewportId = useLayoutSelector(
    (layout) => layout.activeViewportMainModuleId,
  );
  const isAnalyze = isAnalyzeViewportModule(activeViewportId);
  const isLiveCharts = isLiveChartsViewportModule(activeViewportId);
  const liveChartsLeftDrawerMode = useLiveChartsUiSelector(
    (s) => s.leftDrawerMode,
  );
  const activeLiveChartsLeftTab = useLiveChartsUiSelector((s) => s.leftTab);
  const liveChartsRightToolActive = useLiveChartsUiSelector(
    (s) => s.rightToolActive,
  );
  const activeLiveChartsRightTool = useLiveChartsUiSelector((s) => s.rightTool);
  const chartTab = useLiveChartsUiSelector((s) => s.viewTab);
  const chartPane = useLiveChartsUiSelector((s) => s.selectedPaneId);

  const explorerTab = useExplorerStoreSelector((explorer) => explorer.activeTab);
  const [liveErrorScope, setLiveErrorScope] = useState<LeftRailLiveErrorScope>({
    activeSessionId: null,
    problemRows: EMPTY_PROBLEM_ROWS,
  });
  const handleLiveErrorScopeChange = useCallback((next: LeftRailLiveErrorScope) => {
    setLiveErrorScope((prev) =>
      prev.activeSessionId === next.activeSessionId &&
      prev.problemRows === next.problemRows
        ? prev
        : next,
    );
  }, []);
  const sessionErrorCount = useSessionErrorCount(
    liveErrorScope.activeSessionId,
    liveErrorScope.problemRows,
  );
  const inspectorTab = useInspectorActiveTab();
  const inspectorTabs = useInspectorTabs();
  const stagedDirtyCount = useInspectorStagedDirtyCount();
  const inspectorContext = useViewport3DInspectorContext();

  const leftDrawerView = useAnalyzeShellState((s) => s.leftDrawerView);
  const rightAnalyzeToolActive = useAnalyzeShellState(
    (s) => s.rightAnalyzeToolActive,
  );

  const activeWorkspaceSelection = useAnalyzeWorkspaceSelector(
    (s) => s.selection,
    { store: kernel.analyzeWorkspace },
  );
  const activeWorkspaceInstance = useAnalyzeWorkspaceSelector(
    (s) => selectActiveInstance(s),
    { store: kernel.analyzeWorkspace },
  );
  const activeAnalyzeModuleId = useAnalysisContextSelector(
    (s) => s.activeModuleId,
    { store: kernel.analysisContext },
  );
  const effectiveAnalyzePluginId = activeWorkspaceInstance
    ? ANALYZE_MODULE_REGISTRY.resolveLegacyPluginId(activeWorkspaceInstance.moduleId)
    : activeAnalyzeModuleId;
  const activeAnalysisSource = useAnalysisContextSelector(
    (s) => s.activeSource,
    { store: kernel.analysisContext },
  );
  const activeAnalyzeRightToolId = useAnalysisContextSelector(
    (s) => s.activeRightToolIdByModule[s.activeModuleId] ?? null,
    { store: kernel.analysisContext },
  );
  const analyzeViewSurface = useAnalysisContextSelector(
    (s) => s.viewSurface,
    { store: kernel.analysisContext },
  );
  const analyzeSplitMode = useAnalysisContextSelector(
    (s) => s.splitMode,
    { store: kernel.analysisContext },
  );
  const spatialVisualMode: "2d" | "3d" | null =
    analyzeViewSurface === "analyze-3d" || analyzeSplitMode === "split-3d"
      ? "3d"
      : analyzeViewSurface === "analyze-2d" ||
          analyzeSplitMode === "split-2d" ||
          analyzeSplitMode === "compare-ab"
        ? "2d"
        : null;

  const registryRevision = useAnalyzeModuleRegistryRevision();

  // Ensure the active Analyze plugin is loaded only when an instance is selected.
  useEffect(() => {
    if (!isAnalyze || !activeWorkspaceInstance) return;
    if (ANALYZE_MODULE_REGISTRY.getLoadedPlugin(effectiveAnalyzePluginId)) return;
    void ANALYZE_MODULE_REGISTRY.loadPlugin(effectiveAnalyzePluginId).catch(
      () => undefined,
    );
  }, [activeWorkspaceInstance, effectiveAnalyzePluginId, isAnalyze, registryRevision]);

  const activeLoadedPlugin = useMemo(() => {
    void registryRevision;
    if (!activeWorkspaceInstance || spectrumViewInput(activeWorkspaceInstance)) return null;
    return ANALYZE_MODULE_REGISTRY.getLoadedPlugin(effectiveAnalyzePluginId) ?? null;
  }, [activeWorkspaceInstance, effectiveAnalyzePluginId, registryRevision]);

  const derivedRegistry = useDerivedDatasetRegistry(kernel.derivedDatasets);
  const derivedVersion = useSyncExternalStore(
    useCallback((cb) => derivedRegistry.subscribe(cb), [derivedRegistry]),
    useCallback(() => derivedRegistry.listAll().length, [derivedRegistry]),
    useCallback(() => derivedRegistry.listAll().length, [derivedRegistry]),
  );

  const derivedOwnerKey = buildDerivedDatasetOwnerKey({ api: kernel.api });
  const activeDatasetKinds = useMemo(() => {
    void derivedVersion;
    if (!activeAnalysisSource) return [];
    return derivedRegistry
      .listForSource(activeAnalysisSource.id, derivedOwnerKey)
      .map((item) => item.datasetKind);
  }, [activeAnalysisSource, derivedOwnerKey, derivedRegistry, derivedVersion]);

  const open = side === "left" ? panelVisible.left : panelVisible.right;
  const setOpen = (visible: boolean) =>
    kernel.layout.setPanelVisible(side === "left" ? "left" : "right", visible);

  const choose = (active: boolean, disabled: boolean, select: () => void) => () => {
    if (disabled) return;
    const pending = navigation.getSnapshot().restore;
    if (pending) navigation.cancelRestore(pending.id);
    if (open && active) {
      setOpen(false);
      return;
    }
    select();
    if (!open) setOpen(true);
  };

  const explorerIconById = useMemo(
    () => new Map(EXPLORER_TABS.map((tab) => [tab.id, tab.icon] as const)),
    [],
  );

  const rightToolIconById = useMemo(
    () =>
      new Map(
        (activeLoadedPlugin?.RightToolPanels ?? []).map((panel) => [
          panel.id,
          panel.icon,
        ] as const),
      ),
    [activeLoadedPlugin],
  );

  const zones: readonly (readonly RenderableRailItem[])[] = useMemo(() => {
    if (side === "left") {
      const model = buildLeftRailZones({
        isAnalyze,
        isLiveCharts,
        liveChartsLeftDrawerMode,
        activeLiveChartsLeftTab,
        sessionMode,
        explorerTabs: EXPLORER_TABS,
        activeExplorerTab: explorerTab,
        leftDrawerView,
        sessionErrorCount,
      });

      const toRenderable = (
        item: (typeof model.zone1)[number],
      ): RenderableRailItem => {
        if (item.kind === "analyze-drawer" && item.drawerView) {
          const targetDrawerView = item.drawerView;
          return {
            id: item.id,
            label: item.label,
            active: item.active,
            disabled: item.disabled,
            disabledReason: item.disabledReason,
            icon: targetDrawerView === "analyze-catalog" ? Plus : ListTree,
            tone: item.tone,
            onSelect: choose(item.active, item.disabled, () => {
              analyzeShellState.setLeftDrawerView(targetDrawerView);
            }),
          };
        }
        if (item.kind === "live-charts-left" && item.liveChartsTab) {
          const tab = item.liveChartsTab;
          return {
            id: item.id,
            label: item.label,
            active: item.active,
            disabled: item.disabled,
            disabledReason: item.disabledReason,
            icon: LIVE_CHARTS_LEFT_ICONS[tab],
            tone: item.tone,
            onSelect: choose(item.active, item.disabled, () => {
              liveChartsUiStore.setLeftDrawerMode("live-charts");
              liveChartsUiStore.setLeftTab(tab);
            }),
          };
        }
        return {
          id: item.id,
          label: item.label,
          active: item.active,
          disabled: item.disabled,
          disabledReason: item.disabledReason,
          errorCount: item.errorCount,
          icon: explorerIconById.get(item.id as (typeof EXPLORER_TABS)[number]["id"]) ?? Box,
          tone: item.tone,
          onSelect: choose(item.active, item.disabled, () => {
            if (isAnalyze) {
              analyzeShellState.setLeftDrawerView("explorer");
            }
            if (isLiveCharts) {
              liveChartsUiStore.setLeftDrawerMode("explorer");
            }
            setExplorerActiveTab(item.id as (typeof EXPLORER_TABS)[number]["id"]);
          }),
        };
      };

      return [
        model.zone1.map(toRenderable),
        model.zone2.map(toRenderable),
        model.zone3.map(toRenderable),
      ];
    }

    const model = buildRightRailZones({
      isAnalyze,
      isLiveCharts,
      liveChartsRightToolActive,
      activeLiveChartsRightTool,
      sessionMode,
      inspectorContext,
      rightAnalyzeToolActive,
      inspectorTabs,
      activeInspectorTab: inspectorTab,
      stagedDirtyCount,
      analyzeRightToolPanels: activeLoadedPlugin?.RightToolPanels ?? [],
      activeAnalyzeRightToolId,
      activeAnalysisSource,
      activeDatasetKinds,
      spatialVisualMode,
    });

    const toRightRenderable = (
      item: (typeof model.zone1)[number],
    ): RenderableRailItem => {
      if (item.kind === "selection") {
        return {
          id: item.id,
          label: item.label,
          active: item.active,
          disabled: item.disabled,
          disabledReason: item.disabledReason,
          dirtyCount: item.dirtyCount,
          icon: Box,
          tone: item.tone,
          onSelect: choose(item.active, item.disabled, () => {
            analyzeShellState.setRightAnalyzeToolActive(false);
            if (isLiveCharts) {
              liveChartsUiStore.setRightToolActive(false);
            }
            setViewport3DInspectorContext("selection");
          }),
        };
      }
      if (item.kind === "selection-subtab" && item.toolId) {
        const tabId = item.toolId;
        return {
          id: item.id,
          label: item.label,
          active: item.active,
          disabled: item.disabled,
          disabledReason: item.disabledReason,
          icon: INSPECTOR_TAB_ICONS[tabId] ?? LayoutGrid,
          tone: item.tone,
          onSelect: choose(item.active, item.disabled, () => {
            analyzeShellState.setRightAnalyzeToolActive(false);
            if (isLiveCharts) {
              liveChartsUiStore.setRightToolActive(false);
            }
            setViewport3DInspectorContext("selection");
            setInspectorActiveTab(tabId);
          }),
        };
      }
      if (item.kind === "live-charts-right" && item.liveChartsTool) {
        const tool = item.liveChartsTool;
        return {
          id: item.id,
          label: item.label,
          active: item.active,
          disabled: item.disabled,
          disabledReason: item.disabledReason,
          icon: LIVE_CHARTS_RIGHT_ICONS[tool],
          tone: item.tone,
          onSelect: choose(item.active, item.disabled, () => {
            liveChartsUiStore.setRightTool(tool);
            liveChartsUiStore.setRightToolActive(true);
          }),
        };
      }
      if (item.kind === "analyze-tool" && item.toolId) {
        const toolId = item.toolId;
        const toolIcon =
          toolId === ANALYZE_NODE_INSPECTOR_TOOL_ID
            ? SlidersHorizontal
            : toolId === ANALYZE_SPATIAL_INSPECTOR_TOOL_ID
              ? spatialVisualMode === "3d"
                ? Box
                : LayoutGrid
              : (rightToolIconById.get(toolId) ?? SlidersHorizontal);
        return {
          id: item.id,
          label: item.label,
          active: item.active,
          disabled: item.disabled,
          disabledReason: item.disabledReason,
          icon: toolIcon,
          tone: item.tone,
          onSelect: choose(item.active, item.disabled, () => {
            (kernel.analysisContext ?? undefined)?.setActiveRightToolId(
              activeAnalyzeModuleId,
              toolId,
            );
            analyzeShellState.setRightAnalyzeToolActive(true);
          }),
        };
      }
      const liveContext = item.toolId === "export" ? "export" : "view";
      return {
        id: item.id,
        label: item.label,
        active: item.active,
        disabled: item.disabled,
        disabledReason: item.disabledReason,
        icon: liveContext === "export" ? Download : SlidersHorizontal,
        tone: item.tone,
        onSelect: choose(item.active, item.disabled, () => {
          analyzeShellState.setRightAnalyzeToolActive(false);
          setViewport3DInspectorContext(liveContext);
        }),
      };
    };

    return [
      model.zone1.map(toRightRenderable),
      model.zone2.map(toRightRenderable),
    ];
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    activeAnalysisSource,
    activeAnalyzeModuleId,
    activeAnalyzeRightToolId,
    activeDatasetKinds,
    activeLiveChartsLeftTab,
    activeLiveChartsRightTool,
    activeLoadedPlugin,
    explorerIconById,
    explorerTab,
    inspectorContext,
    inspectorTab,
    inspectorTabs,
    isAnalyze,
    isLiveCharts,
    kernel.analysisContext,
    leftDrawerView,
    liveChartsLeftDrawerMode,
    liveChartsRightToolActive,
    open,
    rightAnalyzeToolActive,
    rightToolIconById,
    sessionErrorCount,
    sessionMode,
    side,
    spatialVisualMode,
    stagedDirtyCount,
  ]);

  // Both rails observe the same controls. Only the right one owns the address
  // projection because it also knows which plugin tools are currently available.
  const restoreId = useSyncExternalStore(navigation.subscribe, () => {
    const state = navigation.getSnapshot();
    return state.restore ? null : state.restoreId;
  }, () => null);
  const applied = useRef(0);
  useLayoutEffect(() => {
    if (side !== "right" || sessionMode !== "live-session" || restoreId === null) return;
    const state = navigation.getSnapshot();
    if (state.restore || state.restoreId !== restoreId) return;
    if (applied.current !== restoreId && restoreId !== 0) {
      applied.current = restoreId;
      const { drawer, plugin, tool, surface, analysisSplit, chart, pane } = state.panels;
      if (isLiveCharts) {
        const chartTab = CHART_TABS.find((tab) => tab === chart) ?? "overview";
        const selected = liveChartsUiStore.getSnapshot().paneOrder.find((id) => id === pane);
        const paneId = pane && isBuiltinLiveChartPaneKey(pane) ? pane : selected ?? "mag";
        liveChartsUiStore.setViewTab(chartTab);
        liveChartsUiStore.selectPane(paneId);
        liveChartsWorkspaceStore.setSelectedDescriptorId(
          chartTab === "energy" || chartTab === "convergence" || chartTab === "custom" ? chartTab : "magnetization",
        );
        liveChartsUiStore.setLeftDrawerMode(drawer === "model" ? "explorer" : "live-charts");
        const leftTab = drawer === "entries" || drawer === "windows" ? drawer : "explorer";
        const rightTool = tool === "measure" || tool === "export" ? tool : "inspector";
        liveChartsUiStore.setLeftTab(leftTab);
        const showTool = state.inspector.right === "live-chart-tool";
        if (showTool) liveChartsUiStore.setRightTool(rightTool);
        // Applying defaults may leave every store unchanged. In that case there
        // is no subsequent render to remove stale parameters from the address.
        navigation.publishPanels({
          drawer: drawer === "model" ? drawer : leftTab, tool: showTool ? rightTool : null,
          chart: chartTab, pane: paneId,
        }, true);
      } else if (isAnalyze) {
        const {
          analysisInstance,
          analysisSource,
          analysisModel,
          analysisView,
        } = state.panels;
        const resolvedDrawer =
          drawer === "model"
            ? "explorer"
            : drawer === "analyze-catalog"
              ? "analyze-catalog"
              : "analyze-tree";
        analyzeShellState.setLeftDrawerView(resolvedDrawer);

        const ws = kernel.analyzeWorkspace;
        if (ws) {
          const snap = ws.get();
          if (analysisInstance && snap.instances.some((i) => i.instanceId === analysisInstance)) {
            ws.select({
              kind: "analysis-instance",
              instanceId: analysisInstance,
              viewId: analysisView ?? undefined,
            });
          } else if (
            analysisModel &&
            snap.analyticalModels.some((m) => m.modelInstanceId === analysisModel)
          ) {
            ws.select({ kind: "analytical-model", modelInstanceId: analysisModel });
          } else if (analysisSource && snap.sources.some((s) => s.id === analysisSource)) {
            ws.select({ kind: "source", sourceId: analysisSource });
          } else if (plugin) {
            // Spec 36 §3: legacy `plugin` query param alone never fabricates a draft or computes;
            // select an existing instance ONLY when unambiguous.
            const matching = snap.instances.filter(
              (i) => i.moduleId === plugin || ANALYZE_MODULE_REGISTRY.resolveLegacyPluginId(i.moduleId) === plugin,
            );
            if (matching.length === 1) {
              ws.select({
                kind: "analysis-instance",
                instanceId: matching[0]!.instanceId,
                viewId: matching[0]!.activeViewId,
              });
            }
          }
        }

        const resolvedSurface =
          surface === "analyze-2d" ? surface :
          surface === "analyze-3d" ? surface : "charts";
        const resolvedSplit =
          analysisSplit === "split-2d" ? analysisSplit :
          analysisSplit === "split-3d" ? analysisSplit :
          analysisSplit === "compare-ab" ? analysisSplit : "solo";
        kernel.analysisContext?.setViewSurface(resolvedSurface);
        kernel.analysisContext?.setSplitMode(resolvedSplit);
        if (state.inspector.right === "analyze-tool") {
          kernel.analysisContext?.setActiveRightToolId(
            activeAnalyzeModuleId,
            tool ?? ANALYZE_NODE_INSPECTOR_TOOL_ID,
          );
        }
        navigation.publishPanels({
          drawer: resolvedDrawer === "explorer" ? "model" : resolvedDrawer,
          analysisInstance: analysisInstance ?? null,
          analysisSource: analysisSource ?? null,
          analysisModel: analysisModel ?? null,
          analysisView: analysisView ?? null,
          surface: resolvedSurface,
          analysisSplit: resolvedSplit,
          tool: state.inspector.right === "analyze-tool" ? (tool ?? ANALYZE_NODE_INSPECTOR_TOOL_ID) : null,
        }, true);
      }
      return;
    }
    applied.current = restoreId;
    if (isLiveCharts) {
      navigation.publishPanels({
        drawer: liveChartsLeftDrawerMode === "explorer" ? "model" : activeLiveChartsLeftTab,
        tool: liveChartsRightToolActive ? activeLiveChartsRightTool : null,
        chart: chartTab, pane: chartPane,
      });
    } else if (isAnalyze) {
      const resolved = zones[1].find((item) => item.active)?.id.slice("analyze-tool:".length);
      const sel = activeWorkspaceSelection;
      navigation.publishPanels({
        drawer: leftDrawerView === "explorer" ? "model" : leftDrawerView,
        analysisInstance:
          sel.kind === "analysis-instance" || sel.kind === "analysis-reference"
            ? sel.instanceId
            : null,
        analysisSource: sel.kind === "source" ? sel.sourceId : null,
        analysisModel: sel.kind === "analytical-model" ? sel.modelInstanceId : null,
        analysisView: sel.kind === "analysis-instance" ? (sel.viewId ?? null) : null,
        analysisRev: activeWorkspaceInstance ? String(activeWorkspaceInstance.resultRevision) : null,
        tool: rightAnalyzeToolActive ? (resolved ?? activeAnalyzeRightToolId ?? ANALYZE_NODE_INSPECTOR_TOOL_ID) : null,
        surface: analyzeViewSurface, analysisSplit: analyzeSplitMode,
      }, Boolean(rightAnalyzeToolActive && resolved && resolved !== activeAnalyzeRightToolId));
    } else {
      navigation.publishPanels({});
    }
  }, [
    activeAnalyzeModuleId, activeAnalyzeRightToolId, activeLiveChartsLeftTab, activeLiveChartsRightTool,
    activeLoadedPlugin, activeWorkspaceInstance, activeWorkspaceSelection, analyzeSplitMode,
    analyzeViewSurface, chartPane, chartTab, isAnalyze, isLiveCharts, kernel.analysisContext,
    kernel.analyzeWorkspace, leftDrawerView, liveChartsLeftDrawerMode,
    liveChartsRightToolActive, navigation, restoreId, rightAnalyzeToolActive, sessionMode, side,
    zones,
  ]);

  const railRef = useRef<HTMLDivElement | null>(null);
  const rovingSignature = useMemo(
    () =>
      zones
        .map((zone) => zone.map((item) => `${item.id}:${item.disabled}`).join(","))
        .join("|"),
    [zones],
  );
  const onToolbarKeyDown = useToolbarRovingFocus(railRef, {
    orientation: "vertical",
    itemSelector: RAIL_TOOLBAR_ITEM_SELECTOR,
    deps: [rovingSignature],
  });

  const tooltipSide = side === "left" ? "right" : "left";
  const surfaceTone = isAnalyze ? "analyze" : "live";
  const surfaceStyle = {
    "--fm-workspace-surface": surfaceTone,
  } as CSSProperties;

  let flatIndex = 0;

  return (
    <TooltipProvider delayDuration={300}>
      {side === "left" && kernel.api && kernel.resources ? (
        <LeftRailSessionErrorBridge onChange={handleLiveErrorScopeChange} />
      ) : null}
      <div
        aria-label={
          side === "left"
            ? isAnalyze
              ? "Analyze modules and workspace explorer"
              : isLiveCharts
                ? "Live Charts data explorer and workspace panels"
                : "Model builder panels"
            : isAnalyze
              ? "Selection and Analyze tool panels"
              : isLiveCharts
                ? "Selection and Live Charts tool panels"
                : "Inspector panels"
        }
        aria-orientation="vertical"
        className="fm-side-rail"
        data-open={open}
        data-side={side}
        data-workspace-surface={surfaceTone}
        onKeyDown={onToolbarKeyDown}
        ref={railRef}
        role="toolbar"
        style={surfaceStyle}
        {...({ focusgroup: "toolbar wrap block" } as Record<string, string>)}
      >
        {zones.map((zone, zoneIndex) => (
          <div
            className="fm-side-rail__zone"
            data-rail-zone={zoneIndex + 1}
            key={`zone-${zoneIndex + 1}`}
          >
            {zoneIndex > 0 ? <hr className="fm-rail-sep" /> : null}
            {zone.map((item) => {
              const Icon = item.icon;
              const isFirst = flatIndex === 0;
              flatIndex += 1;
              const accessibleLabel = item.disabledReason
                ? `${item.label} (${item.disabledReason})`
                : item.dirtyCount
                  ? `${item.label} (${item.dirtyCount} unapplied ${item.dirtyCount === 1 ? "change" : "changes"})`
                  : item.errorCount
                    ? `${item.label} (${item.errorCount} ${item.errorCount === 1 ? "error" : "errors"} recorded)`
                    : item.label;

              return (
                <Tooltip key={item.id}>
                  <TooltipTrigger asChild>
                    <button
                      aria-disabled={item.disabled || undefined}
                      aria-label={accessibleLabel}
                      aria-pressed={open && item.active && !item.disabled}
                      className="fm-side-rail__item"
                      data-active={item.active}
                      data-dirty-fields-count={item.dirtyCount}
                      data-disabled-reason={item.disabledReason ?? undefined}
                      data-error-count={item.errorCount}
                      data-rail-item={item.id}
                      data-rail-tone={item.tone}
                      data-restore-panel={
                        isFirst
                          ? side === "left"
                            ? "panel-left"
                            : "panel-right"
                          : undefined
                      }
                      onClick={(event) => {
                        if (item.disabled) {
                          event.preventDefault();
                          return;
                        }
                        item.onSelect();
                      }}
                      style={
                        item.tone === "study"
                          ? ({
                              "--fm-accent": "var(--fm-hue-study-text)",
                            } as CSSProperties)
                          : undefined
                      }
                      title={accessibleLabel}
                      type="button"
                    >
                      <Icon aria-hidden="true" size={18} strokeWidth={1.75} />
                      {item.dirtyCount ? (
                        <span
                          aria-hidden="true"
                          className="fm-side-rail__dirty-dot"
                        />
                      ) : null}
                      {item.errorCount ? (
                        <span
                          aria-hidden="true"
                          className="fm-side-rail__error-badge"
                        >
                          {item.errorCount > 99 ? "99+" : item.errorCount}
                        </span>
                      ) : null}
                      <span className="sr-only">{accessibleLabel}</span>
                    </button>
                  </TooltipTrigger>
                  <TooltipContent
                    className="fm-side-rail__tooltip"
                    data-side={tooltipSide}
                    side={tooltipSide}
                    sideOffset={8}
                  >
                    {accessibleLabel}
                  </TooltipContent>
                </Tooltip>
              );
            })}
          </div>
        ))}
      </div>
    </TooltipProvider>
  );
}
