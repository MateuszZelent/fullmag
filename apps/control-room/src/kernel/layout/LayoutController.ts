import type { AnalysisSource } from "../analysis/analysisContextTypes";
import type { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import type { ModuleId, SlotId } from "../types";

import { setBottomDockExpanded } from "./bottomDockPreference";
import {
  DEFAULT_LAYOUT,
  type BottomPanelTabId,
  type CenterPaneFocus,
  type LayoutState,
  type PanelPosition,
  type RibbonTabId,
  type ViewportCompanion,
  type ViewportCompanionPlacement,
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
    const nextFocusedCenterPane = normalizeFocusedCenterPane(
      nextState.focusedCenterPane,
      nextCompanion,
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
      focusedCenterPane: nextFocusedCenterPane,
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
    const focusChanged =
      this.state.focusedSlot !== next.focusedSlot ||
      (this.state.focusedCenterPane ?? "primary") !== nextFocusedCenterPane;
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
    this.selectBottomPanelTab(tabId, false);
  }

  openBottomPanel(tabId: BottomPanelTabId): void {
    this.selectBottomPanelTab(tabId, true);
  }

  private selectBottomPanelTab(tabId: BottomPanelTabId, revealAndFocus: boolean): void {
    const reveal = revealAndFocus && !this.state.panelVisible.bottom;
    const layoutChanged = reveal || this.state.activeBottomPanelTab !== tabId;
    const focusChanged = revealAndFocus && this.state.focusedSlot !== "panel-bottom";
    if (layoutChanged || focusChanged) {
      this.state = {
        ...this.state,
        activeBottomPanelTab: tabId,
        focusedSlot: revealAndFocus ? "panel-bottom" : this.state.focusedSlot,
        panelVisible: reveal ? { ...this.state.panelVisible, bottom: true } : this.state.panelVisible,
      };
    }
    // Both stores must agree before either publishes the requested tab.
    // Route restoration uses replace() and retains its explicit collapsed flag.
    setBottomDockExpanded(true);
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

    const nextFocusedCenterPane = normalizeFocusedCenterPane(
      this.state.focusedCenterPane,
      nextCompanion,
    );

    this.state = {
      ...this.state,
      activeViewportMainModuleId: moduleId,
      lastSpatialViewportMainModuleId:
        spatialViewportModule(moduleId) ??
        this.state.lastSpatialViewportMainModuleId ??
        "viewport-3d",
      viewportCompanion: nextCompanion,
      focusedCenterPane: nextFocusedCenterPane,
      suspendedViewportCompanion: nextSuspended,
    };
    this.notify("workspace:layout-changed");
  }

  /** Shows `companion` in a Live-only split with the active center surface, or closes the split. */
  setViewportCompanion(companion: ViewportCompanion | null): void {
    const next = validCompanion(companion, this.state.activeViewportMainModuleId);
    const nextFocusedCenterPane = normalizeFocusedCenterPane(
      this.state.focusedCenterPane,
      next,
    );
    const nextSuspended =
      companion === null ? null : (this.state.suspendedViewportCompanion ?? null);
    if (
      sameCompanion(this.state.viewportCompanion ?? null, next) &&
      sameCompanion(this.state.suspendedViewportCompanion ?? null, nextSuspended) &&
      (this.state.focusedCenterPane ?? "primary") === nextFocusedCenterPane
    ) {
      return;
    }
    this.state = {
      ...this.state,
      viewportCompanion: next,
      focusedCenterPane: nextFocusedCenterPane,
      suspendedViewportCompanion: nextSuspended,
    };
    this.notify("workspace:layout-changed");
  }

  /**
   * Opens or re-orients a Live-only center split view with a distinct partner surface.
   * Never duplicates `activeViewportMainModuleId` and never pairs `"analysis-plots"` (Call A).
   */
  openCenterSplit(
    placement: ViewportCompanionPlacement,
    companionModuleId?: ModuleId,
    availableModuleIds?: readonly ModuleId[],
  ): void {
    const active = this.state.activeViewportMainModuleId;
    if (isAnalyzeViewportModule(active)) return;
    const current = this.state.viewportCompanion ?? null;

    let targetModuleId: ModuleId | null = null;
    if (companionModuleId !== undefined) {
      const trimmed = companionModuleId.trim();
      if (
        trimmed.length === 0 ||
        trimmed === active ||
        isAnalyzeViewportModule(trimmed)
      ) {
        return;
      }
      if (availableModuleIds && !availableModuleIds.includes(trimmed)) return;
      targetModuleId = trimmed;
    } else if (
      current &&
      current.moduleId !== active &&
      !isAnalyzeViewportModule(current.moduleId) &&
      (!availableModuleIds || availableModuleIds.includes(current.moduleId))
    ) {
      targetModuleId = current.moduleId;
    } else {
      targetModuleId = resolveDefaultSplitPartner(
        active,
        this.state.lastSpatialViewportMainModuleId ?? "viewport-3d",
        availableModuleIds,
      );
    }

    if (!targetModuleId || targetModuleId === active) return;

    const next = validCompanion(
      {
        moduleId: targetModuleId,
        placement,
        reversed: current?.reversed,
      },
      active,
    );
    if (!next || sameCompanion(current, next)) return;

    this.state = {
      ...this.state,
      lastSpatialViewportMainModuleId:
        spatialViewportModule(next.moduleId) ??
        this.state.lastSpatialViewportMainModuleId ??
        "viewport-3d",
      viewportCompanion: next,
      suspendedViewportCompanion: null,
    };
    this.notify("workspace:layout-changed");
  }

  /**
   * Flips visual side/top-bottom order of the center split without changing
   * `activeViewportMainModuleId` (so the primary surface never remounts).
   */
  swapViewportSplit(): void {
    const current = this.state.viewportCompanion ?? null;
    if (!current) return;
    const next = validCompanion(
      {
        moduleId: current.moduleId,
        placement: current.placement,
        reversed: !current.reversed,
      },
      this.state.activeViewportMainModuleId,
    );
    if (!next || sameCompanion(current, next)) return;
    this.state = { ...this.state, viewportCompanion: next };
    this.notify("workspace:layout-changed");
  }

  /** Toggles an active center split between `beside` (columns) and `below` (stacked). */
  toggleViewportSplitPlacement(): void {
    const current = this.state.viewportCompanion ?? null;
    if (!current) return;
    const nextPlacement: ViewportCompanionPlacement =
      current.placement === "below" ? "beside" : "below";
    const next = validCompanion(
      {
        moduleId: current.moduleId,
        placement: nextPlacement,
        reversed: current.reversed,
      },
      this.state.activeViewportMainModuleId,
    );
    if (!next || sameCompanion(current, next)) return;
    this.state = { ...this.state, viewportCompanion: next };
    this.notify("workspace:layout-changed");
  }

  setFocusedCenterPane(pane: CenterPaneFocus): void {
    const nextPane = normalizeFocusedCenterPane(
      pane,
      this.state.viewportCompanion ?? null,
    );
    if ((this.state.focusedCenterPane ?? "primary") === nextPane) return;
    this.state = { ...this.state, focusedCenterPane: nextPane };
    this.notify("workspace:focus-changed");
  }

  /**
   * Selects a center surface tab for whichever pane currently has focus in split
   * mode. Picking the module already shown in the other pane swaps sides via
   * `reversed` without remounting either surface.
   */
  selectCenterTabForFocusedPane(moduleId: ModuleId): void {
    const trimmed = moduleId.trim();
    if (trimmed.length === 0) return;

    const current = this.state.viewportCompanion ?? null;
    if (!current || isAnalyzeViewportModule(trimmed)) {
      this.setActiveViewportMainModule(trimmed);
      return;
    }

    const active = this.state.activeViewportMainModuleId;
    const focused = normalizeFocusedCenterPane(this.state.focusedCenterPane, current);

    if (focused === "companion") {
      if (trimmed === current.moduleId) return;
      if (trimmed === active) {
        const swapped = validCompanion(
          {
            moduleId: current.moduleId,
            placement: current.placement,
            reversed: !current.reversed,
          },
          active,
        );
        if (!swapped) return;
        this.state = {
          ...this.state,
          viewportCompanion: swapped,
          focusedCenterPane: "primary",
        };
        this.notify("workspace:layout-changed");
        this.notify("workspace:focus-changed");
        return;
      }

      const nextCompanion = validCompanion(
        {
          moduleId: trimmed,
          placement: current.placement,
          reversed: current.reversed,
        },
        active,
      );
      if (!nextCompanion || sameCompanion(current, nextCompanion)) return;
      this.state = {
        ...this.state,
        lastSpatialViewportMainModuleId:
          spatialViewportModule(trimmed) ??
          this.state.lastSpatialViewportMainModuleId ??
          "viewport-3d",
        viewportCompanion: nextCompanion,
        focusedCenterPane: "companion",
      };
      this.notify("workspace:layout-changed");
      return;
    }

    if (trimmed === active) return;
    if (trimmed === current.moduleId) {
      const swapped = validCompanion(
        {
          moduleId: current.moduleId,
          placement: current.placement,
          reversed: !current.reversed,
        },
        active,
      );
      if (!swapped) return;
      this.state = {
        ...this.state,
        viewportCompanion: swapped,
        focusedCenterPane: "companion",
      };
      this.notify("workspace:layout-changed");
      this.notify("workspace:focus-changed");
      return;
    }

    this.state = {
      ...this.state,
      activeViewportMainModuleId: trimmed,
      lastSpatialViewportMainModuleId:
        spatialViewportModule(trimmed) ??
        this.state.lastSpatialViewportMainModuleId ??
        "viewport-3d",
      viewportCompanion: validCompanion(current, trimmed),
      focusedCenterPane: "primary",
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
 *   instead of silently dropping the split.
 */
export function validCompanion(
  companion: ViewportCompanion | null | undefined,
  activeModuleId: ModuleId,
  previousActiveModuleId?: ModuleId,
): ViewportCompanion | null {
  if (!companion) return null;
  const moduleId = companion.moduleId.trim();
  if (
    moduleId.length === 0 ||
    (companion.placement !== "beside" && companion.placement !== "below") ||
    isAnalyzeViewportModule(activeModuleId) ||
    isAnalyzeViewportModule(moduleId)
  ) {
    return null;
  }
  if (moduleId === activeModuleId) {
    if (
      previousActiveModuleId &&
      previousActiveModuleId !== activeModuleId &&
      !isAnalyzeViewportModule(previousActiveModuleId)
    ) {
      return companion.reversed
        ? {
            moduleId: previousActiveModuleId,
            placement: companion.placement,
            reversed: true,
          }
        : {
            moduleId: previousActiveModuleId,
            placement: companion.placement,
          };
    }
    return null;
  }
  return companion.reversed
    ? { moduleId, placement: companion.placement, reversed: true }
    : { moduleId, placement: companion.placement };
}

function sameCompanion(
  left: ViewportCompanion | null,
  right: ViewportCompanion | null,
): boolean {
  return (
    left?.moduleId === right?.moduleId &&
    left?.placement === right?.placement &&
    Boolean(left?.reversed) === Boolean(right?.reversed)
  );
}

function normalizeFocusedCenterPane(
  pane: CenterPaneFocus | undefined,
  companion: ViewportCompanion | null,
): CenterPaneFocus {
  if (!companion) return "primary";
  return pane === "companion" ? "companion" : "primary";
}

function resolveDefaultSplitPartner(
  activeModuleId: ModuleId,
  lastSpatialModuleId: "field-map" | "viewport-3d",
  availableModuleIds?: readonly ModuleId[],
): ModuleId | null {
  if (isAnalyzeViewportModule(activeModuleId)) return null;
  const isActiveSpatial = spatialViewportModule(activeModuleId) !== null;
  if (availableModuleIds) {
    const availableSet = new Set(availableModuleIds);
    const preferredOrder: readonly ModuleId[] = isActiveSpatial
      ? ["script-editor", "field-map", "live-charts", ...availableModuleIds]
      : [lastSpatialModuleId, "viewport-3d", "field-map", ...availableModuleIds];
    for (const candidate of preferredOrder) {
      if (
        candidate !== activeModuleId &&
        !isAnalyzeViewportModule(candidate) &&
        availableSet.has(candidate)
      ) {
        return candidate;
      }
    }
    return null;
  }

  if (!isActiveSpatial) {
    return lastSpatialModuleId;
  }
  return "script-editor";
}

function spatialViewportModule(
  moduleId: ModuleId,
): "field-map" | "viewport-3d" | null {
  if (moduleId === "field-map" || moduleId === "viewport-3d") return moduleId;
  return null;
}
