"use client";

import type { EChartsOption } from "echarts";
import { Grid3X3 } from "lucide-react";
import { useCallback, useMemo, type JSX } from "react";

import {
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import {
  formatParametricNumber,
  type Extracted2DParametricMap,
  type Parametric2DMetric,
  type ParametricPointSelection,
} from "./parametricWorkbenchModel";

export interface Parametric2DHeatmapCardProps {
  readonly mapData: Extracted2DParametricMap;
  readonly metric: Parametric2DMetric;
  readonly onMetricChange: (metric: Parametric2DMetric) => void;
  readonly branchOrModeIndex: number;
  readonly branchOptions: readonly number[];
  readonly useTrackedBranches: boolean;
  readonly onBranchOrModeChange: (id: number) => void;
  readonly selectedPoint: ParametricPointSelection | null;
  readonly onSelectCell: (selection: ParametricPointSelection) => void;
}

const METRIC_OPTIONS: readonly { readonly value: Parametric2DMetric; readonly label: string }[] = [
  { value: "freq_ghz", label: "f (GHz)" },
  { value: "eta_fmr", label: "η_FMR" },
  { value: "bls_intensity", label: "BLS" },
  { value: "ipr", label: "IPR" },
];

/**
 * 2D Parametric Sheet Heatmap Card (`f(B, k)` / `η(B, k)`).
 * Strictly ONE `ScientificEChart` per card with crosshair cursor and local slicing.
 */
export function Parametric2DHeatmapCard({
  mapData,
  metric,
  onMetricChange,
  branchOrModeIndex,
  branchOptions,
  useTrackedBranches,
  onBranchOrModeChange,
  selectedPoint,
  onSelectCell,
}: Parametric2DHeatmapCardProps): JSX.Element {
  const hasFiniteData = mapData.valueRange !== null;

  const cellByIndex = useMemo(() => mapData.cells, [mapData.cells]);

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      if (params.seriesIndex !== 0) return;
      const cell = cellByIndex[params.dataIndex];
      if (!cell || !Number.isFinite(cell.freqHz)) return;
      onSelectCell({
        caseIndex: cell.caseIndex,
        kIndex: cell.kIndex,
        modeIndex: cell.modeIndex,
        branchId: cell.branchId,
        freqHz: cell.freqHz,
        fieldRetained: cell.fieldRetained,
      });
    },
    [cellByIndex, onSelectCell],
  );

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      if (!hasFiniteData || !mapData.valueRange) {
        return { animation: false, backgroundColor: "transparent" };
      }
      const { min, max } = mapData.valueRange;
      const safeMax = max > min ? max : min + 1;

      const selectedXIdx = selectedPoint
        ? mapData.caseIndices.indexOf(selectedPoint.caseIndex)
        : -1;
      const selectedYIdx = selectedPoint
        ? mapData.kIndices.indexOf(selectedPoint.kIndex)
        : -1;

      return {
        animation: false,
        backgroundColor: "transparent",
        grid: { left: 60, right: 64, top: 18, bottom: 44 },
        tooltip: {
          trigger: "item",
          axisPointer: {
            type: "cross",
            lineStyle: { color: palette.accent, type: "dashed" },
            crossStyle: { color: palette.accent, type: "dashed" },
          },
          backgroundColor: palette.tooltipBackground,
          borderColor: palette.borderControl,
          borderWidth: 1,
          textStyle: {
            color: palette.textPrimary,
            fontFamily: palette.fontFamily,
            fontSize: 11,
          },
          formatter: (raw: unknown) => {
            const p = raw as { dataIndex?: number; seriesIndex?: number };
            if (p.seriesIndex !== 0 || typeof p.dataIndex !== "number") return "";
            const cell = cellByIndex[p.dataIndex];
            if (!cell) return "";
            const valStr =
              cell.value === null
                ? "unsolved (NaN)"
                : formatParametricNumber(
                    cell.value,
                    3,
                    mapData.metricUnit === "1" ? undefined : mapData.metricUnit,
                  );
            return [
              `<strong>${useTrackedBranches ? `Branch ${cell.branchId}` : `Mode ${cell.modeIndex}`}</strong>`,
              `${mapData.xAxisName} = ${mapData.xLabels[cell.xIdx]} ${mapData.xAxisDisplayUnit}`,
              `k = ${mapData.yLabels[cell.yIdx]} ${mapData.yAxisDisplayUnit}`,
              `${mapData.metricLabel} = ${valStr}`,
            ].join("<br/>");
          },
        },
        xAxis: {
          type: "category",
          data: [...mapData.xLabels],
          name: `${mapData.xAxisName} (${mapData.xAxisDisplayUnit})`,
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
            fontSize: 10,
          },
          axisLine: { lineStyle: { color: palette.borderControl } },
          splitArea: { show: false },
        },
        yAxis: {
          type: "category",
          data: [...mapData.yLabels],
          name: `${mapData.yAxisName} (${mapData.yAxisDisplayUnit})`,
          nameLocation: "middle",
          nameGap: 42,
          nameTextStyle: {
            color: palette.textMuted,
            fontFamily: palette.symbolFontFamily,
            fontStyle: "italic",
          },
          axisLabel: {
            color: palette.textMuted,
            fontFamily: palette.monoFontFamily,
            fontSize: 10,
          },
          axisLine: { lineStyle: { color: palette.borderControl } },
          splitArea: { show: false },
        },
        visualMap: {
          min,
          max: safeMax,
          calculable: false,
          orient: "vertical",
          right: 6,
          top: "middle",
          itemHeight: 140,
          itemWidth: 10,
          textStyle: {
            color: palette.textMuted,
            fontFamily: palette.monoFontFamily,
            fontSize: 10,
          },
          inRange: {
            color: [
              palette.fieldBackground,
              palette.info,
              palette.accent,
              palette.warning,
              palette.danger,
            ],
          },
        },
        series: [
          {
            name: mapData.metricLabel,
            type: "heatmap",
            data: mapData.cells.map((cell) => [
              cell.xIdx,
              cell.yIdx,
              cell.value === null ? "-" : cell.value,
            ]),
            emphasis: {
              itemStyle: {
                borderColor: palette.textPrimary,
                borderWidth: 1.5,
              },
            },
          },
          ...(selectedXIdx >= 0 && selectedYIdx >= 0
            ? [
                {
                  name: "Selected cursor",
                  type: "scatter" as const,
                  symbol: "emptyCircle",
                  symbolSize: 14,
                  silent: true,
                  itemStyle: {
                    color: palette.danger,
                    borderColor: palette.textPrimary,
                    borderWidth: 2,
                  },
                  data: [[selectedXIdx, selectedYIdx]],
                  z: 8,
                },
              ]
            : []),
        ],
      };
    },
    [cellByIndex, hasFiniteData, mapData, selectedPoint, useTrackedBranches],
  );

  return (
    <article
      aria-label="2D parametric dispersion heatmap card"
      className="fm-analysis-plots__panel fm-parametric-card"
      data-slot="parametric-2d-heatmap-card"
    >
      <header className="fm-analysis-plots__header fm-parametric-card__header">
        <div className="fm-parametric-card__title-wrap">
          <Grid3X3 size={14} aria-hidden="true" data-icon />
          <h3>
            2D Sheet ({mapData.xAxisName}, k) · {mapData.metricLabel}
          </h3>
        </div>
        <div className="fm-parametric-card__controls">
          <select
            aria-label="2D heatmap branch or mode"
            className="fm-analysis-plots__select"
            data-slot="parametric-2d-branch-select"
            value={branchOrModeIndex}
            onChange={(event) => onBranchOrModeChange(Number(event.target.value))}
          >
            {branchOptions.map((id) => (
              <option key={id} value={id}>
                {useTrackedBranches ? `Branch ${id}` : `Mode ${id}`}
              </option>
            ))}
          </select>
          <select
            aria-label="2D heatmap metric"
            className="fm-analysis-plots__select"
            data-slot="parametric-2d-metric-select"
            value={metric}
            onChange={(event) => onMetricChange(event.target.value as Parametric2DMetric)}
          >
            {METRIC_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
          {mapData.holonomyMarkers.length > 0 && (
            <Badge data-slot="holonomy-badge" variant="danger">
              {mapData.holonomyMarkers.length} holonomy
            </Badge>
          )}
        </div>
      </header>

      <div className="fm-analysis-plots__chart-frame fm-parametric-card__chart fm-parametric-card__chart--compact">
        <ScientificEChart
          ariaLabel={`2D ${mapData.metricLabel} heatmap over ${mapData.xAxisName} and k`}
          emptyMessage={hasFiniteData ? undefined : "No finite 2D sheet samples available."}
          height={250}
          optionBuilder={optionBuilder}
          onPointSelect={handlePointSelect}
        />
      </div>
    </article>
  );
}
