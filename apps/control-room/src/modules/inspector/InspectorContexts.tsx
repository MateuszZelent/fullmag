"use client";

import type { ReactNode } from "react";
import type { Viewport3DInspectorContext } from "@/modules/viewport-3d/public";
import { Tabs, TabsContent } from "@/shared/ui/Tabs";

export type InspectorContextMode =
  | Viewport3DInspectorContext
  | "analyze-tool"
  | "live-chart-tool";

export function InspectorContexts({
  analyzeToolPanel = null,
  children,
  context,
  dirtyFieldCount = 0,
  exportPanel = null,
  liveChartToolPanel = null,
  onContextChange,
  view,
  viewActions,
}: {
  analyzeToolPanel?: ReactNode;
  children: ReactNode;
  context: InspectorContextMode;
  dirtyFieldCount?: number;
  exportPanel?: ReactNode;
  liveChartToolPanel?: ReactNode;
  onContextChange: (context: InspectorContextMode) => void;
  view: ReactNode;
  viewActions?: ReactNode;
}) {
  return (
    <Tabs
      className="fm-inspector-contexts"
      value={context}
      onValueChange={(value) => onContextChange(value as InspectorContextMode)}
    >
      {/* Selection, Live 3D tools, Live Charts Studio tools, and Analyze module RightToolPanels are chosen on the right side rail. */}
      {context === "view" ||
      context === "export" ||
      context === "analyze-tool" ||
      context === "live-chart-tool" ? (
        <div className="fm-inspector-contexts__header">
          {dirtyFieldCount > 0 ? (
            <button
              aria-label={`Return to Selection (${dirtyFieldCount} unapplied ${dirtyFieldCount === 1 ? "change" : "changes"})`}
              className="fm-inspector-contexts__dirty-indicator"
              data-dirty-fields-count={dirtyFieldCount}
              data-dirty-indicator="true"
              type="button"
              onClick={() => onContextChange("selection")}
            >
              <span aria-hidden="true" className="fm-inspector-contexts__dirty-dot" />
              <span>
                {dirtyFieldCount} unapplied {dirtyFieldCount === 1 ? "change" : "changes"}
              </span>
            </button>
          ) : null}
          {viewActions}
        </div>
      ) : null}
      {/* SelectionInspectorOutlet stays force-mounted via hidden + inert (zero unmount; preserves drafts, tab:*, scroll, focus). */}
      <TabsContent
        className="fm-inspector-contexts__content"
        forceMount
        hidden={context !== "selection"}
        inert={context !== "selection" ? true : undefined}
        value="selection"
      >
        {children}
      </TabsContent>
      <TabsContent
        className="fm-inspector-contexts__content"
        forceMount
        hidden={context !== "view"}
        inert={context !== "view" ? true : undefined}
        value="view"
      >
        {view}
      </TabsContent>
      <TabsContent
        className="fm-inspector-contexts__content"
        forceMount
        hidden={context !== "export"}
        inert={context !== "export" ? true : undefined}
        value="export"
      >
        {exportPanel}
      </TabsContent>
      <TabsContent
        className="fm-inspector-contexts__content"
        forceMount
        hidden={context !== "analyze-tool"}
        inert={context !== "analyze-tool" ? true : undefined}
        value="analyze-tool"
      >
        {analyzeToolPanel}
      </TabsContent>
      <TabsContent
        className="fm-inspector-contexts__content"
        forceMount
        hidden={context !== "live-chart-tool"}
        inert={context !== "live-chart-tool" ? true : undefined}
        value="live-chart-tool"
      >
        {liveChartToolPanel}
      </TabsContent>
    </Tabs>
  );
}
