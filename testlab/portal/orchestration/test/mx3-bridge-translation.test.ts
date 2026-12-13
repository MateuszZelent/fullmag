import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import type { Mx3ValidBridgeOutput } from "@testlab/contracts";
import * as codegen from "../dist/index.js";

const ORCHESTRATION_DIR = fileURLToPath(new URL("..", import.meta.url));
const TESTLAB_ROOT = fileURLToPath(new URL("../../..", import.meta.url));
const STANDALONE_SOLVER_PYTHON_DIR = fileURLToPath(
  new URL("../../../workers/solver/python", import.meta.url),
);
const MONOREPO_ROOT_CANDIDATE = path.resolve(TESTLAB_ROOT, "..");
const HAS_MONOREPO_MX3_BRIDGE = existsSync(
  path.join(
    MONOREPO_ROOT_CANDIDATE,
    "packages/fullmag-py/src/fullmag/importers/mx3/valid_bridge.py",
  ),
);
const EFFECTIVE_REPO_DIR = HAS_MONOREPO_MX3_BRIDGE ? MONOREPO_ROOT_CANDIDATE : TESTLAB_ROOT;

test("translateMx3WithAstBridge invokes local pure-stdlib AST valid_bridge without fabricating Permalloy or alpha=0.02", async () => {
  const translateMx3WithAstBridge = (codegen as Record<string, unknown>)
    .translateMx3WithAstBridge as (
    mx3Source: string,
    opts?: {
      studyName?: string;
      pythonExecutable?: string | null;
      dispatchFastRpc?: (payload: {
        rpc_kind: "translate_mx3";
        mx3_source: string;
        study_name?: string;
      }) => Promise<Mx3ValidBridgeOutput | null>;
    },
  ) => Promise<Mx3ValidBridgeOutput>;

  assert.equal(typeof translateMx3WithAstBridge, "function");

  const mx3 = [
    "SetGridsize(16, 16, 16)",
    "SetCellsize(5e-9, 5e-9, 5e-9)",
    "SetGeom(Cylinder(80e-9, 80e-9))",
    "Msat = 800e3",
    "Aex = 0",
    "m = Uniform(1, 0.1, 0)",
    "Run(5e-11)",
  ].join("\n");

  const res = await translateMx3WithAstBridge(mx3, { studyName: "demagcube_ast" });
  assert.equal(res.translator_source, "fullmag_importer");
  assert.match(res.canonical_python_script, /Cylinder/);
  assert.match(res.canonical_python_script, /disable_exchange/);
  assert.doesNotMatch(res.canonical_python_script, /13e-12|1\.3e-11/);
  assert.match(res.canonical_python_script, /alpha\s*=\s*0\.0/);
  assert.match(res.canonical_python_script, /1\.7595e\+?11\s*\*\s*4e-7\s*\*\s*math\.pi/);
  assert.equal(res.heterogeneous_ms, false);
});

test("translateMx3WithAstBridge falls back to fixed static_analyzer with alpha=0.0, disable_exchange, unconditional gamma, rk45, and STATIC_FALLBACK_UNVERIFIED when Python and fast_rpc are unavailable", async () => {
  const translateMx3WithAstBridge = (codegen as Record<string, unknown>)
    .translateMx3WithAstBridge as (
    mx3Source: string,
    opts?: {
      studyName?: string;
      pythonExecutable?: string | null;
      dispatchFastRpc?: (payload: {
        rpc_kind: "translate_mx3";
        mx3_source: string;
        study_name?: string;
      }) => Promise<Mx3ValidBridgeOutput | null>;
    },
  ) => Promise<Mx3ValidBridgeOutput>;

  assert.equal(typeof translateMx3WithAstBridge, "function");

  const mx3 = [
    "SetGridsize(16, 16, 16)",
    "SetCellsize(5e-9, 5e-9, 5e-9)",
    "Msat = 800e3",
    "Aex = 0",
    "m = uniform(1, 0.1, 0)",
    "Run(5e-11)",
  ].join("\n");

  const fallback = await translateMx3WithAstBridge(mx3, {
    studyName: "offline_preview",
    pythonExecutable: null,
  });

  assert.equal(fallback.translator_source, "static_analyzer");
  assert.match(fallback.canonical_python_script, /\.alpha\s*=\s*0\.0\b/);
  assert.doesNotMatch(fallback.canonical_python_script, /\.alpha\s*=\s*0\.02\b/);
  assert.match(fallback.canonical_python_script, /study\.disable_exchange\(\)/);
  assert.doesNotMatch(fallback.canonical_python_script, /study\.exchange\(\)/);
  assert.doesNotMatch(fallback.canonical_python_script, /13e-12|1\.3e-11/);
  assert.match(
    fallback.canonical_python_script,
    /gamma=1\.7595e11 \* 4e-7 \* math\.pi/,
    "every .mx3 script must receive MuMax3 gamma, not only anisenergy",
  );
  assert.match(fallback.canonical_python_script, /integrator="rk45"/);
  assert.ok(
    fallback.fidelity_diagnostics.some(
      (d) => d.code === "STATIC_FALLBACK_UNVERIFIED" && d.severity === "unsupported",
    ),
    `Expected STATIC_FALLBACK_UNVERIFIED diagnostic, got: ${JSON.stringify(fallback.fidelity_diagnostics)}`,
  );
  assert.equal(fallback.fidelity_status, "blocked_by_fidelity");
});

test("translateMx3WithAstBridge delegates to dispatchFastRpc and generates mx/my/mz_volume_weighted assertions for heterogeneous Ms", async () => {
  const translateMx3WithAstBridge = (codegen as Record<string, unknown>)
    .translateMx3WithAstBridge as (
    mx3Source: string,
    opts?: {
      studyName?: string;
      pythonExecutable?: string | null;
      dispatchFastRpc?: (payload: {
        rpc_kind: "translate_mx3";
        mx3_source: string;
        study_name?: string;
      }) => Promise<Mx3ValidBridgeOutput | null>;
    },
  ) => Promise<Mx3ValidBridgeOutput>;

  const buildAssertionsFromMx3BridgeOutput = (codegen as Record<string, unknown>)
    .buildAssertionsFromMx3BridgeOutput as (
    bridge: Mx3ValidBridgeOutput,
    opts?: { stepId?: string; mode?: "numeric" | "oracle_mumax3" },
  ) => Array<{
    kind: string;
    actual: { artifact: string; field: string };
    baseline?: { source: string; field: string };
    reference?: { field: string };
  }>;

  assert.equal(typeof translateMx3WithAstBridge, "function");
  assert.equal(typeof buildAssertionsFromMx3BridgeOutput, "function");

  let dispatchedPayload: Record<string, unknown> | null = null;
  const mx3Hetero = [
    "SetGridsize(32, 16, 2)",
    "SetCellsize(2e-9, 2e-9, 2e-9)",
    "Msat = 800e3",
    "Aex = 13e-12",
    "DefRegion(1, Layer(1))",
    "Msat.SetRegion(1, 1100e3)",
    "Relax()",
    'ExpectV("m", m.Average(), vector(0.8, 0.2, 0.0), 1e-3)',
  ].join("\n");

  const viaRpc = await translateMx3WithAstBridge(mx3Hetero, {
    studyName: "bilayer_rpc",
    pythonExecutable: null,
    dispatchFastRpc: async (payload) => {
      dispatchedPayload = payload;
      return {
        translator_source: "fullmag_importer",
        canonical_python_script: 'import fullmag as fm\nstudy = fm.study("bilayer_rpc")\n',
        extracted_expects: [
          {
            line: 8,
            label: "m[0]",
            actual_expr: "m.Average()[0]",
            expected_value: 0.8,
            tolerance: 1e-3,
            kind: "vector_component",
            component: "x",
            observable_key: "mx_final",
            unit: "1",
          },
          {
            line: 8,
            label: "m[1]",
            actual_expr: "m.Average()[1]",
            expected_value: 0.2,
            tolerance: 1e-3,
            kind: "vector_component",
            component: "y",
            observable_key: "my_final",
            unit: "1",
          },
          {
            line: 8,
            label: "m[2]",
            actual_expr: "m.Average()[2]",
            expected_value: 0.0,
            tolerance: 1e-3,
            kind: "vector_component",
            component: "z",
            observable_key: "mz_final",
            unit: "1",
          },
        ],
        fidelity_diagnostics: [],
        geometry_summary: { grid_size: [32, 16, 2], cell_size_m: [2e-9, 2e-9, 2e-9], stages_detected: 1 },
        characteristic_lengths_nm: { l_ex_nm: 4.58, delta_w_nm: null },
        heterogeneous_ms: true,
      };
    },
  });

  assert.deepEqual(dispatchedPayload, {
    rpc_kind: "translate_mx3",
    mx3_source: mx3Hetero,
    study_name: "bilayer_rpc",
  });
  assert.equal(viaRpc.translator_source, "fullmag_importer");
  assert.equal(viaRpc.heterogeneous_ms, true);
  assert.deepEqual(
    viaRpc.extracted_expects.map((e) => e.observable_key),
    ["mx_volume_weighted", "my_volume_weighted", "mz_volume_weighted"],
  );

  const numericAssertions = buildAssertionsFromMx3BridgeOutput(viaRpc, {
    stepId: "solve",
    mode: "numeric",
  });
  assert.deepEqual(
    numericAssertions.map((a) => a.actual.field),
    ["mx_volume_weighted", "my_volume_weighted", "mz_volume_weighted"],
  );

  const parityAssertions = buildAssertionsFromMx3BridgeOutput(viaRpc, {
    stepId: "solve",
    mode: "oracle_mumax3",
  });
  assert.deepEqual(
    parityAssertions.map((a) => [a.actual.field, a.baseline?.field]),
    [
      ["mx_volume_weighted", "mx_volume_weighted"],
      ["my_volume_weighted", "my_volume_weighted"],
      ["mz_volume_weighted", "mz_volume_weighted"],
    ],
  );
});

test("provisioner executeFastRpcJob handles rpc_kind=translate_mx3 on stdlib-only host via valid_bridge.py", async () => {
  const provUrl = new URL("../../../adapters/fullmag-provisioner/server.mjs", import.meta.url).href;
  const provMod = (await import(provUrl)) as {
    executeFastRpcJob?: (
      job: Record<string, unknown>,
      ctx: Record<string, unknown>,
    ) => Promise<Mx3ValidBridgeOutput>;
  };

  assert.equal(typeof provMod.executeFastRpcJob, "function");

  const completedCalls: Array<{ route: string; body: Record<string, unknown> }> = [];
  const mx3 = [
    "SetGridsize(16, 16, 2)",
    "SetCellsize(2e-9, 2e-9, 2e-9)",
    "SetGeom(Cylinder(40e-9, 4e-9))",
    "Msat = 800e3",
    "Aex = 0",
    "m = Uniform(1, 0, 0)",
    "Run(1e-11)",
  ].join("\n");

  const result = await provMod.executeFastRpcJob!(
    {
      job_id: "pjob_translate_1",
      lane: "fast_rpc",
      claimed_by: "prov-eos",
      payload: {
        rpc_kind: "translate_mx3",
        mx3_source: mx3,
        study_name: "prov_cyl_study",
      },
    },
    {
      repoDir: EFFECTIVE_REPO_DIR,
      claimedBy: "prov-eos",
      portalRequest: async (route: string, body: Record<string, unknown>) => {
        completedCalls.push({ route, body });
        return { status: 200, data: { ok: true } };
      },
    },
  );

  assert.equal(result.translator_source, "fullmag_importer");
  assert.match(result.canonical_python_script, /prov_cyl_study/);
  assert.match(result.canonical_python_script, /Cylinder/);
  assert.match(result.canonical_python_script, /disable_exchange/);
  assert.equal(completedCalls.length, 1);
  assert.equal(completedCalls[0]!.route, "/api/provisioner/jobs/pjob_translate_1/complete");
  assert.equal(completedCalls[0]!.body.status, "completed");
});

test("translateMx3WithAstBridge maps canonical anisenergy reference.mx3 to clean energy_ratio_R assertion and handles dash-prefixed study_name safely", async () => {
  const anisMx3 = readFileSync(
    new URL(
      "../../../adapters/fullmag-scenarios/anisenergy-parity-convergence/reference.mx3",
      import.meta.url,
    ),
    "utf8",
  );
  const res = await codegen.translateMx3WithAstBridge(anisMx3, { studyName: "--anis-slug" });
  assert.equal(res.translator_source, "fullmag_importer");
  assert.notEqual(res.fidelity_status, "blocked_by_fidelity");
  assert.match(res.canonical_python_script, /fm\.study\(['"]--anis-slug['"]\)/);
  assert.equal(res.extracted_expects.length, 1);
  assert.equal(res.extracted_expects[0]!.observable_key, "energy_ratio_R");
  assert.equal(res.extracted_expects[0]!.unit, "1");
  assert.equal(res.extracted_expects[0]!.comparison_issue, undefined);

  const assertions = codegen.buildAssertionsFromMx3BridgeOutput(res, {
    stepId: "solve",
    mode: "numeric",
  });
  assert.equal(assertions.length, 1);
  assert.equal(assertions[0]!.actual.field, "energy_ratio_R");
});

test("standalone Hub mx3/valid_bridge.py matches monorepo importer byte-for-byte and translates when cwd is portal/orchestration without packages/fullmag-py", async () => {
  const standaloneMx3Dir = path.join(STANDALONE_SOLVER_PYTHON_DIR, "mx3");
  const standaloneBridgePath = path.join(standaloneMx3Dir, "valid_bridge.py");
  assert.ok(existsSync(standaloneBridgePath), `Expected standalone bridge at ${standaloneBridgePath}`);

  if (HAS_MONOREPO_MX3_BRIDGE) {
    const monorepoMx3Dir = path.join(
      MONOREPO_ROOT_CANDIDATE,
      "packages/fullmag-py/src/fullmag/importers/mx3",
    );
    const monorepoPyFiles = readdirSync(monorepoMx3Dir)
      .filter((name) => name.endsWith(".py"))
      .sort();
    const standalonePyFiles = readdirSync(standaloneMx3Dir)
      .filter((name) => name.endsWith(".py"))
      .sort();
    assert.deepEqual(standalonePyFiles, monorepoPyFiles);
    for (const pyFile of monorepoPyFiles) {
      assert.equal(
        Buffer.compare(
          readFileSync(path.join(standaloneMx3Dir, pyFile)),
          readFileSync(path.join(monorepoMx3Dir, pyFile)),
        ),
        0,
        `Standalone testlab/workers/solver/python/mx3/${pyFile} drifted from packages/fullmag-py/src/fullmag/importers/mx3/${pyFile}`,
      );
    }
  }

  const mx3 = [
    "SetGridsize(16, 16, 2)",
    "SetCellsize(2e-9, 2e-9, 2e-9)",
    "Msat = 800e3",
    "Aex = 13e-12",
    "m = Uniform(1, 0, 0)",
    "Run(1e-11)",
  ].join("\n");

  const prevCwd = process.cwd();
  const prevMainRepo = process.env.FULLMAG_MAIN_REPO;
  const isolatedNonMonorepoDir = mkdtempSync(path.join(os.tmpdir(), "fmv-standalone-hub-"));
  try {
    process.chdir(ORCHESTRATION_DIR);
    delete process.env.FULLMAG_MAIN_REPO;

    // 1. Default resolution with cwd = testlab/portal/orchestration (/app/portal/orchestration)
    const fromOrchestrationCwd = await codegen.translateMx3WithAstBridge(mx3, {
      studyName: "cwd_orchestration_check",
    });
    assert.equal(fromOrchestrationCwd.translator_source, "fullmag_importer");
    assert.match(fromOrchestrationCwd.canonical_python_script, /cwd_orchestration_check/);

    // 2. Explicit non-monorepo repoRoot (no packages/fullmag-py) forces standalone workers/solver/python fallback
    const fromStandaloneFallback = await codegen.translateMx3WithAstBridge(mx3, {
      studyName: "standalone_hub_fallback_check",
      repoRoot: isolatedNonMonorepoDir,
    });
    assert.equal(fromStandaloneFallback.translator_source, "fullmag_importer");
    assert.match(fromStandaloneFallback.canonical_python_script, /standalone_hub_fallback_check/);
  } finally {
    process.chdir(prevCwd);
    if (prevMainRepo === undefined) {
      delete process.env.FULLMAG_MAIN_REPO;
    } else {
      process.env.FULLMAG_MAIN_REPO = prevMainRepo;
    }
    rmSync(isolatedNonMonorepoDir, { recursive: true, force: true });
  }
});
