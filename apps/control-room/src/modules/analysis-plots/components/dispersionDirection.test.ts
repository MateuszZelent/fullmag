import { describe, expect, it } from "vitest";

import { dispersionDirection } from "./dispersionDirection";

describe("wavevector labels in sample coordinates", () => {
  it("uses the signed bin on an axis-aligned FFT and keeps zero directionless", () => {
    expect(dispersionDirection([5], 180, 8)).toBe("k · +X");
    expect(dispersionDirection([-5], 270, 8)).toBe("k · −Y");
    expect(dispersionDirection([-5], 45, 1)).toBe("k · −X");
    expect(dispersionDirection([0], 45, 8)).toBe("k = 0");
    expect(dispersionDirection([0, 0], 0, 8)).toBe("k = 0");
  });

  it("takes both coordinates directly on a plane and rotates only an oblique line", () => {
    expect(dispersionDirection([-1], 45, 8)).toBe("k · -135°");
    expect(dispersionDirection([1, 1], 90, 8)).toBe("k · 45°");
    expect(dispersionDirection([0, 1], 90, 8)).toBe("k · +Y");
  });
});
