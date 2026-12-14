import type {
  LiveChartsLeftTab,
  LiveChartsRightTool,
} from "@/modules/live-charts/public";

import { ANALYZE_SPATIAL_INSPECTOR_TOOL_ID } from "../analysis/analysisContextStore";
import type {
  AnalysisDatasetKind,
  AnalysisSource,
  AnalyzeModuleId,
  AnalyzeModuleManifest,
  AnalyzeRightToolPanelDescriptor,
} from "../analysis/analysisContextTypes";
import type { AnalyzeLeftDrawerView } from "./analyzeShellState";
import type { WorkspaceSessionMode } from "./workspaceSessionMode";

export type RailItemTone = "default" | "mauve" | "study";

export interface SideRailExplorerTabDescriptor {
  readonly id: string;
  readonly label: string;
}

export interface SideRailInspectorTabDescriptor {
  readonly id: string;
  readonly label: string;
}

export interface LeftRailZoneItemModel {
  readonly id: string;
  readonly label: string;
  readonly active: boolean;
  readonly disabled: boolean;
  readonly disabledReason: string | null;
  readonly errorCount?: number;
  readonly tone: RailItemTone;
  readonly kind: "explorer" | "analyze-module" | "live-charts-left";
  readonly moduleId?: AnalyzeModuleId;
  readonly liveChartsTab?: LiveChartsLeftTab;
}

export interface LeftRailZonesModel {
  readonly zone1: readonly LeftRailZoneItemModel[];
  readonly zone2: readonly LeftRailZoneItemModel[];
  readonly zone3: readonly LeftRailZoneItemModel[];
  readonly showAnalyzeAddPopover: boolean;
}

export interface BuildLeftRailZonesInput {
  readonly isAnalyze: boolean;
  readonly isLiveCharts?: boolean;
  readonly liveChartsLeftDrawerMode?: "live-charts" | "explorer";
  readonly activeLiveChartsLeftTab?: LiveChartsLeftTab;
  readonly sessionMode: WorkspaceSessionMode;
  readonly explorerTabs: readonly SideRailExplorerTabDescriptor[];
  readonly activeExplorerTab: string;
  readonly leftDrawerView: AnalyzeLeftDrawerView;
  readonly activeAnalyzeModuleId: AnalyzeModuleId;
  readonly visibleAnalyzeManifests: readonly Pick<
    AnalyzeModuleManifest,
    "id" | "label"
  >[];
  readonly sessionErrorCount: number;
}

const LIVE_CHARTS_LEFT_TOOLS: readonly {
  readonly id: string;
  readonly tab: LiveChartsLeftTab;
  readonly label: string;
}[] = [
  { id: "live-charts-left:explorer", tab: "explorer", label: "Data Explorer" },
  { id: "live-charts-left:windows", tab: "windows", label: "Windows & Layout" },
  { id: "live-charts-left:entries", tab: "entries", label: "Entry Log" },
];

const LIVE_CHARTS_RIGHT_TOOLS: readonly {
  readonly id: string;
  readonly tool: LiveChartsRightTool;
  readonly label: string;
}[] = [
  { id: "live-charts-right:inspector", tool: "inspector", label: "Chart Inspector" },
  { id: "live-charts-right:measure", tool: "measure", label: "Measure Δ A/B" },
  { id: "live-charts-right:export", tool: "export", label: "Export & Provenance" },
];

const LIVE_ZONE2_EXPLORER_TAB_IDS = new Set([
  "resources",
  "live-charts",
  "helper",
  "script-outline",
  "session-files",
]);

const GLOBAL_ZONE3_EXPLORER_TAB_IDS = new Set([
  "jobs",
  "diagnostics",
  "errors",
]);

const MODEL_DISABLED_REASON =
  "Model Builder requires an active simulation session.";

/**
 * Pure 3-zone Left Rail builder (Call D + Spec §4.4):
 * - Zone 1: `Model` (always present; `aria-disabled` in empty-session/standalone-folder)
 * - Zone 2: Live tabs preserve `Resources | Live charts | Helper`;
 *           Live Charts swaps to canonical accent `Data Explorer | Windows & Layout | Entry Log`;
 *           Analyze swaps to Mauve `ANALYZE_MODULE_REGISTRY` core + enabled optional modules + `+` popover
 * - Zone 3: `Jobs | Diagnostics | Errors` (always present)
 */
export function buildLeftRailZones(
  input: BuildLeftRailZonesInput,
): LeftRailZonesModel {
  const explorerTabMap = new Map(
    input.explorerTabs.map((tab) => [tab.id, tab] as const),
  );

  const isLiveCharts = Boolean(input.isLiveCharts) && !input.isAnalyze;
  const liveChartsDrawerMode = input.liveChartsLeftDrawerMode ?? "live-charts";
  const activeLiveChartsLeftTab = input.activeLiveChartsLeftTab ?? "explorer";
  const explorerActive = input.isAnalyze
    ? input.leftDrawerView === "explorer"
    : isLiveCharts
      ? liveChartsDrawerMode === "explorer"
      : true;
  const modelDisabled =
    input.sessionMode === "empty-session" ||
    input.sessionMode === "standalone-folder";
  const modelTab = explorerTabMap.get("model") ?? { id: "model", label: "Model" };

  const zone1: LeftRailZoneItemModel[] = [
    {
      id: modelTab.id,
      label:
        input.sessionMode === "project-readonly"
          ? `${modelTab.label} (read-only)`
          : modelTab.label,
      active: !modelDisabled && explorerActive && input.activeExplorerTab === "model",
      disabled: modelDisabled,
      disabledReason: modelDisabled ? MODEL_DISABLED_REASON : null,
      tone: "default",
      kind: "explorer",
    },
  ];

  const zone2: LeftRailZoneItemModel[] = input.isAnalyze
    ? input.visibleAnalyzeManifests.map((manifest) => ({
        id: manifest.id,
        label: manifest.label,
        active:
          input.leftDrawerView === "analyze-module" &&
          input.activeAnalyzeModuleId === manifest.id,
        disabled: false,
        disabledReason: null,
        tone: "mauve",
        kind: "analyze-module",
        moduleId: manifest.id,
      }))
    : isLiveCharts
      ? LIVE_CHARTS_LEFT_TOOLS.map((tool) => ({
          id: tool.id,
          label: tool.label,
          active:
            liveChartsDrawerMode === "live-charts" &&
            activeLiveChartsLeftTab === tool.tab,
          disabled: false,
          disabledReason: null,
          tone: "default",
          kind: "live-charts-left",
          liveChartsTab: tool.tab,
        }))
      : input.explorerTabs
          .filter((tab) => LIVE_ZONE2_EXPLORER_TAB_IDS.has(tab.id))
          .map((tab) => ({
            id: tab.id,
            label: tab.label,
            active: explorerActive && input.activeExplorerTab === tab.id,
            disabled: false,
            disabledReason: null,
            tone: "default",
            kind: "explorer",
          }));

  const zone3: LeftRailZoneItemModel[] = input.explorerTabs
    .filter((tab) => GLOBAL_ZONE3_EXPLORER_TAB_IDS.has(tab.id))
    .map((tab) => ({
      id: tab.id,
      label: tab.label,
      active: explorerActive && input.activeExplorerTab === tab.id,
      disabled: false,
      disabledReason: null,
      errorCount:
        tab.id === "errors" && input.sessionErrorCount > 0
          ? input.sessionErrorCount
          : undefined,
      tone: "default",
      kind: "explorer",
    }));

  return {
    zone1,
    zone2,
    zone3,
    showAnalyzeAddPopover: input.isAnalyze,
  };
}

export interface RightRailZoneItemModel {
  readonly id: string;
  readonly label: string;
  readonly active: boolean;
  readonly disabled: boolean;
  readonly disabledReason: string | null;
  readonly dirtyCount?: number;
  readonly tone: RailItemTone;
  readonly kind:
    | "selection"
    | "selection-subtab"
    | "live-tool"
    | "analyze-tool"
    | "live-charts-right";
  readonly toolId?: string;
  readonly liveChartsTool?: LiveChartsRightTool;
}

export interface RightRailZonesModel {
  readonly zone1: readonly RightRailZoneItemModel[];
  readonly zone2: readonly RightRailZoneItemModel[];
}

export interface BuildRightRailZonesInput {
  readonly isAnalyze: boolean;
  readonly isLiveCharts?: boolean;
  readonly liveChartsRightToolActive?: boolean;
  readonly activeLiveChartsRightTool?: LiveChartsRightTool;
  readonly sessionMode: WorkspaceSessionMode;
  readonly inspectorContext: "selection" | "view" | "export";
  readonly rightAnalyzeToolActive: boolean;
  readonly inspectorTabs: readonly SideRailInspectorTabDescriptor[];
  readonly activeInspectorTab: string | null;
  readonly stagedDirtyCount: number;
  readonly analyzeRightToolPanels: readonly Pick<
    AnalyzeRightToolPanelDescriptor,
    "id" | "label" | "availableWhen"
  >[];
  readonly activeAnalyzeRightToolId: string | null;
  readonly activeAnalysisSource: AnalysisSource | null;
  readonly activeDatasetKinds: readonly AnalysisDatasetKind[];
  /** When a 2D or 3D spatial viewer is open in Analyze Studio, injects the shared constrained Visualization Inspector tool. */
  readonly spatialVisualMode?: "2d" | "3d" | null;
}

/**
 * Pure 2-zone Right Rail builder (Call D + Spec §4.4):
 * - Zone 1: `Selection` (always present with dirty dot) + dynamic object `tab:*` sub-tabs
 * - Zone 2: Live tabs preserve `3D View | Export`;
 *           Live Charts swaps to canonical accent `Chart Inspector | Measure Δ A/B | Export & Provenance`;
 *           Analyze swaps to Mauve icons from active plugin's `RightToolPanels[]`
 */
export function buildRightRailZones(
  input: BuildRightRailZonesInput,
): RightRailZonesModel {
  const isLiveCharts = Boolean(input.isLiveCharts) && !input.isAnalyze;
  const liveChartsRightToolActive = input.liveChartsRightToolActive ?? true;
  const activeLiveChartsRightTool =
    input.activeLiveChartsRightTool ?? "inspector";
  const selectionActive =
    !(input.isAnalyze && input.rightAnalyzeToolActive) &&
    (isLiveCharts ? !liveChartsRightToolActive : input.inspectorContext === "selection");

  const zone1: RightRailZoneItemModel[] = [
    {
      id: "selection",
      label: "Selection",
      active: selectionActive,
      disabled: false,
      disabledReason: null,
      dirtyCount: input.stagedDirtyCount > 0 ? input.stagedDirtyCount : undefined,
      tone: "default",
      kind: "selection",
    },
    ...(selectionActive ? input.inspectorTabs : []).map((tab) => ({
      id: `tab:${tab.id}`,
      label: tab.label,
      active: input.activeInspectorTab === tab.id,
      disabled: false,
      disabledReason: null,
      tone: "default" as const,
      kind: "selection-subtab" as const,
      toolId: tab.id,
    })),
  ];

  let zone2: RightRailZoneItemModel[];
  if (input.isAnalyze) {
    const pluginPanels = input.analyzeRightToolPanels.filter((panel) =>
      panel.availableWhen
        ? panel.availableWhen({
            source: input.activeAnalysisSource,
            datasetKinds: input.activeDatasetKinds,
          })
        : true,
    );
    const visiblePanels: readonly { readonly id: string; readonly label: string }[] =
      input.spatialVisualMode
        ? [
            {
              id: ANALYZE_SPATIAL_INSPECTOR_TOOL_ID,
              label:
                input.spatialVisualMode === "3d"
                  ? "3D Visualization"
                  : "2D Visualization",
            },
            ...pluginPanels,
          ]
        : pluginPanels;
    const resolvedActiveToolId =
      input.activeAnalyzeRightToolId &&
      visiblePanels.some((p) => p.id === input.activeAnalyzeRightToolId)
        ? input.activeAnalyzeRightToolId
        : (visiblePanels[0]?.id ?? null);

    zone2 = visiblePanels.map((panel) => ({
      id: `analyze-tool:${panel.id}`,
      label: panel.label,
      active:
        input.rightAnalyzeToolActive && resolvedActiveToolId === panel.id,
      disabled: false,
      disabledReason: null,
      tone: "mauve",
      kind: "analyze-tool",
      toolId: panel.id,
    }));
  } else if (isLiveCharts) {
    zone2 = LIVE_CHARTS_RIGHT_TOOLS.map((tool) => ({
      id: tool.id,
      label: tool.label,
      active:
        liveChartsRightToolActive && activeLiveChartsRightTool === tool.tool,
      disabled: false,
      disabledReason: null,
      tone: "default",
      kind: "live-charts-right",
      toolId: tool.tool,
      liveChartsTool: tool.tool,
    }));
  } else {
    const liveToolsDisabled = input.sessionMode !== "live-session";
    const liveToolsReason = liveToolsDisabled
      ? "3D View and Export require an active simulation session."
      : null;
    zone2 = [
      {
        id: "view",
        label: "3D View",
        active: !liveToolsDisabled && input.inspectorContext === "view",
        disabled: liveToolsDisabled,
        disabledReason: liveToolsReason,
        tone: "default",
        kind: "live-tool",
        toolId: "view",
      },
      {
        id: "export",
        label: "Export",
        active: !liveToolsDisabled && input.inspectorContext === "export",
        disabled: liveToolsDisabled,
        disabledReason: liveToolsReason,
        tone: "default",
        kind: "live-tool",
        toolId: "export",
      },
    ];
  }

  return { zone1, zone2 };
}

/**
 * Pure vertical toolbar keyboard roving focus transition (`ArrowDown` / `ArrowUp` / `Home` / `End`)
 * matching `useToolbarRovingFocus({ orientation: "vertical" })` with wrap-around across zone dividers.
 */
export function computeNextVerticalToolbarIndex(
  currentIndex: number,
  itemCount: number,
  key: string,
): number | null {
  if (itemCount <= 0 || currentIndex < 0 || currentIndex >= itemCount) {
    return null;
  }
  switch (key) {
    case "ArrowDown":
      return (currentIndex + 1) % itemCount;
    case "ArrowUp":
      return (currentIndex - 1 + itemCount) % itemCount;
    case "Home":
      return 0;
    case "End":
      return itemCount - 1;
    default:
      return null;
  }
}
