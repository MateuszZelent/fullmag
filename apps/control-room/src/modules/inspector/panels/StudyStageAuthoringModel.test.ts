import { describe, expect, it } from "vitest";
import type { ActiveLaneCapabilitySnapshot } from "@/kernel/resources/useActiveLaneCapabilities";
import { DEFAULT_RELAX_TORQUE_APM } from "@/shared/domain/physics/torqueUnits";
import { readStudyStageSource } from "@/shared/domain/study/studyStageSource";
import { validateStudyWorkflow } from "./stages/studyWorkflowState";
import { createPipelineStudyStageDrafts } from "./studyPipelineStageDrafts";
import { toEigenmodesStudyStageDraft } from "../inspectors/study/stages/spectralStageShared";
import {
  buildEigenmodesStageNotices,
  buildHydratedEigenmodesBaseline,
  buildHydratedFrequencyResponseBaseline,
  createFallbackFrequencyResponseBaseline,
  deriveFrequencyResponseFieldPatch,
  toFrequencyResponseStudyStageDraft,
  createFallbackEigenmodesBaseline,
  deriveEigenmodesFieldPatch,
} from "../inspectors/study/stages/spectralStageModels";

import {
  FREQUENCY_PRECONDITIONERS,
  buildStudyPipelineStageMergePatch,
  buildStudyStagesMergePatch,
  createDefaultStudyStageDraft,
  createStudyStageDraft,
  createStudyStageDrafts,
  isPeriodicSpinWaveBc,
  relaxationAlgorithmAvailability,
  studyStageDraftToSceneStage,
  validateStudyStageDraft,
} from "./StudyStageAuthoringModel";

describe("frequency response preconditioner", () => {
  const coupled = ["bernstein_poisson", "bernstein_poisson_ras", "bernstein_poisson_fp32"];
  const bernstein = ["bernstein_two_level", ...coupled];

  it.each(coupled)("round-trips an optional integer workspace budget for %s", (choice) => {
    const loaded = createStudyStageDraft({
      kind: "frequency_response", frequency_solver_method: "auto",
      frequency_solver_preconditioner: choice, frequency_solver_preconditioner_workspace_bytes: 5368709120,
      frequency_values_hz: [14.263e9],
    }, 0);
    expect(loaded.solverPreconditionerWorkspaceBytes).toBe("5368709120");
    const editor = {
      ...createFallbackFrequencyResponseBaseline(loaded.stageId),
      solverPreconditioner: choice, solverPreconditionerWorkspaceBytes: "68719476736",
    };
    const edited = toFrequencyResponseStudyStageDraft(editor, loaded);
    expect(studyStageDraftToSceneStage(edited)).toMatchObject({
      frequency_solver_preconditioner_workspace_bytes: 68719476736,
      solver_preconditioner_workspace_bytes: 68719476736,
    });
    const removed = studyStageDraftToSceneStage({ ...edited, solverPreconditionerWorkspaceBytes: "" });
    expect(removed).not.toHaveProperty("frequency_solver_preconditioner_workspace_bytes");
    expect(removed).not.toHaveProperty("solver_preconditioner_workspace_bytes");
    expect(deriveFrequencyResponseFieldPatch("solverPreconditioner", "bernstein_poisson_fp32", editor)).toBeNull();
    expect(deriveFrequencyResponseFieldPatch("solverPreconditioner", "auto", editor))
      .toEqual({ solverPreconditionerWorkspaceBytes: "" });
  });

  it("keeps the CPU P2 choices and direct solve budget in an imported study on save", () => {
    const relax = createStudyStageDraft({
      kind: "relax", relax_algorithm: "tangent_newton", torque_tolerance: 1e-3, max_steps: "10",
    }, 0);
    expect(studyStageDraftToSceneStage(relax)).toMatchObject({
      algorithm: "tangent_newton", torque_tolerance_apm: 1e-3,
    });
    const rf = createStudyStageDraft({
      kind: "frequency_response", frequency_solver_method: "lagrange_direct_fp32",
      frequency_solver_preconditioner_workspace_bytes: 5368709120,
      frequency_values_hz: [14.263e9], frequency_equilibrium_source: "relax",
    }, 1);
    const saved = toFrequencyResponseStudyStageDraft({
      ...createFallbackFrequencyResponseBaseline(rf.stageId),
      explicitFrequenciesText: "14.263GHz", sweepMode: "explicit_list", equilibriumSource: "relax",
    }, rf);
    expect(studyStageDraftToSceneStage(saved)).toMatchObject({
      frequency_solver_method: "lagrange_direct_fp32",
      frequency_solver_preconditioner_workspace_bytes: 5368709120,
      frequency_equilibrium_source: "relax",
    });
    expect(() => studyStageDraftToSceneStage({
      ...saved, solverPreconditionerWorkspaceBytes: "-1",
    })).toThrow(/workspace/);
  });

  it("rejects edits incompatible with the imported Lagrange P2 plan before Apply", () => {
    const relax = createStudyStageDraft({
      kind: "relax", relax_algorithm: "tangent_newton", torque_tolerance: 0.003, max_steps: "40",
    }, 0);
    const rf = createStudyStageDraft({
      kind: "frequency_response", frequency_solver_method: "lagrange_direct_fp32",
      frequency_values_hz: [14.263e9], frequency_equilibrium_source: "relax",
      frequency_excitation_field_au_per_m: [0, 0, 795.77], frequency_damping_policy: "include",
      frequency_solver_preconditioner_workspace_bytes: 34359738368,
    }, 1);
    const errors = (value: typeof relax) =>
      validateStudyStageDraft(value).filter(issue => issue.severity === "error");
    expect(errors(relax)).toEqual([]);
    expect(errors(rf)).toEqual([]);
    for (const edit of [
      { torqueTolerance: "0.00301" }, { energyTolerance: "1e-30" }, { maxRelaxationTime: "1ns" },
    ]) {
      expect.soft(errors({ ...relax, ...edit })).not.toHaveLength(0);
    }
    for (const edit of [
      { frequenciesHz: "14.263GHz, 14.4GHz" }, { equilibriumSource: "provided" },
      { excitationPhaseRad: "0.01" }, { excitationField: "0,0,0" }, { dampingPolicy: "ignore" },
      { includeDemag: false }, { bc: "periodic_1d" }, { magnetostaticBc: "periodic_airbox_k0" },
    ]) {
      expect.soft(errors({ ...rf, ...edit })).not.toHaveLength(0);
    }
    expect(errors({
      ...rf, solverMethod: "auto", solverPreconditionerWorkspaceBytes: "",
      frequenciesHz: "14.263GHz, 14.4GHz", excitationPhaseRad: "0.01",
      equilibriumSource: "provided", dampingPolicy: "ignore",
    })).toEqual([]);
  });

  it("checks the immediately preceding enabled Newton stage for direct P2 only", () => {
    const newton = createStudyStageDraft({
      kind: "relax", relax_algorithm: "tangent_newton", torque_tolerance: 0.001, max_steps: "40",
    }, 0);
    const other = createDefaultStudyStageDraft("run", 1);
    const rf = createStudyStageDraft({
      kind: "frequency_response", frequency_solver_method: "lagrange_direct_fp32",
      frequency_values_hz: [14.263e9], frequency_equilibrium_source: "relax",
    }, 2);
    const check = (before: typeof newton[], expected: boolean) => {
      const stageDrafts = [...before, rf];
      const baseline = buildHydratedFrequencyResponseBaseline({
        requestedDevice: "cpu", requestedPrecision: "double",
        selectedStageDraft: rf, selectedStageIndex: before.length, stageDrafts,
        selection: {
          kind: "study.stage.frequency_response",
          ref: { type: "study-stage", stageId: rf.stageId, stageIndex: before.length },
        },
      });
      expect.soft(baseline.hasPrecedingRelax).toBe(expected);
      expect.soft(validateStudyWorkflow(stageDrafts).some(issue =>
        issue.severity === "error" && issue.message.includes("Tangent Newton")
      )).toBe(!expected);
    };
    check([newton], true);
    check([newton, { ...other, stageEnabled: false }], true);
    check([newton, { ...other, pipelineAncestorsEnabled: false }], true);
    check([], false);
    check([{ ...newton, stageEnabled: false }], false);
    check([{ ...newton, pipelineAncestorsEnabled: false }], false);
    check([{ ...newton, algorithm: "projected_gradient_bb" }], false);
    check([newton, other], false);
    expect(validateStudyWorkflow([{ ...rf, stageEnabled: false }])).toEqual([]);
    expect(validateStudyWorkflow([{ ...rf, solverMethod: "auto" }])).toEqual([]);
    expect(validateStudyWorkflow([
      { ...newton, pipelineNodeId: "eq", pipelineNodeEnabled: true, stageEnabled: false }, rf,
    ])).toContainEqual(expect.objectContaining({ index: 0, severity: "error" }));
  });

  it("skips a disabled P2 group and re-enables its RF node through the inspector transaction", () => {
    const relax = {
      node_kind: "primitive", id: "eq", stage_kind: "relax", label: "Relax", enabled: true,
      payload: { relax_algorithm: "tangent_newton", max_steps: "40", torque_tolerance: "0.001" },
    };
    const rf = {
      node_kind: "primitive", id: "rf", stage_kind: "frequency_response", label: "RF",
      payload: {
        frequency_solver_method: "lagrange_direct_fp32", frequency_values_hz: [14.263e9],
        frequency_equilibrium_source: "relax", frequency_include_demag: true,
        frequency_excitation_field_au_per_m: [0, 0, 795.77], frequency_damping_policy: "include",
      },
    };
    const hydrate = (groupEnabled: boolean, enabled: boolean) => {
      const group = {
        node_kind: "group", id: "batch", label: "Batch", enabled: groupEnabled,
        children: [relax, { ...rf, enabled }],
      };
      const scene = { study: { study_pipeline: { version: "study_pipeline.v2", nodes: [group] } } };
      const stageDrafts = createPipelineStudyStageDrafts(readStudyStageSource(scene.study).entries);
      const base = stageDrafts[1]!;
      const baseline = buildHydratedFrequencyResponseBaseline({
        requestedDevice: "cpu", requestedPrecision: "double",
        selectedStageDraft: base, selectedStageIndex: 1, stageDrafts,
        selection: {
          kind: "study.stage.frequency_response",
          ref: { type: "study-stage", stageId: "rf", stageIndex: 1 },
        },
      });
      return { scene, stageDrafts, base, baseline };
    };
    const disabled = hydrate(false, true);
    expect(disabled.base.pipelineAncestorsEnabled).toBe(false);
    expect(disabled.baseline.stageEnabled).toBe(true);
    expect.soft(disabled.baseline.hasPrecedingRelax).toBe(true);
    expect(validateStudyWorkflow(disabled.stageDrafts)).toEqual([]);
    const { scene, base, baseline } = hydrate(true, false);
    expect(baseline.stageEnabled).toBe(false);
    const enabled = toFrequencyResponseStudyStageDraft({ ...baseline, stageEnabled: true }, base);
    expect.soft(enabled.stageEnabled).toBe(true);
    const patch = buildStudyPipelineStageMergePatch(enabled, 7, scene);
    expect(patch).toMatchObject({
      merge_patch: { study: { study_pipeline: { nodes: [{
        id: "batch", enabled: true, children: [relax, { ...rf, enabled: true }],
      }] } } },
    });
  });

  it("rejects fractional, excessive or unrelated workspace limits before Apply", () => {
    const draft = {
      ...createDefaultStudyStageDraft("frequency_response", 0),
      solverPreconditioner: "bernstein_poisson_fp32", frequenciesHz: "14.263GHz",
      includeDemag: true, bc: "free", magnetostaticBc: "open", solverMethod: "auto",
      solverPreconditionerWorkspaceBytes: "1",
    };
    const workspaceErrors = (value: typeof draft) =>
      validateStudyStageDraft(value).filter(issue => issue.message.includes("workspace"));
    expect(workspaceErrors(draft)).toHaveLength(0);
    for (const raw of ["0", "-1", "1.5", "1e9", "NaN", "68719476737"]) {
      const bad = { ...draft, solverPreconditionerWorkspaceBytes: raw };
      expect(workspaceErrors(bad)).not.toHaveLength(0);
      expect(() => studyStageDraftToSceneStage(bad)).toThrow(/workspace/);
    }
    for (const solverPreconditioner of ["", "auto", "block_jacobi", "none", "bernstein_two_level"]) {
      const bad = { ...draft, solverPreconditioner };
      expect(workspaceErrors(bad)).not.toHaveLength(0);
      expect(() => studyStageDraftToSceneStage(bad)).toThrow(/workspace/);
    }
  });

  it("offers the oneMKL correction only as an explicit choice", () => {
    expect(FREQUENCY_PRECONDITIONERS).toContainEqual({
      value: "bernstein_poisson_ras", label: "Bernstein + Poisson RAS (FEM CPU, oneMKL)",
    });
    const draft = createDefaultStudyStageDraft("frequency_response", 0);
    expect(draft.solverPreconditioner).not.toBe("bernstein_poisson_ras");
    expect(draft.solverPreconditioner).not.toBe("bernstein_poisson_fp32");
    expect(FREQUENCY_PRECONDITIONERS.some(({ value }) => value === "bernstein_poisson_fp32")).toBe(true);
    expect(studyStageDraftToSceneStage(draft)).not.toHaveProperty("frequency_solver_preconditioner_workspace_bytes");
  });

  it.each(["auto", "block_jacobi", "none", ...bernstein])(
    "preserves and edits the %s request independently of the method and restart",
    (choice) => {
      const loaded = createStudyStageDraft({
        kind: "frequency_response", entrypoint_kind: "pipeline_frequency_response",
        frequency_solver_method: "auto", frequency_solver_preconditioner: choice,
        frequency_solver_restart_iterations: 64, frequency_values_hz: [14.263e9],
      }, 0);
      expect(loaded.solverPreconditioner).toBe(choice);
      const stage = studyStageDraftToSceneStage(loaded);
      expect(stage).toMatchObject({
        frequency_solver_method: "auto", frequency_solver_preconditioner: choice,
        solver_preconditioner: choice, frequency_solver_restart_iterations: 64,
      });
      const edited = toFrequencyResponseStudyStageDraft({
        ...createFallbackFrequencyResponseBaseline(loaded.stageId),
        solverPreconditioner: "bernstein_two_level",
      }, loaded);
      expect(studyStageDraftToSceneStage(edited)).toMatchObject({
        frequency_solver_preconditioner: "bernstein_two_level", frequency_solver_restart_iterations: 64,
      });
      const removed = studyStageDraftToSceneStage({ ...edited, solverPreconditioner: "" });
      expect(removed).not.toHaveProperty("frequency_solver_preconditioner");
      expect(removed).not.toHaveProperty("solver_preconditioner");
    },
  );

  it.each(bernstein)("reports incompatible %s requests", (solverPreconditioner) => {
    const draft = {
      ...createDefaultStudyStageDraft("frequency_response", 0),
      includeDemag: true, solverPreconditioner, frequenciesHz: "14.263GHz",
      magnetostaticBc: "open", bc: "free", solverMethod: "auto",
    };
    const errors = (value: typeof draft, device = "cpu") =>
      validateStudyStageDraft(value, { backend: "fem", device, mode: "strict", precision: "double" })
        .filter(issue => issue.message.includes("Bernstein"));
    expect(errors(draft)).toHaveLength(0);
    expect(errors(draft, "gpu")).not.toHaveLength(0);
    expect(errors({ ...draft, bc: "{" })).not.toHaveLength(0);
    expect(errors({ ...draft, includeDemag: false })).not.toHaveLength(0);
    expect(errors({ ...draft, solverMethod: "schur_reduced" })).not.toHaveLength(0);
    expect(errors({ ...draft, frequenciesHz: "1GHz, 2GHz" })).not.toHaveLength(0);
  });
});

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
    backend: "fem",
    device,
    discretization: "fem",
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
      engine_id: "test-fem",
      authored_intent: "problem_ir.runtime_selection",
      effective_request: "session.runtime_resolution",
    },
    qualification: { status: "not_asserted", reason: "Test fixture." },
    operations,
  };
}

describe("StudyStageAuthoringModel", () => {
  it("round-trips the BDMM basis and validates its execution constraints", () => {
    const draft = {
      ...createDefaultStudyStageDraft("eigenmodes", 0),
      operator: "bdmm", bdmmHarmonics: "0", bdmmThicknessModes: "3",
      bc: "floquet", includeDemag: true, dampingPolicy: "ignore",
      magnetostaticBc: "open", equilibriumSource: "provided",
    };
    expect(validateStudyStageDraft(draft)).toEqual([]);
    const stage = studyStageDraftToSceneStage(draft);
    expect(stage).toMatchObject({ eigen_operator: "bdmm", bdmm_harmonics: 0,
      bdmm_thickness_modes: 3, eigen_spin_wave_bc: "floquet" });
    const hydrated = createStudyStageDraft(stage, 0);
    expect(hydrated).toMatchObject({ operator: "bdmm", bdmmHarmonics: "0",
      bdmmThicknessModes: "3", bc: "floquet" });
    expect(studyStageDraftToSceneStage({ ...draft, bdmmHarmonics: "", bdmmThicknessModes: "" }))
      .toMatchObject({ bdmm_harmonics: null, bdmm_thickness_modes: null });
    expect(validateStudyStageDraft({ ...draft, bdmmThicknessModes: "0" }).some((issue) => issue.message.includes("BDMM thickness"))).toBe(true);
    const cpu = { backend: "fdm", device: "cpu", mode: "strict", precision: "double", demagEnabled: false };
    expect(validateStudyStageDraft({ ...draft, target: "nearest", targetFrequency: "0", includeDemag: false }, cpu)).toEqual([]);
    expect(validateStudyStageDraft(draft, cpu).some(issue => issue.message.includes("demagnetization"))).toBe(true);
    expect(validateStudyStageDraft(draft, { backend: "fdm", device: "gpu", mode: "strict", precision: "double" })
      .some((issue) => issue.message.includes("FDM CPU"))).toBe(true);
  });

  it("authors FEM BDMM with a 3D path and Floquet pair configuration", () => {
    const config = { kind: "floquet", pair_ids: ["y_faces", "z_faces"],
      phase_convention: "exp_minus_i_k_dot_delta_r" };
    const base = createFallbackEigenmodesBaseline("bands");
    const draft = { ...base, operator: "bdmm" as const, calculationMode: "dispersion_modal" as const,
      equilibriumSource: "provided" as const, lateralBc: "custom" as const,
      customBcText: JSON.stringify(config), magnetostaticBc: "floquet_airbox" as const,
      normalization: "unit_l2" as const, kSamplingMode: "k_path" as const,
      kPathHighSymmetry: "A:0,1e6,2e6; B:0,2e6,-3e6 | samples=4", kSamplesPerSegment: 4,
      spectralTarget: "frequency_window" as const, windowMinHz: 0, windowMaxHz: 20e9 };
    const execution = { backend: "fem", device: "cpu", mode: "strict", precision: "double", demagEnabled: true };
    const authored = toEigenmodesStudyStageDraft(draft, undefined, "fem");
    expect(validateStudyStageDraft(authored, execution)).toEqual([]);
    const stage = studyStageDraftToSceneStage(authored);
    expect(stage).toMatchObject({ eigen_operator: "bdmm", eigen_spin_wave_bc: "floquet",
      eigen_spin_wave_bc_config: config, eigen_magnetostatic_bc: "floquet_airbox",
      eigen_target: "frequency_window", eigen_k_path: draft.kPathHighSymmetry,
      frequency_min: 0, eigen_frequency_min: 0 });
    expect(stage).not.toHaveProperty("bdmm_harmonics");
    expect(stage).not.toHaveProperty("bdmm_thickness_modes");
    const reloaded = createStudyStageDraft(stage, 0);
    expect(JSON.parse(reloaded.bc)).toEqual(config);
    expect(buildHydratedEigenmodesBaseline({
      requestedDevice: "cpu", requestedPrecision: "double", selectedStageDraft: reloaded,
      selectedStageIndex: 0, stageDrafts: [reloaded],
      selection: { kind: null, label: null, moduleSource: null, nodeId: null, objectId: null, ref: null },
    }).windowMinHz).toBe(0);
    expect(validateStudyStageDraft({ ...authored, kPath: "" }, execution).some((i) => i.message.includes("k-path"))).toBe(true);
    expect(validateStudyStageDraft(authored, { ...execution, device: "gpu" }).some((i) => i.message.includes("FEM CPU"))).toBe(true);
    expect(validateStudyStageDraft({ ...authored, target: "lowest" }, execution).some((i) => i.message.includes("frequency window"))).toBe(true);
    expect(deriveEigenmodesFieldPatch("operator", "bdmm", draft, "fem")).toMatchObject({
      lateralBc: "custom", magnetostaticBc: "floquet_airbox", spectralTarget: "frequency_window",
    });
    expect(deriveEigenmodesFieldPatch("includeDemag", false, draft, "fem")).toEqual({ magnetostaticBc: "open" });
  });
  it.each([
    ["cpu", "double", "strict"],
    ["gpu", "single", "extended"],
  ])(
    "uses planner operation state for spectral stages on %s/%s/%s",
    (device, precision, mode) => {
      const activeLane = activeLaneSnapshot({
        device,
        mode,
        precision,
        operations: {
          "study.eigenmodes": {
            state: "supported",
            reason_code: "capability_supported",
            reason: "Eigenmode execution is supported for this resolved lane.",
            requires: [],
          },
          "study.frequency_response": {
            state: "deferred",
            reason_code: "capability_deferred",
            reason: "Frequency response is deferred for this resolved lane.",
            requires: ["planner:frequency_response"],
          },
          "study.fft": {
            state: "unsupported",
            reason_code: "capability_unsupported",
            reason: "FFT is unavailable for this resolved lane.",
            requires: ["field_quantity"],
          },
        },
      });

      expect(
        validateStudyStageDraft(createDefaultStudyStageDraft("eigenmodes", 0), {
          activeLane,
          backend: "fem",
          device,
          mode,
          precision,
        }).filter((issue) => issue.message.includes("resolved lane")),
      ).toEqual([]);
      expect(
        validateStudyStageDraft(createDefaultStudyStageDraft("frequency_response", 0), {
          activeLane,
          backend: "fem",
          device,
          mode,
          precision,
        }),
      ).toContainEqual({
        message: "Frequency response is deferred for this resolved lane.",
        severity: "warning",
      });
      expect(
        validateStudyStageDraft(createDefaultStudyStageDraft("fft_response", 0), {
          activeLane,
          backend: "fem",
          device,
          mode,
          precision,
        }),
      ).toContainEqual({
        message: "FFT is unavailable for this resolved lane.",
        severity: "error",
      });
    },
  );

  it("fails closed for a spectral stage when active-lane status is unresolved", () => {
    expect(
      validateStudyStageDraft(createDefaultStudyStageDraft("eigenmodes", 0), {
        activeLane: null,
        backend: "auto",
        device: "auto",
        mode: "strict",
        precision: "double",
      }),
    ).toContainEqual({
      message: "Active-lane capability snapshot is unavailable.",
      severity: "error",
    });
  });

  it.each([
    ["relax", "study.relaxation"],
    ["run", "study.time_integration"],
  ] as const)(
    "blocks an unsupported %s draft through %s",
    (kind, operationId) => {
      const activeLane = activeLaneSnapshot({
        device: "cpu",
        mode: "strict",
        precision: "double",
        operations: {
          [operationId]: {
            state: "unsupported",
            reason_code: "capability_unsupported",
            reason: `${operationId} is unavailable for this resolved lane.`,
            requires: ["planner:resolved_lane"],
          },
        },
      });

      expect(
        validateStudyStageDraft(createDefaultStudyStageDraft(kind, 0), {
          activeLane,
          backend: "fdm",
          device: "cpu",
          mode: "strict",
          precision: "double",
        }),
      ).toContainEqual({
        message: `${operationId} is unavailable for this resolved lane.`,
        severity: "error",
      });
    },
  );

  it.each(["relax", "run"] as const)(
    "fails closed for an unresolved %s draft",
    (kind) => {
      expect(
        validateStudyStageDraft(createDefaultStudyStageDraft(kind, 0), {
          activeLane: null,
          backend: "auto",
          device: "auto",
          mode: "strict",
          precision: "double",
        }),
      ).toContainEqual({
        message: "Active-lane capability snapshot is unavailable.",
        severity: "error",
      });
    },
  );

  it.each([
    ["relax", "study.relaxation"],
    ["run", "study.time_integration"],
  ] as const)("accepts a supported %s draft", (kind, operationId) => {
    const activeLane = activeLaneSnapshot({
      device: "cpu",
      mode: "strict",
      precision: "double",
      operations: {
        [operationId]: {
          state: "supported",
          reason_code: "capability_supported",
          reason: `${operationId} is supported for this resolved lane.`,
          requires: ["planner:resolved_lane"],
        },
      },
    });

    expect(
      validateStudyStageDraft(createDefaultStudyStageDraft(kind, 0), {
        activeLane,
        backend: "fdm",
        device: "cpu",
        mode: "strict",
        precision: "double",
      }).some((issue) => issue.message.includes(operationId)),
    ).toBe(false);
  });

  it("uses canonical relaxation defaults", () => {
    expect(createDefaultStudyStageDraft("relax", 0)).toMatchObject({
      algorithm: "llg_overdamped",
      maxSteps: "50000",
      torqueTolerance: String(DEFAULT_RELAX_TORQUE_APM),
    });
    expect(createDefaultStudyStageDraft("hysteresis", 0).torqueTolerance).toBe("0.0001");
  });

  it("serializes an ordered 15-point K0 bias-field sweep in canonical A/m", () => {
    const draft = {
      ...createDefaultStudyStageDraft("eigenmodes", 0),
      biasFieldContinuationSeed: "initial_state",
      biasFieldEquilibriumPolicy: "continuation",
      biasFieldSamplesApm: Array.from(
        { length: 15 },
        (_, index) => `${40_000 + index * 1_000}, 0, 0`,
      ).join("\n"),
      bc: "periodic",
      dampingPolicy: "ignore",
      includeDemag: true,
      kVector: "0, 0, 0",
      magnetostaticBc: "periodic_airbox_k0",
    };

    const stage = studyStageDraftToSceneStage(draft);

    expect(stage).toMatchObject({
      bias_field_sweep: {
        continuation_seed: "initial_state",
        equilibrium_policy: "continuation",
        ordering: "declared",
      },
      eigen_bias_field_sweep: {
        continuation_seed: "initial_state",
        equilibrium_policy: "continuation",
        ordering: "declared",
      },
    });
    expect(
      (stage.bias_field_sweep as { samples_a_per_m: number[][] }).samples_a_per_m,
    ).toHaveLength(15);
    expect(
      (stage.bias_field_sweep as { samples_a_per_m: number[][] }).samples_a_per_m[14],
    ).toEqual([54_000, 0, 0]);
  });

  it("serializes an add-field-drive instruction with the complete antenna payload", () => {
    const draft = createDefaultStudyStageDraft("add_field_drive", 1);

    expect(studyStageDraftToSceneStage(draft)).toEqual({
      drive: {
        activation: { kind: "all_time_evolution" },
        amplitude_B_T: 1e-3,
        direction: [0, 1, 0],
        enabled: true,
        id: "k0-sinc-antenna",
        kind: "regional",
        name: "Uniform transverse k0 sinc antenna",
        spatial_profile: { kind: "uniform" },
        target: { kind: "global" },
        time_origin: "stage_local",
        waveform: {
          amplitude: 1,
          cutoff_hz: 40e9,
          kind: "sinc_pulse",
          t0: 50e-12,
        },
      },
      entrypoint_kind: "flat_add_field_drive",
      kind: "add_field_drive",
      stage_id: "add_field_drive-2",
    });
  });

  it("round-trips visible sampling and FFT configuration stages before a simple Run", () => {
    const table = createStudyStageDraft({
      enabled: true,
      entrypoint_kind: "flat_table_autosave",
      kind: "table_autosave",
      stage_id: "table-on",
      table_autosave: {
        kind: "table_autosave",
        quantities: ["t", "step", "mx", "my", "mz", "e_drive"],
        sample_period_s: 0.5e-12,
        table_id: "default",
      },
    }, 0);
    const autosave = createStudyStageDraft({
      enabled: true,
      entrypoint_kind: "flat_autosave",
      kind: "autosave",
      output: { every_seconds: 2e-12, kind: "field", name: "m" },
      quantity: "m",
      stage_id: "autosave-m",
    }, 1);
    const fft = createStudyStageDraft({
      enabled: true,
      entrypoint_kind: "flat_fft_response",
      kind: "fft_response",
      request: {
        analysis: "gamma",
        detrend: "linear",
        response_component: "my",
        schema_version: "spin_wave_response.request.v1",
        susceptibility_floor_fraction: 1e-6,
        weighting: "Ms_times_lumped_volume",
        window: "hann",
      },
      stage_id: "fft-on",
    }, 2);
    const run = createStudyStageDraft({
      entrypoint_kind: "flat_run",
      kind: "run",
      stage_id: "excite",
      until_seconds: 2e-9,
    }, 3);

    expect(table).toMatchObject({
      kind: "table_autosave",
      stageId: "table-on",
      tableAutosave: {
        enabled: true,
        samplePeriodS: "5e-13",
        tableQuantities: "t, step, mx, my, mz, e_drive",
      },
    });
    expect(autosave).toMatchObject({
      autosave: {
        clearAll: false,
        enabled: true,
        everySeconds: "2e-12",
        outputKind: "field",
        quantity: "m",
      },
      kind: "autosave",
    });
    expect(fft).toMatchObject({
      fftResponse: {
        detrend: "linear",
        enabled: true,
        responseComponent: "my",
        susceptibilityFloorFraction: "0.000001",
      },
      kind: "fft_response",
    });
    expect(studyStageDraftToSceneStage(table)).toMatchObject({
      enabled: true,
      kind: "table_autosave",
    });
    expect(studyStageDraftToSceneStage(autosave)).toMatchObject({
      enabled: true,
      kind: "autosave",
      quantity: "m",
    });
    expect(studyStageDraftToSceneStage(fft)).toMatchObject({
      enabled: true,
      kind: "fft_response",
    });
    expect(studyStageDraftToSceneStage(run)).toEqual({
      entrypoint_kind: "flat_run",
      kind: "run",
      stage_id: "excite",
      until_seconds: "2e-9",
    });
  });

  it("round-trips automatic sinc sampling for table and field outputs", () => {
    const policy = {
      kind: "auto_sinc_cutoff",
      nyquist_guard_factor: 1.3,
    };
    const table = createStudyStageDraft({
      enabled: true,
      entrypoint_kind: "flat_table_autosave",
      kind: "table_autosave",
      stage_id: "table-auto",
      table_autosave: {
        kind: "table_autosave",
        quantities: ["t", "my"],
        sample_period_policy: policy,
        table_id: "default",
      },
    }, 0);
    const autosave = createStudyStageDraft({
      enabled: true,
      entrypoint_kind: "flat_autosave",
      kind: "autosave",
      output: {
        kind: "field_auto",
        name: "m",
        sample_period_policy: policy,
      },
      quantity: "m",
      stage_id: "autosave-auto",
    }, 1);

    expect(table.tableAutosave).toMatchObject({
      readOnly: false,
      samplingMode: "auto_sinc_cutoff",
    });
    expect(autosave.autosave).toMatchObject({
      outputKind: "field",
      readOnly: false,
      samplingMode: "auto_sinc_cutoff",
    });
    expect(studyStageDraftToSceneStage(table)).toMatchObject({
      table_autosave: {
        sample_period_policy: policy,
      },
    });
    expect(
      (studyStageDraftToSceneStage(table).table_autosave as Record<string, unknown>)
        .sample_period_s,
    ).toBeUndefined();
    expect(studyStageDraftToSceneStage(autosave)).toMatchObject({
      output: {
        kind: "field_auto",
        name: "m",
        sample_period_policy: policy,
      },
    });
  });

  it("preserves an unknown table sampling policy losslessly as read-only", () => {
    const stage = {
      enabled: false,
      entrypoint_kind: "flat_table_autosave",
      kind: "table_autosave",
      stage_id: "table-future",
      table_autosave: {
        kind: "table_autosave",
        quantities: ["t", "my"],
        sample_period_policy: { kind: "adaptive_future", tolerance: 0.01 },
        table_id: "future-table",
      },
    };
    const draft = createStudyStageDraft(stage, 0);

    expect(draft.tableAutosave).toMatchObject({
      enabled: false,
      readOnly: true,
      samplingMode: "explicit",
    });
    expect(studyStageDraftToSceneStage(draft)).toEqual(stage);
  });

  it("validates each configuration stage independently while allowing an unsampled Run", () => {
    expect(validateStudyStageDraft(createDefaultStudyStageDraft("run", 0))).toEqual([]);

    const table = createDefaultStudyStageDraft("table_autosave", 0);
    const autosave = createDefaultStudyStageDraft("autosave", 1);
    const fft = createDefaultStudyStageDraft("fft_response", 2);
    expect(validateStudyStageDraft({
      ...table,
      tableAutosave: { ...table.tableAutosave, samplePeriodS: "NaN" },
    }).map((issue) => issue.message)).toContain(
      "Table autosave t_sampling must be a positive finite number.",
    );
    expect(validateStudyStageDraft({
      ...autosave,
      autosave: { ...autosave.autosave, everySeconds: "0" },
    }).map((issue) => issue.message)).toContain(
      "Autosave cadence must be a positive finite number.",
    );
    expect(validateStudyStageDraft({
      ...fft,
      fftResponse: { ...fft.fftResponse, susceptibilityFloorFraction: "1" },
    }).map((issue) => issue.message)).toContain(
      "Susceptibility floor fraction must be in [0, 1).",
    );
  });

  it("migrates legacy nested Run sampling into visible ordered instructions without data loss", () => {
    const drafts = createStudyStageDrafts([
      {
        entrypoint_kind: "flat_run",
        kind: "run",
        sampling: {
          outputs: [
            { every_seconds: 2e-12, kind: "field", name: "m" },
            { every_seconds: 5e-13, kind: "field", name: "H_drive" },
          ],
          table_autosave: {
            kind: "table_autosave",
            quantities: ["t", "mx", "my"],
            sample_period_s: 5e-13,
            table_id: "default",
          },
        },
        spin_wave_response: {
          analysis: "gamma",
          detrend: "linear",
          response_component: "my",
          schema_version: "spin_wave_response.request.v1",
          susceptibility_floor_fraction: 1e-6,
          weighting: "Ms_times_lumped_volume",
          window: "hann",
        },
        stage_id: "legacy-run",
        until_seconds: 2e-9,
      },
    ]);

    expect(drafts.map((draft) => draft.kind)).toEqual([
      "autosave",
      "table_autosave",
      "autosave",
      "autosave",
      "fft_response",
      "run",
    ]);
    expect(drafts[0].autosave).toMatchObject({ clearAll: true, enabled: false });
    expect(drafts[1].tableAutosave).toMatchObject({
      enabled: true,
      samplePeriodS: "5e-13",
    });
    expect(drafts[2].autosave.quantity).toBe("m");
    expect(drafts[3].autosave.quantity).toBe("H_drive");
    expect(drafts[4].fftResponse.enabled).toBe(true);
    expect(studyStageDraftToSceneStage(drafts[5])).toEqual({
      entrypoint_kind: "flat_run",
      kind: "run",
      stage_id: "legacy-run",
      until_seconds: "2e-9",
    });
  });

  it("preserves an unsupported stage losslessly as read-only", () => {
    const stage = {
      kind: "future_solver_action",
      stage_id: "future-1",
      nested: { opaque: [1, 2, 3] },
    };

    const [draft] = createStudyStageDrafts([stage]);

    expect(draft.kind).toBe("unsupported");
    expect(draft.rawStage).toEqual(stage);
    expect(studyStageDraftToSceneStage(draft)).toEqual(stage);
    expect(validateStudyStageDraft(draft)).toContainEqual({
      message: "Unsupported study stage is preserved losslessly and remains read-only.",
      severity: "warning",
    });
  });

  it("preserves an unsupported FFT request losslessly as read-only", () => {
    const request = {
      analysis: "gamma",
      response_component: "my",
      window: "blackman",
    };
    const draft = createStudyStageDraft({
      enabled: true,
      kind: "fft_response",
      request,
      stage_id: "future-fft",
    }, 0);

    expect(draft).toMatchObject({
      fftResponse: {
        rawRequest: request,
        readOnly: true,
      },
      kind: "fft_response",
    });
    expect(studyStageDraftToSceneStage(draft)).toMatchObject({ request });
    expect(validateStudyStageDraft(draft)).toContainEqual({
      message: "Unsupported FFT response request is preserved read-only.",
      severity: "warning",
    });
  });

  it("serializes algorithm-specific canonical relaxation fields", () => {
    const llg = studyStageDraftToSceneStage({
      ...createDefaultStudyStageDraft("relax", 0),
      demagInterval: "2e-12",
      dt: "1e-13",
      energyTolerance: "1e-20",
      maxRelaxationTime: "4e-9",
      solver: "rk45",
      timestepMode: "fixed",
    });
    expect(llg).toMatchObject({
      algorithm: "llg_overdamped",
      demag_interval_s: 2e-12,
      energy_tolerance_j: 1e-20,
      fixed_timestep: "1e-13",
      integrator: "rk45",
      max_relaxation_time_s: 4e-9,
      max_steps: "50000",
      torque_tolerance_apm: DEFAULT_RELAX_TORQUE_APM,
    });

    const direct = studyStageDraftToSceneStage({
      ...createDefaultStudyStageDraft("relax", 0),
      algorithm: "projected_gradient_bb",
      demagInterval: "2e-12",
      dt: "1e-13",
      maxRelaxationTime: "4e-9",
      relaxAlpha: "1",
      solver: "rk45",
    });
    expect(direct).toMatchObject({
      algorithm: "projected_gradient_bb",
      max_steps: "50000",
      torque_tolerance_apm: DEFAULT_RELAX_TORQUE_APM,
    });
    expect(direct).not.toHaveProperty("demag_interval_s");
    expect(direct).not.toHaveProperty("fixed_timestep");
    expect(direct).not.toHaveProperty("integrator");
    expect(direct).not.toHaveProperty("max_relaxation_time_s");
    expect(direct).not.toHaveProperty("relax_alpha");
  });

  it("round-trips canonical LLG relaxation controls", () => {
    const draft = createStudyStageDraft(
      {
        algorithm: "llg_overdamped",
        demag_interval_s: 2e-12,
        energy_tolerance_j: 1e-20,
        fixed_timestep: 1e-13,
        integrator: "rk45",
        kind: "relax",
        max_relaxation_time_s: 4e-9,
        max_steps: 50000,
        stage_id: "relax-1",
        torque_tolerance_apm: 1e-4,
      },
      0,
    );
    expect(draft).toMatchObject({
      demagInterval: "2e-12",
      dt: "1e-13",
      energyTolerance: "1e-20",
      maxRelaxationTime: "4e-9",
      solver: "rk45",
      torqueTolerance: "0.0001",
    });
  });

  it("preserves adaptive timestep mode without converting dt_initial to fixed", () => {
    const draft = createStudyStageDraft(
      {
        adaptive_timestep: {
          atol: 1e-6,
          dt_min: 1e-17,
          dt_max: 1e-13,
          rtol: 0,
          tolerance_mode: "max_error",
        },
        algorithm: "llg_overdamped",
        kind: "relax",
        max_steps: 50000,
        stage_id: "adaptive",
        torque_tolerance_apm: 1e-4,
      },
      0,
    );
    expect(draft).toMatchObject({
      dt: "",
      dtMax: "1e-13",
      dtMin: "1e-17",
      maxError: "0.000001",
      toleranceMode: "max_error",
      timestepMode: "adaptive",
    });
    expect(studyStageDraftToSceneStage(draft)).toMatchObject({
      adaptive_timestep: {
        atol: 1e-6,
        dt_min: 1e-17,
        dt_max: 1e-13,
        rtol: 0,
        tolerance_mode: "max_error",
      },
    });
    expect(
      (studyStageDraftToSceneStage(draft).adaptive_timestep as Record<string, unknown>)
        .dt_initial,
    ).toBeUndefined();
    expect(studyStageDraftToSceneStage(draft)).not.toHaveProperty("fixed_timestep");
  });

  it("keeps omitted adaptive dt_initial valid and rejects incomplete or CUDA FDM execution", () => {
    const draft = createStudyStageDraft(
      {
        adaptive_timestep: {
          atol: 1e-6,
          dt_min: 1e-16,
          dt_max: 1e-13,
          rtol: 0,
          tolerance_mode: "max_error",
        },
        algorithm: "llg_overdamped",
        integrator: "rk45",
        kind: "relax",
        max_steps: 50000,
        stage_id: "adaptive",
        torque_tolerance_apm: 1e-4,
      },
      0,
    );
    expect(draft.dt).toBe("");
    expect(validateStudyStageDraft(draft, {
      algorithmsAvailable: ["llg_overdamped"],
      backend: "fdm",
      device: "cpu",
      mode: "strict",
    }).map((issue) => issue.message)).not.toContain("dt must be finite and positive.");

    const incomplete = { ...draft, dtMax: "" };
    expect(validateStudyStageDraft(incomplete, {
      algorithmsAvailable: ["llg_overdamped"],
      backend: "fdm",
      device: "gpu",
      mode: "strict",
    }).map((issue) => issue.message)).toEqual(expect.arrayContaining([
      "Adaptive dt max is required and must be a positive time.",
      "Adaptive FDM execution requires an explicit CPU device.",
    ]));
  });

  it("preserves advanced adaptive atol and rtol separately", () => {
    const draft = createStudyStageDraft(
      {
        adaptive_timestep: {
          atol: 1e-8,
          dt_initial: 2e-15,
          dt_min: 1e-16,
          dt_max: 1e-13,
          rtol: 1e-5,
          tolerance_mode: "advanced",
        },
        algorithm: "llg_overdamped",
        kind: "relax",
        max_steps: 50000,
        stage_id: "advanced-adaptive",
        torque_tolerance_apm: 1e-4,
      },
      0,
    );
    expect(draft).toMatchObject({
      atol: "1e-8",
      rtol: "0.00001",
      toleranceMode: "advanced",
    });
    expect(studyStageDraftToSceneStage(draft)).toMatchObject({
      adaptive_timestep: {
        atol: 1e-8,
        rtol: 1e-5,
        tolerance_mode: "advanced",
      },
    });
  });

  it("migrates discriminator-less advanced payloads without changing custom controls", () => {
    const draft = createStudyStageDraft(
      {
        adaptive_timestep: {
          atol: 3e-8,
          rtol: 4e-5,
          dt_initial: 2e-15,
          dt_min: 1e-16,
          dt_max: 1e-13,
          safety: 0.75,
          growth_limit: 1.6,
          shrink_limit: 0.35,
          max_spin_rotation: 0.15,
          norm_tolerance: 2e-6,
        },
        algorithm: "llg_overdamped",
        integrator: "rk45",
        kind: "relax",
        max_steps: 50000,
        stage_id: "legacy-advanced",
        torque_tolerance_apm: 1e-4,
      },
      0,
    );

    expect(draft).toMatchObject({
      toleranceMode: "advanced",
      safety: "0.75",
      growthLimit: "1.6",
      shrinkLimit: "0.35",
      maxSpinRotation: "0.15",
      normTolerance: "0.000002",
    });
    expect(studyStageDraftToSceneStage(draft)).toMatchObject({
      adaptive_timestep: {
        tolerance_mode: "advanced",
        atol: 3e-8,
        rtol: 4e-5,
        safety: 0.75,
        growth_limit: 1.6,
        shrink_limit: 0.35,
        max_spin_rotation: 0.15,
        norm_tolerance: 2e-6,
      },
    });
  });

  it("rejects simultaneous fixed and adaptive timestep controls", () => {
    const draft = createStudyStageDraft(
      {
        adaptive_timestep: { atol: 1e-6, dt_initial: 2e-15 },
        algorithm: "llg_overdamped",
        fixed_timestep: 1e-13,
        kind: "relax",
        max_steps: 50000,
        stage_id: "conflict",
        torque_tolerance_apm: 1e-4,
      },
      0,
    );
    expect(validateStudyStageDraft(draft)).toContainEqual({
      message: "Fixed and adaptive timestep controls are mutually exclusive.",
      severity: "error",
    });
  });

  it("rejects an implicit LLG relaxation timestep policy", () => {
    const draft = {
      ...createDefaultStudyStageDraft("relax", 0),
      algorithm: "llg_overdamped",
      solver: "rk45",
      timestepMode: "auto" as const,
    };

    expect(validateStudyStageDraft(draft).map((issue) => issue.message)).toContain(
      "LLG relaxation requires an explicit fixed or adaptive timestep policy.",
    );
  });

  it("gates tangent-plane implicit to the development FEM CPU lane", () => {
    const draft = {
      ...createDefaultStudyStageDraft("relax", 0),
      algorithm: "tangent_plane_implicit",
    };
    expect(
      validateStudyStageDraft(draft, {
        backend: "fem",
        device: "gpu",
        mode: "strict",
      }),
    ).toContainEqual({
      message:
        "Tangent-plane implicit is development-only and requires FEM CPU in extended mode.",
      severity: "error",
    });
    expect(
      validateStudyStageDraft(draft, {
        backend: "fem",
        device: "cpu",
        mode: "extended",
      }),
    ).toEqual([]);
  });

  it("distinguishes unknown capabilities from an explicitly unavailable algorithm", () => {
    const draft = {
      ...createDefaultStudyStageDraft("relax", 0),
      dt: "1e-15",
      timestepMode: "fixed" as const,
    };
    expect(validateStudyStageDraft(draft)).toEqual([]);
    expect(
      validateStudyStageDraft(draft, {
        algorithmsAvailable: [],
        backend: "fdm",
        device: "cpu",
        mode: "strict",
      }),
    ).toContainEqual({
      message:
        "llg_overdamped is not advertised by the active session capabilities.",
      severity: "error",
    });
  });

  it("rejects unavailable K0 periodic-airbox prerequisites", () => {
    const draft = {
      ...createDefaultStudyStageDraft("eigenmodes", 0),
      bc: "periodic", deviceTarget: "gpu", dampingPolicy: "ignore",
      frequencyMax: "2e9", frequencyMin: "1e9", includeDemag: true,
      kVector: "0,0,0", magnetostaticBc: "periodic_airbox_k0", target: "frequency_window",
    };
    const messages = validateStudyStageDraft(draft, {
      acceptedEquilibriumReady: false, backend: "fem", device: "gpu", mode: "strict",
      periodicCertificateReady: false, sharedDomainMeshReady: false, strictGpuReady: false,
    }).map((issue) => issue.message);
    expect(messages).toEqual(expect.arrayContaining([
      "periodic_airbox_k0 requires a shared-domain mesh.",
      "periodic_airbox_k0 requires a periodic certificate.",
      "periodic_airbox_k0 requires an accepted equilibrium.",
      "Strict GPU K0 modal demag prerequisites are unavailable.",
    ]));
  });

  it("uses the requested global GPU intent for K0 strict readiness", () => {
    const draft = {
      ...createDefaultStudyStageDraft("eigenmodes", 0),
      bc: "periodic",
      dampingPolicy: "ignore",
      frequencyMax: "2e9",
      frequencyMin: "1e9",
      includeDemag: true,
      kVector: "0,0,0",
      magnetostaticBc: "periodic_airbox_k0",
      target: "frequency_window",
    };

    expect(
      validateStudyStageDraft(draft, {
        acceptedEquilibriumReady: true,
        backend: "fem",
        device: "gpu",
        mode: "strict",
        periodicCertificateReady: true,
        sharedDomainMeshReady: true,
        strictGpuReady: false,
      }),
    ).toContainEqual({
      message: "Strict GPU K0 modal demag prerequisites are unavailable.",
      severity: "error",
    });
  });

  it("serializes the canonical K0 periodic-airbox demag intent for eigenmodes", () => {
    const stage = studyStageDraftToSceneStage({
      ...createDefaultStudyStageDraft("eigenmodes", 0),
      bc: "periodic",
      dampingPolicy: "ignore",
      includeDemag: true,
      kVector: "0,0,0",
      magnetostaticBc: "periodic_airbox_k0",
      stageId: "k0-modal",
    });

    expect(stage).toMatchObject({
      eigen_magnetostatic_bc: "periodic_airbox_k0",
      include_demag: true,
      magnetostatic_bc: "periodic_airbox_k0",
    });
  });

  it("accepts canonical periodic spin-wave BC JSON objects and strings for periodic_airbox_k0", () => {
    expect(
      isPeriodicSpinWaveBc('{"kind":"periodic","pair_ids":["x_faces","y_faces"]}'),
    ).toBe(true);
    expect(
      isPeriodicSpinWaveBc({ kind: "periodic", pair_ids: ["x_faces", "y_faces"] }),
    ).toBe(true);
    expect(isPeriodicSpinWaveBc("periodic")).toBe(true);
    expect(isPeriodicSpinWaveBc("periodic_1d")).toBe(true);
    expect(isPeriodicSpinWaveBc("periodic_2d")).toBe(true);
    expect(isPeriodicSpinWaveBc("free")).toBe(false);
    expect(isPeriodicSpinWaveBc("floquet")).toBe(false);
    expect(isPeriodicSpinWaveBc('{"kind":"free"}')).toBe(false);

    const canonicalStageDraft = createStudyStageDraft(
      {
        kind: "eigenmodes",
        stage_id: "eigen_2",
        calculation_mode: "fmr_modal",
        equilibrium_source: "relax",
        include_demag: true,
        damping_policy: "ignore",
        magnetostatic_bc: "periodic_airbox_k0",
        k_vector: [0, 0, 0],
        bc: { kind: "periodic", pair_ids: ["x_faces", "y_faces"] },
        count: 28,
      },
      1,
    );

    expect(validateStudyStageDraft(canonicalStageDraft)).toEqual([]);

    const hydrated = buildHydratedEigenmodesBaseline({
      requestedDevice: "gpu",
      requestedPrecision: "double",
      selectedStageDraft: canonicalStageDraft,
      selectedStageIndex: 1,
      selection: {
        kind: "study.stage.eigenmodes",
        ref: { type: "study-stage", stageId: "eigen_2", stageIndex: 1 },
      },
      stageDrafts: [createDefaultStudyStageDraft("relax", 0), canonicalStageDraft],
    });
    expect(hydrated.lateralBc).toBe("custom");
    expect(hydrated.customBcText).toBe(
      '{"kind":"periodic","pair_ids":["x_faces","y_faces"]}',
    );
    expect(
      buildEigenmodesStageNotices({
        d: hydrated,
        lastAuthoringError: null,
      }),
    ).toEqual([]);

    // periodic_2d and periodic_1d also pass periodic_airbox_k0 validation cleanly
    for (const bc of ["periodic", "periodic_1d", "periodic_2d"]) {
      const issues = validateStudyStageDraft({
        ...canonicalStageDraft,
        bc,
      });
      expect(issues).toEqual([]);
    }

    // Non-periodic spin-wave BCs still report the error
    for (const bc of ["free", "pinned", "floquet", '{"kind":"free"}']) {
      const messages = validateStudyStageDraft({
        ...canonicalStageDraft,
        bc,
      }).map((i) => i.message);
      expect(messages).toContain("periodic_airbox_k0 requires periodic spin-wave BC.");
    }
  });

  it("requires both static and advertised capability for TPI", () => {
    expect(
      relaxationAlgorithmAvailability("tangent_plane_implicit", {
        algorithmsAvailable: ["llg_overdamped"],
        backend: "fem",
        device: "cpu",
        mode: "extended",
      }),
    ).toEqual({
      reason:
        "tangent_plane_implicit is not advertised by the active session capabilities.",
      supported: false,
    });
  });

  it("rejects FEM projected-gradient BB when demag is enabled", () => {
    const execution = {
      algorithmsAvailable: [
        "llg_overdamped",
        "projected_gradient_bb",
        "nonlinear_cg",
      ],
      backend: "fem",
      demagEnabled: true,
      device: "gpu",
      mode: "strict",
    };
    expect(
      relaxationAlgorithmAvailability("projected_gradient_bb", {
        ...execution,
      }),
    ).toEqual({ reason: null, supported: true });
  });
  it("creates an editable relax draft from a canonical scene stage", () => {
    expect(
      createStudyStageDraft(
        {
          algorithm: "llg_overdamped",
          dt: "auto",
          dt_min: 1e-18,
          energy_tolerance: 1e-10,
          field_refresh: { every_n: 10 },
          kind: "relax",
          max_error: 1e-4,
          max_physical_time_s: 5e-9,
          max_pseudotime_s: 2e-9,
          max_steps: 1000,
          relax_alpha: 0.7,
          solver: "rk45",
          stage_id: "relax-1",
          torque_tolerance: 1e-6,
        },
        0,
      ),
    ).toMatchObject({
      algorithm: "llg_overdamped",
      dt: "auto",
      dtMin: "1e-18",
      energyTolerance: "1e-10",
      fieldEvery: "10",
      kind: "relax",
      maxError: "0.0001",
      maxRelaxationTime: "5e-9",
      maxSteps: "1000",
      relaxAlpha: "0.7",
      solver: "rk45",
      stageId: "relax-1",
      torqueTolerance: "0.000001",
    });
  });

  it("creates an editable run draft from a canonical scene stage", () => {
    expect(
      createStudyStageDraft(
        {
          kind: "run",
          stage_id: "run-1",
          until_seconds: 3e-9,
        },
        1,
      ),
    ).toMatchObject({
      kind: "run",
      stageId: "run-1",
      untilSeconds: "3e-9",
    });
  });

  it("creates editable spectral and save-state drafts", () => {
    expect(
      createStudyStageDraft(
        {
          bc: { kind: "periodic", axes: ["x"] },
          count: 12,
          damping_policy: "linearized",
          equilibrium_artifact: "artifact://relaxed",
          equilibrium_source: "provided",
          include_demag: false,
          k_sampling: { path: "gamma-x", points: 5 },
          k_vector: [0, 1, -1],
          kind: "eigenmodes",
          normalization: "max_component",
          stage_id: "modes-1",
          target: "nearest",
          target_frequency: 2e9,
        },
        2,
      ),
    ).toMatchObject({
      bc: '{"kind":"periodic","axes":["x"]}',
      count: "12",
      dampingPolicy: "include",
      equilibriumArtifact: "artifact://relaxed",
      equilibriumSource: "provided",
      includeDemag: false,
      kSampling: '{"path":"gamma-x","points":5}',
      kVector: "0, 1, -1",
      kind: "eigenmodes",
      normalization: "unit_max_amplitude",
      stageId: "modes-1",
      target: "nearest",
      targetFrequency: "2000000000",
    });

    expect(
      createStudyStageDraft(
        {
          entrypoint_kind: "pipeline_frequency_response",
          frequency_magnetostatic_bc: "periodic_airbox_k0",
          frequency_excitation_field_au_per_m: [0, -2, 3],
          frequency_excitation_phase_rad: 0.375,
          frequency_observable: "mx",
          frequency_spin_wave_bc: { kind: "periodic", axes: ["x", "y"] },
          frequency_values_hz: [1e9, 2e9],
          kind: "frequency_response",
          stage_id: "freq-1",
        },
        3,
      ),
    ).toMatchObject({
      bc: '{"kind":"periodic","axes":["x","y"]}',
      excitationField: "0, -2, 3",
      excitationPhaseRad: "0.375",
      frequenciesHz: "1000000000, 2000000000",
      kind: "frequency_response",
      magnetostaticBc: "periodic_airbox_k0",
      observable: "mx",
      stageId: "freq-1",
    });

    expect(
      createStudyStageDraft(
        {
          device: "cpu",
          entrypoint_kind: "flat_change_device",
          kind: "change_device",
          stage_id: "device-cpu",
        },
        4,
      ),
    ).toMatchObject({
      deviceTarget: "cpu",
      kind: "change_device",
      stageId: "device-cpu",
    });

    expect(
      createStudyStageDraft(
        {
          artifact_name: "checkpoint",
          dataset: "m",
          format: "fmstate",
          kind: "save_state",
          stage_id: "save-1",
        },
        3,
      ),
    ).toMatchObject({
      artifactName: "checkpoint",
      dataset: "m",
      format: "fmstate",
      kind: "save_state",
      stageId: "save-1",
    });
  });

  it("creates and serializes hysteresis drafts", () => {
    expect(
      createStudyStageDraft(
        {
          field_steps: 17,
          kind: "hysteresis",
          stage_id: "h-loop",
          start_field: [0, 0, -0.1],
          stop_field: [0, 0, 0.1],
          torque_tolerance: 1e-6,
        },
        4,
      ),
    ).toMatchObject({
      fieldMaxMt: "100",
      fieldMinMt: "-100",
      fieldStepMt: "12.5",
      fieldSteps: "17",
      kind: "hysteresis",
      stageId: "h-loop",
      startField: "0, 0, -0.1",
      stopField: "0, 0, 0.1",
      torqueTolerance: "0.000001",
    });

    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        fieldMaxMt: "200",
        fieldMinMt: "-200",
        fieldStepMt: "20",
        stageId: "h-loop",
        torqueTolerance: "5e-7",
      }),
    ).toEqual({
      branch_mode: "major_loop",
      entrypoint_kind: "flat_hysteresis",
      field_max_mT: 200,
      field_min_mT: -200,
      field_step_mT: 20,
      hysteresis_torque_tolerance: 5e-7,
      initial_protocol: "positive_saturation",
      kind: "hysteresis",
      measurement_axis: "field_axis",
      orientation: {
        kind: "preset",
        preset_name: "oop_positive",
      },
      settle_pipeline: {
        kind: "sequence",
        steps: [
          {
            alpha: 1,
            kind: "relax",
            max_steps: 10000,
            method: "llg_overdamped",
            on_non_convergence: "continue_with_warning",
            torque_tolerance: expect.any(Number),
          },
        ],
      },
      stage_id: "h-loop",
      storage: {
        every_n: 5,
        key_event_threshold_dm: 0.02,
        key_events: true,
        magnetization: "selected",
        scalar_history: true,
      },
      torque_tolerance: 5e-7,
    });
  });

  it("keeps default hysteresis authoring aligned with the Study ribbon preset", () => {
    const stage = studyStageDraftToSceneStage(
      createDefaultStudyStageDraft("hysteresis", 0),
    );

    expect(stage).toMatchObject({
      branch_mode: "major_loop",
      entrypoint_kind: "flat_hysteresis",
      field_max_mT: 100,
      field_min_mT: -100,
      field_step_mT: 10,
      initial_protocol: "positive_saturation",
      kind: "hysteresis",
      measurement_axis: "field_axis",
      orientation: {
        kind: "preset",
        preset_name: "oop_positive",
      },
      settle_pipeline: {
        kind: "sequence",
        steps: [
          {
            kind: "relax",
            method: "llg_overdamped",
          },
        ],
      },
      stage_id: "hysteresis-1",
    });
  });

  it("accepts zero-valued sample orientation angles for OOP/IP hysteresis authoring", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        orientationMode: "sample",
        thetaDeg: "0",
        phiDeg: "0",
      }),
    ).toEqual([]);
  });

  it("validates hysteresis field orientation authoring", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        customDirection: "",
        orientationMode: "preset",
      }),
    ).toContainEqual({
      message: "Orientation preset is required.",
      severity: "error",
    });

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        customDirection: "diagonal",
        orientationMode: "preset",
      }),
    ).toContainEqual({
      message: "Orientation preset must be oop_positive, oop_negative, in_plane_x, in_plane_y.",
      severity: "error",
    });

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        orientationMode: "sample",
        phiDeg: "",
        thetaDeg: "",
      }),
    ).toEqual(
      expect.arrayContaining([
        { message: "Theta is required.", severity: "error" },
        { message: "Phi is required.", severity: "error" },
      ]),
    );

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        customDirection: "0, 0, 0",
        orientationMode: "global",
      }),
    ).toContainEqual({
      message: "Orientation vector must not be the zero vector.",
      severity: "error",
    });
  });

  it("validates custom hysteresis measurement axis authoring", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        measurementAxis: "custom",
      }).map((issue) => issue.message),
    ).toContain("Custom measurement axis vector is required.");

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        measurementAxis: "custom",
        measurementAxisCustomVector: "0, 0, 0",
      }).map((issue) => issue.message),
    ).toContain("Custom measurement axis vector must not be the zero vector.");

    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        measurementAxis: "custom",
        measurementAxisCustomVector: "1, 0, 0",
      }).measurement_axis,
    ).toEqual({
      kind: "custom",
      vector: [1, 0, 0],
    });

    expect(
      createStudyStageDraft(
        {
          field_max_mT: 100,
          field_min_mT: -100,
          field_step_mT: 10,
          kind: "hysteresis",
          measurement_axis: {
            kind: "custom",
            vector: [0, 1, 0],
          },
          stage_id: "hysteresis-custom-axis",
        },
        0,
      ),
    ).toMatchObject({
      measurementAxis: "custom",
      measurementAxisCustomVector: "0, 1, 0",
    });
  });

  it("validates hysteresis checkpoint initial state authoring", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        initialStatePolicy: "checkpoint",
      }).map((issue) => issue.message),
    ).toContain("Initial state ref is required for checkpoint starts.");

    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        initialStatePolicy: "checkpoint",
        initialStateRef: "hysteresis_snapshots/hysteresis_point_003/m.json",
      }),
    ).toMatchObject({
      initial_protocol: "checkpoint",
      initial_state_ref: "hysteresis_snapshots/hysteresis_point_003/m.json",
    });

    expect(
      createStudyStageDraft(
        {
          field_max_mT: 100,
          field_min_mT: -100,
          field_step_mT: 10,
          initial_protocol: "checkpoint",
          initial_state_ref: "hysteresis_snapshots/hysteresis_point_003/m.json",
          kind: "hysteresis",
          stage_id: "hysteresis-checkpoint",
        },
        0,
      ),
    ).toMatchObject({
      initialStatePolicy: "checkpoint",
      initialStateRef: "hysteresis_snapshots/hysteresis_point_003/m.json",
    });
  });

  it("serializes ordered configuration instructions and a simple Run into a study stages merge patch", () => {
    const relax = {
      ...createDefaultStudyStageDraft("relax", 0),
      dt: "auto",
      dtMin: "1e-18",
      energyTolerance: "1e-10",
      fieldEvery: "10",
      maxError: "1e-4",
      maxRelaxationTime: "5e-9",
      maxSteps: "1000",
      relaxAlpha: "0.7",
      solver: "rk45",
      stageId: "relax-1",
      torqueTolerance: "1e-6",
      timestepMode: "adaptive" as const,
    };
    const run = {
      ...createDefaultStudyStageDraft("run", 1),
      stageId: "run-2",
      untilSeconds: "3e-9",
    };
    const table = {
      ...createDefaultStudyStageDraft("table_autosave", 1),
      stageId: "table-on",
    };
    const autosave = {
      ...createDefaultStudyStageDraft("autosave", 2),
      stageId: "autosave-m",
    };
    const fft = {
      ...createDefaultStudyStageDraft("fft_response", 3),
      stageId: "fft-on",
    };

    expect(buildStudyStagesMergePatch([relax, table, autosave, fft, run])).toEqual({
      kind: "merge_patch",
      merge_patch: {
        study: {
          stages: [
            {
              algorithm: "llg_overdamped",
              adaptive_timestep: {
                atol: 1e-4,
                dt_min: 1e-18,
                rtol: 0,
                tolerance_mode: "max_error",
              },
              energy_tolerance_j: 1e-10,
              entrypoint_kind: "flat_relax",
              field_refresh: { every_n: 10 },
              integrator: "rk45",
              kind: "relax",
              max_relaxation_time_s: 5e-9,
              max_steps: "1000",
              relax_alpha: 0.7,
              stage_id: "relax-1",
              torque_tolerance_apm: 1e-6,
            },
            {
              enabled: true,
              entrypoint_kind: "flat_table_autosave",
              kind: "table_autosave",
              stage_id: "table-on",
              table_autosave: {
                kind: "table_autosave",
                quantities: ["t", "step", "mx", "my", "mz", "e_drive"],
                sample_period_s: 5e-13,
                table_id: "default",
              },
            },
            {
              enabled: true,
              entrypoint_kind: "flat_autosave",
              kind: "autosave",
              output: { every_seconds: 2e-12, kind: "field", name: "m" },
              quantity: "m",
              stage_id: "autosave-m",
            },
            {
              enabled: true,
              entrypoint_kind: "flat_fft_response",
              kind: "fft_response",
              request: {
                analysis: "gamma",
                detrend: "linear",
                response_component: "my",
                schema_version: "spin_wave_response.request.v1",
                susceptibility_floor_fraction: 1e-6,
                weighting: "Ms_times_lumped_volume",
                window: "hann",
              },
              stage_id: "fft-on",
            },
            {
              entrypoint_kind: "flat_run",
              kind: "run",
              stage_id: "run-2",
              until_seconds: "3e-9",
            },
          ],
        },
      },
    });
  });

  it.each(["1e-12", " 1e-12 ", "0.000000000001"])(
    "saves Run duration %s as canonical scene text and round-trips it",
    (untilSeconds) => {
      const run = {
        ...createDefaultStudyStageDraft("run", 0),
        untilSeconds,
      };
      const stage = studyStageDraftToSceneStage(run);

      expect(stage.until_seconds).toBe("1e-12");
      expect(buildStudyStagesMergePatch([run], 6)).toMatchObject({
        base_revision: 6,
        merge_patch: {
          study: { stages: [{ kind: "run", until_seconds: "1e-12" }] },
        },
      });
      expect(createStudyStageDraft(stage, 0).untilSeconds).toBe("1e-12");
    },
  );

  it.each(["", "0", "-1e-12", "Infinity", "NaN", "1e309"])(
    "rejects invalid Run duration %s before saving scene text",
    (untilSeconds) => {
      expect(() =>
        buildStudyStagesMergePatch([
          { ...createDefaultStudyStageDraft("run", 0), untilSeconds },
        ]),
      ).toThrow("until_seconds must be a positive finite number.");
    },
  );

  it("carries the scene revision when saving a newly authored Relax stage", () => {
    const relax = createDefaultStudyStageDraft("relax", 0);

    expect(buildStudyStagesMergePatch([relax], 17)).toMatchObject({
      kind: "merge_patch",
      base_revision: 17,
      merge_patch: { study: { stages: [{ kind: "relax" }] } },
    });
  });

  it("serializes fixed relax dt as canonical scene text", () => {
    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("relax", 0),
        dt: "5e-15",
        timestepMode: "fixed",
      }),
    ).toMatchObject({
      fixed_timestep: "5e-15",
    });
  });

  it.each(["0", "-1", "1.5", "Infinity", "NaN"])(
    "rejects invalid Relax max_steps %s before saving scene text",
    (maxSteps) => {
      expect(() =>
        buildStudyStagesMergePatch([
          { ...createDefaultStudyStageDraft("relax", 0), maxSteps },
        ]),
      ).toThrow("max_steps must be a positive integer.");
    },
  );

  it.each(["0", "-1e-15", "Infinity", "NaN", "1e309"])(
    "rejects invalid fixed Relax timestep %s before saving scene text",
    (dt) => {
      expect(() =>
        buildStudyStagesMergePatch([
          {
            ...createDefaultStudyStageDraft("relax", 0),
            dt,
            timestepMode: "fixed",
          },
        ]),
      ).toThrow("Fixed dt must be a positive finite number.");
    },
  );

  it("serializes spectral authoring options with Python DSL vocabulary", () => {
    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("eigenmodes", 0),
        calculationMode: "dispersion_modal",
        dampingPolicy: "include",
        equilibriumSource: "artifact",
        normalization: "unit_max_amplitude",
        stageId: "modes-1",
      }),
    ).toMatchObject({
      calculation_mode: "dispersion_modal",
      damping_policy: "include",
      eigen_calculation_mode: "dispersion_modal",
      eigen_damping_policy: "include",
      eigen_equilibrium_source: "artifact",
      eigen_normalization: "unit_max_amplitude",
      equilibrium_source: "artifact",
      normalization: "unit_max_amplitude",
    });
  });

  it("preserves imported Floquet eigenmode authoring through hydrated Inspector save", () => {
    const kPath =
      "Left:-60000000,0,0; Γ:0,0,0; Right:60000000,0,0 | samples=41";
    const spinWaveBc = {
      kind: "floquet",
      pair_ids: ["x_periodic"],
      phase_convention: "exp_minus_i_k_dot_delta_r",
    };
    const importedDraft = createStudyStageDraft(
      {
        eigen_k_path: kPath,
        eigen_magnetostatic_bc: "floquet_airbox",
        eigen_spin_wave_bc: "floquet",
        eigen_spin_wave_bc_config: spinWaveBc,
        kind: "eigenmodes",
        stage_id: "cofeb-floquet-eigenmodes",
      },
      0,
    );
    const baseline = buildHydratedEigenmodesBaseline({
      requestedDevice: "cpu",
      requestedPrecision: "double",
      selectedStageDraft: importedDraft,
      selectedStageIndex: 0,
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      stageDrafts: [importedDraft],
    });
    const sceneStage = studyStageDraftToSceneStage(
      toEigenmodesStudyStageDraft(baseline, importedDraft),
    );

    expect(sceneStage).toMatchObject({
      eigen_calculation_mode: "dispersion_modal",
      eigen_k_path: kPath,
      eigen_magnetostatic_bc: "floquet_airbox",
      eigen_spin_wave_bc: "floquet",
      eigen_spin_wave_bc_config: spinWaveBc,
    });
  });

  it.each(["fmr_modal", "free_modes"] as const)(
    "preserves explicit eigen calculation mode %s when a K-path is present",
    (calculationMode) => {
      const draft = createStudyStageDraft(
        {
          eigen_calculation_mode: calculationMode,
          eigen_k_path: "Left:-60000000,0,0; Right:60000000,0,0 | samples=41",
          kind: "eigenmodes",
        },
        0,
      );

      expect(draft.calculationMode).toBe(calculationMode);
    },
  );

  it("round-trips eigenmode k-path text for Python dispersion authoring", () => {
    const kPath = "G:0,0,0; X:1e7,0,0; G:0,0,0 | samples=2,2";
    const draft = createStudyStageDraft(
      {
        eigen_count: 3,
        eigen_frequency_max: 2.5e9,
        eigen_frequency_min: 1.5e9,
        eigen_k_path: kPath,
        eigen_operator: "full_2x2",
        eigen_target: "frequency_window",
        kind: "eigenmodes",
        stage_id: "dispersion-1",
      },
      0,
    );

    expect(draft).toMatchObject({
      count: "3",
      frequencyMax: "2500000000",
      frequencyMin: "1500000000",
      kPath,
      kind: "eigenmodes",
      target: "frequency_window",
    });
    expect(studyStageDraftToSceneStage(draft)).toMatchObject({
      eigen_count: 3,
      eigen_frequency_max: 2.5e9,
      eigen_frequency_min: 1.5e9,
      eigen_k_path: kPath,
      eigen_operator: "full_2x2",
      eigen_target: "frequency_window",
    });
  });

  it.each([
    ["samples=12,12", "samples=12,12"],
    ["samples=24; closed=false", "samples=12; closed=false"],
    ["closed=false", "closed=false; samples=12"],
  ])("preserves eigenmode K-path options when saving %s", (options, expected) => {
    const points = "Left:-60000000,0,0; Γ:0,0,0; Right:60000000,0,0";
    const draft = toEigenmodesStudyStageDraft({
      ...createFallbackEigenmodesBaseline("dispersion-1"),
      calculationMode: "dispersion_modal",
      kPathHighSymmetry: `${points} | ${options}`,
      kSamplesPerSegment: 12,
      magnetostaticBc: "floquet_airbox",
    });

    expect(studyStageDraftToSceneStage(draft)).toMatchObject({
      eigen_k_path: `${points} | ${expected}`,
      eigen_magnetostatic_bc: "floquet_airbox",
    });
  });

  it("serializes eigenmodes, frequency response, and save-state stages", () => {
    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("eigenmodes", 0),
        bc: '{"kind":"periodic","axes":["x"]}',
        count: "4",
        dampingPolicy: "include",
        equilibriumArtifact: "artifact://relaxed",
        equilibriumSource: "provided",
        includeDemag: false,
        kSampling: '{"points":5}',
        kVector: "0, 1, -1",
        normalization: "unit_max_amplitude",
        stageId: "modes-1",
        target: "nearest",
        targetFrequency: "2e9",
      }),
    ).toEqual({
      bc: { axes: ["x"], kind: "periodic" },
      calculation_mode: "fmr_modal",
      count: 4,
      damping_policy: "include",
      eigen_calculation_mode: "fmr_modal",
      eigen_count: 4,
      eigen_damping_policy: "include",
      eigen_equilibrium_artifact: "artifact://relaxed",
      eigen_equilibrium_source: "provided",
      eigen_include_demag: false,
      eigen_k_sampling: { points: 5 },
      eigen_k_vector: [0, 1, -1],
      eigen_magnetostatic_bc: "open",
      eigen_normalization: "unit_max_amplitude",
      eigen_operator: "linearized_llg",
      eigen_spin_wave_bc: "periodic",
      eigen_spin_wave_bc_config: { axes: ["x"], kind: "periodic" },
      eigen_target: "nearest",
      eigen_target_frequency: 2e9,
      equilibrium_artifact: "artifact://relaxed",
      equilibrium_source: "provided",
      entrypoint_kind: "flat_eigenmodes",
      include_demag: false,
      k_sampling: { points: 5 },
      k_vector: [0, 1, -1],
      magnetostatic_bc: "open",
      kind: "eigenmodes",
      normalization: "unit_max_amplitude",
      operator: "linearized_llg",
      stage_id: "modes-1",
      target: "nearest",
      target_frequency: 2e9,
    });

    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("frequency_response", 1),
        bc: '{"kind":"periodic","axes":["x","y"]}',
        excitationField: "0, -2, 3",
        excitationPhaseRad: "0.375",
        frequenciesHz: "1e9, 2e9",
        magnetostaticBc: "periodic_airbox_k0",
        observable: "mx",
        solverMethod: "gpu_operator_host_krylov",
        stageId: "freq-1",
      }),
    ).toMatchObject({
      bc: { axes: ["x", "y"], kind: "periodic" },
      entrypoint_kind: "flat_frequency_response",
      excitation_field_au_per_m: [0, -2, 3],
      excitation_phase_rad: 0.375,
      frequency_excitation_field_au_per_m: [0, -2, 3],
      frequency_excitation_phase_rad: 0.375,
      frequency_magnetostatic_bc: "periodic_airbox_k0",
      frequency_observable: "mx",
      frequency_solver_method: "gpu_operator_host_krylov",
      frequency_spin_wave_bc: { axes: ["x", "y"], kind: "periodic" },
      frequency_values_hz: [1e9, 2e9],
      frequencies_hz: [1e9, 2e9],
      kind: "frequency_response",
      magnetostatic_bc: "periodic_airbox_k0",
      observable: "mx",
      solver_method: "gpu_operator_host_krylov",
      stage_id: "freq-1",
    });

    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("save_state", 2),
        artifactName: "final-state",
        dataset: "m",
        format: "fmstate",
        stageId: "save-1",
      }),
    ).toEqual({
      artifact_name: "final-state",
      dataset: "m",
      entrypoint_kind: "flat_save_state",
      format: "fmstate",
      kind: "save_state",
      stage_id: "save-1",
    });

    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("change_device", 3),
        deviceTarget: "cpu",
        stageId: "device-cpu",
      }),
    ).toEqual({
      device: "cpu",
      entrypoint_kind: "flat_change_device",
      kind: "change_device",
      stage_id: "device-cpu",
    });
  });

  it("validates change-device stage requests", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("change_device", 0),
        deviceTarget: "cuda:0",
      }),
    ).toEqual([]);

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("change_device", 0),
        deviceTarget: "tpu",
      }).map((issue) => issue.message),
    ).toContain("Device must be cpu, gpu, cuda, cuda:<index>, or auto.");
  });

  it("validates spectral lists, vectors, and JSON object fields", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("frequency_response", 0),
        bc: "{bad",
        excitationField: "1, 2",
        frequenciesHz: "0 -1",
        kSampling: "[]",
      }).map((issue) => issue.message),
    ).toEqual([
      "Frequencies requires at least one positive finite number.",
      "Excitation field must contain three finite numbers.",
      "k sampling must be a JSON object.",
      "BC must be a boundary condition name or JSON object.",
    ]);
  });

  it("rejects spectral options outside the Python DSL vocabulary", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("eigenmodes", 0),
        calculationMode: "response_map",
        dampingPolicy: "linearized",
        equilibriumSource: "current_state",
        normalization: "max_component",
      }).map((issue) => issue.message),
    ).toEqual([
      "Calculation mode must be fmr_modal, free_modes, or dispersion_modal.",
      "Normalization must be unit_l2 or unit_max_amplitude.",
      "Damping policy must be ignore or include.",
      "Equilibrium source must be provided, relax, or artifact.",
    ]);
  });

  it("serializes frequency-response calculation mode intent", () => {
    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("frequency_response", 0),
        calculationMode: "response_map",
        frequenciesHz: "1e9",
        stageId: "response-1",
      }),
    ).toMatchObject({
      calculation_mode: "response_map",
      frequency_calculation_mode: "response_map",
      kind: "frequency_response",
    });
  });

  it("defaults frequency-response dampingPolicy to include and validates cross-BC rules", () => {
    const base = createDefaultStudyStageDraft("frequency_response", 0);
    expect(base.dampingPolicy).toBe("include");

    expect(
      validateStudyStageDraft({
        ...base,
        bc: "free",
        kVector: "5e6, 0, 0",
      }).map((i) => i.message),
    ).toContain("Non-zero k vector requires Floquet spin-wave BC.");

    expect(
      validateStudyStageDraft({
        ...base,
        bc: "periodic",
        includeDemag: true,
        magnetostaticBc: "floquet_airbox",
      }).map((i) => i.message),
    ).toContain("floquet_airbox requires Floquet spin-wave BC.");
  });

  it("validates required positive stage fields", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("relax", 0),
        maxSteps: "0",
        stageId: "",
        dt: "1e-15",
        timestepMode: "fixed",
        torqueTolerance: "-1",
      }).map((issue) => issue.message),
    ).toEqual([
      "Stage ID is required.",
      "Torque tolerance must be a positive finite number.",
      "Max steps must be a positive integer.",
    ]);

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("run", 0),
        untilSeconds: "",
      }).map((issue) => issue.message),
    ).toEqual(["Until seconds is required."]);

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        fieldMaxMt: "nan",
        fieldMinMt: "",
        fieldStepMt: "0",
        torqueTolerance: "-1",
      }).map((issue) => issue.message),
    ).toEqual([
      "Torque tolerance must be a positive finite number.",
      "Minimum field is required.",
      "Maximum field must be a finite number.",
      "Field step must be a positive finite number.",
    ]);
  });

  it("rejects malformed hysteresis JSON authoring fields", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        denseWindows: "{}",
        fieldSegments: "{}",
        minorLoops: "{}",
        settleBranches: "{}",
        settleSteps: "{}",
        storagePolicy: "[]",
      }).map((issue) => issue.message),
    ).toEqual([
      "Settle steps must be a valid JSON array.",
      "Settle branches must be a valid JSON array.",
      "Field segments must be a valid JSON array.",
      "Dense windows must be a valid JSON array.",
      "Minor loops must be a valid JSON array.",
      "Storage policy must be a valid JSON object.",
    ]);
  });

  it("validates simple hysteresis field range and point count", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        fieldMaxMt: "100",
        fieldMinMt: "100",
      }).map((issue) => issue.message),
    ).toContain("Minimum field and maximum field must differ.");

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        fieldMaxMt: "-100",
        fieldMinMt: "100",
      }).map((issue) => issue.message),
    ).toContain("Maximum field must be greater than minimum field.");

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        fieldMaxMt: "100",
        fieldMinMt: "-100",
        fieldStepMt: "0.01",
      }).map((issue) => issue.message),
    ).toContain(
      "Simple field schedule has 40001 points; reduce the range, increase the step, or use explicit piecewise segments.",
    );
  });

  it("validates hysteresis saturation probe thresholds", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        saturationMode: "auto",
        saturationThresholds: "1e-3",
      }).map((issue) => issue.message),
    ).toContain(
      "Saturation thresholds must contain susceptibility and transverse thresholds.",
    );

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        saturationMode: "auto",
        saturationThresholds: "bad, 1e-2",
      }).map((issue) => issue.message),
    ).toContain(
      "Saturation thresholds must contain susceptibility and transverse thresholds.",
    );

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        saturationMode: "auto",
        saturationThresholds: "-1e-3, 0",
      }).map((issue) => issue.message),
    ).toEqual([
      "Saturation susceptibility threshold must be a positive finite number.",
      "Saturation transverse threshold must be a positive finite number.",
    ]);

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        saturationMode: "auto",
        saturationThresholds: "1e-3, 1e-2",
      }).map((issue) => issue.message),
    ).not.toContain(
      "Saturation thresholds must contain susceptibility and transverse thresholds.",
    );
  });

  it("requires acknowledgement for every-step hysteresis magnetization storage", () => {
    const draft = {
      ...createDefaultStudyStageDraft("hysteresis", 0),
      storagePolicy: JSON.stringify({
        magnetization: "every_step",
        scalar_history: true,
      }),
    };

    expect(
      validateStudyStageDraft(draft).map((issue) => issue.message),
    ).toContain(
      "Every-step magnetization storage requires storage estimate acknowledgement.",
    );

    const acknowledged = {
      ...draft,
      storageEstimateAcknowledged: true,
    };
    expect(
      validateStudyStageDraft(acknowledged).map((issue) => issue.message),
    ).not.toContain(
      "Every-step magnetization storage requires storage estimate acknowledgement.",
    );
    expect(studyStageDraftToSceneStage(acknowledged)).toMatchObject({
      storage: {
        magnetization: "every_step",
        scalar_history: true,
      },
    });
    expect(studyStageDraftToSceneStage(acknowledged).storage).not.toHaveProperty(
      "storage_estimate_acknowledged",
    );
  });

  it("validates hysteresis storage policy semantics", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        storagePolicy: JSON.stringify({
          every_n: 0,
          key_event_threshold_dm: -0.1,
          magnetization: "selected",
        }),
      }).map((issue) => issue.message),
    ).toEqual([
      "Storage policy every_n must be positive when magnetization is selected or every_n.",
      "Storage policy key_event_threshold_dm must be a positive finite number.",
    ]);

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        storagePolicy: JSON.stringify({
          every_n: -1,
          magnetization: "unknown",
        }),
      }).map((issue) => issue.message),
    ).toEqual([
      "Storage policy magnetization must be none, selected, every_n, every_step, or key_events.",
      "Storage policy every_n must be a non-negative integer.",
    ]);

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        storagePolicy: JSON.stringify({
          key_event_threshold_dm: 0.02,
          magnetization: "none",
        }),
      }).map((issue) => issue.message),
    ).not.toContain(
      "Storage policy every_n must be positive when magnetization is selected or every_n.",
    );
  });

  it("validates hysteresis settle pipeline step semantics", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        settleSteps: "[]",
      }).map((issue) => issue.message),
    ).toContain("Settle pipeline requires at least one step.");

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        settleSteps: JSON.stringify([
          {
            alpha: 0,
            dt_min: 2e-12,
            kind: "relax",
            max_steps: 0,
            method: "unknown_method",
            on_non_convergence: "retry_with_smaller_dt",
            timestep_s: 1e-12,
            torque_tolerance: -1,
          },
        ]),
      }).map((issue) => issue.message),
    ).toEqual([
      "Settle step 1 method is not supported for relax.",
      "Settle step 1 max_steps must be a positive integer.",
      "Settle step 1 alpha must be a positive finite number.",
      "Settle step 1 torque_tolerance must be a positive finite number.",
      "Settle step 1 retry with smaller timestep requires a Retry scale.",
      "Settle step 1 Minimum timestep must be smaller than or equal to Timestep.",
    ]);

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        settleSteps: JSON.stringify([
          {
            energy_tolerance: 1e-20,
            kind: "minimize",
            max_steps: 100,
            method: "projected_gradient_bb",
            on_non_convergence: "run_next_algorithm",
            torque_tolerance: 1e-5,
          },
        ]),
      }).map((issue) => issue.message),
    ).toContain("Settle step 1 run_next_algorithm requires a following step.");
  });

  it("serializes UI-authored hysteresis relax-minimize settle algorithms", () => {
    const stage = studyStageDraftToSceneStage({
      ...createDefaultStudyStageDraft("hysteresis", 0),
      settleSteps: JSON.stringify([
        {
          alpha: 0.8,
          kind: "relax",
          max_steps: 50,
          method: "llg_overdamped",
          on_non_convergence: "continue_with_warning",
          torque_tolerance: 1e-6,
        },
        {
          energy_tolerance: 1e-20,
          kind: "minimize",
          max_steps: 200,
          method: "projected_gradient_bb",
          on_non_convergence: "fail_stage",
          torque_tolerance: 1e-5,
        },
      ]),
    });

    expect(stage.settle_pipeline).toEqual({
      kind: "sequence",
      steps: [
        {
          alpha: 0.8,
          kind: "relax",
          max_steps: 50,
          method: "llg_overdamped",
          on_non_convergence: "continue_with_warning",
          torque_tolerance: 1e-6,
        },
        {
          energy_tolerance: 1e-20,
          kind: "minimize",
          max_steps: 200,
          method: "projected_gradient_bb",
          on_non_convergence: "fail_stage",
          torque_tolerance: 1e-5,
        },
      ],
    });
  });

  it("serializes UI-authored hysteresis dynamics retry and applies_to settings", () => {
    const settleSteps = [
      {
        applies_to: "major",
        damping: 0.5,
        kind: "dynamics_settle",
        max_steps: 25,
        method: "heun_dynamics_settle",
        on_non_convergence: "retry_with_smaller_dt",
        retry_max_attempts: 3,
        retry_timestep_scale: 0.5,
        step_id: "field-dynamics",
        stop_criteria: {
          max_torque_T: 1e-4,
        },
        timestep_s: 1e-12,
      },
    ];
    const stage = studyStageDraftToSceneStage({
      ...createDefaultStudyStageDraft("hysteresis", 0),
      protocolKind: "major_loop",
      settleSteps: JSON.stringify(settleSteps),
    });

    expect(stage.settle_pipeline).toEqual({
      kind: "sequence",
      steps: settleSteps,
    });
    expect(validateStudyStageDraft({
      ...createDefaultStudyStageDraft("hysteresis", 0),
      protocolKind: "major_loop",
      settleSteps: JSON.stringify(settleSteps),
    })).toEqual([]);
  });

  it("validates hysteresis settle pipeline fallback topology", () => {
    const missingFallback = validateStudyStageDraft({
      ...createDefaultStudyStageDraft("hysteresis", 0),
      settlePipelineMode: "tree",
      settleBranches: "[]",
      settleSteps: JSON.stringify([
        {
          energy_tolerance: 1e-20,
          kind: "minimize",
          max_steps: 100,
          method: "projected_gradient_bb",
          on_non_convergence: "run_next_algorithm",
          torque_tolerance: 1e-5,
        },
      ]),
    }).map((issue) => issue.message);
    expect(missingFallback).toContain(
      "Settle tree run_next_algorithm requires a non_converged fallback branch.",
    );

    const withFallback = validateStudyStageDraft({
      ...createDefaultStudyStageDraft("hysteresis", 0),
      settlePipelineMode: "tree",
      settleBranches: JSON.stringify([
        {
          run: {
            alpha: 1,
            kind: "relax",
            max_steps: 100,
            method: "llg_overdamped",
            on_non_convergence: "continue_with_warning",
            torque_tolerance: 1e-5,
          },
          when: "non_converged",
        },
      ]),
      settleSteps: JSON.stringify([
        {
          energy_tolerance: 1e-20,
          kind: "minimize",
          max_steps: 100,
          method: "projected_gradient_bb",
          on_non_convergence: "run_next_algorithm",
          torque_tolerance: 1e-5,
        },
      ]),
    }).map((issue) => issue.message);
    expect(withFallback).not.toContain(
      "Settle tree run_next_algorithm requires a non_converged fallback branch.",
    );
  });

  it("validates hysteresis settle pipeline applies_to roles and branch selectors", () => {
    const messages = validateStudyStageDraft({
      ...createDefaultStudyStageDraft("hysteresis", 0),
      settleSteps: JSON.stringify([
        {
          alpha: 1,
          applies_to: ["minor", "recoil", "branch_id"],
          kind: "relax",
          max_steps: 100,
          method: "llg_overdamped",
          on_non_convergence: "continue_with_warning",
          torque_tolerance: 1e-5,
        },
        {
          alpha: 1,
          applies_to: {
            branch_id: "missing_branch",
            kind: "branch_id",
          },
          kind: "relax",
          max_steps: 100,
          method: "llg_overdamped",
          on_non_convergence: "continue_with_warning",
          torque_tolerance: 1e-5,
        },
        {
          alpha: 1,
          applies_to: {
            kind: "point_selector",
          },
          kind: "relax",
          max_steps: 100,
          method: "llg_overdamped",
          on_non_convergence: "continue_with_warning",
          torque_tolerance: 1e-5,
        },
      ]),
    }).map((issue) => issue.message);

    expect(messages).toContain(
      "Settle step 1 applies_to role 'minor' does not exist for this hysteresis protocol.",
    );
    expect(messages).toContain(
      "Settle step 1 applies_to role 'recoil' does not exist for this hysteresis protocol.",
    );
    expect(messages).toContain(
      "Settle step 1 applies_to 'branch_id' requires a selector object.",
    );
    expect(messages).toContain(
      "Settle step 2 applies_to branch_id 'missing_branch' does not exist for this hysteresis protocol.",
    );
    expect(messages).toContain(
      "Settle step 3 applies_to point_selector requires selector object.",
    );
  });

  it("accepts hysteresis settle pipeline applies_to selectors for existing roles", () => {
    const messages = validateStudyStageDraft({
      ...createDefaultStudyStageDraft("hysteresis", 0),
      minorLoops: JSON.stringify([
        {
          returnMt: -25,
          reversalMt: 25,
        },
      ]),
      protocolKind: "major_with_minor_loops",
      settleSteps: JSON.stringify([
        {
          alpha: 1,
          applies_to: ["major", "minor", "key_events"],
          kind: "relax",
          max_steps: 100,
          method: "llg_overdamped",
          on_non_convergence: "continue_with_warning",
          torque_tolerance: 1e-5,
        },
        {
          alpha: 1,
          applies_to: {
            branch_id: "descending",
            kind: "branch_id",
          },
          kind: "relax",
          max_steps: 100,
          method: "llg_overdamped",
          on_non_convergence: "continue_with_warning",
          torque_tolerance: 1e-5,
        },
      ]),
    }).map((issue) => issue.message);

    expect(messages).not.toContain(
      "Settle step 1 applies_to role 'minor' does not exist for this hysteresis protocol.",
    );
    expect(messages).not.toContain(
      "Settle step 2 applies_to branch_id 'descending' does not exist for this hysteresis protocol.",
    );
  });

  it("accepts direct minimizer methods in hysteresis settle pipeline authoring", () => {
    const draft = {
      ...createDefaultStudyStageDraft("hysteresis", 0),
      settleSteps: JSON.stringify([
        {
          energy_tolerance: 1e-20,
          kind: "minimize",
          max_steps: 100,
          method: "nonlinear_cg",
          on_non_convergence: "run_next_algorithm",
          torque_tolerance: 1e-5,
        },
        {
          energy_tolerance: 1e-20,
          kind: "minimize",
          max_steps: 100,
          method: "tangent_plane_implicit",
          on_non_convergence: "continue_with_warning",
          torque_tolerance: 1e-5,
        },
      ]),
    };

    const messages = validateStudyStageDraft(draft).map((issue) => issue.message);

    expect(messages).not.toContain("Settle step 1 method is not supported for minimize.");
    expect(messages).not.toContain("Settle step 2 method is not supported for minimize.");
    expect(studyStageDraftToSceneStage(draft)).toMatchObject({
      settle_pipeline: {
        steps: [
          {
            kind: "minimize",
            method: "nonlinear_cg",
          },
          {
            kind: "minimize",
            method: "tangent_plane_implicit",
          },
        ],
      },
    });
  });

  it("preserves additional tree default steps as always branches", () => {
    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        settleBranches: JSON.stringify([
          {
            run: {
              alpha: 1,
              kind: "relax",
              max_steps: 300,
              method: "llg_overdamped",
              on_non_convergence: "continue_with_warning",
              torque_tolerance: 1e-6,
            },
            when: "non_converged",
          },
        ]),
        settlePipelineMode: "tree",
        settleSteps: JSON.stringify([
          {
            energy_tolerance: 1e-20,
            kind: "minimize",
            max_steps: 100,
            method: "projected_gradient_bb",
            on_non_convergence: "run_next_algorithm",
            torque_tolerance: 1e-5,
          },
          {
            alpha: 1,
            kind: "relax",
            max_steps: 200,
            method: "llg_overdamped",
            on_non_convergence: "continue_with_warning",
            torque_tolerance: 1e-6,
          },
        ]),
      }),
    ).toMatchObject({
      settle_pipeline: {
        branches: [
          {
            run: {
              kind: "relax",
              max_steps: 200,
              method: "llg_overdamped",
            },
            when: "always",
          },
          {
            run: {
              kind: "relax",
              max_steps: 300,
              method: "llg_overdamped",
            },
            when: "non_converged",
          },
        ],
        default: {
          kind: "minimize",
          method: "projected_gradient_bb",
        },
        kind: "tree",
      },
    });
  });

  it("validates hysteresis piecewise field segment shape", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        fieldScheduleMode: "piecewise",
        fieldSegments: JSON.stringify([
          {
            label: "bad segment",
            startField: 25,
            stopField: 25,
            step: 0,
          },
        ]),
      }).map((issue) => issue.message),
    ).toEqual([
      "Field segment 1 requires a Segment ID.",
      "Field segment 1 requires an Endpoint policy.",
      "Field segment 1 step must be a positive finite number.",
      "Field segment 1 Start field and Stop field must differ.",
    ]);
  });

  it("warns about hysteresis piecewise field schedule gaps and ambiguous shared boundaries", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        fieldScheduleMode: "piecewise",
        fieldSegments: JSON.stringify([
          {
            endpointPolicy: "include_stop",
            segmentId: "coarse_start",
            startField: 100,
            step: 50,
            stopField: 20,
          },
          {
            endpointPolicy: "include_stop",
            segmentId: "dense_after_remanence",
            startField: 20,
            step: 5,
            stopField: -5,
          },
          {
            endpointPolicy: "skip_start",
            segmentId: "negative_branch",
            startField: -10,
            step: 25,
            stopField: -100,
          },
        ]),
      }).map((issue) => issue.message),
    ).toEqual([
      "Field segment 2 shares a boundary with segment 1; choose skip_start or include_both explicitly.",
      "Field segment 3 starts at -10 mT, leaving a discontinuity after segment 2 stops at -5 mT.",
    ]);
  });

  it("validates overlapping hysteresis dense windows require distinct priorities", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        denseWindows: JSON.stringify([
          {
            centerMt: 0,
            halfWidthMt: 25,
            reason: "remanence",
            stepMt: 1,
          },
          {
            centerMt: 10,
            halfWidthMt: 25,
            priority: 1,
            reason: "coercive",
            stepMt: 1,
          },
        ]),
      }).map((issue) => issue.message),
    ).toEqual([
      "Dense window 2 overlaps dense window 1; overlapping windows require explicit priority.",
    ]);

    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        denseWindows: JSON.stringify([
          {
            centerMt: 0,
            halfWidthMt: 25,
            priority: 1,
            reason: "remanence",
            stepMt: 1,
          },
          {
            centerMt: 10,
            halfWidthMt: 25,
            priority: 1,
            reason: "coercive",
            stepMt: 1,
          },
        ]),
      }).map((issue) => issue.message),
    ).toEqual([
      "Dense window 2 overlaps dense window 1; overlapping windows require distinct priority values.",
    ]);
  });

  it("validates hysteresis minor loops against major-loop branch range", () => {
    expect(
      validateStudyStageDraft({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        fieldMaxMt: "100",
        fieldMinMt: "-100",
        minorLoops: JSON.stringify([
          {
            returnMt: 25,
            reversalMt: 25,
          },
          {
            returnMt: -125,
            reversalMt: 125,
          },
        ]),
        protocolKind: "major_loop",
      }).map((issue) => issue.message),
    ).toEqual([
      "Minor loop 1 reversal_mT and return_mT must differ.",
      "Minor loops require branch mode major_with_minor_loops.",
      "Minor loop 2 reversal_mT must be within the field range.",
      "Minor loop 2 return_mT must be within the field range.",
    ]);
  });

  it("accepts a hysteresis minor loop inside a major-with-minor-loops branch", () => {
    const messages = validateStudyStageDraft({
      ...createDefaultStudyStageDraft("hysteresis", 0),
      fieldMaxMt: "100",
      fieldMinMt: "-100",
      minorLoops: JSON.stringify([
        {
          returnMt: -50,
          reversalMt: 50,
        },
      ]),
      protocolKind: "major_with_minor_loops",
    }).map((issue) => issue.message);

    expect(messages).not.toContain(
      "Minor loops require branch mode major_with_minor_loops.",
    );
    expect(messages).not.toContain(
      "Minor loop 1 reversal_mT must be within the field range.",
    );
    expect(messages).not.toContain(
      "Minor loop 1 return_mT must be within the field range.",
    );
  });

  it("serializes UI-authored hysteresis piecewise segments to canonical keys", () => {
    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        fieldScheduleMode: "piecewise",
        fieldSegments: JSON.stringify([
          {
            endpointPolicy: "include_stop",
            label: "coarse start",
            reason: "far_from_remanence",
            segmentId: "coarse_start",
            startField: 100,
            step: 20,
            stopField: -20,
          },
        ]),
      }),
    ).toMatchObject({
      field_schedule: {
        segments: [
          {
            endpoint_policy: "include_stop",
            label: "coarse start",
            reason: "far_from_remanence",
            segment_id: "coarse_start",
            start: 100,
            step: 20,
            stop: -20,
          },
        ],
      },
    });
  });

  it("serializes UI-authored hysteresis dense windows and minor loops to canonical keys", () => {
    expect(
      studyStageDraftToSceneStage({
        ...createDefaultStudyStageDraft("hysteresis", 0),
        denseWindows: JSON.stringify([
          {
            centerMt: 0,
            halfWidthMt: 25,
            priority: 10,
            reason: "remanence",
            stepMt: 1,
          },
        ]),
        minorLoops: JSON.stringify([
          {
            returnMt: -25,
            reversalMt: 25,
          },
        ]),
        protocolKind: "major_with_minor_loops",
      }),
    ).toMatchObject({
      minor_loops: [
        {
          return_mT: -25,
          reversal_mT: 25,
        },
      ],
      schedule_refinements: [
        {
          center_mT: 0,
          half_width_mT: 25,
          priority: 10,
          reason: "remanence",
          step_mT: 1,
        },
      ],
    });
  });
});
