"use client";

import { LiveChartControls } from "./components/LiveChartControls";
import { LiveChartSurface } from "./components/LiveChartSurface";
import type { LiveChartsViewProps } from "./liveChartsViewTypes";

/**
 * LiveChartsView — Pure shadcn/ui Catppuccin synchronized charting workspace.
 * No opaque --fm-bg-app island, no 130px marketing banner, zero nested scrollbars.
 */
export function LiveChartsView(props: LiveChartsViewProps) {
  return (
    <div className="fm-live-charts">
      <LiveChartControls {...props} />
      <div className="fm-live-charts__surface">
        <LiveChartSurface {...props} />
      </div>
    </div>
  );
}
