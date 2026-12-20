import { describe, expect, it } from "vitest";
import {
  assemblyPhase,
  assemblyStep,
  completionProgress,
  pieceProgress,
  startupFrame,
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

  it("assembles the whole model before the session is ready and continues orbiting", () => {
    expect(assemblyPhase(startupFrame(0))).toBe("Wireframe");
    const middle = startupFrame(3);
    expect(assemblyPhase(middle)).toBe("Layer assembly");
    expect(pieceProgress(middle, 0, 0)).toBe(1);
    expect(pieceProgress(middle, 2, 0)).toBe(0);
    expect(startupProgress(middle, false)).toBeGreaterThan(15);
    expect(assemblyPhase(startupFrame(7))).toBe("Shaded model");
    expect(startupProgress(startupFrame(7), false)).toBe(90);
    expect(startupFrame(60)).toBeGreaterThan(startupFrame(7));
  });

  it("only advances on presented frames, even if a long task delays a callback", () => {
    expect(assemblyStep(null, 14000)).toBe(0);
    expect(assemblyStep(14000, 13999)).toBe(0);
    expect(assemblyStep(14000, 14016)).toBeCloseTo(0.016);
    const step = assemblyStep(14016, 30000);
    expect(step).toBeCloseTo(0.04);
    const elapsed = 0.8;
    const frame = startupFrame(elapsed + step);
    expect(assemblyPhase(frame)).toBe("Wireframe");
    expect(pieceProgress(frame, 0, 0)).toBe(0);
    expect(startupProgress(frame, false) - startupProgress(startupFrame(elapsed), false)).toBeLessThanOrEqual(1);
    expect(startupFrame(9) - startupFrame(8)).toBeCloseTo(1);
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
});
