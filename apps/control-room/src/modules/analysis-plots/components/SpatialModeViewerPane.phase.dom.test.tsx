// @vitest-environment jsdom
import { act, StrictMode, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import {
  createAnalysisContextStore,
  type ActiveResultFieldRef,
} from "@/kernel/analysis";
import { instanceTabVisibility } from "@/kernel/layout/instanceTabVisibility";
import { AnalysisFieldOverlayPhaseClock } from "@/kernel/visualization/AnalysisFieldOverlayPhaseClock";

const probes = vi.hoisted(() => ({
  chordDraws: 0,
  compareDraws: 0,
  exportedPhases: [] as number[],
  paneRenders: 0,
  planar: [] as { sampleIdentity: string; scalar: Float32Array; onFrameRendered?: () => void }[],
  volume: [] as { scalarValues: Float32Array }[],
}));

vi.mock("@/modules/field-map/public", async (importActual) => ({
  ...(await importActual<object>()),
  StandalonePlanarFieldViewer: (props: (typeof probes.planar)[number]) => {
    probes.planar.push(props);
    return <div data-testid="planar" />;
  },
}));
vi.mock("@/modules/viewport-3d/public", () => ({
  captureStandaloneViewport3DCanvas: vi.fn(),
  captureStandaloneViewport3DPng: vi.fn(),
  StandaloneFieldViewport3D: ({ geometry }: { geometry: { scalarValues: Float32Array } }) => {
    probes.volume.push({ scalarValues: geometry.scalarValues });
    return <div data-testid="volume" />;
  },
}));
vi.mock("@/shared/export-3d", () => ({
  captureElementCanvasesPng: vi.fn(),
  captureElementCanvasesToCanvas: vi.fn(),
  downloadBlob: vi.fn(),
  exportAnimatedModeSequence: vi.fn(),
  resolvePlotPngFilename: vi.fn(),
  waitForAnimationFrames: vi.fn(),
}));
vi.mock("@/shared/export-3d/Plot3DExportDialog", () => ({
  Plot3DExportDialog: ({
    model3DConfig,
  }: {
    model3DConfig: { onExport3D: (request: object) => Promise<void> } | null;
  }) => (
    <button
      data-testid="export"
      onClick={() => void model3DConfig?.onExport3D({ format: "glb", toggles: {} })}
      type="button"
    />
  ),
}));
vi.mock("./spatialModeExport", () => ({
  exportSpatialMode3DModelFile: async (input: { phaseRad: number }) => {
    probes.exportedPhases.push(input.phaseRad);
  },
  suggestedSpatialModeFilenameStem: () => "mode",
  summarizeSpatialMode3DExport: () => ({
    canAnimate: true,
    discretizationLabel: "FDM",
    hasVectors: true,
    summaryMeta: "",
    warnings: [],
  }),
}));
vi.mock("./spatialModeViewerModel", async (importActual) => {
  const actual = await importActual<typeof import("./spatialModeViewerModel")>();
  return {
    ...actual,
    formatFrequencyGHz: (value: number | null | undefined) => {
      if (value === PANE_FREQUENCY_HZ) probes.paneRenders += 1;
      return actual.formatFrequencyGHz(value);
    },
    renderModeChordCutToCanvas: () => {
      probes.chordDraws += 1;
    },
    renderSpatialMode2DToCanvas: () => {
      probes.compareDraws += 1;
    },
    renderModeDifferenceToCanvas: vi.fn(),
  };
});

import { SpatialModeViewerPane } from "./SpatialModeViewerPane";
import type { SpatialRegularGridFieldData } from "./spatialModeViewerModel";

const PANE_FREQUENCY_HZ = 5.25e9;
const NX = 4;

/** Spatially uniform m_x = cos(phase) so chord zero crossings stay constant. */
function uniformMode(): SpatialRegularGridFieldData {
  const zeros = () => new Float64Array(NX * NX);
  return {
    kind: "fdm-grid",
    nx: NX,
    ny: NX,
    nz: 1,
    bounds: [0, 4e-8, 0, 4e-8, 0, 1e-8],
    vector: {
      reX: zeros().fill(1),
      imX: zeros(),
      reY: zeros(),
      imY: zeros(),
      reZ: zeros(),
      imZ: zeros(),
    },
  };
}

const FIELD_REF = {
  id: "mode-1",
  sourceId: "run",
  sourceKind: "eigen-mode",
  label: "Mode 1",
  representation: "phasor",
  component: "x",
  discretization: "fdm",
  frequencyHz: PANE_FREQUENCY_HZ,
  phasorConvention: "exp_minus_i_omega_t",
} as unknown as ActiveResultFieldRef;

describe("SpatialModeViewerPane phase playback", () => {
  const cleanups: (() => void)[] = [];
  let frames: FrameRequestCallback[] = [];
  let now = 0;

  beforeEach(() => {
    Object.assign(probes, {
      chordDraws: 0,
      compareDraws: 0,
      exportedPhases: [],
      paneRenders: 0,
      planar: [],
      volume: [],
    });
    frames = [];
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      setTransform: () => undefined,
    } as unknown as null);
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) =>
      frames.push(callback),
    );
    vi.stubGlobal("cancelAnimationFrame", () => {
      frames = [];
    });
  });

  afterEach(() => {
    while (cleanups.length > 0) cleanups.pop()?.();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    document.body.innerHTML = "";
  });

  function mount(
    mode: "2d" | "3d" | "compare-ab",
    phaseClock?: AnalysisFieldOverlayPhaseClock,
    fieldRef: ActiveResultFieldRef = FIELD_REF,
    primaryData: SpatialRegularGridFieldData = PRIMARY,
    strictStore?: ReturnType<typeof createAnalysisContextStore>,
    dispersionDirection?: string,
  ) {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const store = strictStore ?? createAnalysisContextStore();
    store.patchSpatialVisualization({ component: "x" });
    const element: ReactElement = (
      <SpatialModeViewerPane
        mode={mode}
        dispersionDirection={dispersionDirection}
        phaseClock={phaseClock}
        primaryData={primaryData}
        primaryFieldRef={fieldRef}
        secondaryData={mode === "compare-ab" ? SECONDARY : null}
        secondaryFieldRef={mode === "compare-ab" ? SECONDARY_REF : null}
        store={store}
      />
    );
    act(() => root.render(strictStore ? <StrictMode>{element}</StrictMode> : element));
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });
    return container;
  }

  const PRIMARY = uniformMode();
  const SECONDARY = uniformMode();
  const SECONDARY_REF = { ...FIELD_REF, id: "mode-2", frequencyHz: 7e9 };

  function playFrames(count: number) {
    for (let index = 0; index < count; index += 1) {
      now += 16;
      const pending = frames;
      frames = [];
      act(() => pending.forEach((callback) => callback(now)));
    }
  }

  function play(container: HTMLElement) {
    act(() =>
      container.querySelector<HTMLElement>('[aria-label="Play phase animation"]')!.click(),
    );
    now = performance.now();
  }
  const slider = (container: HTMLElement) =>
    container.querySelector<HTMLInputElement>('[aria-label="Harmonic phase"]')!;

  it.each([
    ["shared", () => new AnalysisFieldOverlayPhaseClock()],
    ["local", () => undefined],
  ])("animates the 2D field on a %s clock without rendering the pane", (_name, makeClock) => {
    const container = mount("2d", makeClock());
    play(container);
    const before = {
      chord: probes.chordDraws,
      pane: probes.paneRenders,
      planar: probes.planar.length,
    };
    playFrames(20);
    expect(probes.paneRenders - before.pane).toBe(0);
    expect(probes.chordDraws - before.chord).toBe(20);
    expect(probes.planar.length - before.planar).toBe(20);
    const phase = Number(slider(container).value);
    expect(phase).toBeGreaterThan(1);
    expect(probes.planar.at(-1)!.scalar[0]).toBeCloseTo(Math.cos(phase), 5);
  });

  it("updates the zero crossing count with the phase without rendering the pane again", () => {
    const clock = new AnalysisFieldOverlayPhaseClock();
    const field = uniformMode();
    const imX = Float64Array.from({ length: NX * NX }, (_, i) => i % 2 ? -1 : 1);
    const container = mount("2d", clock, FIELD_REF, { ...field, vector: { ...field.vector, imX } });
    const readCount = () => container.querySelector(".fm-spatial-viewer__chord-header strong")?.textContent;
    const before = { pane: probes.paneRenders, draws: probes.chordDraws };
    expect(readCount()).toBe("0");
    act(() => clock.setLivePhaseRad(Math.PI / 2));
    expect(readCount()).toBe("3");
    act(() => clock.clearLivePhase(0));
    expect(readCount()).toBe("0");
    expect(probes.paneRenders).toBe(before.pane);
    expect(probes.chordDraws - before.draws).toBe(2);
  });

  it("reuses the chord observer across FFT peaks and resizes only the drawing buffer", () => {
    const notifications: Array<() => void> = [];
    vi.stubGlobal("ResizeObserver", class {
      constructor(private readonly callback: () => void) {}
      observe(element: Element) {
        if (element.classList.contains("fm-spatial-viewer__chord-host")) {
          notifications.push(this.callback);
        }
      }
      unobserve() {}
      disconnect() {}
    });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const store = createAnalysisContextStore();
    const renderPeak = (index: number) => act(() => {
      root.render(
        <SpatialModeViewerPane
          mode="2d"
          primaryData={uniformMode()}
          primaryFieldRef={{ ...FIELD_REF, sourceKind: "trajectory-mode-slice", id: `peak-${index}` }}
          store={store}
        />,
      );
    });
    try {
      renderPeak(1);
      renderPeak(2);
      expect(notifications).toHaveLength(1);
      const host = container.querySelector<HTMLElement>(".fm-spatial-viewer__chord-host")!;
      const canvas = host.querySelector("canvas")!;
      const draws = probes.chordDraws;
      const renders = probes.paneRenders;
      vi.spyOn(host, "getBoundingClientRect").mockReturnValue({ width: 477, height: 76 } as DOMRect);
      for (let i = 0; i < 60; i++) act(() => notifications[0]!());
      expect(canvas.width).toBe(Math.round(477 * window.devicePixelRatio));
      expect(probes.chordDraws - draws).toBe(1);
      expect(probes.paneRenders).toBe(renders);
    } finally {
      act(() => root.unmount());
      container.remove();
    }
  });

  it("switches from amplitude to phasor only once when playback starts in StrictMode", () => {
    const store = createAnalysisContextStore();
    const update = vi.spyOn(store, "setActiveResultFieldRef");
    const container = mount("3d", undefined, { ...FIELD_REF, representation: "amplitude" }, PRIMARY, store);
    update.mockClear();
    play(container);
    expect(update).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ representation: "phasor" }));
    playFrames(20);
    expect(probes.volume.at(-1)!.scalarValues[0]).toBeLessThan(0.5);
    expect(update).toHaveBeenCalledTimes(1);
  });

  it("plays the signed Bloch wave over three periods and keeps one period available", () => {
    const clock = new AnalysisFieldOverlayPhaseClock();
    const k = (2 * Math.PI) / (3 * 4e-8);
    const container = mount("2d", clock, {
      ...FIELD_REF, representation: "phase", phasorConvention: "exp_plus_i_omega_t",
    }, { ...uniformMode(), blochKRadPerM: [0, k, 0] });
    expect(container.textContent).toContain("Play wave");
    play(container);
    act(() => clock.setLivePhaseRad((2 * Math.PI) / 3));
    const { scalar } = probes.planar.at(-1)!;
    expect(scalar).toHaveLength(9 * NX * NX);
    expect(scalar[3 * NX * NX + NX]).toBeCloseTo(-0.5);
    expect(scalar[6 * NX * NX + NX]).toBeCloseTo(1);
    const button = container.querySelector<HTMLButtonElement>('[aria-label="Show 1 × 1 Bloch cells"]')!;
    act(() => button.click());
    expect(probes.planar.at(-1)!.scalar).toHaveLength(NX * NX);
  });

  it("waits for the worker raster before advancing another Bloch animation frame", () => {
    const clock = new AnalysisFieldOverlayPhaseClock();
    const container = mount("2d", clock, FIELD_REF, {
      ...uniformMode(), blochKRadPerM: [0, Math.PI / (3 * 4e-8), 0],
    });
    play(container);
    playFrames(1);
    const first = probes.planar.at(-1)!;
    expect(first.scalar).toHaveLength(36 * NX * NX);
    playFrames(5);
    expect(probes.planar.at(-1)).toBe(first);
    first.onFrameRendered!();
    playFrames(1);
    expect(probes.planar.at(-1)!.sampleIdentity).not.toBe(first.sampleIdentity);
  });

  it.each([
    ["2d", 1], ["2d", -1], ["3d", 1], ["3d", -1],
  ] as const)("moves the %s crest of a signed dispersion mode (sign %i) with positive time", (mode, sign) => {
    const clock = new AnalysisFieldOverlayPhaseClock();
    const field = uniformMode();
    const reX = Float64Array.from({ length: NX * NX }, (_, i) => Math.cos(i * Math.PI / 2));
    const imX = Float64Array.from({ length: NX * NX }, (_, i) => -sign * Math.sin(i * Math.PI / 2));
    const container = mount(mode, clock, {
      ...FIELD_REF, sourceKind: "trajectory-mode-slice", representation: "phase", phasorConvention: "exp_plus_i_omega_t",
    }, { ...field, vector: { ...field.vector, reX, imX } }, undefined, sign > 0 ? "+X" : "−X");
    const toolbar = container.querySelector('[aria-label="Wave playback"]');
    expect(toolbar?.textContent).toContain(sign > 0 ? "+X" : "−X");
    expect(container.querySelectorAll('[aria-label="Harmonic phase"]')).toHaveLength(1);
    expect(clock.getLivePhaseRad()).toBeNull();
    const scalar = () => mode === "2d" ? probes.planar.at(-1)!.scalar : probes.volume.at(-1)!.scalarValues;
    const click = (label: string) => act(() => toolbar!.querySelector<HTMLButtonElement>(`[aria-label="${label}"]`)!.click());
    click("Advance phase by 90 degrees");
    expect(clock.uniform.value).toBeCloseTo(Math.PI / 2);
    expect(scalar()[sign > 0 ? 1 : 3]).toBeCloseTo(1);
    expect(scalar()[sign > 0 ? 3 : 1]).toBeCloseTo(-1);
    click("Reset phase");
    expect(scalar()[0]).toBeCloseTo(1);
    act(() => Array.from(toolbar!.querySelectorAll("button")).find((b) => b.textContent === "2×")!.click());
    vi.spyOn(performance, "now").mockReturnValue(0);
    play(container);
    const before = probes.paneRenders;
    playFrames(1);
    expect(clock.uniform.value).toBeCloseTo(2 * Math.PI * 0.016, 5);
    expect(scalar()[1] * sign).toBeGreaterThan(0);
    expect(probes.paneRenders).toBe(before);
    if (mode === "2d") {
      const current = probes.planar.at(-1)!;
      playFrames(2);
      expect(probes.planar.at(-1)).toBe(current);
      current.onFrameRendered!();
    }
    playFrames(1);
    const pausedAt = clock.uniform.value;
    click("Pause phase animation");
    playFrames(4);
    expect(clock.uniform.value).toEqual(pausedAt);
    expect(clock.getLivePhaseRad()).toBeNull();
    expect(frames).toHaveLength(0);
  });

  it("suspends a running wave in a hidden instance tab and resumes from the same phase", () => {
    const clock = new AnalysisFieldOverlayPhaseClock();
    const container = mount("3d", clock, FIELD_REF, PRIMARY, undefined, "k · +X");
    play(container);
    playFrames(3);
    const previous = clock.uniform.value;
    try {
      act(() => instanceTabVisibility.setVisible(false));
      expect(frames).toHaveLength(0);
      playFrames(10);
      expect(clock.uniform.value).toBe(previous);
      expect(clock.getLivePhaseRad()).toBeNull();
    } finally {
      act(() => instanceTabVisibility.setVisible(true));
    }
    playFrames(1);
    expect(clock.uniform.value).toBeGreaterThan(previous);
    const phase = Array.from(container.querySelectorAll("button")).find((button) => button.textContent === "Phase")!;
    act(() => phase.click());
    expect(frames).toHaveLength(0);
    expect(clock.getLivePhaseRad()).toBeNull();
  });

  it("animates the 3D field without rendering the pane", () => {
    const container = mount("3d", new AnalysisFieldOverlayPhaseClock());
    play(container);
    const before = { pane: probes.paneRenders, volume: probes.volume.length };
    playFrames(20);
    expect(probes.paneRenders - before.pane).toBe(0);
    expect(probes.volume.length - before.volume).toBe(20);
    expect(probes.volume.at(-1)!.scalarValues[0]).toBeLessThan(0.5);
  });

  it("draws both compared modes once per frame", () => {
    const container = mount("compare-ab", new AnalysisFieldOverlayPhaseClock());
    play(container);
    const before = { draws: probes.compareDraws, pane: probes.paneRenders };
    playFrames(10);
    expect(probes.paneRenders - before.pane).toBe(0);
    expect(probes.compareDraws - before.draws).toBe(20);
  });

  it("stops playback at the phase chosen with the slider", () => {
    const clock = new AnalysisFieldOverlayPhaseClock();
    const container = mount("2d", clock);
    play(container);
    playFrames(5);
    const input = slider(container);
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "3.15");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    playFrames(5);
    expect(clock.uniform.value).toBeCloseTo(3.15);
    expect(clock.getLivePhaseRad()).toBeNull();
    expect(Number(slider(container).value)).toBeCloseTo(3.15);
    expect(probes.planar.at(-1)!.scalar[0]).toBeCloseTo(-1, 2);
    expect(container.querySelector('[aria-label="Play phase animation"]')).not.toBeNull();
  });

  it.each([
    "saved-field",
    "hysteresis-step",
  ] as const)("shows a real %s unscaled after a mode left a phase on the shared clock", (sourceKind) => {
    const clock = new AnalysisFieldOverlayPhaseClock();
    clock.clearLivePhase(Math.PI);
    mount("2d", clock, { ...FIELD_REF, sourceKind });
    expect(probes.planar.at(-1)!.scalar[0]).toBeCloseTo(1);
    expect(clock.uniform.value).toBeCloseTo(Math.PI);
  });

  it("exports the phase displayed when the dialog opened", async () => {
    const clock = new AnalysisFieldOverlayPhaseClock();
    const container = mount("3d", clock);
    act(() => clock.clearLivePhase(1.25));
    const trigger = container.querySelector<HTMLElement>('[aria-label="Export 3D spatial view"]')!;
    act(() => {
      trigger.focus();
      trigger.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Enter" }));
    });
    const item = Array.from(document.querySelectorAll<HTMLElement>('[role="menuitem"]')).find(
      (candidate) => candidate.textContent?.includes("3D model"),
    )!;
    act(() => item.click());
    await act(async () => {
      document.querySelector<HTMLElement>('[data-testid="export"]')!.click();
    });
    expect(probes.exportedPhases).toEqual([1.25]);
  });
});
