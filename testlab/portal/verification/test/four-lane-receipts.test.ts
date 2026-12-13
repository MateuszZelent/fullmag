import assert from "node:assert/strict";
import { describe, it } from "node:test";

import type {
  FdmGpuExecutionReceiptV2,
  FemGpuExecutionReceiptV1,
  ResolvedSolverSpec,
  SolverExecutionSpec,
  StageProvenanceRecord,
} from "@testlab/contracts";
import { evaluateThreePartVerdict } from "../dist/index.js";

function makeFemReceipt(
  overrides: Partial<FemGpuExecutionReceiptV1> = {},
): FemGpuExecutionReceiptV1 {
  return {
    requested: "strict_device",
    resolved: "device_resident",
    executed: "cuda_fem",
    execution_class: "device_resident",
    resolved_host_operator_mask: 0,
    executed_host_operator_mask: 0,
    resolved_unknown_operator_mask: 0,
    executed_unknown_operator_mask: 0,
    fallback_count: 0,
    hot_loop_compute_h2d_bytes: 0,
    hot_loop_compute_d2h_bytes: 0,
    accounting_valid: true,
    ...overrides,
  };
}

function makeFdmReceipt(
  overrides: Partial<FdmGpuExecutionReceiptV2> = {},
): FdmGpuExecutionReceiptV2 {
  return {
    precision_contract: "full_double.v1",
    requested: "gpu",
    resolved: "device_resident",
    executed: "cuda_fdm",
    fallback_count: 0,
    hot_loop_full_vector_d2h_bytes: 0,
    accounting_valid: true,
    ...overrides,
  };
}

function makeFemStage(
  stageIndex: number,
  overrides: Partial<StageProvenanceRecord> = {},
): StageProvenanceRecord {
  return {
    stage_index: stageIndex,
    stage_id: `stage_${stageIndex}`,
    study_kind: stageIndex === 1 ? "Relaxation" : "TimeEvolution",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    execution_mode: "strict",
    fem_demag: "poisson_robin",
    integrator: stageIndex === 1 ? null : "rk45",
    relaxation: stageIndex === 1 ? "projected_gradient_bb" : null,
    fallback_occurred: false,
    gpu_uuid: "GPU-11111111-1111-1111-1111-111111111111",
    fem_gpu_receipt: makeFemReceipt(),
    fdm_gpu_receipt: null,
    ...overrides,
  };
}

describe("FullMagValid v4 4-lane GPU execution receipts & multi-stage provenance", () => {
  const baseFemRequested: SolverExecutionSpec = {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    execution_mode: "strict",
    fem_demag: "poisson_robin",
    relaxation: "projected_gradient_bb",
    integrator: "rk45",
  };

  const baseFemResolved: ResolvedSolverSpec = {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    execution_mode: "strict",
    fem_demag: "poisson_robin",
    relaxation: "projected_gradient_bb",
    integrator: "rk45",
  };

  it("rejects multistage FEM GPU run when stage 1 fell back to hybrid_cpu_poisson even if stage 2 is device_resident", () => {
    const stage1Hybrid = makeFemStage(1, {
      fem_gpu_receipt: makeFemReceipt({
        execution_class: "hybrid_cpu_poisson",
        executed_host_operator_mask: 4,
        fallback_count: 1,
        hot_loop_compute_h2d_bytes: 8192,
        hot_loop_compute_d2h_bytes: 8192,
      }),
    });
    const stage2Resident = makeFemStage(2, {
      fem_gpu_receipt: makeFemReceipt({
        execution_class: "device_resident",
      }),
    });

    const verdict = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: baseFemRequested,
      resolvedSpec: baseFemResolved,
      fidelityChecks: [],
      stagesProvenance: [stage1Hybrid, stage2Resident],
    });

    assert.equal(verdict.fidelityStatus, "diverged");
    assert.equal(verdict.physicsVerdict, "blocked_by_fidelity");
    assert.equal(verdict.overallVerdict, "failed");
    assert.ok(verdict.reasons.includes("FEM_GPU_HYBRID_FALLBACK_FORBIDDEN"));
  });

  it("rejects hot-loop H2D/D2H transfers, host operator masks, fallback_count > 0, missing receipt, or invalid accounting on FEM GPU, and permits hybrid_cpu_poisson only when explicitly requested", () => {
    const violations: ReadonlyArray<Partial<StageProvenanceRecord>> = [
      { fem_gpu_receipt: null },
      { fem_gpu_receipt: makeFemReceipt({ accounting_valid: false }) },
      { fem_gpu_receipt: makeFemReceipt({ hot_loop_compute_h2d_bytes: 128 }) },
      { fem_gpu_receipt: makeFemReceipt({ hot_loop_compute_d2h_bytes: 128 }) },
      { fem_gpu_receipt: makeFemReceipt({ fallback_count: 1 }) },
      { fem_gpu_receipt: makeFemReceipt({ executed_host_operator_mask: 1 }) },
      { fem_gpu_receipt: makeFemReceipt({ resolved_host_operator_mask: 1 }) },
    ];

    for (const violation of violations) {
      const verdict = evaluateThreePartVerdict({
        baseExecutionStatus: "completed",
        basePhysicsVerdict: "passed",
        requestedSpec: baseFemRequested,
        resolvedSpec: baseFemResolved,
        fidelityChecks: [],
        stagesProvenance: [makeFemStage(1), makeFemStage(2, violation)],
      });
      assert.equal(verdict.fidelityStatus, "diverged");
      assert.equal(verdict.physicsVerdict, "blocked_by_fidelity");
      assert.equal(verdict.overallVerdict, "failed");
      assert.ok(verdict.reasons.includes("FEM_GPU_HYBRID_FALLBACK_FORBIDDEN"));
    }

    const explicitHybridSpec: SolverExecutionSpec = {
      ...baseFemRequested,
      execution_mode: "hybrid",
    };
    const allowed = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: explicitHybridSpec,
      resolvedSpec: {
        ...baseFemResolved,
        execution_mode: "hybrid",
      },
      fidelityChecks: [],
      stagesProvenance: [
        makeFemStage(1, {
          execution_mode: "hybrid_cpu_poisson",
          fem_gpu_receipt: makeFemReceipt({
            execution_class: "hybrid_cpu_poisson",
            executed_host_operator_mask: 4,
            fallback_count: 1,
            hot_loop_compute_h2d_bytes: 8192,
            hot_loop_compute_d2h_bytes: 8192,
          }),
        }),
        makeFemStage(2, {
          execution_mode: "strict",
        }),
      ],
    });
    assert.equal(allowed.executionStatus, "completed");
    assert.equal(allowed.physicsVerdict, "passed");
    assert.equal(allowed.overallVerdict, "passed");
  });

  it("rejects mismatched FDM GPU precision_contract when double precision was requested", () => {
    const fdmDoubleSpec: SolverExecutionSpec = {
      engine: "fullmag",
      discretization: "fdm",
      device: "gpu",
      precision: "double",
      execution_mode: "strict",
      integrator: "rk45",
    };
    const fdmDoubleResolved: ResolvedSolverSpec = {
      engine: "fullmag",
      discretization: "fdm",
      device: "gpu",
      precision: "double",
      execution_mode: "strict",
      integrator: "rk45",
    };

    const mismatchedStage: StageProvenanceRecord = {
      stage_index: 1,
      stage_id: "stage_1",
      study_kind: "TimeEvolution",
      discretization: "fdm",
      device: "gpu",
      precision: "double",
      execution_mode: "strict",
      integrator: "rk45",
      fallback_occurred: false,
      fdm_gpu_receipt: makeFdmReceipt({
        precision_contract: "single_storage_fp64_reduction.v1",
      }),
    };

    const rejected = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: fdmDoubleSpec,
      resolvedSpec: fdmDoubleResolved,
      fidelityChecks: [],
      stagesProvenance: [mismatchedStage],
    });
    assert.equal(rejected.executionStatus, "failed");
    assert.equal(rejected.overallVerdict, "failed");
    assert.ok(rejected.reasons.includes("FDM_GPU_PRECISION_CONTRACT_MISMATCH"));

    const accepted = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: fdmDoubleSpec,
      resolvedSpec: fdmDoubleResolved,
      fidelityChecks: [],
      stagesProvenance: [
        {
          ...mismatchedStage,
          fdm_gpu_receipt: makeFdmReceipt({ precision_contract: "full_double.v1" }),
        },
      ],
    });
    assert.equal(accepted.executionStatus, "completed");
    assert.equal(accepted.physicsVerdict, "passed");
    assert.equal(accepted.overallVerdict, "passed");
  });

  it("rejects integrator, relaxation, execution_mode, fem_demag, and device/precision mismatches on any stage 1..N", () => {
    // 1. Relaxation mismatch on Stage 1 (Relaxation)
    const badRelax = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: baseFemRequested,
      resolvedSpec: baseFemResolved,
      fidelityChecks: [],
      stagesProvenance: [
        makeFemStage(1, { relaxation: "llg_overdamped" }),
        makeFemStage(2, { integrator: "rk45" }),
      ],
    });
    assert.equal(badRelax.executionStatus, "failed");
    assert.equal(badRelax.overallVerdict, "failed");
    assert.ok(badRelax.reasons.includes("RELAXATION_MISMATCH"));

    // 2. Integrator mismatch on Stage 2 (TimeEvolution)
    const badIntegrator = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: baseFemRequested,
      resolvedSpec: baseFemResolved,
      fidelityChecks: [],
      stagesProvenance: [
        makeFemStage(1, { relaxation: "projected_gradient_bb" }),
        makeFemStage(2, { integrator: "heun" }),
      ],
    });
    assert.equal(badIntegrator.executionStatus, "failed");
    assert.equal(badIntegrator.overallVerdict, "failed");
    assert.ok(badIntegrator.reasons.includes("INTEGRATOR_MISMATCH"));

    // 3. Execution mode mismatch on Stage 1 even when Stage 2 is strict
    const badMode = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: baseFemRequested,
      resolvedSpec: baseFemResolved,
      fidelityChecks: [],
      stagesProvenance: [
        makeFemStage(1, { execution_mode: "extended" }),
        makeFemStage(2, { execution_mode: "strict" }),
      ],
    });
    assert.equal(badMode.executionStatus, "failed");
    assert.equal(badMode.overallVerdict, "failed");
    assert.ok(badMode.reasons.includes("EXECUTION_MODE_MISMATCH"));

    // 4. Clean 2-stage Relaxation + TimeEvolution passes
    const clean = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: baseFemRequested,
      resolvedSpec: baseFemResolved,
      fidelityChecks: [],
      stagesProvenance: [makeFemStage(1), makeFemStage(2)],
    });
    assert.equal(clean.executionStatus, "completed");
    assert.equal(clean.physicsVerdict, "passed");
    assert.equal(clean.overallVerdict, "passed");
  });

  it("rejects stage-1 lane/demag/fallback divergence masked by stage-2 summary and enforces FDM single precision contract & blocked_by_fidelity", () => {
    for (const [override, expectedReason] of [
      [{ device: "cpu" as const }, "DEVICE_MISMATCH"],
      [{ discretization: "fdm" as const }, "DISCRETIZATION_MISMATCH"],
      [{ precision: "single" as const }, "PRECISION_MISMATCH"],
      [{ fem_demag: "poisson_dirichlet" as const }, "FEM_DEMAG_MISMATCH"],
      [{ fallback_occurred: true }, "STAGE_FALLBACK_OCCURRED"],
    ] as const) {
      const verdict = evaluateThreePartVerdict({
        baseExecutionStatus: "completed",
        basePhysicsVerdict: "passed",
        requestedSpec: baseFemRequested,
        resolvedSpec: baseFemResolved,
        fidelityChecks: [],
        stagesProvenance: [makeFemStage(1, override), makeFemStage(2)],
      });
      assert.equal(verdict.executionStatus, "failed");
      assert.equal(verdict.overallVerdict, "failed");
      assert.ok(verdict.reasons.includes(expectedReason));
    }

    const fdmSingleWrongContract = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        execution_mode: "strict",
      },
      resolvedSpec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        execution_mode: "strict",
      },
      fidelityChecks: [],
      stagesProvenance: [
        {
          stage_index: 1,
          stage_id: "stage_1",
          study_kind: "TimeEvolution",
          discretization: "fdm",
          device: "gpu",
          precision: "single",
          fallback_occurred: false,
          fdm_gpu_receipt: makeFdmReceipt({ precision_contract: "full_double.v1" }),
        },
      ],
    });
    assert.equal(fdmSingleWrongContract.executionStatus, "failed");
    assert.ok(
      fdmSingleWrongContract.reasons.includes("FDM_GPU_PRECISION_CONTRACT_MISMATCH"),
    );

    const blocked = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: baseFemRequested,
      resolvedSpec: baseFemResolved,
      fidelityChecks: [],
      explicitFidelityStatus: "blocked_by_fidelity",
      stagesProvenance: [makeFemStage(1), makeFemStage(2)],
    });
    assert.equal(blocked.fidelityStatus, "blocked_by_fidelity");
    assert.equal(blocked.physicsVerdict, "blocked_by_fidelity");
    assert.equal(blocked.overallVerdict, "incomplete");

    // MuMax3 Oracle runs report fdm_precision_policy: "mumax3_native_fp32" and must not be rejected as Fullmag CUDA receipts
    const mumaxOracle = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
      },
      resolvedSpec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        fdm_precision_policy: "mumax3_native_fp32",
      },
      fidelityChecks: [],
    });
    assert.equal(mumaxOracle.executionStatus, "completed");
    assert.equal(mumaxOracle.physicsVerdict, "passed");
    assert.equal(mumaxOracle.overallVerdict, "passed");

    // fdm_multilayer matches cleanly and UNDER_RESOLVED_EXCHANGE_LENGTH sets fidelityStatus="warning" without failing executionStatus
    const multilayerWithLexWarning = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: {
        engine: "fullmag",
        discretization: "fdm_multilayer",
        device: "gpu",
        precision: "single",
        execution_mode: "strict",
      },
      resolvedSpec: {
        engine: "fullmag",
        discretization: "fdm_multilayer",
        device: "gpu",
        precision: "single",
        fdm_precision_policy: "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1",
        execution_mode: "strict",
      },
      fidelityChecks: [
        {
          check_id: "UNDER_RESOLVED_EXCHANGE_LENGTH",
          label: "Stage stage_1 magnetic body resolution vs min(l_ex, delta_w)",
          expected: "h_max_body_nm <= 3.16228",
          observed: { h_max_body_nm: 4.0, l_ex_nm: 5.686, delta_w_nm: 3.162 },
          passed: false,
          severity: "warning",
        },
      ],
      stagesProvenance: [
        {
          stage_index: 1,
          stage_id: "stage_1",
          study_kind: "TimeEvolution",
          discretization: "fdm_multilayer",
          device: "gpu",
          precision: "single",
          execution_mode: "strict",
          fallback_occurred: false,
          fdm_gpu_receipt: makeFdmReceipt({
            precision_contract: "single_storage_fp64_reduction.v1",
          }),
        },
      ],
    });
    assert.equal(multilayerWithLexWarning.executionStatus, "completed");
    assert.equal(multilayerWithLexWarning.fidelityStatus, "warning");
    assert.equal(multilayerWithLexWarning.physicsVerdict, "passed");
    assert.equal(multilayerWithLexWarning.overallVerdict, "passed");
  });
});
