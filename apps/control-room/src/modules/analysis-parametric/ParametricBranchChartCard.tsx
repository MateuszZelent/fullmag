"use client";

import type { EChartsOption } from "echarts";
import { AlertTriangle, GitBranch } from "lucide-react";
import { useCallback, useMemo, type JSX, type KeyboardEvent } from "react";

import {
  minMaxFinite,
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import {
  formatParametricNumber,
  type Extracted1DParametricSeries,
  type ParametricBranchSamplePoint,
  type ParametricColorEncoding,
  type ParametricPointSelection,
} from "./parametricWorkbenchModel";

export interface ParametricBranchChartCardProps {
  readonly extracted: Extracted1DParametricSeries;
  readonly colorEncoding: ParametricColorEncoding;
  readonly selectedPoint: ParametricPointSelection | null;
  readonly onSelectPoint: (selection: ParametricPointSelection) => void;
  readonly onStepBranch: (direction: -1 | 1) => void;
}

function resolvePointColorFromPalette(
  palette: ResolvedChartThemePalette,
  point: ParametricBranchSamplePoint,
  branchIdx: number,
  colorEncoding: ParametricColorEncoding,
  encodingRange: { readonly min: number; readonly max: number } | null,
): string {
  if (colorEncoding === "branch_id") {
    const idx = point.branchId >= 0 ? point.branchId : branchIdx;
    return palette.series[idx % palette.series.length] ?? palette.accent;
  }
  if (colorEncoding === "raw_mode_index") {
    return palette.series[point.modeIndex % palette.series.length] ?? palette.accent;
  }
  const val = point.encodingValue;
  if (val === null || !Number.isFinite(val) || !encodingRange) {
    return palette.textMuted;
  }
  const span = encodingRange.max - encodingRange.min;
  const t = span > 1e-12 ? Math.max(0, Math.min(1, (val - encodingRange.min) / span)) : 0.5;
  const stops = [
    palette.info,
    palette.accent,
    palette.live,
    palette.warning,
    palette.danger,
  ];
  const stopIndex = Math.min(stops.length - 1, Math.floor(t * stops.length));
  return stops[stopIndex] ?? palette.accent;
}

/**
 * 1D Parametric Branch Chart Card (`f(B)` or `f(k)`).
 * Contract (`frontend.md` §§9–11):
 * - Strictly ONE `ScientificEChart` per card.
 * - Preserves exact declared scan order (never sorts descending hysteresis scans ascending).
 * - Line continuity breaks cleanly (`connectNulls: false`) at SwitchingBoundary and NaN slots.
 * - Keyboard `ArrowLeft` / `ArrowRight` steps along the active tracked branch.
 */
export function ParametricBranchChartCard({
  extracted,
  colorEncoding,
  selectedPoint,
  onSelectPoint,
  onStepBranch,
}: ParametricBranchChartCardProps): JSX.Element {
  const hasPoints = extracted.series.some((s) => s.finitePointCount > 0);
  const xExtent = useMemo(
    () => minMaxFinite(extracted.xCoordsDisplay),
    [extracted.xCoordsDisplay],
  );

  // Map (seriesIndex, dataIndex) -> ParametricBranchSamplePoint for O(1) click lookup
  const pointLookup = useMemo(() => {
    return extracted.series.map((s) => s.points);
  }, [extracted.series]);

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      const seriesPoints = pointLookup[params.seriesIndex];
      const pt = seriesPoints?.[params.dataIndex] ?? null;
      if (!pt) return;
      onSelectPoint({
        caseIndex: pt.caseIndex,
        kIndex: pt.kIndex,
        modeIndex: pt.modeIndex,
        branchId: pt.branchId,
        freqHz: pt.freqHz,
        fieldRetained: pt.fieldRetained,
      });
    },
    [onSelectPoint, pointLookup],
  );

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLElement>) => {
      if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) {
        return;
      }
      if (event.key === "ArrowLeft") {
        event.preventDefault();
        onStepBranch(-1);
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        onStepBranch(1);
      }
    },
    [onStepBranch],
  );

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      if (!hasPoints) {
        return { animation: false, backgroundColor: "transparent" };
      }

      const boundaryMarkLines = extracted.switchingBoundaryMarkers
        .filter((m) => Number.isFinite(m.xMidDisplay))
        .map((m) => ({
          xAxis: m.xMidDisplay,
          lineStyle: {
            color: m.antiparallelTriggered ? palette.danger : palette.warning,
            type: "dashed" as const,
            width: 1.5,
          },
          label: {
            formatter: m.label,
            color: m.antiparallelTriggered ? palette.danger : palette.warning,
            fontSize: 10,
            fontFamily: palette.monoFontFamily,
            position: "insideEndTop" as const,
          },
        }));

      const echartsSeries = extracted.series.map((branch, bIdx) => {
        const baseColor =
          palette.series[(branch.branchId >= 0 ? branch.branchId : bIdx) % palette.series.length] ??
          palette.accent;

        const data = branch.points.map((pt) => {
          if (!pt) {
            return { value: [null, null] };
          }
          const isSelected =
            selectedPoint !== null &&
            selectedPoint.caseIndex === pt.caseIndex &&
            selectedPoint.kIndex === pt.kIndex &&
            selectedPoint.modeIndex === pt.modeIndex;
          const ptColor = resolvePointColorFromPalette(
            palette,
            pt,
            bIdx,
            colorEncoding,
            extracted.encodingRange,
          );
          return {
            value: [pt.xDisplay, pt.freqGHz],
            symbol: pt.fieldRetained ? "circle" : "emptyCircle",
            symbolSize: isSelected ? 11 : pt.fieldRetained ? 6 : 5,
            itemStyle: {
              color: isSelected ? palette.danger : ptColor,
              borderColor: isSelected ? palette.textPrimary : ptColor,
              borderWidth: isSelected ? 2 : 1.5,
              opacity: pt.fieldRetained ? 1 : 0.72,
            },
          };
        });

        return {
          id: branch.seriesId,
          name: branch.label,
          type: "line" as const,
          connectNulls: false,
          showSymbol: true,
          lineStyle: {
            width: 1.75,
            color: baseColor,
          },
          itemStyle: {
            color: baseColor,
          },
          data,
          ...(bIdx === 0 && boundaryMarkLines.length > 0
            ? {
                markLine: {
                  silent: true,
                  symbol: "none",
                  data: boundaryMarkLines,
                },
              }
            : {}),
        };
      });

      const xAxisLabel = `${extracted.xAxisName} (${extracted.xAxisDisplayUnit})`;
      return {
        animation: false,
        backgroundColor: "transparent",
        legend: {
          type: "scroll",
          top: 2,
          right: 12,
          textStyle: {
            color: palette.textSecondary,
            fontFamily: palette.fontFamily,
            fontSize: 11,
          },
        },
        grid: { left: 56, right: 20, top: 34, bottom: 40 },
        tooltip: {
          trigger: "item",
          backgroundColor: palette.tooltipBackground,
          borderColor: palette.borderControl,
          borderWidth: 1,
          textStyle: {
            color: palette.textPrimary,
            fontFamily: palette.fontFamily,
            fontSize: 11,
          },
          formatter: (raw: unknown) => {
            const p = raw as { seriesIndex?: number; dataIndex?: number };
            if (typeof p.seriesIndex !== "number" || typeof p.dataIndex !== "number") {
              return "";
            }
            const pt = pointLookup[p.seriesIndex]?.[p.dataIndex];
            if (!pt) return "";
            const lines = [
              `<strong>${extracted.series[p.seriesIndex]?.label ?? `Mode ${pt.modeIndex}`}</strong> (m=${pt.modeIndex}, case=${pt.caseIndex}, k=${pt.kIndex})`,
              `${extracted.xAxisName} = ${formatParametricNumber(pt.xDisplay, 2, extracted.xAxisDisplayUnit)}`,
              `f = ${formatParametricNumber(pt.freqGHz, 3, "GHz")}`,
            ];
            if (pt.etaFmr !== null) lines.push(`η_FMR = ${formatParametricNumber(pt.etaFmr, 3)}`);
            if (pt.blsIntensity !== null) lines.push(`BLS = ${formatParametricNumber(pt.blsIntensity, 3)}`);
            if (pt.ipr !== null) lines.push(`IPR = ${formatParametricNumber(pt.ipr, 2)}`);
            if (pt.overlapConfidence !== null) {
              lines.push(`Overlap = ${formatParametricNumber(pt.overlapConfidence, 3)}`);
            }
            lines.push(pt.fieldRetained ? "3D eigenmode field retained" : "3D field omitted by retention");
            return lines.join("<br/>");
          },
        },
        xAxis: {
          type: "value",
          inverse: extracted.isStrictDescending,
          ...(xExtent && xExtent.max > xExtent.min ? { min: xExtent.min, max: xExtent.max } : {}),
          name: xAxisLabel,
          nameLocation: "middle",
          nameGap: 26,
          nameTextStyle: {
            color: palette.textMuted,
            fontFamily: palette.symbolFontFamily,
            fontStyle: "italic",
          },
          axisLabel: {
            color: palette.textMuted,
            fontFamily: palette.monoFontFamily,
            fontSize: 11,
          },
          axisLine: { lineStyle: { color: palette.borderControl } },
          splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
        },
        yAxis: {
          type: "value",
          scale: true,
          name: "f (GHz)",
          nameLocation: "middle",
          nameGap: 38,
          nameTextStyle: {
            color: palette.textMuted,
            fontFamily: palette.symbolFontFamily,
            fontStyle: "italic",
          },
          axisLabel: {
            color: palette.textMuted,
            fontFamily: palette.monoFontFamily,
            fontSize: 11,
          },
          splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
        },
        series: echartsSeries,
      };
    },
    [colorEncoding, extracted, hasPoints, pointLookup, selectedPoint, xExtent],
  );

  const axisTitle =
    extracted.xAxis.kind === "k_axis"
      ? "Parametric Dispersion f(k)"
      : `Parametric Mode Branches f(${extracted.xAxisName})`;

  return (
    <article
      aria-label={`${axisTitle} chart card`}
      className="fm-analysis-plots__panel fm-parametric-card"
      data-slot="parametric-branch-chart-card"
      tabIndex={0}
      onKeyDown={handleKeyDown}
    >
      <header className="fm-analysis-plots__header fm-parametric-card__header">
        <div className="fm-parametric-card__title-wrap">
          <GitBranch size={14} aria-hidden="true" data-icon />
          <h3>{axisTitle}</h3>
          {extracted.isStrictDescending && (
            <Badge variant="secondary">Descending scan order</Badge>
          )}
        </div>
        <div className="fm-parametric-card__badges">
          {extracted.switchingBoundaryMarkers.length > 0 && (
            <Badge data-slot="switching-boundary-badge" variant="warning">
              {extracted.switchingBoundaryMarkers.length} Switching{" "}
              {extracted.switchingBoundaryMarkers.length === 1 ? "boundary" : "boundaries"}
            </Badge>
          )}
          {extracted.holonomyBadges.map((badge) => (
            <Badge
              key={`${badge.axis0Index}-${badge.kIndex}-${badge.kind}`}
              data-slot="holonomy-badge"
              title={badge.label}
              variant="danger"
            >
              <AlertTriangle size={11} aria-hidden="true" data-icon />
              {badge.label}
            </Badge>
          ))}
        </div>
      </header>

      <div className="fm-analysis-plots__chart-frame fm-parametric-card__chart">
        <ScientificEChart
          ariaLabel={`${axisTitle} plot`}
          emptyMessage={hasPoints ? undefined : "No finite eigenmode samples along this slice."}
          height={320}
          optionBuilder={optionBuilder}
          onPointSelect={handlePointSelect}
        />
      </div>
    </article>
  );
}
