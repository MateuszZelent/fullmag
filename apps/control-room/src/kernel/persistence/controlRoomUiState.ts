import type { JsonObject, JsonValue } from "../api/apiTypes";
import type { CommandContext } from "../commands/commandTypes";
import { homeView } from "../layout/homeView";
import { isAnalyzeViewportModule } from "../layout/LayoutController";
import {
  DEFAULT_LAYOUT,
  VIEWPORT_MAIN_MODULE_IDS,
  type BottomPanelTabId,
  type LayoutState,
  type PanelPosition,
  type RibbonTabId,
  type ViewportCompanion,
  type ViewportCompanionPlacement,
} from "../layout/layoutTypes";
import {
  restoreWorkspaceLayout,
  serializeWorkspaceLayout,
  WORKSPACE_LAYOUT_RESTORED_EVENT,
  WORKSPACE_LAYOUT_STORAGE_KEY,
} from "../layout/layoutModel";
import type { SlotId } from "../types";
import type { ModuleId } from "../types";

const CONTROL_ROOM_UI_STATE_VERSION = 1;

const RIBBON_TABS: readonly RibbonTabId[] = [
  "home",
  "view",
  "definitions",
  "geometry",
  "materials",
  "physics",
  "mesh",
  "study",
  "results",
  "automation",
];

const SLOT_IDS: readonly SlotId[] = [
  "app-menu",
  "ribbon",
  "panel-left",
  "viewport-main",
  "viewport-aux",
  "panel-right",
  "panel-bottom",
  "status-bar",
  "overlay",
];

const PANEL_POSITIONS: readonly PanelPosition[] = ["left", "right", "bottom"];

const BOTTOM_PANEL_TABS: readonly BottomPanelTabId[] = [
  "diagnostics",
  "engine",
  "logs",
  "operations",
  "problems",
  "quick-chart",
  "telemetry",
];

const VIEWPORT_COMPANION_PLACEMENTS: readonly ViewportCompanionPlacement[] = [
  "beside",
  "below",
];

export function exportControlRoomUiState(
  context: Pick<CommandContext, "layout">,
): JsonObject {
  return {
    ...(homeView.isOpen() && homeView.getSection() === "analyze" ? { analyze_home: true } : {}),
    kernel_layout: context.layout
      ? layoutStateToJson(context.layout.get())
      : null,
    version: CONTROL_ROOM_UI_STATE_VERSION,
    workspace_layout: readWorkspaceLayoutSnapshot(),
  };
}

export function applyControlRoomUiState(
  context: Pick<CommandContext, "layout">,
  uiState: unknown,
  sessionId?: string,
): void {
  const state = asRecord(uiState);
  if (!state) return;

  const layoutState = readLayoutState(
    asRecord(state.kernel_layout) ?? asRecord(state.layout),
  );
  if (layoutState && context.layout) {
    context.layout.replace(layoutState);
  }

  if (state.analyze_home === true && sessionId) homeView.restoreAnalysis(sessionId);
  const workspaceLayout = asRecord(state.workspace_layout);
  if (workspaceLayout) {
    writeWorkspaceLayoutSnapshot(workspaceLayout);
  }
}

export function layoutStateToJson(state: LayoutState): JsonObject {
  const companion = sanitizeViewportCompanion(
    state.viewportCompanion ?? null,
    state.activeViewportMainModuleId,
  );
  const serialized: JsonObject = {
    activeBottomPanelTab: state.activeBottomPanelTab,
    activeModuleTab: state.activeModuleTab,
    activeViewportMainModuleId: state.activeViewportMainModuleId,
    focusedSlot: state.focusedSlot,
    panelVisible: {
      bottom: state.panelVisible.bottom,
      left: state.panelVisible.left,
      right: state.panelVisible.right,
    },
  };
  if (companion) {
    serialized.viewportCompanion = companion.reversed
      ? {
          moduleId: companion.moduleId,
          placement: companion.placement,
          reversed: true,
        }
      : {
          moduleId: companion.moduleId,
          placement: companion.placement,
        };
  }
  return serialized;
}

export function readLayoutState(record: JsonObject | null): LayoutState | null {
  if (!record) return null;

  const activeModuleTab = readRibbonTab(record.activeModuleTab);
  const activeBottomPanelTab = readBottomPanelTab(record.activeBottomPanelTab);
  const activeViewportMainModuleId =
    readModuleId(record.activeViewportMainModuleId) ??
    DEFAULT_LAYOUT.activeViewportMainModuleId;
  const panelVisible = readPanelVisible(asRecord(record.panelVisible));
  const focusedSlot = readFocusedSlot(record.focusedSlot);
  if (!activeModuleTab || !panelVisible) return null;

  const viewportCompanion = readViewportCompanion(
    record.viewportCompanion,
    activeViewportMainModuleId,
  );

  return {
    activeBottomPanelTab,
    activeModuleTab,
    activeViewportMainModuleId,
    focusedSlot,
    panelVisible,
    viewportCompanion,
  };
}

function readBottomPanelTab(
  value: JsonValue | undefined,
): BottomPanelTabId {
  if (value === "mesh") return "operations";
  return typeof value === "string" &&
    BOTTOM_PANEL_TABS.includes(value as BottomPanelTabId)
    ? (value as BottomPanelTabId)
    : DEFAULT_LAYOUT.activeBottomPanelTab;
}

function readPanelVisible(
  record: JsonObject | null,
): LayoutState["panelVisible"] | null {
  if (!record) return null;

  const panelVisible = { ...DEFAULT_LAYOUT.panelVisible };
  for (const panel of PANEL_POSITIONS) {
    const value = record[panel];
    if (typeof value !== "boolean") return null;
    panelVisible[panel] = value;
  }
  return panelVisible;
}

function readRibbonTab(value: JsonValue | undefined): RibbonTabId | null {
  return typeof value === "string" && RIBBON_TABS.includes(value as RibbonTabId)
    ? (value as RibbonTabId)
    : null;
}

function readFocusedSlot(value: JsonValue | undefined): SlotId | null {
  if (value === null || value === undefined) return null;
  return typeof value === "string" && SLOT_IDS.includes(value as SlotId)
    ? (value as SlotId)
    : null;
}

function readModuleId(value: JsonValue | undefined): ModuleId | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function readViewportCompanion(
  value: JsonValue | undefined,
  activeViewportMainModuleId: ModuleId,
): ViewportCompanion | null {
  const record = asRecord(value);
  if (!record) return null;

  const moduleId = readModuleId(record.moduleId);
  if (!moduleId) return null;
  if (
    typeof record.placement !== "string" ||
    !VIEWPORT_COMPANION_PLACEMENTS.includes(
      record.placement as ViewportCompanionPlacement,
    )
  ) {
    return null;
  }
  if (record.reversed !== undefined && typeof record.reversed !== "boolean") {
    return null;
  }

  return sanitizeViewportCompanion(
    {
      moduleId,
      placement: record.placement as ViewportCompanionPlacement,
      reversed: record.reversed,
    },
    activeViewportMainModuleId,
  );
}

function sanitizeViewportCompanion(
  companion: ViewportCompanion | null,
  activeViewportMainModuleId: ModuleId,
): ViewportCompanion | null {
  if (!companion) return null;
  const moduleId = companion.moduleId.trim();
  const activeId = activeViewportMainModuleId.trim();
  if (
    moduleId.length === 0 ||
    moduleId === activeId ||
    isAnalyzeViewportModule(activeId) ||
    isAnalyzeViewportModule(moduleId) ||
    !isKnownViewportMainModuleId(moduleId) ||
    !VIEWPORT_COMPANION_PLACEMENTS.includes(companion.placement)
  ) {
    return null;
  }
  return companion.reversed
    ? { moduleId, placement: companion.placement, reversed: true }
    : { moduleId, placement: companion.placement };
}

function isKnownViewportMainModuleId(moduleId: ModuleId): boolean {
  return (VIEWPORT_MAIN_MODULE_IDS as readonly string[]).includes(moduleId);
}

function readWorkspaceLayoutSnapshot(): JsonObject | null {
  if (typeof window === "undefined") return null;

  try {
    const layout = restoreWorkspaceLayout(
      window.localStorage.getItem(WORKSPACE_LAYOUT_STORAGE_KEY),
    );
    return parseJsonObject(serializeWorkspaceLayout(layout));
  } catch {
    return null;
  }
}

function writeWorkspaceLayoutSnapshot(snapshot: JsonObject): void {
  if (typeof window === "undefined") return;

  try {
    window.localStorage.setItem(
      WORKSPACE_LAYOUT_STORAGE_KEY,
      JSON.stringify(snapshot),
    );
    window.dispatchEvent(new Event(WORKSPACE_LAYOUT_RESTORED_EVENT));
  } catch {
    return;
  }
}

function parseJsonObject(value: string): JsonObject | null {
  try {
    return asRecord(JSON.parse(value));
  } catch {
    return null;
  }
}

function asRecord(value: unknown): JsonObject | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonObject)
    : null;
}
