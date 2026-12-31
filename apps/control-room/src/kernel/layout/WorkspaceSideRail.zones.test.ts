import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import {
  buildLeftRailZones,
  buildRightRailZones,
  computeNextVerticalToolbarIndex,
} from "./WorkspaceSideRail.model";
import {
  resolveWorkspaceSessionMode,
  workspaceSurfaceForViewportModule,
} from "./workspaceSessionMode";

const srcRoot = join(import.meta.dirname, "../..");
const readSrc = (relPath: string) => readFileSync(join(srcRoot, relPath), "utf8");

const LIVE_EXPLORER_TABS = [
  { id: "model", label: "Model" },
  { id: "resources", label: "Resources" },
  { id: "results", label: "Results" },
  { id: "live-charts", label: "Live charts" },
  { id: "jobs", label: "Jobs" },
  { id: "diagnostics", label: "Diagnostics" },
  { id: "helper", label: "Helper" },
  { id: "errors", label: "Errors" },
];

const CORE_ANALYZE_MANIFESTS = [
  { id: "analysis.runs" as const, label: "Runs & Sweeps" },
  { id: "analysis.dispersion" as const, label: "Dispersion" },
  { id: "analysis.resonance" as const, label: "FMR & Resonance" },
  { id: "analysis.eigensolve" as const, label: "Eigensolve" },
  { id: "analysis.hysteresis" as const, label: "Hysteresis" },
  { id: "analysis.time-tables" as const, label: "Time & Tables" },
  { id: "analysis.fft-spectrum" as const, label: "FFT Spectrum" },
];

describe("WorkspaceSideRail 3-zone / 2-zone contextual logic (Call D)", () => {
  it("preserves Live left rail zones (Model | Resources, Live charts, Helper | Jobs, Diagnostics, Errors)", () => {
    const zones = buildLeftRailZones({
      isAnalyze: false,
      sessionMode: "live-session",
      explorerTabs: LIVE_EXPLORER_TABS,
      activeExplorerTab: "model",
      leftDrawerView: "explorer",
      activeAnalyzeModuleId: "analysis.runs",
      visibleAnalyzeManifests: CORE_ANALYZE_MANIFESTS,
      sessionErrorCount: 3,
    });

    expect(zones.zone1.map((i) => i.id)).toEqual(["model"]);
    expect(zones.zone1[0]?.disabled).toBe(false);
    expect(zones.zone2.map((i) => i.id)).toEqual([
      "resources",
      "live-charts",
      "helper",
    ]);
    expect(zones.zone3.map((i) => i.id)).toEqual([
      "jobs",
      "diagnostics",
      "errors",
    ]);
    expect(zones.zone3[2]?.errorCount).toBe(3);
    expect(zones.showAnalyzeAddPopover).toBe(false);
  });

  it("swaps ONLY Left Rail Zone 2 to EXACTLY 2 fixed Mauve Analyze icons (Analyze Tree & Add Analysis) when Analyze is active", () => {
    const zones = buildLeftRailZones({
      isAnalyze: true,
      sessionMode: "empty-session",
      explorerTabs: LIVE_EXPLORER_TABS,
      activeExplorerTab: "model",
      leftDrawerView: "analyze-tree",
      activeAnalyzeModuleId: "analysis.dispersion",
      visibleAnalyzeManifests: CORE_ANALYZE_MANIFESTS,
      sessionErrorCount: 0,
    });

    // Zone 1 Model stays present and aria-disabled in empty-session.
    expect(zones.zone1.map((i) => i.id)).toEqual(["model"]);
    expect(zones.zone1[0]?.disabled).toBe(true);
    expect(zones.zone1[0]?.disabledReason).toBeTruthy();

    // Spec 36 §2: Zone 2 swaps to EXACTLY 2 fixed Mauve icons (never per-module icons or (+) popover).
    expect(zones.zone2.map((i) => i.id)).toEqual([
      "analyze-tree",
      "analyze-catalog",
    ]);
    expect(zones.zone2.every((i) => i.tone === "mauve")).toBe(true);
    expect(zones.zone2.find((i) => i.id === "analyze-tree")?.active).toBe(true);
    expect(zones.showAnalyzeAddPopover).toBe(false);

    // Zone 3 stays global across Live and Analyze.
    expect(zones.zone3.map((i) => i.id)).toEqual(["jobs", "diagnostics", "errors"]);
  });

  it("preserves Selection + dynamic tab:* sub-tabs in Right Rail Zone 1 and swaps ONLY Zone 2 in Analyze", () => {
    const liveRight = buildRightRailZones({
      isAnalyze: false,
      sessionMode: "live-session",
      inspectorContext: "selection",
      rightAnalyzeToolActive: false,
      inspectorTabs: [
        { id: "geometry", label: "Geometry" },
        { id: "placement", label: "Placement" },
      ],
      activeInspectorTab: "placement",
      stagedDirtyCount: 2,
      analyzeRightToolPanels: [],
      activeAnalyzeRightToolId: null,
      activeAnalysisSource: null,
      activeDatasetKinds: [],
    });

    expect(liveRight.zone1.map((i) => i.id)).toEqual([
      "selection",
      "tab:geometry",
      "tab:placement",
    ]);
    expect(liveRight.zone1[0]?.dirtyCount).toBe(2);
    expect(liveRight.zone1[2]?.active).toBe(true);
    expect(liveRight.zone2.map((i) => i.id)).toEqual(["view", "export"]);

    const analyzeRight = buildRightRailZones({
      isAnalyze: true,
      sessionMode: "live-session",
      inspectorContext: "selection",
      rightAnalyzeToolActive: true,
      inspectorTabs: [{ id: "geometry", label: "Geometry" }],
      activeInspectorTab: "geometry",
      stagedDirtyCount: 2,
      analyzeRightToolPanels: [
        { id: "ks", label: "Dispersion & KS" },
        { id: "ifc", label: "IFC & Caustics" },
        { id: "mode", label: "2D/3D Mode" },
        { id: "export", label: "Export & Python" },
      ],
      activeAnalyzeRightToolId: "ifc",
      activeAnalysisSource: null,
      activeDatasetKinds: [],
    });

    // Selection remains pinned in Zone 1 with dirty badge preserved!
    expect(analyzeRight.zone1[0]?.id).toBe("selection");
    expect(analyzeRight.zone1[0]?.dirtyCount).toBe(2);
    // Zone 2 swaps to Mauve unified Analyze Inspector + active plugin RightToolPanels[].
    expect(analyzeRight.zone2.map((i) => i.id)).toEqual([
      "analyze-tool:__analyze-node-inspector__",
      "analyze-tool:ks",
      "analyze-tool:ifc",
      "analyze-tool:mode",
      "analyze-tool:export",
    ]);
    expect(analyzeRight.zone2.every((i) => i.tone === "mauve")).toBe(true);
    expect(analyzeRight.zone2[2]?.active).toBe(true);

    // When Analyze 2D or 3D is visible, Right Rail Zone 2 includes Analyze Inspector + shared 2D/3D Visualization tool
    const analyze2DRight = buildRightRailZones({
      isAnalyze: true,
      sessionMode: "standalone-folder",
      inspectorContext: "selection",
      rightAnalyzeToolActive: true,
      inspectorTabs: [],
      activeInspectorTab: null,
      stagedDirtyCount: 0,
      analyzeRightToolPanels: [{ id: "plot-options", label: "Plot Options" }],
      activeAnalyzeRightToolId: "__analyze-spatial-visualization__",
      activeAnalysisSource: null,
      activeDatasetKinds: [],
      spatialVisualMode: "2d",
    });
    expect(analyze2DRight.zone2[0]?.label).toBe("Analyze Inspector");
    expect(analyze2DRight.zone2[1]?.label).toBe("2D Visualization");
    expect(analyze2DRight.zone2[1]?.active).toBe(true);

    const analyze3DRight = buildRightRailZones({
      isAnalyze: true,
      sessionMode: "standalone-folder",
      inspectorContext: "selection",
      rightAnalyzeToolActive: true,
      inspectorTabs: [],
      activeInspectorTab: null,
      stagedDirtyCount: 0,
      analyzeRightToolPanels: [{ id: "plot-options", label: "Plot Options" }],
      activeAnalyzeRightToolId: "__analyze-spatial-visualization__",
      activeAnalysisSource: null,
      activeDatasetKinds: [],
      spatialVisualMode: "3d",
    });
    expect(analyze3DRight.zone2[0]?.label).toBe("Analyze Inspector");
    expect(analyze3DRight.zone2[1]?.label).toBe("3D Visualization");
    expect(analyze3DRight.zone2[1]?.active).toBe(true);
  });

  it("supports vertical toolbar roving focus wrap-around (ArrowDown/ArrowUp/Home/End)", () => {
    expect(computeNextVerticalToolbarIndex(0, 6, "ArrowDown")).toBe(1);
    expect(computeNextVerticalToolbarIndex(5, 6, "ArrowDown")).toBe(0);
    expect(computeNextVerticalToolbarIndex(0, 6, "ArrowUp")).toBe(5);
    expect(computeNextVerticalToolbarIndex(3, 6, "Home")).toBe(0);
    expect(computeNextVerticalToolbarIndex(1, 6, "End")).toBe(5);
    expect(computeNextVerticalToolbarIndex(2, 6, "ArrowLeft")).toBeNull();
  });
});

describe("Unified WorkspaceShell session mode & static shell/inspector contracts", () => {
  it("resolves all 4 workspaceSessionModes and Start-screen null cleanly", () => {
    expect(
      resolveWorkspaceSessionMode({
        sessionReady: true,
        projectReady: false,
        hasSavedRun: false,
        hasStandaloneSavedPlayback: false,
        activeAnalysisSource: null,
        emptySessionAnalyzeActive: false,
      }),
    ).toBe("live-session");

    expect(
      resolveWorkspaceSessionMode({
        sessionReady: false,
        projectReady: false,
        hasSavedRun: false,
        hasStandaloneSavedPlayback: false,
        activeAnalysisSource: null,
        emptySessionAnalyzeActive: true,
      }),
    ).toBe("empty-session");

    expect(
      resolveWorkspaceSessionMode({
        sessionReady: false,
        projectReady: true,
        hasSavedRun: false,
        hasStandaloneSavedPlayback: false,
        activeAnalysisSource: null,
        emptySessionAnalyzeActive: false,
      }),
    ).toBe("project-readonly");

    expect(
      resolveWorkspaceSessionMode({
        sessionReady: false,
        projectReady: false,
        hasSavedRun: false,
        hasStandaloneSavedPlayback: false,
        activeAnalysisSource: {
          kind: "folder-batch",
          id: "folder-batch:/tmp/sweep",
          rootPath: "/tmp/sweep",
          label: "sweep",
          memberPaths: [],
          discoveryRevision: 1,
        },
        emptySessionAnalyzeActive: false,
      }),
    ).toBe("standalone-folder");

    expect(
      resolveWorkspaceSessionMode({
        sessionReady: false,
        projectReady: false,
        hasSavedRun: false,
        hasStandaloneSavedPlayback: false,
        activeAnalysisSource: null,
        emptySessionAnalyzeActive: false,
      }),
    ).toBeNull();

    expect(workspaceSurfaceForViewportModule("analysis-plots")).toBe("analyze");
    expect(workspaceSurfaceForViewportModule("viewport-3d")).toBe("live");
  });

  it("enforces Wave 2 Task 8 shell, live-isolation, Inspector, and CSS MWG invariants", () => {
    const fieldMap = readSrc("modules/field-map/FieldMapModule.tsx");
    expect(fieldMap).toContain("useLayoutSelector");
    expect(fieldMap).toContain('isCenterModuleVisible(state, "field-map")');
    expect(readSrc("kernel/layout/layoutTypes.ts")).toContain(
      "layout.viewportCompanion?.moduleId === moduleId",
    );
    expect(fieldMap).toContain("<PlanarToolbar />");
    expect(fieldMap).not.toContain('layout.get().activeViewportMainModuleId === "field-map"');

    const viewport3d = readSrc("modules/viewport-3d/Viewport3DModule.tsx");
    expect(viewport3d).not.toContain("SavedResultsPlaybackViewport");
    expect(viewport3d).not.toContain("useSavedResultsPlaybackSelection");

    const shellClient = readSrc("kernel/layout/WorkspaceShellClient.tsx");
    expect(shellClient).not.toMatch(/function\s+SavedResultsWorkspaceShell\b/);
    expect(shellClient).not.toMatch(/function\s+ProjectWorkspaceShell\b/);
    expect(shellClient).not.toContain("<SavedResultsWorkspaceShell");
    expect(shellClient).not.toContain("<ProjectWorkspaceShell");
    const dockLayout = readSrc("kernel/layout/WorkspaceDockLayout.tsx");
    expect(dockLayout).not.toContain("Field preview is not available yet");

    const inspectorModule = readSrc("modules/inspector/InspectorModule.tsx");
    expect(inspectorModule).not.toContain("SavedResultsPlaybackInspector");
    expect(inspectorModule).toContain("AnalyzeRightToolOutlet");

    const inspectorContexts = readSrc("modules/inspector/InspectorContexts.tsx");
    expect(inspectorContexts).toContain("forceMount");
    expect(inspectorContexts).toContain('hidden={context !== "selection"}');
    expect(inspectorContexts).toContain('value="analyze-tool"');

    const routes = readSrc("modules/inspector/routes/studyResultsStartRoutes.tsx");
    expect(routes).toContain('"object.mode_visualization"');
    expect(routes).toContain('"object.mode_visualization.group"');
    expect(routes).toContain('"object.mode_visualization.field"');
    expect(routes).toContain('"object.mode_visualization.view"');

    const modeOverview = readSrc(
      "modules/inspector/panels/mode-visualization/ModeVisualizationOverviewPanel.tsx",
    );
    expect(modeOverview).toContain("<VisualizationTargetInspectorPanel");
    expect(modeOverview).toContain("activeResultFieldRef");

    const eigenModePanel = readSrc(
      "modules/inspector/panels/frequency-domain/EigenModeInspectorPanel.tsx",
    );
    expect(eigenModePanel).not.toContain("FrequencyDomainModeDisplayControls");

    const resonanceShared = readSrc(
      "modules/inspector/inspectors/results/resonance/resonanceShared.tsx",
    );
    expect(resonanceShared).not.toContain("ModeHarmonicPhaseControls");
    expect(resonanceShared).not.toContain("requestAnimationFrame");
    expect(resonanceShared).not.toContain("BranchDispersionAndGroupVelocityChart");

    const registry = readSrc("modules/registry.ts");
    expect(registry).not.toContain("resultsNavigatorManifest");
    expect(registry).not.toContain("OPTIONAL_ANALYZE_MANIFESTS");

    const viewportTabsCss = readSrc("design/styles/viewport-tabs.css");
    expect(viewportTabsCss).not.toContain('[data-state="active"]');
    expect(viewportTabsCss).not.toMatch(/#[\da-f]{3,8}\b|rgba?\(/i);
    expect(viewportTabsCss).toContain("container: workspace-topbar / inline-size");
    expect(viewportTabsCss).toContain('[aria-selected="true"]::after');
    expect(viewportTabsCss).toContain("flex-wrap: nowrap");
    expect(viewportTabsCss).toContain("style(--fm-workspace-surface: analyze)");

    const explorerCss = readSrc("design/styles/explorer.css");
    expect(explorerCss).not.toContain('[data-state="active"]');
    expect(explorerCss).not.toMatch(/#[\da-f]{3,8}\b|rgba?\(/i);
    expect(explorerCss).toContain(".fm-rail-sep");
    expect(explorerCss).toContain("position-area: inline-end");
    expect(explorerCss).toContain("position-area: inline-start");
    expect(explorerCss).toContain("scrollbar-gutter: stable");
    expect(explorerCss).toContain("overscroll-behavior: contain");
  });
});
