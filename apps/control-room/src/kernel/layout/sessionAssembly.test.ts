import { describe, expect, it } from "vitest";
import { assemblyPhase, pieceProgress } from "./sessionAssembly";

describe("session assembly", () => {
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
