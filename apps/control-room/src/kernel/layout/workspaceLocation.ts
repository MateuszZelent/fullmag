import {
  DEFAULT_LAYOUT,
  type LayoutState,
  type BottomPanelTabId,
  type RibbonTabId,
} from "./layoutTypes";
import {
  DEFAULT_EXPLORER, DEFAULT_INSPECTOR, type ExplorerLocation, type InspectorLocation, type WorkspacePanels,
} from "./workspaceNavigation";

const SURFACES = {
  "3dview": "viewport-3d",
  "2dview": "field-map",
  "live-charts": "live-charts",
  script: "script-editor",
  analyze: "analysis-plots",
} as const;
const CONTEXTS: readonly RibbonTabId[] = [
  "home", "view", "definitions", "geometry", "materials", "physics", "mesh", "study", "results", "automation",
];
const DOCK: readonly BottomPanelTabId[] = [
  "diagnostics", "engine", "logs", "operations", "problems", "quick-chart", "telemetry",
];
const PANELS = ["left", "right", "bottom"] as const;
const OWNED = [
  "context", "left", "right", "tree", "rev", "run", "selected", "tab", "section", "closed", "dock",
  "split", "placement", "focus", "reversed", "hide", "collapsed", "drawer", "plugin",
  "analysisInstance", "analysisSource", "analysisModel", "analysisView", "analysisRev", "tool",
  "surface", "analysisSplit", "chart", "pane", "chartTab", "chartSection", "chartClosed", "ribbonBaseFor",
];

export interface WorkspaceLocation {
  readonly ribbonBaseFor: string | null;
  readonly panels: WorkspacePanels;
  readonly layout: LayoutState;
  readonly nodeId: string | null;
  readonly selected: readonly string[];
  readonly inspector: InspectorLocation;
  readonly explorer: ExplorerLocation;
  readonly collapsed: boolean;
}

export function clearWorkspaceParams(params: URLSearchParams) {
  for (const key of OWNED) params.delete(key);
}

function surfaceName(moduleId: string) {
  return Object.entries(SURFACES).find(([, id]) => id === moduleId)?.[0];
}

function moduleFor(name: string | null | undefined) {
  return name && Object.hasOwn(SURFACES, name) ? SURFACES[name as keyof typeof SURFACES] : null;
}

// Addresses only contain identifiers. Never copy a path, source text or draft into history.
function identifier(value: string | null | undefined): value is string {
  return Boolean(value && value.length <= 1024 && value !== "." && value !== ".." &&
    !/[\\/?#]|[\p{Cc}]/u.test(value));
}

function component(part: string): string | null {
  try {
    const value = decodeURIComponent(part);
    return identifier(value) ? value : null;
  } catch {
    return null;
  }
}

function nodeFromSegments(parts: string[]) {
  const values = parts.map(component);
  if (!values.length || values.includes(null)) return null;
  const [type, ...path] = values;
  if (type === "nodes" && path.length === 1) return path[0];
  if (path.some((part) => part?.includes(":"))) return null;
  if (type === "objects" && path.length) return ["model:object", ...path].join(":");
  if (type === "airbox") return ["model:airbox", ...path].join(":");
  return null;
}

function nodePath(id: string | null) {
  if (id?.startsWith("results:run:")) id = id.replace(/:exports:artifact(?:%3A|:).*/i, ":exports");
  if (!identifier(id)) return "";
  const parts = id.split(":");
  const segments = parts.slice(2);
  if (parts[0] === "model" && segments.every(identifier)) {
    const suffix = segments.map((part) => "/" + encodeURIComponent(part)).join("");
    if (parts[1] === "object" && segments.length) return "/objects" + suffix;
    if (parts[1] === "airbox") return "/airbox" + suffix;
  }
  return "/nodes/" + encodeURIComponent(id);
}

export function readWorkspaceLocation(pathname: string, search: string): WorkspaceLocation {
  const params = new URLSearchParams(search);
  const [, , surface, ...parts] = pathname.split("/").filter(Boolean);
  const primary = moduleFor(surface);
  const secondary = moduleFor(params.get("split"));
  const split = primary && primary !== "analysis-plots" && secondary && secondary !== primary &&
    secondary !== "analysis-plots" ? secondary : null;
  const id = (key: string) => {
    const value = params.get(key);
    return identifier(value) ? value : null;
  };
  const ids = (key: string) => [...new Set(params.getAll(key).filter(identifier))];
  const hidden = ids("hide");
  const open = ids("section");
  const chartOpen = ids("chartSection");
  const nodeId = primary ? nodeFromSegments(parts) : null;
  return {
    nodeId,
    selected: nodeId ? ids("selected") : [],
    ribbonBaseFor: id("ribbonBaseFor"),
    collapsed: params.get("collapsed") === "1",
    panels: primary === "analysis-plots" || primary === "live-charts" ? {
      drawer: id("drawer"), plugin: primary === "analysis-plots" ? id("plugin") : null, tool: id("tool"),
      ...(primary === "analysis-plots" ? {
        analysisInstance: id("analysisInstance"),
        analysisSource: id("analysisSource"),
        analysisModel: id("analysisModel"),
        analysisView: id("analysisView"),
        analysisRev: id("analysisRev"),
        surface: id("surface"), analysisSplit: id("analysisSplit"),
      } : {
        chart: id("chart"), pane: id("pane"),
        chartInspector: {
          ...DEFAULT_INSPECTOR, tab: id("chartTab"), sections: chartOpen,
          closed: ids("chartClosed").filter((key) => !chartOpen.includes(key)),
        },
      }),
    } : {},
    layout: {
      ...DEFAULT_LAYOUT,
      activeViewportMainModuleId: primary ?? DEFAULT_LAYOUT.activeViewportMainModuleId,
      activeModuleTab: CONTEXTS.find((tab) => tab === id("context")) ?? DEFAULT_LAYOUT.activeModuleTab,
      activeBottomPanelTab: DOCK.find((tab) => tab === id("dock")) ?? DEFAULT_LAYOUT.activeBottomPanelTab,
      panelVisible: { left: !hidden.includes("left"), right: !hidden.includes("right"), bottom: !hidden.includes("bottom") },
      viewportCompanion: split ? {
        moduleId: split, placement: id("placement") === "below" ? "below" : "beside",
        reversed: id("reversed") === "1",
      } : null,
      focusedCenterPane: split && id("focus") === "companion" ? "companion" : "primary",
    },
    explorer: {
      left: id("left") ?? DEFAULT_EXPLORER.left, tree: id("tree") ?? DEFAULT_EXPLORER.tree,
      revision: nodeId ? id("rev") : null, run: nodeId || id("left") === "results" ? id("run") : null,
    },
    inspector: {
      right: id("right") ?? DEFAULT_INSPECTOR.right,
      tab: id("tab"), sections: open, closed: ids("closed").filter((key) => !open.includes(key)),
    },
  };
}

export function workspaceHref(base: string, location: WorkspaceLocation): string {
  const { layout, nodeId, selected, inspector, explorer, collapsed } = location;
  const [path, search] = base.split("?");
  const params = new URLSearchParams(search);
  clearWorkspaceParams(params);
  const write = (key: string, value: string | null | undefined, initial?: string) => {
    if (identifier(value) && value !== initial) params.append(key, value);
  };
  write("context", layout.activeModuleTab, DEFAULT_LAYOUT.activeModuleTab);
  write("ribbonBaseFor", location.ribbonBaseFor);
  write("left", explorer.left, DEFAULT_EXPLORER.left);
  const suffix = nodePath(nodeId);
  if (suffix || explorer.left === "results") write("run", explorer.run);
  if (suffix) {
    write("tree", explorer.tree, DEFAULT_EXPLORER.tree);
    write("rev", explorer.revision);
    if (selected.length > 1) for (const object of selected) write("selected", object);
  }
  write("right", inspector.right, DEFAULT_INSPECTOR.right);
  const analyze = layout.activeViewportMainModuleId === "analysis-plots";
  if (analyze || layout.activeViewportMainModuleId === "live-charts") {
    write("drawer", location.panels.drawer);
    if (analyze) {
      write("plugin", location.panels.plugin);
      write("analysisInstance", location.panels.analysisInstance);
      write("analysisSource", location.panels.analysisSource);
      write("analysisModel", location.panels.analysisModel);
      write("analysisView", location.panels.analysisView);
      write("analysisRev", location.panels.analysisRev);
      write("surface", location.panels.surface, "charts");
      write("analysisSplit", location.panels.analysisSplit, "solo");
    } else {
      write("chart", location.panels.chart, "overview");
      write("pane", location.panels.pane, "mag");
      const chart = location.panels.chartInspector;
      if (chart && inspector.right === "live-chart-tool" && location.panels.tool === "inspector") {
        write("chartTab", chart.tab);
        for (const key of chart.sections) write("chartSection", key);
        for (const key of chart.closed) write("chartClosed", key);
      }
    }
    if (inspector.right === (analyze ? "analyze-tool" : "live-chart-tool")) write("tool", location.panels.tool);
  }
  write("tab", inspector.tab);
  for (const key of inspector.sections) write("section", key);
  for (const key of inspector.closed) write("closed", key);
  write("dock", layout.activeBottomPanelTab, DEFAULT_LAYOUT.activeBottomPanelTab);
  for (const panel of PANELS) if (!layout.panelVisible[panel]) write("hide", panel);
  if (collapsed) write("collapsed", "1");
  const companion = layout.viewportCompanion;
  if (companion) {
    write("split", surfaceName(companion.moduleId));
    write("placement", companion.placement, "beside");
    write("focus", layout.focusedCenterPane, "primary");
    if (companion.reversed) write("reversed", "1");
  }
  const query = params.toString();
  return path + "/" + (surfaceName(layout.activeViewportMainModuleId) ?? "3dview") + suffix + (query ? "?" + query : "");
}

/** Continuous changes and section toggles refine the current entry. */
export function workspaceHistoryKey(view?: WorkspaceLocation) {
  if (!view) return "";
  return JSON.stringify([
    view.layout.activeViewportMainModuleId, view.layout.viewportCompanion?.moduleId, view.layout.activeModuleTab,
    view.ribbonBaseFor,
    view.nodeId, view.selected.length > 1 ? view.selected : [], view.explorer.left, view.explorer.run ?? null,
    view.panels.drawer, view.panels.plugin, view.panels.analysisInstance ?? null,
    view.panels.analysisSource ?? null, view.panels.analysisModel ?? null,
    view.panels.analysisView ?? null, view.panels.analysisRev ?? null,
    view.panels.surface ?? "charts", view.panels.analysisSplit ?? "solo",
    view.panels.chart ?? "overview", view.panels.pane ?? "mag",
    view.inspector.right === "live-chart-tool" && view.panels.tool === "inspector" ? view.panels.chartInspector?.tab : null,
    view.inspector.right.endsWith("-tool") ? view.panels.tool : null,
    view.inspector.right, view.inspector.tab, view.layout.activeBottomPanelTab,
  ]);
}
