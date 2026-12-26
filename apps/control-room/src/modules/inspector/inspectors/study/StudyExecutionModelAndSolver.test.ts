import { describe, expect, it } from "vitest";

import type {
  GpuTelemetryResource,
  PlatformCapabilitiesResource,
} from "@/kernel/api/apiTypes";
import type { StudyGlobalDraft } from "../../panels/StudyGlobalAuthoringModel";
import {
  applyStudyExecutionDraftToGlobal,
  buildExecutionDeviceRows,
  buildFemGeometryNotices,
  buildHydratedStudyExecutionBaseline,
} from "./StudyExecutionModelAndSolver";

it("hydrates P2 and applies an explicit return to P1 without changing demag", async () => {
  const globalDraft = makeGlobalDraft({
    femGeometryOrder: "quadratic", femMagnetizationOrder: "2", requestedDevice: "cpu",
  });
  const draft = buildHydratedStudyExecutionBaseline({
    globalDraft, gpuTelemetry: null, platformCapabilities: null, requestedDiscretization: "fem",
    runtimeStatus: null, sceneData: null, sessionDiscretization: "fem", stageDrafts: [],
  });
  expect(draft.femGeometryOrder).toBe("quadratic");
  expect(draft.femMagnetizationOrder).toBe("2");
  await applyStudyExecutionDraftToGlobal({ ...draft, femMagnetizationOrder: "1" }, "fem", async (apply) => {
    const updated = apply(globalDraft);
    expect(updated).toEqual({ ...globalDraft, femMagnetizationOrder: "1" });
    return true;
  }, draft);
});

it("keeps an omitted geometry order unset when changing other fields", async () => {
  const globalDraft = makeGlobalDraft({ requestedDevice: "cpu" });
  const baseline = buildHydratedStudyExecutionBaseline({
    globalDraft, requestedDiscretization: "fem", sessionDiscretization: "fem",
    runtimeStatus: null, sceneData: null, stageDrafts: [],
  });
  expect(baseline.femGeometryOrder).toBeUndefined();
  await applyStudyExecutionDraftToGlobal(
    { ...baseline, cpuThreadsText: "3" }, "fem", async (apply) => {
      const updated = apply(globalDraft);
      expect(updated.requestedCpuThreads).toBe("3");
      expect(updated).not.toHaveProperty("femGeometryOrder");
      expect(apply({ ...globalDraft, femGeometryOrder: "linear" }).femGeometryOrder).toBe("linear");
      return true;
    }, baseline,
  );
});

it("applies explicit Auto to an older FEM study without pinning inferred P1", async () => {
  const globalDraft = makeGlobalDraft();
  const baseline = buildHydratedStudyExecutionBaseline({
    globalDraft, requestedDiscretization: "fem", sessionDiscretization: "fem",
    runtimeStatus: null, sceneData: null, stageDrafts: [],
  });
  await applyStudyExecutionDraftToGlobal(
    { ...baseline, femGeometryOrder: "auto" }, "fem", async (apply) => {
      expect(apply(globalDraft)).toEqual({ ...globalDraft, femGeometryOrder: "auto" });
      return true;
    }, baseline,
  );
  const row = buildExecutionDeviceRows({
    incompatibleMeshOrder: false, requestedBackendHint: "fem", hasAuthoredOrder: false,
  }).find((item) => item.key === "femGeometryOrder");
  if (row?.type !== "segmented") throw new Error("Missing geometry selector.");
  expect(row.toPythonSnippet?.("quadratic", baseline)).toBe('study.fem_geometry_order("quadratic")');
});

it("reports geometry support and rebuild only when relevant to the active discretization", () => {
  const draft = buildHydratedStudyExecutionBaseline({
    globalDraft: makeGlobalDraft({ femGeometryOrder: "auto" }),
    requestedDiscretization: "fem", sessionDiscretization: "fem",
    runtimeStatus: null, sceneData: null, stageDrafts: [],
  });
  const notices = (order: typeof draft.femGeometryOrder, incompatible = false) =>
    buildFemGeometryNotices(draft, order, incompatible).map(({ id }) => id);

  expect(notices("auto")).toEqual(["fem-geometry-support"]);
  expect(notices(undefined, true)).toEqual([
    "fem-legacy-mesh-order", "fem-geometry-support", "fem-geometry-rebuild",
  ]);
  expect(buildFemGeometryNotices({ ...draft, femGeometryOrder: "linear" }, "linear", false)).toEqual([]);
  expect(buildFemGeometryNotices({ ...draft, sessionDiscretization: "fdm" }, "linear", true)).toEqual([]);
});

function makeGlobalDraft(overrides: Partial<StudyGlobalDraft> = {}): StudyGlobalDraft {
  return {
    demagEnabled: true,
    demagRealization: "auto",
    exchangeEnabled: true,
    externalField: "0, 0, 0",
    femDemagSolverPolicy: "",
    parallelExecution: {
      maxCpuPercent: "90",
      maxMemoryPercent: "80",
      maxWorkers: "4",
      memoryReserveMiB: "1024",
      mode: "serial",
      threadsPerWorker: "1",
    },
    requestedBackend: "fem",
    requestedCpuThreads: "",
    requestedDevice: "auto",
    requestedMode: "strict",
    requestedPrecision: "double",
    solver: {
      demagInterval: "",
      dtInitial: "",
      dtMax: "",
      dtMin: "",
      energyTolerance: "",
      fixDt: "",
      integrator: "",
      maxErr: "",
      maxRelaxSteps: "",
      relaxAlgorithm: "llg_overdamped",
      timestepMode: "auto",
      torqueTolerance: "",
    },
    ...overrides,
  };
}

function makeCapabilities(
  engines: PlatformCapabilitiesResource["engines"],
): PlatformCapabilitiesResource {
  return {
    engines,
    profile_version: "2.0.0",
  };
}

function makeGpuTelemetry(name = "NVIDIA RTX 4090"): GpuTelemetryResource {
  return {
    devices: [
      {
        index: 0,
        memory_total_mb: 24576,
        memory_used_mb: 512,
        name,
        utilization_gpu_percent: 5,
        utilization_memory_percent: 2,
      },
    ],
    sample_time_unix_ms: 1700000000000,
    status: "ok",
  };
}

describe("buildHydratedStudyExecutionBaseline GPU capability matrix", () => {
  it("checks (discretization, gpu, precision) in platformCapabilities.engines and does not blindly flip cudaAvailable from gpuTelemetry", () => {
    const capabilities = makeCapabilities([
      {
        backend: "fdm",
        device: "gpu",
        mode: "strict",
        precision: "double",
        public: true,
        runtime_family: "cuda",
        runtime_version: "12.4",
        stability: "stable",
        status: "available",
        worker: "fdm-cuda",
      },
      {
        backend: "fem",
        device: "gpu",
        mode: "strict",
        precision: "double",
        public: true,
        runtime_family: "cuda",
        runtime_version: "12.4",
        stability: "stable",
        status: "unavailable",
        worker: "fem-cuda",
      },
    ]);

    // FEM + double lacks an available GPU engine even though GPU telemetry reports a physical GPU.
    const femDraft = buildHydratedStudyExecutionBaseline({
      globalDraft: makeGlobalDraft({ requestedBackend: "fem", requestedPrecision: "double" }),
      gpuTelemetry: makeGpuTelemetry("NVIDIA RTX 4090"),
      platformCapabilities: capabilities,
      requestedDiscretization: "fem",
      runtimeStatus: null,
      sceneData: null,
      sessionDiscretization: "fem",
      stageDrafts: [],
    });
    expect(femDraft.cudaAvailable).toBe(false);
    expect(femDraft.gpuName).toBe("NVIDIA RTX 4090");

    // FDM + double HAS an available GPU engine.
    const fdmDoubleDraft = buildHydratedStudyExecutionBaseline({
      globalDraft: makeGlobalDraft({ requestedBackend: "fdm", requestedPrecision: "double" }),
      gpuTelemetry: makeGpuTelemetry("NVIDIA RTX 4090"),
      platformCapabilities: capabilities,
      requestedDiscretization: "fdm",
      runtimeStatus: null,
      sceneData: null,
      sessionDiscretization: "fdm",
      stageDrafts: [],
    });
    expect(fdmDoubleDraft.cudaAvailable).toBe(true);
    expect(fdmDoubleDraft.gpuName).toBe("NVIDIA RTX 4090");

    // FDM + single lacks an available GPU engine.
    const fdmSingleDraft = buildHydratedStudyExecutionBaseline({
      globalDraft: makeGlobalDraft({ requestedBackend: "fdm", requestedPrecision: "single" }),
      gpuTelemetry: makeGpuTelemetry("NVIDIA RTX 4090"),
      platformCapabilities: capabilities,
      requestedDiscretization: "fdm",
      runtimeStatus: null,
      sceneData: null,
      sessionDiscretization: "fdm",
      stageDrafts: [],
    });
    expect(fdmSingleDraft.cudaAvailable).toBe(false);
  });
});
