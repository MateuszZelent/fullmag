import { describe, expect, it } from "vitest";
import {
  assemblyPhase,
  claimAssemblyCanvas,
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

  it("starts drawing geometry immediately and takes over the running sample without a rewind", () => {
    const canvas = {
      setAttribute: (name: string) => {
        expect(name).toBe("data-interactive");
      },
      takeAssemblyClock: () => 2.75,
    } as unknown as HTMLCanvasElement;
    expect(assemblyPhase(startupFrame(0))).toBe("Wireframe");
    const elapsed = claimAssemblyCanvas(canvas);
    expect(elapsed).toBe(2.75);
    expect(pieceProgress(startupFrame(elapsed), 1, 0)).toBe(1);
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
