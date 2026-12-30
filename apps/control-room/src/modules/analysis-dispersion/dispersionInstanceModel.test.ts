import { describe, expect, it } from "vitest";

import {
  buildDispersionInputBinding,
  resolveDispersionInstanceCapabilities,
} from "./dispersionInstanceModel";

describe("analysis-dispersion dispersionInstanceModel", () => {
  it("supports both ready dispersion datasets and parent Space-Time FFT outputs with zero auto overlay", () => {
    const from1dParent = resolveDispersionInstanceCapabilities({
      kind: "parent-space-time-fft",
      parentInstanceId: "inst:stfft-1",
      outputId: "dsf_1d",
      outputRevision: "r2",
      outputKind: "dsf_1d",
      kAxisCount: 1,
    });
    expect(from1dParent.canShow1DBranches).toBe(true);
    expect(from1dParent.canShowIfc2D).toBe(false);
    expect(from1dParent.ifcUnavailableReason).toContain("two wavevector axes");
    expect(from1dParent.autoAnalyticOverlayEnabled).toBe(false);
    expect(from1dParent.requiresTransformCompute).toBe(false);

    const from3dParent = resolveDispersionInstanceCapabilities({
      kind: "parent-space-time-fft",
      parentInstanceId: "inst:stfft-2",
      outputId: "dsf_3d",
      outputRevision: "r3",
      outputKind: "dsf_3d",
      kAxisCount: 2,
    });
    expect(from3dParent.canShowIfc2D).toBe(true);
    expect(from3dParent.ifcUnavailableReason).toBeNull();

    const fromParametric = resolveDispersionInstanceCapabilities({
      kind: "ready-dataset",
      datasetKind: "parametric_cube",
      datasetId: "cube-1",
      datasetRevision: "r5",
      kAxisCount: 1,
      kCount: 24,
      sweepCaseCount: 6,
    });
    expect(fromParametric.canShowParametricCubeKSlice).toBe(true);

    const binding = buildDispersionInputBinding(
      {
        kind: "parent-space-time-fft",
        parentInstanceId: "inst:stfft-2",
        outputId: "dsf_3d",
        outputRevision: "r3",
        outputKind: "dsf_3d",
        kAxisCount: 2,
      },
      { branchId: "branch-de-0", modeId: "mode-0001", sampleId: "sample-0004" },
    );
    expect(binding).toMatchObject({
      kind: "instance_output",
      instanceId: "inst:stfft-2",
      branchId: "branch-de-0",
      modeId: "mode-0001",
      sampleId: "sample-0004",
    });
  });
});
