import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import type { ChartDataPresentationState } from "@/shared/analysis-charts/chartPresentationState";
import type { ChartRangePreference } from "@/kernel/workspace/liveChartPreferences";
import type { ChartExportRequest } from "@/shared/analysis-charts/chartExport";

import type { LiveChartPresetId } from "./liveChartsModel";
import type { ActiveLiveStudyModules } from "./liveChartsStudyModules";
import type {
  LiveChartPaneKey,
  LiveChartStageTimelineItem,
} from "./liveChartsUiStore";

export type LiveChartsExportRequest = ChartExportRequest;

/** Real physical point details stored on click in selection.ref (fixes LC-10). */
export interface LiveChartPointDetails {
  xSI?: number;
  ySI?: number;
  xUnit?: string;
  unit?: string;
  seriesLabel?: string;
  stageLabel?: string | null;
}

export interface LiveChartsViewProps {
  descriptorId: LiveChartPresetId;
  fitRequest: number;
  initialRange?: { fromValue: number; toValue: number } | null;
  isFollowing: boolean;
  onDescriptorChange: (id: LiveChartPresetId) => void;
  onExport: (format: "csv" | "tsv" | "png") => void;
  onFit: () => void;
  onChartSelected: () => void;
  onPointSelected: (
    seriesId: string,
    pointIndex: number,
    revision: string | number,
    details?: LiveChartPointDetails,
  ) => void;
  onRangeSelected: (fromSI: number, toSI: number) => void;
  onRequestedExportHandled: () => void;
  onRequestedExportFailed?: () => void;
  exportErrorFormat?: LiveChartsExportRequest["format"] | null;
  onSeriesChange: (ids: string[]) => void;
  onToggleFollow: () => void;
  presentation: ChartDataPresentationState;
  /** Command identity; keeps consecutive exports of the same format distinct. */
  requestedExportRequest?: LiveChartsExportRequest | null;
  series: readonly ChartSeries[];
  selectedSeriesIds: readonly string[];
  title: string;
  xAxisLabel: string;
  xAxisId?: string;
  xAxisOptions?: readonly { id: string; label: string }[];
  onXAxisChange?: (id: string) => void;
  range?: ChartRangePreference;
  onRangeChange?: (range: ChartRangePreference) => void;

  /** Unified table + energy series for Overview (Hero 1+2 / Stack / 2x2). */
  overviewSeries?: readonly ChartSeries[];
  /** True when energies come directly from unified `data/tables/default/rows.bin` (LC-08). */
  unifiedEnergyActive?: boolean;
  /** Clickable study stage timeline items derived from StageExecutionResource. */
  stages?: readonly LiveChartStageTimelineItem[];
  /** Dynamically mounted contextual study modules (Hysteresis, FMR). Never hardcoded on. */
  activeStudyModules?: ActiveLiveStudyModules;
  hysteresisSeries?: readonly ChartSeries[];
  hysteresisMetricsLabel?: string | null;
  fmrSeries?: readonly ChartSeries[];
  /** Number of new scalar revisions received while paused. */
  pausedNewCount?: number;
  /** Resume following live samples and clear paused badge. */
  onResumeFollow?: () => void;
  /** Reset signals to preset defaults. */
  onResetSeries?: () => void;
  /** Pin active pane traces to the bottom dock Quick Chart. */
  onPinToQuickChart?: (
    paneKey: LiveChartPaneKey,
    paneSeriesIds: readonly string[],
  ) => void;
  /** Hand off the A/B cursor time window to Temporal FFT Analysis. */
  onSendWindowToFft?: (fromSI: number, toSI: number) => void;
  /** Open 2D Field Map side-by-side in Split Companion (e.g. from Hysteresis). */
  onOpen2dSplit?: () => void;
}
