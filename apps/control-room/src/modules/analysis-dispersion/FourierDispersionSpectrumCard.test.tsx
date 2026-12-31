// @vitest-environment jsdom
import { act, useLayoutEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import { AnalysisContextStore, analysisRunCatalogStore } from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";

import { BlochDispersionBandCard } from "./components/BlochDispersionBandCard";
import { DISPERSION_RIGHT_TOOL_PANELS } from "./components/DispersionRightToolPanels";
import { FourierDispersionSpectrumCard } from "./components/FourierDispersionSpectrumCard";
import {
  buildFourierDispersionHeatmap,
  DEFAULT_DISPERSION_MATERIAL,
  formatScientificNumber,
  parseNativeFourierSpectrumPayload,
  pickNearestFourierMode,
  rankFourierModesAtK,
  type NativeEigenFourierSpectrumPayload,
} from "./dispersionModel";
import { dispersionModuleStore } from "./dispersionStore";
import { useDispersionSessionSync, useScopedDispersionSpectra } from "./useDispersionSessionSync";
import {
  syncBlochModeFieldSelection,
  syncFourierModeFieldSelection,
} from "./fourierColormap";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
}

const MOCK_PAYLOAD: NativeEigenFourierSpectrumPayload = {
  weighting: "fem_volume",
  components: ["x", "y", "z"],
  kVectorsRadPerM: [
    [-20e6, 0, 0],
    [-10e6, 0, 0],
    [0, 0, 0],
    [10e6, 0, 0],
    [20e6, 0, 0],
  ],
  modes: [
    {
      modeIndex: 0,
      frequencyGHz: 1.08,
      intensityTotal: [0.05, 0.2, 1.0, 0.2, 0.05],
      intensityByComponent: {
        x: [0.05, 0.2, 1.0, 0.2, 0.05],
        y: [0.01, 0.02, 0.1, 0.02, 0.01],
        z: [0.02, 0.1, 0.5, 0.1, 0.02],
      },
    },
    {
      modeIndex: 2,
      frequencyGHz: 1.35,
      intensityTotal: [0.1, 0.9, 0.1, 0.9, 0.1],
      intensityByComponent: {
        x: [0.1, 0.9, 0.1, 0.9, 0.1],
        y: [0.02, 0.1, 0.02, 0.1, 0.02],
        z: [0.05, 0.4, 0.05, 0.4, 0.05],
      },
    },
  ],
};

let container: HTMLDivElement | null = null;
let root: Root | null = null;

function mount(element: React.ReactNode): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(element);
  });
  return container;
}

afterEach(() => {
  if (root) {
    act(() => {
      root!.unmount();
    });
    root = null;
  }
  if (container) {
    container.remove();
    container = null;
  }
  dispersionModuleStore.reset();
});

describe("Interactive Fourier Dispersion Plot, Inspector & Mode Jump", () => {
  it("exposes Plot & Spectrum as the first right tool panel with colormap, dB/Linear range, and axis controls", () => {
    expect(DISPERSION_RIGHT_TOOL_PANELS[0]?.id).toBe("dispersion-plot");
    expect(DISPERSION_RIGHT_TOOL_PANELS[1]?.id).toBe("dispersion-ks");

    const PlotInspector = DISPERSION_RIGHT_TOOL_PANELS[0]!.Component;
    const contextStore = new AnalysisContextStore();
    dispersionModuleStore.setNativeFourierSpectrum(MOCK_PAYLOAD);

    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <PlotInspector moduleId="analysis.dispersion" />
      </KernelContext.Provider>,
    );

    const colormapSelect = host.querySelector<HTMLSelectElement>(
      'select[aria-label="Dispersion spectrum colormap"]',
    );
    expect(colormapSelect).toBeTruthy();
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(
        HTMLSelectElement.prototype,
        "value",
      )?.set;
      setter?.call(colormapSelect, "viridis");
      colormapSelect!.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(dispersionModuleStore.get().fourierColormap).toBe("viridis");
  });

  it("toggles the analytical model, heatmap and peaks independently", () => {
    const contextStore = new AnalysisContextStore();
    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <FourierDispersionSpectrumCard
          material={{ ...DEFAULT_DISPERSION_MATERIAL, referenceAzimuthDeg: 90 }}
          payload={MOCK_PAYLOAD}
          physicsRegime="de"
        />
      </KernelContext.Provider>,
    );
    const analytical = host.querySelector<HTMLButtonElement>('[role="switch"][aria-label="Toggle analytical model"]')!;
    const peaks = host.querySelector<HTMLButtonElement>('[role="switch"][aria-label="Toggle discrete eigenmode peaks"]')!;
    const heatmap = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Heatmap")!;
    expect(analytical.getAttribute("aria-checked")).toBe("false");
    act(() => analytical.click());
    expect(contextStore.get().analyticOverlayEnabled).toBe(true);
    act(() => analytical.click());
    expect(contextStore.get().analyticOverlayEnabled).toBe(false);
    expect(dispersionModuleStore.get().fourierShowHeatmap).toBe(true);
    expect(dispersionModuleStore.get().fourierShowPeaks).toBe(true);
    act(() => heatmap.click());
    expect(heatmap.getAttribute("aria-pressed")).toBe("false");
    expect(peaks.getAttribute("aria-checked")).toBe("true");
    act(() => peaks.click());
    expect(dispersionModuleStore.get().fourierShowPeaks).toBe(false);
    expect(dispersionModuleStore.get().fourierShowHeatmap).toBe(false);
  });

  it("binds a field from the current-study alias to its concrete run", () => {
    const source = { kind: "active-study", id: "active-study:current", sessionId: "session",
      runId: "current", status: "running", label: "Active" } as const;
    const context = new AnalysisContextStore({ activeSource: source });
    analysisRunCatalogStore.setRunsForTesting([], "live-A");
    const mode = { modeIndex: 2, frequencyGHz: 1.2, kCoordRadPerUm: 1, peakIntensity: 1,
      fieldAvailable: true, kVectorRadPerM: [1e6, 0, 0] as const };
    try {
      expect(syncFourierModeFieldSelection({ ...mode, runId: "live-A" }, context)?.runId).toBe("live-A");
      expect(syncFourierModeFieldSelection({ ...mode, runId: "obsolete-run" }, context)).toBeNull();
      expect(context.get().activeResultFieldRef?.runId).toBe("live-A");
    } finally {
      analysisRunCatalogStore.reset();
    }
  });

  it("clears the previous Bloch data while the next source is still loading", () => {
    function SessionSync() { useDispersionSessionSync(); return null; }
    const source = { kind: "active-study", id: "study-A", sessionId: "session",
      runId: "A", status: "running", label: "A" } as const;
    const context = new AnalysisContextStore({ activeSource: source });
    const api = { analysis: { frequencyDomain: { eigenFourierSpectrumV2: () => new Promise(() => {}) } } };
    mount(<KernelContext.Provider value={{ analysisContext: context, api } as never}><SessionSync /></KernelContext.Provider>);
    const stored = { samples: [], modes: [], axisLabel: "k", isCollinear: true,
      kMinRadPerUm: 0, kMaxRadPerUm: 1, fMinGHz: 1, fMaxGHz: 2, branchCount: 2 };
    act(() => dispersionModuleStore.setNativeBlochDispersion(stored));
    expect(dispersionModuleStore.get().nativeBlochDispersion).toBe(stored);
    act(() => context.setActiveSource({ ...source, id: "study-B", runId: "B", label: "B" }));
    expect(dispersionModuleStore.get().nativeBlochDispersion).toBeNull();
  });

  it("never renders the preceding run while waiting for the new source's effect", async () => {
    const source = { kind: "active-study", id: "study-A", sessionId: "session",
      runId: "A", status: "running", label: "A" } as const;
    const context = new AnalysisContextStore({ activeSource: source });
    const data = Object.freeze({ ...MOCK_PAYLOAD, runId: "A" });
    const api = { analysis: { frequencyDomain: { eigenFourierSpectrumV2: () => new Promise(() => {}) } } };
    const painted: (string | null)[] = [];
    function SessionSync() { useDispersionSessionSync(); return null; }
    function ReadSpectrum() {
      const { nativeFourierSpectrum } = useScopedDispersionSpectra();
      useLayoutEffect(() => { painted.push(nativeFourierSpectrum?.runId ?? null); });
      return null;
    }
    mount(
      <KernelContext.Provider value={{ analysisContext: context, api } as never}>
        <SessionSync />
        <ReadSpectrum />
      </KernelContext.Provider>,
    );
    act(() => dispersionModuleStore.setNativeFourierSpectrum(data));
    expect(painted.at(-1)).toBe("A");
    painted.length = 0;
    act(() => context.setActiveSource({ ...source, id: "study-B", runId: "B", label: "B" }));
    expect(painted.length).toBeGreaterThan(0);
    expect(painted).not.toContain("A");
  });

  it("rereads an initially absent Fourier spectrum when the catalog publishes", async () => {
    const source = {
      kind: "active-study", id: "active-study:current", runId: "current",
      sessionId: "session", status: "running", label: "Active",
    } as const;
    const context = new AnalysisContextStore({ activeSource: source });
    let published = false;
    const api = { analysis: { frequencyDomain: { eigenFourierSpectrumV2: async () => (
      published ? {
        status: "ready",
        run_id: "A",
        stage_id: "stage-1",
        revision: "r1",
        payload: {
          schema_version: "eigen_fourier_spectrum.v2",
          k_vectors_rad_per_m: [[0, 0, 0]],
          modes: [{ mode_index: 0, frequency_hz: 1e9, intensity_total: [1] }],
        },
      } : { status: "missing" }
    ) } } };
    function SessionSync() { useDispersionSessionSync(); return null; }
    mount(<KernelContext.Provider value={{ analysisContext: context, api } as never}><SessionSync /></KernelContext.Provider>);
    expect(dispersionModuleStore.get().nativeFourierSpectrum).toBeNull();
    published = true;
    await act(async () => analysisRunCatalogStore.setRunsForTesting([], null));
    expect(dispersionModuleStore.get().nativeFourierSpectrum?.modes).toHaveLength(1);
    analysisRunCatalogStore.reset();
  });

  it("does not query the old spectrum after a saved source changes", async () => {
    const source = { kind: "saved-run", id: "saved-run:B", runId: "B", label: "B", folderPath: "folder-B" } as const;
    const contextStore = new AnalysisContextStore({ activeSource: source });
    const mode = { modeIndex: 2, modeId: "mode-0002", frequencyGHz: 1.2, intensityTotal: [1], intensityByComponent: {} };
    const payload = { ...MOCK_PAYLOAD, runId: "A", generationId: "generation-A",
      kVectorsRadPerM: [[0, 0, 0]] as const, modes: [mode] };
    const calls: string[] = [];
    const api = { getSessionScopeKey: () => null,
      analysis: { eigen: { fourierQuery: async (runId: string) => { calls.push(runId); return {}; } } } };
    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore, api } as never}>
        <FourierDispersionSpectrumCard material={DEFAULT_DISPERSION_MATERIAL} payload={payload} physicsRegime="de" />
      </KernelContext.Provider>,
    );
    const row = host.querySelector<HTMLButtonElement>('[data-testid="fourier-single-point-list"] button')!;
    await act(async () => { row.click(); });
    expect(calls).toEqual([]);
    expect(contextStore.get().activeResultFieldRef).toBeNull();
  });

  it("uses the generation-pinned query at the clicked k and opens the returned sparse field", async () => {
    const source = { kind: "saved-run", id: "saved-run:strip", runId: "strip", label: "Strip", discretization: "fem" } as const;
    const contextStore = new AnalysisContextStore({ activeSource: source });
    const payload = { ...MOCK_PAYLOAD, runId: "strip", generationId: "gen-a" };
    const calls: number[] = [];
    const api = {
      getSessionScopeKey: () => null,
      analysis: { eigen: { fourierQuery: async (runId: string, query: { kx: number; generation_id?: string }) => {
        expect(runId).toBe("strip");
        expect(query.generation_id).toBe("gen-a");
        calls.push(query.kx);
        return {
          status: "ready", run_id: "strip", generation_id: "gen-a", sampling_mode: "exact_from_mode_fields",
          requested_k_rad_per_m: [query.kx, 0, 0], resolved_k_rad_per_m: [query.kx, 0, 0],
          candidates: [{ mode_index: 35, mode_id: "mode-0035", frequency_hz: 1.35e9,
            weight: 0.32, field_available: true, phase_alignment_rad: -0.75, cluster_size: 1 }],
        };
      } } },
    };
    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore, api } as never}>
        <FourierDispersionSpectrumCard material={DEFAULT_DISPERSION_MATERIAL} payload={payload} physicsRegime="de" />
      </KernelContext.Provider>,
    );
    const canvas = host.querySelector("canvas")!;
    Object.defineProperty(canvas, "getBoundingClientRect", {
      value: () => ({ left: 0, top: 0, width: 640, height: 360 }),
    });
    const pointer = { bubbles: true, button: 0, isPrimary: true, pointerId: 1, pointerType: "touch", clientX: 359, clientY: 108 };
    act(() => { canvas.dispatchEvent(new PointerEvent("pointerdown", pointer)); });
    await act(async () => { canvas.dispatchEvent(new PointerEvent("pointerup", pointer)); });
    expect(calls).toHaveLength(1);
    expect(payload.kVectorsRadPerM.map((k) => k[0])).not.toContain(calls[0]);
    expect(contextStore.get().activeResultFieldRef).toMatchObject({
      modeIndex: 35, generationId: "gen-a", runId: "strip", phaseAlignmentRad: -0.75,
      kVectorRadPerM: [calls[0], 0, 0],
    });
    expect(host.textContent).toContain("Exact k from mode fields");
  });

  it("checks a legacy single-k spectrum row against the saved generation", async () => {
    const source = { kind: "saved-run", id: "saved-run:strip", runId: "strip", label: "Strip", discretization: "fem" } as const;
    const contextStore = new AnalysisContextStore({ activeSource: source });
    const mode = { modeIndex: 35, modeId: "mode-0035", frequencyGHz: 1.2, intensityTotal: [1], intensityByComponent: {} };
    const payload = { ...MOCK_PAYLOAD, runId: "strip", generationId: "gen-a",
      kVectorsRadPerM: [[0, 0, 0]] as const, modes: [mode] };
    const api = {
      getSessionScopeKey: () => null,
      analysis: { eigen: { fourierQuery: async () => ({
        status: "ready", run_id: "strip", generation_id: "gen-a",
        candidates: [{ mode_index: 35, field_available: true, phase_alignment_rad: 1.1 }],
      }) } },
    };
    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore, api } as never}>
        <FourierDispersionSpectrumCard material={DEFAULT_DISPERSION_MATERIAL} payload={payload} physicsRegime="de" />
      </KernelContext.Provider>,
    );
    const row = host.querySelector<HTMLButtonElement>('[data-testid="fourier-single-point-list"] button')!;
    await act(async () => { row.click(); });
    expect(contextStore.get().activeResultFieldRef).toMatchObject({ modeIndex: 35, phaseAlignmentRad: 1.1 });
    expect(host.textContent).toContain("3D Field Ready");
  });

  it("jumps from a selected dispersion mode directly to 2D/3D spatial visualization", () => {
    const contextStore = new AnalysisContextStore({
      activeSource: {
        kind: "saved-run",
        id: "saved-run:run-test-disp",
        runId: "run-test-disp",
        label: "Dispersion #1",
        discretization: "fem",
      },
    });
    dispersionModuleStore.setNativeFourierSpectrum(MOCK_PAYLOAD);
    dispersionModuleStore.setSelectedFourierMode({
      modeIndex: 2,
      frequencyGHz: 1.35,
      kCoordRadPerUm: 10,
      peakIntensity: 0.9,
      fieldAvailable: true,
      kVectorRadPerM: [10e6, 0, 0],
    });

    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <FourierDispersionSpectrumCard
          material={DEFAULT_DISPERSION_MATERIAL}
          payload={MOCK_PAYLOAD}
          physicsRegime="de"
        />
      </KernelContext.Provider>,
    );

    const actionBar = host.querySelector('[data-testid="dispersion-selected-mode-bar"]');
    expect(actionBar).toBeTruthy();
    expect(actionBar?.textContent).toContain("Mode #3");

    const buttons = Array.from(actionBar!.querySelectorAll("button"));
    const btn2d = buttons.find((b) => b.textContent?.trim() === "+2D");
    const btn3d = buttons.find((b) => b.textContent?.trim() === "+3D");
    expect(btn2d).toBeTruthy();
    expect(btn3d).toBeTruthy();

    act(() => {
      btn2d!.click();
    });
    expect(contextStore.get().splitMode).toBe("split-2d");
    expect(contextStore.get().activeResultFieldRef?.quantityId).toBe(
      "analysis:eigen:sample-0000:mode-0002",
    );
    expect(contextStore.get().activeResultFieldRef?.runId).toBe("run-test-disp");

    act(() => {
      btn3d!.click();
    });
    expect(contextStore.get().splitMode).toBe("split-3d");
  });

  it("live-updates activeResultFieldRef on canvas click when split 2D/3D is already open and distinguishes modes at the same frequency", () => {
    const sameFreqPayload: NativeEigenFourierSpectrumPayload = {
      schemaVersion: "eigen_fourier_spectrum.v1",
      weighting: "fem_volume",
      components: ["x", "y", "z"],
      kVectorsRadPerM: [
        [-30e6, 0, 0],
        [-20e6, 0, 0],
        [-10e6, 0, 0],
        [0, 0, 0],
        [10e6, 0, 0],
        [20e6, 0, 0],
        [30e6, 0, 0],
      ],
      modes: [
        // Symmetric standing bulk mode at f=1.01 GHz, k=±10 rad/um
        {
          modeIndex: 14,
          frequencyGHz: 1.007,
          frequencyImagGHz: null,
          fieldAvailable: true,
          intensityTotal: [0.02, 0.05, 1.0, 0.05, 0.95, 0.05, 0.02],
          intensityByComponent: {},
        },
        // Symmetric standing edge mode at f=1.01 GHz, k=±30 rad/um
        {
          modeIndex: 15,
          frequencyGHz: 1.008,
          frequencyImagGHz: null,
          fieldAvailable: true,
          intensityTotal: [1.0, 0.05, 0.02, 0.01, 0.02, 0.05, 0.8],
          intensityByComponent: {},
        },
        // Asymmetric/nonreciprocal +k mode at f=1.97 GHz, k=+30 rad/um (tiny mirror weight)
        {
          modeIndex: 108,
          frequencyGHz: 1.97,
          frequencyImagGHz: null,
          fieldAvailable: true,
          intensityTotal: [0.05, 0.01, 0.01, 0.01, 0.01, 0.02, 1.0],
          intensityByComponent: {},
        },
        // Distinct asymmetric -k mode at f=1.98 GHz, k=-30 rad/um
        {
          modeIndex: 109,
          frequencyGHz: 1.98,
          frequencyImagGHz: null,
          fieldAvailable: true,
          intensityTotal: [1.0, 0.02, 0.01, 0.01, 0.01, 0.01, 0.04],
          intensityByComponent: {},
        },
      ],
    };

    const grid = buildFourierDispersionHeatmap(sameFreqPayload);

    // 1. Different |k| branches at the same frequency resolve to distinct modes
    const edgePick = pickNearestFourierMode(grid, -30, 1.008, { payload: sameFreqPayload });
    const bulkPick = pickNearestFourierMode(grid, -10, 1.008, { payload: sameFreqPayload });
    expect(edgePick?.modeIndex).toBe(15);
    expect(edgePick?.isSymmetricStandingWave).toBe(true);
    expect(edgePick?.mirrorKCoordRadPerUm).toBeCloseTo(30, 4);
    expect(bulkPick?.modeIndex).toBe(14);
    expect(bulkPick?.isSymmetricStandingWave).toBe(true);

    // 2. Nonreciprocal +k vs -k modes at ~1.975 GHz do NOT falsely mirror onto each other
    const posAsym = pickNearestFourierMode(grid, 30, 1.973, { payload: sameFreqPayload });
    const negAsym = pickNearestFourierMode(grid, -30, 1.973, { payload: sameFreqPayload });
    expect(posAsym?.modeIndex).toBe(108);
    expect(posAsym?.isSymmetricStandingWave).toBe(false);
    expect(negAsym?.modeIndex).toBe(109);
    expect(negAsym?.isSymmetricStandingWave).toBe(false);

    // 3. Clicking the canvas while split-2d is already open updates activeResultFieldRef immediately
    const contextStore = new AnalysisContextStore({
      activeSource: {
        kind: "saved-run",
        id: "saved-run:run-live-test",
        runId: "run-live-test",
        label: "CoFeB 160",
        discretization: "fem",
      },
    });
    contextStore.setSplitMode("split-2d");
    dispersionModuleStore.setNativeFourierSpectrum(sameFreqPayload);

    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <FourierDispersionSpectrumCard
          material={DEFAULT_DISPERSION_MATERIAL}
          payload={sameFreqPayload}
          physicsRegime="de"
        />
      </KernelContext.Provider>,
    );

    const canvas = host.querySelector("canvas")!;
    Object.defineProperty(canvas, "getBoundingClientRect", {
      value: () => ({ left: 0, top: 0, width: 640, height: 360, right: 640, bottom: 360 }),
    });

    // Plot interior for width=640, showColorbar=true: padLeft=58, padRight=72, plotW=510, padTop=18, plotH=300
    const clickPlot = (kTarget: number, fTarget: number) => {
      const kMin = grid.kCellEdgesRadPerUm[0]!;
      const kMax = grid.kCellEdgesRadPerUm[grid.nK]!;
      const rx = (kTarget - kMin) / (kMax - kMin);
      const ry = (fTarget - grid.fMinGHz) / (grid.fMaxGHz - grid.fMinGHz);
      const clientX = 58 + rx * 510;
      const clientY = 18 + (1 - ry) * 300;
      act(() => {
        canvas.dispatchEvent(
          new PointerEvent("pointerdown", { bubbles: true, button: 0, isPrimary: true, pointerId: 1, clientX, clientY }),
        );
      });
      act(() => {
        canvas.dispatchEvent(
          new PointerEvent("pointerup", { bubbles: true, button: 0, isPrimary: true, pointerId: 1, clientX, clientY }),
        );
      });
    };

    // Click edge mode (k=-30, f=1.008) -> live-updates activeResultFieldRef to mode-0015
    clickPlot(-30, 1.008);
    expect(contextStore.get().splitMode).toBe("split-2d");
    expect(contextStore.get().activeResultFieldRef?.quantityId).toBe(
      "analysis:eigen:sample-0000:mode-0015",
    );
    expect(contextStore.get().activeResultFieldRef?.wavevectorLabel).toContain("±30.00");

    // Preserve user's chosen phasor representation when switching modes via click
    contextStore.setActiveResultFieldRef({
      ...contextStore.get().activeResultFieldRef!,
      representation: "phasor",
    });

    // Click bulk mode at same frequency (k=-10, f=1.008) WITHOUT clicking +2D again -> immediately reloads mode-0014
    clickPlot(-10, 1.008);
    expect(contextStore.get().splitMode).toBe("split-2d");
    expect(contextStore.get().activeResultFieldRef?.quantityId).toBe(
      "analysis:eigen:sample-0000:mode-0014",
    );
    expect(contextStore.get().activeResultFieldRef?.representation).toBe("phasor");

    // Bloch mode click helper also live-syncs activeResultFieldRef without changing splitMode
    syncBlochModeFieldSelection(
      {
        id: "sample-0003:mode-0001",
        label: "Mode 2",
        sampleIndex: 3,
        modeIndex: 1,
        frequencyGHz: 2.15,
        kVectorRadPerM: [12e6, 0, 0],
        kCoordRadPerUm: 12,
        sampleId: "sample-0003",
        sampleLabel: "X",
        discretization: "fem",
        hasSpatialVector: true,
        quantityId: "analysis:eigen:sample-0003:mode-0001",
      },
      contextStore,
    );
    expect(contextStore.get().splitMode).toBe("split-2d");
    expect(contextStore.get().activeResultFieldRef?.quantityId).toBe(
      "analysis:eigen:sample-0003:mode-0001",
    );
    expect(contextStore.get().activeResultFieldRef?.kProvenance).toBe("bloch");
  });

  it("finite_mode_selection_preserves_run_generation: covers single-k, signed +-k, degenerate cluster, missing 3D field, and generation pinning", () => {
    // 1) Parse v2 single-point explicit k projection & render single-k candidate list
    const singlePointRaw = {
      schema_version: "eigen_fourier_spectrum.v2",
      weighting: "fem_volume",
      normalization: "v2_volume_weighted_mean",
      run_id: "run-alpha",
      generation_id: "gen-alpha-1",
      components: ["z"],
      k_vectors_rad_per_m: [[0, 9.5e6, 0]],
      modes: [
        {
          mode_index: 4,
          mode_id: "mode-0004",
          frequency_hz: 1.42e9,
          intensity_total: [0.85],
          intensity_by_component: { z: [0.85] },
          field_available: false,
        },
        {
          mode_index: 5,
          mode_id: "mode-0005",
          frequency_hz: 1.421e9,
          intensity_total: [0.62],
          intensity_by_component: { z: [0.62] },
          field_available: true,
        },
      ],
    };
    const parsedSingle = parseNativeFourierSpectrumPayload(singlePointRaw);
    expect(parsedSingle).not.toBeNull();
    expect(parsedSingle!.schemaVersion).toBe("eigen_fourier_spectrum.v2");
    expect(parsedSingle!.kVectorsRadPerM).toHaveLength(1);

    const contextStore = new AnalysisContextStore({
      activeSource: {
        kind: "saved-run",
        id: "saved-run:run-alpha",
        runId: "run-alpha",
        label: "Run Alpha",
        discretization: "fem",
      },
    });
    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <FourierDispersionSpectrumCard
          material={DEFAULT_DISPERSION_MATERIAL}
          payload={parsedSingle!}
          physicsRegime="de"
        />
      </KernelContext.Provider>,
    );
    expect(host.textContent).toContain("Spatial mode projection");
    expect(host.textContent).toContain("v2_volume_weighted_mean");
    const singleList = host.querySelector('[data-testid="fourier-single-point-list"]');
    expect(singleList).toBeTruthy();
    expect(singleList!.textContent).toContain("mode-0004");
    expect(singleList!.textContent).toContain("[no 3D field]");
    expect(singleList!.textContent).toContain("frequency group ×2");

    // Clicking a mode saved without 3D field keeps selection interactive and flags missing field
    const firstBtn = singleList!.querySelector("button");
    act(() => {
      firstBtn!.click();
    });
    expect(dispersionModuleStore.get().selectedFourierMode?.modeId).toBe("mode-0004");
    expect(contextStore.get().activeResultFieldRef).toBeNull();
    expect(
      host.querySelector('[data-testid="dispersion-selected-mode-bar"]')?.textContent,
    ).toContain("Spectrum only");
    expect(
      host.querySelector('[data-testid="dispersion-selected-mode-bar"]')?.textContent,
    ).toContain("k = (0.00, 9.50, 0.00)");
    // The full single-k list is the only candidate control in this view.
    expect(host.querySelectorAll('[data-testid="fourier-single-point-list"]')).toHaveLength(1);
    expect(host.querySelector('[data-testid="fourier-k-candidates-strip"]')).toBeNull();

    // 2) Signed +k vs -k separation and the sum of sampled modal powers.
    const signedPayload: NativeEigenFourierSpectrumPayload = {
      schemaVersion: "eigen_fourier_spectrum.v2",
      weighting: "fem_volume",
      normalization: "v2_volume_weighted_mean",
      runId: "run-beta",
      generationId: "gen-beta-2",
      components: ["z"],
      kVectorsRadPerM: [
        [-10e6, 0, 0],
        [0, 0, 0],
        [10e6, 0, 0],
      ],
      modes: [
        {
          modeIndex: 10,
          modeId: "mode-0010",
          frequencyGHz: 1.500,
          intensityTotal: [0.02, 0.01, 0.91],
          intensityByComponent: { z: [0.02, 0.01, 0.91] },
          fieldAvailable: true,
        },
        {
          modeIndex: 11,
          modeId: "mode-0011",
          frequencyGHz: 1.501,
          intensityTotal: [0.88, 0.01, 0.03],
          intensityByComponent: { z: [0.88, 0.01, 0.03] },
          fieldAvailable: true,
        },
      ],
    };
    const rankPlus = rankFourierModesAtK(signedPayload, [10e6, 0, 0], {
      component: "z",
      clusterTolGHz: 0.005,
    });
    const rankMinus = rankFourierModesAtK(signedPayload, [-10e6, 0, 0], {
      component: "z",
      clusterTolGHz: 0.005,
    });
    expect(rankPlus?.samplingMode).toBe("exact_grid_sample");
    expect(rankPlus?.candidates[0]?.modeId).toBe("mode-0010");
    expect(rankMinus?.candidates[0]?.modeId).toBe("mode-0011");
    expect(rankPlus?.clusters).toHaveLength(1);
    expect(rankPlus?.clusters[0]?.modeIds).toEqual(["mode-0010", "mode-0011"]);
    expect(rankPlus?.clusters[0]?.sampledPowerSum).toBeCloseTo(0.94, 6);

    const partialPayload = {
      ...signedPayload,
      modes: [signedPayload.modes[0]!, { ...signedPayload.modes[1]!, intensityByComponent: {} }],
    };
    const rankPartial = rankFourierModesAtK(partialPayload, [-10e6, 0, 0], { component: "z" });
    expect(rankPartial?.candidates.map((mode) => mode.modeId)).toEqual(["mode-0010"]);

    // Nearest grid sample indicator when querying off-grid k*
    const rankOffGrid = rankFourierModesAtK(signedPayload, [12.5e6, 0, 0], {
      component: "z",
    });
    expect(rankOffGrid?.samplingMode).toBe("nearest_grid_sample");
    expect(rankOffGrid?.resolvedKRadPerM).toEqual([10e6, 0, 0]);

    // 3) Run & generation pinning: switching activeSource to run-beta rejects stale run-alpha or wrong-generation updates
    act(() => {
      contextStore.setActiveSource({
        kind: "saved-run",
        id: "saved-run:run-beta",
        runId: "run-beta",
        label: "Run Beta",
        discretization: "fem",
      });
    });
    let staleRejected: ReturnType<typeof syncFourierModeFieldSelection> = null;
    let wrongGenRejected: ReturnType<typeof syncFourierModeFieldSelection> = null;
    let acceptedBeta: ReturnType<typeof syncFourierModeFieldSelection> = null;
    act(() => {
      staleRejected = syncFourierModeFieldSelection(
        {
          modeIndex: 4,
          modeId: "mode-0004",
          frequencyGHz: 1.42,
          kCoordRadPerUm: 9.5,
          peakIntensity: 0.85,
          runId: "run-alpha",
          generationId: "gen-alpha-1",
        },
        contextStore,
      );
      wrongGenRejected = syncFourierModeFieldSelection(
        {
          modeIndex: 10,
          modeId: "mode-0010",
          frequencyGHz: 1.5,
          kCoordRadPerUm: 10,
          peakIntensity: 0.91,
          runId: "run-beta",
          fieldAvailable: true,
          generationId: "gen-beta-1-stale",
        },
        contextStore,
        { expectedGenerationId: "gen-beta-2" },
      );
      acceptedBeta = syncFourierModeFieldSelection(
        {
          modeIndex: 10,
          modeId: "mode-0010",
          frequencyGHz: 1.5,
          kCoordRadPerUm: 10,
          peakIntensity: 0.91,
          runId: "run-beta",
          fieldAvailable: true,
          kVectorRadPerM: [10e6, 0, 0],
          generationId: "gen-beta-2",
        },
        contextStore,
        { expectedGenerationId: "gen-beta-2" },
      );
    });
    expect(staleRejected).toBeNull();
    expect(wrongGenRejected).toBeNull();
    expect(acceptedBeta!.runId).toBe("run-beta");
    expect(acceptedBeta!.generationId).toBe("gen-beta-2");
    expect(acceptedBeta!.modeId).toBe("mode-0010");

    // Audit H7: Asymmetric k-grid must match true -k partner by vector norm, not reversed array index
    const asymPayload: NativeEigenFourierSpectrumPayload = {
      schemaVersion: "eigen_fourier_spectrum.v2",
      weighting: "fem_volume",
      normalization: "v2_volume_weighted_mean",
      components: ["z"],
      kVectorsRadPerM: [
        [-5e6, 0, 0],
        [0, 0, 0],
        [5e6, 0, 0],
        [10e6, 0, 0],
        [20e6, 0, 0],
      ],
      modes: [
        {
          modeIndex: 0,
          modeId: "mode-0000",
          frequencyGHz: 1.2,
          // Strong at +5 and -5 (indices 2 and 0)
          intensityTotal: [0.9, 0.05, 1.0, 0.02, 0.01],
          intensityByComponent: { z: [0.9, 0.05, 1.0, 0.02, 0.01] },
        },
        {
          modeIndex: 1,
          modeId: "mode-0001",
          frequencyGHz: 2.1,
          // Strong at +20 (index 4), reversed index 0 is -5 (NOT -20!)
          intensityTotal: [0.85, 0.02, 0.02, 0.05, 1.0],
          intensityByComponent: { z: [0.85, 0.02, 0.02, 0.05, 1.0] },
        },
      ],
    };
    const asymGrid = buildFourierDispersionHeatmap(asymPayload, { component: "z" });
    expect(asymGrid.modePeaks[0]?.kCoordRadPerUm).toBeCloseTo(5, 6);
    expect(asymGrid.modePeaks[0]?.mirrorKCoordRadPerUm).toBeCloseTo(-5, 6);
    expect(asymGrid.modePeaks[1]?.kCoordRadPerUm).toBeCloseTo(20, 6);
    expect(asymGrid.modePeaks[1]?.mirrorKCoordRadPerUm).toBeNull();
  });

  it("surfaces mode-count truncation warnings on Fourier spectrum cards and auto-selects ks_matrix for thicker synced films", async () => {
    const truncatedParsed = parseNativeFourierSpectrumPayload({
      schema_version: "eigen_fourier_spectrum.v2",
      weighting: "fem_volume",
      normalization: "v2_volume_weighted_mean",
      solved_mode_count: 160,
      requested_mode_count: 160,
      window_frequency_max_hz: 3.8e9,
      highest_mode_frequency_hz: 2.45e9,
      spectrum_truncated_by_mode_count: true,
      components: ["z"],
      k_vectors_rad_per_m: [[-10e6, 0, 0], [0, 0, 0], [10e6, 0, 0]],
      modes: [
        {
          mode_index: 0,
          frequency_hz: 2.45e9,
          intensity_total: [0.2, 1.0, 0.2],
          intensity_by_component: { z: [0.2, 1.0, 0.2] },
        },
      ],
    });
    expect(truncatedParsed).toMatchObject({
      solvedModeCount: 160,
      requestedModeCount: 160,
      windowFrequencyMaxHz: 3.8e9,
      highestModeFrequencyHz: 2.45e9,
      spectrumTruncatedByModeCount: true,
    });

    const contextStore = new AnalysisContextStore();
    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <FourierDispersionSpectrumCard
          material={{ ...DEFAULT_DISPERSION_MATERIAL, waveguideWidthNm: 700, referenceAzimuthDeg: 90 }}
          payload={truncatedParsed!}
          physicsRegime="dipolar_saddle"
        />
      </KernelContext.Provider>,
    );
    const warning = host.querySelector('[data-testid="fourier-mode-truncation-warning"]');
    expect(warning).toBeTruthy();
    expect(warning?.textContent).toContain("160 / 160 modes solved");
    expect(warning?.textContent).toContain("2.45 GHz");
    expect(warning?.textContent).toContain("3.80 GHz");

    // Verify useDispersionSessionSync selects ks_matrix for d >= 15 nm and ks_diagonal for d < 15 nm
    function SessionSync() {
      useDispersionSessionSync();
      return null;
    }
    let filmThicknessM = 30e-9;
    const syncContext = new AnalysisContextStore({
      activeSource: {
        kind: "active-study",
        id: "study-thick",
        sessionId: "sess",
        runId: "run-thick",
        status: "running",
        label: "Thick",
      },
    });
    const api = {
      getSessionScopeKey: () => null,
      model: {
        scene: async () => ({
          scene_document: {
            materials: [{ id: "cofeb", name: "CoFeB", properties: { Ms: 1.2e6, Aex: 15e-12 } }],
            objects: [{ id: "strip", name: "Strip", geometry: { kind: "box", size: [2.3e-6, 0.7e-6, filmThicknessM] } }],
            study: { external_field: [0, 0.05, 0] },
          },
        }),
      },
      analysis: { frequencyDomain: { eigenFourierSpectrumV2: () => new Promise(() => {}) } },
    };
    dispersionModuleStore.reset();
    mount(
      <KernelContext.Provider value={{ analysisContext: syncContext, api } as never}>
        <SessionSync />
      </KernelContext.Provider>,
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 15));
    });
    expect(dispersionModuleStore.get().material.d_nm).toBe(30);
    expect(dispersionModuleStore.get().material.model).toBe("ks_matrix");

    filmThicknessM = 5e-9;
    await act(async () => {
      syncContext.setActiveSource({
        kind: "active-study",
        id: "study-thin",
        sessionId: "sess",
        runId: "run-thin",
        status: "running",
        label: "Thin",
      });
      await new Promise((r) => setTimeout(r, 15));
    });
    expect(dispersionModuleStore.get().material.d_nm).toBe(5);
    expect(dispersionModuleStore.get().material.model).toBe("ks_diagonal");
  });

  it("renders BlochDispersionBandCard on non-collinear BZ paths with physical arc-length coordinates and analytical overlay", () => {
    const diagCoord = 10 + 10 + 10 * Math.SQRT2;
    const blochPayload = {
      samples: [
        { sampleIndex: 0, sampleId: "s0", label: "Γ", kVectorRadPerM: [0, 0, 0] as const, kCoordRadPerUm: 0 },
        { sampleIndex: 1, sampleId: "s1", label: "X", kVectorRadPerM: [10e6, 0, 0] as const, kCoordRadPerUm: 10 },
        { sampleIndex: 2, sampleId: "s2", label: "M", kVectorRadPerM: [10e6, 10e6, 0] as const, kCoordRadPerUm: 20 },
        { sampleIndex: 3, sampleId: "s3", label: "Γ", kVectorRadPerM: [0, 0, 0] as const, kCoordRadPerUm: diagCoord },
      ],
      modes: [
        {
          id: "s0:m0",
          sampleIndex: 0,
          sampleId: "s0",
          sampleLabel: "Γ",
          modeIndex: 0,
          branchId: "0",
          label: "Mode 1",
          frequencyGHz: 8.5,
          kVectorRadPerM: [0, 0, 0] as const,
          kCoordRadPerUm: 0,
          hasSpatialVector: true,
          discretization: "fem" as const,
        },
        {
          id: "s2:m0",
          sampleIndex: 2,
          sampleId: "s2",
          sampleLabel: "M",
          modeIndex: 0,
          branchId: "0",
          label: "Mode 1",
          frequencyGHz: 14.2,
          kVectorRadPerM: [10e6, 10e6, 0] as const,
          kCoordRadPerUm: 20,
          hasSpatialVector: true,
          discretization: "fem" as const,
        },
        {
          id: "s3:m0",
          sampleIndex: 3,
          sampleId: "s3",
          sampleLabel: "Γ",
          modeIndex: 0,
          branchId: "0",
          label: "Mode 1",
          frequencyGHz: 8.5,
          kVectorRadPerM: [0, 0, 0] as const,
          kCoordRadPerUm: diagCoord,
          hasSpatialVector: true,
          discretization: "fem" as const,
        },
      ],
      axisLabel: "Path s (rad/μm)",
      isCollinear: false,
      kMinRadPerUm: 0,
      kMaxRadPerUm: diagCoord,
      fMinGHz: 8.5,
      fMaxGHz: 14.2,
      branchCount: 1,
      branchTracking: "tracked" as const,
    };
    const contextStore = new AnalysisContextStore();
    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <BlochDispersionBandCard
          payload={blochPayload}
          material={{ ...DEFAULT_DISPERSION_MATERIAL, referenceAzimuthDeg: 90 }}
          physicsRegime="dipolar_saddle"
        />
      </KernelContext.Provider>,
    );
    expect(host.querySelector('[data-slot="bloch-dispersion-band-card"]')).toBeTruthy();
    expect(host.textContent).toContain("Bloch / Floquet KPath — 4 k-points");
    expect(host.textContent).toContain(formatScientificNumber(diagCoord, 1));
  });
});
