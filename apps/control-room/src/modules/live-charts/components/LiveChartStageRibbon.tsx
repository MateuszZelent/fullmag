"use client";

import { formatLiveScientificNumber } from "../liveChartsPresentation";
import {
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartStageTimelineItem,
} from "../liveChartsUiStore";

export interface LiveChartStageRibbonProps {
  stages: readonly LiveChartStageTimelineItem[];
  xAxisId: string;
  xUnit: string;
  xExtent: readonly [number, number] | null;
  onSelectStageRange?: (fromSI: number, toSI: number) => void;
  onResetStageRange?: () => void;
}

/**
 * Unified clickable Stage Timeline Ribbon rendered once above all Live Charts panes.
 * Cleanly replaces repetitive in-chart stage banners while keeping zero muddy background boxes.
 */
export function LiveChartStageRibbon({
  onResetStageRange,
  onSelectStageRange,
  stages,
  xAxisId,
  xExtent,
  xUnit,
}: LiveChartStageRibbonProps) {
  const stageMarkersEnabled = useLiveChartsUiSelector(
    (state) => state.stageMarkersEnabled,
  );
  const stageFilterId = useLiveChartsUiSelector((state) => state.stageFilterId);

  if (!stageMarkersEnabled) return null;

  const isTime = xAxisId === "t" || xAxisId === "time";
  const formatBound = (value: number) =>
    isTime
      ? formatLiveScientificNumber(value, xUnit || "s")
      : Math.round(value).toLocaleString();

  const totalRangeLabel = xExtent
    ? `${formatBound(xExtent[0])}–${formatBound(xExtent[1])}`
    : null;

  const handleStageClick = (stage: LiveChartStageTimelineItem | null) => {
    if (!stage || stageFilterId === stage.id) {
      liveChartsUiStore.setStageFilterId("all");
      onResetStageRange?.();
      return;
    }
    liveChartsUiStore.setStageFilterId(stage.id);
    if (
      stage.xStart !== null &&
      stage.xEnd !== null &&
      stage.xEnd > stage.xStart
    ) {
      liveChartsUiStore.setXDomain([stage.xStart, stage.xEnd]);
      onSelectStageRange?.(stage.xStart, stage.xEnd);
    }
  };

  return (
    <div
      aria-label="Study stage filter"
      className="fm-lc-stage-ribbon tabular-nums"
      role="group"
    >
      <button
        aria-pressed={stageFilterId === "all"}
        className="fm-lc-stage-chip"
        type="button"
        onClick={() => handleStageClick(null)}
      >
        <span>
          All Stages{totalRangeLabel ? ` · ${totalRangeLabel}` : ""}
        </span>
      </button>

      {stages.map((stage) => {
        const active = stageFilterId === stage.id;
        const rangeText =
          stage.xStart !== null && stage.xEnd !== null
            ? `${formatBound(stage.xStart)}–${formatBound(stage.xEnd)}`
            : null;
        return (
          <button
            key={stage.id}
            aria-pressed={active}
            className="fm-lc-stage-chip"
            title={`${stage.label}${stage.status ? ` (${stage.status})` : ""}`}
            type="button"
            onClick={() => handleStageClick(stage)}
          >
            <span
              aria-hidden="true"
              className={`fm-lc-stage-pip fm-lc-stage-pip--${stage.accentHue}`}
            />
            <span>{stage.label}</span>
            {rangeText ? (
              <span className="fm-lc-stage-chip__range">{rangeText}</span>
            ) : null}
          </button>
        );
      })}

      <div className="fm-lc-stage-ribbon__spacer" />
      <span className="fm-lc-stage-ribbon__hint">
        Drag Y1/Y2/X axes to pan · Wheel to zoom · Double-click Fit
      </span>
    </div>
  );
}
