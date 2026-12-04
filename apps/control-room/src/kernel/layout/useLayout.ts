"use client";

import { useCallback, useRef, useSyncExternalStore } from "react";

import { useKernel } from "../KernelContext";
import type { ModuleId } from "../types";

import type {
  CenterPaneFocus,
  LayoutState,
  PanelPosition,
  RibbonTabId,
  ViewportCompanion,
  ViewportCompanionPlacement,
} from "./layoutTypes";

export { isCenterModuleVisible } from "./layoutTypes";

export function useLayoutActions() {
  const { layout } = useKernel();

  const setActiveTab = useCallback(
    (tabId: RibbonTabId) => layout.setActiveTab(tabId),
    [layout],
  );

  const togglePanel = useCallback(
    (panel: PanelPosition) => layout.togglePanel(panel),
    [layout],
  );

  const setActiveViewportMainModule = useCallback(
    (moduleId: ModuleId) => layout.setActiveViewportMainModule(moduleId),
    [layout],
  );

  const setViewportCompanion = useCallback(
    (companion: ViewportCompanion | null) => layout.setViewportCompanion(companion),
    [layout],
  );

  const openCenterSplit = useCallback(
    (
      placement: ViewportCompanionPlacement,
      companionModuleId?: ModuleId,
      availableModuleIds?: readonly ModuleId[],
    ) => layout.openCenterSplit(placement, companionModuleId, availableModuleIds),
    [layout],
  );

  const swapViewportSplit = useCallback(() => layout.swapViewportSplit(), [layout]);

  const toggleViewportSplitPlacement = useCallback(
    () => layout.toggleViewportSplitPlacement(),
    [layout],
  );

  const setFocusedCenterPane = useCallback(
    (pane: CenterPaneFocus) => layout.setFocusedCenterPane(pane),
    [layout],
  );

  const selectCenterTabForFocusedPane = useCallback(
    (moduleId: ModuleId) => layout.selectCenterTabForFocusedPane(moduleId),
    [layout],
  );

  return {
    openCenterSplit,
    selectCenterTabForFocusedPane,
    setActiveTab,
    setActiveViewportMainModule,
    setFocusedCenterPane,
    setViewportCompanion,
    swapViewportSplit,
    togglePanel,
    toggleViewportSplitPlacement,
  } as const;
}

export function useLayoutSelector<T>(
  selector: (state: LayoutState) => T,
  options: { isEqual?: (previous: T, next: T) => boolean } = {},
): T {
  const { layout } = useKernel();
  const { isEqual = Object.is } = options;
  const selectedRef = useRef<{ selected: T } | null>(null);

  const subscribe = useCallback(
    (onStoreChange: () => void) =>
      typeof layout?.subscribe === "function"
        ? layout.subscribe(onStoreChange)
        : () => undefined,
    [layout],
  );
  const getSelectedSnapshot = useCallback(() => {
    const selected = selector(layout.get());
    const previous = selectedRef.current;
    if (previous && isEqual(previous.selected, selected)) {
      return previous.selected;
    }

    selectedRef.current = { selected };
    return selected;
  }, [isEqual, selector, layout]);

  return useSyncExternalStore(
    subscribe,
    getSelectedSnapshot,
    getSelectedSnapshot,
  );
}
