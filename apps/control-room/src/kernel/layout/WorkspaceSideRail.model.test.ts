import { describe, expect, it } from "vitest";

import { isLiveChartsViewportModule } from "./ViewportTabHost.model";
import {
  buildLeftRailZones,
  buildRightRailZones,
  computeNextVerticalToolbarIndex,
} from "./WorkspaceSideRail.model";

const EXPLORER_TABS = [
  { id: "model", label: "Model" },
  { id: "resources", label: "Resources" },
  { id: "live-charts", label: "Live charts" },
  { id: "helper", label: "Helper" },
  { id: "jobs", label: "Jobs" },
  { id: "diagnostics", label: "Diagnostics" },
  { id: "errors", label: "Errors" },
];

const ANALYZE_MANIFESTS = [
  { id: "analysis.runs" as const, label: "Runs & Sweeps" },
  { id: "analysis.dispersion" as const, label: "Dispersion" },
];

describe("isLiveChartsViewportModule", () => {
  it("identifies live-charts viewport module safely for nullish and non-matching values", () => {
    expect(isLiveChartsViewportModule("live-charts")).toBe(true);
    expect(isLiveChartsViewportModule("viewport-3d")).toBe(false);
    expect(isLiveChartsViewportModule("analysis-plots")).toBe(false);
    expect(isLiveChartsViewportModule(null)).toBe(false);
    expect(isLiveChartsViewportModule(undefined)).toBe(false);
  });
});

describe("WorkspaceSideRail.model Live Charts contextual zones", () => {
  it("swaps Left Rail Zone 2 to canonical accent Live Charts tools while keeping Zone 1 Model and Zone 3 global tabs", () => {
    const zones = buildLeftRailZones({
      isAnalyze: false,
      isLiveCharts: true,
      liveChartsLeftDrawerMode: "live-charts",
      activeLiveChartsLeftTab: "windows",
      sessionMode: "live-session",
      explorerTabs: EXPLORER_TABS,
      activeExplorerTab: "model",
      leftDrawerView: "explorer",
      activeAnalyzeModuleId: "analysis.runs",
      visibleAnalyzeManifests: ANALYZE_MANIFESTS,
      sessionErrorCount: 2,
    });

    expect(zones.zone1.map((item) => item.id)).toEqual(["model"]);
    expect(zones.zone1[0]?.disabled).toBe(false);
    expect(zones.zone1[0]?.active).toBe(false);

    expect(zones.zone2).toEqual([
      {
        id: "live-charts-left:explorer",
        label: "Data Explorer",
        active: false,
        disabled: false,
        disabledReason: null,
        tone: "default",
        kind: "live-charts-left",
        liveChartsTab: "explorer",
      },
      {
        id: "live-charts-left:windows",
        label: "Windows & Layout",
        active: true,
        disabled: false,
        disabledReason: null,
        tone: "default",
        kind: "live-charts-left",
        liveChartsTab: "windows",
      },
      {
        id: "live-charts-left:entries",
        label: "Entry Log",
        active: false,
        disabled: false,
        disabledReason: null,
        tone: "default",
        kind: "live-charts-left",
        liveChartsTab: "entries",
      },
    ]);

    expect(zones.zone3.map((item) => item.id)).toEqual([
      "jobs",
      "diagnostics",
      "errors",
    ]);
    expect(zones.zone3.every((item) => !item.active)).toBe(true);
    expect(zones.zone3[2]?.errorCount).toBe(2);
    expect(zones.showAnalyzeAddPopover).toBe(false);
  });

  it("activates Explorer tabs and deactivates Live Charts tools when left drawer switches to explorer mode", () => {
    const zones = buildLeftRailZones({
      isAnalyze: false,
      isLiveCharts: true,
      liveChartsLeftDrawerMode: "explorer",
      activeLiveChartsLeftTab: "explorer",
      sessionMode: "empty-session",
      explorerTabs: EXPLORER_TABS,
      activeExplorerTab: "jobs",
      leftDrawerView: "explorer",
      activeAnalyzeModuleId: "analysis.runs",
      visibleAnalyzeManifests: ANALYZE_MANIFESTS,
      sessionErrorCount: 0,
    });

    expect(zones.zone1[0]?.disabled).toBe(true);
    expect(zones.zone1[0]?.active).toBe(false);
    expect(zones.zone2.every((item) => !item.active)).toBe(true);
    expect(zones.zone3.find((item) => item.id === "jobs")?.active).toBe(true);
  });

  it("swaps Right Rail Zone 2 to canonical accent Live Charts tools while pinning Selection + dirty count in Zone 1", () => {
    const toolActive = buildRightRailZones({
      isAnalyze: false,
      isLiveCharts: true,
      liveChartsRightToolActive: true,
      activeLiveChartsRightTool: "measure",
      sessionMode: "live-session",
      inspectorContext: "selection",
      rightAnalyzeToolActive: false,
      inspectorTabs: [{ id: "geometry", label: "Geometry" }],
      activeInspectorTab: "geometry",
      stagedDirtyCount: 3,
      analyzeRightToolPanels: [],
      activeAnalyzeRightToolId: null,
      activeAnalysisSource: null,
      activeDatasetKinds: [],
    });

    expect(toolActive.zone1).toHaveLength(1);
    expect(toolActive.zone1[0]?.id).toBe("selection");
    expect(toolActive.zone1[0]?.active).toBe(false);
    expect(toolActive.zone1[0]?.dirtyCount).toBe(3);

    expect(toolActive.zone2).toEqual([
      {
        id: "live-charts-right:inspector",
        label: "Chart Inspector",
        active: false,
        disabled: false,
        disabledReason: null,
        tone: "default",
        kind: "live-charts-right",
        toolId: "inspector",
        liveChartsTool: "inspector",
      },
      {
        id: "live-charts-right:measure",
        label: "Measure Δ A/B",
        active: true,
        disabled: false,
        disabledReason: null,
        tone: "default",
        kind: "live-charts-right",
        toolId: "measure",
        liveChartsTool: "measure",
      },
      {
        id: "live-charts-right:export",
        label: "Export & Provenance",
        active: false,
        disabled: false,
        disabledReason: null,
        tone: "default",
        kind: "live-charts-right",
        toolId: "export",
        liveChartsTool: "export",
      },
    ]);

    const selectionActive = buildRightRailZones({
      isAnalyze: false,
      isLiveCharts: true,
      liveChartsRightToolActive: false,
      activeLiveChartsRightTool: "measure",
      sessionMode: "live-session",
      inspectorContext: "view",
      rightAnalyzeToolActive: false,
      inspectorTabs: [
        { id: "geometry", label: "Geometry" },
        { id: "placement", label: "Placement" },
      ],
      activeInspectorTab: "placement",
      stagedDirtyCount: 1,
      analyzeRightToolPanels: [],
      activeAnalyzeRightToolId: null,
      activeAnalysisSource: null,
      activeDatasetKinds: [],
    });

    expect(selectionActive.zone1.map((item) => item.id)).toEqual([
      "selection",
      "tab:geometry",
      "tab:placement",
    ]);
    expect(selectionActive.zone1[0]?.active).toBe(true);
    expect(selectionActive.zone1[2]?.active).toBe(true);
    expect(selectionActive.zone2.every((item) => !item.active)).toBe(true);
  });

  it("preserves default Live and Analyze behavior and vertical keyboard roving wrap-around", () => {
    const liveLeft = buildLeftRailZones({
      isAnalyze: false,
      sessionMode: "live-session",
      explorerTabs: EXPLORER_TABS,
      activeExplorerTab: "resources",
      leftDrawerView: "explorer",
      activeAnalyzeModuleId: "analysis.runs",
      visibleAnalyzeManifests: ANALYZE_MANIFESTS,
      sessionErrorCount: 0,
    });
    expect(liveLeft.zone2.map((item) => item.id)).toEqual([
      "resources",
      "live-charts",
      "helper",
    ]);
    expect(liveLeft.zone2[0]?.active).toBe(true);
    expect(computeNextVerticalToolbarIndex(2, 3, "ArrowDown")).toBe(0);
    expect(computeNextVerticalToolbarIndex(0, 3, "ArrowUp")).toBe(2);
  });

  it("pins Analyze Left Rail Zone 2 to EXACTLY 2 fixed Mauve icons (Analyze Tree & Add Analysis) while preserving global Zone 1 & Zone 3", () => {
    const analyzeLeft = buildLeftRailZones({
      isAnalyze: true,
      sessionMode: "live-session",
      explorerTabs: EXPLORER_TABS,
      activeExplorerTab: "model",
      leftDrawerView: "analyze-tree",
      activeAnalyzeModuleId: "analysis.dispersion",
      visibleAnalyzeManifests: ANALYZE_MANIFESTS,
      sessionErrorCount: 1,
    });

    expect(analyzeLeft.zone1.map((i) => i.id)).toEqual(["model"]);
    expect(analyzeLeft.zone2).toEqual([
      {
        id: "analyze-tree",
        label: "Analyze Tree",
        active: true,
        disabled: false,
        disabledReason: null,
        tone: "mauve",
        kind: "analyze-drawer",
        drawerView: "analyze-tree",
      },
      {
        id: "analyze-catalog",
        label: "Add Analysis",
        active: false,
        disabled: false,
        disabledReason: null,
        tone: "mauve",
        kind: "analyze-drawer",
        drawerView: "analyze-catalog",
      },
    ]);
    expect(analyzeLeft.zone3.map((i) => i.id)).toEqual(["jobs", "diagnostics", "errors"]);
    expect(analyzeLeft.zone3[2]?.errorCount).toBe(1);
    expect(analyzeLeft.showAnalyzeAddPopover).toBe(false);

    // Right rail in Analyze leads Zone 2 with Mauve unified Analyze Inspector
    const analyzeRight = buildRightRailZones({
      isAnalyze: true,
      sessionMode: "live-session",
      inspectorContext: "selection",
      rightAnalyzeToolActive: true,
      inspectorTabs: [],
      activeInspectorTab: null,
      stagedDirtyCount: 0,
      analyzeRightToolPanels: [],
      activeAnalyzeRightToolId: null,
      activeAnalysisSource: null,
      activeDatasetKinds: [],
      spatialVisualMode: "2d",
    });
    expect(analyzeRight.zone1.map((i) => i.id)).toEqual(["selection"]);
    expect(analyzeRight.zone2.map((i) => i.label)).toEqual([
      "Analyze Inspector",
      "2D Visualization",
    ]);
    expect(analyzeRight.zone2.every((i) => i.tone === "mauve")).toBe(true);
    expect(analyzeRight.zone2[0]?.active).toBe(true);
  });
});
