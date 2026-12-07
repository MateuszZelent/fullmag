"use client";

import { useCallback, useMemo, useState, type JSX } from "react";
import type { EChartsOption } from "echarts";

import { useAnalysisContextSelector } from "@/kernel/analysis";
import type { MtjSpinDiodeSweepPointSchema } from "@/kernel/api/apiTypes";
import { useMtjRfFrequencySweepResource } from "@/kernel/resources/mtjAnalysisResources";
import {
  minMaxFinite,
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

export type SpinDiodeChannel = "rectified_v" | "sensitivity" | "resistance";

export interface SpinDiodeSummary {
  readonly pointCount: number;
  readonly peakAbsVoltageV: number;
  readonly peakFrequencyGHz: number | null;
  readonly peakSensitivityVPerW: number | null;
  readonly maxBreakdownRatio: number;
  readonly breakdownState: "ok" | "warning" | "critical";
}

const CHANNEL_OPTIONS: readonly { label: string; value: SpinDiodeChannel }[] = [
  { label: "V_dc(f)", value: "rectified_v" },
  { label: "S_dc [V/W]", value: "sensitivity" },
  { label: "R_avg(f) [Ω]", value: "resistance" },
];

export function summarizeSpinDiodeSpectrum(
  points: readonly MtjSpinDiodeSweepPointSchema[],
): SpinDiodeSummary {
  if (points.length === 0) {
    return {
      pointCount: 0,
      peakAbsVoltageV: 0,
      peakFrequencyGHz: null,
      peakSensitivityVPerW: null,
      maxBreakdownRatio: 0,
      breakdownState: "ok",
    };
  }

  let peakAbsV = -1;
  let peakFreqGHz: number | null = null;
  let maxBreakdown = 0;
  const sensitivities: number[] = [];

  for (const pt of points) {
    const absV = Math.abs(pt.spin_diode_rectified_voltage_v);
    if (Number.isFinite(absV) && absV > peakAbsV) {
      peakAbsV = absV;
      peakFreqGHz = Number.isFinite(pt.frequency_hz) ? pt.frequency_hz * 1e-9 : null;
    }
    if (Number.isFinite(pt.spin_diode_sensitivity_v_per_w)) {
      sensitivities.push(Math.abs(pt.spin_diode_sensitivity_v_per_w));
    }
    if (Number.isFinite(pt.mtj_breakdown_ratio) && pt.mtj_breakdown_ratio > maxBreakdown) {
      maxBreakdown = pt.mtj_breakdown_ratio;
    }
  }

  const sensitivityExtrema = minMaxFinite(sensitivities);
  const breakdownState: SpinDiodeSummary["breakdownState"] =
    maxBreakdown >= 1.0 ? "critical" : maxBreakdown >= 0.8 ? "warning" : "ok";

  return {
    pointCount: points.length,
    peakAbsVoltageV: peakAbsV >= 0 ? peakAbsV : 0,
    peakFrequencyGHz: peakFreqGHz,
    peakSensitivityVPerW: sensitivityExtrema?.max ?? null,
    maxBreakdownRatio: maxBreakdown,
    breakdownState,
  };
}

export function buildSpinDiodeSpectrumChartOption(
  points: readonly MtjSpinDiodeSweepPointSchema[],
  channel: SpinDiodeChannel,
  palette: ResolvedChartThemePalette,
  selectedPointIndex?: number | null,
): EChartsOption {
  const accentColor = palette.series[0] ?? palette.accent;
  const inPhaseColor = palette.series[1] ?? palette.live;
  const quadratureColor = palette.series[4] ?? palette.info;

  const yAxisName =
    channel === "rectified_v"
      ? "Rectified Voltage V_dc [V]"
      : channel === "sensitivity"
        ? "Spin-Diode Sensitivity [V/W]"
        : "Cycle-Averaged Resistance R [Ω]";

  const series: NonNullable<EChartsOption["series"]> = [];
  const primaryData: [number, number][] = [];
  const inPhaseData: [number, number][] = [];
  const quadratureData: [number, number][] = [];

  for (const pt of points) {
    const fGHz = pt.frequency_hz * 1e-9;
    if (!Number.isFinite(fGHz)) continue;
    const primaryY =
      channel === "rectified_v"
        ? pt.spin_diode_rectified_voltage_v
        : channel === "sensitivity"
          ? pt.spin_diode_sensitivity_v_per_w
          : pt.mtj_resistance_ohm;
    if (Number.isFinite(primaryY)) primaryData.push([fGHz, primaryY]);
    if (channel === "rectified_v") {
      if (Number.isFinite(pt.spin_diode_in_phase_v)) {
        inPhaseData.push([fGHz, pt.spin_diode_in_phase_v]);
      }
      if (Number.isFinite(pt.spin_diode_quadrature_v)) {
        quadratureData.push([fGHz, pt.spin_diode_quadrature_v]);
      }
    }
  }

  const selectedPt =
    selectedPointIndex != null
      ? points.find((p) => p.point_index === selectedPointIndex) ?? null
      : null;

  series.push({
    id: `spin-diode-primary-${channel}`,
    name: yAxisName,
    type: "line",
    showSymbol: primaryData.length <= 64,
    symbolSize: 6,
    data: primaryData,
    lineStyle: { color: accentColor, width: 2 },
    itemStyle: { color: accentColor },
    markLine:
      selectedPt && Number.isFinite(selectedPt.frequency_hz)
        ? {
            symbol: ["none", "none"],
            data: [
              {
                xAxis: selectedPt.frequency_hz * 1e-9,
                lineStyle: { type: "dashed", color: palette.warning, width: 1.5 },
              },
            ],
          }
        : undefined,
  });

  if (channel === "rectified_v" && inPhaseData.length > 0) {
    series.push({
      id: "spin-diode-in-phase",
      name: "In-phase Re(V_mix) [V]",
      type: "line",
      showSymbol: false,
      data: inPhaseData,
      lineStyle: { color: inPhaseColor, width: 1.4, type: "dashed" },
      itemStyle: { color: inPhaseColor },
    });
  }
  if (channel === "rectified_v" && quadratureData.length > 0) {
    series.push({
      id: "spin-diode-quadrature",
      name: "Quadrature Im(V_mix) [V]",
      type: "line",
      showSymbol: false,
      data: quadratureData,
      lineStyle: { color: quadratureColor, width: 1.4, type: "dotted" },
      itemStyle: { color: quadratureColor },
    });
  }

  return {
    aria: { enabled: true, decal: { show: false } },
    animation: false,
    animationDurationUpdate: 0,
    backgroundColor: "transparent",
    grid: { left: 64, right: 20, top: 32, bottom: 42 },
    legend: {
      top: 4,
      textStyle: { color: palette.textSecondary, fontSize: 10 },
    },
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontSize: 11 },
    },
    xAxis: {
      type: "value",
      name: "RF Frequency f [GHz]",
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
    series,
  };
}

export interface SpinDiodeSpectrumCardProps {
  readonly stageId: string | null | undefined;
  readonly enabled?: boolean;
  readonly alwaysShowEmptyState?: boolean;
  readonly selectedPointIndex?: number | null;
  readonly onSelectFrequencyPoint?: (point: MtjSpinDiodeSweepPointSchema) => void;
}

export function SpinDiodeSpectrumCard({
  stageId,
  enabled = true,
  alwaysShowEmptyState = false,
  selectedPointIndex = null,
  onSelectFrequencyPoint,
}: SpinDiodeSpectrumCardProps): JSX.Element | null {
  const [channel, setChannel] = useState<SpinDiodeChannel>("rectified_v");
  const resource = useMtjRfFrequencySweepResource(stageId, enabled);

  const points = useMemo(() => resource.data?.points ?? [], [resource.data?.points]);
  const summary = useMemo(() => summarizeSpinDiodeSpectrum(points), [points]);

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) =>
      buildSpinDiodeSpectrumChartOption(points, channel, palette, selectedPointIndex),
    [channel, points, selectedPointIndex],
  );

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      if (!onSelectFrequencyPoint || params.dataIndex == null) return;
      const picked = points[params.dataIndex] ?? null;
      if (picked) onSelectFrequencyPoint(picked);
    },
    [onSelectFrequencyPoint, points],
  );

  const isLoading = resource.status === "loading";
  if (!enabled) return null;
  if (!alwaysShowEmptyState && points.length === 0 && !isLoading && !resource.error) {
    return null;
  }

  return (
    <section
      aria-label="MTJ Spin-Diode RF Frequency Sweep"
      className="grid min-w-0 gap-3 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-3.5 shadow-none"
    >
      <header className="flex min-w-0 flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
            Spin-Diode Spectrum
          </h3>
          <Badge variant="accent">{summary.pointCount} freq pts</Badge>
          {summary.peakFrequencyGHz != null ? (
            <Badge variant="secondary">
              f_peak = {summary.peakFrequencyGHz.toFixed(3)} GHz
            </Badge>
          ) : null}
          {summary.breakdownState !== "ok" ? (
            <Badge variant={summary.breakdownState === "critical" ? "danger" : "warning"}>
              V/V_bd {(summary.maxBreakdownRatio * 100).toFixed(1)}%
            </Badge>
          ) : null}
        </div>

        <SegmentedControl<SpinDiodeChannel>
          aria-label="Spin-diode chart channel"
          columns={3}
          options={CHANNEL_OPTIONS}
          value={channel}
          onValueChange={(val) => setChannel(val)}
        />
      </header>

      {resource.error ? (
        <p
          role="alert"
          className="m-0 rounded border border-[var(--fm-danger-border)] bg-[var(--fm-danger-soft)] px-3 py-2 text-fm-xs text-[var(--fm-danger-text)]"
        >
          Unable to load RF spin-diode sweep for stage {stageId ?? "—"}: {resource.error.message}
        </p>
      ) : null}

      {points.length > 0 ? (
        <>
          <div className="flex flex-wrap items-center gap-3 text-fm-xs text-[var(--fm-text-secondary)]">
            <span>Peak |V_dc|: {summary.peakAbsVoltageV.toExponential(3)} V</span>
            {summary.peakSensitivityVPerW != null ? (
              <span>Max sensitivity: {summary.peakSensitivityVPerW.toFixed(2)} V/W</span>
            ) : null}
          </div>

          <ScientificEChart
            ariaLabel={`Spin-diode ${channel} spectrum chart (${summary.pointCount} points)`}
            height={230}
            onPointSelect={onSelectFrequencyPoint ? handlePointSelect : undefined}
            optionBuilder={optionBuilder}
          />

          {onSelectFrequencyPoint && points.some((p) => Boolean(p.snapshot_zarr_group)) ? (
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-fm-xs text-[var(--fm-text-muted)]">Spatial FFT snapshots:</span>
              {points
                .filter((pt) => Boolean(pt.snapshot_zarr_group))
                .slice(0, 12)
                .map((pt) => (
                  <Button
                    key={pt.point_index}
                    type="button"
                    size="sm"
                    variant={selectedPointIndex === pt.point_index ? "primary" : "secondary"}
                    onClick={() => onSelectFrequencyPoint(pt)}
                  >
                    {(pt.frequency_hz * 1e-9).toFixed(2)} GHz
                  </Button>
                ))}
            </div>
          ) : null}
        </>
      ) : isLoading ? (
        <p role="status" className="m-0 py-6 text-center text-fm-xs text-[var(--fm-text-muted)]">
          Loading spin-diode frequency sweep…
        </p>
      ) : (
        <p className="m-0 py-6 text-center text-fm-xs text-[var(--fm-text-muted)]">
          No spin-diode RF sweep points published for stage {stageId ?? "—"}.
        </p>
      )}
    </section>
  );
}

export function ResonanceSpinDiodeSection(): JSX.Element | null {
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const focus = useAnalysisContextSelector((s) => s.focus);

  const stageId =
    focus?.stageId?.trim() ||
    (activeSource?.kind === "active-study" ? activeSource.stageId?.trim() : null) ||
    null;
  const enabled =
    activeSource?.kind === "active-study" &&
    stageId != null &&
    /rf|spin.?diode|mtj/i.test(stageId);

  return <SpinDiodeSpectrumCard stageId={stageId} enabled={enabled} />;
}
