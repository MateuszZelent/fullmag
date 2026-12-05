import { describe, expect, it } from "vitest";

import {
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
} from "@/kernel/api/apiPaths";
import { explorerModelRuntimeStatusEquals, publishedExplorerFrequencyResources, resolveExplorerModelDiscretization } from "./ExplorerModule.model";

describe("resolveExplorerModelDiscretization", () => {
  it("prefers the resolved active lane over the legacy domain field", () => {
    expect(
      resolveExplorerModelDiscretization({
        activeLaneDiscretization: "fem",
        domainDiscretization: "fdm",
      }),
    ).toBe("fem");
  });

  it("falls back to the domain field for legacy status payloads", () => {
    expect(
      resolveExplorerModelDiscretization({
        activeLaneDiscretization: undefined,
        domainDiscretization: "fdm",
      }),
    ).toBe("fdm");
  });

  it("fails closed when an active lane exists but has no resolved discretization", () => {
    expect(
      resolveExplorerModelDiscretization({
        activeLaneDiscretization: null,
        domainDiscretization: "fdm",
      }),
    ).toBeNull();
  });
});

it("invalidates Explorer authoring method when legacy identity becomes explicitly missing", () => {
  const legacy = { capabilities: { explicit_topology: true, active_lane: { resolved: { discretization: "fem" } } }, domain: { discretization: "fem" }, resources: { mesh_revision: 0, mesh_build_revision: 0, stages_revision: 0 } };
  const missing = { ...legacy, capabilities: { ...legacy.capabilities, active_lane: { ...legacy.capabilities.active_lane, authored: null } } };
  expect(explorerModelRuntimeStatusEquals(legacy, missing)).toBe(false);
});


it("waits for published frequency results before expanding Model shortcuts", () => {
  const imports = [
    { path: "imports/asset-permalloy-pyramid.stl" },
    { path: "imports/asset-permalloy-pyramid.asset.json" },
  ];
  expect(publishedExplorerFrequencyResources(null).size).toBe(0);
  expect(publishedExplorerFrequencyResources(imports).size).toBe(0);
  expect(publishedExplorerFrequencyResources([
    ...imports,
    { path: "eigen/spectrum.v2.json" },
    { path: "eigen/dispersion.csv" },
    { path: "response/magnetic_response_sweep.v3.json" },
  ])).toEqual(new Set([
    ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH,
    ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
    ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
  ]));
});
