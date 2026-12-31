import { readFileSync } from "node:fs";

import { describe, expect, it } from "vitest";

import {
  buildStatusBarCompactExecutionModel,
  buildStatusBarConnectionModel,
  buildStatusBarEngineModel,
  buildStatusBarMethodModel,
  buildStatusBarMeshModel,
  formatRuntimeBundleVersionLabel,
} from "./statusBarModel";

const statusBarModuleSource = readFileSync(
  new URL("./StatusBarModule.tsx", import.meta.url),
  "utf8",
);

describe("statusBarModel", () => {
  it("labels the managed native FEM CPU engine as MFEM/hypre", () => {
    const model = buildStatusBarEngineModel({
      requested_backend: "fem",
      requested_device: "cpu",
      resolved_backend: "fem",
      resolved_device: "cpu",
      resolved_engine_id: "fem_cpu_native",
      resolved_runtime_family: "fem-cpu-native",
    });

    expect(model).toMatchObject({
      detail: "native MFEM/hypre",
      label: "FEM CPU",
      state: "resolved",
    });
    expect(model.title).toContain("resolved_engine_id=fem_cpu_native");
  });

  it("marks the resolved engine as active while the solver is running", () => {
    const model = buildStatusBarEngineModel(
      {
        requested_backend: "fem",
        requested_device: "cpu",
        resolved_backend: "fem",
        resolved_device: "cpu",
        resolved_engine_id: "fem_cpu_native",
        resolved_runtime_family: "fem-cpu-native",
      },
      "running",
    );

    expect(model).toMatchObject({
      detail: "native MFEM/hypre",
      label: "FEM CPU",
      state: "active",
    });
  });

  it("keeps the resolved engine non-active while runtime waits for compute", () => {
    const model = buildStatusBarEngineModel(
      {
        requested_backend: "fem",
        requested_device: "cpu",
        resolved_backend: "fem",
        resolved_device: "cpu",
        resolved_engine_id: "fem_cpu_native",
        resolved_runtime_family: "fem-cpu-native",
      },
      "waiting_for_compute",
    );

    expect(model).toMatchObject({
      detail: "native MFEM/hypre",
      label: "FEM CPU",
      state: "resolved",
    });
  });

  it("uses detailed solver status for the visible runtime state", () => {
    expect(statusBarModuleSource).toContain("useSolverStatusResource");
    expect(statusBarModuleSource).toContain("resolveEffectiveRuntimeState");
    expect(statusBarModuleSource).toContain("formatRuntimeStateLabel");
  });

  it("falls back to requested execution while a run is unresolved", () => {
    const model = buildStatusBarEngineModel({
      requested_backend: "fem",
      requested_device: "gpu",
    });

    expect(model).toMatchObject({
      detail: "resolution pending",
      label: "FEM GPU",
      state: "pending",
    });
  });

  it("does not mistake the preparation device for a solver fallback", () => {
    const run = { requested_backend: "fdm", requested_device: "gpu", resolved_device: "cpu" };
    expect(buildStatusBarEngineModel(run, "waiting_for_compute", "awaiting_user_solve"))
      .toMatchObject({ state: "pending", tone: "neutral" });
    expect(buildStatusBarEngineModel(run, "running")).toMatchObject({ tone: "warning" });
    expect(buildStatusBarEngineModel({ ...run, resolved_engine_id: "fdm_cpu_reference" },
      "waiting_for_compute", "awaiting_user_solve")).toMatchObject({ tone: "warning" });
  });

  it("shows native fallback resolution instead of hiding the requested GPU miss", () => {
    const model = buildStatusBarEngineModel({
      requested_backend: "fem",
      requested_device: "gpu",
      resolved_backend: "fem",
      resolved_device: "cpu",
      resolved_engine_id: "fem_cpu_native",
      resolved_runtime_family: "fem-cpu-native",
      resolved_fallback: {
        occurred: true,
        original_engine: "fem_native_gpu",
        fallback_engine: "fem_cpu_native",
        reason: "native_fem_gpu_unavailable",
        message: "native FEM GPU unavailable; using native CPU FEM",
      },
    });

    expect(model).toMatchObject({
      detail: "fallback to native MFEM/hypre",
      label: "FEM GPU → FEM CPU",
      state: "resolved",
      tone: "warning",
    });
    expect(model.title).toContain("requested_device=gpu");
    expect(model.title).toContain("resolved_device=cpu");
    expect(model.title).toContain("original_engine=fem_native_gpu");
    expect(model.title).toContain("fallback_engine=fem_cpu_native");
    expect(model.title).toContain("reason=native_fem_gpu_unavailable");
  });

  it("shows auto runtime selection as pending instead of AUTO AUTO unresolved runtime", () => {
    const model = buildStatusBarEngineModel({
      requested_backend: "auto",
      requested_device: "auto",
    });

    expect(model).toMatchObject({
      detail: "selection pending",
      label: "Runtime auto",
      state: "pending",
    });
  });

  it("shows an explicit pending state when there is no current run", () => {
    const model = buildStatusBarEngineModel(null);

    expect(model).toMatchObject({
      detail: "no active run",
      label: "Engine not started",
      state: "pending",
    });
  });

  it("labels backend build dates explicitly", () => {
    expect(formatRuntimeBundleVersionLabel("2026-05-18")).toBe(
      "Backend built 2026-05-18",
    );
  });

  it("summarizes current and stale mesh revisions for the status bar", () => {
    expect(
      buildStatusBarMeshModel({
        manifestSourceSceneRevision: 44,
        meshBuildRevision: 57,
        meshRevision: 42,
        sceneRevision: 44,
      }),
    ).toMatchObject({
      label: "Mesh rev 42 | build rev 57 | current",
      state: "current",
    });

    expect(
      buildStatusBarMeshModel({
        manifestSourceSceneRevision: 40,
        meshBuildRevision: 57,
        meshRevision: 42,
        sceneRevision: 44,
      }),
    ).toMatchObject({
      label: "Mesh rev 42 | scene rev 44 | stale",
      state: "stale",
    });
  });

  it("shows that geometry revisions have no mesh before domain publication", () => {
    expect(
      buildStatusBarMeshModel({
        domainGenerationId: "0",
        meshBuildRevision: 5,
        meshRevision: 5,
        sceneRevision: 5,
      }),
    ).toMatchObject({ label: "Mesh not built", state: "not-built" });
  });

  it("summarizes missing and active mesh builds for the status bar", () => {
    expect(
      buildStatusBarMeshModel({
        meshBuildRevision: null,
        meshRevision: null,
        sceneRevision: 3,
      }),
    ).toMatchObject({
      label: "Mesh revision unavailable",
      shortLabel: "Mesh unavailable",
      state: "unknown",
    });

    expect(
      buildStatusBarMeshModel({
        meshBuildRevision: 2,
        meshRevision: 4,
        sceneRevision: 9,
      }),
    ).toMatchObject({
      label: "Mesh rev 4 | provenance unavailable",
      shortLabel: "Mesh rev 4",
      state: "unknown",
    });

    expect(
      buildStatusBarMeshModel({
        meshBuildRevision: 0,
        meshRevision: 0,
        sceneRevision: 3,
      }),
    ).toMatchObject({
      label: "Mesh not built",
      state: "not-built",
    });

    expect(
      buildStatusBarMeshModel({
        activeBuildStatus: "running",
        meshBuildRevision: 58,
        meshRevision: 42,
        sceneRevision: 44,
      }),
    ).toMatchObject({
      label: "Mesh rev 42 | build rev 58 | building",
      state: "building",
    });
  });
});


describe("simulation method before the first engine run", () => {
  it.each(["fem", "fdm"])("shows the resolved %s method without a mesh or run", (method) => {
    expect(buildStatusBarMethodModel({
      capabilities: { active_lane: { requested: { discretization: method }, resolved: { discretization: method } } },
      domain: { discretization: method === "fem" ? "fdm" : "fem" },
    })).toMatchObject({ label: method.toUpperCase(), method, state: "resolved" });
    expect(buildStatusBarEngineModel(null).label).toBe("Engine not started");
  });

  it("retains the request without promoting it to a resolved method", () => {
    expect(buildStatusBarMethodModel({
      capabilities: { active_lane: { requested: { discretization: "fem" }, resolved: null } },
      domain: { discretization: "fdm" },
    })).toMatchObject({ label: "FEM requested", method: null, state: "pending" });
  });

  it("keeps auto explicit and makes a missing simulation distinct", () => {
    expect(buildStatusBarMethodModel({ capabilities: { active_lane: { requested: { backend: "auto" }, resolved: null } } })).toMatchObject({ label: "Method auto", method: null });
    expect(buildStatusBarMethodModel(null).label).toBe("No simulation");
    expect(buildStatusBarMethodModel({ capabilities: { active_lane: null }, domain: { discretization: "fdm" } }).label).toBe("Method unavailable");
  });
});


it("does not claim a running engine has not started while run metadata is unavailable", () => {
  expect(buildStatusBarEngineModel(null, "running")).toMatchObject({ label: "Engine metadata pending", detail: "run in progress", state: "pending" });
});


it("shows accepted FEM before engine resolution and independently of the last FDM run", () => {
  expect(buildStatusBarMethodModel({ capabilities: { active_lane: { authored: { backend: "fem", discretization: "fem" }, resolved: null } }, domain: { discretization: "fdm" } })).toMatchObject({ label: "FEM", method: "fem" });
  expect(buildStatusBarMethodModel({ capabilities: { active_lane: { authored: { backend: "fem", discretization: "fem" }, resolved: { discretization: "fdm" } } } })).toMatchObject({ label: "FEM", method: "fem" });
  expect(buildStatusBarEngineModel(null).label).toBe("Engine not started");
});

it("surfaces reserved and resolved GPU identity on the engine status model", () => {
  const reservedPending = buildStatusBarEngineModel(null, null, null, {
    gpu_name: "NVIDIA GeForce RTX 3080",
    gpu_uuid: "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f",
    gpu_ordinal_hint: 0,
  });
  expect(reservedPending.detail).toBe("RTX 3080 reserved");
  expect(reservedPending.title).toContain("GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f");

  const resolvedRun = buildStatusBarEngineModel({
    requested_backend: "fdm",
    requested_device: "auto",
    resolved_backend: "fdm",
    resolved_device: "gpu",
    resolved_engine_id: "fdm_cuda",
    resolved_runtime_family: "fdm-cuda",
    resolved_gpu_uuid: "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f",
    resolved_gpu_name: "NVIDIA GeForce RTX 3080",
    resolved_gpu_ordinal: 0,
  });
  expect(resolvedRun.detail).toContain("RTX 3080 (#0)");
  expect(resolvedRun.title).toContain("resolved_gpu=NVIDIA GeForce RTX 3080");
});

describe("streamlined status bar presentation models", () => {
  it("provides concise mesh short labels while keeping full revisions in label and title", () => {
    expect(
      buildStatusBarMeshModel({
        manifestSourceSceneRevision: 44,
        meshBuildRevision: 57,
        meshRevision: 42,
        sceneRevision: 44,
      }),
    ).toMatchObject({
      label: "Mesh rev 42 | build rev 57 | current",
      shortLabel: "Mesh ready",
      state: "current",
    });

    expect(
      buildStatusBarMeshModel({
        manifestSourceSceneRevision: 40,
        meshBuildRevision: 57,
        meshRevision: 42,
        sceneRevision: 44,
      }),
    ).toMatchObject({
      shortLabel: "Mesh stale",
      state: "stale",
    });

    expect(
      buildStatusBarMeshModel({
        activeBuildStatus: "running",
        meshBuildRevision: 58,
        meshRevision: 42,
        sceneRevision: 44,
      }),
    ).toMatchObject({
      shortLabel: "Building mesh…",
      state: "building",
    });
  });

  it("keeps the unified connection indicator quiet when healthy and surfaces errors prominently", () => {
    expect(
      buildStatusBarConnectionModel({
        apiStatus: "ready",
        realtimeDisrupted: false,
        realtimeStatus: "connected",
      }),
    ).toMatchObject({
      showLabel: false,
      state: "connected",
    });

    // Background polling refresh while realtime is connected should not flicker text.
    expect(
      buildStatusBarConnectionModel({
        apiStatus: "stale",
        realtimeDisrupted: false,
        realtimeStatus: "connected",
      }),
    ).toMatchObject({
      showLabel: false,
      state: "connected",
    });

    expect(
      buildStatusBarConnectionModel({
        apiStatus: "ready",
        realtimeDisrupted: true,
        realtimeStatus: "connecting",
      }),
    ).toMatchObject({
      shortLabel: "Reconnecting…",
      showLabel: true,
      state: "degraded",
    });

    expect(
      buildStatusBarConnectionModel({
        apiErrorMessage: "Fullmag API unavailable (502)",
        apiStatus: "error",
        realtimeDisrupted: true,
        realtimeStatus: "disconnected",
      }),
    ).toMatchObject({
      shortLabel: "API offline",
      showLabel: true,
      state: "error",
    });
  });

  it("merges engine and method into one compact chip while preserving fallback warnings", () => {
    const femMethod = buildStatusBarMethodModel({
      capabilities: {
        active_lane: {
          requested: { discretization: "fem" },
          resolved: { discretization: "fem" },
        },
      },
    });

    // Before first run: show just the discretization method without "Engine not started".
    expect(
      buildStatusBarCompactExecutionModel(buildStatusBarEngineModel(null), femMethod),
    ).toMatchObject({
      detail: null,
      label: "FEM",
      state: "pending",
      tone: "neutral",
    });

    // Resolved FP64 GPU run: concise f64 chip, full engine details stay in title & popover.
    const gpuRun = buildStatusBarEngineModel({
      requested_backend: "fem",
      requested_device: "gpu",
      requested_precision: "double",
      resolved_backend: "fem",
      resolved_device: "gpu",
      resolved_precision: "double",
      resolved_engine_id: "fem_native_gpu",
      resolved_runtime_family: "fem-native-gpu",
    });
    expect(buildStatusBarCompactExecutionModel(gpuRun, femMethod)).toMatchObject({
      detail: null,
      label: "FEM GPU f64",
      state: "resolved",
      tone: "neutral",
    });

    // Legacy run payload with only resolved_device keeps the resolved FEM/FDM method visible.
    const legacyCpuRun = buildStatusBarEngineModel({
      requested_device: "cpu",
      resolved_device: "cpu",
    });
    expect(buildStatusBarCompactExecutionModel(legacyCpuRun, femMethod)).toMatchObject({
      detail: null,
      label: "FEM CPU",
      state: "resolved",
      tone: "neutral",
    });

    // Fallback warning stays explicit inline.
    const fallbackRun = buildStatusBarEngineModel({
      requested_backend: "fem",
      requested_device: "gpu",
      resolved_backend: "fem",
      resolved_device: "cpu",
      resolved_engine_id: "fem_cpu_native",
      resolved_runtime_family: "fem-cpu-native",
      resolved_fallback: {
        occurred: true,
        original_engine: "fem_native_gpu",
        fallback_engine: "fem_cpu_native",
        reason: "native_fem_gpu_unavailable",
      },
    });
    expect(buildStatusBarCompactExecutionModel(fallbackRun, femMethod)).toMatchObject({
      detail: "fallback to native MFEM/hypre",
      label: "FEM GPU → FEM CPU",
      tone: "warning",
    });
  });

  it("displays authored CPU execution target instead of stale GPU badge when idle after a GPU run (H8)", () => {
    const femMethod = buildStatusBarMethodModel({
      capabilities: {
        active_lane: {
          authored: { backend: "fem", discretization: "fem" },
          resolved: { discretization: "fem" },
        },
      },
    });
    const switchedToCpu = buildStatusBarEngineModel(
      {
        requested_backend: "fem",
        requested_device: "gpu",
        resolved_backend: "fem",
        resolved_device: "gpu",
        resolved_precision: "double",
        resolved_engine_id: "fem_native_gpu",
        resolved_runtime_family: "fem-native-gpu",
        resolved_gpu_name: "NVIDIA GeForce RTX 3080",
        resolved_gpu_ordinal: 0,
      },
      "completed",
      null,
      null,
      {
        backend: "fem",
        device: "cpu",
        precision: "double",
      },
    );

    expect(switchedToCpu.label).toBe("FEM CPU double");
    expect(switchedToCpu.label).not.toContain("GPU");
    expect(switchedToCpu.detail).toContain("previous run used GPU");
    expect(buildStatusBarCompactExecutionModel(switchedToCpu, femMethod)).toMatchObject({
      label: "FEM CPU f64",
      state: "resolved",
      tone: "neutral",
    });
  });
});
