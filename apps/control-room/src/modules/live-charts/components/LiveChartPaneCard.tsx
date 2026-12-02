"use client";

import { useMemo } from "react";
import { Maximize2, Minimize2 } from "lucide-react";

import type { ChartDataPresentationState } from "@/shared/analysis-charts/chartPresentationState";
import type { ChartExportRequest } from "@/shared/analysis-charts/chartExport";
import type {
  ChartAxisDomain,
  ChartAxisRangeChangePayload,
  ChartAxisSlot,
  ChartDeltaCursors,
  ChartPointSelectionPayload,
  ChartRenderModel,
  ChartStageMarker,
} from "@/shared/analysis-charts/chartRenderer";
import type { ChartColorName } from "@/shared/analysis-charts/fullmagChartTokens";
import type { InteractiveChartSurfaceIdentity } from "@/shared/analysis-charts/interactiveChartModel";
import { InteractiveChartSurface } from "@/shared/analysis-charts/InteractiveChartSurface";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import { convertFieldOrFluxValue } from "@/shared/domain/analysis/chartUnits";

import {
  buildLiveChartColorMap,
  canonicalLiveChartColumnKey,
  formatLiveScientificNumber,
  liveChartPhysicsSymbol,
} from "../liveChartsPresentation";
import {
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartPaneKey,
} from "../liveChartsUiStore";
import type { LiveChartPointDetails } from "../liveChartsViewTypes";
import { LiveChartAxesPopover } from "./LiveChartAxesPopover";

export interface LiveChartPaneCardProps {
  paneKey: LiveChartPaneKey;
  title: string;
  hero?: boolean;
  subtitleBadge?: string | null;
  allSeries: readonly ChartSeries[];
  visibleSeries: readonly ChartSeries[];
  selectedSeriesIds: readonly string[];
  dataExportModel: ChartRenderModel;
  surface: InteractiveChartSurfaceIdentity;
  presentation: ChartDataPresentationState;
  fitRequest: number;
  initialRange?: { fromValue: number; toValue: number } | null;
  requestedExportRequest?: ChartExportRequest | null;
  xAxisId: string;
  xAxisLabel: string;
  xExtent: readonly [number, number] | null;
  stageMarkers?: readonly ChartStageMarker[];
  deltaCursors?: ChartDeltaCursors | null;
  syncGroupId?: string;
  hideXLabels?: boolean;
  allowTwinY?: boolean;
  defaultRightKeys?: readonly string[];
  allowMagnitudeLock?: boolean;
  allowLogToggle?: boolean;
  unitCycleOptions?: readonly string[];
  staticUnitTag?: string | null;
  extraAction?: { label: string; title: string; onClick: () => void } | null;
  canExpand?: boolean;
  onSeriesChange: (ids: string[]) => void;
  /** Optional overview-mode per-series toggle/solo callback. */
  onToggleSeries?: (seriesId: string, solo: boolean) => void;
  onPointSelected: (
    seriesId: string,
    pointIndex: number,
    revision: string | number,
    details?: LiveChartPointDetails,
  ) => void;
  onRangeSelected: (fromSI: number, toSI: number) => void;
  onFit: () => void;
  onRequestedExportHandled: () => void;
  onRequestedExportFailed?: () => void;
}

const EMPHASIZED_KEYS = new Set([
  "mz",
  "e_total",
  "total",
  "max_torque_apm",
  "max_torque",
]);

function computeSeriesRange(
  series: readonly ChartSeries[],
  isLog: boolean,
): readonly [number, number] | null {
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  for (const entry of series) {
    for (const pt of entry.points) {
      if (!Number.isFinite(pt.y)) continue;
      if (isLog && pt.y <= 0) continue;
      if (pt.y < min) min = pt.y;
      if (pt.y > max) max = pt.y;
    }
  }
  return Number.isFinite(min) && Number.isFinite(max) ? [min, max] : null;
}

function toAxisDomain(
  domain: readonly [number, number] | null,
): ChartAxisDomain | null {
  if (!domain) return null;
  return { min: domain[0], max: domain[1] };
}

/**
 * Pure shadcn/ui Catppuccin Chart Card (`1px solid var(--fm-border-subtle)`,
 * flat card surface, ZERO outer drop shadows, ZERO glow).
 */
export function LiveChartPaneCard({
  allSeries,
  allowLogToggle = false,
  allowMagnitudeLock = false,
  allowTwinY = false,
  canExpand = true,
  dataExportModel,
  defaultRightKeys = [],
  deltaCursors = null,
  extraAction = null,
  fitRequest,
  hero = false,
  hideXLabels = false,
  initialRange = null,
  onFit,
  onPointSelected,
  onRangeSelected,
  onRequestedExportFailed,
  onRequestedExportHandled,
  onSeriesChange,
  onToggleSeries,
  paneKey,
  presentation,
  requestedExportRequest = null,
  selectedSeriesIds,
  stageMarkers,
  staticUnitTag = null,
  subtitleBadge = null,
  surface,
  syncGroupId = "live-charts-sync",
  title,
  unitCycleOptions,
  visibleSeries,
  xAxisId,
  xAxisLabel,
  xExtent,
}: LiveChartPaneCardProps) {
  const paneUi = useLiveChartsUiSelector((state) => state.panes[paneKey]);
  const hoveredSeriesId = useLiveChartsUiSelector((state) => state.hoveredSeriesId);
  const focusedPaneId = useLiveChartsUiSelector((state) => state.focusedPaneId);
  const xDomain = useLiveChartsUiSelector((state) => state.xDomain);
  const isExpanded = focusedPaneId === paneKey;
  const effectiveTwinY = allowTwinY && paneUi.twinY;

  const activeUnitOverride = paneUi.displayUnitOverride;

  // Apply explicit B = μ₀ H conversion only when user switches torque from A/m to mT/T.
  const displaySeries = useMemo(() => {
    if (!activeUnitOverride) return visibleSeries;
    const wantsFlux = activeUnitOverride === "mT" || activeUnitOverride === "T";
    if (!wantsFlux) return visibleSeries;
    return visibleSeries.map((entry) => {
      if (entry.unit !== "A/m" && entry.unit !== "kA/m" && entry.unit !== "mA/m") {
        return entry;
      }
      return {
        ...entry,
        points: entry.points.map((pt) => ({
          ...pt,
          y: convertFieldOrFluxValue(pt.y, entry.unit, "T"),
        })),
        unit: "T",
      };
    });
  }, [activeUnitOverride, visibleSeries]);

  const effectiveSurface = useMemo<InteractiveChartSurfaceIdentity>(() => {
    if (!activeUnitOverride) return surface;
    const displayUnits: Record<string, string> = {
      ...(surface.provenance.displayUnits ?? {}),
    };
    for (const entry of displaySeries) {
      displayUnits[`y:${entry.id}`] = activeUnitOverride;
    }
    return {
      ...surface,
      provenance: {
        ...surface.provenance,
        displayUnits,
      },
    };
  }, [activeUnitOverride, displaySeries, surface]);

  const colorMap = useMemo(() => buildLiveChartColorMap(allSeries), [allSeries]);

  const { emphasizedIds, seriesAxisMap, seriesColorMap, seriesSymbolLabels } =
    useMemo(() => {
      const axisMap: Record<string, ChartAxisSlot> = {};
      const colors: Record<string, ChartColorName> = {};
      const symbols: Record<string, string> = {};
      const emphasized: string[] = [];

      allSeries.forEach((entry) => {
        const key = canonicalLiveChartColumnKey(entry);
        const color = colorMap.get(entry.id)?.colorName ?? "blue";
        colors[entry.id] = color;
        const sym = liveChartPhysicsSymbol(entry);
        symbols[entry.id] = sym.plain;
        if (EMPHASIZED_KEYS.has(key) || sym.emphasized) {
          emphasized.push(entry.id);
        }
        if (effectiveTwinY) {
          const onRight =
            paneUi.rightSeriesIds.includes(entry.id) ||
            paneUi.rightSeriesIds.includes(key);
          axisMap[entry.id] = onRight ? 1 : 0;
        } else {
          axisMap[entry.id] = 0;
        }
      });
      return {
        emphasizedIds: emphasized,
        seriesAxisMap: effectiveTwinY ? axisMap : undefined,
        seriesColorMap: colors,
        seriesSymbolLabels: symbols,
      };
    }, [allSeries, colorMap, effectiveTwinY, paneUi.rightSeriesIds]);

  const y1Bounds = useMemo(() => {
    const leftSeries = effectiveTwinY
      ? displaySeries.filter((s) => (seriesAxisMap?.[s.id] ?? 0) === 0)
      : displaySeries;
    return computeSeriesRange(leftSeries, paneUi.yScale === "log");
  }, [displaySeries, effectiveTwinY, paneUi.yScale, seriesAxisMap]);

  const y2Bounds = useMemo(() => {
    if (!effectiveTwinY) return null;
    const rightSeries = displaySeries.filter((s) => seriesAxisMap?.[s.id] === 1);
    return computeSeriesRange(rightSeries, false);
  }, [displaySeries, effectiveTwinY, seriesAxisMap]);

  const isMagLocked =
    allowMagnitudeLock &&
    !paneUi.y1Auto &&
    paneUi.y1Domain !== null &&
    Math.abs(paneUi.y1Domain[0] - -1.08) < 0.05 &&
    Math.abs(paneUi.y1Domain[1] - 1.08) < 0.05;

  const paneHasHovered =
    hoveredSeriesId !== null &&
    allSeries.some((entry) => entry.id === hoveredSeriesId);

  const visibleSet = useMemo(
    () => new Set(visibleSeries.map((entry) => entry.id)),
    [visibleSeries],
  );
  const selectedSet = useMemo(() => new Set(selectedSeriesIds), [selectedSeriesIds]);
  const revision =
    displaySeries.find((item) => item.dataRevision != null)?.dataRevision ??
    presentationRevision(presentation);

  const handleChipClick = (entry: ChartSeries, shiftKey: boolean) => {
    const colKey = canonicalLiveChartColumnKey(entry);
    const isCurrentlyVisible = visibleSet.has(entry.id);
    if (effectiveTwinY && !shiftKey && isCurrentlyVisible) {
      liveChartsUiStore.toggleSeriesAxisAssignment(paneKey, colKey);
      return;
    }
    if (onToggleSeries) {
      onToggleSeries(entry.id, shiftKey);
      return;
    }
    if (shiftKey) {
      const next =
        selectedSet.size === 1 && selectedSet.has(entry.id)
          ? allSeries.map((item) => item.id)
          : [entry.id];
      onSeriesChange(next);
      return;
    }
    const next = selectedSet.has(entry.id)
      ? selectedSeriesIds.filter((id) => id !== entry.id)
      : [...selectedSeriesIds, entry.id];
    onSeriesChange(next);
  };

  const handleAxisRangeChange = (payload: ChartAxisRangeChangePayload) => {
    if (payload.axis === "x") {
      liveChartsUiStore.setXDomain([payload.min, payload.max]);
      onRangeSelected(payload.min, payload.max);
    } else if (payload.axis === "y1") {
      liveChartsUiStore.updatePane(paneKey, () => ({
        y1Auto: false,
        y1Domain: [payload.min, payload.max],
      }));
    } else if (payload.axis === "y2") {
      liveChartsUiStore.updatePane(paneKey, () => ({
        y2Auto: false,
        y2Domain: [payload.min, payload.max],
      }));
    }
  };

  const handleResetZoom = (axis: "all" | "x" | "y1" | "y2") => {
    if (axis === "y1") {
      liveChartsUiStore.updatePane(paneKey, () => ({
        y1Auto: true,
        y1Domain: null,
      }));
    } else if (axis === "y2") {
      liveChartsUiStore.updatePane(paneKey, () => ({
        y2Auto: true,
        y2Domain: null,
      }));
    } else {
      onFit();
    }
  };

  const handleCursorChange = (cursor: "a" | "b", xSI: number) => {
    if (!xExtent || xExtent[1] <= xExtent[0]) return;
    const frac = Math.max(
      0,
      Math.min(1, (xSI - xExtent[0]) / (xExtent[1] - xExtent[0])),
    );
    const cur = liveChartsUiStore.getSnapshot();
    if (cursor === "a") {
      liveChartsUiStore.setDeltaCursors(frac, cur.cursorBFrac);
    } else {
      liveChartsUiStore.setDeltaCursors(cur.cursorAFrac, frac);
    }
  };

  const handlePointClick = (pt: ChartPointSelectionPayload) => {
    const rev = revision ?? 0;
    onPointSelected(pt.seriesId, pt.pointIndex, rev, {
      seriesLabel: pt.seriesLabel,
      stageLabel: pt.stageLabel ?? null,
      unit: pt.unit,
      xSI: pt.xSI,
      xUnit: pt.xUnit,
      ySI: pt.ySI,
    });
  };

  const handleCycleUnit = () => {
    if (!unitCycleOptions || unitCycleOptions.length < 2) return;
    const current = activeUnitOverride ?? unitCycleOptions[0]!;
    const idx = unitCycleOptions.indexOf(current);
    const next = unitCycleOptions[(idx + 1) % unitCycleOptions.length]!;
    liveChartsUiStore.updatePane(paneKey, () => ({ displayUnitOverride: next }));
  };

  const activeUnitLabel =
    activeUnitOverride ?? (unitCycleOptions ? unitCycleOptions[0] : null);

  return (
    <article
      aria-label={title}
      className="fm-lc-pane"
      data-hero={hero ? "true" : undefined}
      data-pane-key={paneKey}
    >
      <div className="fm-lc-pane__head">
        <div className="fm-lc-pane__title-wrap">
          <h3 className="fm-lc-pane__title">{title}</h3>
          {subtitleBadge ? (
            <span className="fm-lc-pane__badge tabular-nums">{subtitleBadge}</span>
          ) : null}

          <div
            aria-label={`${title} series`}
            className="fm-lc-pane__legend"
            role="group"
          >
            {allSeries.map((entry) => {
              const visible = visibleSet.has(entry.id);
              const sym = liveChartPhysicsSymbol(entry);
              const colorName = colorMap.get(entry.id)?.colorName ?? "blue";
              const onY2 = effectiveTwinY && seriesAxisMap?.[entry.id] === 1;
              const isDimmed = paneHasHovered && hoveredSeriesId !== entry.id;
              const displayMatch =
                displaySeries.find((s) => s.id === entry.id) ?? entry;
              const latestY = displayMatch.points.at(-1)?.y ?? Number.NaN;
              const formattedLatest = formatLiveScientificNumber(
                latestY,
                displayMatch.unit,
                activeUnitOverride,
              );
              const chipTitle = effectiveTwinY
                ? `Click to move ${sym.plain} between Y1 and Y2 · Shift+click to solo`
                : `Hover to isolate · Click to toggle ${sym.plain} · Shift+click to solo`;
              return (
                <button
                  key={entry.id}
                  aria-label={`${entry.label || sym.plain}, unit ${entry.unit || "dimensionless"}, latest ${formattedLatest}. ${visible ? "Selected" : "Hidden"}.`}
                  aria-pressed={visible}
                  className="fm-lc-leg-chip tabular-nums"
                  data-dim={isDimmed ? "true" : undefined}
                  data-hidden={!visible ? "true" : undefined}
                  title={chipTitle}
                  type="button"
                  onClick={(event) => handleChipClick(entry, event.shiftKey)}
                  onMouseEnter={() => liveChartsUiStore.setHoveredSeriesId(entry.id)}
                  onMouseLeave={() => liveChartsUiStore.setHoveredSeriesId(null)}
                >
                  <span
                    aria-hidden="true"
                    className={`fm-lc-swatch fm-lc-swatch--${colorName}`}
                  />
                  <span className="fm-live-charts__sym">
                    {sym.prefix ?? ""}
                    {sym.base}
                    {sym.sub ? <sub>{sym.sub}</sub> : null}
                    {sym.suffix ?? ""}
                  </span>
                  <span className="fm-lc-leg-val">{formattedLatest}</span>
                  {effectiveTwinY && visible ? (
                    <span
                      className="fm-lc-axis-badge"
                      data-axis={onY2 ? "R" : "L"}
                    >
                      {onY2 ? "Y2" : "Y1"}
                    </span>
                  ) : null}
                </button>
              );
            })}
          </div>
        </div>

        <div className="fm-lc-pane__actions">
          {allowTwinY ? (
            <button
              aria-pressed={paneUi.twinY}
              className="fm-lc-mini-pill"
              title="Toggle Twin Y-axis (Y1 left + Y2 right for independent scales)"
              type="button"
              onClick={() =>
                liveChartsUiStore.togglePaneTwinY(paneKey, defaultRightKeys)
              }
            >
              Twin Y
            </button>
          ) : null}

          {allowMagnitudeLock ? (
            <button
              aria-pressed={isMagLocked}
              className="fm-lc-mini-pill"
              title="Toggle fixed ±1 range vs Auto Y"
              type="button"
              onClick={() =>
                liveChartsUiStore.updatePane(paneKey, () =>
                  isMagLocked
                    ? { y1Auto: true, y1Domain: null }
                    : { y1Auto: false, y1Domain: [-1.08, 1.08] },
                )
              }
            >
              ±1 Lock
            </button>
          ) : null}

          {allowLogToggle ? (
            <button
              aria-pressed={paneUi.yScale === "log"}
              className="fm-lc-mini-pill"
              title="Toggle logarithmic Y axis"
              type="button"
              onClick={() =>
                liveChartsUiStore.updatePane(paneKey, (current) => ({
                  yScale: current.yScale === "log" ? "linear" : "log",
                }))
              }
            >
              Log Y
            </button>
          ) : null}

          {unitCycleOptions && activeUnitLabel ? (
            <button
              aria-label={`Switch ${title} display unit`}
              className="fm-lc-mini-pill"
              title={`Switch display unit (${unitCycleOptions.join(" / ")})`}
              type="button"
              onClick={handleCycleUnit}
            >
              [{activeUnitLabel}]
            </button>
          ) : staticUnitTag ? (
            <span className="fm-lc-mini-pill fm-lc-mini-pill--static">
              [{staticUnitTag}]
            </span>
          ) : null}

          {extraAction ? (
            <button
              className="fm-lc-mini-pill"
              title={extraAction.title}
              type="button"
              onClick={extraAction.onClick}
            >
              {extraAction.label}
            </button>
          ) : null}

          <LiveChartAxesPopover
            allowTwinY={allowTwinY}
            defaultRightKeys={defaultRightKeys}
            paneKey={paneKey}
            paneTitle={title}
            xAxisId={xAxisId}
            xExtent={xExtent}
            y1CurrentBounds={y1Bounds}
            y2CurrentBounds={y2Bounds}
            onApplyXRange={onRangeSelected}
            onResetXRange={onFit}
          />

          {canExpand ? (
            <button
              aria-label={isExpanded ? `Restore ${title} pane` : `Expand ${title} pane`}
              aria-pressed={isExpanded}
              className="fm-lc-mini-pill"
              title={isExpanded ? "Restore multi-pane layout" : "Expand pane"}
              type="button"
              onClick={() => liveChartsUiStore.toggleFocusedPane(paneKey)}
            >
              {isExpanded ? (
                <Minimize2 aria-hidden="true" size={11} />
              ) : (
                <Maximize2 aria-hidden="true" size={11} />
              )}
            </button>
          ) : null}
        </div>
      </div>

      <div className="fm-lc-pane__body">
        <InteractiveChartSurface
          allSeries={allSeries}
          dataExportModel={dataExportModel}
          deltaCursors={deltaCursors}
          emphasizedSeriesIds={emphasizedIds}
          enableBoxZoom={true}
          fitRequest={fitRequest}
          hideExportControls={true}
          hideXLabels={hideXLabels}
          highlightedSeriesId={hoveredSeriesId}
          initialRange={initialRange}
          presentation={presentation}
          requestedExportRequest={requestedExportRequest}
          series={displaySeries}
          seriesAxisMap={seriesAxisMap}
          seriesColorMap={seriesColorMap}
          seriesSymbolLabels={seriesSymbolLabels}
          singleSeriesAreaFill={true}
          stageMarkers={stageMarkers}
          surface={effectiveSurface}
          syncGroupId={syncGroupId}
          twinY={effectiveTwinY}
          xAxisLabel={xAxisLabel}
          xDomain={toAxisDomain(xDomain)}
          y1Domain={paneUi.y1Auto ? null : toAxisDomain(paneUi.y1Domain)}
          y2Domain={
            !effectiveTwinY || paneUi.y2Auto ? null : toAxisDomain(paneUi.y2Domain)
          }
          yScale={paneUi.yScale}
          onAxisRangeChange={handleAxisRangeChange}
          onCursorChange={handleCursorChange}
          onPointClick={handlePointClick}
          onRangeSelected={(fromSI, toSI) => {
            liveChartsUiStore.setXDomain([fromSI, toSI]);
            onRangeSelected(fromSI, toSI);
          }}
          onRequestedExportFailed={onRequestedExportFailed}
          onRequestedExportHandled={onRequestedExportHandled}
          onResetZoom={handleResetZoom}
        />
      </div>
    </article>
  );
}

function presentationRevision(
  presentation: ChartDataPresentationState,
): string | number | null {
  switch (presentation.kind) {
    case "ready":
      return presentation.revision;
    case "refreshing":
    case "stale":
    case "paused":
      return presentation.visibleRevision;
    case "empty":
      return presentation.revision;
    default:
      return null;
  }
}
