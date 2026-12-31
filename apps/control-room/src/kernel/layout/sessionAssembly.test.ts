import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import {
  assemblyPhase,
  assemblyStep,
  completionProgress,
  computeAutoplayStopReason,
  pieceProgress,
  presentAssembly,
  resolveMotionMode,
  runAssembly,
  startupFrame,
  startupPhase,
  startupProgress,
} from "./sessionAssembly";

describe("session assembly", () => {
  it("finishes only when the logotype is ready and the interface is ready", () => {
    expect(startupProgress(startupFrame(0), true)).toBe(0);
    const frames = Array.from({ length: 90 }, (_, n) => startupProgress(startupFrame(n / 10), false));
    expect(frames).toEqual([...frames].sort((a, b) => a - b));
    expect(startupProgress(startupFrame(2), true)).toBeLessThan(100);
    expect(startupProgress(9.99, true)).toBeLessThan(100);
    expect(startupProgress(13.6, false)).toBe(90);
    expect(startupProgress(35, false)).toBe(90);
    expect(startupProgress(13.6, true)).toBe(100);
  });

  it("assembles both solver meshes, morphs into FullMag, and holds the exact final frame", () => {
    expect(startupPhase(startupFrame(0))).toBe("Reference frame");
    expect(startupPhase(startupFrame(1.2))).toBe("FDM | FEM wireframes");
    const middle = startupFrame(3.6);
    expect(startupPhase(middle)).toBe("Mirrored mesh build");
    expect(startupProgress(middle, false)).toBeGreaterThan(30);
    expect(startupPhase(startupFrame(5))).toBe("Vortex magnetization");
    expect(startupPhase(startupFrame(6.5))).toBe("Direct solver comparison");
    expect(startupPhase(startupFrame(7.5))).toBe("Evolving into FullMag");
    expect(startupProgress(startupFrame(7.5), false)).toBeLessThan(90);
    expect(startupPhase(startupFrame(9))).toBe("FullMag logotype");
    expect(startupProgress(startupFrame(9), false)).toBe(90);
    expect(startupFrame(60)).toBe(startupFrame(9));
  });

  it("only advances on presented frames, even if a long task delays a callback", () => {
    expect(assemblyStep(null, 14000)).toBe(0);
    expect(assemblyStep(14000, 13999)).toBe(0);
    expect(assemblyStep(14000, 14016)).toBeCloseTo(0.016);
    const step = assemblyStep(14016, 30000);
    expect(step).toBeCloseTo(0.04);
    const elapsed = 1.2;
    const frame = startupFrame(elapsed + step);
    expect(startupPhase(frame)).toBe("FDM | FEM wireframes");
    expect(startupProgress(frame, false) - startupProgress(startupFrame(elapsed), false)).toBeLessThanOrEqual(1);
    expect(startupFrame(10)).toBe(startupFrame(9));
  });

  it("displays the final tenth progressively once the interface is ready", () => {
    const values = Array.from({ length: 80 }, (_, n) => completionProgress(n * 0.016));
    expect([...new Set(values)]).toEqual([90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100]);
    expect(values).toEqual([...values].sort((a, b) => a - b));
    expect(completionProgress(1.09)).toBeLessThan(100);
    expect(completionProgress(1.1)).toBe(100);
  });

  it("builds each sector in sequence and only then finishes the top layer", () => {
    expect(assemblyPhase(0)).toBe("Reference axes");
    expect(assemblyPhase(2)).toBe("Wireframe");
    expect(assemblyPhase(4)).toBe("Layer assembly");
    expect(pieceProgress(4, 0, 0)).toBeGreaterThan(0);
    expect(pieceProgress(4, 0, 19)).toBe(0);
    expect(pieceProgress(6, 0, 19)).toBe(1);
    expect(pieceProgress(6, 2, 0)).toBe(0);
    expect(pieceProgress(9, 2, 19)).toBe(1);
    expect(assemblyPhase(11)).toBe("Shaded model");
  });

  it("resolves motion policy modes and diagnoses every autoplay stop reason", () => {
    expect(resolveMotionMode("always")).toBe("always");
    expect(resolveMotionMode("off")).toBe("off");
    expect(resolveMotionMode("system")).toBe("system");
    expect(resolveMotionMode(undefined, false)).toBe("off");
    expect(resolveMotionMode(undefined, true)).toBe("system");

    expect(computeAutoplayStopReason({ motionMode: "system", reducedMatches: true })).toBe("os-reduced-motion");
    expect(computeAutoplayStopReason({ motionMode: "always", reducedMatches: true })).toBe("running");
    expect(computeAutoplayStopReason({ motionMode: "off", motion: false })).toBe("app-motion-off");
    expect(computeAutoplayStopReason({ motionMode: "always", forcedMatches: true })).toBe("forced-colors");
    expect(computeAutoplayStopReason({ startup: true, clockArmed: false })).toBe("waiting-first-paint");
    expect(computeAutoplayStopReason({ paused: true })).toBe("paused");
    expect(computeAutoplayStopReason({ hidden: true })).toBe("document-hidden");
    expect(computeAutoplayStopReason({ failed: true })).toBe("failed");
    expect(computeAutoplayStopReason({ unavailable: true })).toBe("unavailable");
    expect(computeAutoplayStopReason({ disposed: true })).toBe("disposed");
  });

  it("holds the startup clock at t=0 until clockArmed becomes true, then advances cleanly", () => {
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextId = 1;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = nextId++;
      callbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      callbacks.delete(id);
    });

    const gradientStub = { addColorStop: vi.fn() };
    const mockCtx = {
      canvas: { width: 800, height: 480 },
      setTransform: vi.fn(),
      clearRect: vi.fn(),
      save: vi.fn(),
      restore: vi.fn(),
      translate: vi.fn(),
      scale: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      closePath: vi.fn(),
      fill: vi.fn(),
      stroke: vi.fn(),
      arc: vi.fn(),
      fillRect: vi.fn(),
      setLineDash: vi.fn(),
      fillText: vi.fn(),
      createLinearGradient: vi.fn(() => gradientStub),
      createRadialGradient: vi.fn(() => gradientStub),
    };
    const mockCanvas = {
      width: 800,
      height: 480,
      getContext: () => mockCtx,
    };

    const reports: Array<{ phase: string; value: number; t: number; seconds: number; renderedFrames: number }> = [];
    const playback = runAssembly(mockCanvas as unknown as HTMLCanvasElement, (frame) => {
      reports.push({
        phase: frame.phase,
        value: frame.value,
        t: frame.t,
        seconds: frame.seconds,
        renderedFrames: frame.renderedFrames,
      });
    });

    const flushFrame = (now: number) => {
      const entries = [...callbacks.entries()];
      callbacks.clear();
      for (const [, cb] of entries) cb(now);
    };

    try {
      const baseState = {
        startup: true,
        width: 800,
        height: 480,
        scale: 1,
        light: false,
        motion: true,
        failed: false,
        paused: false,
        azimuth: 0,
        hidden: false,
        clockArmed: false,
        resetToken: 0,
      };
      playback.update(baseState);
      expect(callbacks.size).toBe(1);
      flushFrame(100);
      // Frame 0 was rendered at t=0, and no follow-up rAF is running while unarmed.
      expect(reports).toHaveLength(1);
      expect(reports[0]).toMatchObject({ phase: "Reference frame", value: 0, t: 0, seconds: 0, renderedFrames: 1 });
      expect(callbacks.size).toBe(0);

      // Arm clock and advance 30 frames (30 * 35ms = 1.05s -> t ~= 1.58 -> FDM/FEM wireframes).
      playback.update({ ...baseState, clockArmed: true });
      let now = 500;
      for (let i = 0; i < 31; i += 1) {
        flushFrame(now);
        now += 35;
      }
      const diag = playback.getDiag();
      expect(diag.renderedFrames).toBe(32);
      expect(Number(diag.seconds)).toBeGreaterThan(1.0);
      expect(diag.phase).toBe("FDM | FEM wireframes");

      // Incrementing resetToken rewinds cleanly to t=0.
      playback.update({ ...baseState, clockArmed: true, resetToken: 1 });
      flushFrame(now + 16);
      expect(playback.getDiag()).toMatchObject({ t: 0, seconds: 0, phase: "Reference frame" });

      // Readiness accelerates the remaining sequence; the worker stops at the
      // logo while the application can still be waiting for lazy slots.
      playback.update({ ...baseState, clockArmed: true, ready: true, resetToken: 1 });
      for (let i = 0; i < 100; i += 1) flushFrame(now + 32 + 35 * i);
      expect(playback.getDiag()).toMatchObject({ t: 13.6, phase: "FullMag logotype", value: 90, moving: false });
      expect(callbacks.size).toBe(0);
    } finally {
      playback.dispose();
      vi.unstubAllGlobals();
    }
  });

  it("animates 90% -> 100% and fades out in motionMode='always' even when OS prefers-reduced-motion matches", async () => {
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextId = 1;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = nextId++;
      callbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      callbacks.delete(id);
    });
    vi.stubGlobal("MutationObserver", class {
      observe() {}
      disconnect() {}
    });
    vi.stubGlobal("window", {
      matchMedia: (query: string) => ({
        matches: query === "(prefers-reduced-motion: reduce)",
      }),
    });
    vi.stubGlobal("document", {
      hidden: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    });

    const meter = { dataset: { percent: "90" } };
    const bar = { value: 90, parentElement: meter };
    const canvas = { assemblyPlayer: { getMotionMode: () => "always", getDisplayed: () => 90 } };
    let resolveFade!: () => void;
    const animate = vi.fn(() => ({
      playState: "running",
      cancel: vi.fn(),
      pause: vi.fn(),
      play: vi.fn(),
      finished: new Promise<void>((resolve) => {
        resolveFade = resolve;
      }),
    }));
    const attrs = new Map<string, string>();
    const shell = { querySelector: () => null };
    const dialog = {
      parentElement: shell,
      dataset: {} as Record<string, string>,
      animate,
      setAttribute: (k: string, v: string) => attrs.set(k, v),
      removeAttribute: (k: string) => attrs.delete(k),
      querySelector: (selector: string) =>
        selector === "progress"
          ? bar
          : selector === "canvas[data-startup-model]"
            ? canvas
            : null,
    };

    const onPresented = vi.fn();
    const stop = presentAssembly(
      dialog as unknown as HTMLDialogElement,
      true,
      onPresented,
      "always",
    );

    const flushFrame = (now: number) => {
      const entries = [...callbacks.entries()];
      callbacks.clear();
      for (const [, cb] of entries) cb(now);
    };

    try {
      // Two initial paint frames before reveal starts
      flushFrame(100);
      flushFrame(116);
      expect(bar.value).toBe(90);
      // Advance at low FPS (90ms per frame) — must still reach 100% smoothly in ~1.1s.
      let now = 200;
      const seenValues: number[] = [];
      for (let i = 0; i < 20 && bar.value < 100; i += 1) {
        flushFrame(now);
        seenValues.push(bar.value);
        now += 90;
      }
      expect(bar.value).toBe(100);
      expect(seenValues.some((v) => v > 90 && v < 100)).toBe(true);
      expect(attrs.has("data-complete")).toBe(true);
      expect(animate).toHaveBeenCalledOnce();
      expect(onPresented).not.toHaveBeenCalled();

      resolveFade();
      await Promise.resolve();
      await Promise.resolve();
      expect(onPresented).toHaveBeenCalledOnce();
    } finally {
      stop?.();
      vi.unstubAllGlobals();
    }
  });

  it("keeps light-theme morph and logo coherent in session-assembly.css and bypasses inline splash under desktop splash", () => {
    const css = readFileSync(
      new URL("../../design/styles/session-assembly.css", import.meta.url),
      "utf8",
    );
    expect(css).toContain('[data-theme="light"] .fm-assembly__logo');
    expect(css).toContain('url("/brand/fullmag-logo-mark-light.svg")');
    expect(css).toContain(':root:not([data-theme="light"]) .fm-assembly[data-startup-act="morph"]');
    expect(css).toContain('[data-theme="light"] .fm-assembly[data-startup-act="logo"]');
    expect(css).not.toMatch(/^\.fm-assembly\[data-startup-act="morph"\],/m);

    const startupScript = readFileSync(
      new URL("../../../app/workspace/WorkspaceStartupScript.tsx", import.meta.url),
      "utf8",
    );
    expect(startupScript).toContain("html[data-fullmag-desktop-splash] dialog.fm-assembly");
    expect(startupScript).toContain("window.__FULLMAG_DESKTOP_SPLASH__ === true");
  });
});
