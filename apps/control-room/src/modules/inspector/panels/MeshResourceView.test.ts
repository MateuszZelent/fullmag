import { describe, expect, it } from "vitest";

import { formatValue } from "./MeshResourceView";

describe("MeshResourceView formatValue", () => {
  it("rounds floating-point quality numbers cleanly instead of printing 17-digit IEEE strings", () => {
    expect(formatValue(0.15026782191829718)).toBe("0.1503");
    expect(formatValue(0.6571557921087627)).toBe("0.6572");
    expect(formatValue(1.854321987)).toBe("1.854");
    expect(formatValue(42)).toBe("42");
    expect(formatValue(0)).toBe("0");
    expect(formatValue(1.234e-7)).toBe("1.234e-7");
  });
});
