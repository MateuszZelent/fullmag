"use client";

import { useLayoutEffect, useRef } from "react";

import type { workspaceNavigation } from "@/kernel/layout/workspaceNavigation";
import {
  setViewport3DExportMode,
  setViewport3DInspectorSection,
  type useViewport3DInspectorDestination,
} from "@/modules/viewport-3d/public";

import type { InspectorContextMode } from "./InspectorContexts";

interface RightInspectorOptions {
  navigation: ReturnType<typeof workspaceNavigation>;
  restoreId: number | null;
  destination: ReturnType<typeof useViewport3DInspectorDestination>;
  context: InspectorContextMode;
  select: (next: InspectorContextMode) => void;
  isAnalyze: boolean;
  isLiveCharts: boolean;
  canShowViewportTools: boolean;
}

function availableContext(
  requested: string,
  isAnalyze: boolean,
  isLiveCharts: boolean,
  canShowViewportTools: boolean,
): InspectorContextMode {
  if (isAnalyze) return requested === "analyze-tool" ? requested : "selection";
  if (isLiveCharts) return requested === "live-chart-tool" ? requested : "selection";
  if (canShowViewportTools) {
    if (requested === "view" || requested === "view:appearance" || requested === "view:quality") return "view";
    if (requested === "export" || requested === "export:3d") return "export";
  }
  return "selection";
}

/**
 * The right rail, viewport commands and dirty-selection guard share these tools.
 * Apply each incoming address once, then observe their accepted destinations.
 * Keep Selection's tab and sections intact behind View and Export.
 */
export function useRightInspectorNavigation({
  navigation,
  restoreId,
  destination,
  context,
  select,
  isAnalyze,
  isLiveCharts,
  canShowViewportTools,
}: RightInspectorOptions) {
  const { section, exportMode } = destination;
  const current = context === "view" && section !== "view"
    ? `view:${section}`
    : context === "export" && exportMode !== "png" ? "export:3d" : context;
  const lastRestore = useRef(0);
  useLayoutEffect(() => {
    const state = navigation.getSnapshot();
    if (restoreId === null || state.restore || restoreId !== state.restoreId) return;
    const fromAddress = restoreId !== 0 && restoreId !== lastRestore.current;
    lastRestore.current = restoreId;
    const requested = fromAddress ? state.inspector.right : current;
    const next = availableContext(requested, isAnalyze, isLiveCharts, canShowViewportTools);
    const right = next === "selection" ? next : requested;
    if (fromAddress && next === "view") {
      setViewport3DInspectorSection(requested === "view:appearance" ? "appearance" :
        requested === "view:quality" ? "quality" : "view");
    } else if (fromAddress && next === "export") {
      setViewport3DExportMode(requested === "export:3d" ? "3d" : "png");
    }
    if (next !== context) select(next);
    if (right !== state.inspector.right) navigation.publishInspector({ right }, fromAddress);
  }, [canShowViewportTools, context, current, isAnalyze, isLiveCharts, navigation, restoreId, select]);
}
