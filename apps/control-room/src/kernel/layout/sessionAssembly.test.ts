import { describe, expect, it } from "vitest";
import {
  assemblyPhase,
  claimAssemblyCanvas,
  pieceProgress,
  startupFrame,
  startupPrelude,
  startupProgress,
} from "./sessionAssembly";

describe("session assembly", () => {
  it("finishes only when the last layer has settled and the interface is ready", () => {
    expect(startupProgress(startupFrame(0), true)).toBe(0);
    const frames = Array.from({ length: 80 }, (_, n) => startupProgress(startupFrame(n / 10), false));
    expect(frames).toEqual([...frames].sort((a, b) => a - b));
    expect(startupProgress(startupFrame(2), true)).toBeLessThan(100);
    expect(startupProgress(9.99, true)).toBeLessThan(100);
    expect(startupProgress(10, false)).toBe(90);
    expect(startupProgress(35, false)).toBe(90);
    expect(startupProgress(10, true)).toBe(100);
  });

  it("keeps the wireframe turning without assembling any layers while scripts load", () => {
    expect(startupPrelude(0)).toEqual({ seconds: 0, azimuth: 0 });
    const first = startupPrelude(0.25);
    expect(startupProgress(startupFrame(first.seconds), false)).toBeGreaterThan(0);
    const slow = startupPrelude(8);
    const later = startupPrelude(60);
    expect(later.seconds).toBe(slow.seconds);
    expect(later.azimuth).toBeGreaterThan(slow.azimuth);
    const frame = startupFrame(later.seconds);
    expect(assemblyPhase(frame)).toBe("Wireframe");
    expect(pieceProgress(frame, 0, 0)).toBe(0);
    expect(startupProgress(frame, false)).toBeLessThan(16);
  });

  it("starts drawing geometry immediately and takes over the running sample without a rewind", () => {
    const canvas = {
      setAttribute: (name: string) => {
        expect(name).toBe("data-interactive");
      },
      takeAssemblyClock: () => startupPrelude(9),
    } as unknown as HTMLCanvasElement;
    expect(assemblyPhase(startupFrame(0))).toBe("Wireframe");
    const initial = claimAssemblyCanvas(canvas);
    if (!initial) throw new Error("Missing startup clock");
    expect(initial).toEqual(startupPrelude(9));
    const elapsed = initial.seconds;
    expect(pieceProgress(startupFrame(elapsed + 2), 1, 0)).toBe(1);
    expect(startupFrame(elapsed + 0.1)).toBeGreaterThan(startupFrame(elapsed));
    expect(startupFrame(9) - startupFrame(8)).toBeCloseTo(1);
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
});
