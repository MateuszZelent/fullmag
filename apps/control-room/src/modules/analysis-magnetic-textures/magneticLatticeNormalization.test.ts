import { describe, expect, it } from "vitest";
import { describeLatticePairNormalization } from "./magneticLatticeNormalization";

describe("lattice pair normalization", () => {
  it("identifies physical domains without warnings", () => {
    expect(describeLatticePairNormalization("periodic_cell")).toEqual({label: "Periodic cell", warning: null});
    expect(describeLatticePairNormalization("fdm_grid_rectangle").warning).toBeNull();
    expect(describeLatticePairNormalization("roi_rectangle").label).toBe("ROI rectangle");
  });
  it("warns about masks, estimated domains and unsupported geometry", () => {
    for (const model of ["periodic_cell_ignores_mask", "fdm_grid_rectangle_ignores_mask", "roi_rectangle_ignores_mask"]) {
      expect(describeLatticePairNormalization(model).warning).toContain("mask");
    }
    expect(describeLatticePairNormalization("site_bounding_box_estimate").warning).toContain("estimated");
    expect(describeLatticePairNormalization("unsupported_oblique_periodic_strip").warning).toContain("unsupported");
  });
  it("does not imply a known model for legacy or unrecognized results", () => {
    expect(describeLatticePairNormalization(null).label).toBe("Unspecified");
    expect(describeLatticePairNormalization("unknown").warning).toContain("recognized");
  });
});
