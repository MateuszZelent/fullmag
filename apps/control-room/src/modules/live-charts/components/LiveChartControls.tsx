"use client";

import { useRef, type ReactNode } from "react";
import {
  ChevronDown,
  Columns2,
  Crosshair,
  Download,
  Flag,
  Layers,
  MousePointer2,
  Pin,
  Play,
  Plus,
  Rows2,
  Ruler,
  SlidersHorizontal,
  Sparkles,
  ZoomIn,
} from "lucide-react";

import type { ChartRangePreference } from "@/kernel/workspace/liveChartPreferences";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import { Popover, PopoverContent, PopoverTrigger } from "@/shared/ui/Popover";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Separator } from "@/shared/ui/Separator";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/shared/ui/Tooltip";
import { useToolbarRovingFocus } from "@/shared/ui/useToolbarRovingFocus";

import {
  getPaneUiState,
  isBuiltinLiveChartPaneKey,
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartPaneKey,
  type LiveChartWindowId,
  type LiveChartsGridCols,
  type LiveChartsViewTab,
} from "../liveChartsUiStore";
import type { LiveChartsViewProps } from "../liveChartsViewTypes";

const ICON_SIZE = 14;

function rangeOptionFromMode(mode: string): ChartRangePreference {
  if (mode === "tailRows") return { mode: "tailRows", rows: 120 };
  if (mode === "tailTime") return { mode: "tailTime", durationS: 1e-9 };
  if (mode === "fullDecimated") return { mode: "fullDecimated" };
  return { mode: "follow" };
}

function activePaneKeyForPin(
  viewTab: LiveChartsViewTab,
  focusedPaneId: LiveChartPaneKey | null,
  selectedPaneId: LiveChartWindowId,
): LiveChartPaneKey {
  if (focusedPaneId) return focusedPaneId;
  if (isBuiltinLiveChartPaneKey(selectedPaneId)) return selectedPaneId;
  if (viewTab === "energy") return "energy";
  if (viewTab === "convergence") return "conv";
  return "mag";
}

function paneCodeForWindowId(id: LiveChartWindowId, index: number): string {
  switch (id) {
    case "mag":
      return "P1";
    case "energy":
      return "P2";
    case "conv":
      return "P3";
    case "dt":
      return "P4";
    case "hysteresis":
      return "HY";
    case "fmr":
      return "FM";
    default: {
      const match = /^custom:(p\d+)$/i.exec(id);
      return match?.[1] ? match[1].toUpperCase() : `P${index + 1}`;
    }
  }
}

function defaultRightKeysForPane(
  windowId: LiveChartWindowId,
  customSeriesIds: readonly string[] | undefined,
): readonly string[] {
  if (windowId === "mag") return ["mx", "my"];
  if (windowId === "energy") return ["e_total", "total"];
  if (windowId === "conv") return ["max_dm_dt", "max_rhs_norm_per_s"];
  if (customSeriesIds && customSeriesIds.length > 1) {
    return [customSeriesIds[customSeriesIds.length - 1]!];
  }
  return [];
}

function ToolbarTooltip({
  children,
  content,
}: {
  children: ReactNode;
  content: string;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      <TooltipContent>{content}</TooltipContent>
    </Tooltip>
  );
}

/**
 * LiveChartControls — Centered 3D-View-style floating frosted-glass pill toolbar.
 * Organizes interaction modes, active-pane instant axis switching (t / step / X-Y,
 * Twin Y, Twin X, Log Y), view/grid/window management popover, and live stream actions
 * with WAI-ARIA roving keyboard focus. Contextual study tabs (Hysteresis, FMR) mount
 * strictly dynamically from `activeStudyModules`.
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
  xAxisId = "t",
  xAxisOptions = [],
}: LiveChartsViewProps) {
  const uiState = useLiveChartsUiSelector((state) => state);
  const {
    brushEnabled,
    cursorAFrac,
    cursorBFrac,
    deltaEnabled,
    focusedPaneId,
    focusedWindowId,
    gridCols,
    layoutMode,
    overviewHiddenSeriesIds,
    paneOrder,
    paneSpans,
    selectedPaneId,
    stageMarkersEnabled,
    toolMode,
    viewTab,
    visiblePaneIds,
  } = uiState;

  const toolbarRef = useRef<HTMLDivElement>(null);
  const isSpecialView = viewTab === "hysteresis" || viewTab === "fmr";
  const hasHysteresis = Boolean(activeStudyModules?.hysteresis);
  const hasFmr = Boolean(activeStudyModules?.fmr);

  const toolbarKeyDown = useToolbarRovingFocus(toolbarRef, {
    deps: [isSpecialView, hasHysteresis, hasFmr, isFollowing, pausedNewCount > 0],
  });

  const activePaneUi = getPaneUiState(uiState, selectedPaneId);
  const activeXMode: "t" | "step" | "param" =
    activePaneUi.xAxisMode === "param"
      ? "param"
      : activePaneUi.xAxisMode === "step"
        ? "step"
        : xAxisId === "step" && activePaneUi.xAxisMode === undefined
          ? "step"
          : "t";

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

  const effectiveFocusedId = focusedWindowId ?? focusedPaneId;
  const visiblePaneSet = new Set(visiblePaneIds);
  const visibleCount = paneOrder.filter((id) => visiblePaneSet.has(id)).length;
  const totalCount = paneOrder.length;
  const splitBadge =
    layoutMode === "split-left"
      ? " · L"
      : layoutMode === "split-right"
        ? " · R"
        : "";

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

  const handleSetActiveXMode = (mode: "t" | "step" | "param") => {
    if (mode === "t") {
      liveChartsUiStore.updatePaneById(selectedPaneId, () => ({ xAxisMode: "t" }));
      const timeOption = xAxisOptions.find(
        (opt) => opt.id === "t" || opt.id === "time",
      );
      if (timeOption && xAxisId !== timeOption.id) {
        onXAxisChange?.(timeOption.id);
      }
      return;
    }
    if (mode === "step") {
      liveChartsUiStore.updatePaneById(selectedPaneId, () => ({
        xAxisMode: "step",
      }));
      const stepOption = xAxisOptions.find((opt) => opt.id === "step");
      if (stepOption && xAxisId !== stepOption.id) {
        onXAxisChange?.(stepOption.id);
      }
      return;
    }
    const preferredParam =
      activePaneUi.xParamSeriesId ??
      allCandidateSeries.find((s) => /b_?ext|field|h_?ext/i.test(s.columnId ?? s.id))
        ?.id ??
      allCandidateSeries[allCandidateSeries.length > 1 ? 1 : 0]?.id ??
      null;
    liveChartsUiStore.updatePaneById(selectedPaneId, () => ({
      xAxisMode: "param",
      xParamSeriesId: preferredParam,
    }));
  };

  const handleToggleTwinY = () => {
    liveChartsUiStore.updatePaneById(selectedPaneId, (current) => {
      const nextTwinY = !current.twinY;
      const rightSeriesIds =
        nextTwinY && current.rightSeriesIds.length === 0
          ? [...defaultRightKeysForPane(selectedPaneId, current.customSeriesIds)]
          : current.rightSeriesIds;
      return { twinY: nextTwinY, rightSeriesIds };
    });
  };

  const handleToggleTwinX = () => {
    liveChartsUiStore.updatePaneById(selectedPaneId, (current) => ({
      twinX: !current.twinX,
    }));
  };

  const handleToggleLogY = () => {
    liveChartsUiStore.updatePaneById(selectedPaneId, (current) => ({
      yScale: current.yScale === "log" ? "linear" : "log",
    }));
  };

  const handleToggleDeltaTool = () => {
    if (deltaEnabled) {
      liveChartsUiStore.toggleDeltaEnabled();
    } else {
      liveChartsUiStore.setToolMode("delta");
    }
  };

  const handleSetGridCols = (cols: LiveChartsGridCols) => {
    liveChartsUiStore.setGridCols(cols);
  };

  const handleAddWindow = () => {
    const seedIds = allCandidateSeries.slice(0, 2).map((item) => item.id);
    liveChartsUiStore.addCustomPane(seedIds);
  };

  const handlePinActive = () => {
    if (!onPinToQuickChart) return;
    const paneKey = activePaneKeyForPin(viewTab, focusedPaneId, selectedPaneId);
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

  const isColActive = (cols: LiveChartsGridCols): boolean => {
    if (viewTab !== "overview" || effectiveFocusedId !== null) return false;
    if (layoutMode === "split-left" || layoutMode === "split-right") return false;
    if (cols === 1) return layoutMode === "stack" || (layoutMode === "grid" && gridCols === 1);
    if (cols === 2) return layoutMode === "hero" || (layoutMode === "grid" && gridCols === 2);
    return layoutMode === "grid" && gridCols === 3;
  };

  return (
    <TooltipProvider delayDuration={300}>
      <div className="fm-lc-float-toolbar-wrap">
        <div
          aria-label="Live Charts controls"
          className="fm-lc-float-toolbar"
          onKeyDown={toolbarKeyDown}
          ref={toolbarRef}
          role="toolbar"
        >
          {/* Group 1: Interaction Tools (Select / Probe, Box Zoom, Δ A/B Cursors) */}
          <div
            aria-label="Interaction mode"
            className="fm-lc-tb-seg"
            role="group"
          >
            <ToolbarTooltip content="Select chart and probe points">
              <button
                aria-label="Select and probe"
                aria-pressed={toolMode === "select"}
                className="fm-lc-tb-seg__btn fm-lc-tb-seg__btn--icon"
                data-tool="select"
                title="Select chart and probe points"
                type="button"
                onClick={() => liveChartsUiStore.setToolMode("select")}
              >
                <MousePointer2 aria-hidden="true" data-icon="" size={ICON_SIZE} />
              </button>
            </ToolbarTooltip>
            <ToolbarTooltip content="Box zoom X/Y region">
              <button
                aria-label="Box zoom"
                aria-pressed={toolMode === "zoom"}
                className="fm-lc-tb-seg__btn fm-lc-tb-seg__btn--icon"
                data-tool="zoom"
                title="Box zoom X/Y region"
                type="button"
                onClick={() => liveChartsUiStore.setToolMode("zoom")}
              >
                <ZoomIn aria-hidden="true" data-icon="" size={ICON_SIZE} />
              </button>
            </ToolbarTooltip>
            {!isSpecialView ? (
              <ToolbarTooltip content="Toggle synchronized A/B delta measurement cursors">
                <button
                  aria-label="Toggle synchronized A/B delta cursors"
                  aria-pressed={deltaEnabled}
                  className="fm-lc-tb-seg__btn"
                  data-tool="delta"
                  title="Toggle synchronized A/B delta measurement cursors"
                  type="button"
                  onClick={handleToggleDeltaTool}
                >
                  <Ruler aria-hidden="true" data-icon="" size={ICON_SIZE} />
                  <span className="fm-lc-hide-sm">
                    <span className="fm-live-charts__sym">Δ</span>
                    <span className="fm-lc-hide-md"> A/B</span>
                  </span>
                </button>
              </ToolbarTooltip>
            ) : null}
          </div>

          {/* Group 2: Instant Active-Pane Axis Switcher (t | step | X-Y, Twin Y, Twin X, Log Y) */}
          {!isSpecialView ? (
            <>
              <Separator
                className="fm-lc-float-toolbar__sep"
                orientation="vertical"
              />
              <div
                aria-label="Horizontal axis"
                className="fm-lc-tb-seg"
                role="group"
              >
                <ToolbarTooltip content="Time coordinate t">
                  <button
                    aria-label="Time axis"
                    aria-pressed={activeXMode === "t"}
                    className="fm-lc-tb-seg__btn"
                    data-x-mode="t"
                    title="Time coordinate t"
                    type="button"
                    onClick={() => handleSetActiveXMode("t")}
                  >
                    <span className="fm-live-charts__sym">t</span>
                  </button>
                </ToolbarTooltip>
                <ToolbarTooltip content="Solver step index">
                  <button
                    aria-label="Step axis"
                    aria-pressed={activeXMode === "step"}
                    className="fm-lc-tb-seg__btn"
                    data-x-mode="step"
                    title="Solver step index"
                    type="button"
                    onClick={() => handleSetActiveXMode("step")}
                  >
                    <span>step</span>
                  </button>
                </ToolbarTooltip>
                <ToolbarTooltip content="Parametric X-Y plot on active chart">
                  <button
                    aria-label="Parametric X-Y axis"
                    aria-pressed={activeXMode === "param"}
                    className="fm-lc-tb-seg__btn"
                    data-x-mode="param"
                    title="Parametric X-Y plot on active chart"
                    type="button"
                    onClick={() => handleSetActiveXMode("param")}
                  >
                    <span>X-Y</span>
                  </button>
                </ToolbarTooltip>
              </div>

              <div
                aria-label="Active pane axis toggles"
                className="fm-lc-float-toolbar__group"
                role="group"
              >
                <ToolbarTooltip content="Toggle Twin Y (left Y1 + right Y2) on active chart">
                  <button
                    aria-label="Toggle Twin Y on active chart"
                    aria-pressed={activePaneUi.twinY}
                    className="fm-lc-tb-btn"
                    data-axis-toggle="twinY"
                    title="Toggle Twin Y on active chart"
                    type="button"
                    onClick={handleToggleTwinY}
                  >
                    <Columns2 aria-hidden="true" data-icon="" size={ICON_SIZE} />
                    <span className="fm-lc-hide-md">Twin Y</span>
                  </button>
                </ToolbarTooltip>
                <ToolbarTooltip content="Toggle Twin X (bottom X1 + top X2) on active chart">
                  <button
                    aria-label="Toggle Twin X on active chart"
                    aria-pressed={Boolean(activePaneUi.twinX)}
                    className="fm-lc-tb-btn"
                    data-axis-toggle="twinX"
                    title="Toggle Twin X on active chart"
                    type="button"
                    onClick={handleToggleTwinX}
                  >
                    <Rows2 aria-hidden="true" data-icon="" size={ICON_SIZE} />
                    <span className="fm-lc-hide-md">Twin X</span>
                  </button>
                </ToolbarTooltip>
                <ToolbarTooltip content="Toggle logarithmic Y1 scale on active chart">
                  <button
                    aria-label="Toggle Log Y on active chart"
                    aria-pressed={activePaneUi.yScale === "log"}
                    className="fm-lc-tb-btn"
                    data-axis-toggle="logY"
                    title="Toggle Log Y on active chart"
                    type="button"
                    onClick={handleToggleLogY}
                  >
                    <span>Log Y</span>
                  </button>
                </ToolbarTooltip>
              </div>
            </>
          ) : null}

          <Separator
            className="fm-lc-float-toolbar__sep"
            orientation="vertical"
          />

          {/* Group 3: Chart Presets, Grid Columns & Window Manager Popover */}
          <div
            aria-label="Chart preset"
            className="fm-lc-tb-seg"
            role="group"
          >
            <button
              aria-pressed={viewTab === "overview"}
              className="fm-lc-tb-seg__btn"
              data-preset="overview"
              type="button"
              onClick={() => selectPresetTab("overview")}
            >
              Overview
            </button>
            <button
              aria-label="Magnetization"
              aria-pressed={viewTab === "magnetization"}
              className="fm-lc-tb-seg__btn"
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
              className="fm-lc-tb-seg__btn"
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
              className="fm-lc-tb-seg__btn"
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
                className="fm-lc-tb-seg__btn"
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
                className="fm-lc-tb-seg__btn"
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
                className="fm-lc-tb-seg__btn"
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

          {!isSpecialView ? (
            <div
              aria-label="Layout and windows"
              className="fm-lc-float-toolbar__group"
              role="group"
            >
              <div
                aria-label="Grid columns"
                className="fm-lc-tb-seg fm-lc-hide-lg"
                role="group"
              >
                {([1, 2, 3] as const).map((cols) => (
                  <button
                    key={cols}
                    aria-label={`${cols} column grid`}
                    aria-pressed={isColActive(cols)}
                    className="fm-lc-tb-seg__btn"
                    data-grid-cols={cols}
                    title={`${cols} column${cols > 1 ? "s" : ""} grid`}
                    type="button"
                    onClick={() => handleSetGridCols(cols)}
                  >
                    {cols} col
                  </button>
                ))}
              </div>

              <Popover modal={false}>
                <ToolbarTooltip content="Toggle windows, spans, macOS splits, and presets">
                  <PopoverTrigger asChild>
                    <button
                      aria-label={`Manage chart windows (${visibleCount} of ${totalCount} visible)`}
                      className="fm-lc-tb-btn tabular-nums"
                      data-testid="live-charts-windows-trigger"
                      title="Manage chart windows"
                      type="button"
                    >
                      <Layers aria-hidden="true" data-icon="" size={ICON_SIZE} />
                      <span>
                        Windows {visibleCount}/{totalCount}
                        {splitBadge}
                      </span>
                      <ChevronDown
                        aria-hidden="true"
                        className="fm-lc-tb-btn__chevron"
                        data-icon=""
                        size={12}
                      />
                    </button>
                  </PopoverTrigger>
                </ToolbarTooltip>
                <PopoverContent
                  align="center"
                  aria-label="Chart windows manager"
                  className="fm-lc-win-popover"
                  side="bottom"
                >
                  <div className="fm-lc-win-popover__head">
                    <span className="fm-lc-win-popover__title">Chart windows</span>
                    <button
                      className="fm-lc-win-popover__new"
                      type="button"
                      onClick={handleAddWindow}
                    >
                      <Plus aria-hidden="true" data-icon="" size={12} />
                      <span>New window</span>
                    </button>
                  </div>

                  <div className="fm-lc-win-popover__list">
                    {paneOrder.map((id, idx) => {
                      const pane = getPaneUiState(uiState, id);
                      const isVis = visiblePaneSet.has(id);
                      const span = paneSpans[id] ?? 1;
                      const code = paneCodeForWindowId(id, idx);
                      const label = pane.title?.trim() || id;
                      return (
                        <div
                          key={id}
                          className="fm-lc-win-popover__row"
                          data-selected={selectedPaneId === id ? "true" : undefined}
                        >
                          <label className="fm-lc-win-popover__check">
                            <Checkbox
                              aria-label={`Toggle ${label} window`}
                              checked={isVis}
                              onChange={() => liveChartsUiStore.togglePaneVisible(id)}
                            />
                            <span className="fm-lc-win-popover__code">{code}</span>
                            <span
                              className="fm-lc-win-popover__name"
                              data-hidden={!isVis ? "true" : undefined}
                            >
                              {label}
                            </span>
                          </label>
                          <button
                            aria-label={`Toggle ${label} width span`}
                            aria-pressed={span === 2}
                            className="fm-lc-win-popover__span"
                            title={
                              span === 2
                                ? "Reset to 1×1 column width"
                                : "Expand to 2×1 Hero width"
                            }
                            type="button"
                            onClick={() =>
                              liveChartsUiStore.setPaneSpan(id, span === 2 ? 1 : 2)
                            }
                          >
                            {span === 2 ? "2×1" : "1×1"}
                          </button>
                        </div>
                      );
                    })}
                  </div>

                  <div className="fm-lc-win-popover__divider" role="separator" />

                  <div className="fm-lc-win-popover__cols" role="group" aria-label="Columns">
                    {([1, 2, 3] as const).map((cols) => (
                      <button
                        key={cols}
                        aria-pressed={isColActive(cols)}
                        className="fm-lc-win-popover__split-btn"
                        type="button"
                        onClick={() => handleSetGridCols(cols)}
                      >
                        {cols} col
                      </button>
                    ))}
                  </div>

                  <div className="fm-lc-win-popover__splits">
                    <button
                      aria-pressed={layoutMode === "split-left"}
                      className="fm-lc-win-popover__split-btn"
                      type="button"
                      onClick={() => liveChartsUiStore.setSplitLayout("left")}
                    >
                      Split Left 50%
                    </button>
                    <button
                      aria-pressed={layoutMode === "split-right"}
                      className="fm-lc-win-popover__split-btn"
                      type="button"
                      onClick={() => liveChartsUiStore.setSplitLayout("right")}
                    >
                      Split Right 50%
                    </button>
                  </div>

                  <div className="fm-lc-win-popover__presets">
                    <button
                      className="fm-lc-win-popover__preset-btn"
                      type="button"
                      onClick={() => liveChartsUiStore.applyStudioPreset("all4")}
                    >
                      All 2×2
                    </button>
                    <button
                      className="fm-lc-win-popover__preset-btn"
                      type="button"
                      onClick={() => liveChartsUiStore.applyStudioPreset("hero")}
                    >
                      Hero 1+2
                    </button>
                  </div>
                </PopoverContent>
              </Popover>
            </div>
          ) : null}

          <Separator
            className="fm-lc-float-toolbar__sep"
            orientation="vertical"
          />

          {/* Group 4: Stream, Sample Window, Stage Markers, Fit All & Export */}
          <div
            aria-label="Stream and view actions"
            className="fm-lc-float-toolbar__group"
            role="group"
          >
            {!isSpecialView && onRangeChange ? (
              <div className="fm-lc-float-toolbar__select">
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
                <ToolbarTooltip content="Toggle study stage markers">
                  <button
                    aria-label="Toggle study stage markers"
                    aria-pressed={stageMarkersEnabled}
                    className="fm-lc-tb-btn fm-lc-tb-btn--icon"
                    title="Show study stage ribbon and boundary hairlines"
                    type="button"
                    onClick={() => liveChartsUiStore.toggleStageMarkers()}
                  >
                    <Flag aria-hidden="true" data-icon="" size={ICON_SIZE} />
                  </button>
                </ToolbarTooltip>

                <ToolbarTooltip content="Toggle overview brush minimap">
                  <button
                    aria-label="Toggle overview brush minimap"
                    aria-pressed={brushEnabled}
                    className="fm-lc-tb-btn fm-lc-tb-btn--icon"
                    title="Toggle synchronized X-axis overview minimap brush"
                    type="button"
                    onClick={() => liveChartsUiStore.toggleBrushEnabled()}
                  >
                    <SlidersHorizontal
                      aria-hidden="true"
                      data-icon=""
                      size={ICON_SIZE}
                    />
                  </button>
                </ToolbarTooltip>
              </>
            ) : null}

            <ToolbarTooltip content="Fit all axes (double-click any chart)">
              <Button
                aria-label="Fit"
                className="fm-lc-tb-btn fm-lc-tb-btn--icon"
                disabled={!hasVisibleSamples}
                size="icon"
                title="Reset X/Y zoom and server range (double-click any chart)"
                type="button"
                variant="ghost"
                onClick={onFit}
              >
                <Crosshair aria-hidden="true" data-icon="" size={ICON_SIZE} />
              </Button>
            </ToolbarTooltip>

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

            <ToolbarTooltip
              content={
                isFollowing
                  ? "Pause chart updates; the simulation continues"
                  : "Resume following live chart updates"
              }
            >
              <Button
                aria-label={isFollowing ? "Pause" : "Follow"}
                className="fm-lc-tb-btn fm-lc-tb-follow fm-live-charts__follow"
                data-following={isFollowing ? "true" : "false"}
                size="sm"
                title={
                  isFollowing
                    ? "Pause chart updates; the simulation continues"
                    : "Resume following live chart updates"
                }
                type="button"
                variant={isFollowing ? "ghost" : "primary"}
                onClick={onToggleFollow}
              >
                {isFollowing ? (
                  <span aria-hidden="true" className="fm-lc-dot fm-lc-dot--live" />
                ) : (
                  <Play aria-hidden="true" data-icon="inline-start" size={12} />
                )}
                <span>{isFollowing ? "Live" : "Follow"}</span>
              </Button>
            </ToolbarTooltip>

            <DropdownMenu modal={false}>
              <ToolbarTooltip content="Export CSV/TSV/PNG or hand off to Quick Chart / FFT">
                <DropdownMenuTrigger asChild>
                  <Button
                    aria-label="Export and analysis handoff"
                    className="fm-lc-tb-btn"
                    disabled={!hasVisibleSamples}
                    size="sm"
                    title="Export CSV/TSV/PNG or hand off to Quick Chart / FFT"
                    type="button"
                    variant="ghost"
                  >
                    <Download
                      aria-hidden="true"
                      data-icon="inline-start"
                      size={ICON_SIZE}
                    />
                    <span className="fm-lc-hide-md">Export</span>
                    <ChevronDown
                      aria-hidden="true"
                      className="fm-lc-tb-btn__chevron"
                      data-icon="inline-end"
                      size={11}
                    />
                  </Button>
                </DropdownMenuTrigger>
              </ToolbarTooltip>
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
                        <Pin aria-hidden="true" data-icon="" size={13} />
                        <span>Pin to Quick Chart</span>
                      </DropdownMenuItem>
                    ) : null}
                    {onSendWindowToFft ? (
                      <DropdownMenuItem onSelect={handleSendFft}>
                        <Sparkles aria-hidden="true" data-icon="" size={13} />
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
      </div>
    </TooltipProvider>
  );
}
