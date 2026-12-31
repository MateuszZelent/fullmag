import { describe, expect, it } from "vitest";

import {
  buildTextureLatticeDataset,
  selectLatticeSiteById,
  validateTextureLatticeInputs,
} from "./textureLatticeInstanceModel";

describe("textureLatticeInstanceModel", () => {
  it("excludes boundary cells from bulk 5-7 disclination counts and separates |<psi_6>| from <|psi_6|>", () => {
    const dataset = buildTextureLatticeDataset({
      sourceLabel: "skyrmion-crystal-1",
      datasetRevision: "rev-4",
      latticeConstantMeanM: 65e-9,
      sites: [
        {
          siteId: "site-b1",
          trackId: "trk-1",
          xM: 0,
          yM: 0,
          coordinationNumber: 5,
          isBoundaryCell: true,
          psi6Re: 0.2,
          psi6Im: 0,
          psi4Re: 0,
          psi4Im: 0,
          voronoiPolygonM: [],
        },
        {
          siteId: "site-i1",
          trackId: "trk-2",
          xM: 65e-9,
          yM: 0,
          coordinationNumber: 5,
          isBoundaryCell: false,
          psi6Re: 0.8,
          psi6Im: 0,
          psi4Re: 0.1,
          psi4Im: 0,
          voronoiPolygonM: [],
        },
        {
          siteId: "site-i2",
          trackId: "trk-3",
          xM: 130e-9,
          yM: 0,
          coordinationNumber: 7,
          isBoundaryCell: false,
          psi6Re: -0.8,
          psi6Im: 0,
          psi4Re: 0.1,
          psi4Im: 0,
          voronoiPolygonM: [],
        },
      ],
      delaunayEdges: [
        [0, 1],
        [1, 2],
      ],
    });

    expect(dataset.boundaryExcludedCount).toBe(1);
    expect(dataset.bulkDefect5Count).toBe(1);
    expect(dataset.bulkDefect7Count).toBe(1);
    expect(dataset.disclination57Pairs).toBe(1);
    // Opposite phases cancel in |<psi_6>| while local <|psi_6|> remains 0.8
    expect(dataset.globalPsi6Abs).toBeCloseTo(0, 8);
    expect(dataset.meanLocalPsi6Abs).toBeCloseTo(0.8, 8);
    expect(selectLatticeSiteById(dataset, "site-i2")?.defectRole).toBe("defect_7");
  });

  it("blocks bare fullmag.skyrmion.v1 report without spatial fields", () => {
    const check = validateTextureLatticeInputs([
      {
        inputId: "in-sky",
        sourceId: "src-1",
        origin: "skyrmion_v1_report",
        datasetRevision: "rev-1",
        hasSpatialFieldFrames: false,
      },
    ]);
    expect(check.allowed).toBe(false);
    expect(check.code).toBe("skyrmion_report_cannot_substitute_spatial_fields");
  });
});
