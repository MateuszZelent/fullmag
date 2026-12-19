import { describe, expect, it } from "vitest";
import {
  assemblyPhase,
  assemblyStep,
  completionProgress,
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

  it("only advances on presented frames, even if a long task delays a callback", () => {
    expect(assemblyStep(null, 14000)).toBe(0);
    expect(assemblyStep(14000, 13999)).toBe(0);
    expect(assemblyStep(14000, 14016)).toBeCloseTo(0.016);
    const step = assemblyStep(14016, 30000);
    expect(step).toBeCloseTo(0.04);
    const elapsed = startupPrelude(9).seconds;
    const frame = startupFrame(elapsed + step);
    expect(assemblyPhase(frame)).toBe("Wireframe");
    expect(pieceProgress(frame, 0, 0)).toBe(0);
    expect(startupProgress(frame, false) - startupProgress(startupFrame(elapsed), false)).toBeLessThanOrEqual(1);
    expect(startupFrame(9) - startupFrame(8)).toBeCloseTo(1);
  });

  it("displays the final tenth progressively once the interface is ready", () => {
    const values = Array.from({ length: 41 }, (_, n) => completionProgress(n * 0.016));
    expect([...new Set(values)]).toEqual([90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100]);
    expect(values).toEqual([...values].sort((a, b) => a - b));
    expect(completionProgress(0.51)).toBeLessThan(100);
    expect(completionProgress(0.52)).toBe(100);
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
