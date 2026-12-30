// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { createAnalysisContextStore, createDerivedDatasetRegistry } from "@/kernel/analysis";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { FdmBlochJob, FdmBlochResult } from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import type { ScientificEChartProps } from "@/shared/charts/ScientificEChart";
import { FdmBlochWorkbench } from "./components/FdmBlochWorkbench";
import { blochBandData, blochSpatialData, suggestedBlochPath, validateBlochRequest } from "./fdmBlochModel";
import { BlochJobResource } from "./useFdmBloch";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("@/shared/charts/ScientificEChart", async (importOriginal) => {
  const original = await importOriginal<typeof import("@/shared/charts/ScientificEChart")>();
  return {
    ...original,
    ScientificEChart: ({ optionBuilder, onPointSelect }: ScientificEChartProps) => {
      const option = optionBuilder(original.resolveScientificChartPalette());
      return <button data-chart={JSON.stringify(option)}
        onClick={() => onPointSelect?.({ seriesIndex: 0, dataIndex: 2, value: [] })}>M point</button>;
    },
  };
});

const jobId = "0123456789abcdef0123456789abcdef";
const request = { path: "/user-data/film.zarr", route: "GXMYG" as const, intervals: 2, count: 4 };
const result: FdmBlochResult = {
  source_hash: "a".repeat(64), grid: [2, 1, 1], m0_dir: [1, 0, 0],
  cell_m: [5e-9, 5e-9, 5e-9], max_residual: 1e-8,
  samples: ["Γ", "X", "M", "Y", "Γ"].map((label, index) => ({
    sample_index: index, sample_id: `s${index}`, label,
    k_vector_rad_per_m: ["XM".includes(label) ? 1e6 : 0, "MY".includes(label) ? 1e6 : 0, 0],
    modes: [0, 1].map((mode) => ({
      mode_index: mode, branch_id: String(index === 2 ? 1 - mode : mode),
      frequency_hz: (1 + mode + index % 4) * 1e9, quantity_id: `k${index}m${mode}`,
      residual: 1e-8, overlap: 0.9,
    })),
  })),
};
const done: FdmBlochJob = { job_id: jobId, state: "succeeded", result, message: "Complete" };
const running: FdmBlochJob = { job_id: jobId, state: "running", message: "Sample 1" };
const vector = {
  dtype: "float64" as const, formatVersion: 2 as const, nComp: 6, pointCount: 2, valueCount: 12,
  grid: [2, 1, 1] as [number, number, number], quantityId: "k2m1",
  values: new Float64Array([0, 0, 1, 0.5, 0, -0.2, 0, 0, 0, 0, 0, 0]),
};

function mountWorkbench(client: Partial<ControlRoomApi["analysis"]["postprocessing"]["fdmBloch"]>) {
  const api = {
    analysis: { postprocessing: { fdmBloch: client } },
    getBaseUrl: () => "http://localhost:3200", getSessionScopeKey: () => null,
  } as unknown as ControlRoomApi;
  const store = createAnalysisContextStore({ activeModuleId: "analysis.dispersion" });
  const derived = createDerivedDatasetRegistry();
  const container = document.createElement("div");
  document.body.appendChild(container);
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  const root = createRoot(container);
  const render = (key: string) => (
    <KernelContext.Provider value={{ api, analysisContext: store, derivedDatasets: derived } as never}>
      <FdmBlochWorkbench key={key} api={api} scope={null} source={null}>Analytical reference</FdmBlochWorkbench>
    </KernelContext.Provider>
  );
  return { container, root, render, store, derived };
}

function fillInput(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("FDM Bloch Analyze", () => {
  it("validates the total field budget and accepts Γ without a trajectory", () => {
    expect(validateBlochRequest(request)).toEqual({ samples: 9, vectors: 36, error: null });
    expect(validateBlochRequest({ ...request, intervals: 16 })).toMatchObject({ error: expect.stringMatching(/256/) });
    expect(validateBlochRequest({ ...request, route: "G", count: 32 })).toMatchObject({ samples: 1, error: null });
    expect(suggestedBlochPath({
      kind: "standalone-file", id: "z", label: "film", path: request.path, format: "zarr_v3",
    })).toBe(request.path);
    const gamma = blochBandData(jobId, { ...result, samples: result.samples.slice(0, 1) });
    expect(gamma.modes.map((m) => m.frequencyGHz)).toEqual([1, 2]);
    expect(gamma.modes.every((m) => m.branchId === undefined)).toBe(true);
  });

  it("preserves repeated Γ, checks mode identity and rejects malformed fields", () => {
    const spectrum = blochBandData(jobId, result);
    expect(spectrum.samples.map((s) => s.kCoordRadPerUm)).toEqual([0, 1, 2, 3, 4]);
    expect(() => blochBandData(jobId, { ...result, samples: [result.samples[0], result.samples[0]] })).toThrow();
    expect(() => blochSpatialData(result, spectrum.modes[0], vector)).toThrow(/match/);
    const target = spectrum.modes[5];
    expect(() => blochSpatialData(result, target, { ...vector, values: new Float64Array(12).fill(NaN) })).toThrow();
    expect(() => blochSpatialData(result, target, { ...vector, grid: [1, 2, 1] })).toThrow();
    const data = blochSpatialData(result, target, vector);
    expect(Array.from(data.vector.imZ)).toEqual([-0.2, 0]);
    expect(data.m0Dir).toEqual([1, 0, 0]);
    expect(data.bounds).toEqual([-5e-9, 5e-9, -2.5e-9, 2.5e-9, -2.5e-9, 2.5e-9]);
  });

  it("marks only exact all-component zeros as missing Bloch vectors", () => {
    const target = blochBandData(jobId, result).modes[5];
    const grid: [number, number, number] = [7, 1, 1];
    const values = new Float64Array(42).fill(-0);
    for (let c = 0; c < 6; c++) values[c * 6 + c] = Number.MIN_VALUE;
    const field = blochSpatialData({ ...result, grid }, target, {
      ...vector, grid, values, pointCount: 7, valueCount: 42,
    });
    expect(field.supportMask).toEqual(Uint8Array.of(1, 1, 1, 1, 1, 1, 0));
  });

  it("can open another result after losing a running job without cancelling it", async () => {
    const otherId = "e".repeat(32);
    const client = {
      submit: vi.fn().mockResolvedValue(running),
      get: vi.fn().mockRejectedValueOnce(new Error("No published Bloch result for this job"))
        .mockResolvedValue({ ...done, job_id: otherId }),
      cancel: vi.fn(),
    };
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const { root, render, container } = mountWorkbench(client);
    const submit = () => container.querySelector<HTMLButtonElement>('button[type="submit"]')!.click();
    try {
      await act(async () => root.render(render("solo")));
      act(() => fillInput(container.querySelector<HTMLInputElement>("input")!, request.path));
      await act(async () => submit());
      await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
      expect(container.textContent).toContain("No published Bloch result for this job");
      const back = Array.from(container.querySelectorAll("button")).find((b) => b.textContent === "Back to jobs");
      expect(back).toBeDefined();
      act(() => back!.click());
      const input = container.querySelector<HTMLInputElement>("input")!;
      expect(input.value).toBe(jobId);
      act(() => fillInput(input, otherId));
      await act(async () => submit());
      expect(client.get).toHaveBeenLastCalledWith(otherId, expect.anything());
      expect(container.querySelector("[data-chart]")).toBeTruthy();
      expect(client.cancel).not.toHaveBeenCalled();
    } finally {
      act(() => root.unmount());
      container.remove();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });

  it("prevents late reads from undoing cancellation and checks the restored job ID", async () => {
    let finish!: (job: FdmBlochJob) => void;
    const client = {
      submit: vi.fn().mockResolvedValue(running),
      get: vi.fn().mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; })).mockResolvedValue(done),
      cancel: vi.fn().mockResolvedValue({ ...running, state: "cancelled" }), mode: vi.fn(),
    };
    const resource = new BlochJobResource(client);
    await resource.submit(request);
    const late = resource.refresh();
    await resource.refresh(true);
    finish(done);
    await late;
    expect(resource.get().job?.state).toBe("cancelled");
    expect(resource.get().bands).toBeNull();
    await resource.open("f".repeat(32));
    expect(resource.get().error).toMatch(/identity/);
    await resource.open(jobId);
    expect(resource.get().bands?.modes.length).toBe(10);
  });

  it("starts in an empty session, selects the tracked mode and keeps the result across split remount", async () => {
    const client = {
      submit: vi.fn().mockResolvedValue(done),
      mode: vi.fn().mockResolvedValue({ status: "ready", data: vector }),
    };
    const { container, root, render, store, derived } = mountWorkbench(client);
    try {
      await act(async () => root.render(render("solo")));
      const input = container.querySelector<HTMLInputElement>("input")!;
      const submit = () => container.querySelector<HTMLButtonElement>('button[type="submit"]')!;
      expect(submit().disabled).toBe(true);
      act(() => fillInput(input, request.path));
      expect(submit().disabled).toBe(false);
      await act(async () => submit().click());
      expect(client.submit).toHaveBeenCalledWith(request, expect.anything());
      expect(container.textContent).not.toContain("Analytical reference");
      const button = container.querySelector<HTMLButtonElement>("[data-chart]")!;
      const series = JSON.parse(button.dataset.chart!).series[0];
      expect(series.type).toBe("line");
      expect(series.markLine.data.map((mark: { name: string }) => mark.name)).toEqual(["Γ", "X", "M", "Y", "Γ"]);
      await act(async () => button.click());
      expect(client.mode).toHaveBeenCalledWith(jobId, 2, 1, expect.anything());
      expect(store.get().splitMode).toBe("split-2d");
      const ref = store.get().activeResultFieldRef!;
      expect(ref).toMatchObject({ modeIndex: 1, sampleIndex: 2, representation: "amplitude", discretization: "fdm", phasorConvention: "exp_plus_i_omega_t" });
      expect(derived.getPayload(ref.payloadLeaseId!)).toMatchObject({ kind: "fdm-grid", nx: 2 });
      act(() => store.setActiveResultFieldRef({ ...ref, representation: "phase" }));
      await act(async () => root.render(render("split")));
      expect(container.querySelector("[data-chart]")).toBeTruthy();
      await act(async () => container.querySelector<HTMLButtonElement>("[data-chart]")!.click());
      expect(client.mode).toHaveBeenCalledTimes(1);
      expect(store.get().activeResultFieldRef?.representation).toBe("phase");
    } finally {
      act(() => root.unmount());
      container.remove();
      vi.unstubAllGlobals();
    }
  });
});
