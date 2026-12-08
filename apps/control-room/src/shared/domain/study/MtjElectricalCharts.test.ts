import { describe, expect, it } from "vitest";

import type {
  HysteresisPointSchema,
  MtjBiasCurrentSweepPointSchema,
  MtjIvSweepPointSchema,
  MtjSpinDiodeSweepPointSchema,
} from "@/kernel/api/apiTypes";
import type { ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";
import { getHysteresisPointYValue } from "@/modules/analysis-hysteresis/hysteresisAnalysisModel";
import {
  buildMtjIvSweepChartOption,
  summarizeMtjIvSweep,
} from "@/modules/analysis-hysteresis/components/MtjIvSweepCard";
import {
  buildSpinDiodeSpectrumChartOption,
  summarizeSpinDiodeSpectrum,
} from "@/modules/analysis-resonance/components/SpinDiodeSpectrumCard";
import {
  formatHysteresisScrubberYReadout,
  getPointYValue,
  getProgressYValue,
  HYSTERESIS_Y_AXIS_META,
  HYSTERESIS_Y_AXIS_OPTIONS,
} from "./HysteresisChart";

const TEST_PALETTE: ResolvedChartThemePalette = {
  theme: "dark",
  fontFamily: "Inter, sans-serif",
  monoFontFamily: "JetBrains Mono, monospace",
  symbolFontFamily: "STIX Two Text, serif",
  fontSize: 12,
  background: "var(--fm-bg-app)",
  panelBackground: "var(--fm-bg-panel)",
  fieldBackground: "var(--fm-field-bg)",
  tooltipBackground: "var(--fm-glass-strong)",
  borderControl: "var(--fm-border-control)",
  borderSubtle: "var(--fm-border-subtle)",
  textPrimary: "var(--fm-text-primary)",
  textSecondary: "var(--fm-text-secondary)",
  textMuted: "var(--fm-text-muted)",
  accent: "var(--fm-accent)",
  accentText: "var(--fm-accent-text)",
  success: "var(--fm-success)",
  warning: "var(--fm-warning)",
  danger: "var(--fm-danger)",
  info: "var(--fm-info)",
  live: "var(--fm-live)",
  axisX: "var(--fm-axis-x)",
  axisY: "var(--fm-axis-y)",
  axisZ: "var(--fm-axis-z)",
  series: [
    "var(--fm-chart-blue)",
    "var(--fm-chart-teal)",
    "var(--fm-chart-green)",
    "var(--fm-chart-peach)",
    "var(--fm-chart-mauve)",
    "var(--fm-chart-red)",
    "var(--fm-chart-yellow)",
    "var(--fm-chart-sky)",
  ],
};

describe("MTJ Electrical & Vortex Channels in HysteresisChart", () => {
  const samplePoint: HysteresisPointSchema = {
    point_id: 1,
    field_value_mT: 25,
    m_avg: [0.5, -0.2, 0.1],
    m_ip: 0.5385,
    m_oop: 0.1,
    m_parallel: 0.5,
    status: "converged",
    mtj_resistance_ohm: 412.5,
    mtj_voltage_v: 0.35,
    mtj_current_a: 8.4848e-4,
    mtj_conductance_s: 2.4242e-3,
    mtj_tmr: 1.45,
    vortex_core_local_energy_j: 3.12e-18,
  };

  it("extracts all 6 electrical and vortex Y-axis channels cleanly and keeps model wrapper consistent", () => {
    expect(HYSTERESIS_Y_AXIS_OPTIONS).toHaveLength(12);
    expect(getPointYValue(samplePoint, "mtj_resistance_ohm")).toBeCloseTo(412.5, 6);
    expect(getPointYValue(samplePoint, "mtj_voltage_v")).toBeCloseTo(0.35, 6);
    expect(getPointYValue(samplePoint, "mtj_current_a")).toBeCloseTo(8.4848e-4, 8);
    expect(getPointYValue(samplePoint, "mtj_conductance_s")).toBeCloseTo(2.4242e-3, 8);
    expect(getPointYValue(samplePoint, "mtj_tmr")).toBeCloseTo(1.45, 6);
    expect(getPointYValue(samplePoint, "vortex_core_local_energy_j")).toBeCloseTo(3.12e-18, 22);

    expect(getHysteresisPointYValue(samplePoint, "mtj_resistance_ohm")).toBeCloseTo(412.5, 6);
    expect(getHysteresisPointYValue(samplePoint, "vortex_core_local_energy_j")).toBeCloseTo(3.12e-18, 22);
    expect(HYSTERESIS_Y_AXIS_META.mtj_resistance_ohm.axisName).toBe("Resistance R [Ω]");
    expect(HYSTERESIS_Y_AXIS_META.vortex_core_local_energy_j.axisName).toContain("E_core [J]");
  });

  it("formats scrubber readouts and returns NaN / — cleanly when optional electrical fields are absent", () => {
    const barePoint: HysteresisPointSchema = {
      point_id: 2,
      field_value_mT: -10,
      m_avg: [0.1, 0.0, 0.0],
      m_ip: 0.1,
      m_oop: 0.0,
      m_parallel: 0.1,
      status: "converged",
    };

    expect(Number.isNaN(getPointYValue(barePoint, "mtj_resistance_ohm"))).toBe(true);
    expect(formatHysteresisScrubberYReadout(barePoint, "mtj_resistance_ohm")).toBe("R = —");
    expect(formatHysteresisScrubberYReadout(samplePoint, "mtj_resistance_ohm")).toContain("R = 412.50");
    expect(formatHysteresisScrubberYReadout(samplePoint, "mtj_resistance_ohm")).toContain("Ω");
    expect(formatHysteresisScrubberYReadout(barePoint, "m_parallel")).toBe("M = 0.10000");

    expect(
      getProgressYValue(
        { current_m_avg: [0.2, 0.1, 0.0], current_m_parallel: 0.2 } as never,
        "mtj_voltage_v",
      ),
    ).toBeNull();
  });
});

describe("MtjIvSweepCard pure helpers", () => {
  const ivPoints: MtjIvSweepPointSchema[] = [
    {
      point_index: 0,
      mode: "voltage_sweep",
      source_value: 0.1,
      mtj_voltage_v: 0.1,
      mtj_current_a: 2.5e-4,
      mtj_resistance_ohm: 400,
      mtj_conductance_s: 2.5e-3,
      mtj_tmr: 1.2,
      mtj_joule_power_w: 2.5e-5,
      mtj_breakdown_ratio: 0.2,
      max_barrier_voltage_v: 0.1,
      m_avg: [0.9, 0.0, 0.0],
      converged: true,
      settle_steps: 20,
      status: "converged",
    },
    {
      point_index: 1,
      mode: "voltage_sweep",
      source_value: 0.9,
      mtj_voltage_v: 0.9,
      mtj_current_a: 1.8e-3,
      mtj_resistance_ohm: 500,
      mtj_conductance_s: 2.0e-3,
      mtj_tmr: 0.85,
      mtj_joule_power_w: 1.62e-3,
      mtj_breakdown_ratio: 0.92,
      max_barrier_voltage_v: 0.9,
      m_avg: [-0.7, 0.1, 0.0],
      converged: true,
      settle_steps: 45,
      status: "converged",
    },
  ];

  it("summarizes resistance, TMR, and breakdown alert threshold accurately", () => {
    const summary = summarizeMtjIvSweep(ivPoints);
    expect(summary.pointCount).toBe(2);
    expect(summary.breakdownState).toBe("warning");
    expect(summary.maxBreakdownRatio).toBeCloseTo(0.92, 6);
    expect(summary.minResistanceOhm).toBe(400);
    expect(summary.maxResistanceOhm).toBe(500);
    expect(summary.maxTmr).toBeCloseTo(1.2, 6);
  });

  it("builds I(V), R(I), and TMR(I) ECharts options without raw hex", () => {
    const ivOpt = buildMtjIvSweepChartOption(ivPoints, "iv", TEST_PALETTE);
    const riOpt = buildMtjIvSweepChartOption(ivPoints, "ri", TEST_PALETTE);
    const tmrOpt = buildMtjIvSweepChartOption(ivPoints, "tmr", TEST_PALETTE);

    expect((ivOpt.yAxis as { name: string }).name).toBe("Current I [A]");
    expect((riOpt.yAxis as { name: string }).name).toBe("Resistance R [Ω]");
    expect((tmrOpt.yAxis as { name: string }).name).toBe("TMR [ratio]");
    const series = ivOpt.series as { data: [number, number][]; markPoint: { data: unknown[] } }[];
    expect(series[0]?.data).toEqual([
      [0.1, 2.5e-4],
      [0.9, 1.8e-3],
    ]);
    expect(series[0]?.markPoint.data).toHaveLength(1);
  });

  it("normalizes bias-current sweep points with v_mtj_mean_v and current_a", () => {
    const biasPoints: MtjBiasCurrentSweepPointSchema[] = [
      {
        point_index: 0,
        current_a: 5e-4,
        v_mtj_mean_v: 0.21,
        v_rms_v: 0.02,
        mtj_resistance_ohm: 420,
        mtj_tmr: 1.15,
        mtj_joule_power_w: 1.05e-4,
        mtj_breakdown_ratio: 0.25,
        f_peak_hz: 4.8e9,
        delta_f_fwhm_hz: 1.2e8,
        p_rf_w: 2.5e-6,
        mean_orbit_radius_m: 18e-9,
        m_avg: [0.3, 0.4, 0.1],
        status: "converged",
      },
    ];
    const summary = summarizeMtjIvSweep(biasPoints);
    expect(summary.modeLabel).toBe("bias_current");
    expect(summary.nonConvergedCount).toBe(0);
    const opt = buildMtjIvSweepChartOption(biasPoints, "iv", TEST_PALETTE);
    const series = opt.series as { data: [number, number][] }[];
    expect(series[0]?.data).toEqual([[0.21, 5e-4]]);
  });
});

describe("SpinDiodeSpectrumCard pure helpers", () => {
  const rfPoints: MtjSpinDiodeSweepPointSchema[] = [
    {
      point_index: 0,
      frequency_hz: 4.0e9,
      dc_bias_current_a: 0,
      field_vector_t: [0.02, 0, 0],
      lockin_weight_s: 5e-9,
      lockin_window_end_s: 1e-8,
      lockin_window_start_s: 5e-9,
      mtj_breakdown_ratio: 0.1,
      mtj_resistance_ohm: 420,
      mtj_tmr: 1.1,
      rf_power_dbm: -10,
      rf_power_w: 1e-4,
      rf_to_dc_efficiency: 1e-4,
      snapshot_zarr_group: "snapshots/pt_0",
      spin_diode_in_phase_v: 1.2e-4,
      spin_diode_quadrature_v: -0.3e-4,
      spin_diode_rectified_voltage_v: 1.2e-4,
      spin_diode_sensitivity_v_per_w: 1.2,
      status: "converged",
      steps_per_cycle: 32,
    },
    {
      point_index: 1,
      frequency_hz: 6.2e9,
      dc_bias_current_a: 0,
      field_vector_t: [0.02, 0, 0],
      lockin_weight_s: 5e-9,
      lockin_window_end_s: 1e-8,
      lockin_window_start_s: 5e-9,
      mtj_breakdown_ratio: 0.35,
      mtj_resistance_ohm: 455,
      mtj_tmr: 1.1,
      rf_power_dbm: -10,
      rf_power_w: 1e-4,
      rf_to_dc_efficiency: 4.5e-4,
      snapshot_zarr_group: "snapshots/pt_1",
      spin_diode_in_phase_v: -4.5e-4,
      spin_diode_quadrature_v: 1.1e-4,
      spin_diode_rectified_voltage_v: -4.5e-4,
      spin_diode_sensitivity_v_per_w: 4.5,
      status: "converged",
      steps_per_cycle: 32,
    },
  ];

  it("finds peak spin-diode frequency and sensitivity across rectified voltage", () => {
    const summary = summarizeSpinDiodeSpectrum(rfPoints);
    expect(summary.pointCount).toBe(2);
    expect(summary.peakAbsVoltageV).toBeCloseTo(4.5e-4, 9);
    expect(summary.peakFrequencyGHz).toBeCloseTo(6.2, 6);
    expect(summary.peakSensitivityVPerW).toBeCloseTo(4.5, 6);
    expect(summary.breakdownState).toBe("ok");
  });

  it("builds V_dc(f) option with in-phase, quadrature, and selected frequency marker", () => {
    const opt = buildSpinDiodeSpectrumChartOption(rfPoints, "rectified_v", TEST_PALETTE, 1);
    const series = opt.series as { id: string; markLine?: { data: { xAxis: number }[] } }[];
    expect(series.map((s) => s.id)).toEqual([
      "spin-diode-primary-rectified_v",
      "spin-diode-in-phase",
      "spin-diode-quadrature",
    ]);
    expect(series[0]?.markLine?.data[0]?.xAxis).toBeCloseTo(6.2, 6);
  });
});
