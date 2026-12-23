import * as echarts from "echarts";
import { describe, expect, it } from "vitest";

import {
  buildSkyrmionChartOption,
  buildSkyrmionPlotData,
  formatSkyrmionNumber,
  parseSkyrmionReport,
  skyrmionDisplacement,
  skyrmionReference,
} from "./skyrmionReportModel";
import type { ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";

const SAMPLE = {
  time_s: 0,
  q: -1,
  x_m: 10e-9,
  y_m: 5e-9,
  vx_m_s: null,
  vy_m_s: null,
  energy_J: 2e-20,
  status: "ok",
};

function parseSamples(samples: unknown[]) {
  return parseSkyrmionReport(JSON.stringify({
    schema: "fullmag.skyrmion.v1",
    source: "run.zarr",
    layer: 0,
    samples,
  }));
}

describe("skyrmion report", () => {
  it("validates the version, source, layer, fields, status and time order", () => {
    expect(() => parseSkyrmionReport("{")).toThrow(/valid JSON/);
    expect(() => parseSkyrmionReport("{}")).toThrow(/fullmag.skyrmion.v1/);
    expect(() => parseSkyrmionReport(JSON.stringify({
      schema: "fullmag.skyrmion.v1", source: "", layer: 0, samples: [SAMPLE],
    }))).toThrow(/source/);
    expect(() => parseSkyrmionReport(JSON.stringify({
      schema: "fullmag.skyrmion.v1", source: "run", layer: -1, samples: [SAMPLE],
    }))).toThrow(/layer/);
    expect(() => parseSamples([])).toThrow(/sample/);
    expect(() => parseSamples([SAMPLE, SAMPLE])).toThrow(/Sample 2.*increasing/);
    expect(() => parseSamples([{ ...SAMPLE, status: "lost" }])).toThrow(/status/);
    expect(() => parseSamples([{ ...SAMPLE, energy_J: "0" }])).toThrow(/energy_J/);
    expect(() => parseSamples([{ ...SAMPLE, x_m: undefined }])).toThrow(/x_m/);
  });

  it("converts units and preserves tracking gaps in position and displacement", () => {
    const report = parseSamples([
      SAMPLE,
      { ...SAMPLE, time_s: 2e-9, status: "topology_lost", x_m: 99e-9 },
      { ...SAMPLE, time_s: 5e-9, x_m: 14e-9, y_m: 3e-9, vx_m_s: 2, vy_m_s: -1 },
    ]);
    const reference = skyrmionReference(report);
    expect(skyrmionDisplacement(report.samples[1]!, reference)).toBeNull();
    const displacement = skyrmionDisplacement(report.samples[2]!, reference)!;
    expect(displacement[0]).toBeCloseTo(4);
    expect(displacement[1]).toBeCloseTo(-2);

    const plot = buildSkyrmionPlotData(report, "trajectory");
    expect(plot.xLabel).toBe("x (nm)");
    expect(plot.yLabel).toBe("y (nm)");
    expect(plot.series[0]!.data[1]).toEqual(["-", "-"]);
    expect(plot.gapCount).toBe(1);
    const velocity = buildSkyrmionPlotData(report, "velocity");
    expect(velocity.series[0]!.data).toEqual([[0, "-"], [2, "-"], [5, 2]]);
    expect(velocity.series[1]!.data).toEqual([[0, "-"], [2, "-"], [5, -1]]);
  });

  it("keeps isolated measurements visible in long series", () => {
    const report = parseSamples(Array.from({ length: 61 }, (_, index) => ({
      ...SAMPLE,
      time_s: index * 1e-9,
      energy_J: index === 30 ? 2e-20 : null,
    })));
    const option = buildSkyrmionChartOption(buildSkyrmionPlotData(report, "energy"), {
      accent: "blue", series: ["blue"], textSecondary: "white", borderControl: "gray",
      borderSubtle: "gray", tooltipBackground: "black", textPrimary: "white", monoFontFamily: "mono",
    } as unknown as ResolvedChartThemePalette);
    expect(option.series).toMatchObject([
      { type: "line", showSymbol: false },
      { type: "scatter" },
    ]);
    const scatter = (option.series as unknown as { data: [number, number][] }[])[1]!;
    expect(scatter.data[0]![0]).toBeCloseTo(30);
    expect(scatter.data[0]![1]).toBeCloseTo(2);
    expect(option.yAxis).toMatchObject({ name: "Energy (10^-20 J)" });
  });

  it("renders small magnetic energies with ECharts", () => {
    const report = parseSamples([
      SAMPLE,
      { ...SAMPLE, time_s: 1e-9, energy_J: 3e-20 },
    ]);
    const option = buildSkyrmionChartOption(buildSkyrmionPlotData(report, "energy"), {
      accent: "blue", series: ["blue"], textSecondary: "black", borderControl: "gray",
      borderSubtle: "gray", tooltipBackground: "white", textPrimary: "black", monoFontFamily: "mono",
    } as unknown as ResolvedChartThemePalette);
    const chart = echarts.init(null, undefined, { renderer: "svg", ssr: true, width: 640, height: 290 });
    try {
      chart.setOption(option);
      const svg = chart.renderToSVGString();
      expect(svg).toContain("Energy (10^-20 J)");
      expect(svg).not.toContain("NaN");
    } finally {
      chart.dispose();
    }
  });

  it("separates nearby charge and energy ticks and leaves room for their labels", () => {
    const report = parseSamples([
      { ...SAMPLE, q: -1.0000299862030126, energy_J: -9.295390173898509e-16 },
      { ...SAMPLE, time_s: 1e-9, q: -1.0000283, energy_J: -9.29525e-16 },
      { ...SAMPLE, time_s: 2e-9, q: -1.0000267592523044, energy_J: -9.295145083659026e-16 },
    ]);
    const palette = {
      accent: "blue", series: ["blue"], textSecondary: "black", borderControl: "gray",
      borderSubtle: "gray", tooltipBackground: "white", textPrimary: "black", monoFontFamily: "monospace",
    } as unknown as ResolvedChartThemePalette;
    for (const view of ["charge", "energy"] as const) {
      const option = buildSkyrmionChartOption(buildSkyrmionPlotData(report, view), palette);
      const chart = echarts.init(null, undefined, { renderer: "svg", ssr: true, width: 640, height: 290 });
      try {
        chart.setOption(option);
        const svg = chart.renderToSVGString();
        const labels = [...svg.matchAll(/<text[^>]*text-anchor="end"[^>]*>([^<]*)<\/text>/g)].map((match) => match[1]!);
        expect(labels.length).toBeGreaterThan(3);
        expect(new Set(labels).size).toBe(labels.length);
        const yAxis = option.yAxis as { nameGap: number };
        const grid = option.grid as { left: number };
        expect(yAxis.nameGap).toBeGreaterThanOrEqual(Math.max(...labels.map((label) => label.length)) * 7 + 12);
        expect(grid.left).toBeGreaterThanOrEqual(yAxis.nameGap + 20);
      } finally {
        chart.dispose();
      }
    }
  });

  it("retains nearby charge and energy values in the sample table", () => {
    const charge = [-1.0000299862030126, -1.0000267592523044];
    const energy = [-9.295390173898509e-16, -9.295145083659026e-16];
    for (const values of [charge, energy]) {
      const labels = values.map((value) => formatSkyrmionNumber(value));
      expect(new Set(labels).size).toBe(values.length);
      labels.forEach((label, index) => {
        expect(Math.abs(Number(label) / values[index]! - 1)).toBeLessThan(1e-11);
      });
    }
  });

  it("keeps charge and energy independent of tracking status and does not invent missing values", () => {
    const report = parseSamples([
      { ...SAMPLE, status: "under_resolved", x_m: null, y_m: null, energy_J: null },
      { ...SAMPLE, time_s: 1e-9, status: "invalid", q: null, energy_J: 0 },
    ]);
    expect(skyrmionReference(report)).toBeNull();
    expect(buildSkyrmionPlotData(report, "charge").series[0]!.data).toEqual([[0, -1], [1, "-"]]);
    const energy = buildSkyrmionPlotData(report, "energy");
    expect(energy.series[0]!.data).toEqual([[0, "-"], [1, 0]]);
    const option = buildSkyrmionChartOption(energy, {
      accent: "blue", series: ["blue"], textSecondary: "white", borderControl: "gray",
      borderSubtle: "gray", tooltipBackground: "black", textPrimary: "white", monoFontFamily: "mono",
    } as unknown as ResolvedChartThemePalette);
    expect(option.series).toMatchObject([{ type: "line", connectNulls: false }]);
    const yAxis = option.yAxis as { scale: boolean; axisLabel: { formatter: (value: number) => string } };
    expect(yAxis.scale).toBe(true);
    expect(yAxis.axisLabel.formatter(2e-20)).toBe("2e-20");
    expect(formatSkyrmionNumber(null)).toBe("—");
    expect(formatSkyrmionNumber(2e-20)).toBe("2e-20");
  });
});
