"use client";

import type { EChartsOption } from "echarts";
import { Activity } from "lucide-react";
import { useCallback, useMemo, type JSX } from "react";

import {
  minMaxFinite,
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  formatParametricNumber,
  type ExtractedCoupledHysteresisStrip,
  type ParametricHysteresisObservable,
} from "./parametricWorkbenchModel";

export interface CoupledHysteresisStripCardProps {
  readonly strip: ExtractedCoupledHysteresisStrip;
  readonly observable: ParametricHysteresisObservable;
  readonly onObservableChange: (observable: ParametricHysteresisObservable) => void;
  readonly activeCaseIndex: number;
  readonly onSelectCaseIndex: (caseIndex: number) => void;
}

const OBSERVABLE_OPTIONS: readonly {
  readonly label: string;
  readonly value: ParametricHysteresisObservable;
}[] = [
  { label: "⟨mₓ⟩", value: "mx" },
  { label: "⟨mᵧ⟩", value: "my" },
  { label: "⟨m_z⟩", value: "mz" },
  { label: "E_total", value: "e_total_j" },
];

/**
 * Coupled equilibrium hysteresis / energy strip aligned on the exact same sweep
 * axis `B` and scan order as `ParametricBranchChartCard`.
 * Strictly ONE `ScientificEChart` per card.
 */
export function CoupledHysteresisStripCard({
  strip,
  observable,
  onObservableChange,
  activeCaseIndex,
  onSelectCaseIndex,
}: CoupledHysteresisStripCardProps): JSX.Element {
  const hasFinite = strip.valueRange !== null;
  const xExtent = useMemo(
    () => minMaxFinite(strip.xCoordsDisplay),
    [strip.xCoordsDisplay],
  );
  const activePos = strip.caseIndices.indexOf(activeCaseIndex);
  const activeXDisplay =
    activePos >= 0 ? (strip.xCoordsDisplay[activePos] ?? null) : null;

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      const targetCase = strip.caseIndices[params.dataIndex];
      if (targetCase !== undefined) {
        onSelectCaseIndex(targetCase);
      }
    },
    [onSelectCaseIndex, strip.caseIndices],
  );

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      if (!hasFinite) {
        return { animation: false, backgroundColor: "transparent" };
      }

      const seriesColor =
        observable === "mx"
          ? palette.axisX
          : observable === "my"
            ? palette.axisY
            : observable === "mz"
              ? palette.axisZ
              : palette.accent;

      const markLines: Array<Record<string, unknown>> =
        strip.switchingBoundaryMarkers
          .filter((m) => Number.isFinite(m.xMidDisplay))
          .map((m) => ({
            xAxis: m.xMidDisplay,
            lineStyle: {
              color: m.antiparallelTriggered ? palette.danger : palette.warning,
              type: "dashed",
              width: 1.25,
            },
            label: { show: false },
          }));

      if (activeXDisplay !== null && Number.isFinite(activeXDisplay)) {
        markLines.push({
          xAxis: activeXDisplay,
          lineStyle: {
            color: palette.accent,
            type: "solid",
            width: 1.5,
          },
          label: {
            formatter: `case ${activeCaseIndex}`,
            color: palette.accentText,
            fontFamily: palette.monoFontFamily,
            fontSize: 10,
            position: "insideEndTop",
          },
        });
      }

      const data = strip.xCoordsDisplay.map((xVal, idx) => {
        const yVal = strip.values[idx] ?? null;
        if (yVal === null) return { value: [xVal, null] };
        const isCurrent = strip.caseIndices[idx] === activeCaseIndex;
        return {
          value: [xVal, yVal],
          symbolSize: isCurrent ? 9 : 5,
          itemStyle: {
            color: isCurrent ? palette.danger : seriesColor,
            borderColor: isCurrent ? palette.textPrimary : seriesColor,
            borderWidth: isCurrent ? 2 : 1,
          },
        };
      });

      const yAxisLabel =
        strip.unit === "1" ? strip.label : `${strip.label} (${strip.unit})`;

      return {
        animation: false,
        backgroundColor: "transparent",
        grid: { left: 60, right: 20, top: 18, bottom: 38 },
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
            const p = raw as { dataIndex?: number };
            if (typeof p.dataIndex !== "number") return "";
            const ci = strip.caseIndices[p.dataIndex];
            const xVal = strip.xCoordsDisplay[p.dataIndex];
            const yVal = strip.values[p.dataIndex];
            if (ci === undefined || xVal === undefined || yVal == null) return "";
            return [
              `<strong>case ${ci}</strong>`,
              `${strip.xAxisName} = ${formatParametricNumber(xVal, 2, strip.xAxisDisplayUnit)}`,
              `${strip.label} = ${formatParametricNumber(yVal, 3, strip.unit === "1" ? undefined : strip.unit)}`,
            ].join("<br/>");
          },
        },
        xAxis: {
          type: "value",
          inverse: strip.isStrictDescending,
          ...(xExtent && xExtent.max > xExtent.min ? { min: xExtent.min, max: xExtent.max } : {}),
          name: `${strip.xAxisName} (${strip.xAxisDisplayUnit})`,
          nameLocation: "middle",
          nameGap: 24,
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
          splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
        },
        yAxis: {
          type: "value",
          scale: observable === "e_total_j",
          ...(observable !== "e_total_j" ? { min: -1.05, max: 1.05 } : {}),
          name: yAxisLabel,
          nameLocation: "middle",
          nameGap: 44,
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
          splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
        },
        series: [
          {
            name: strip.label,
            type: "line",
            connectNulls: false,
            showSymbol: true,
            lineStyle: { width: 1.75, color: seriesColor },
            itemStyle: { color: seriesColor },
            data,
            ...(markLines.length > 0
              ? {
                  markLine: {
                    silent: true,
                    symbol: "none",
                    data: markLines,
                  },
                }
              : {}),
          },
        ],
      };
    },
    [activeCaseIndex, activeXDisplay, hasFinite, observable, strip, xExtent],
  );

  return (
    <article
      aria-label="Coupled equilibrium hysteresis strip card"
      className="fm-analysis-plots__panel fm-parametric-card"
      data-slot="parametric-hysteresis-strip-card"
    >
      <header className="fm-analysis-plots__header fm-parametric-card__header">
        <div className="fm-parametric-card__title-wrap">
          <Activity size={14} aria-hidden="true" data-icon />
          <h3>Coupled Equilibrium Strip · {strip.label}({strip.xAxisName})</h3>
        </div>
        <div className="fm-parametric-card__controls">
          <SegmentedControl
            aria-label="Coupled equilibrium observable"
            columns={4}
            options={OBSERVABLE_OPTIONS}
            value={observable}
            onValueChange={onObservableChange}
          />
        </div>
      </header>

      <div className="fm-analysis-plots__chart-frame fm-parametric-card__chart fm-parametric-card__chart--strip">
        <ScientificEChart
          ariaLabel={`Coupled equilibrium ${strip.label} versus ${strip.xAxisName}`}
          emptyMessage={hasFinite ? undefined : "No finite equilibrium observable values available."}
          height={180}
          optionBuilder={optionBuilder}
          onPointSelect={handlePointSelect}
        />
      </div>
    </article>
  );
}
