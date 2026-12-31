import { describe, expect, it } from "vitest";

import { inspectorFitCommandId } from "./inspectorFitCommand";

describe("Inspector Fit view", () => {
  it("fits the current 3D selection while preserving planar and inactive view behaviour", () => {
    expect(inspectorFitCommandId("field-map")).toBe("field-map.fit");
    expect(inspectorFitCommandId("viewport-3d")).toBe("viewport-3d.fit-selection");
    expect(inspectorFitCommandId("analysis-plots")).toBe("viewport-3d.fit");
    expect(inspectorFitCommandId(null)).toBe("viewport-3d.fit");
  });
});
