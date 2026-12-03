import { describe, expect, it } from "vitest";

import type { PlatformCapabilitiesResource } from "../api/apiTypes";
import {
  resolveNewProblemBlockingReasons,
  resolveNewProblemExecution,
} from "./newProblemExecution";

const LIVE_CAPABILITIES: PlatformCapabilitiesResource = {
  profile_version: "2026-04-06",
  engines: [
    {
      backend: "fdm",
      device: "cpu",
      mode: "strict",
      precision: "double",
      public: true,
      runtime_family: "cpu-reference",
      runtime_version: "0.2.0",
      stability: "production",
      status: "available",
      status_reason: null,
      worker: "fdm-cpu",
    },
    {
      backend: "fdm",
      device: "gpu",
      mode: "strict",
      precision: "double",
      public: true,
      runtime_family: "fdm-cuda",
      runtime_version: "0.2.0",
      stability: "production",
      status: "available",
      status_reason: null,
      worker: "fdm-gpu",
    },
    {
      backend: "fdm",
      device: "gpu",
      mode: "strict",
      precision: "single",
      public: false,
      runtime_family: "fdm-cuda",
      runtime_version: "0.2.0",
      stability: "production",
      status: "available",
      status_reason: null,
      worker: "fdm-gpu",
    },
    {
      backend: "fem",
      device: "cpu",
      mode: "strict",
      precision: "double",
      public: false,
      runtime_family: "fem-cpu-native",
      runtime_version: "0.2.0",
      stability: "experimental",
      status: "available",
      status_reason: null,
      worker: "fem-cpu",
    },
    {
      backend: "fem",
      device: "gpu",
      mode: "strict",
      precision: "double",
      public: false,
      runtime_family: "fem-gpu",
      runtime_version: "0.2.0",
      stability: "experimental",
      status: "available",
      status_reason: null,
      worker: "fem-gpu",
    },
  ],
};

describe("resolveNewProblemExecution", () => {
  it("resolves FDM Double (f64) with CPU default and both devices available", () => {
    const result = resolveNewProblemExecution("fdm", "double", LIVE_CAPABILITIES);
    expect(result.canCreate).toBe(true);
    expect(result.creationDevice).toBe("cpu");
    expect(result.headerProfileLabel).toBe("Preparation preview · CPU · Double precision");
    expect(result.devices[0]).toMatchObject({ available: true, device: "cpu", selectedForCreation: true });
    expect(result.devices[1]).toMatchObject({ available: true, device: "gpu", selectedForCreation: false });
    expect(result.precisionSummaries.map((item) => [item.precision, item.badge])).toEqual([
      ["double", "CPU & GPU"],
      ["single", "GPU only"],
    ]);
  });

  it("resolves FDM Single (f32) to GPU with CPU clearly marked unavailable", () => {
    const result = resolveNewProblemExecution("fdm", "single", LIVE_CAPABILITIES);
    expect(result.canCreate).toBe(true);
    expect(result.creationDevice).toBe("gpu");
    expect(result.headerProfileLabel).toBe("Preparation preview · GPU · Single precision");
    expect(result.devices[0]).toMatchObject({
      available: false,
      device: "cpu",
      selectedForCreation: false,
    });
    expect(result.devices[0].note).toContain("Double (f64)");
    expect(result.devices[1]).toMatchObject({
      available: true,
      device: "gpu",
      selectedForCreation: true,
    });
  });

  it("blocks FDM Single (f32) when the GPU single engine is unavailable in runtime", () => {
    const noGpuCapabilities: PlatformCapabilitiesResource = {
      profile_version: "2026-04-06",
      engines: [
        LIVE_CAPABILITIES.engines[0]!,
        {
          ...LIVE_CAPABILITIES.engines[2]!,
          status: "unavailable",
          status_reason: "No CUDA-capable GPU detected on this host.",
        },
      ],
    };

    const result = resolveNewProblemExecution("fdm", "single", noGpuCapabilities);
    expect(result.canCreate).toBe(false);
    expect(result.creationDevice).toBeNull();
    expect(result.blockingTitle).toContain("GPU solver");
    expect(result.blockingDetail).toContain("No CUDA-capable GPU detected on this host.");
  });

  it("marks FEM Double (f64) available on CPU and FEM Single (f32) blocked", () => {
    const femDouble = resolveNewProblemExecution("fem", "double", LIVE_CAPABILITIES);
    expect(femDouble.canCreate).toBe(true);
    expect(femDouble.creationDevice).toBe("cpu");
    expect(femDouble.precisionSummaries.map((item) => [item.precision, item.badge])).toEqual([
      ["double", "CPU & GPU"],
      ["single", "Unavailable"],
    ]);

    const femSingle = resolveNewProblemExecution("fem", "single", LIVE_CAPABILITIES);
    expect(femSingle.canCreate).toBe(false);
    expect(femSingle.creationDevice).toBeNull();
    expect(femSingle.headerProfileLabel).toBe(
      "Preparation preview · Unavailable · Single precision",
    );
    expect(femSingle.devices[0].available).toBe(false);
    expect(femSingle.devices[1].available).toBe(false);
    expect(femSingle.blockingTitle).toContain("not available for FEM");
  });

  it("provides honest fallback capabilities when runtime capabilities are absent", () => {
    const fdmSingle = resolveNewProblemExecution("fdm", "single", null);
    expect(fdmSingle.source).toBe("fallback");
    expect(fdmSingle.canCreate).toBe(true);
    expect(fdmSingle.creationDevice).toBe("gpu");
    expect(fdmSingle.devices[0].available).toBe(false);
    expect(fdmSingle.devices[1].available).toBe(true);
  });

  it("supports explicit GPU and Auto preferences including FEM GPU Double without silent CPU fallback", () => {
    const femGpu = resolveNewProblemExecution("fem", "double", LIVE_CAPABILITIES, "gpu");
    expect(femGpu.canCreate).toBe(true);
    expect(femGpu.creationDevice).toBe("gpu");
    expect(femGpu.sessionRequestDevice).toBe("gpu");
    expect(femGpu.headerProfileLabel).toBe("Preparation preview · GPU · Double precision");

    const fdmAuto = resolveNewProblemExecution("fdm", "double", LIVE_CAPABILITIES, "auto");
    expect(fdmAuto.canCreate).toBe(true);
    expect(fdmAuto.creationDevice).toBe("gpu");
    expect(fdmAuto.sessionRequestDevice).toBe("auto");
    expect(fdmAuto.headerProfileLabel).toBe("Preparation preview · Auto → GPU · Double precision");

    const noGpuCaps: PlatformCapabilitiesResource = {
      profile_version: "2026-04-06",
      engines: [
        LIVE_CAPABILITIES.engines[0]!,
        {
          ...LIVE_CAPABILITIES.engines[1]!,
          status: "unavailable",
          status_reason: "CUDA driver unavailable.",
        },
      ],
    };
    const explicitGpuBlocked = resolveNewProblemExecution("fdm", "double", noGpuCaps, "gpu");
    expect(explicitGpuBlocked.canCreate).toBe(false);
    expect(explicitGpuBlocked.creationDevice).toBeNull();
    expect(explicitGpuBlocked.blockingDetail).toContain("never silently falls back to CPU");
  });
});

describe("resolveNewProblemBlockingReasons", () => {
  const readyExecution = resolveNewProblemExecution("fdm", "double", LIVE_CAPABILITIES);

  it("returns no blockers when storage defaults errored but valid manual paths are entered", () => {
    const reasons = resolveNewProblemBlockingReasons({
      creationAccepted: false,
      execution: readyExecution,
      folderError: null,
      formatAvailable: true,
      hasManualOutputParent: true,
      hasStorageBase: false,
      mustConfirmReplacement: false,
      name: "My Simulation",
      outputError: null,
      outputParent: "/state/runs/projects",
      pendingOrBrowsing: false,
      projectDocumentLoading: false,
      replaceConfirmed: false,
      storageDefaultsStatus: "error",
      tempError: null,
      tempParentExplicit: null,
    });
    expect(reasons).toEqual([]);
  });

  it("explains empty Results directory with backend error and retry action when storage defaults fail", () => {
    const reasons = resolveNewProblemBlockingReasons({
      creationAccepted: false,
      execution: readyExecution,
      folderError: null,
      formatAvailable: true,
      hasManualOutputParent: false,
      hasStorageBase: false,
      mustConfirmReplacement: false,
      name: "My Simulation",
      outputError: "Choose a directory for this simulation.",
      outputParent: "",
      pendingOrBrowsing: false,
      projectDocumentLoading: false,
      replaceConfirmed: false,
      storageDefaultsStatus: "error",
      tempError: "Choose a directory for this simulation.",
      tempParentExplicit: null,
    });

    expect(reasons).toHaveLength(1);
    expect(reasons[0]).toMatchObject({
      id: "output-parent",
      message: "Results directory is empty and saved storage defaults failed to load.",
      quickAction: { kind: "retry-storage", label: "Try again" },
    });
    expect(reasons[0]?.detail).toContain("Zarr");
  });

  it("offers Switch to Double (f64) quick action when FEM Single is selected", () => {
    const femSingle = resolveNewProblemExecution("fem", "single", LIVE_CAPABILITIES);
    const reasons = resolveNewProblemBlockingReasons({
      creationAccepted: false,
      execution: femSingle,
      folderError: null,
      formatAvailable: true,
      hasManualOutputParent: false,
      hasStorageBase: true,
      mustConfirmReplacement: true,
      name: "FEM test",
      outputError: null,
      outputParent: "/state/runs",
      pendingOrBrowsing: false,
      projectDocumentLoading: false,
      replaceConfirmed: false,
      storageDefaultsStatus: "ready",
      tempError: null,
      tempParentExplicit: null,
    });

    expect(reasons.map((item) => item.id)).toEqual(["execution", "replace-confirmation"]);
    expect(reasons[0]?.quickAction).toEqual({
      kind: "switch-double",
      label: "Switch to Double (f64)",
    });
  });
});
