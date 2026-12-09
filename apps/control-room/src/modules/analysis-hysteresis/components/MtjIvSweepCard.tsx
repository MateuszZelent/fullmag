"use client";

import { useCallback, useMemo, useState, type JSX } from "react";
import type { EChartsOption } from "echarts";

import type {
  MtjBiasCurrentSweepPointSchema,
  MtjIvSweepPointSchema,
} from "@/kernel/api/apiTypes";
import {
  useMtjBiasCurrentSweepResource,
  useMtjIvSweepResource,
} from "@/kernel/resources/mtjAnalysisResources";
import {
  minMaxFinite,
  ScientificEChart,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

export type MtjIvSweepChartMode = "iv" | "ri" | "tmr";
export type MtjIvSweepSourceKind = "iv_sweep" | "bias_current";

export interface MtjIvSweepSummary {
  readonly pointCount: number;
  readonly maxBreakdownRatio: number;
  readonly breakdownState: "ok" | "warning" | "critical";
  readonly minResistanceOhm: number | null;
  readonly maxResistanceOhm: number | null;
  readonly maxTmr: number | null;
  readonly nonConvergedCount: number;
  readonly modeLabel: string;
}

const CHART_MODE_OPTIONS: readonly { label: string; value: MtjIvSweepChartMode }[] = [
  { label: "I(V)", value: "iv" },
  { label: "R(I)", value: "ri" },
  { label: "TMR(I)", value: "tmr" },
];

const SOURCE_OPTIONS: readonly { label: string; value: MtjIvSweepSourceKind }[] = [
  { label: "I-V Sweep", value: "iv_sweep" },
  { label: "Bias Current", value: "bias_current" },
];

export type MtjElectricalSweepPointLike =
  | MtjIvSweepPointSchema
  | MtjBiasCurrentSweepPointSchema;

interface NormalizedMtjElectricalPoint {
  readonly pointIndex: number;
  readonly voltageV: number;
  readonly currentA: number;
  readonly resistanceOhm: number;
  readonly tmr: number;
  readonly breakdownRatio: number;
  readonly converged: boolean;
  readonly modeLabel: string;
}

function normalizeMtjElectricalPoint(
  pt: MtjElectricalSweepPointLike,
): NormalizedMtjElectricalPoint {
  if ("v_mtj_mean_v" in pt) {
    return {
      pointIndex: pt.point_index,
      voltageV: pt.v_mtj_mean_v,
      currentA: pt.current_a,
      resistanceOhm: pt.mtj_resistance_ohm,
      tmr: pt.mtj_tmr,
      breakdownRatio: pt.mtj_breakdown_ratio,
      converged: pt.status === "converged",
      modeLabel: "bias_current",
    };
  }
  return {
    pointIndex: pt.point_index,
    voltageV: pt.mtj_voltage_v,
    currentA: pt.mtj_current_a,
    resistanceOhm: pt.mtj_resistance_ohm,
    tmr: pt.mtj_tmr,
    breakdownRatio: pt.mtj_breakdown_ratio,
    converged: pt.converged,
    modeLabel: pt.mode,
  };
}

export function summarizeMtjIvSweep(
  points: readonly MtjElectricalSweepPointLike[],
): MtjIvSweepSummary {
  if (points.length === 0) {
    return {
      pointCount: 0,
      maxBreakdownRatio: 0,
      breakdownState: "ok",
      minResistanceOhm: null,
      maxResistanceOhm: null,
      maxTmr: null,
      nonConvergedCount: 0,
      modeLabel: "—",
    };
  }

  let maxBreakdown = 0;
  let nonConvergedCount = 0;
  const resistances: number[] = [];
  const tmrs: number[] = [];
  let firstMode = "mtj_sweep";

  for (let i = 0; i < points.length; i += 1) {
    const pt = normalizeMtjElectricalPoint(points[i]!);
    if (i === 0 && pt.modeLabel) firstMode = pt.modeLabel;
    if (Number.isFinite(pt.breakdownRatio) && pt.breakdownRatio > maxBreakdown) {
      maxBreakdown = pt.breakdownRatio;
    }
    if (!pt.converged) nonConvergedCount += 1;
    if (Number.isFinite(pt.resistanceOhm)) resistances.push(pt.resistanceOhm);
    if (Number.isFinite(pt.tmr)) tmrs.push(pt.tmr);
  }

  const resistanceExtrema = minMaxFinite(resistances);
  const tmrExtrema = minMaxFinite(tmrs);
  const breakdownState: MtjIvSweepSummary["breakdownState"] =
    maxBreakdown >= 1.0 ? "critical" : maxBreakdown >= 0.8 ? "warning" : "ok";

  return {
    pointCount: points.length,
    maxBreakdownRatio: maxBreakdown,
    breakdownState,
    minResistanceOhm: resistanceExtrema?.min ?? null,
    maxResistanceOhm: resistanceExtrema?.max ?? null,
    maxTmr: tmrExtrema?.max ?? null,
    nonConvergedCount,
    modeLabel: firstMode,
  };
}

export function buildMtjIvSweepChartOption(
  points: readonly MtjElectricalSweepPointLike[],
  mode: MtjIvSweepChartMode,
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const accentColor = palette.series[0] ?? palette.accent;
  const secondaryColor = palette.series[2] ?? palette.success;
  const breakdownColor = palette.danger;

  const isIv = mode === "iv";
  const isRi = mode === "ri";
  const xAxisName = isIv ? "Voltage V [V]" : "Current I [A]";
  const yAxisName = isIv ? "Current I [A]" : isRi ? "Resistance R [Ω]" : "TMR [ratio]";

  const primaryData: [number, number][] = [];
  const breakdownWarningMarkers: { coord: [number, number]; name: string }[] = [];

  for (const rawPt of points) {
    const pt = normalizeMtjElectricalPoint(rawPt);
    const x = isIv ? pt.voltageV : pt.currentA;
    const y = isIv ? pt.currentA : isRi ? pt.resistanceOhm : pt.tmr;
    if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
    primaryData.push([x, y]);
    if (pt.breakdownRatio >= 0.8) {
      breakdownWarningMarkers.push({
        coord: [x, y],
        name: `Breakdown ratio ${(pt.breakdownRatio * 100).toFixed(1)}%`,
      });
    }
  }

  return {
    aria: { enabled: true, decal: { show: false } },
    animation: false,
    animationDurationUpdate: 0,
    backgroundColor: "transparent",
    grid: { left: 60, right: 20, top: 28, bottom: 42 },
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontSize: 11 },
    },
    xAxis: {
      type: "value",
      name: xAxisName,
      nameLocation: "middle",
      nameGap: 26,
      scale: true,
      axisLabel: { color: palette.textSecondary, fontSize: 10 },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
    },
    yAxis: {
      type: "value",
      name: yAxisName,
      scale: true,
      axisLabel: { color: palette.textSecondary, fontSize: 10 },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
    },
    series: [
      {
        id: `mtj-iv-sweep-${mode}`,
        name: yAxisName,
        type: "line",
        showSymbol: primaryData.length <= 64,
        symbolSize: 5,
        data: primaryData,
        lineStyle: { color: isRi ? secondaryColor : accentColor, width: 2 },
        itemStyle: { color: isRi ? secondaryColor : accentColor },
        markPoint:
          breakdownWarningMarkers.length > 0
            ? {
                symbol: "triangle",
                symbolSize: 12,
                itemStyle: { color: breakdownColor },
                data: breakdownWarningMarkers,
              }
            : { data: [] },
      },
    ],
  };
}

export interface MtjIvSweepCardProps {
  readonly stageId: string | null | undefined;
  readonly enabled?: boolean;
  readonly alwaysShowEmptyState?: boolean;
  readonly className?: string;
}

export function MtjIvSweepCard({
  stageId,
  enabled = true,
  alwaysShowEmptyState = false,
  className,
}: MtjIvSweepCardProps): JSX.Element | null {
  const inferredSource: MtjIvSweepSourceKind =
    stageId && /bias/i.test(stageId) ? "bias_current" : "iv_sweep";
  const [sourceOverride, setSourceOverride] = useState<MtjIvSweepSourceKind | null>(null);
  const [chartMode, setChartMode] = useState<MtjIvSweepChartMode>("iv");
  const activeSourceKind = sourceOverride ?? inferredSource;

  const ivResource = useMtjIvSweepResource(
    stageId,
    enabled && activeSourceKind === "iv_sweep",
  );
  const biasResource = useMtjBiasCurrentSweepResource(
    stageId,
    enabled && activeSourceKind === "bias_current",
  );

  const activeResource = activeSourceKind === "bias_current" ? biasResource : ivResource;
  const points = useMemo<readonly MtjElectricalSweepPointLike[]>(
    () => activeResource.data?.points ?? [],
    [activeResource.data?.points],
  );
  const summary = useMemo(() => summarizeMtjIvSweep(points), [points]);

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) =>
      buildMtjIvSweepChartOption(points, chartMode, palette),
    [chartMode, points],
  );

  const isLoading = activeResource.status === "loading";
  if (!enabled) return null;
  if (!alwaysShowEmptyState && points.length === 0 && !isLoading && !activeResource.error) {
    return null;
  }

  return (
    <section
      aria-label="MTJ I-V and bias current sweep"
      className={
        className ??
        "grid min-w-0 gap-3 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-3.5 shadow-none"
      }
    >
      <header className="flex min-w-0 flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
            MTJ Electrical Sweep
          </h3>
          <Badge variant="accent">
            {summary.pointCount} pts · {summary.modeLabel}
          </Badge>
          {summary.breakdownState !== "ok" ? (
            <Badge variant={summary.breakdownState === "critical" ? "danger" : "warning"}>
              V/V_bd {(summary.maxBreakdownRatio * 100).toFixed(1)}%
            </Badge>
          ) : null}
          {summary.nonConvergedCount > 0 ? (
            <Badge variant="warning">{summary.nonConvergedCount} non-converged</Badge>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <SegmentedControl<MtjIvSweepSourceKind>
            aria-label="MTJ electrical sweep source"
            columns={2}
            options={SOURCE_OPTIONS}
            value={activeSourceKind}
            onValueChange={(value) => setSourceOverride(value)}
          />
          <SegmentedControl<MtjIvSweepChartMode>
            aria-label="MTJ electrical chart quantity"
            columns={3}
            options={CHART_MODE_OPTIONS}
            value={chartMode}
            onValueChange={(value) => setChartMode(value)}
          />
        </div>
      </header>

      {activeResource.error ? (
        <p
          role="alert"
          className="m-0 rounded border border-[var(--fm-danger-border)] bg-[var(--fm-danger-soft)] px-3 py-2 text-fm-xs text-[var(--fm-danger-text)]"
        >
          Unable to load MTJ electrical sweep for stage {stageId ?? "—"}: {activeResource.error.message}
        </p>
      ) : null}

      {points.length > 0 ? (
        <>
          <div className="flex flex-wrap gap-3 text-fm-xs text-[var(--fm-text-secondary)]">
            {summary.minResistanceOhm != null && summary.maxResistanceOhm != null ? (
              <span>
                R: {summary.minResistanceOhm.toPrecision(4)} – {summary.maxResistanceOhm.toPrecision(4)} Ω
              </span>
            ) : null}
            {summary.maxTmr != null ? (
              <span>Max TMR: {(summary.maxTmr * 100).toFixed(2)}%</span>
            ) : null}
            <span>
              Max |V|/V_bd: {(summary.maxBreakdownRatio * 100).toFixed(1)}%
            </span>
          </div>
          <ScientificEChart
            ariaLabel={`MTJ ${chartMode.toUpperCase()} sweep chart (${summary.pointCount} points)`}
            height={230}
            optionBuilder={optionBuilder}
          />
        </>
      ) : isLoading ? (
        <p role="status" className="m-0 py-6 text-center text-fm-xs text-[var(--fm-text-muted)]">
          Loading MTJ electrical sweep data…
        </p>
      ) : (
        <p className="m-0 py-6 text-center text-fm-xs text-[var(--fm-text-muted)]">
          No MTJ electrical sweep points published for stage {stageId ?? "—"}.
        </p>
      )}
    </section>
  );
}
