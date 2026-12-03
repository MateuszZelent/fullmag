"use client";

import {
  ChevronDown,
  Download,
  Flag,
  Maximize2,
  Pause,
  Pin,
  Play,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";

import { Button } from "@/shared/ui/Button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import type { ChartRangePreference } from "@/kernel/workspace/liveChartPreferences";

import {
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartPaneKey,
  type LiveChartsLayoutMode,
  type LiveChartsViewTab,
} from "../liveChartsUiStore";
import type { LiveChartsViewProps } from "../liveChartsViewTypes";

function rangeOptionFromMode(mode: string): ChartRangePreference {
  if (mode === "tailRows") return { mode: "tailRows", rows: 120 };
  if (mode === "tailTime") return { mode: "tailTime", durationS: 1e-9 };
  if (mode === "fullDecimated") return { mode: "fullDecimated" };
  return { mode: "follow" };
}

function activePaneKeyForPin(
  viewTab: LiveChartsViewTab,
  focusedPaneId: LiveChartPaneKey | null,
): LiveChartPaneKey {
  if (focusedPaneId) return focusedPaneId;
  if (viewTab === "energy") return "energy";
  if (viewTab === "convergence") return "conv";
  return "mag";
}

/**
 * LiveChartControls — Compact single-row shadcn/ui command bar inside the glass viewport.
 * Eliminates the 130px marketing banner and triple control duplication (LC-01, LC-03).
 * Contextual study-module tabs (Hysteresis M(H), FMR χ″(f)) mount strictly dynamically
 * from `activeStudyModules` and are NEVER hardcoded on.
 */
export function LiveChartControls({
  activeStudyModules,
  descriptorId,
  fmrSeries = [],
  hysteresisSeries = [],
  isFollowing,
  onDescriptorChange,
  onExport,
  onFit,
  onPinToQuickChart,
  onRangeChange,
  onResumeFollow,
  onSendWindowToFft,
  onToggleFollow,
  onXAxisChange,
  overviewSeries,
  pausedNewCount = 0,
  range,
  selectedSeriesIds,
  series,
  xAxisId,
  xAxisOptions = [],
}: LiveChartsViewProps) {
  const uiState = useLiveChartsUiSelector((state) => state);
  const {
    brushEnabled,
    cursorAFrac,
    cursorBFrac,
    deltaEnabled,
    focusedPaneId,
    layoutMode,
    overviewHiddenSeriesIds,
    stageMarkersEnabled,
    viewTab,
  } = uiState;

  const selected = new Set(selectedSeriesIds);
  const overviewHiddenSet = new Set(overviewHiddenSeriesIds);
  const allCandidateSeries =
    overviewSeries && overviewSeries.length > 0 ? overviewSeries : series;
  const inOverviewMode =
    viewTab === "overview" && Boolean(overviewSeries && overviewSeries.length > 0);
  const hasVisibleSamples =
    viewTab === "hysteresis"
      ? hysteresisSeries.some((item) => item.points.length > 0)
      : viewTab === "fmr"
        ? fmrSeries.some((item) => item.points.length > 0)
        : inOverviewMode
          ? overviewSeries!.some(
              (item) => !overviewHiddenSet.has(item.id) && item.points.length > 0,
            )
          : series.some((item) => selected.has(item.id) && item.points.length > 0);
  const rangeValue = range?.mode ?? "follow";

  const selectPresetTab = (tab: LiveChartsViewTab) => {
    liveChartsUiStore.setViewTab(tab);
    if (
      tab === "magnetization" ||
      tab === "energy" ||
      tab === "convergence" ||
      tab === "custom"
    ) {
      if (descriptorId !== tab) onDescriptorChange(tab);
    }
  };

  const selectLayout = (nextLayout: LiveChartsLayoutMode) => {
    liveChartsUiStore.setLayoutMode(nextLayout);
  };

  const handlePinActive = () => {
    if (!onPinToQuickChart) return;
    const paneKey = activePaneKeyForPin(viewTab, focusedPaneId);
    const ids =
      selectedSeriesIds.length > 0
        ? selectedSeriesIds
        : allCandidateSeries.slice(0, 3).map((item) => item.id);
    onPinToQuickChart(paneKey, ids);
  };

  const handleSendFft = () => {
    if (!onSendWindowToFft) return;
    let xMin = Number.POSITIVE_INFINITY;
    let xMax = Number.NEGATIVE_INFINITY;
    for (const s of allCandidateSeries) {
      for (const pt of s.points) {
        if (!Number.isFinite(pt.x)) continue;
        if (pt.x < xMin) xMin = pt.x;
        if (pt.x > xMax) xMax = pt.x;
      }
    }
    if (!Number.isFinite(xMin) || !Number.isFinite(xMax) || xMax <= xMin) return;
    const loFrac = Math.min(cursorAFrac, cursorBFrac);
    const hiFrac = Math.max(cursorAFrac, cursorBFrac);
    const fromSI = deltaEnabled ? xMin + loFrac * (xMax - xMin) : xMin;
    const toSI = deltaEnabled ? xMin + hiFrac * (xMax - xMin) : xMax;
    onSendWindowToFft(fromSI, toSI);
  };

  const isSpecialView = viewTab === "hysteresis" || viewTab === "fmr";
  const hasHysteresis = Boolean(activeStudyModules?.hysteresis);
  const hasFmr = Boolean(activeStudyModules?.fmr);

  return (
    <div
      aria-label="Live Charts controls"
      className="fm-lc-cmdbar"
      role="toolbar"
    >
      {/* Presets & Dynamically Mounted Study Module Tabs */}
      <div
        aria-label="Chart preset"
        className="fm-lc-seg"
        role="group"
      >
        <button
          aria-pressed={viewTab === "overview"}
          className="fm-lc-seg__btn"
          data-hue="study"
          data-preset="overview"
          type="button"
          onClick={() => selectPresetTab("overview")}
        >
          Overview
        </button>
        <button
          aria-label="Magnetization"
          aria-pressed={viewTab === "magnetization"}
          className="fm-lc-seg__btn"
          data-hue="study"
          data-preset="magnetization"
          title="Magnetization ⟨m⟩"
          type="button"
          onClick={() => selectPresetTab("magnetization")}
        >
          <span className="fm-live-charts__sym">⟨m⟩</span>
        </button>
        <button
          aria-label="Energies"
          aria-pressed={viewTab === "energy"}
          className="fm-lc-seg__btn"
          data-hue="study"
          data-preset="energy"
          title="Micromagnetic energies E"
          type="button"
          onClick={() => selectPresetTab("energy")}
        >
          <span className="fm-live-charts__sym">E</span>
        </button>
        <button
          aria-label="Convergence"
          aria-pressed={viewTab === "convergence"}
          className="fm-lc-seg__btn"
          data-hue="study"
          data-preset="convergence"
          title="Convergence torque τ"
          type="button"
          onClick={() => selectPresetTab("convergence")}
        >
          <span className="fm-live-charts__sym">τ</span>
        </button>
        {viewTab === "custom" || descriptorId === "custom" ? (
          <button
            aria-pressed={viewTab === "custom"}
            className="fm-lc-seg__btn"
            data-hue="study"
            data-preset="custom"
            type="button"
            onClick={() => selectPresetTab("custom")}
          >
            Custom
          </button>
        ) : null}
        {hasHysteresis ? (
          <button
            aria-pressed={viewTab === "hysteresis"}
            className="fm-lc-seg__btn"
            data-hue="physics"
            data-preset="hysteresis"
            title={activeStudyModules?.hysteresis?.label ?? "Hysteresis M(H)"}
            type="button"
            onClick={() => selectPresetTab("hysteresis")}
          >
            <span
              aria-hidden="true"
              className="fm-lc-stage-pip fm-lc-stage-pip--physics"
            />
            <span>
              Hysteresis <span className="fm-live-charts__sym">M(H)</span>
            </span>
          </button>
        ) : null}
        {hasFmr ? (
          <button
            aria-pressed={viewTab === "fmr"}
            className="fm-lc-seg__btn"
            data-hue="material"
            data-preset="fmr"
            title={activeStudyModules?.fmr?.label ?? "FMR χ″(f)"}
            type="button"
            onClick={() => selectPresetTab("fmr")}
          >
            <span
              aria-hidden="true"
              className="fm-lc-stage-pip fm-lc-stage-pip--material"
            />
            <span>
              FMR <span className="fm-live-charts__sym">χ″(f)</span>
            </span>
          </button>
        ) : null}
      </div>

      <span aria-orientation="vertical" className="fm-lc-cmdbar__sep" role="separator" />

      {/* Overview Multi-Pane Layout Mode */}
      <div
        aria-label="Chart layout"
        className="fm-lc-seg"
        role="group"
      >
        <button
          aria-pressed={viewTab === "overview" && layoutMode === "hero" && focusedPaneId === null}
          className="fm-lc-seg__btn"
          title="Asymmetric Hero (1+2) layout"
          type="button"
          onClick={() => selectLayout("hero")}
        >
          Hero
        </button>
        <button
          aria-pressed={viewTab === "overview" && layoutMode === "stack" && focusedPaneId === null}
          className="fm-lc-seg__btn"
          title="Synchronized vertical stack with shared X axis"
          type="button"
          onClick={() => selectLayout("stack")}
        >
          Stack
        </button>
        <button
          aria-pressed={viewTab === "overview" && layoutMode === "grid" && focusedPaneId === null}
          className="fm-lc-seg__btn"
          title="2×2 grid including Adaptive Step Δt"
          type="button"
          onClick={() => selectLayout("grid")}
        >
          2×2
        </button>
      </div>

      {/* Horizontal Axis Toggle */}
      {!isSpecialView && xAxisOptions.length > 0 ? (
        <div
          aria-label="Horizontal axis"
          className="fm-lc-seg"
          role="group"
        >
          {xAxisOptions.map((option) => {
            const isTime = option.id === "t" || option.id === "time";
            const active = xAxisId === option.id;
            return (
              <button
                key={option.id}
                aria-label={option.label}
                aria-pressed={active}
                className="fm-lc-seg__btn"
                disabled={!onXAxisChange || xAxisOptions.length < 2}
                type="button"
                onClick={() => onXAxisChange?.(option.id)}
              >
                {isTime ? (
                  <>
                    <span className="fm-live-charts__sym">t</span>
                  </>
                ) : (
                  <span>{option.id === "step" ? "step" : option.label}</span>
                )}
              </button>
            );
          })}
        </div>
      ) : null}

      {/* Sample Window Selector */}
      {!isSpecialView && onRangeChange ? (
        <div className="fm-lc-cmdbar__select">
          <Select
            value={rangeValue}
            onValueChange={(value) => {
              if (value === "fixed") return;
              onRangeChange(rangeOptionFromMode(value));
            }}
          >
            <SelectTrigger aria-label="Sample window" density="compact">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="follow">Latest samples</SelectItem>
              <SelectItem value="tailRows">Last 120 rows</SelectItem>
              <SelectItem value="tailTime">Last 1 ns</SelectItem>
              <SelectItem value="fullDecimated">Full (5k decimated)</SelectItem>
              {rangeValue === "fixed" ? (
                <SelectItem disabled value="fixed">
                  Selected range
                </SelectItem>
              ) : null}
            </SelectContent>
          </Select>
        </div>
      ) : null}

      {!isSpecialView ? (
        <>
          <span aria-orientation="vertical" className="fm-lc-cmdbar__sep" role="separator" />
          {/* Scientific Tools */}
          <button
            aria-label="Toggle synchronized A/B delta cursors"
            aria-pressed={deltaEnabled}
            className="fm-lc-tool-btn"
            title="Toggle synchronized A/B delta measurement cursors"
            type="button"
            onClick={() => liveChartsUiStore.toggleDeltaEnabled()}
          >
            <span aria-hidden="true" className="fm-live-charts__sym fm-lc-tool-btn__delta">
              Δ
            </span>
            <span className="fm-lc-hide-sm">Measure A/B</span>
          </button>
          <button
            aria-label="Toggle study stage markers"
            aria-pressed={stageMarkersEnabled}
            className="fm-lc-tool-btn"
            title="Show study stage ribbon and boundary hairlines"
            type="button"
            onClick={() => liveChartsUiStore.toggleStageMarkers()}
          >
            <Flag aria-hidden="true" size={13} />
            <span className="fm-lc-hide-sm">Stages</span>
          </button>
          <button
            aria-label="Toggle overview brush minimap"
            aria-pressed={brushEnabled}
            className="fm-lc-tool-btn"
            title="Toggle synchronized X-axis overview minimap brush"
            type="button"
            onClick={() => liveChartsUiStore.toggleBrushEnabled()}
          >
            <SlidersHorizontal aria-hidden="true" size={13} />
            <span className="fm-lc-hide-sm">Brush</span>
          </button>
        </>
      ) : null}

      <div className="fm-lc-cmdbar__spacer" />

      {/* Paused +N New Resume Pill & Live/Pause + Fit + Export */}
      <div className="fm-lc-cmdbar__actions">
        {!isFollowing && pausedNewCount > 0 ? (
          <button
            aria-label={`Paused, ${pausedNewCount} new samples, resume following`}
            className="fm-lc-paused-pill tabular-nums"
            title="Resume following live samples"
            type="button"
            onClick={onResumeFollow ?? onToggleFollow}
          >
            <span aria-hidden="true" className="fm-lc-dot fm-lc-dot--paused" />
            <span>Paused · +{pausedNewCount} new · Resume</span>
          </button>
        ) : null}

        <Button
          aria-label={isFollowing ? "Pause" : "Follow"}
          aria-pressed={isFollowing}
          className="fm-live-charts__follow"
          size="sm"
          title={
            isFollowing
              ? "Pause chart updates; the simulation continues"
              : "Resume following live chart updates"
          }
          type="button"
          variant={isFollowing ? "secondary" : "primary"}
          onClick={onToggleFollow}
        >
          {isFollowing ? (
            <Pause aria-hidden="true" data-icon="inline-start" size={13} />
          ) : (
            <Play aria-hidden="true" data-icon="inline-start" size={13} />
          )}
          <span>{isFollowing ? "Pause" : "Follow"}</span>
        </Button>

        <Button
          aria-label="Fit"
          disabled={!hasVisibleSamples}
          size="sm"
          title="Reset X/Y zoom and server range (double-click any chart)"
          type="button"
          variant="ghost"
          onClick={onFit}
        >
          <Maximize2 aria-hidden="true" data-icon="inline-start" size={13} />
          <span>Fit</span>
        </Button>

        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              aria-label="Export and analysis handoff"
              disabled={!hasVisibleSamples}
              size="sm"
              title="Export CSV/TSV/PNG or hand off to Quick Chart / FFT"
              type="button"
              variant="ghost"
            >
              <Download aria-hidden="true" data-icon="inline-start" size={13} />
              <span className="fm-lc-hide-sm">Export</span>
              <ChevronDown aria-hidden="true" data-icon="inline-end" size={11} />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuLabel>Export &amp; Provenance</DropdownMenuLabel>
            <DropdownMenuItem
              disabled={!hasVisibleSamples}
              onSelect={() => onExport("csv")}
            >
              <span>Download CSV + provenance</span>
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={!hasVisibleSamples}
              onSelect={() => onExport("tsv")}
            >
              <span>Download TSV + provenance</span>
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={!hasVisibleSamples}
              onSelect={() => onExport("png")}
            >
              <span>Save Figure PNG (2×)</span>
            </DropdownMenuItem>
            {onPinToQuickChart || onSendWindowToFft ? (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuLabel>Workspace Handoff</DropdownMenuLabel>
                {onPinToQuickChart ? (
                  <DropdownMenuItem onSelect={handlePinActive}>
                    <Pin aria-hidden="true" size={13} />
                    <span>Pin to Quick Chart</span>
                  </DropdownMenuItem>
                ) : null}
                {onSendWindowToFft ? (
                  <DropdownMenuItem onSelect={handleSendFft}>
                    <Sparkles aria-hidden="true" size={13} />
                    <span>
                      Send {deltaEnabled ? "[t_A, t_B]" : "visible window"} to FFT
                    </span>
                  </DropdownMenuItem>
                ) : null}
              </>
            ) : null}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </div>
  );
}
