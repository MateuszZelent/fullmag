// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { resolveScientificChartPalette, type ScientificEChartProps } from "@/shared/charts/ScientificEChart";
import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import type { SpaceTimeFftPublishedOutput } from "../spaceTimeFftModel";
import { SpaceTimeSpectrum } from "@/shared/analysis/SpaceTimeSpectrum";
import { buildSpectrumMap, sliceFrequencyHz } from "@/shared/analysis/spaceTimeSpectrumMap";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let chart: ScientificEChartProps;
vi.mock("@/shared/charts/ScientificEChart", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/shared/charts/ScientificEChart")>(),
  ScientificEChart: (props: ScientificEChartProps) => {
    chart = props;
    return null;
  },
}));

function output(plane: boolean, overrides: Partial<TrajectoryPostprocessResult> = {}): SpaceTimeFftPublishedOutput {
  const result: TrajectoryPostprocessResult = {
    cache_key: plane ? "plane" : "line",
    cached: false,
    operation: plane ? "dispersion_3d" : "dispersion_1d",
    frequencies_hz: [0, 2e9, 4e9],
    psd: [100, 200, 300],
    psd_unit: "1/Hz",
    chi_real: [],
    chi_imag: [],
    peaks: [],
    k_axis_rad_per_m: [-8e6, 8e6],
    k2_axis_rad_per_m: plane ? [-5e6, 0, 5e6] : [],
    heatmap_2d: { shape: plane ? [2, 3] : [3, 2], values: [1, 2, 3, 4, 5, 6] },
    surface_3d_freq_hz: plane ? {
      shape: [2, 3],
      values: [0, 0, 3e9, 2e9, 4e9, 0],
      focus_frequency_hz: 2.2e9,
    } : undefined,
    stft_times_s: [],
    python_script: "",
    ...overrides,
  };
  return {
    outputKind: plane ? "dsf_3d" : "dsf_1d",
    cacheKey: result.cache_key,
    frequenciesHz: result.frequencies_hz,
    k1AxisRadPerM: result.k_axis_rad_per_m,
    k2AxisRadPerM: result.k2_axis_rad_per_m,
    hasTwoWavevectorAxes: plane,
    result,
    appliedTargetScope: { kind: "entire_magnetic_domain" },
  };
}

it("shows the recorded STFT time grid in ns, preserving frequency-major power and excluding k views", () => {
  const { result } = output(false, {
    operation: "stft", stft_times_s: [1e-9, 3e-9], k_axis_rad_per_m: [],
    heatmap_2d: { shape: [3, 2], values: [1, 2, 7, 4, 5, 6] },
  });
  const data = { outputKind: "stft", result } as const;
  const map = buildSpectrumMap(data, "power");
  expect(map?.xTicks).toEqual([1, 3]);
  expect(map?.cells[map.peakIndex]).toEqual({ x: 1, y: 2, value: 7 });
  expect(buildSpectrumMap(data, "folded")).toBeNull();
  expect(buildSpectrumMap(data, "ridge")).toBeNull();
  expect(buildSpectrumMap({ ...data, result: { ...result, stft_times_s: [1e-9] } }, "power")).toBeNull();
  expect(buildSpectrumMap({ ...data, result: { ...result, operation: "dispersion_1d" } }, "power")).toBeNull();
});

it("reads non-square [f, k] rows, with a separate folded axis when published", () => {
  const line = output(false, {
    folded_k_axis_rad_per_m: [-1e6],
    folded_heatmap_2d: { shape: [3, 1], values: [7, 9, 8] },
  });
  const map = buildSpectrumMap(line, "power");
  expect(map?.xTicks).toEqual([-8, 8]);
  expect(map?.yTicks).toEqual([0, 2, 4]);
  expect(map?.cells[2]).toEqual({ x: -8, y: 2, value: 3 });
  expect(buildSpectrumMap(line, "folded")?.cells[1]).toEqual({ x: -1, y: 2, value: 9 });
});

it("rejects mismatched shapes, invalid bins and absent maps even when psd is populated", () => {
  const values = [1, 2, 3, 4, 5, 6];
  expect(buildSpectrumMap(output(false, { heatmap_2d: { shape: [2, 3], values } }), "power")).toBeNull();
  expect(buildSpectrumMap(output(true, { heatmap_2d: undefined }), "power")).toBeNull();
  expect(buildSpectrumMap(output(false, { heatmap_2d: { shape: [3, 2], values: [NaN, ...values.slice(1)] } }), "power")).toBeNull();
  expect(sliceFrequencyHz(output(true, {
    surface_3d_freq_hz: { shape: [2, 3], values, focus_frequency_hz: 0 },
  }))).toBeNull();
});

it("keeps the original bin coordinates of a narrow peak when reducing a large map", () => {
  const axis = Array.from({ length: 1024 }, (_, i) => i * 1e6);
  const values = Array<number>(axis.length * 3).fill(0);
  values[axis.length + 371] = 15;
  const map = buildSpectrumMap(output(false, {
    k_axis_rad_per_m: axis,
    heatmap_2d: { shape: [3, axis.length], values },
  }), "power");
  expect(map?.reduced).toBe(true);
  expect(map && map.sourceBins[map.peakIndex]).toEqual([371, 1]);
  expect(map && map.cells[map.peakIndex]).toEqual({ x: 371, y: 2, value: 15 });
});

it("picks signed bins on demand, ignores DC and keeps the published slice frequency", async () => {
  const request = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  const pick = () => Array.from(container.querySelectorAll("button")).find((button) => button.textContent === "Pick mode")?.click();
  const click = (dataIndex: number) => chart.onPointSelect?.({ dataIndex, seriesIndex: 0, value: [] });
  try {
    await act(async () => root.render(<SpaceTimeSpectrum output={output(false)} onPickMode={request} />));
    await act(async () => click(2));
    expect(request).not.toHaveBeenCalled();
    await act(async () => pick());
    await act(async () => click(0));
    expect(request).not.toHaveBeenCalled();
    await act(async () => click(2));
    expect(request).toHaveBeenCalledExactlyOnceWith(1, [0]);
    request.mockClear();
    await act(async () => root.render(<SpaceTimeSpectrum output={output(true)} draftFrequencyHz={4e9} onPickMode={request} />));
    await act(async () => pick());
    await act(async () => click(4));
    expect(request).toHaveBeenCalledExactlyOnceWith(1, [0, 2]);
    await act(async () => container.querySelector<HTMLButtonElement>('[data-value="ridge"]')?.click());
    await act(async () => click(3));
    expect(request).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => root.unmount());
  }
});

it("requests a line profile only on click and uses the selected frequency instead of the maximum", async () => {
  const request = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(
      <SpaceTimeSpectrum output={output(false)} renderProfileAction={(bin) => (
        <button type="button" onClick={() => request(bin)}>Extract</button>
      )} />,
    ));
    await act(async () => chart.onPointSelect?.({ dataIndex: 2, seriesIndex: 0, value: [0, 1, 3] }));
    expect(request).not.toHaveBeenCalled();
    await act(async () => container.querySelector("button")?.click());
    expect(request).toHaveBeenCalledWith(1);
  } finally {
    await act(async () => root.unmount());
  }
});

it("plots [kx, ky] as x and y, preserves the displayed slice when choosing a new bin and separates the ridge", async () => {
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  const select = vi.fn();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const readout = () => container.querySelector("output")?.textContent;
  try {
    const plane = output(true);
    const renderSlice = (draftFrequencyHz?: number) => root.render(
      <SpaceTimeSpectrum output={plane} draftFrequencyHz={draftFrequencyHz} onSelectFrequencyHz={select} />,
    );
    await act(async () => renderSlice());
    const option = chart.optionBuilder(resolveScientificChartPalette());
    expect(option.series).toMatchObject([{
      data: [[0, 0, 1], [1, 0, 4], [0, 1, 2], [1, 1, 5], [0, 2, 3], [1, 2, 6]],
    }]);
    expect(select).not.toHaveBeenCalled();
    await act(async () => chart.onPointSelect?.({ dataIndex: 1, seriesIndex: 0, value: [1, 0, 4] }));
    expect(readout()).toBe("kₓ = 8 rad/µm · kᵧ = -5 rad/µm · f = 2 GHz · S = 4 1/Hz");
    const slider = container.querySelector('[role="slider"]');
    expect(slider?.getAttribute("aria-valuetext")).toBe("2 GHz");
    await act(async () => {
      slider?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(select).toHaveBeenCalledExactlyOnceWith(4e9);
    expect(slider?.getAttribute("aria-valuetext")).toBe("4 GHz");
    expect(readout()).toContain("f = 2 GHz");
    await act(async () => renderSlice(4e9));
    await act(async () => renderSlice(2e9));
    expect(slider?.getAttribute("aria-valuetext")).toBe("2 GHz");
    expect(select).toHaveBeenCalledTimes(1);
    await act(async () => container.querySelector<HTMLButtonElement>('[data-value="ridge"]')?.click());
    expect(readout()).toBe("kₓ = 8 rad/µm · kᵧ = 0 rad/µm · Peak f = 4 GHz");
    expect(container.querySelector('[role="slider"]')).toBeNull();
  } finally {
    await act(async () => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
  }
});
