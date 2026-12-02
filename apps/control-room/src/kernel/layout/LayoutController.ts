import type { AnalysisSource } from "../analysis/analysisContextTypes";
import type { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import type { ModuleId, SlotId } from "../types";

import {
  DEFAULT_LAYOUT,
  type BottomPanelTabId,
  type LayoutState,
  type PanelPosition,
  type RibbonTabId,
  type ViewportCompanion,
  type WorkspaceLayoutPresetId,
} from "./layoutTypes";

/** Canonical viewport module ID for Analyze Studio (preserves ADR 0016/0022). */
export const ANALYZE_VIEWPORT_MODULE_ID = "analysis-plots";

/** Canonical command ID for atomic Analyze source opening (matches kernel/analysis/openAnalyzeForSource). */
export const LAYOUT_OPEN_ANALYZE_COMMAND_ID = "analyze.openForSource";

export type LayoutCommandExecutor = (
  commandId: string,
  input?: unknown,
) => unknown;

type LayoutListener = (state: LayoutState) => void;

/**
 * Kernel-owned layout state.
 * Controls active ribbon tab, panel visibility, live-only viewport split companion,
 * and slot focus. All mutations emit events on the bus and notify direct subscribers.
 */
export class LayoutController {
  private state: LayoutState = {
    ...DEFAULT_LAYOUT,
    panelVisible: { ...DEFAULT_LAYOUT.panelVisible },
    viewportCompanion: null,
    suspendedViewportCompanion: null,
  };
  private lastLivePrimaryBeforeAnalyze: ModuleId | null = null;
  private commandExecutor: LayoutCommandExecutor | null = null;
  private readonly listeners = new Set<LayoutListener>();

  constructor(
    private readonly bus: EventBus<KernelEventMap>,
    options?: { readonly executeCommand?: LayoutCommandExecutor },
  ) {
    this.commandExecutor = options?.executeCommand ?? null;
  }

  /** Attaches a command dispatcher so `openSavedResults()` invokes `analyze.openForSource`. */
  setCommandExecutor(executor: LayoutCommandExecutor | null): void {
    this.commandExecutor = executor;
  }

  get(): LayoutState {
    return this.state;
  }

  replace(nextState: LayoutState): void {
    const nextActiveViewport = nextState.activeViewportMainModuleId;
    const enteringAnalyze = isAnalyzeViewportModule(nextActiveViewport);
    const nextCompanion = validCompanion(
      nextState.viewportCompanion ?? null,
      nextActiveViewport,
    );
    const nextSuspended = enteringAnalyze
      ? (nextState.suspendedViewportCompanion ??
          this.state.suspendedViewportCompanion ??
          (nextState.viewportCompanion &&
          !isAnalyzeViewportModule(nextState.viewportCompanion.moduleId)
            ? nextState.viewportCompanion
            : null) ??
          null)
      : (nextState.suspendedViewportCompanion ?? null);

    const next: LayoutState = {
      activeBottomPanelTab:
        nextState.activeBottomPanelTab ?? DEFAULT_LAYOUT.activeBottomPanelTab,
      activeModuleTab: nextState.activeModuleTab,
      resultsSource: nextState.resultsSource ?? "current",
      activeViewportMainModuleId: nextActiveViewport,
      lastSpatialViewportMainModuleId:
        spatialViewportModule(nextActiveViewport) ??
        nextState.lastSpatialViewportMainModuleId ??
        this.state.lastSpatialViewportMainModuleId ??
        "viewport-3d",
      focusedSlot: nextState.focusedSlot,
      panelVisible: { ...nextState.panelVisible },
      viewportCompanion: nextCompanion,
      suspendedViewportCompanion: nextSuspended,
    };
    const layoutChanged =
      this.state.activeBottomPanelTab !== next.activeBottomPanelTab ||
      this.state.activeModuleTab !== next.activeModuleTab ||
      this.state.resultsSource !== next.resultsSource ||
      this.state.activeViewportMainModuleId !== next.activeViewportMainModuleId ||
      this.state.lastSpatialViewportMainModuleId !==
        next.lastSpatialViewportMainModuleId ||
      !sameCompanion(
        this.state.viewportCompanion ?? null,
        next.viewportCompanion ?? null,
      ) ||
      !sameCompanion(
        this.state.suspendedViewportCompanion ?? null,
        next.suspendedViewportCompanion ?? null,
      ) ||
      this.state.panelVisible.left !== next.panelVisible.left ||
      this.state.panelVisible.right !== next.panelVisible.right ||
      this.state.panelVisible.bottom !== next.panelVisible.bottom;
    const focusChanged = this.state.focusedSlot !== next.focusedSlot;
    if (!layoutChanged && !focusChanged) return;

    if (enteringAnalyze && !isAnalyzeViewportModule(this.state.activeViewportMainModuleId)) {
      this.lastLivePrimaryBeforeAnalyze = this.state.activeViewportMainModuleId;
    } else if (!enteringAnalyze) {
      this.lastLivePrimaryBeforeAnalyze = null;
    }

    this.state = next;
    if (layoutChanged) this.notify("workspace:layout-changed");
    if (focusChanged) this.notify("workspace:focus-changed");
  }

  setActiveTab(tabId: RibbonTabId): void {
    if (this.state.activeModuleTab === tabId) return;
    this.state = { ...this.state, activeModuleTab: tabId };
    this.notify("workspace:layout-changed");
  }

  setResultsSource(source: "current" | "saved"): void {
    if ((this.state.resultsSource ?? "current") === source) return;
    this.state = { ...this.state, resultsSource: source };
    this.notify("workspace:layout-changed");
  }

  /**
   * Opens Saved Runs & Folders in Analyze Studio (`analysis.runs`) by dispatching
   * `analyze.openForSource` when a command executor is attached, and ensures the
   * layout switches cleanly to `"analysis-plots"` with the left panel visible.
   */
  openSavedResults(options?: { readonly source?: AnalysisSource }): void {
    const source: AnalysisSource = options?.source ?? {
      kind: "saved-run",
      id: "saved-run:browse",
      runId: "browse",
      label: "Saved Runs & Folders",
    };

    if (this.commandExecutor) {
      void this.commandExecutor(LAYOUT_OPEN_ANALYZE_COMMAND_ID, {
        source,
        moduleId: "analysis.runs",
      });
    }

    this.replace({
      ...this.state,
      activeModuleTab: "results",
      resultsSource: "saved",
      activeViewportMainModuleId: ANALYZE_VIEWPORT_MODULE_ID,
      focusedSlot: "panel-left",
      panelVisible: this.state.panelVisible.left
        ? this.state.panelVisible
        : { ...this.state.panelVisible, left: true },
    });
  }

  applyPreset(presetId: WorkspaceLayoutPresetId): void {
    switch (presetId) {
      case "workspace.results.frequency-domain":
        this.replace({
          ...this.state,
          activeModuleTab: "results",
          resultsSource: "current",
          activeViewportMainModuleId: ANALYZE_VIEWPORT_MODULE_ID,
          focusedSlot: "panel-left",
          panelVisible: { left: true, right: true, bottom: true },
        });
        return;
    }
  }

  setBottomPanelTab(tabId: BottomPanelTabId): void {
    if (this.state.activeBottomPanelTab === tabId) return;
    this.state = { ...this.state, activeBottomPanelTab: tabId };
    this.notify("workspace:layout-changed");
  }

  openBottomPanel(tabId: BottomPanelTabId): void {
    const layoutChanged =
      !this.state.panelVisible.bottom ||
      this.state.activeBottomPanelTab !== tabId;
    const focusChanged = this.state.focusedSlot !== "panel-bottom";
    if (!layoutChanged && !focusChanged) return;

    this.state = {
      ...this.state,
      activeBottomPanelTab: tabId,
      focusedSlot: "panel-bottom",
      panelVisible: this.state.panelVisible.bottom
        ? this.state.panelVisible
        : { ...this.state.panelVisible, bottom: true },
    };
    if (layoutChanged) this.notify("workspace:layout-changed");
    if (focusChanged) this.notify("workspace:focus-changed");
  }

  setActiveViewportMainModule(moduleId: ModuleId): void {
    if (this.state.activeViewportMainModuleId === moduleId) return;
    const previousModuleId = this.state.activeViewportMainModuleId;
    const currentCompanion = this.state.viewportCompanion ?? null;

    let nextCompanion: ViewportCompanion | null;
    let nextSuspended: ViewportCompanion | null =
      this.state.suspendedViewportCompanion ?? null;

    if (isAnalyzeViewportModule(moduleId)) {
      // Call A: AnalyzeStudioHost exclusively owns [Solo | + 2D | + 3D | A vs B].
      // Suspend any active Live companion cleanly so zero dual-split exists.
      if (!isAnalyzeViewportModule(previousModuleId)) {
        this.lastLivePrimaryBeforeAnalyze = previousModuleId;
      }
      nextSuspended =
        currentCompanion && !isAnalyzeViewportModule(currentCompanion.moduleId)
          ? currentCompanion
          : nextSuspended;
      nextCompanion = null;
    } else if (isAnalyzeViewportModule(previousModuleId)) {
      // Returning from Analyze to a Live tab restores any suspended Live companion,
      // swapping primary <-> companion if the user clicked the suspended companion tab.
      const restored = this.state.suspendedViewportCompanion ?? null;
      const previousLivePrimary =
        this.lastLivePrimaryBeforeAnalyze ??
        this.state.lastSpatialViewportMainModuleId ??
        undefined;
      nextCompanion = validCompanion(restored, moduleId, previousLivePrimary);
      nextSuspended = null;
      this.lastLivePrimaryBeforeAnalyze = null;
    } else {
      // Switching between Live tabs: selecting the active companion swaps primary <-> companion!
      nextCompanion = validCompanion(currentCompanion, moduleId, previousModuleId);
      nextSuspended = null;
    }

    this.state = {
      ...this.state,
      activeViewportMainModuleId: moduleId,
      lastSpatialViewportMainModuleId:
        spatialViewportModule(moduleId) ??
        this.state.lastSpatialViewportMainModuleId ??
        "viewport-3d",
      viewportCompanion: nextCompanion,
      suspendedViewportCompanion: nextSuspended,
    };
    this.notify("workspace:layout-changed");
  }

  /** Shows `companion` in a Live-only split with the active center surface, or closes the split. */
  setViewportCompanion(companion: ViewportCompanion | null): void {
    const next = validCompanion(companion, this.state.activeViewportMainModuleId);
    const nextSuspended =
      companion === null ? null : (this.state.suspendedViewportCompanion ?? null);
    if (
      sameCompanion(this.state.viewportCompanion ?? null, next) &&
      sameCompanion(this.state.suspendedViewportCompanion ?? null, nextSuspended)
    ) {
      return;
    }
    this.state = {
      ...this.state,
      viewportCompanion: next,
      suspendedViewportCompanion: nextSuspended,
    };
    this.notify("workspace:layout-changed");
  }

  togglePanel(panel: PanelPosition): void {
    const panelVisible = {
      ...this.state.panelVisible,
      [panel]: !this.state.panelVisible[panel],
    };
    this.state = { ...this.state, panelVisible };
    this.notify("workspace:layout-changed");
  }

  setPanelVisible(panel: PanelPosition, visible: boolean): void {
    if (this.state.panelVisible[panel] === visible) return;
    const panelVisible = { ...this.state.panelVisible, [panel]: visible };
    this.state = { ...this.state, panelVisible };
    this.notify("workspace:layout-changed");
  }

  setFocusedSlot(slotId: SlotId | null): void {
    if (this.state.focusedSlot === slotId) return;
    this.state = { ...this.state, focusedSlot: slotId };
    this.notify("workspace:focus-changed");
  }

  subscribe(listener: LayoutListener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private notify(event: "workspace:layout-changed" | "workspace:focus-changed"): void {
    this.bus.emit(event, { state: this.state });

    for (const listener of this.listeners) {
      listener(this.state);
    }
  }
}

export function isAnalyzeViewportModule(moduleId: ModuleId): boolean {
  return moduleId === ANALYZE_VIEWPORT_MODULE_ID;
}

/**
 * Resolves a valid Live-only companion surface:
 * - Never pairs `"analysis-plots"` as primary or companion (Call A: Analyze owns its own split).
 * - Never shows the same module twice.
 * - When selecting the currently active companion on Live tabs, swaps `primary <-> companion`
 *   instead of silently dropping the split!
 */
export function validCompanion(
  companion: ViewportCompanion | null,
  activeModuleId: ModuleId,
  previousActiveModuleId?: ModuleId,
): ViewportCompanion | null {
  if (!companion) return null;
  if (
    isAnalyzeViewportModule(activeModuleId) ||
    isAnalyzeViewportModule(companion.moduleId)
  ) {
    return null;
  }
  if (companion.moduleId === activeModuleId) {
    if (
      previousActiveModuleId &&
      previousActiveModuleId !== activeModuleId &&
      !isAnalyzeViewportModule(previousActiveModuleId)
    ) {
      return {
        moduleId: previousActiveModuleId,
        placement: companion.placement,
      };
    }
    return null;
  }
  return companion;
}

function sameCompanion(
  left: ViewportCompanion | null,
  right: ViewportCompanion | null,
): boolean {
  return left?.moduleId === right?.moduleId && left?.placement === right?.placement;
}

function spatialViewportModule(
  moduleId: ModuleId,
): "field-map" | "viewport-3d" | null {
  if (moduleId === "field-map" || moduleId === "viewport-3d") return moduleId;
  return null;
}
