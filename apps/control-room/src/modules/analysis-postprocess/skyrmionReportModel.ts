import type { EChartsOption, LineSeriesOption, ScatterSeriesOption } from "echarts";

import type { ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";

import type { SkyrmionReport, SkyrmionSample, SkyrmionStatus, SkyrmionView } from "@/shared/domain/analysis/skyrmionReport";
export * from "@/shared/domain/analysis/skyrmionReport";

const SAMPLE_NUMBER_FORMAT = new Intl.NumberFormat("en-US", { maximumSignificantDigits: 12 });

export function hasSkyrmionPosition(sample: SkyrmionSample): boolean {
  return sample.status === "ok" && sample.x_m !== null && sample.y_m !== null;
}

export function skyrmionReference(report: SkyrmionReport): SkyrmionSample | null {
  return report.samples.find(hasSkyrmionPosition) ?? null;
}

export function skyrmionDisplacement(
  sample: SkyrmionSample,
  reference: SkyrmionSample | null,
): readonly [number, number] | null {
  if (!reference || !hasSkyrmionPosition(sample) || reference.x_m === null || reference.y_m === null ||
      sample.x_m === null || sample.y_m === null) return null;
  const dx = (sample.x_m - reference.x_m) * 1e9;
  const dy = (sample.y_m - reference.y_m) * 1e9;
  return Number.isFinite(dx) && Number.isFinite(dy) ? [dx, dy] : null;
}

type PlotPoint = [number | "-", number | "-"];
interface PlotSeries {
  readonly name: string;
  readonly data: PlotPoint[];
}
export interface SkyrmionPlotData {
  readonly xLabel: string;
  readonly yLabel: string;
  readonly series: PlotSeries[];
  readonly gapCount: number;
}

function scaled(value: number | null, factor: number): number | "-" {
  if (value === null) return "-";
  const result = value * factor;
  return Number.isFinite(result) ? result : "-";
}

export function buildSkyrmionPlotData(report: SkyrmionReport, view: SkyrmionView): SkyrmionPlotData {
  const reference = skyrmionReference(report);
  const xLabel = view === "trajectory" ? "x (nm)" : "Time (ns)";
  const yLabel = view === "charge" ? "Topological charge Q" :
    view === "trajectory" ? "y (nm)" :
    view === "velocity" ? "Velocity (m/s)" :
    view === "energy" ? "Energy (J)" :
    view === "displacement" ? "Displacement (nm)" : "Position (nm)";
  const names = view === "position" ? ["x", "y"] :
    view === "displacement" ? ["Δx", "Δy"] :
    view === "velocity" ? ["vₓ", "vᵧ"] :
    view === "trajectory" ? ["Core trajectory"] :
    view === "charge" ? ["Q"] : ["Energy"];
  const series: PlotSeries[] = names.map((name) => ({ name, data: [] }));
  let gapCount = 0;
  for (const sample of report.samples) {
    const t = scaled(sample.time_s, 1e9);
    const positionOk = hasSkyrmionPosition(sample);
    const displacement = skyrmionDisplacement(sample, reference);
    let points: PlotPoint[];
    switch (view) {
      case "trajectory":
        points = [positionOk ? [scaled(sample.x_m, 1e9), scaled(sample.y_m, 1e9)] : ["-", "-"]];
        break;
      case "position":
        points = [[t, positionOk ? scaled(sample.x_m, 1e9) : "-"], [t, positionOk ? scaled(sample.y_m, 1e9) : "-"]];
        break;
      case "displacement":
        points = [[t, displacement?.[0] ?? "-"], [t, displacement?.[1] ?? "-"]];
        break;
      case "velocity":
        points = [[t, sample.status === "ok" ? scaled(sample.vx_m_s, 1) : "-"],
          [t, sample.status === "ok" ? scaled(sample.vy_m_s, 1) : "-"]];
        break;
      case "charge":
        points = [[t, scaled(sample.q, 1)]];
        break;
      case "energy":
        points = [[t, scaled(sample.energy_J, 1)]];
        break;
    }
    if (points.some(([x, y]) => x === "-" || y === "-")) gapCount += 1;
    points.forEach((point, index) => series[index]!.data.push(point));
  }
  return { xLabel, yLabel, series, gapCount };
}

function formatExponential(value: number, fractionDigits: number): string {
  return value.toExponential(fractionDigits)
    .replace(/(\.\d*?[1-9])0+e/, "$1e")
    .replace(/\.0+e/, "e")
    .replace(/e([+-])0+(\d+)/, "e$1$2");
}

function formatSkyrmionAxisNumber(value: number, significantDigits: number): string {
  if (!Number.isFinite(value)) return "";
  if (value === 0) return "0";
  if (Math.abs(value) < 0.001 || Math.abs(value) >= 1e5) {
    return formatExponential(value, significantDigits - 1);
  }
  return Number(value.toPrecision(significantDigits)).toString();
}

interface AxisScale {
  readonly divisor: number;
  readonly label: string;
  readonly includeZero: boolean;
  readonly significantDigits: number;
  readonly tickLabelCharacters: number;
}

// ECharts rounds tick intervals in decimal space. Normalize very small
// magnitudes before plotting and expose the scale in the axis label.
function skyrmionAxisScale(plot: SkyrmionPlotData, dimension: 0 | 1, label: string): AxisScale {
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  for (const series of plot.series) {
    for (const point of series.data) {
      if (point[0] === "-" || point[1] === "-") continue;
      const value = point[dimension];
      if (value === "-") continue;
      min = Math.min(min, value);
      max = Math.max(max, value);
    }
  }
  const magnitude = Math.max(Math.abs(min), Math.abs(max));
  let divisor = 1;
  let scaledLabel = label;
  if (Number.isFinite(magnitude) && magnitude > 0 && (magnitude < 1e-6 || magnitude >= 1e12)) {
    const exponent = Math.max(-323, Math.min(308, Math.floor(Math.log10(magnitude))));
    divisor = 10 ** exponent;
    const unit = /^(.*) \(([^()]*)\)$/.exec(label);
    scaledLabel = unit ? `${unit[1]} (10^${exponent} ${unit[2]})` : `${label} (×10^${exponent})`;
  }
  const relativeSpan = magnitude > 0 ? (max - min) / magnitude : 0;
  const includeZero = Number.isFinite(magnitude) && magnitude > 0 && relativeSpan < 1e-12;
  // Resolve adjacent ticks for narrow ranges around a nonzero baseline.
  const significantDigits = magnitude === 0 || includeZero || !Number.isFinite(relativeSpan) || relativeSpan >= 1
    ? 4
    : Math.max(4, Math.min(15, Math.ceil(-Math.log10(relativeSpan)) + 2));
  const tickLabelCharacters = Number.isFinite(magnitude)
    ? Math.max(
      significantDigits + 3,
      formatSkyrmionAxisNumber(min / divisor, significantDigits).length + 1,
      formatSkyrmionAxisNumber(max / divisor, significantDigits).length + 1,
    )
    : 7;
  return { divisor, label: scaledLabel, includeZero, significantDigits, tickLabelCharacters };
}

export function buildSkyrmionChartOption(
  plot: SkyrmionPlotData,
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const xScale = skyrmionAxisScale(plot, 0, plot.xLabel);
  const yScale = skyrmionAxisScale(plot, 1, plot.yLabel);
  const axis = (scale: AxisScale, nameGap: number) => ({
    type: "value" as const,
    scale: !scale.includeZero,
    name: scale.label,
    nameLocation: "middle" as const,
    nameGap,
    axisLine: { lineStyle: { color: palette.borderControl } },
    splitLine: { lineStyle: { color: palette.borderSubtle } },
    axisLabel: {
      color: palette.textSecondary,
      fontFamily: palette.monoFontFamily,
      fontSize: 10,
      formatter: (value: number) => formatSkyrmionAxisNumber(value, scale.significantDigits),
      hideOverlap: true,
    },
    nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
  });
  const chartSeries: (LineSeriesOption | ScatterSeriesOption)[] = [];
  plot.series.forEach((series, index) => {
    const color = palette.series[index] ?? palette.accent;
    const data: PlotPoint[] = xScale.divisor === 1 && yScale.divisor === 1 ? series.data :
      series.data.map(([x, y]) => [
        x === "-" ? "-" : x / xScale.divisor,
        y === "-" ? "-" : y / yScale.divisor,
      ]);
    chartSeries.push({
      name: series.name,
      type: "line",
      connectNulls: false,
      showSymbol: series.data.length <= 60,
      symbolSize: 5,
      lineStyle: { width: 2, color },
      itemStyle: { color },
      data,
    });
    if (data.length <= 60) return;
    // A one-point segment has no line. Keep it visible when symbols are suppressed.
    const isolated: [number, number][] = [];
    for (let i = 0; i < data.length; i += 1) {
      const [x, y] = data[i]!;
      const before = data[i - 1];
      const after = data[i + 1];
      const valid = (point: PlotPoint | undefined) => point !== undefined && point[0] !== "-" && point[1] !== "-";
      if (x !== "-" && y !== "-" && !valid(before) && !valid(after)) isolated.push([x, y]);
    }
    if (isolated.length) {
      chartSeries.push({ name: series.name, type: "scatter", symbolSize: 5, itemStyle: { color }, data: isolated });
    }
  });
  const yNameGap = Math.max(54, yScale.tickLabelCharacters * 7 + 12);
  return {
    animation: false,
    backgroundColor: "transparent",
    legend: plot.series.length > 1 ? {
      top: 0,
      textStyle: { color: palette.textSecondary, fontSize: 11 },
    } : undefined,
    tooltip: {
      trigger: "item",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 11 },
    },
    grid: {
      left: Math.max(88, yNameGap + 20),
      right: Math.max(24, Math.ceil(xScale.tickLabelCharacters * 7 / 2) + 8),
      top: plot.series.length > 1 ? 32 : 20,
      bottom: 44,
    },
    xAxis: axis(xScale, 28),
    yAxis: axis(yScale, yNameGap),
    series: chartSeries,
  };
}

export function formatSkyrmionNumber(value: number | null, factor = 1): string {
  if (value === null || !Number.isFinite(value * factor)) return "—";
  const scaledValue = value * factor;
  if (scaledValue !== 0 && (Math.abs(scaledValue) < 0.001 || Math.abs(scaledValue) >= 1e6)) {
    return formatExponential(scaledValue, 11);
  }
  return SAMPLE_NUMBER_FORMAT.format(scaledValue);
}

export function formatSkyrmionStatus(status: SkyrmionStatus): string {
  switch (status) {
    case "ok": return "OK";
    case "topology_lost": return "Topology lost";
    case "under_resolved": return "Under-resolved";
    case "invalid": return "Invalid";
  }
}
