import { describe, expect, it } from "vitest";
import type { JsonObject, JsonValue } from "@/kernel/api/apiTypes";
import { activeLaneCapabilityFixture } from "@/kernel/resources/activeLaneCapabilityFixture.testSupport";
import type { ActiveLaneCapabilitySnapshot } from "@/kernel/resources/useActiveLaneCapabilities";

import {
  buildStudyGlobalMergePatch,
  createStudyGlobalDraft,
  FDM_SINGLE_GRID_MULTI_BODY_REASON,
  hasNonlinearFemMeshOrder,
  isExplicitFdmStudy,
  normalizeDemagRealizationForLane,
  resolveFdmGridPreview,
  validateStudyGlobalDraft,
  type StudyExecutionDiscretizationContext,
  type StudyGlobalDraft,
} from "./StudyGlobalAuthoringModel";

function requireJsonObject(value: JsonValue | undefined): JsonObject {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new Error("expected a JSON object in the study merge patch");
  }
  return value;
}

function activeLaneSnapshot({
  device,
  mode,
  operations,
  precision,
}: {
  device: string;
  mode: string;
  operations: ActiveLaneCapabilitySnapshot["operations"];
  precision: string;
}): ActiveLaneCapabilitySnapshot {
  const identity = {
    backend: "fdm",
    device,
    discretization: "fdm",
    mode,
    precision,
  };
  return {
    schema_version: "active-lane-capabilities.v2",
    authored: identity,
    requested: identity,
    resolved: identity,
    source: {
      kind: "planner",
      capability_profile_version: "test",
      engine_id: "test-fdm",
      authored_intent: "problem_ir.runtime_selection",
      effective_request: "session.runtime_resolution",
    },
    qualification: { status: "not_asserted", reason: "Test fixture." },
    operations,
  };
}

describe("StudyGlobalAuthoringModel", () => {
  it("detects legacy study and object orders without treating them as a magnetic selection", () => {
    for (const scene of [
      { study: { mesh_defaults: { order: 2 } } },
      { study: { shared_domain_mesh: { order: 2 } } },
      { objects: [{ object_mesh: { order: 2 } }] },
      { objects: [{ mesh_override: { order: 2 } }] },
    ]) {
      expect(hasNonlinearFemMeshOrder(scene)).toBe(true);
      expect(createStudyGlobalDraft(scene).femMagnetizationOrder).toBeUndefined();
      expect(createStudyGlobalDraft(scene).femGeometryOrder).toBeUndefined();
    }
    expect(hasNonlinearFemMeshOrder({
      study: { fem_magnetization_order: 2, shared_domain_mesh: { order: 1 } },
      objects: [{ object_mesh: { order: null } }],
    })).toBe(false);
  });

  it.each(["auto", "linear", "quadratic"] as const)(
    "round-trips an explicit %s geometry order without changing connectivity or the magnetic basis",
    (order) => {
      const study = {
        requested_backend: "fem", requested_device: "gpu", requested_precision: "single",
        mesh_defaults: { order: 1 }, shared_domain_mesh: { order: 1 },
      };
      const baselineDraft = createStudyGlobalDraft({ study });
      expect(baselineDraft).not.toHaveProperty("femGeometryOrder");
      const draft = createStudyGlobalDraft({ study: { ...study, fem_geometry_order: order } });
      expect(draft.femGeometryOrder).toBe(order);
      expect(validateStudyGlobalDraft(draft).filter((issue) => /geometry order/i.test(issue.message)))
        .toEqual([]);
      expect(buildStudyGlobalMergePatch(draft, { baseRevision: 7, baselineDraft })).toEqual({
        kind: "merge_patch", base_revision: 7, merge_patch: { study: { fem_geometry_order: order } },
      });
      const unrelated = buildStudyGlobalMergePatch(
        { ...draft, externalField: "0.1, 0, 0" }, { baselineDraft: draft },
      );
      if (unrelated.kind !== "merge_patch") throw new Error("expected a study merge patch");
      expect(requireJsonObject(unrelated.merge_patch.study)).not.toHaveProperty("fem_geometry_order");
    },
  );

  it("does not require transient solvers for a narrow FEM order edit", () => {
    const baselineDraft = createStudyGlobalDraft({
      study: {
        requested_backend: "fem", requested_device: "cpu", requested_precision: "double",
        requested_mode: "strict", fem_geometry_order: "auto",
      },
    });
    const lane = activeLaneSnapshot({ device: "cpu", mode: "strict", precision: "double", operations: {} });
    const identity = { ...lane.requested, backend: "fem", discretization: "fem" };
    const activeLane = { ...lane, authored: identity, requested: identity, resolved: identity };
    const draft: StudyGlobalDraft = {
      ...baselineDraft, femGeometryOrder: "linear", femMagnetizationOrder: "2",
    };
    const context = { activeLane, baselineDraft, magneticObjectCount: 1 };
    const errors = (value: StudyGlobalDraft, options = context) =>
      validateStudyGlobalDraft(value, options).filter((issue) => issue.severity === "error");
    expect(errors(draft)).toEqual([]);
    expect(errors(draft, { ...context, magneticObjectCount: 2 })).toContainEqual(
      expect.objectContaining({ message: expect.stringMatching(/one uniform magnetic body/i) }),
    );
    expect(errors({ ...draft, externalField: "0.5, 0, 0" })).toContainEqual(
      expect.objectContaining({ message: expect.stringMatching(/snapshot is unavailable/i) }),
    );
    expect(validateStudyGlobalDraft(draft, { baselineDraft, activeLane: null })).toContainEqual(
      expect.objectContaining({ severity: "error", message: expect.stringMatching(/snapshot is unavailable/i) }),
    );
    const gpu = { ...baselineDraft, requestedDevice: "gpu" };
    expect(validateStudyGlobalDraft(
      { ...gpu, femMagnetizationOrder: "2" }, { activeLane, baselineDraft: gpu },
    )).toContainEqual(expect.objectContaining({ message: expect.stringMatching(/explicit CPU/i) }));
  });

  it("writes simultaneous geometry and magnetization edits as one narrow transaction", () => {
    const baselineDraft = createStudyGlobalDraft({
      study: { requested_backend: "fem", requested_device: "cpu", fem_geometry_order: "linear" },
    });
    const draft: StudyGlobalDraft = {
      ...baselineDraft, femGeometryOrder: "quadratic", femMagnetizationOrder: "2",
    };
    expect(buildStudyGlobalMergePatch(draft, { baselineDraft })).toEqual({
      kind: "merge_patch",
      merge_patch: { study: { fem_geometry_order: "quadratic", fem_magnetization_order: 2 } },
    });
    expect(buildStudyGlobalMergePatch({ ...draft, externalField: "0, 0, 1" }, { baselineDraft }))
      .toMatchObject({ merge_patch: { study: {
        fem_geometry_order: "quadratic", fem_magnetization_order: 2, external_field: [0, 0, 1],
      } } });
  });

  it.each([1, 2, "Auto", "P2", true, ""])("rejects malformed geometry order %s", (order) => {
    const draft = createStudyGlobalDraft({
      study: { requested_backend: "fem", fem_geometry_order: order },
    });
    expect(validateStudyGlobalDraft(draft)).toContainEqual(
      expect.objectContaining({ severity: "error", message: expect.stringMatching(/geometry order/i) }),
    );
    expect(() => buildStudyGlobalMergePatch(draft)).toThrow(/geometry order/i);
  });

  it.each(["auto", "fdm"])("requires an explicit FEM backend instead of %s", (backend) => {
    const draft = createStudyGlobalDraft({
      study: { requested_backend: backend, fem_geometry_order: "auto" },
    });
    expect(() => buildStudyGlobalMergePatch(draft)).toThrow(/geometry order requires an explicit FEM/i);
  });

  it("writes the magnetic order without changing geometry or implicitly pinning legacy P1", () => {
    const baseline = createStudyGlobalDraft({
      study: { requested_backend: "fem", requested_device: "cpu", mesh_defaults: { order: 1 } },
    });
    const request = (draft: StudyGlobalDraft) => {
      const patch = buildStudyGlobalMergePatch(draft, { baselineDraft: baseline });
      if (patch.kind !== "merge_patch") throw new Error("expected a study merge patch");
      return requireJsonObject(patch.merge_patch.study);
    };
    expect(request(baseline)).not.toHaveProperty("fem_magnetization_order");
    const updated = request({ ...baseline, femMagnetizationOrder: "2" });
    expect(updated).toEqual({ fem_magnetization_order: 2 });
    expect(request({ ...baseline, femMagnetizationOrder: "2", externalField: "0.1, 0, 0" }))
      .toMatchObject({ fem_magnetization_order: 2, external_field: [0.1, 0, 0] });
    expect(createStudyGlobalDraft({ study: updated }).femMagnetizationOrder).toBe("2");
    expect(request({ ...baseline, femMagnetizationOrder: "1" }).fem_magnetization_order).toBe(1);
  });

  it.each([0, 3, true, "2"])("rejects malformed imported magnetic order %s", (order) => {
    const draft = createStudyGlobalDraft({
      study: { requested_backend: "fem", fem_magnetization_order: order },
    });
    expect(validateStudyGlobalDraft(draft)).toContainEqual(
      expect.objectContaining({ severity: "error", message: expect.stringMatching(/magnetization order/i) }),
    );
    expect(() => buildStudyGlobalMergePatch(draft)).toThrow(/magnetization order/i);
  });

  it("rejects P2 on an explicit GPU without changing order or device", () => {
    const draft = createStudyGlobalDraft({
      study: { requested_backend: "fem", requested_device: "gpu", fem_magnetization_order: 2 },
    });
    expect(validateStudyGlobalDraft(draft)).toContainEqual(
      expect.objectContaining({ severity: "error", message: expect.stringMatching(/P2.*CPU/i) }),
    );
    expect(draft.femMagnetizationOrder).toBe("2");
    expect(draft.requestedDevice).toBe("gpu");
    expect(() => buildStudyGlobalMergePatch(draft)).toThrow(/P2.*CPU/i);
  });

  it("uses the bound FEM CPU request for P2 instead of legacy automatic selectors", () => {
    const lane = activeLaneSnapshot({ device: "cpu", precision: "double", mode: "strict", operations: {} });
    const draft = createStudyGlobalDraft({
      study: { fem_geometry_order: "quadratic", fem_magnetization_order: 2 },
    });
    const issues = validateStudyGlobalDraft(draft, {
      executionProfileBound: true,
      activeLane: { ...lane, requested: { ...lane.requested, backend: "fem", discretization: "fem" } },
    });
    expect(issues.filter((issue) => /geometry order|magnetization order|P2/i.test(issue.message))).toEqual([]);
  });

  it.each([
    ["cpu", "double", "strict"],
    ["gpu", "single", "extended"],
  ])(
    "trusts planner global-study operation state on %s/%s/%s",
    (device, precision, mode) => {
      const draft = createStudyGlobalDraft({
        study: {
          requested_backend: "fdm",
          requested_device: device,
          requested_mode: mode,
          requested_precision: precision,
        },
      });
      const activeLane = activeLaneSnapshot({
        device,
        mode,
        precision,
        operations: {
          "study.relaxation": {
            state: "supported",
            reason_code: "capability_supported",
            reason: "Relaxation is supported for this resolved lane.",
            requires: [],
          },
          "study.time_integration": {
            state: "supported",
            reason_code: "capability_supported",
            reason: "Time integration is supported for this resolved lane.",
            requires: [],
          },
        },
      });

      expect(
        validateStudyGlobalDraft(draft, { activeLane }).filter((issue) =>
          issue.message.includes("resolved lane"),
        ),
      ).toEqual([]);
    },
  );

  it("fails closed when the global draft has no active-lane capability snapshot", () => {
    const draft = createStudyGlobalDraft({ study: {} });

    expect(validateStudyGlobalDraft(draft, { activeLane: null })).toContainEqual({
      message: "Active-lane capability snapshot is unavailable.",
      severity: "error",
    });
  });

  it("recognizes only an explicit FDM request or session discretization", () => {
    expect(
      isExplicitFdmStudy({
        requestedBackend: "fdm",
        sessionDiscretization: "fem",
      }),
    ).toBe(true);
    expect(
      isExplicitFdmStudy({
        requestedBackend: "auto",
        sessionDiscretization: "fdm",
      }),
    ).toBe(true);
    expect(
      isExplicitFdmStudy({
        requestedBackend: "auto",
        sessionDiscretization: "auto",
      }),
    ).toBe(false);
    expect(
      isExplicitFdmStudy({
        requestedBackend: "fem",
        sessionDiscretization: "fem",
      }),
    ).toBe(false);
  });

  it("prioritizes an explicit requested backend over stale resolved session state", () => {
    expect(
      isExplicitFdmStudy({
        requestedBackend: "fem",
        sessionDiscretization: "fdm",
      }),
    ).toBe(false);
    expect(
      isExplicitFdmStudy({
        requestedBackend: "fdm",
        sessionDiscretization: "fem",
      }),
    ).toBe(true);
  });

  it("prioritizes an explicit requested discretization over stale resolved session state", () => {
    expect(
      isExplicitFdmStudy({
        requestedBackend: "auto",
        requestedDiscretization: "fem",
        sessionDiscretization: "fdm",
      }),
    ).toBe(false);
    expect(
      isExplicitFdmStudy({
        requestedBackend: "auto",
        requestedDiscretization: "fdm",
        sessionDiscretization: "fem",
      }),
    ).toBe(true);
  });

  it("lets hybrid backend intent defer to requested or resolved discretization", () => {
    expect(
      isExplicitFdmStudy({
        requestedBackend: "hybrid",
        requestedDiscretization: "fdm",
        sessionDiscretization: "fem",
      }),
    ).toBe(true);
    expect(
      isExplicitFdmStudy({
        requestedBackend: "hybrid",
        requestedDiscretization: "fem",
        sessionDiscretization: "fdm",
      }),
    ).toBe(false);
    expect(
      isExplicitFdmStudy({
        requestedBackend: "hybrid",
        sessionDiscretization: "fdm",
      }),
    ).toBe(true);
    expect(
      isExplicitFdmStudy({
        requestedBackend: "hybrid",
        sessionDiscretization: "fem",
      }),
    ).toBe(false);
  });

  it("falls through auto and remains unresolved without any concrete lane", () => {
    expect(
      isExplicitFdmStudy({
        requestedBackend: "auto",
        requestedDiscretization: undefined,
        sessionDiscretization: "fdm",
      }),
    ).toBe(true);
    expect(isExplicitFdmStudy({})).toBe(false);
  });

  it("does not serialize the FEM solver policy for an explicit FDM study", () => {
    const request = buildStudyGlobalMergePatch(
      {
        ...createStudyGlobalDraft({
          study: {
            requested_backend: "auto",
            fem_demag_solver_policy: { solver: "CG" },
          },
        }),
        demagRealization: "multilayer_convolution",
      },
      { sessionDiscretization: "fdm" },
    );
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(request.merge_patch.study).toMatchObject({
      demag_realization: null,
      fem_demag_solver_policy: null,
      fdm: {
        demag: { strategy: "multilayer_convolution" },
      },
    });
  });

  it("normalizes a stale FDM strategy when an auto request resolves to FEM", () => {
    const draft = {
      ...createStudyGlobalDraft({
        study: {
          requested_backend: "auto",
          demag_realization: "multilayer_convolution",
          fem_demag_solver_policy: { solver: "CG" },
        },
      }),
      demagRealization: "single_grid",
    };
    const request = buildStudyGlobalMergePatch(draft, {
      sessionDiscretization: "fem",
    });
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(request.merge_patch.study).toMatchObject({
      demag_realization: "auto",
      fem_demag_solver_policy: { solver: "CG" },
    });
    expect(
      normalizeDemagRealizationForLane("multilayer_convolution", {
        requestedBackend: "auto",
        sessionDiscretization: "fem",
      }),
    ).toBe("auto");
  });

  it("honors requestedDiscretization when no backend field is explicit", () => {
    const draft = {
      ...createStudyGlobalDraft({
        study: { requested_backend: "auto" },
      }),
      demagRealization: "multilayer_convolution",
    };
    const request = buildStudyGlobalMergePatch(draft, {
      requestedDiscretization: "fdm",
      sessionDiscretization: "fem",
    });
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(request.merge_patch.study).toMatchObject({
      demag_realization: null,
      fdm: {
        demag: { strategy: "multilayer_convolution" },
      },
    });
    expect(
      normalizeDemagRealizationForLane("single_grid", {
        requestedDiscretization: "fem",
      }),
    ).toBe("auto");
  });

  it("validates FDM demag strategies without applying FEM policy validation", () => {
    const draft = {
      ...createStudyGlobalDraft({ study: { requested_backend: "fdm" } }),
      demagRealization: "poisson_robin",
      femDemagSolverPolicy: "not-json",
    };
    expect(
      validateStudyGlobalDraft(draft, {
        algorithmsAvailable: [],
        sessionDiscretization: "fdm",
      }).map((issue) => issue.message),
    ).toEqual([
      "FDM demag realization must be auto, single_grid, or multilayer_convolution.",
    ]);
  });

  it.each([
    [0, false],
    [1, false],
    [2, true],
  ])(
    "fails closed for a programmatic single-grid FDM draft with L=%i magnets",
    (magneticObjectCount, expectSingleGridError) => {
      const draft = {
        ...createStudyGlobalDraft({
          study: {
            requested_backend: "fdm",
            fdm: {
              default_cell: [2e-9, 2e-9, 1e-9],
              demag: { strategy: "single_grid", mode: "auto" },
            },
          },
        }),
        demagRealization: "single_grid",
      };
      const messages = validateStudyGlobalDraft(draft, {
        magneticObjectCount,
        sessionDiscretization: "fdm",
      }).map((issue) => issue.message);

      expect(messages.includes(FDM_SINGLE_GRID_MULTI_BODY_REASON)).toBe(
        expectSingleGridError,
      );
    },
  );

  it("keeps multilayer convolution legal for the L=1 reduction", () => {
    const draft = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        fdm: {
          default_cell: [2e-9, 2e-9, 1e-9],
          demag: { strategy: "multilayer_convolution", mode: "auto" },
        },
      },
    });

    expect(validateStudyGlobalDraft(draft, {
      magneticObjectCount: 1,
      sessionDiscretization: "fdm",
    })).toEqual([]);
  });

  it.each([
    ["0, 2e-9, 1e-9", "FDM default cell must contain three finite positive SI values."],
    ["2e-9, -1e-9, 1e-9", "FDM default cell must contain three finite positive SI values."],
    ["2e-9, NaN, 1e-9", "FDM default cell must contain three finite positive SI values."],
  ])("rejects non-positive or non-finite FDM default_cell (%s)", (defaultCell, message) => {
    const draft = {
      ...createStudyGlobalDraft({ study: { requested_backend: "fdm" } }),
      fdm: {
        ...createStudyGlobalDraft({ study: { requested_backend: "fdm" } }).fdm!,
        defaultCell,
      },
    };
    expect(
      validateStudyGlobalDraft(draft, { sessionDiscretization: "fdm" }).map(
        (issue) => issue.message,
      ),
    ).toContain(message);
  });

  it("validates per-object FDM overrides by canonical object_id and SI cell values", () => {
    const draft = {
      ...createStudyGlobalDraft({ study: { requested_backend: "fdm" } }),
      fdm: {
        ...createStudyGlobalDraft({ study: { requested_backend: "fdm" } }).fdm!,
        defaultCell: "2e-9, 2e-9, 1e-9",
        perMagnet: JSON.stringify({
          magnet_a: { cell: [2e-9, 0, 1e-9] },
          magnet_b: { cell: [1e-9, 1e-9, 1e-9] },
          unknown: { cell: [1e-9, 1e-9, 1e-9] },
        }),
      },
    };
    const messages = validateStudyGlobalDraft(draft, {
      magneticObjectIds: ["magnet_a", "magnet_b"],
      sessionDiscretization: "fdm",
    }).map((issue) => issue.message);
    expect(messages).toContain(
      "FDM per-magnet grid magnet_a cell must contain three finite positive SI values.",
    );
    expect(messages).toContain(
      "FDM per-magnet grid unknown does not match a magnetic object_id.",
    );
  });

  it("derives positive FDM grid counts and covered extent from magnetic object geometry", () => {
    const draft = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        fdm: {
          default_cell: [2e-9, 2e-9, 1e-9],
          per_magnet: { magnet_b: { cell: [1e-9, 2e-9, 2e-9] } },
        },
      },
    });
    expect(
      resolveFdmGridPreview(
        {
          objects: [
            {
              id: "magnet_a",
              role: "magnet",
              geometry: {
                geometry_kind: "Box",
                geometry_params: { size: [5e-9, 4e-9, 1e-9] },
              },
              transform: { translation: [1e-9, -2e-9, 0] },
            },
            {
              id: "magnet_b",
              role: "magnet",
              geometry: {
                geometry_kind: "Cylinder",
                geometry_params: { radius: 2e-9, height: 5e-9 },
              },
            },
            { id: "void", role: "void", geometry: { geometry_kind: "Box" } },
          ],
        },
        draft,
      ),
    ).toEqual({
      lane: "fdm",
      entries: [
        {
          objectId: "magnet_a",
          cell: [2e-9, 2e-9, 1e-9],
          geometryExtent: [5e-9, 4e-9, 1e-9],
          extent: [6e-9, 4e-9, 1e-9],
          counts: [3, 2, 1],
          cellCount: 6,
        },
        {
          objectId: "magnet_b",
          cell: [1e-9, 2e-9, 2e-9],
          geometryExtent: [4e-9, 4e-9, 5e-9],
          extent: [4e-9, 4e-9, 6e-9],
          counts: [4, 2, 3],
          cellCount: 24,
        },
      ],
      totalCellCount: 30,
    });
  });

  it("avoids floating-point ceiling off-by-one for exact multiples (300 nm / 5 nm -> 60 cells)", () => {
    const draft = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        fdm: {
          default_cell: [5 * 1e-9, 5 * 1e-9, 5 * 1e-9],
        },
      },
    });
    const sizeX = 300 * 1e-9; // 3.0000000000000004e-7 in IEEE 754 (what nm -> m conversion produces)
    const sizeY = 300 * 1e-9;
    const sizeZ = 5 * 1e-9;
    expect(
      resolveFdmGridPreview(
        {
          objects: [
            {
              id: "py_layer",
              role: "magnet",
              geometry: {
                geometry_kind: "Box",
                geometry_params: { size: [sizeX, sizeY, sizeZ] },
              },
            },
          ],
        },
        draft,
      ),
    ).toEqual({
      lane: "fdm",
      entries: [
        {
          objectId: "py_layer",
          cell: [5e-9, 5e-9, 5e-9],
          geometryExtent: [sizeX, sizeY, sizeZ],
          extent: [3e-7, 3e-7, 5e-9],
          counts: [60, 60, 1],
          cellCount: 3600,
        },
      ],
      totalCellCount: 3600,
    });
  });

  it("creates a global study draft from scene study settings", () => {
    expect(
      createStudyGlobalDraft({
        study: {
          demag_enabled: false,
          demag_realization: "poisson_robin",
          exchange_enabled: false,
          external_field: [0.1, 0.2, 0.3],
          fem_demag_solver_policy: { linear_solver: "cg", tolerance: 1e-8 },
          requested_backend: "fem",
          requested_cpu_threads: 8,
          requested_device: "gpu",
          requested_mode: "extended",
          requested_precision: "single",
          solver: { integrator: "rk45" },
        },
      }),
    ).toEqual({
      demagEnabled: false,
      demagRealization: "poisson_robin",
      exchangeEnabled: false,
      externalField: "0.1, 0.2, 0.3",
      femDemagSolverPolicy: '{"linear_solver":"cg","tolerance":1e-8}',
      requestedBackend: "fem",
      requestedCpuThreads: "8",
      requestedDevice: "gpu",
      requestedMode: "extended",
      requestedPrecision: "single",
      parallelExecution: {
        mode: "serial",
        maxCpuPercent: "90",
        maxMemoryPercent: "80",
        memoryReserveMiB: "1024",
        maxWorkers: "",
        threadsPerWorker: "1",
      },
      solver: {
        adaptiveTimestep: null,
        demagInterval: "",
        dtInitial: "",
        dtMax: "",
        dtMin: "",
        energyTolerance: "",
        fixDt: "",
        integrator: "rk45",
        maxErr: "",
        maxRelaxSteps: "",
        relaxAlgorithm: "",
        timestepMode: "auto",
        torqueTolerance: "",
      },
    });
  });

  it("defaults missing parallel execution policy to serial", () => {
    expect(createStudyGlobalDraft({ study: {} }).parallelExecution.mode).toBe(
      "serial",
    );
  });

  it("loads an explicit null parallel policy as canonical serial defaults", () => {
    const draft = createStudyGlobalDraft({ study: { parallel_execution: null } });
    expect(draft.parallelExecution).toEqual({
      mode: "serial",
      maxCpuPercent: "90",
      maxMemoryPercent: "80",
      memoryReserveMiB: "1024",
      maxWorkers: "",
      threadsPerWorker: "1",
    });
    expect(
      validateStudyGlobalDraft(draft).map((issue) => issue.message),
    ).not.toContain("Parallel execution mode must be serial or adaptive.");

    const request = buildStudyGlobalMergePatch(draft);
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(requireJsonObject(request.merge_patch.study).parallel_execution).toEqual({
      mode: "serial",
      max_cpu_percent: 90,
      max_memory_percent: 80,
      memory_reserve_bytes: 1073741824,
      max_workers: null,
      threads_per_worker: 1,
    });
  });

  it("preserves valid non-default serial policy fields through the study patch", () => {
    const draft = createStudyGlobalDraft({
      study: {
        parallel_execution: {
          mode: "serial",
          max_cpu_percent: 75,
          max_memory_percent: 60,
          memory_reserve_bytes: 268435456,
          max_workers: 2,
          threads_per_worker: 3,
        },
      },
    });
    expect(draft.parallelExecution).toEqual({
      mode: "serial",
      maxCpuPercent: "75",
      maxMemoryPercent: "60",
      memoryReserveMiB: "256",
      maxWorkers: "2",
      threadsPerWorker: "3",
    });
    const policyIssues = validateStudyGlobalDraft(draft).filter((issue) =>
      issue.message.startsWith("Maximum CPU target") ||
      issue.message.startsWith("Maximum memory target") ||
      issue.message.startsWith("Memory reserve") ||
      issue.message.startsWith("Maximum workers") ||
      issue.message.startsWith("Threads per worker"),
    );
    expect(policyIssues).toEqual([]);

    const request = buildStudyGlobalMergePatch(draft);
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(requireJsonObject(request.merge_patch.study).parallel_execution).toEqual({
      mode: "serial",
      max_cpu_percent: 75,
      max_memory_percent: 60,
      memory_reserve_bytes: 268435456,
      max_workers: 2,
      threads_per_worker: 3,
    });
  });

  it("still validates numeric limits for serial parallel policies", () => {
    const draft = createStudyGlobalDraft({
      study: {
        parallel_execution: {
          mode: "serial",
          max_cpu_percent: 0,
          max_memory_percent: 101,
          memory_reserve_bytes: -1,
          max_workers: 0,
          threads_per_worker: 0,
        },
      },
    });
    expect(validateStudyGlobalDraft(draft).map((issue) => issue.message)).toEqual(
      expect.arrayContaining([
        "Maximum CPU target must be finite and in the range (0, 100].",
        "Maximum memory target must be finite and in the range (0, 100].",
        "Memory reserve (MiB) must be finite, nonnegative, and convert to a safe integer number of bytes.",
        "Maximum workers must be a positive integer.",
        "Threads per worker must be a positive integer.",
      ]),
    );
    expect(() => buildStudyGlobalMergePatch(draft)).toThrow(
      "Maximum CPU target must be finite and in the range (0, 100].",
    );
  });

  it("keeps malformed imported parallel policy values visible for validation", () => {
    const draft = createStudyGlobalDraft({
      study: {
        parallel_execution: {
          mode: "legacy",
          max_cpu_percent: true,
          max_memory_percent: " ",
          memory_reserve_bytes: true,
          max_workers: " ",
          threads_per_worker: false,
        },
      },
    });

    expect(draft.parallelExecution).toEqual({
      mode: "legacy",
      maxCpuPercent: "invalid imported policy value: true",
      maxMemoryPercent: 'invalid imported policy value: " "',
      memoryReserveMiB: "invalid imported policy value: true",
      maxWorkers: 'invalid imported policy value: " "',
      threadsPerWorker: "invalid imported policy value: false",
    });
    expect(validateStudyGlobalDraft(draft).map((issue) => issue.message)).toEqual(
      expect.arrayContaining([
        "Parallel execution mode must be serial or adaptive.",
        "Maximum CPU target must be finite and in the range (0, 100].",
        "Maximum memory target must be finite and in the range (0, 100].",
        "Memory reserve (MiB) must be finite, nonnegative, and convert to a safe integer number of bytes.",
        "Maximum workers must be a positive integer.",
        "Threads per worker must be a positive integer.",
      ]),
    );
    expect(() => buildStudyGlobalMergePatch(draft)).toThrow(
      "Parallel execution mode must be serial or adaptive.",
    );
  });

  it("matches adaptive admission to solver stages and device transitions", () => {
    const draft = createStudyGlobalDraft({ study: {
      requested_backend: "fem", requested_device: "cpu",
      parallel_execution: { mode: "adaptive" },
    } });
    const adaptiveIssues = (stages: readonly unknown[] | undefined) =>
      validateStudyGlobalDraft(draft, {
        studyStages: stages,
      }).filter((issue) => issue.message.startsWith("Adaptive parallel execution"));
    const accepted = [
      [{ kind: "relax" }],
      [{ kind: "eigenmodes", k_sampling: { path: "gamma-x", points: 3 } }],
      [{ kind: "eigenmodes", k_sampling: { kind: "single", k_vector: [0, 0, 0] } }],
      [{ kind: "eigenmodes" }],
      [{ kind: "relax" }, { kind: "eigenmodes" }, { kind: "save_state" }],
      [{ kind: "change_device", device: "gpu" }, { kind: "change_device", device: "cpu" }, { kind: "eigenmodes" }],
    ];
    for (const stages of accepted) expect(adaptiveIssues(stages)).toEqual([]);
    const rejected = [
      undefined, [], [{ kind: "frequency_response" }], [{ kind: "run" }],
      [{ kind: "unknown" }], [{ kind: "save_state" }],
      [{ kind: "experimental_eigen_task" }], [{ kind: "custom_relax_adapter" }],
      [{ kind: "eigenmodes", bias_field_sweep: { samples_a_per_m: "invalid" } }],
      [{ kind: "eigenmodes", bias_field_sweep: { samples_a_per_m: [] } }],
      [{ kind: "eigenmodes", eigen_bias_field_sweep: { samples_a_per_m: ["not-a-vector"] } }],
      [{ kind: "change_device", device: true }, { kind: "eigenmodes" }],
      [{ kind: "change_device", device: {} }, { kind: "eigenmodes" }],
      [{ kind: "relax" }, { kind: "frequency_response" }],
      [{ kind: "eigenmodes", bias_field_sweep: { samples_a_per_m: [[1, 0, 0], [2, 0, 0]] } }],
      [{ kind: "change_device", device: "gpu" }, { kind: "eigenmodes" }],
    ];
    for (const stages of rejected) expect(adaptiveIssues(stages).length).toBeGreaterThan(0);
    expect(validateStudyGlobalDraft({ ...draft, parallelExecution: {
      ...draft.parallelExecution, mode: "serial",
    } }, { studyStages: [{ kind: "frequency_response" }] })
      .filter((issue) => issue.message.startsWith("Adaptive parallel execution"))).toEqual([]);
  });

  it("uses the current workflow context rather than a prior eligible preview", () => {
    const draft = createStudyGlobalDraft({ study: {
      requested_backend: "fem", requested_device: "cpu",
      parallel_execution: { mode: "adaptive" },
    } });
    const issues = (kind: string) => validateStudyGlobalDraft(draft, {
      studyStages: [{ kind }],
    }).filter((issue) => issue.message.startsWith("Adaptive parallel execution"));
    expect(issues("eigenmodes")).toEqual([]);
    expect(issues("frequency_response").length).toBeGreaterThan(0);
  });

  it("rejects adaptive parallel execution outside an explicit FEM CPU lane", () => {
    const adaptive = createStudyGlobalDraft({
      study: { parallel_execution: { mode: "adaptive" } },
    });
    const invalidLanes = [
      adaptive,
      { ...adaptive, requestedBackend: "fdm", requestedDevice: "cpu" },
      { ...adaptive, requestedBackend: "fem", requestedDevice: "gpu" },
    ];

    for (const draft of invalidLanes) {
      expect(validateStudyGlobalDraft(draft).map((issue) => issue.message)).toContain(
        "Adaptive parallel execution requires an explicit FEM CPU lane for independent eigen k execution.",
      );
    }

    expect(
      validateStudyGlobalDraft({
        ...adaptive,
        requestedBackend: "fem",
        requestedDevice: "cpu",
      }).map((issue) => issue.message),
    ).not.toContain(
      "Adaptive parallel execution requires an explicit FEM CPU lane for independent eigen k execution.",
    );
  });

  it("round-trips the complete FDM demag and boundary policy", () => {
    const draft = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        fdm: {
          default_cell: [2e-9, 2e-9, 1e-9],
          per_magnet: {
            free: { cell: [1e-9, 1e-9, 1e-9] },
          },
          demag: {
            strategy: "multilayer_convolution",
            mode: "two_d_stack",
            common_cells_xy: [64, 32],
            explain: false,
          },
          boundary_correction: "full",
          boundary_phi_floor: 0.1,
          boundary_delta_min: 0.2e-9,
        },
      },
    });

    expect(draft.fdm).toEqual({
      boundaryCorrection: "full",
      boundaryDeltaMin: "2e-10",
      boundaryPhiFloor: "0.1",
      commonCells: "",
      commonCellsXy: "64, 32",
      defaultCell: "2e-9, 2e-9, 1e-9",
      demagExplain: false,
      demagMode: "two_d_stack",
      demagStrategy: "multilayer_convolution",
      perMagnet: '{"free":{"cell":[1e-9,1e-9,1e-9]}}',
    });

    const request = buildStudyGlobalMergePatch(draft);
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(request.merge_patch.study).toMatchObject({
      demag_realization: null,
      fdm: {
        default_cell: [2e-9, 2e-9, 1e-9],
        per_magnet: { free: { cell: [1e-9, 1e-9, 1e-9] } },
        demag: {
          strategy: "multilayer_convolution",
          mode: "two_d_stack",
          common_cells_xy: [64, 32],
          explain: false,
        },
        boundary_correction: "full",
        boundary_phi_floor: 0.1,
        boundary_delta_min: 0.2e-9,
      },
    });
  });

  it.each(["cpu", "gpu"])(
    "uses the bound profile lane for adaptive eigen execution on %s",
    (device) => {
      const draft = createStudyGlobalDraft({ study: {
        requested_backend: device === "cpu" ? "fdm" : "fem",
        requested_device: device === "cpu" ? "gpu" : "cpu",
        parallel_execution: { mode: "adaptive" },
      } });
      const lane = activeLaneCapabilityFixture();
      lane.requested = { ...lane.requested, backend: "fem", discretization: "fem", device };
      lane.resolved = { ...lane.requested };
      const messages = validateStudyGlobalDraft(draft, {
        activeLane: lane, executionProfileBound: true,
      }).map((issue) => issue.message);
      const cpuOnlyMessage = "Adaptive parallel execution requires an explicit FEM CPU lane for independent eigen k execution.";
      expect(messages.includes(cpuOnlyMessage)).toBe(device !== "cpu");
      const request = buildStudyGlobalMergePatch(draft, { executionProfileBound: true });
      if (request.kind !== "merge_patch") throw new Error("expected merge patch");
      const study = requireJsonObject(request.merge_patch.study);
      expect(study.requested_cpu_threads).toBeUndefined();
      expect(requireJsonObject(study.parallel_execution).mode).toBe("adaptive");
    },
  );

  it("round-trips adaptive parallel execution settings through the study patch", () => {
    const draft = createStudyGlobalDraft({
      study: {
        parallel_execution: {
          mode: "adaptive",
          max_cpu_percent: 90,
          max_memory_percent: 80,
          memory_reserve_bytes: 1073741824,
          max_workers: 4,
          threads_per_worker: 2,
        },
      },
    });
    expect(draft.parallelExecution).toEqual({
      mode: "adaptive",
      maxCpuPercent: "90",
      maxMemoryPercent: "80",
      memoryReserveMiB: "1024",
      maxWorkers: "4",
      threadsPerWorker: "2",
    });
    const request = buildStudyGlobalMergePatch(draft);
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(requireJsonObject(request.merge_patch.study).parallel_execution).toEqual({
      mode: "adaptive",
      max_cpu_percent: 90,
      max_memory_percent: 80,
      memory_reserve_bytes: 1073741824,
      max_workers: 4,
      threads_per_worker: 2,
    });
  });

  it("rejects fractional or unsafe memory reserve MiB without masking the input", () => {
    const draft = createStudyGlobalDraft({ study: {} });
    for (const memoryReserveMiB of ["0.1", "8589934592"]) {
      const invalidDraft = {
        ...draft,
        parallelExecution: {
          ...draft.parallelExecution,
          memoryReserveMiB,
        },
      };
      expect(
        validateStudyGlobalDraft(invalidDraft).map((issue) => issue.message),
      ).toContain(
        "Memory reserve (MiB) must be finite, nonnegative, and convert to a safe integer number of bytes.",
      );
      expect(() => buildStudyGlobalMergePatch(invalidDraft)).toThrow(
        "Memory reserve (MiB)",
      );
    }
  });

  it("round-trips arbitrary safe byte reserves through exact MiB values", () => {
    for (const [memoryReserveBytes, expectedMiB] of [
      [1000, "0.00095367431640625"],
      [524288, "0.5"],
    ] as const) {
      const draft = createStudyGlobalDraft({
        study: { parallel_execution: { memory_reserve_bytes: memoryReserveBytes } },
      });
      expect(draft.parallelExecution.memoryReserveMiB).toBe(expectedMiB);
      const request = buildStudyGlobalMergePatch(draft);
      expect(request.kind).toBe("merge_patch");
      if (request.kind !== "merge_patch") throw new Error("expected merge patch");
      expect(requireJsonObject(request.merge_patch.study).parallel_execution).toMatchObject({
        memory_reserve_bytes: memoryReserveBytes,
      });
    }
  });

  it("accepts a half MiB reserve and exports canonical bytes", () => {
    const draft = createStudyGlobalDraft({ study: {} });
    const halfMiBDraft = {
      ...draft,
      parallelExecution: {
        ...draft.parallelExecution,
        memoryReserveMiB: "0.5",
      },
    };
    expect(validateStudyGlobalDraft(halfMiBDraft).map((issue) => issue.message)).not.toContain(
      "Memory reserve (MiB) must be finite, nonnegative, and convert to a safe integer number of bytes.",
    );
    const request = buildStudyGlobalMergePatch(halfMiBDraft);
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(requireJsonObject(request.merge_patch.study).parallel_execution).toMatchObject({
      memory_reserve_bytes: 524288,
    });
  });

  it("serializes global study settings into a model merge patch", () => {
    expect(
      buildStudyGlobalMergePatch({
        demagEnabled: true,
        demagRealization: "fredkin_koehler",
        exchangeEnabled: true,
        externalField: "1e-3, 0, -2e-3",
        femDemagSolverPolicy: '{"linear_solver":"cg"}',
        requestedBackend: "fem",
        requestedCpuThreads: "12",
        requestedDevice: "gpu",
        requestedMode: "strict",
        requestedPrecision: "double",
        parallelExecution: {
          mode: "adaptive",
          maxCpuPercent: "90",
          maxMemoryPercent: "80",
          memoryReserveMiB: "1024",
          maxWorkers: "",
          threadsPerWorker: "1",
        },
        solver: {
          adaptiveTimestep: null,
          demagInterval: "",
          dtInitial: "",
          dtMax: "",
          dtMin: "1e-16",
          energyTolerance: "",
          fixDt: "",
          integrator: "rk45",
          maxErr: "1e-6",
          maxRelaxSteps: "5000",
          relaxAlgorithm: "llg_overdamped",
          timestepMode: "adaptive_max_error",
          torqueTolerance: "1e-4",
        },
      }),
    ).toEqual({
      kind: "merge_patch",
      merge_patch: {
        study: {
          demag_enabled: true,
          demag_realization: "fredkin_koehler",
          exchange_enabled: true,
          external_field: [1e-3, 0, -2e-3],
          fem_demag_solver_policy: { linear_solver: "cg" },
          requested_backend: "fem",
          requested_cpu_threads: 12,
          requested_device: "gpu",
          requested_mode: "strict",
          requested_precision: "double",
          parallel_execution: {
            mode: "adaptive",
            max_cpu_percent: 90,
            max_memory_percent: 80,
            memory_reserve_bytes: 1073741824,
            max_workers: null,
            threads_per_worker: 1,
          },
          solver: {
            adaptive_timestep: null,
            demag_interval_s: null,
            dt_initial: null,
            dt_max: null,
            dt_min: "1e-16",
            fixed_timestep: null,
            integrator: "rk45",
            max_err: "1e-6",
            max_relax_steps: "5000",
            relax_algorithm: "llg_overdamped",
            torque_tolerance: "1e-4",
            energy_tolerance: "",
          },
        },
      },
    });
  });

  it("keeps solver timestep values as scene text fields", () => {
    const request = buildStudyGlobalMergePatch({
      demagEnabled: true,
      demagRealization: "auto",
      exchangeEnabled: true,
      externalField: "",
      femDemagSolverPolicy: "",
      requestedBackend: "fdm",
      requestedCpuThreads: "",
      requestedDevice: "cpu",
      requestedMode: "strict",
      requestedPrecision: "double",
      parallelExecution: {
        mode: "adaptive",
        maxCpuPercent: "90",
        maxMemoryPercent: "80",
        memoryReserveMiB: "1024",
        maxWorkers: "",
        threadsPerWorker: "1",
      },
      solver: {
        adaptiveTimestep: null,
        demagInterval: "",
        dtInitial: "",
        dtMax: "",
        dtMin: "",
        energyTolerance: "",
        fixDt: "1e-13",
        integrator: "heun",
        maxErr: "",
        maxRelaxSteps: "5000",
        relaxAlgorithm: "llg_overdamped",
        timestepMode: "fixed",
        torqueTolerance: "1e-4",
      },
    });

    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    const study = request.merge_patch.study as {
      solver: { fixed_timestep?: string | null; integrator?: string | null };
    };
    expect(study.solver).toMatchObject({
      fixed_timestep: "1e-13",
      integrator: "heun",
    });
  });

  it("rejects non-decimal solver text instead of emitting backend-invalid values", () => {
    const draft = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        solver: {
          fixed_timestep: "0x10",
          integrator: "heun",
        },
      },
    });
    const request = buildStudyGlobalMergePatch(draft);
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    const study = request.merge_patch.study as {
      solver?: { fixed_timestep?: string | null };
    };
    expect(study.solver?.fixed_timestep).toBeNull();
    expect(validateStudyGlobalDraft(draft).map((issue) => issue.message)).toContain(
      "Fixed dt must be finite and positive.",
    );
  });

  it("carries the authored scene revision on an FDM grid transaction", () => {
    const draft = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        fdm: { default_cell: [2e-9, 2e-9, 1e-9] },
      },
    });
    expect(
      buildStudyGlobalMergePatch(draft, {
        baseRevision: 17,
        sessionDiscretization: "fdm",
      }),
    ).toMatchObject({
      kind: "merge_patch",
      base_revision: 17,
      merge_patch: { study: { fdm: { default_cell: [2e-9, 2e-9, 1e-9] } } },
    });
  });

  it("narrows a sole FDM default-cell edit to the exact grid-policy leaf", () => {
    const baseline = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        fdm: { default_cell: [2e-9, 2e-9, 2e-9] },
      },
    });
    if (!baseline.fdm) throw new Error("expected an FDM baseline draft");
    const draft: StudyGlobalDraft = {
      ...baseline,
      fdm: { ...baseline.fdm, defaultCell: "1e-9, 2e-9, 2e-9" },
    };

    expect(buildStudyGlobalMergePatch(draft, {
      baseRevision: 17,
      baselineDraft: baseline,
      sessionDiscretization: "fdm",
    })).toEqual({
      kind: "merge_patch",
      base_revision: 17,
      merge_patch: {
        study: { fdm: { default_cell: [1e-9, 2e-9, 2e-9] } },
      },
    });
  });

  it("keeps the full global patch for a no-change baseline", () => {
    const baseline = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        fdm: { default_cell: [2e-9, 2e-9, 2e-9] },
      },
    });
    const context: StudyExecutionDiscretizationContext = {
      baseRevision: 17,
      baselineDraft: baseline,
      sessionDiscretization: "fdm",
    };
    const request = buildStudyGlobalMergePatch(baseline, context);

    expect(request).toEqual(buildStudyGlobalMergePatch(baseline, {
      baseRevision: 17,
      sessionDiscretization: "fdm",
    }));
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(request.merge_patch.study).toHaveProperty("exchange_enabled");
    expect(request.merge_patch.study.fdm).toHaveProperty("demag");
  });

  it.each([
    ["solver", (draft: StudyGlobalDraft): StudyGlobalDraft => ({
      ...draft,
      solver: { ...draft.solver, fixDt: "1e-13" },
    }), {}],
    ["external field", (draft: StudyGlobalDraft): StudyGlobalDraft => ({
      ...draft,
      externalField: "0, 0, 1",
    }), {}],
    ["FDM demag", (draft: StudyGlobalDraft): StudyGlobalDraft => ({
      ...draft,
      fdm: { ...draft.fdm!, demagMode: "three_d" },
    }), {}],
    ["FDM per-magnet grid", (draft: StudyGlobalDraft): StudyGlobalDraft => ({
      ...draft,
      fdm: { ...draft.fdm!, perMagnet: '{"free":{"cell":[1e-9,1e-9,1e-9]}}' },
    }), {}],
    ["execution-profile field", (draft: StudyGlobalDraft): StudyGlobalDraft => ({
      ...draft,
      requestedDevice: "gpu",
    }), { executionProfileBound: true }],
  ] as Array<[
    string,
    (draft: StudyGlobalDraft) => StudyGlobalDraft,
    Partial<StudyExecutionDiscretizationContext>,
  ]>)("retains full serialization when an FDM cell edit also changes %s", (
    _label,
    addChange,
    contextOverride,
  ) => {
    const baseline = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        fdm: { default_cell: [2e-9, 2e-9, 2e-9] },
      },
    });
    if (!baseline.fdm) throw new Error("expected an FDM baseline draft");
    const cellDraft: StudyGlobalDraft = {
      ...baseline,
      fdm: { ...baseline.fdm, defaultCell: "1e-9, 2e-9, 2e-9" },
    };
    const draft = addChange(cellDraft);
    const context = {
      baseRevision: 17,
      sessionDiscretization: "fdm",
      ...contextOverride,
    };

    expect(buildStudyGlobalMergePatch(draft, {
      ...context,
      baselineDraft: baseline,
    })).toEqual(buildStudyGlobalMergePatch(draft, context));
  });

  it("serializes blank optional global fields as null merge-patch removals", () => {
    const request = buildStudyGlobalMergePatch({
      demagEnabled: true,
      demagRealization: "auto",
      exchangeEnabled: true,
      externalField: "",
      femDemagSolverPolicy: "",
      requestedBackend: "auto",
      requestedCpuThreads: "",
      requestedDevice: "auto",
      requestedMode: "strict",
      requestedPrecision: "double",
      parallelExecution: {
        mode: "adaptive",
        maxCpuPercent: "90",
        maxMemoryPercent: "80",
        memoryReserveMiB: "1024",
        maxWorkers: "",
        threadsPerWorker: "1",
      },
      solver: {
        adaptiveTimestep: null,
        demagInterval: "",
        dtInitial: "",
        dtMax: "",
        dtMin: "",
        energyTolerance: "",
        fixDt: "",
        integrator: "",
        maxErr: "",
        maxRelaxSteps: "",
        relaxAlgorithm: "",
        timestepMode: "auto",
        torqueTolerance: "",
      },
    });
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");

    expect(request.merge_patch.study).toMatchObject({
      external_field: null,
      fem_demag_solver_policy: null,
      requested_cpu_threads: null,
      solver: {},
    });
  });

  it("round-trips advanced adaptive tolerances without synthesizing dt_initial", () => {
    const draft = createStudyGlobalDraft({
      study: {
        solver: {
          adaptive_timestep: {
            atol: 1e-8,
            rtol: 1e-5,
            dt_initial: "",
            dt_min: 1e-16,
            dt_max: 1e-13,
            safety: 0.9,
            growth_limit: 2,
            shrink_limit: 0.2,
            max_spin_rotation: 0.15,
            norm_tolerance: 2e-6,
          },
          integrator: "rk45",
        },
      },
    });
    expect(draft.solver).toMatchObject({
      integrator: "rk45",
      timestepMode: "adaptive_advanced",
      adaptiveTimestep: {
        atol: "1e-8",
        rtol: "0.00001",
        dtInitial: "",
        dtMax: "1e-13",
        dtMin: "1e-16",
        maxSpinRotation: "0.15",
        normTolerance: "0.000002",
      },
    });
    const request = buildStudyGlobalMergePatch(draft);
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge patch");
    expect(request.merge_patch.study).toMatchObject({
      solver: {
        adaptive_timestep: {
          atol: "1e-8",
          rtol: "0.00001",
          dt_initial: null,
          dt_min: "1e-16",
          dt_max: "1e-13",
          max_spin_rotation: "0.15",
          norm_tolerance: "0.000002",
        },
      },
    });
  });

  it("validates global vector and CPU thread fields", () => {
    expect(
      validateStudyGlobalDraft({
        demagEnabled: true,
        demagRealization: "auto",
        exchangeEnabled: true,
        externalField: "1, 2",
        femDemagSolverPolicy: "[]",
        requestedBackend: "",
        requestedCpuThreads: "0",
        requestedDevice: "auto",
        requestedMode: "strict",
        requestedPrecision: "double",
        parallelExecution: {
          mode: "adaptive",
          maxCpuPercent: "90",
          maxMemoryPercent: "80",
          memoryReserveMiB: "1024",
          maxWorkers: "",
          threadsPerWorker: "1",
        },
      solver: {
        adaptiveTimestep: null,
        demagInterval: "",
        dtInitial: "",
        dtMax: "1e-15",
        dtMin: "1e-14",
        energyTolerance: "",
        fixDt: "",
        integrator: "rk45",
        maxErr: "1e-6",
        maxRelaxSteps: "",
        relaxAlgorithm: "",
        timestepMode: "adaptive_max_error",
        torqueTolerance: "",
      },
      }).map((issue) => issue.message),
    ).toEqual([
      "Backend is required.",
      "External field must contain three finite numbers.",
      "CPU threads must be a positive integer.",
      "Adaptive parallel execution requires an explicit FEM CPU lane for independent eigen k execution.",
      "Adaptive parallel execution requires a known Relax or Eigen workflow.",
      "Adaptive dt max must be greater than or equal to dt min.",
      "FEM demag policy must be a JSON object.",
    ]);
  });

  it("defaults advanced controller fields and fails closed for incomplete or unsupported execution", () => {
    const draft = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        requested_device: "gpu",
        requested_precision: "double",
        solver: {
          integrator: "rk45",
          adaptive_timestep: {
            atol: 1e-8,
            rtol: 1e-5,
            dt_min: 1e-16,
            dt_max: 1e-13,
          },
        },
      },
    });
    expect(draft.solver.adaptiveTimestep).toMatchObject({
      safety: "0.9",
      growthLimit: "2",
      shrinkLimit: "0.2",
    });
    expect(validateStudyGlobalDraft(draft, {
      algorithmsAvailable: ["llg_overdamped"],
    }).map((issue) => issue.message)).toContain(
      "Adaptive FDM execution requires an explicit CPU device.",
    );

    const incomplete = {
      ...draft,
      requestedDevice: "cpu",
      solver: {
        ...draft.solver,
        integrator: "heun",
        adaptiveTimestep: {
          ...draft.solver.adaptiveTimestep!,
          dtMax: "",
        },
      },
    };
    const messages = validateStudyGlobalDraft(incomplete).map((issue) => issue.message);
    expect(messages).toContain("Adaptive dt max must be finite and positive.");
    expect(messages).toContain("Adaptive policy requires RK23 or RK45.");

    const invalidGuards = {
      ...draft,
      requestedDevice: "cpu",
      solver: {
        ...draft.solver,
        adaptiveTimestep: {
          ...draft.solver.adaptiveTimestep!,
          maxSpinRotation: "0",
          normTolerance: "Infinity",
        },
      },
    };
    const guardMessages = validateStudyGlobalDraft(invalidGuards).map((issue) => issue.message);
    expect(guardMessages).toContain("Max spin rotation must be finite and positive.");
    expect(guardMessages).toContain("Norm tolerance must be finite and positive.");
  });

  it("rejects adaptive single precision even on an explicit FDM CPU lane", () => {
    const draft = createStudyGlobalDraft({
      study: {
        requested_backend: "fdm",
        requested_device: "cpu",
        requested_precision: "single",
        solver: {
          integrator: "rk45",
          dt_min: 1e-16,
          dt_max: 1e-13,
          max_err: 1e-6,
        },
      },
    });

    expect(
      validateStudyGlobalDraft(draft, {
        algorithmsAvailable: ["llg_overdamped"],
      }).map((issue) => issue.message),
    ).toContain("Adaptive execution is qualified only for double precision.");
  });

  it("clears study.compute_resources.gpu when switching requested_device to cpu (B5-1)", () => {
    const baseline = createStudyGlobalDraft({
      study: {
        requested_backend: "fem",
        requested_device: "gpu",
        compute_resources: {
          schema_version: "compute_resources.v1",
          gpu: {
            selector: "any_compatible",
            devices_per_task: 1,
            device_uuids: [],
            selection_policy: "balanced",
            allocation_mode: "shared",
          },
        },
      },
    });
    const switchedToCpu = {
      ...baseline,
      requestedDevice: "cpu",
    };

    const request = buildStudyGlobalMergePatch(switchedToCpu, {
      baselineDraft: baseline,
    });
    expect(request.kind).toBe("merge_patch");
    if (request.kind !== "merge_patch") throw new Error("expected merge_patch");
    const study = request.merge_patch.study as Record<string, unknown>;
    expect(study.requested_device).toBe("cpu");
    expect(study.compute_resources).toEqual({
      schema_version: "compute_resources.v1",
      gpu: null,
    });
  });
});
