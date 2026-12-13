import assert from "node:assert/strict";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";

import type {
  CatalogTier,
  FemGpuExecutionReceiptV1,
  ImporterDiagnosticItem,
  StageProvenanceRecord,
  WorkerCompleteAttemptRequest,
} from "@testlab/contracts";
import { TestLabStore } from "../dist/index.js";

function makeCompliantTelemetry(
  requestedProfile: string,
  targetExecutionId: string,
  isGpu = false,
): NonNullable<WorkerCompleteAttemptRequest["telemetry"]> {
  return {
    target_execution_id: targetExecutionId,
    requested_profile: requestedProfile,
    resolved_profile: requestedProfile,
    telemetry_profile_version: "telemetry/v1",
    telemetry_complete: true,
    missing_required_metrics: [],
    cpu_time_s: 0.12,
    cpu_avg_pct: 40,
    cpu_peak_pct: 80,
    ram_peak_bytes: 64 * 1024 * 1024,
    gpu_device_id: isGpu ? "GPU-11112222-3333-4444-5555-666677778888" : null,
    gpu_driver_version: isGpu ? "560.35.03" : null,
    gpu_avg_util_pct: isGpu ? 65 : null,
    gpu_peak_util_pct: isGpu ? 92 : null,
    vram_peak_bytes: isGpu ? 128 * 1024 * 1024 : null,
    gpu_devices: [],
    telemetry_jsonl_path: null,
    telemetry_jsonl_sha256: null,
  };
}

function makeFemReceipt(
  overrides: Partial<FemGpuExecutionReceiptV1> = {},
): FemGpuExecutionReceiptV1 {
  return {
    execution_class: "device_resident",
    resolved_host_operator_mask: 0,
    executed_host_operator_mask: 0,
    fallback_count: 0,
    hot_loop_compute_h2d_bytes: 0,
    hot_loop_compute_d2h_bytes: 0,
    accounting_valid: true,
    ...overrides,
  };
}

async function seedSolverAttemptWithFidelityDiagnostics(
  diagnostics: readonly ImporterDiagnosticItem[],
  options: {
    readonly catalogTier?: CatalogTier;
    readonly authorLogin?: string;
    readonly waiverReviewerRole?: "scientific_reviewer" | "admin" | "member" | "self" | null;
    readonly forceDirectWaiverRow?: boolean;
  } = {},
) {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-fidelity-gate-"));
  const dbPath = path.join(dir, "hub.sqlite");
  const artifactsDir = path.join(dir, "artifacts");
  const store = new TestLabStore({ dbPath, artifactsDir });

  const authorUser = store.upsertGitHubUser({
    github_id: 101,
    github_login: options.authorLogin ?? "study-author",
    is_bootstrap_admin: false,
  });

  const scenarioId = `scen-${Math.random().toString(36).slice(2, 10)}`;
  const created = store.createScenarioDraft({
    scenario_id: scenarioId,
    title: "Fidelity Gate Verification",
    goal: "Verify fail-closed blocked_by_fidelity certification gate",
    author: authorUser.user_id,
    mode: "solver_headless",
    target: "fullmag-solver",
    profile: "fullmag-solver-cpu",
    catalog_tier: options.catalogTier ?? "exploratory",
    evidence_tier: "legacy_compat",
    source_kind: "mx3",
    fidelity_diagnostics: diagnostics,
    package_files: {
      "scenario.py": "print('fullmag')\n",
      "reference.mx3": "SetGridsize(8, 8, 1)\nSetCellsize(4e-9, 4e-9, 4e-9)\nRelax()\n",
    },
    steps: [{ step_id: "s1", action: "Run solver" }],
    assertions: [
      { assertion_id: "a_done", step_id: "s1", kind: "solver.completed" },
      {
        assertion_id: "a_mx",
        step_id: "s1",
        kind: "numeric.close",
        actual: { artifact: "observables.json", field: "mx_final" },
        reference: { field: "mx_final" },
        expected_value: 0.5,
        atol: 1e-4,
        rtol: 1e-3,
        unit: "1",
      },
    ],
  });

  if (options.waiverReviewerRole === "scientific_reviewer" || options.waiverReviewerRole === "admin") {
    const reviewer = store.upsertGitHubUser({
      github_id: 202,
      github_login: "independent-physicist",
      is_bootstrap_admin: options.waiverReviewerRole === "admin",
    });
    if (options.waiverReviewerRole === "scientific_reviewer") {
      store.setUserRbacRole(reviewer.user_id, "scientific_reviewer");
    }
    store.createScientificReview({
      scenario_id: created.scenario_id,
      version_id: created.latest_version_id,
      review_kind: "exploratory_fidelity_waiver",
      reviewer_user_id: reviewer.user_id,
      rationale: "Exploratory diagnostic run waived for qualitative inspection only.",
    });
  } else if (options.forceDirectWaiverRow) {
    const reviewer = store.upsertGitHubUser({
      github_id: 203,
      github_login: "independent-reviewer-2",
      is_bootstrap_admin: false,
    });
    store.setUserRbacRole(
      reviewer.user_id,
      options.waiverReviewerRole === "member" ? "member" : "scientific_reviewer",
    );
    const rawDb = new DatabaseSync(dbPath);
    try {
      rawDb
        .prepare(
          `INSERT INTO scientific_reviews (
            review_id, scenario_id, version_id, review_kind,
            author_user_id, reviewer_user_id, rationale, diff_hash, created_at
          ) VALUES ('rev_direct_1', ?, ?, 'exploratory_fidelity_waiver', ?, ?, 'Forced row', 'hash1', ?)`,
        )
        .run(
          created.scenario_id,
          created.latest_version_id,
          authorUser.user_id,
          reviewer.user_id,
          new Date().toISOString(),
        );
    } finally {
      rawDb.close();
    }
  }

  const enqueued = store.enqueueRun({ scenario_id: created.scenario_id });
  const claimed = store.claimNextAttempt({
    worker_id: "w-solver-1",
    worker_type: "runner-solver",
    capabilities: ["python3", "cpu", "fullmag-checkout-provision"],
    environment_ids: [enqueued.run.environment_id],
  });
  assert.ok(claimed);

  store.uploadAttemptArtifact(claimed.attempt_id, {
    worker_id: "w-solver-1",
    lease_token: claimed.lease_token,
    lease_generation: claimed.lease_generation,
    relative_path: "observables.json",
    content_type: "application/json",
    content_base64: Buffer.from(JSON.stringify({ mx_final: 0.5 }), "utf8").toString("base64"),
  });

  const makePassingSolverCompletionPayload = (
    extra: Partial<WorkerCompleteAttemptRequest> = {},
  ): WorkerCompleteAttemptRequest => ({
    worker_id: "w-solver-1",
    lease_token: claimed.lease_token,
    lease_generation: claimed.lease_generation,
    status: "completed",
    resolved_profile: "fullmag-solver-cpu",
    target_execution_id: "fm_run_12345",
    solver_completed: true,
    solver_duration_ms: 45,
    resolved_solver_spec: {
      engine: "fullmag",
      discretization: "fdm",
      device: "cpu",
      precision: "double",
    },
    telemetry: makeCompliantTelemetry("fullmag-solver-cpu", "fm_run_12345", false),
    ...extra,
  });

  return {
    dir,
    dbPath,
    artifactsDir,
    store,
    scenarioId: created.scenario_id,
    versionId: created.latest_version_id,
    runId: enqueued.run.lab_run_id,
    attemptId: claimed.attempt_id,
    makePassingSolverCompletionPayload,
    cleanup: () => {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

async function seedCachedMumax3OracleRun(params: {
  readonly oracleVersion: string;
  readonly gpuArch: string;
  readonly epilogueVersion: string;
}) {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-oracle-attest-"));
  const dbPath = path.join(dir, "hub.sqlite");
  const artifactsDir = path.join(dir, "artifacts");
  const store = new TestLabStore({ dbPath, artifactsDir });

  const mx3Source = "SetGridsize(8, 8, 1)\nSetCellsize(4e-9, 4e-9, 4e-9)\nRun(1e-10)\n";
  const study = store.createScenarioDraft({
    scenario_id: "oracle-cache-attest-study",
    title: "Oracle Cache Attestation Study",
    goal: "Verify strict oracle cache key & on-disk SHA-256 verification",
    mode: "solver_headless",
    target: "fullmag-solver",
    profile: "fullmag-fdm-cpu-fp64",
    package_files: {
      "scenario.py": "print('ok')\n",
      "reference.mx3": mx3Source,
    },
    steps: [{ step_id: "s1", action: "run" }],
    assertions: [
      { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
      {
        assertion_id: "a2",
        step_id: "s1",
        kind: "parity.close",
        actual: { artifact: "observables.json", field: "mx_final" },
        baseline: { source: "oracle_mumax3", artifact: "observables.json", field: "mx_final" },
        atol: 1e-3,
        rtol: 1e-2,
        unit: "1",
      },
    ],
  });

  store.createComparisonCampaign(study.scenario_id, {
    include_oracle: true,
    target_commit: "b".repeat(40),
    variants: [
      {
        variant_id: "fdm-cpu",
        label: "FDM CPU",
        enabled: true,
        spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
      },
    ],
  });

  const mxClaim = store.claimNextAttempt({
    worker_id: "w-mumax3-1",
    worker_type: "runner-solver",
    capabilities: ["python3", "gpu", "mumax3"],
    environment_ids: ["env-mumax3-oracle"],
  });
  assert.ok(mxClaim);

  const obsBytes = Buffer.from(JSON.stringify({ mx_final: 0.625, ovf_mx_final: 0.625 }), "utf8");
  const seriesBytes = Buffer.from(JSON.stringify({ t: [0, 1e-10], mx: [1.0, 0.625] }), "utf8");
  const ovfBytes = Buffer.from("# OOMMF OVF 2.0\n# fake ovf payload bytes\n", "utf8");

  store.uploadAttemptArtifact(mxClaim.attempt_id, {
    worker_id: "w-mumax3-1",
    lease_token: mxClaim.lease_token,
    lease_generation: mxClaim.lease_generation,
    relative_path: "observables.json",
    content_type: "application/json",
    content_base64: obsBytes.toString("base64"),
  });
  store.uploadAttemptArtifact(mxClaim.attempt_id, {
    worker_id: "w-mumax3-1",
    lease_token: mxClaim.lease_token,
    lease_generation: mxClaim.lease_generation,
    relative_path: "series.json",
    content_type: "application/json",
    content_base64: seriesBytes.toString("base64"),
  });
  store.uploadAttemptArtifact(mxClaim.attempt_id, {
    worker_id: "w-mumax3-1",
    lease_token: mxClaim.lease_token,
    lease_generation: mxClaim.lease_generation,
    relative_path: "final_m.ovf",
    content_type: "application/octet-stream",
    content_base64: ovfBytes.toString("base64"),
  });
  store.uploadAttemptArtifact(mxClaim.attempt_id, {
    worker_id: "w-mumax3-1",
    lease_token: mxClaim.lease_token,
    lease_generation: mxClaim.lease_generation,
    relative_path: "oracle_execution.json",
    content_type: "application/json",
    content_base64: Buffer.from(
      JSON.stringify({
        oracle_capture_version: "ovf_epilogue_v2",
        epilogue_version: params.epilogueVersion,
        gpu_arch: params.gpuArch,
        oracle_version: params.oracleVersion,
      }),
      "utf8",
    ).toString("base64"),
  });

  const refInfo = store.getScenarioOracleReference(study.scenario_id);
  const scriptSha = refInfo.script_sha256!;
  assert.ok(scriptSha);

  store.completeAttempt(mxClaim.attempt_id, {
    worker_id: "w-mumax3-1",
    lease_token: mxClaim.lease_token,
    lease_generation: mxClaim.lease_generation,
    status: "completed",
    resolved_profile: "mumax3-cuda-fp32",
    target_execution_id: "mumax3_exec_1",
    solver_completed: true,
    solver_duration_ms: 80,
    telemetry: makeCompliantTelemetry("mumax3-cuda-fp32", "mumax3_exec_1", true),
    resolved_solver_spec: {
      engine: "mumax3",
      discretization: "fdm",
      device: "gpu",
      precision: "single",
      oracle_version: params.oracleVersion,
      gpu_arch: params.gpuArch,
      epilogue_version: params.epilogueVersion,
      script_sha256: scriptSha,
    },
    fidelity_status: "verified",
  });

  const observablesDiskPath = path.join(artifactsDir, "attempts", mxClaim.attempt_id, "observables.json");
  const ovfDiskPath = path.join(artifactsDir, "attempts", mxClaim.attempt_id, "final_m.ovf");
  const rawDb = new DatabaseSync(dbPath);
  let cacheKey = "";
  try {
    const row = rawDb
      .prepare("SELECT oracle_cache_key FROM oracle_result_cache WHERE attempt_id = ?")
      .get(mxClaim.attempt_id) as { oracle_cache_key: string } | undefined;
    assert.ok(row, "Expected oracle_result_cache row to be recorded");
    cacheKey = row.oracle_cache_key;
  } finally {
    rawDb.close();
  }
  const seriesDiskPath = path.join(artifactsDir, "oracle-cache", cacheKey, "series.json");

  return {
    dir,
    dbPath,
    artifactsDir,
    store,
    attemptId: mxClaim.attempt_id,
    cacheKey,
    scriptSha,
    observablesDiskPath,
    seriesDiskPath,
    ovfDiskPath,
    cleanup: () => {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

test("blocks physics_verdict and sets fidelity_status=blocked_by_fidelity when version has unsupported diagnostics or STATIC_FALLBACK_UNVERIFIED", async () => {
  const ctx = await seedSolverAttemptWithFidelityDiagnostics([
    { code: "STATIC_FALLBACK_UNVERIFIED", severity: "unsupported", message: "Offline regex fallback" },
  ]);
  try {
    const done = ctx.store.completeWorkerAttempt(
      ctx.attemptId,
      ctx.makePassingSolverCompletionPayload(),
    );
    assert.equal(done.run.fidelity_status, "blocked_by_fidelity");
    assert.equal(done.run.physics_verdict, "blocked_by_fidelity");
    assert.notEqual(done.run.physics_verdict, "passed");
    assert.equal(done.run.verdict, "incomplete");
    assert.ok(
      done.result?.verification_reasons.some((r) =>
        r.startsWith("BLOCKED_BY_FIDELITY_DIAGNOSTIC:STATIC_FALLBACK_UNVERIFIED"),
      ),
      `Expected BLOCKED_BY_FIDELITY_DIAGNOSTIC:STATIC_FALLBACK_UNVERIFIED in ${JSON.stringify(done.result?.verification_reasons)}`,
    );
  } finally {
    ctx.cleanup();
  }
});

test("extracts diagnostic codes from symbol/construct and enforces Four-Eyes exploratory_fidelity_waiver strictly on exploratory tier", async () => {
  // 1. Exploratory WITH valid Four-Eyes scientific_reviewer waiver -> fidelity_status = warning, WAIVED_EXPLORATORY
  const waived = await seedSolverAttemptWithFidelityDiagnostics(
    [
      { symbol: "ext_CustomSpinTorque", severity: "unsupported", message: "Unsupported custom extension" },
      { construct: "SetPBC", severity: "diverged", message: "PBC mismatch" },
    ],
    { catalogTier: "exploratory", waiverReviewerRole: "scientific_reviewer" },
  );
  try {
    const done = waived.store.completeWorkerAttempt(
      waived.attemptId,
      waived.makePassingSolverCompletionPayload(),
    );
    assert.equal(done.run.fidelity_status, "warning");
    assert.equal(done.run.physics_verdict, "passed");
    assert.equal(done.run.verdict, "passed");
    assert.ok(done.result?.verification_reasons.includes("WAIVED_EXPLORATORY"));
    assert.ok(
      !done.result?.verification_reasons.some((r) =>
        r.startsWith("BLOCKED_BY_FIDELITY_DIAGNOSTIC:"),
      ),
    );
  } finally {
    waived.cleanup();
  }

  // 2. Exploratory with unauthorized 'member' reviewer row -> MUST NOT waive
  const unauthWaiver = await seedSolverAttemptWithFidelityDiagnostics(
    [{ symbol: "ext_CustomField", severity: "unsupported", message: "Unsupported custom field" }],
    { catalogTier: "exploratory", waiverReviewerRole: "member", forceDirectWaiverRow: true },
  );
  try {
    const done = unauthWaiver.store.completeWorkerAttempt(
      unauthWaiver.attemptId,
      unauthWaiver.makePassingSolverCompletionPayload(),
    );
    assert.equal(done.run.fidelity_status, "blocked_by_fidelity");
    assert.equal(done.run.physics_verdict, "blocked_by_fidelity");
    assert.equal(done.run.verdict, "incomplete");
    assert.ok(
      done.result?.verification_reasons.includes("BLOCKED_BY_FIDELITY_DIAGNOSTIC:ext_CustomField"),
    );
  } finally {
    unauthWaiver.cleanup();
  }

  // 3. pr_gate and release_gate MUST NEVER be waived even when a Four-Eyes waiver row exists
  for (const gateTier of ["pr_gate", "release_gate"] as const) {
    const gated = await seedSolverAttemptWithFidelityDiagnostics(
      [
        { code: "STATIC_FALLBACK_UNVERIFIED", severity: "unsupported", message: "Static fallback" },
        { construct: "ext_TopologicalCharge", severity: "diverged", message: "Diverged construct" },
      ],
      { catalogTier: gateTier, waiverReviewerRole: "scientific_reviewer" },
    );
    try {
      const done = gated.store.completeWorkerAttempt(
        gated.attemptId,
        gated.makePassingSolverCompletionPayload(),
      );
      assert.equal(
        done.run.fidelity_status,
        "blocked_by_fidelity",
        `Tier ${gateTier} must never waive blocked_by_fidelity`,
      );
      assert.equal(done.run.physics_verdict, "blocked_by_fidelity");
      assert.equal(done.run.verdict, "incomplete");
      assert.ok(
        done.result?.verification_reasons.includes(
          "BLOCKED_BY_FIDELITY_DIAGNOSTIC:STATIC_FALLBACK_UNVERIFIED,ext_TopologicalCharge",
        ),
      );
      assert.ok(!done.result?.verification_reasons.includes("WAIVED_EXPLORATORY"));
    } finally {
      gated.cleanup();
    }
  }
});

test("preserves blocked_by_fidelity when late MuMax3 oracle completion re-evaluates pending campaign parity", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-late-oracle-fid-"));
  const store = new TestLabStore({
    dbPath: path.join(dir, "hub.sqlite"),
    artifactsDir: path.join(dir, "artifacts"),
  });
  try {
    const study = store.createScenarioDraft({
      scenario_id: "late-oracle-fidelity-block",
      title: "Late Oracle Parity Re-evaluation Fidelity Gate",
      goal: "Late oracle completion must never flip blocked_by_fidelity back to passed",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-fdm-cpu-fp64",
      catalog_tier: "pr_gate",
      evidence_tier: "legacy_compat",
      source_kind: "mx3",
      fidelity_diagnostics: [
        { code: "STATIC_FALLBACK_UNVERIFIED", severity: "unsupported", message: "Offline regex fallback" },
      ],
      package_files: {
        "scenario.py": "print('fullmag')\n",
        "reference.mx3": "SetGridsize(8, 8, 1)\nSetCellsize(4e-9, 4e-9, 4e-9)\nRelax()\n",
      },
      steps: [{ step_id: "s1", action: "run" }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "parity.close",
          actual: { artifact: "observables.json", field: "mx_final" },
          baseline: { source: "oracle_mumax3", artifact: "observables.json", field: "mx_final" },
          atol: 1e-3,
          rtol: 1e-2,
          unit: "1",
        },
      ],
    });

    store.createComparisonCampaign(study.scenario_id, {
      include_oracle: true,
      target_commit: "c".repeat(40),
      variants: [
        {
          variant_id: "fdm-cpu",
          label: "FDM CPU",
          enabled: true,
          spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
        },
      ],
    });

    // 1. Claim and complete Fullmag variant FIRST (while MuMax3 oracle is still pending)
    const fmClaim = store.claimNextAttempt({
      worker_id: "w-fm-1",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu", "fullmag-checkout-provision"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(fmClaim);
    store.uploadAttemptArtifact(fmClaim.attempt_id, {
      worker_id: "w-fm-1",
      lease_token: fmClaim.lease_token,
      lease_generation: fmClaim.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mx_final: 0.75 }), "utf8").toString("base64"),
    });
    const fmInitial = store.completeWorkerAttempt(fmClaim.attempt_id, {
      worker_id: "w-fm-1",
      lease_token: fmClaim.lease_token,
      lease_generation: fmClaim.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      target_execution_id: "fm_exec_1",
      executed_commit_sha: "c".repeat(40),
      solver_completed: true,
      solver_duration_ms: 40,
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
      },
      telemetry: makeCompliantTelemetry("fullmag-fdm-cpu-fp64", "fm_exec_1", false),
    });
    assert.equal(fmInitial.run.fidelity_status, "blocked_by_fidelity");
    assert.equal(fmInitial.run.physics_verdict, "blocked_by_fidelity");
    assert.equal(fmInitial.run.verdict, "incomplete");

    // 2. Now complete MuMax3 oracle with matching mx_final = 0.75 -> triggers reevaluatePendingParityForCampaignsInternal
    const mxClaim = store.claimNextAttempt({
      worker_id: "w-mx-1",
      worker_type: "runner-solver",
      capabilities: ["python3", "gpu", "mumax3"],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.ok(mxClaim);
    store.uploadAttemptArtifact(mxClaim.attempt_id, {
      worker_id: "w-mx-1",
      lease_token: mxClaim.lease_token,
      lease_generation: mxClaim.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mx_final: 0.75, ovf_mx_final: 0.75 }), "utf8").toString("base64"),
    });
    const mxDone = store.completeAttempt(mxClaim.attempt_id, {
      worker_id: "w-mx-1",
      lease_token: mxClaim.lease_token,
      lease_generation: mxClaim.lease_generation,
      status: "completed",
      resolved_profile: "mumax3-cuda-fp32",
      target_execution_id: "mx_exec_1",
      solver_completed: true,
      solver_duration_ms: 60,
      resolved_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        oracle_version: "mumax3.10-cuda12.4@sha256:aaa111",
      },
      fidelity_status: "verified",
      telemetry: makeCompliantTelemetry("mumax3-cuda-fp32", "mx_exec_1", true),
    });
    assert.equal(mxDone.verdict, "passed");

    // 3. Re-read Fullmag run: must STILL be blocked_by_fidelity / incomplete!
    const fmAfterOracle = store.getRun(fmInitial.run.lab_run_id)!;
    assert.equal(fmAfterOracle.fidelity_status, "blocked_by_fidelity");
    assert.equal(fmAfterOracle.physics_verdict, "blocked_by_fidelity");
    assert.equal(fmAfterOracle.verdict, "incomplete");
    const fmResultAfter = store.getAttemptResult(fmClaim.attempt_id);
    assert.ok(
      fmResultAfter?.verification_reasons.includes(
        "BLOCKED_BY_FIDELITY_DIAGNOSTIC:STATIC_FALLBACK_UNVERIFIED",
      ),
    );
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("persists stages_provenance and fem_gpu_receipt into run_attempts and enforces multi-stage GPU receipt checks inside Hub", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-p2-r4-stages-"));
  const store = new TestLabStore({
    dbPath: path.join(dir, "hub.sqlite"),
    artifactsDir: path.join(dir, "artifacts"),
  });
  try {
    const scen = store.createScenarioDraft({
      scenario_id: "fem-gpu-multistage-receipt-hub",
      title: "FEM GPU Multi-stage Receipt Gate",
      goal: "Verify P2-R4 persistence and evaluateThreePartVerdict stage checks in store.ts",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-gpu",
      evidence_tier: "legacy_compat",
      steps: [{ step_id: "s1", action: "run" }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "mz_final" },
          reference: { field: "mz_final" },
          expected_value: 1.0,
          atol: 1e-5,
          rtol: 1e-4,
          unit: "1",
        },
      ],
    });

    const enq = store.enqueueRun({
      scenario_id: scen.scenario_id,
      environment_id: "env-fullmag-solver-gpu",
      requested_profile: "fullmag-solver-gpu",
      requested_solver_spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
      },
    });
    const claim = store.claimNextAttempt({
      worker_id: "w-fem-gpu-1",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu", "gpu", "nvidia-telemetry", "fullmag-checkout-provision"],
      environment_ids: ["env-fullmag-solver-gpu"],
    });
    assert.ok(claim);

    const hybridReceipt = makeFemReceipt({
      execution_class: "hybrid_cpu_poisson",
      resolved_host_operator_mask: 2,
      executed_host_operator_mask: 2,
      hot_loop_compute_d2h_bytes: 4096,
    });
    const strictReceipt = makeFemReceipt();
    const stagesProvenance: readonly StageProvenanceRecord[] = [
      {
        stage_index: 0,
        stage_id: "stage_0000",
        study_kind: "Relaxation",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
        relaxation: "projected_gradient_bb",
        fallback_occurred: false,
        fem_gpu_receipt: hybridReceipt,
      },
      {
        stage_index: 1,
        stage_id: "stage_0001",
        study_kind: "TimeEvolution",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
        integrator: "rk4",
        fallback_occurred: false,
        fem_gpu_receipt: strictReceipt,
      },
    ];

    store.uploadAttemptArtifact(claim.attempt_id, {
      worker_id: "w-fem-gpu-1",
      lease_token: claim.lease_token,
      lease_generation: claim.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mz_final: 1.0 }), "utf8").toString("base64"),
    });

    const done = store.completeWorkerAttempt(claim.attempt_id, {
      worker_id: "w-fem-gpu-1",
      lease_token: claim.lease_token,
      lease_generation: claim.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-solver-gpu",
      target_execution_id: "fm_fem_gpu_1",
      solver_completed: true,
      solver_duration_ms: 110,
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
      },
      stages_provenance: stagesProvenance,
      fem_gpu_receipt: hybridReceipt,
      telemetry: makeCompliantTelemetry("fullmag-solver-gpu", "fm_fem_gpu_1", true),
    });

    // Stage 0 had hybrid_cpu_poisson under strict execution_mode -> Hub must catch it!
    assert.equal(done.run.fidelity_status, "diverged");
    assert.equal(done.run.physics_verdict, "blocked_by_fidelity");
    assert.equal(done.run.verdict, "failed");
    assert.ok(done.result?.verification_reasons.includes("FEM_GPU_HYBRID_FALLBACK_FORBIDDEN"));

    // Verify getRun() hydrates stages_provenance and fem_gpu_receipt from SQLite run_attempts
    const hydrated = store.getRun(enq.run.lab_run_id)!;
    assert.equal(hydrated.attempts[0]?.stages_provenance?.length, 2);
    assert.equal(
      hydrated.attempts[0]?.stages_provenance?.[0]?.fem_gpu_receipt?.execution_class,
      "hybrid_cpu_poisson",
    );
    assert.equal(hydrated.attempts[0]?.fem_gpu_receipt?.execution_class, "hybrid_cpu_poisson");

    // Also verify fallback extraction from uploaded fullmag_execution.json when omitted on req
    const enq2 = store.enqueueRun({
      scenario_id: scen.scenario_id,
      environment_id: "env-fullmag-solver-gpu",
      requested_profile: "fullmag-solver-gpu",
      force_rerun: true,
      requested_solver_spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
      },
    });
    const claim2 = store.claimNextAttempt({
      worker_id: "w-fem-gpu-1",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu", "gpu", "nvidia-telemetry", "fullmag-checkout-provision"],
      environment_ids: ["env-fullmag-solver-gpu"],
    });
    assert.ok(claim2);
    const compliantStages: readonly StageProvenanceRecord[] = [
      {
        stage_index: 0,
        stage_id: "stage_0000",
        study_kind: "Relaxation",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
        relaxation: "projected_gradient_bb",
        fallback_occurred: false,
        fem_gpu_receipt: strictReceipt,
      },
    ];
    store.uploadAttemptArtifact(claim2.attempt_id, {
      worker_id: "w-fem-gpu-1",
      lease_token: claim2.lease_token,
      lease_generation: claim2.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mz_final: 1.0 }), "utf8").toString("base64"),
    });
    store.uploadAttemptArtifact(claim2.attempt_id, {
      worker_id: "w-fem-gpu-1",
      lease_token: claim2.lease_token,
      lease_generation: claim2.lease_generation,
      relative_path: "fullmag_execution.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({
          stages_provenance: compliantStages,
          fem_gpu_receipt: strictReceipt,
        }),
        "utf8",
      ).toString("base64"),
    });
    const done2 = store.completeWorkerAttempt(claim2.attempt_id, {
      worker_id: "w-fem-gpu-1",
      lease_token: claim2.lease_token,
      lease_generation: claim2.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-solver-gpu",
      target_execution_id: "fm_fem_gpu_2",
      solver_completed: true,
      solver_duration_ms: 95,
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
      },
      telemetry: makeCompliantTelemetry("fullmag-solver-gpu", "fm_fem_gpu_2", true),
    });
    assert.equal(done2.run.verdict, "passed");
    const hydrated2 = store.getRun(enq2.run.lab_run_id)!;
    assert.equal(hydrated2.attempts[0]?.stages_provenance?.length, 1);
    assert.equal(hydrated2.attempts[0]?.fem_gpu_receipt?.execution_class, "device_resident");
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("invalidates oracle cache entry when oracle_version changes or on-disk final_m.ovf is missing", async () => {
  const ctx = await seedCachedMumax3OracleRun({
    oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
    gpuArch: "sm_86",
    epilogueVersion: "fmv-epilogue-v2",
  });
  try {
    // 1. Different oracleVersion -> miss
    assert.equal(
      ctx.store.lookupOracleCache({
        scriptSha256: ctx.scriptSha,
        oracleVersion: "mumax3.11-cuda12.6@sha256:bbb222",
        gpuArch: "sm_86",
        epilogueVersion: "fmv-epilogue-v2",
        requiredFields: ["mx_final"],
      }),
      null,
    );

    // 2. Different epilogueVersion or gpuArch -> miss
    assert.equal(
      ctx.store.lookupOracleCache({
        scriptSha256: ctx.scriptSha,
        oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
        gpuArch: "sm_86",
        epilogueVersion: "fmv-epilogue-v1",
        requiredFields: ["mx_final"],
      }),
      null,
    );
    assert.equal(
      ctx.store.lookupOracleCache({
        scriptSha256: ctx.scriptSha,
        oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
        gpuArch: "sm_90",
        epilogueVersion: "fmv-epilogue-v2",
        requiredFields: ["mx_final"],
      }),
      null,
    );

    // 3. Exact (scriptSha256, oracleVersion, gpuArch, epilogueVersion) while all disk files are intact -> hit
    const validHit = ctx.store.lookupOracleCache({
      scriptSha256: ctx.scriptSha,
      oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
      gpuArch: "sm_86",
      epilogueVersion: "fmv-epilogue-v2",
      requiredFields: ["mx_final"],
    });
    assert.ok(validHit, "Expected valid oracle cache hit when on-disk files and hashes match");
    assert.equal(validHit.observables.mx_final, 0.625);

    // 4. Delete final_m.ovf from disk -> lookupOracleCache must return null AND purge orphaned SQLite cache row
    assert.ok(existsSync(ctx.ovfDiskPath));
    rmSync(ctx.ovfDiskPath);
    assert.equal(
      ctx.store.lookupOracleCache({
        scriptSha256: ctx.scriptSha,
        oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
        gpuArch: "sm_86",
        epilogueVersion: "fmv-epilogue-v2",
        requiredFields: ["mx_final"],
      }),
      null,
    );

    const checkDb = new DatabaseSync(ctx.dbPath);
    try {
      const remaining = checkDb
        .prepare("SELECT COUNT(*) AS cnt FROM oracle_result_cache WHERE oracle_cache_key = ?")
        .get(ctx.cacheKey) as { cnt: number };
      assert.equal(Number(remaining.cnt), 0, "Expected orphaned oracle_result_cache row to be deleted");
    } finally {
      checkDb.close();
    }
  } finally {
    ctx.cleanup();
  }
});

test("invalidates and purges oracle_result_cache row when on-disk series.json or observables.json SHA-256 mismatches", async () => {
  const ctxSeries = await seedCachedMumax3OracleRun({
    oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
    gpuArch: "sm_86",
    epilogueVersion: "fmv-epilogue-v2",
  });
  try {
    writeFileSync(ctxSeries.seriesDiskPath, '{"t":[0],"mx":[999]}', "utf8");
    assert.equal(
      ctxSeries.store.lookupOracleCache({
        scriptSha256: ctxSeries.scriptSha,
        oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
        gpuArch: "sm_86",
        epilogueVersion: "fmv-epilogue-v2",
        requiredFields: ["mx_final"],
      }),
      null,
    );
    const db1 = new DatabaseSync(ctxSeries.dbPath);
    try {
      const rem = db1
        .prepare("SELECT COUNT(*) AS cnt FROM oracle_result_cache WHERE oracle_cache_key = ?")
        .get(ctxSeries.cacheKey) as { cnt: number };
      assert.equal(Number(rem.cnt), 0);
      assert.equal(
        existsSync(path.dirname(ctxSeries.seriesDiskPath)),
        false,
        "Expected orphaned oracle-cache/<cacheKey> directory to be removed on purge",
      );
    } finally {
      db1.close();
    }
  } finally {
    ctxSeries.cleanup();
  }

  const ctxObs = await seedCachedMumax3OracleRun({
    oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
    gpuArch: "sm_86",
    epilogueVersion: "fmv-epilogue-v2",
  });
  try {
    writeFileSync(ctxObs.observablesDiskPath, '{"mx_final":0.111}', "utf8");
    assert.equal(
      ctxObs.store.lookupOracleCache({
        scriptSha256: ctxObs.scriptSha,
        oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
        gpuArch: "sm_86",
        epilogueVersion: "fmv-epilogue-v2",
        requiredFields: ["mx_final"],
      }),
      null,
    );
    const db2 = new DatabaseSync(ctxObs.dbPath);
    try {
      const rem = db2
        .prepare("SELECT COUNT(*) AS cnt FROM oracle_result_cache WHERE oracle_cache_key = ?")
        .get(ctxObs.cacheKey) as { cnt: number };
      assert.equal(Number(rem.cnt), 0);
    } finally {
      db2.close();
    }
  } finally {
    ctxObs.cleanup();
  }
});

test("production Hub flows (enqueueRun, standalone parity, getScenarioOracleReference) filter out stale fmv-epilogue-v1 entries and normalize ovf_epilogue_v2 -> fmv-epilogue-v2", async () => {
  const ctx = await seedCachedMumax3OracleRun({
    oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
    gpuArch: "sm_86",
    epilogueVersion: "fmv-epilogue-v1",
  });
  try {
    // 1. getScenarioOracleReference must NOT return stale fmv-epilogue-v1 entry
    const refStale = ctx.store.getScenarioOracleReference("oracle-cache-attest-study");
    assert.equal(
      refStale.found,
      false,
      "Expected getScenarioOracleReference to reject stale fmv-epilogue-v1 entry",
    );

    // 2. enqueueRun for MuMax3 oracle must NOT reuse stale fmv-epilogue-v1 entry
    const enqOracle = ctx.store.enqueueRun({
      scenario_id: "oracle-cache-attest-study",
      environment_id: "env-mumax3-oracle",
      requested_profile: "mumax3-cuda-fp32",
      requested_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        script_path: "reference.mx3",
      },
    });
    assert.equal(
      enqOracle.reused,
      false,
      "Expected enqueueRun to miss stale fmv-epilogue-v1 cache entry and enqueue a fresh oracle run",
    );

    // Cancel the leftover queued Fullmag campaign variant from seedCachedMumax3OracleRun
    for (const r of ctx.store.listRuns()) {
      if (r.status === "queued" && r.lab_run_id !== enqOracle.run.lab_run_id) {
        ctx.store.cancelRun(r.lab_run_id, { requested_by: "test-cleanup" });
      }
    }

    // 3. Standalone Fullmag parity.close run (not part of any campaign) must NOT match stale fmv-epilogue-v1 baseline
    const standaloneFm = ctx.store.enqueueRun({
      scenario_id: "oracle-cache-attest-study",
      environment_id: "env-fullmag-solver",
      requested_profile: "fullmag-fdm-cpu-fp64",
      target_commit: "d".repeat(40),
      force_rerun: true,
    });
    const fmClaim = ctx.store.claimNextAttempt({
      worker_id: "w-fm-standalone",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu", "fullmag-checkout-provision"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(fmClaim);
    assert.equal(fmClaim.lab_run_id, standaloneFm.run.lab_run_id);
    ctx.store.uploadAttemptArtifact(fmClaim.attempt_id, {
      worker_id: "w-fm-standalone",
      lease_token: fmClaim.lease_token,
      lease_generation: fmClaim.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mx_final: 0.625 }), "utf8").toString("base64"),
    });
    const fmDoneStale = ctx.store.completeWorkerAttempt(fmClaim.attempt_id, {
      worker_id: "w-fm-standalone",
      lease_token: fmClaim.lease_token,
      lease_generation: fmClaim.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      resolved_lane: "fdm_cpu",
      target_execution_id: "fm_standalone_1",
      executed_commit_sha: "d".repeat(40),
      build_identity: {
        git_commit: "d".repeat(40),
        built_at_utc: "2026-12-13T00:00:00.000Z",
        worktree_state: "clean",
        source_snapshot_sha256: "f".repeat(64),
      },
      solver_completed: true,
      solver_duration_ms: 35,
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
      },
      telemetry: makeCompliantTelemetry("fullmag-fdm-cpu-fp64", "fm_standalone_1", false),
    });
    assert.equal(
      fmDoneStale.run.verdict,
      "incomplete",
      "Standalone parity run must stay incomplete (BASELINE_PENDING) when only fmv-epilogue-v1 exists",
    );
    assert.ok(
      fmDoneStale.result?.verification_reasons.some((r) => r.startsWith("BASELINE_PENDING:")),
    );

    // 4. Complete the fresh MuMax3 oracle run with legacy oracle_capture_version: "ovf_epilogue_v2"
    //    (and no explicit epilogue_version on resolved_solver_spec) -> must normalize to "fmv-epilogue-v2"
    const mxClaim2 = ctx.store.claimNextAttempt({
      worker_id: "w-mumax3-2",
      worker_type: "runner-solver",
      capabilities: ["python3", "gpu", "mumax3"],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.ok(mxClaim2);
    assert.equal(mxClaim2.lab_run_id, enqOracle.run.lab_run_id);
    ctx.store.uploadAttemptArtifact(mxClaim2.attempt_id, {
      worker_id: "w-mumax3-2",
      lease_token: mxClaim2.lease_token,
      lease_generation: mxClaim2.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mx_final: 0.625 }), "utf8").toString("base64"),
    });
    ctx.store.uploadAttemptArtifact(mxClaim2.attempt_id, {
      worker_id: "w-mumax3-2",
      lease_token: mxClaim2.lease_token,
      lease_generation: mxClaim2.lease_generation,
      relative_path: "oracle_execution.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({ oracle_capture_version: "ovf_epilogue_v2" }),
        "utf8",
      ).toString("base64"),
    });
    ctx.store.completeAttempt(mxClaim2.attempt_id, {
      worker_id: "w-mumax3-2",
      lease_token: mxClaim2.lease_token,
      lease_generation: mxClaim2.lease_generation,
      status: "completed",
      resolved_profile: "mumax3-cuda-fp32",
      target_execution_id: "mumax3_exec_2",
      solver_completed: true,
      solver_duration_ms: 70,
      telemetry: makeCompliantTelemetry("mumax3-cuda-fp32", "mumax3_exec_2", true),
      resolved_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        oracle_version: "mumax3.10-cuda12.4@sha256:aaa111",
        gpu_arch: "sm_86",
        script_sha256: ctx.scriptSha,
      },
      fidelity_status: "verified",
    });

    // Normalized ovf_epilogue_v2 -> fmv-epilogue-v2 now hits in all 3 production flows AND object API
    assert.equal(ctx.store.getScenarioOracleReference("oracle-cache-attest-study").found, true);
    const enqOracleHit = ctx.store.enqueueRun({
      scenario_id: "oracle-cache-attest-study",
      environment_id: "env-mumax3-oracle",
      requested_profile: "mumax3-cuda-fp32",
      requested_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        script_path: "reference.mx3",
      },
    });
    assert.equal(enqOracleHit.reused, true);
    assert.equal(enqOracleHit.run.lab_run_id, enqOracle.run.lab_run_id);

    // Standalone parity.close run now resolves against the fresh normalized fmv-epilogue-v2 entry and passes
    const standaloneFm2 = ctx.store.enqueueRun({
      scenario_id: "oracle-cache-attest-study",
      environment_id: "env-fullmag-solver",
      requested_profile: "fullmag-fdm-cpu-fp64",
      target_commit: "e".repeat(40),
      force_rerun: true,
    });
    const fmClaim2 = ctx.store.claimNextAttempt({
      worker_id: "w-fm-standalone",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu", "fullmag-checkout-provision"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(fmClaim2);
    assert.equal(fmClaim2.lab_run_id, standaloneFm2.run.lab_run_id);
    ctx.store.uploadAttemptArtifact(fmClaim2.attempt_id, {
      worker_id: "w-fm-standalone",
      lease_token: fmClaim2.lease_token,
      lease_generation: fmClaim2.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mx_final: 0.625 }), "utf8").toString("base64"),
    });
    const fmDoneHit = ctx.store.completeWorkerAttempt(fmClaim2.attempt_id, {
      worker_id: "w-fm-standalone",
      lease_token: fmClaim2.lease_token,
      lease_generation: fmClaim2.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      resolved_lane: "fdm_cpu",
      target_execution_id: "fm_standalone_2",
      executed_commit_sha: "e".repeat(40),
      build_identity: {
        git_commit: "e".repeat(40),
        built_at_utc: "2026-12-13T00:00:00.000Z",
        worktree_state: "clean",
        source_snapshot_sha256: "f".repeat(64),
      },
      solver_completed: true,
      solver_duration_ms: 35,
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
      },
      telemetry: makeCompliantTelemetry("fullmag-fdm-cpu-fp64", "fm_standalone_2", false),
    });
    assert.equal(fmDoneHit.run.verdict, "passed");

    assert.ok(
      ctx.store.lookupOracleCache({
        scriptSha256: ctx.scriptSha,
        oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
        gpuArch: "sm_86",
        epilogueVersion: "fmv-epilogue-v2",
        requiredFields: ["mx_final"],
      }),
    );
  } finally {
    ctx.cleanup();
  }
});

test("lookupOracleCache verifies each tracked post-013 artifact at most once without duplicate synchronous disk reads or SHA-256 passes", async () => {
  const ctx = await seedCachedMumax3OracleRun({
    oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
    gpuArch: "sm_86",
    epilogueVersion: "fmv-epilogue-v2",
  });
  try {
    let legacyObsReads = 0;
    let legacySeriesResolves = 0;
    let legacyAttemptArtReads = 0;
    const internalStore = ctx.store as any;
    const origReadObs = internalStore.readOracleObservables.bind(internalStore);
    const origResolveSeries = internalStore.resolveOracleSeriesColumn.bind(internalStore);
    const origReadAttemptArt = internalStore.readAttemptArtifactFile.bind(internalStore);

    internalStore.readOracleObservables = (...args: unknown[]) => {
      legacyObsReads += 1;
      return origReadObs(...args);
    };
    internalStore.resolveOracleSeriesColumn = (...args: unknown[]) => {
      legacySeriesResolves += 1;
      return origResolveSeries(...args);
    };
    internalStore.readAttemptArtifactFile = (...args: unknown[]) => {
      legacyAttemptArtReads += 1;
      return origReadAttemptArt(...args);
    };

    let hit: ReturnType<TestLabStore["lookupOracleCache"]>;
    try {
      hit = ctx.store.lookupOracleCache({
        scriptSha256: ctx.scriptSha,
        oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
        gpuArch: "sm_86",
        epilogueVersion: "fmv-epilogue-v2",
        requiredFields: ["mx_final"],
      });
    } finally {
      internalStore.readOracleObservables = origReadObs;
      internalStore.resolveOracleSeriesColumn = origResolveSeries;
      internalStore.readAttemptArtifactFile = origReadAttemptArt;
    }

    assert.ok(hit);
    assert.equal(
      legacyObsReads,
      0,
      `Post-013 row must verify observables_path directly once without second readOracleObservables pass (got ${legacyObsReads})`,
    );
    assert.equal(
      legacySeriesResolves,
      0,
      `Post-013 row must verify series_path directly once without second resolveOracleSeriesColumn pass (got ${legacySeriesResolves})`,
    );
    assert.equal(
      legacyAttemptArtReads,
      0,
      `Post-013 row must not re-read attempt_artifacts files on disk (got ${legacyAttemptArtReads})`,
    );
  } finally {
    ctx.cleanup();
  }
});
