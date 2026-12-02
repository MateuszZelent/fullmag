import type { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import type { ModuleId, SlotId } from "../types";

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

type LayoutListener = (state: LayoutState) => void;

/**
 * Kernel-owned layout state.
 * Controls active ribbon tab, panel visibility, and slot focus.
 * All mutations emit events on the bus and notify direct subscribers.
 */
export class LayoutController {
  private state: LayoutState = { ...DEFAULT_LAYOUT, panelVisible: { ...DEFAULT_LAYOUT.panelVisible } };
  private readonly listeners = new Set<LayoutListener>();

  constructor(private readonly bus: EventBus<KernelEventMap>) {}

  get(): LayoutState {
    return this.state;
  }

  replace(nextState: LayoutState): void {
    const nextCompanion = validCompanion(
      nextState.viewportCompanion ?? null,
      nextState.activeViewportMainModuleId,
    );
    const nextFocusedCenterPane = normalizeFocusedCenterPane(
      nextState.focusedCenterPane,
      nextCompanion,
    );
    const next: LayoutState = {
      activeBottomPanelTab:
        nextState.activeBottomPanelTab ?? DEFAULT_LAYOUT.activeBottomPanelTab,
      activeModuleTab: nextState.activeModuleTab,
      resultsSource: nextState.resultsSource ?? "current",
      activeViewportMainModuleId: nextState.activeViewportMainModuleId,
      lastSpatialViewportMainModuleId:
        spatialViewportModule(nextState.activeViewportMainModuleId) ??
        nextState.lastSpatialViewportMainModuleId ??
        this.state.lastSpatialViewportMainModuleId ??
        "viewport-3d",
      focusedCenterPane: nextFocusedCenterPane,
      focusedSlot: nextState.focusedSlot,
      panelVisible: { ...nextState.panelVisible },
      viewportCompanion: nextCompanion,
    };
    const layoutChanged =
      this.state.activeBottomPanelTab !== next.activeBottomPanelTab ||
      this.state.activeModuleTab !== next.activeModuleTab ||
      this.state.resultsSource !== next.resultsSource ||
      this.state.activeViewportMainModuleId !== next.activeViewportMainModuleId ||
      this.state.lastSpatialViewportMainModuleId !==
        next.lastSpatialViewportMainModuleId ||
      !sameCompanion(this.state.viewportCompanion ?? null, next.viewportCompanion ?? null) ||
      this.state.panelVisible.left !== next.panelVisible.left ||
      this.state.panelVisible.right !== next.panelVisible.right ||
      this.state.panelVisible.bottom !== next.panelVisible.bottom;
    const focusChanged =
      this.state.focusedSlot !== next.focusedSlot ||
      (this.state.focusedCenterPane ?? "primary") !== nextFocusedCenterPane;
    if (!layoutChanged && !focusChanged) return;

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

  openSavedResults(): void {
    this.replace({
      ...this.state,
      activeModuleTab: "results",
      resultsSource: "saved",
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
          activeViewportMainModuleId: "analysis-plots",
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
    const nextCompanion = validCompanion(this.state.viewportCompanion ?? null, moduleId);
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
    };
    this.notify("workspace:layout-changed");
  }

  /** Shows `companion` in a split with the active center surface, or closes the split. */
  setViewportCompanion(companion: ViewportCompanion | null): void {
    const next = validCompanion(companion, this.state.activeViewportMainModuleId);
    const nextFocusedCenterPane = normalizeFocusedCenterPane(
      this.state.focusedCenterPane,
      next,
    );
    if (
      sameCompanion(this.state.viewportCompanion ?? null, next) &&
      (this.state.focusedCenterPane ?? "primary") === nextFocusedCenterPane
    ) {
      return;
    }
    this.state = {
      ...this.state,
      viewportCompanion: next,
      focusedCenterPane: nextFocusedCenterPane,
    };
    this.notify("workspace:layout-changed");
  }

  /**
   * Opens or re-orients center split view with a distinct partner surface.
   * Never duplicates `activeViewportMainModuleId`.
   */
  openCenterSplit(
    placement: ViewportCompanionPlacement,
    companionModuleId?: ModuleId,
    availableModuleIds?: readonly ModuleId[],
  ): void {
    const active = this.state.activeViewportMainModuleId;
    const current = this.state.viewportCompanion ?? null;

    let targetModuleId: ModuleId | null = null;
    if (companionModuleId !== undefined) {
      const trimmed = companionModuleId.trim();
      if (trimmed.length === 0 || trimmed === active) return;
      if (availableModuleIds && !availableModuleIds.includes(trimmed)) return;
      targetModuleId = trimmed;
    } else if (
      current &&
      current.moduleId !== active &&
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
    if (!current) {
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

function validCompanion(
  companion: ViewportCompanion | null | undefined,
  activeModuleId: ModuleId,
): ViewportCompanion | null {
  if (!companion) return null;
  const moduleId = companion.moduleId.trim();
  if (
    moduleId.length === 0 ||
    moduleId === activeModuleId ||
    (companion.placement !== "beside" && companion.placement !== "below")
  ) {
    return null;
  }
  return companion.reversed
    ? { moduleId, placement: companion.placement, reversed: true }
    : { moduleId, placement: companion.placement };
}

function sameCompanion(left: ViewportCompanion | null, right: ViewportCompanion | null): boolean {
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
  const isActiveSpatial = spatialViewportModule(activeModuleId) !== null;
  if (availableModuleIds) {
    const availableSet = new Set(availableModuleIds);
    const preferredOrder: readonly ModuleId[] = isActiveSpatial
      ? ["script-editor", "analysis-plots", "live-charts", ...availableModuleIds]
      : [lastSpatialModuleId, "viewport-3d", "field-map", ...availableModuleIds];
    for (const candidate of preferredOrder) {
      if (candidate !== activeModuleId && availableSet.has(candidate)) {
        return candidate;
      }
    }
    return null;
  }

  if (!isActiveSpatial) {
    return lastSpatialModuleId;
  }
  return "analysis-plots";
}

function spatialViewportModule(
  moduleId: ModuleId,
): "field-map" | "viewport-3d" | null {
  if (moduleId === "field-map" || moduleId === "viewport-3d") return moduleId;
  return null;
}
