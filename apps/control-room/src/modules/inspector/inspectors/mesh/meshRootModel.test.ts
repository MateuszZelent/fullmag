import { describe, expect, it } from "vitest";

import {
  buildMeshRootBaseline,
  hasAuthoredSceneFdmSizing,
  inactiveFdmSizingDraftPatch,
  isMeshRootFdmDraftModified,
  type MeshRootDraft,
} from "./meshRootModel";

const baseline: MeshRootDraft = {
  lane: "fdm", zStackMode: "single_3d", sizingMode: "cell_count",
  cellSizeM: [2e-9, 2e-9, 2e-9], gridCountX: 300, gridCountY: 160, gridCountZ: 6,
  fftSmoothSnap: true, hmaxM: 5e-9, hminM: 2e-9, growthRate: 1.3, curvatureFactor: 0.35,
  narrowRegionResolution: 2, enableNarrowRegionRefinement: false, elementsAcrossThickness: 2,
  anisotropyLimit: 5, optimizeMethod: "Netgen", optimizeQuality: true,
};

describe("MeshRoot FDM sizing transactions", () => {
  it("removes hidden count fields when switching to cell-size mode", () => {
    expect(inactiveFdmSizingDraftPatch("cell_size", baseline)).toEqual({
      fftSmoothSnap: true, gridCountX: 300, gridCountY: 160, gridCountZ: 6,
    });
    const oldHiddenCount = { ...baseline, sizingMode: "cell_size" as const, cellSizeM: [3e-9, 3e-9, 3e-9] as const, gridCountX: 420 };
    expect(isMeshRootFdmDraftModified(oldHiddenCount, { ...baseline, sizingMode: "cell_size", cellSizeM: [3e-9, 3e-9, 3e-9] })).toBe(false);
  });

  it("keeps FFT common_cells separate from FDM sizing when per-magnet spacing exists", () => {
    const sceneData = {
      study: {
        fdm: {
          per_magnet: { free: { cell: [2e-9, 2e-9, 2e-9] } },
          demag: { common_cells: [64, 32, 4] },
        },
      },
    };
    const result = buildMeshRootBaseline({
      domainGrid: { shape: [300, 160, 6], spacing: [2e-9, 2e-9, 2e-9] } as never,
      femActive: false,
      multilayerAvailable: false,
      sceneData: sceneData as never,
      sharedPolicyData: null,
      universePolicyData: null,
    });
    expect(result.sizingMode).toBe("cell_size");
    expect(result.gridCountX).toBe(300);
    expect(hasAuthoredSceneFdmSizing(sceneData)).toBe(true);
  });

  it("recognizes the invalid legacy UI count state without a spacing policy", () => {
    const sceneData = { study: { fdm: { demag: { common_cells: [300, 160, 6] } } } };
    const result = buildMeshRootBaseline({
      domainGrid: { shape: [128, 64, 1], spacing: [4e-9, 4e-9, 2e-9] } as never,
      femActive: false,
      multilayerAvailable: false,
      sceneData: sceneData as never,
      sharedPolicyData: null,
      universePolicyData: null,
    });
    expect(result.sizingMode).toBe("cell_count");
    expect(result.gridCountX).toBe(300);
    expect(hasAuthoredSceneFdmSizing(sceneData)).toBe(true);
  });

  it("clears hidden cell size when switching to cell-count mode", () => {
    expect(inactiveFdmSizingDraftPatch("cell_count", baseline)).toEqual({ cellSizeM: baseline.cellSizeM });
  });
});
