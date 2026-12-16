// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type {
  MfmLiftScanRequest,
  MfmLiftScanResource,
} from "@/kernel/api/apiTypes";
import type { ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";

import {
  buildMfmLiftScanRequest,
  buildMfmPythonReproductionSnippet,
  buildMfmSignalChartOption,
  buildMfmTerrainChartOption,
  createDefaultMfmLiftScanDraft,
  validateMfmLiftScanDraft,
} from "../mfmLiftScanModel";
import { MfmLiftScanPanel } from "./MfmLiftScanPanel";

const MOCK_PALETTE: ResolvedChartThemePalette = {
  theme: "dark",
  fontFamily: "Inter",
  monoFontFamily: "JetBrains Mono",
  symbolFontFamily: "STIX Two Text",
  fontSize: 12,
  background: "rgb(13 13 22)",
  panelBackground: "rgb(22 22 34)",
  fieldBackground: "rgb(17 17 27 / 0.55)",
  tooltipBackground: "rgb(30 30 46 / 0.84)",
  borderControl: "rgb(115 119 143)",
  borderSubtle: "rgb(205 214 244 / 0.12)",
  textPrimary: "rgb(205 214 244)",
  textSecondary: "rgb(186 194 222)",
  textMuted: "rgb(166 173 200)",
  accent: "rgb(137 180 250)",
  accentText: "rgb(137 180 250)",
  success: "rgb(166 227 161)",
  warning: "rgb(249 226 175)",
  danger: "rgb(243 139 168)",
  info: "rgb(137 220 235)",
  live: "rgb(148 226 213)",
  axisX: "rgb(243 139 168)",
  axisY: "rgb(166 227 161)",
  axisZ: "rgb(137 180 250)",
  series: ["rgb(137 180 250)", "rgb(148 226 213)"],
};

const capturedChartOptions: { ariaLabel: string; option: unknown }[] = [];

vi.mock("@/shared/charts/ScientificEChart", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/shared/charts/ScientificEChart")>();
  return {
    ...actual,
    ScientificEChart: ({
      ariaLabel,
      optionBuilder,
    }: {
      ariaLabel: string;
      optionBuilder: (palette: ResolvedChartThemePalette) => unknown;
    }) => {
      const option = optionBuilder(MOCK_PALETTE);
      capturedChartOptions.push({ ariaLabel, option });
      return <div data-chart-aria={ariaLabel} data-slot="mock-scientific-echart" />;
    },
  };
});

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useSceneResource: () => ({
    data: {
      objects: [{ id: "cgt_wrinkle", name: "CGT Wrinkle" }],
    },
    status: "ready",
  }),
}));

function sampleMfmResult(): MfmLiftScanResource {
  return {
    schema_version: "mfm_lift_scan.v1",
    status: "ready",
    object_id: "cgt_wrinkle",
    nx: 4,
    ny: 1,
    scan_points_m: [
      [-150e-9, 0, 50e-9],
      [-50e-9, 0, 82e-9],
      [50e-9, 0, 82e-9],
      [150e-9, 0, 50e-9],
    ],
    top_surface_z_m: [10e-9, 42e-9, 42e-9, 10e-9],
    Hz_Apm: [120, 480, -480, -120],
    dHz_dz: [-3e9, -1.2e10, 1.2e10, 3e9],
    d2Hz_dz2: [5e16, 2.4e17, -2.4e17, -5e16],
    dFz_dz: [6.2e-6, 3.0e-5, -3.0e-5, -6.2e-6],
    phase_rad: [-0.0062, -0.03, 0.03, 0.0062],
    phase_deg: [-0.355, -1.719, 1.719, 0.355],
    lift_m: 40e-9,
    tip_spec: {
      tip_moment_Am2: [0, 0, 1e-16],
      tip_moment_vector_Am2: [0, 0, 1e-16],
      tip_monopole_Am: 0,
      cantilever_q_over_k: 1e3,
    },
    pbc_periods_m: [null, 200e-9],
    pbc_images: [0, 2],
    source_kind: "fem_element",
    source_count: 1200,
    active_source_count: 860,
    phase_peak_to_peak_rad: 0.06,
    phase_peak_to_peak_deg: 3.438,
    min_clearance_m: 40e-9,
    airbox_cross_check: {
      sampled_count: 4,
      total_scan_points: 4,
      airbox_Hz_Apm: [119, 478, -479, -119],
      max_abs_diff_Apm: 2.0,
      rms_diff_Apm: 1.4,
      rel_l2_diff: 0.004,
      phi_grad_Hz_Apm: null,
      phi_rel_l2_diff: null,
    },
    field_revision: 12,
    scene_revision: 5,
    computed_at_unix_ms: 1700000000000,
    warnings: [],
  };
}

function setNativeInputValue(input: HTMLInputElement, nextValue: string) {
  const descriptor = Object.getOwnPropertyDescriptor(
    HTMLInputElement.prototype,
    "value",
  );
  descriptor?.set?.call(input, nextValue);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("MfmLiftScanPanel & mfmLiftScanModel", () => {
  let root: Root;
  let container: HTMLDivElement;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    capturedChartOptions.length = 0;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
  });

  it("validates fail-closed lift_m <= 0 and builds canonical MfmLiftScanRequest & Python snippet", () => {
    const base = createDefaultMfmLiftScanDraft();
    expect(validateMfmLiftScanDraft(base)).toBeNull();
    expect(validateMfmLiftScanDraft({ ...base, liftNm: 0 })).toMatch(/strictly positive/i);
    expect(validateMfmLiftScanDraft({ ...base, liftNm: -5 })).toMatch(/strictly positive/i);
    expect(validateMfmLiftScanDraft({ ...base, cantileverQOverK: 0 })).toMatch(/strictly positive/i);

    const req = buildMfmLiftScanRequest({
      ...base,
      objectId: "cgt_wrinkle",
      liftNm: 45,
      pbcImagesY: 3,
    });
    expect(req).toEqual({
      object_id: "cgt_wrinkle",
      lift_m: 45e-9,
      tip_moment_Am2: [0, 0, 1e-16],
      tip_monopole_Am: 0,
      cantilever_q_over_k: 1e3,
      nx: 48,
      ny: 1,
      pbc_images: [0, 3],
    });

    const snippet = buildMfmPythonReproductionSnippet({ ...base, liftNm: 45, pbcImagesY: 3 });
    expect(snippet).toContain("fm.analysis.MfmTipSpec(");
    expect(snippet).toContain("fm.analysis.compute_mfm_lift_scan(");
    expect(snippet).toContain("lift_m=4.5000e-8");
    expect(snippet).toContain("images=(0, 3)");
  });

  it("builds separate physical-unit ECharts options for signal and terrain-following lift profile", () => {
    const res = sampleMfmResult();
    const phaseOpt = buildMfmSignalChartOption(res, "phase_deg", MOCK_PALETTE) as {
      yAxis: { name: string };
      series: { name: string; data: [number, number][] }[];
    };
    expect(phaseOpt.yAxis.name).toBe("Δφ (deg)");
    expect(phaseOpt.series[0]!.data).toHaveLength(4);

    const gradOpt = buildMfmSignalChartOption(res, "dFz_dz", MOCK_PALETTE) as {
      yAxis: { name: string };
    };
    expect(gradOpt.yAxis.name).toBe("∂F_z/∂z (N/m)");

    const terrainOpt = buildMfmTerrainChartOption(res, MOCK_PALETTE) as {
      yAxis: { name: string };
      series: { name: string; data: [number, number][] }[];
    };
    expect(terrainOpt.yAxis.name).toBe("Elevation z (nm)");
    expect(terrainOpt.series).toHaveLength(2);
    expect(terrainOpt.series[1]!.data[1]![1] - terrainOpt.series[0]!.data[1]![1]).toBeCloseTo(40);
  });

  it("renders MfmLiftScanPanel, submits MfmLiftScanRequest, renders contrast KPIs, switches quantities, and enforces lift > 0", async () => {
    const evaluatedRequests: MfmLiftScanRequest[] = [];
    const onEvaluate = vi.fn(async (req: MfmLiftScanRequest) => {
      evaluatedRequests.push(req);
      return sampleMfmResult();
    });

    await act(async () => {
      root.render(<MfmLiftScanPanel onEvaluate={onEvaluate} />);
    });

    const computeBtn = Array.from(container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Compute MFM Scan"),
    );
    expect(computeBtn).toBeDefined();
    expect(computeBtn!.disabled).toBe(false);

    await act(async () => {
      computeBtn!.click();
    });

    expect(onEvaluate).toHaveBeenCalledTimes(1);
    expect(evaluatedRequests[0]!.lift_m!).toBeCloseTo(40e-9);
    expect(container.textContent).toContain("3.438 deg");
    expect(container.textContent).toContain("40.00 nm");
    expect(container.textContent).toContain("860 / 1200");
    expect(container.textContent).toContain("Airbox rel L2: 0.40%");

    // Switch quantity tab to ∂F_z/∂z and verify chart option updates to N/m
    const forceTab = Array.from(container.querySelectorAll('[role="tab"]')).find((el) =>
      el.textContent?.includes("∂F_z/∂z"),
    ) as HTMLButtonElement | undefined;
    expect(forceTab).toBeDefined();
    await act(async () => {
      forceTab!.click();
    });
    const lastSignalChart = capturedChartOptions
      .filter((entry) => entry.ariaLabel.startsWith("MFM lift-scan"))
      .at(-1);
    expect(lastSignalChart?.ariaLabel).toContain("dFz_dz");

    // Enter invalid lift <= 0 -> fail-closed alert and Compute button disabled
    const liftInput = container.querySelector(
      'input[aria-label="MFM lift height (nm)"]',
    ) as HTMLInputElement | null;
    expect(liftInput).not.toBeNull();
    await act(async () => {
      setNativeInputValue(liftInput!, "0");
    });
    expect(container.querySelector('[role="alert"]')?.textContent).toMatch(/strictly positive/i);
    expect(computeBtn!.disabled).toBe(true);
  });
});
