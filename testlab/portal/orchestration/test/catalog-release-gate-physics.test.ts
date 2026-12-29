import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  resolveAssertionLimits,
  parseScenarioManifestYaml,
  type NumericCloseAssertion,
  type ParityCloseAssertion,
} from "@testlab/contracts";
import { evaluateNumericClose, extractNumericPayloadField } from "@testlab/verification";
import {
  CatalogIntegrityError,
  DEFAULT_WATCH_PATHS_BY_AREA,
  evaluateScenarioFreshness,
  findImpactingFiles,
  loadAndVerifyRepoSuitesCatalog,
  renderVariantPlan,
  solverSpecToLane,
  TestLabStore,
  verifyCatalogEntryFiles,
} from "../dist/index.js";

function withTempStore<T>(fn: (store: InstanceType<typeof TestLabStore>, rootDir: string) => T): T {
  const rootDir = mkdtempSync(path.join(os.tmpdir(), "fmv-t10-catalog-"));
  const store = new TestLabStore({
    dbPath: path.join(rootDir, "fmv.sqlite"),
    artifactsDir: path.join(rootDir, "artifacts"),
  });
  try {
    return fn(store, rootDir);
  } finally {
    store.close();
    rmSync(rootDir, { recursive: true, force: true });
  }
}

test("changes in crates/fullmag-session and unrelated modules do not invalidate fdm or fem solver studies", () => {
  const unrelatedChanges = [
    "crates/fullmag-session/src/store.rs",
    "crates/fullmag-api/src/router_v2/mod.rs",
    "crates/fullmag-build-info/build.rs",
    "apps/control-room/src/app/page.tsx",
    "packages/fullmag-py/src/fullmag/client/session.py",
    "packages/fullmag-py/tests/test_api.py",
  ];
  assert.deepEqual(findImpactingFiles(unrelatedChanges, DEFAULT_WATCH_PATHS_BY_AREA.fdm), []);
  assert.deepEqual(findImpactingFiles(unrelatedChanges, DEFAULT_WATCH_PATHS_BY_AREA.fem), []);

  // Core solver and Python DSL lowering changes MUST still trigger invalidation
  const fdmRelevant = [
    "crates/fullmag-fdm-demag/src/lib.rs",
    "crates/fullmag-engine/src/llg.rs",
    "packages/fullmag-py/src/fullmag/world.py",
    "packages/fullmag-py/src/fullmag/runtime/runner.py",
    "packages/fullmag-py/src/fullmag/importers/mx3/valid_bridge.py",
  ];
  assert.deepEqual(findImpactingFiles(fdmRelevant, DEFAULT_WATCH_PATHS_BY_AREA.fdm), fdmRelevant);

  const femRelevant = [
    "crates/fullmag-fem-sys/build.rs",
    "backends/fem/src/mfem_bridge.cpp",
    "packages/fullmag-py/src/fullmag/meshing/remesh_cli.py",
  ];
  assert.deepEqual(findImpactingFiles(femRelevant, DEFAULT_WATCH_PATHS_BY_AREA.fem), femRelevant);
});

test("rejects declarative catalog stub entries lacking scenario.py or reference sha256", () => {
  assert.equal(typeof verifyCatalogEntryFiles, "function", "Expected verifyCatalogEntryFiles export");

  assert.throws(
    () =>
      verifyCatalogEntryFiles({
        scenario_id: "broken-stub",
        catalog_tier: "release_gate",
        entrypoint: "scenario.py",
      }),
    /CATALOG_MISSING_SCENARIO_PACKAGE/,
  );

  // Tampered reference sha256 on disk must fail closed with CATALOG_REFERENCE_SHA_MISMATCH
  const tmpDir = mkdtempSync(path.join(os.tmpdir(), "fmv-t10-badsha-"));
  try {
    const scDir = path.join(tmpDir, "tampered-ref-study");
    mkdirSync(path.join(scDir, "references"), { recursive: true });
    writeFileSync(path.join(scDir, "scenario.py"), "import fullmag as fm\nstudy = fm.study('tampered')\n", "utf8");
    writeFileSync(
      path.join(scDir, "references", "ref.json"),
      JSON.stringify({ val: 1.0, units: { val: "1" } }),
      "utf8",
    );
    const wrongSha = "f".repeat(64);
    writeFileSync(
      path.join(scDir, "scenario.yaml"),
      [
        "schema_version: testlab/v1",
        "scenario_id: tampered-ref-study",
        "title: Tampered Reference Study",
        "goal: Verify fail-closed sha256 mismatch detection.",
        "mode: solver_headless",
        "entrypoint: scenario.py",
        "target: fullmag-solver",
        "profile: fullmag-solver-cpu",
        "timeout_s: 120",
        "inputs:",
        "  - input_id: ref_data",
        "    path: references/ref.json",
        `    sha256: "${wrongSha}"`,
        "steps:",
        "  - step_id: solve",
        "    action: Run solver",
        "assertions:",
        "  - assertion_id: ok",
        "    step_id: solve",
        "    kind: solver.completed",
        "  - assertion_id: check_val",
        "    step_id: solve",
        "    kind: numeric.close",
        "    actual:",
        "      artifact: observables.json",
        "      field: val",
        "    reference:",
        `      sha256: "${wrongSha}"`,
        "      field: val",
        '    unit: "1"',
        "    atol: 1e-6",
        "    rtol: 0",
        "",
      ].join("\n"),
      "utf8",
    );

    assert.throws(
      () =>
        verifyCatalogEntryFiles(
          {
            scenario_id: "tampered-ref-study",
            catalog_tier: "release_gate",
            mode: "solver_headless",
            execution_adapter: "fullmag_solver",
            entrypoint: "scenario.py",
          },
          { scenariosDir: tmpDir },
        ),
      /CATALOG_REFERENCE_SHA_MISMATCH/,
    );
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }

  // Direct store.syncDeclarativeCatalog must also reject pr_gate / release_gate stubs without entrypoint_source
  withTempStore((store) => {
    assert.throws(
      () =>
        store.syncDeclarativeCatalog([
          {
            scenario_id: "headless-stub-no-entrypoint",
            title: "Headless Stub Without Entrypoint",
            goal: "Must be rejected fail-closed instead of auto-qualifying stub comment.",
            mode: "solver_headless",
            target: "fullmag-solver",
            profile: "fullmag-solver-cpu",
            catalog_tier: "release_gate",
            execution_adapter: "fullmag_solver",
            steps: [{ step_id: "solve", action: "Run stub" }],
            assertions: [
              { assertion_id: "ok", step_id: "solve", kind: "solver.completed" },
              {
                assertion_id: "val",
                step_id: "solve",
                kind: "numeric.close",
                actual: { artifact: "observables.json", field: "mx_final" },
                reference: { field: "mx_final" },
                expected_value: 1,
                unit: "1",
                atol: 0.01,
                rtol: 0,
              },
            ],
          },
        ]),
      /CATALOG_MISSING_SCENARIO_PACKAGE/,
    );
  });
});

test("catalog preflight protects imported .mx3 drafts before registering any gate", () => {
  const flower = loadAndVerifyRepoSuitesCatalog().scenarios.find(
    (entry) => entry.scenario_id === "mx3-demagcube-flower-state",
  )!;
  withTempStore((store, rootDir) => {
    const source = "SetGridSize(2, 2, 2)\nSetCellSize(1e-9, 1e-9, 1e-9)\n";
    const original = store.createScenarioDraft({
      scenario_id: "local-static-tensor",
      title: "Local cube",
      goal: "Keep an imported reference distinct from a catalog study.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      source_kind: "mx3",
      entrypoint_source: "# User script\n",
      steps: [{ step_id: "measure", action: "Measure the demagnetizing field." }],
      assertions: [
        { assertion_id: "solve", kind: "solver.completed", step_id: "measure" },
        { assertion_id: "check", kind: "numeric.close", step_id: "measure",
          actual: { artifact: "observables.json", field: "kxx" }, reference: { field: "kxx" },
          expected_value: -1 / 3, unit: "T", atol: 5e-4, rtol: 0 },
      ],
      package_files: { "reference.mx3": source },
    });

    const sameId = { ...flower, scenario_id: original.scenario_id };
    const refuseConflict = () => {
      assert.throws(
        () => store.syncDeclarativeCatalog([flower, sameId]),
        /CATALOG_IMPORT_CONFLICT.*local-static-tensor/,
      );
      assert.equal(store.getScenario(flower.scenario_id), null);
      assert.deepEqual(store.getScenario(original.scenario_id), original);
    };
    refuseConflict();

    // A forged file on disk must not make an unrelated catalog entry look like a valid export.
    const ref = path.join(rootDir, "artifacts", "packages", original.latest_version.package_sha256, "reference.mx3");
    writeFileSync(ref, sameId.package_files!["reference.mx3"]!);
    refuseConflict();
    writeFileSync(ref, source);

    // A real export may acquire catalog ownership, including across Windows line endings.
    const exported = {
      ...sameId,
      entrypoint_source: "# User script\n",
      package_files: { "reference.mx3": source.replaceAll("\n", "\r\n") },
      steps: original.latest_version.manifest.steps,
      assertions: original.latest_version.manifest.assertions,
    };
    assert.equal(store.syncDeclarativeCatalog([exported]).updated, 1);
    assert.equal(store.getScenario(original.scenario_id)?.catalog_managed, true);
    assert.equal(store.syncDeclarativeCatalog([sameId]).updated, 1);
    assert.deepEqual(store.getVersion(original.latest_version_id), original.latest_version);
  });
});

test("the flower-state gate does not take ownership of the imported static demagcube study", () => {
  const { scenarios } = loadAndVerifyRepoSuitesCatalog();
  assert.ok(!scenarios.some((entry) => entry.scenario_id === "mx3-demagcube"));
  const flower = scenarios.find((entry) => entry.scenario_id === "mx3-demagcube-flower-state");
  assert.equal(flower?.study_family, "magnetostatics_flower");
  assert.equal(flower?.catalog_tier, "release_gate");
});

test("loads all Release Gate v1 4-lane physics scenarios from disk with valid sha256 references and prevents exploratory stub qualification", () => {
  assert.equal(
    typeof loadAndVerifyRepoSuitesCatalog,
    "function",
    "Expected loadAndVerifyRepoSuitesCatalog export",
  );
  const catalog = loadAndVerifyRepoSuitesCatalog();

  const releaseGateIds = [
    "anisenergy-parity-convergence",
    "regional-exchange-spatial-convergence",
    "mx3-demagcube-flower-state",
    "demag-sphere-analytic",
    "mumag-sp4",
  ] as const;

  for (const id of releaseGateIds) {
    const entry = catalog.scenarios.find((s) => s.scenario_id === id);
    assert.ok(entry, `Missing Release Gate v1 scenario: ${id}`);
    assert.equal(entry.catalog_tier, "release_gate");
    assert.ok(
      typeof entry.entrypoint_source === "string" && entry.entrypoint_source.trim().length > 0,
      `Expected non-empty hydrated entrypoint_source for ${id}`,
    );

    const defaultVariants = entry.default_variants as Array<{
      variant_id: string;
      label: string;
      enabled: boolean;
      spec: Parameters<typeof solverSpecToLane>[0];
    }>;
    assert.ok(Array.isArray(defaultVariants) && defaultVariants.length >= 5, `Expected >=5 variants on ${id}`);
    const lanes = new Set(defaultVariants.filter((v) => v.enabled).map((v) => solverSpecToLane(v.spec)));
    for (const requiredLane of ["fdm_cpu", "fdm_gpu", "fem_cpu", "fem_gpu"] as const) {
      assert.ok(lanes.has(requiredLane), `Scenario ${id} missing enabled lane ${requiredLane}`);
    }

    // Verify renderVariantPlan produces 0 blocked simulations across all default variants
    const pkgFiles = (entry.package_files ?? {}) as Record<string, string>;
    const rendered = renderVariantPlan({
      study_py: String(entry.entrypoint_source),
      reference_mx3: pkgFiles["reference.mx3"] ?? null,
      variants: defaultVariants as Parameters<typeof renderVariantPlan>[0]["variants"],
      include_mumax3_oracle: entry.source_kind === "mx3",
      ...(id === "demag-sphere-analytic"
        ? {
            sweep_param_name: "s_k",
            sweep_points: [
              { label: "1.0", value: 1.0 },
              { label: "1.5", value: 1.5 },
              { label: "2.0", value: 2.0 },
            ],
          }
        : {}),
    });
    assert.equal(rendered.blocked_simulations, 0, `Unexpected blocked variants in ${id}`);
  }

  for (const removedStub of [
    "mumag-sp4-fdm-cpu",
    "mumag-sp4-fdm-gpu",
    "mumag-sp4-fem-cpu",
    "control-room-workspace-smoke",
  ]) {
    assert.equal(
      catalog.scenarios.some((s) => s.scenario_id === removedStub),
      false,
      `Legacy dead stub ${removedStub} must be removed from repo-suites.json`,
    );
  }

  const uiPrSmoke = catalog.scenarios.find((s) => s.scenario_id === "fullmag-control-room-smoke");
  assert.ok(uiPrSmoke);
  assert.equal(uiPrSmoke.catalog_tier, "pr_gate");
  assert.deepEqual(uiPrSmoke.purposes, ["smoke", "pr_gate", "regression"]);

  const uiReleaseE2e = catalog.scenarios.find((s) => s.scenario_id === "control-room-workspace-e2e");
  assert.ok(uiReleaseE2e);
  assert.equal(uiReleaseE2e.catalog_tier, "release_gate");
  assert.deepEqual(uiReleaseE2e.purposes, ["regression", "release_gate"]);

  // Sync full catalog into TestLabStore: all release_gate & pr_gate entries become active/qualified,
  // while exploratory without-package entry stays unqualified draft, and re-sync is strictly idempotent.
  withTempStore((store, rootDir) => {
    const entries = [...catalog.scenarios];
    const first = store.syncDeclarativeCatalog(entries);
    assert.equal(first.created, entries.length);

    const second = store.syncDeclarativeCatalog(entries);
    assert.equal(second.created, 0);
    assert.equal(second.updated, 0);
    assert.equal(second.unchanged, entries.length);

    assert.ok(catalog.scenarios_dir, "Expected resolved scenarios_dir");
    for (const id of releaseGateIds) {
      // On-disk scenario.yaml must parse cleanly via @testlab/contracts
      const onDiskYaml = readFileSync(path.join(catalog.scenarios_dir!, id, "scenario.yaml"), "utf8");
      assert.equal(parseScenarioManifestYaml(onDiskYaml).scenario_id, id);

      const sc = store.getScenario(id);
      assert.ok(sc);
      assert.equal(sc.status, "active");
      assert.equal(sc.catalog_tier, "release_gate");
      assert.equal(sc.latest_version.qualification_status, "qualified");
      assert.doesNotMatch(
        store.readVersionPackageFile(sc.latest_version_id, "scenario.py")?.content ?? "",
        /Managed by declarative FullMagValid catalog/,
      );
      // Canonical scenario.yaml persisted in store must parse cleanly
      const parsedManifest = parseScenarioManifestYaml(sc.latest_version.manifest_yaml);
      assert.equal(parsedManifest.scenario_id, id);
    }

    // Verified SHA-256 reference artifacts for demag-sphere-analytic & mumag-sp4 must be registered in artifactsDir
    for (const expectedRefSha of [
      "25b3540ac4e4eaf284e874beaea46ef4ec0c245f068fe4e53b4555f466107962",
      "ce345df4a4326863335b3ae4f00b7f76d2080f5639d1c58a1cae6d14cf45923c",
    ]) {
      assert.equal(
        existsSync(path.join(rootDir, "artifacts", "references", `${expectedRefSha}.json`)),
        true,
        `Expected registered reference artifact ${expectedRefSha}.json`,
      );
    }

    assert.ok(CatalogIntegrityError.prototype instanceof Error);

    for (const [uiId, expectedTier] of [
      ["fullmag-control-room-smoke", "pr_gate"],
      ["control-room-workspace-e2e", "release_gate"],
    ] as const) {
      const uiStored = store.getScenario(uiId);
      assert.ok(uiStored);
      assert.equal(uiStored.catalog_tier, expectedTier);
      assert.equal(uiStored.status, "active");
      assert.equal(uiStored.active_version_id, uiStored.latest_version_id);
      assert.equal(uiStored.latest_version.qualification_status, "qualified");
    }

    // Any exploratory catalog entry lacking an on-disk package must still remain an unqualified draft.
    store.syncDeclarativeCatalog([
      {
        scenario_id: "exploratory-no-package-draft",
        title: "Exploratory Draft Without Package",
        goal: "Ensure exploratory fileless entry never auto-qualifies.",
        mode: "ui",
        ui_scope: "interface_only",
        target: "fullmag-control-room",
        profile: "fullmag-chromium",
        catalog_tier: "exploratory",
        steps: [{ step_id: "open", action: "Open workspace" }],
        assertions: [
          {
            assertion_id: "main_ok",
            step_id: "open",
            kind: "ui.visible",
            locator: { role: "main" },
            expected: true,
          },
        ],
      },
    ]);
    const exploratoryStored = store.getScenario("exploratory-no-package-draft");
    assert.ok(exploratoryStored);
    assert.equal(exploratoryStored.catalog_tier, "exploratory");
    assert.notEqual(exploratoryStored.status, "active");
    assert.equal(exploratoryStored.active_version_id, null);
    assert.notEqual(exploratoryStored.latest_version.qualification_status, "qualified");
  });
});

test("all Release Gate v1 numeric.close and parity.close assertions match scenario.yaml and separate a small deviation from a physics error", () => {
  const catalog = loadAndVerifyRepoSuitesCatalog();
  assert.ok(catalog.scenarios_dir);

  const sampleBaselines: Record<string, number | readonly number[]> = {
    e_demag_final: 3.257e-18,
    e_demag_j: 7.018385351885765e-17,
    e_total_final: 3.422e-18,
    e_ex_final: 1.649e-19,
    mz_final: 0.98965,
    n_demag_rel_err: 0,
    mx_final: -0.958,
    h_demag_vec_apm: [0.0, 0.0, -266666.6666666666],
    t_mx_zero_s: 1.3841947434177254e-10,
  };

  for (const id of ["mx3-demagcube-flower-state", "demag-sphere-analytic", "mumag-sp4"] as const) {
    const entry = catalog.scenarios.find((s) => s.scenario_id === id);
    assert.ok(entry);
    const yamlManifest = parseScenarioManifestYaml(
      readFileSync(path.join(catalog.scenarios_dir!, id, "scenario.yaml"), "utf8"),
    );

    const jsonAssertions = entry.assertions ?? [];
    assert.deepEqual(
      jsonAssertions.map((a) => `${a.assertion_id}:${a.kind}`),
      yamlManifest.assertions.map((a) => `${a.assertion_id}:${a.kind}`),
      `Assertion list mismatch between repo-suites.json and scenario.yaml for ${id}`,
    );

    for (let i = 0; i < jsonAssertions.length; i += 1) {
      const ja = jsonAssertions[i]!;
      const ya = yamlManifest.assertions[i]!;
      if (ja.kind !== "numeric.close" && ja.kind !== "parity.close") continue;
      assert.equal(
        (ja as NumericCloseAssertion | ParityCloseAssertion).norm,
        (ya as NumericCloseAssertion | ParityCloseAssertion).norm,
        `Norm mismatch on ${id}:${ja.assertion_id}`,
      );

      const a = ja as NumericCloseAssertion | ParityCloseAssertion;
      const refField = a.kind === "numeric.close" ? a.reference.field : a.baseline.field;
      const baseVal = sampleBaselines[refField];
      assert.notEqual(baseVal, undefined, `Missing sample baseline for ${id}:${refField}`);

      // Half of the strict budget passes.
      const realisticActual = Array.isArray(baseVal)
        ? baseVal.map((v, idx) => (idx === 2 ? v * 1.002 : 100.0))
        : refField === "t_mx_zero_s"
          ? (baseVal as number) + 0.7e-12
          : refField === "n_demag_rel_err"
            ? 5e-4
            : refField === "mz_final"
              ? (baseVal as number) + 2.5e-4
              : (baseVal as number) * 1.0015;

      const scaleFloor = a.unit === "J" ? 4.211031211131459e-16 : null;
      const passRes = evaluateNumericClose({
        actual: realisticActual,
        reference: baseVal,
        norm: a.norm,
        atol: a.atol,
        rtol: a.rtol,
        toleranceProfile: a.tolerance_profile ?? null,
        scaleFloor,
        actualUnit: a.unit,
        referenceUnit: a.unit,
        expectedUnit: a.unit,
      });
      assert.equal(
        passRes.passed,
        true,
        `Expected a small deviation to pass ${id}:${a.assertion_id}, got ${JSON.stringify(passRes)}`,
      );
      assert.ok(
        typeof passRes.allowedTolerance === "number" && passRes.allowedTolerance > 0,
        `Expected positive allowedTolerance for ${id}:${a.assertion_id}`,
      );

      // An 8% error relative to the value itself (5 ps, or 0.01 in <mz>) fails even with the FEM
      // limits. A tolerance scaled by mu0 Ms^2 V would accept it for the small energies.
      const badActual = Array.isArray(baseVal)
        ? baseVal.map((v, idx) => (idx === 2 ? v * 1.08 : 0.0))
        : refField === "t_mx_zero_s"
          ? (baseVal as number) + 5.0e-12
          : refField === "n_demag_rel_err"
            ? 0.08
            : refField === "mz_final"
              ? (baseVal as number) - 0.01
              : (baseVal as number) * 1.08;
      const fem = resolveAssertionLimits(a, "fem");

      const failRes = evaluateNumericClose({
        actual: badActual,
        reference: baseVal,
        norm: fem.norm,
        atol: fem.atol,
        rtol: fem.rtol,
        toleranceProfile: a.tolerance_profile ?? null,
        scaleFloor,
        actualUnit: a.unit,
        referenceUnit: a.unit,
        expectedUnit: a.unit,
      });
      assert.equal(failRes.passed, false, `Expected out-of-tolerance deviation to fail ${id}:${a.assertion_id}`);
    }
  }
});

test("mumag-sp4 pins UTF-8-safe OVF 2.0 Stage 1 S-state reference and normalizes Stage 2 switching time", () => {
  const catalog = loadAndVerifyRepoSuitesCatalog();
  const sp4 = catalog.scenarios.find((s) => s.scenario_id === "mumag-sp4");
  assert.ok(sp4);

  const sStateAssertion = (sp4.assertions ?? []).find((a) => a.assertion_id === "s_state_field3d");
  assert.ok(sStateAssertion && sStateAssertion.kind === "field3d.close");
  assert.equal(sStateAssertion.stage_id, "stage_1_s_state");
  assert.equal(sStateAssertion.baseline_source, "analytical");

  const ovfInput = (sp4.inputs ?? []).find((inp) => inp.path === "references/sp4_s_state.ovf");
  assert.ok(ovfInput, "Expected references/sp4_s_state.ovf in mumag-sp4 inputs");

  withTempStore((store, rootDir) => {
    store.syncDeclarativeCatalog([...catalog.scenarios]);
    const storedSp4 = store.getScenario("mumag-sp4");
    assert.ok(storedSp4);
    const reference = store.readVersionPackageFile(storedSp4.latest_version_id, "reference.mx3");
    assert.ok(reference);
    const script = reference.content.replace(/\/\/.*$/gm, "");
    // The FP32 reference must leave the torque floor to MuMax3's adaptive Relax().
    assert.doesNotMatch(script, /\bRelaxTorqueThreshold\s*=/i);
    assert.match(script, /\bRelax\(\)[\s\S]*B_ext\s*=[\s\S]*Run\(1e-9\)/i);
    const pkgOvf = store.readVersionPackageFile(
      storedSp4.latest_version_id,
      "references/sp4_s_state.ovf",
    );
    assert.ok(pkgOvf, "Expected references/sp4_s_state.ovf stored in package_files");

    // Simulate worker-common runner.ts:535 UTF-8 staging and verify SHA-256 + fullmagvalid_field3d parsing
    const stagedOvfPath = path.join(rootDir, "staged_sp4_s_state.ovf");
    writeFileSync(stagedOvfPath, pkgOvf.content, "utf8");
    const stagedSha = createHash("sha256").update(readFileSync(stagedOvfPath)).digest("hex");
    assert.equal(stagedSha, ovfInput.sha256);

    const testlabRoot = fileURLToPath(new URL("../../..", import.meta.url));
    const solverPythonDir = fileURLToPath(
      new URL("../../../workers/solver/python", import.meta.url),
    );
    const pyOut = execFileSync(
      "python3",
      [
        "-B",
        "-c",
        [
          "import json, sys, types",
          "from pathlib import Path",
          "from fullmagvalid_field3d import load_ovf2_dataset",
          "ds = load_ovf2_dataset(sys.argv[1])",
          "n = len(ds.values)",
          "mx = sum(v[0] for v in ds.values) / n",
          "my = sum(v[1] for v in ds.values) / n",
          "defect = ds.max_unit_norm_defect()",
          // Also verify mumag-sp4/observables.py shifts Stage 2 time to [0, 1e-9] and extracts Stage 2 t_mx_zero_s
          "import importlib.util",
          "spec = importlib.util.spec_from_file_location('sp4_obs', sys.argv[2])",
          "mod = importlib.util.module_from_spec(spec)",
          "spec.loader.exec_module(mod)",
          "mk_step = lambda t, mx_v, my_v: types.SimpleNamespace(time=t, mx=mx_v, my=my_v, mz=0.0, e_total=1e-18, e_ex=5e-19, e_demag=5e-19, e_ext=0.0)",
          "res = [",
          "  {'stage_id': 'stage_1_s_state', 'steps': [mk_step(0.0, 0.99, 0.1), mk_step(2.4e-9, 0.9666, 0.126)], 'result': types.SimpleNamespace()},",
          "  {'stage_id': 'stage_2_switch_h1', 'steps': [mk_step(0.0, 0.9666, 0.126), mk_step(1.0e-10, 0.30, 0.65), mk_step(1.5e-10, -0.10, 0.75), mk_step(1.0e-9, -0.96, -0.12)], 'result': types.SimpleNamespace()},",
          "]",
          "hook_out = mod.compute_observables(res, {})",
          "print(json.dumps({'grid': ds.grid_nodes, 'mx': mx, 'my': my, 'defect': defect, 'x': hook_out['series']['x'], 't_zero': hook_out['observables']['t_mx_zero_s']}))",
        ].join("\n"),
        stagedOvfPath,
        path.join(catalog.scenarios_dir!, "mumag-sp4", "observables.py"),
      ],
      {
        cwd: testlabRoot,
        env: {
          ...process.env,
          PYTHONPATH: solverPythonDir,
        },
        encoding: "utf8",
      },
    );
    const parsed = JSON.parse(pyOut.trim()) as {
      grid: [number, number, number];
      mx: number;
      my: number;
      defect: number;
      x: number[];
      t_zero: number;
    };
    assert.deepEqual(parsed.grid, [128, 32, 1]);
    assert.ok(Math.abs(parsed.mx - 0.96658) < 0.005, `Unexpected S-state <mx>=${parsed.mx}`);
    assert.ok(Math.abs(parsed.my - 0.126) < 0.005, `Unexpected S-state <my>=${parsed.my}`);
    assert.ok(parsed.defect < 1.0e-5, `Unexpected S-state unit norm defect=${parsed.defect}`);
    assert.deepEqual(parsed.x, [0, 1.0e-10, 1.5e-10, 1.0e-9]);
    // Linear crossing between (1.0e-10, +0.30) and (1.5e-10, -0.10) is 1.375e-10 s (NOT 2.4e-9 + 1.375e-10)
    assert.ok(Math.abs(parsed.t_zero - 1.375e-10) < 1.0e-15);

    // Also verify store.ts fallback t_mx_zero_s extraction subtracts Stage 1 T_relax from stage_boundaries
    // AND previewDraftCriteria resolves multi-unit sp4_reference.json without UNIT_MISMATCH
    store.createScenarioDraft({
      scenario_id: "sp4-fallback-crossing-check",
      title: "SP4 Fallback Multi-Stage Crossing Check",
      goal: "Verify store.ts stage_boundaries T_relax subtraction and multi-unit previewDraftCriteria.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      evidence_tier: "legacy_compat",
      steps: [{ step_id: "solve", action: "Run" }],
      assertions: [
        { assertion_id: "ok", step_id: "solve", kind: "solver.completed" },
        {
          assertion_id: "mx_zero_crossing_nist",
          step_id: "solve",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "t_mx_zero_s" },
          reference: {
            sha256: "ce345df4a4326863335b3ae4f00b7f76d2080f5639d1c58a1cae6d14cf45923c",
            field: "t_mx_zero_s",
          },
          norm: "abs",
          unit: "s",
          atol: 2.5e-11,
          rtol: 0,
        },
      ],
    });
    const enqueued = store.enqueueRun({ scenario_id: "sp4-fallback-crossing-check" });
    const claim = store.claimNextAttempt({
      worker_id: "w-solver-sp4",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu", "fullmag-checkout-provision"],
      environment_ids: [enqueued.run.environment_id],
    });
    assert.ok(claim);
    store.uploadAttemptArtifact(claim.attempt_id, {
      worker_id: "w-solver-sp4",
      lease_token: claim.lease_token,
      lease_generation: claim.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mx_final: -0.96 }), "utf8").toString("base64"),
    });
    store.uploadAttemptArtifact(claim.attempt_id, {
      worker_id: "w-solver-sp4",
      lease_token: claim.lease_token,
      lease_generation: claim.lease_generation,
      relative_path: "series.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({
          x_label: "t",
          x_unit: "s",
          x: [0.0, 2.4e-9, 2.5e-9, 2.55e-9, 3.4e-9],
          channels: {
            mx: { unit: "1", values: [0.99, 0.9666, 0.3, -0.1, -0.96] },
          },
          stage_boundaries: [
            { stage_id: "stage_1_s_state", start: { time: 0.0 }, end: { time: 2.4e-9 } },
            { stage_id: "stage_2_switch_h1", start: { time: 0.0 }, end: { time: 1.0e-9 } },
          ],
        }),
        "utf8",
      ).toString("base64"),
    });
    const doneRun = store.completeWorkerAttempt(claim.attempt_id, {
      worker_id: "w-solver-sp4",
      lease_token: claim.lease_token,
      lease_generation: claim.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-solver-cpu",
      target_execution_id: "fm_run_sp4_fallback",
      solver_completed: true,
      solver_duration_ms: 25,
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
      },
      telemetry: {
        target_execution_id: "fm_run_sp4_fallback",
        requested_profile: "fullmag-solver-cpu",
        resolved_profile: "fullmag-solver-cpu",
        telemetry_profile_version: "telemetry/v1-cpu",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.05,
        cpu_avg_pct: 30,
        cpu_peak_pct: 45,
        ram_peak_bytes: 32_000_000,
        gpu_device_id: null,
        gpu_driver_version: null,
        gpu_avg_util_pct: null,
        gpu_peak_util_pct: null,
        vram_peak_bytes: null,
        telemetry_jsonl_path: null,
        telemetry_jsonl_sha256: null,
      },
    });
    assert.equal(doneRun.run.verdict, "passed");
    const crossingEv = doneRun.run.attempts[0]?.evidence.find(
      (ev) => ev.assertion_id === "mx_zero_crossing_nist",
    );
    assert.ok(crossingEv);
    assert.equal(crossingEv.passed, true);

    const preview = store.evaluateDraftCriteria("sp4-fallback-crossing-check", {
      lab_run_id: enqueued.run.lab_run_id,
      assertions: [
        {
          assertion_id: "mx_zero_crossing_nist",
          step_id: "solve",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "t_mx_zero_s" },
          reference: {
            sha256: "ce345df4a4326863335b3ae4f00b7f76d2080f5639d1c58a1cae6d14cf45923c",
            field: "t_mx_zero_s",
          },
          norm: "abs",
          unit: "s",
          atol: 2.5e-11,
          rtol: 0,
        },
      ],
    });
    assert.equal(preview.would_pass, true, `Expected previewDraftCriteria would_pass=true, got ${JSON.stringify(preview)}`);
  });
});

test("demag-sphere-analytic scales body-only fem-cpu-fk across s_k and excises FDM staircase boundary shell", () => {
  const catalog = loadAndVerifyRepoSuitesCatalog();
  assert.ok(catalog.scenarios_dir);
  const sphere = catalog.scenarios.find((s) => s.scenario_id === "demag-sphere-analytic");
  assert.ok(sphere);

  const rendered = renderVariantPlan({
    study_py: String(sphere.entrypoint_source),
    variants: [...(sphere.default_variants ?? [])],
    include_mumax3_oracle: false,
    sweep_param_name: "s_k",
    sweep_points: [
      { label: "1.0", value: 1.0 },
      { label: "1.5", value: 1.5 },
      { label: "2.0", value: 2.0 },
    ],
  });
  assert.equal(rendered.blocked_simulations, 0);
  assert.deepEqual(sphere.default_sweep?.points.map((point) => point.value), [1, 1.2, 1.5, 2]);

  for (const femVariantId of ["fem-cpu-robin", "fem-cpu-fk", "fem-gpu-robin"]) {
    const scripts = rendered.jobs.filter((sim) => sim.variant_id === femVariantId);
    assert.equal(scripts.length, 3, `Expected 3 sweep scripts for ${femVariantId}`);
    const hMaxValues = scripts.map((sim) => {
      const m = /sphere\.mesh\([\s\S]*?maximum_element_size\s*=\s*([0-9.eE+-]+)/.exec(
        sim.effective_script,
      );
      assert.ok(m, `Expected sphere.mesh(maximum_element_size=...) in ${femVariantId}`);
      return Number(m[1]);
    });
    assert.ok(
      hMaxValues[0]! > hMaxValues[1]! && hMaxValues[1]! > hMaxValues[2]!,
      `Expected strictly decreasing maximum_element_size across s_k for ${femVariantId}, got ${JSON.stringify(hMaxValues)}`,
    );
  }

  // Verify observables.py excises O(1) FDM staircase boundary anomalies on r in [0.85 R, R]
  // while preserving p >= 1.95 second-order interior convergence across h = 5 nm, 3.33 nm, 2.5 nm
  const testlabRoot = fileURLToPath(new URL("../../..", import.meta.url));
  const tmpSphereRoot = mkdtempSync(path.join(os.tmpdir(), "fmv-t10-sphere-obs-"));
  try {
    const pyOut = execFileSync(
      "python3",
      [
        "-B",
        "-c",
        [
          "import importlib.util, json, math, struct, sys, types",
          "from pathlib import Path",
          "spec = importlib.util.spec_from_file_location('sphere_obs', sys.argv[1])",
          "mod = importlib.util.module_from_spec(spec)",
          "spec.loader.exec_module(mod)",
          "base_dir = Path(sys.argv[2])",
          "R = 50.0e-9",
          "MS = 800.0e3",
          "MU0 = 4.0e-7 * math.pi",
          "exact_hz = -MS / 3.0",
          "exact_v = (4.0 / 3.0) * math.pi * (R ** 3)",
          "exact_e = (1.0 / 6.0) * MU0 * (MS ** 2) * exact_v",
          "errs = []",
          "for idx, n in enumerate((20, 30, 40)):",
          "    h = (2.0 * R) / n",
          "    run_dir = base_dir / f'run_{idx}'",
          "    zdir = run_dir / 'fields' / 'H_demag.zarr'",
          "    zdir.mkdir(parents=True, exist_ok=True)",
          "    mask = []",
          "    hx, hy, hz = [], [], []",
          "    for iz in range(n):",
          "        z = -R + (iz + 0.5) * h",
          "        for iy in range(n):",
          "            y = -R + (iy + 0.5) * h",
          "            for ix in range(n):",
          "                x = -R + (ix + 0.5) * h",
          "                r = math.sqrt(x*x + y*y + z*z)",
          "                inside = r <= R",
          "                mask.append(inside)",
          "                if not inside:",
          "                    hx.append(0.0); hy.append(0.0); hz.append(0.0)",
          "                elif r > 0.82 * R:",
          "                    # Un-smoothed O(1) staircase boundary anomaly (independent of h)",
          "                    hx.append(0.0); hy.append(0.0); hz.append(exact_hz * 1.35)",
          "                else:",
          "                    # Clean O(h^2) interior discretization error",
          "                    err = 0.04 * ((h / (5.0e-9)) ** 2)",
          "                    hx.append(0.0); hy.append(0.0); hz.append(exact_hz * (1.0 + err))",
          "    cnt = n * n * n",
          "    (run_dir / 'metadata.json').write_text(json.dumps({",
          "        'artifact_layout': {'backend': 'fdm', 'origin_m': [-R, -R, -R], 'grid_cells': [n, n, n], 'cell_size': [h, h, h], 'active_mask': mask},",
          "        'execution_plan': {'backend_plan': {'kind': 'fdm', 'grid': {'cells': [n, n, n]}, 'cell_size': [h, h, h]}},",
          "    }), encoding='utf-8')",
          "    (zdir / '.zarray').write_text(json.dumps({'dtype': '<f8', 'shape': [1, 3, n, n, n]}), encoding='utf-8')",
          "    (zdir / '0.0.0').write_bytes(struct.pack(f'<{3*cnt}d', *(hx + hy + hz)))",
          "    res = [{'result': types.SimpleNamespace(output_dir=str(run_dir)), 'steps': [types.SimpleNamespace(e_demag=exact_e)]}]",
          "    out = mod.compute_observables(res, {'MU0': MU0, 'RADIUS': R, 'MS': MS})",
          "    errs.append(out['observables']['h_demag_rel_l2_err'])",
          "p_tail = math.log(errs[1] / errs[2]) / math.log((100e-9 / 30) / (100e-9 / 40))",
          "print(json.dumps({'errs': errs, 'p_tail': p_tail}))",
        ].join("\n"),
        path.join(catalog.scenarios_dir!, "demag-sphere-analytic", "observables.py"),
        tmpSphereRoot,
      ],
      { cwd: testlabRoot, encoding: "utf8" },
    );
    const parsed = JSON.parse(pyOut.trim()) as { errs: number[]; p_tail: number };
    assert.ok(
      parsed.errs[0]! > parsed.errs[1]! && parsed.errs[1]! > parsed.errs[2]!,
      `Expected monotonically decreasing interior h_demag_rel_l2_err, got ${JSON.stringify(parsed)}`,
    );
    assert.ok(
      parsed.p_tail >= 1.9,
      `Expected interior convergence order p >= 1.9 despite staircase shell, got p=${parsed.p_tail}`,
    );
  } finally {
    rmSync(tmpSphereRoot, { recursive: true, force: true });
  }

  // Also verify top-level physics DSL modules trigger fdm & fem watch_paths while live/workspace do not
  const topLevelPhysicsDsl = [
    "packages/fullmag-py/src/fullmag/shapes.py",
    "packages/fullmag-py/src/fullmag/select.py",
    "packages/fullmag-py/src/fullmag/fields.py",
    "packages/fullmag-py/src/fullmag/couplings.py",
    "packages/fullmag-py/src/fullmag/units.py",
  ];
  assert.deepEqual(findImpactingFiles(topLevelPhysicsDsl, DEFAULT_WATCH_PATHS_BY_AREA.fdm), topLevelPhysicsDsl);
  assert.deepEqual(findImpactingFiles(topLevelPhysicsDsl, DEFAULT_WATCH_PATHS_BY_AREA.fem), topLevelPhysicsDsl);
  assert.deepEqual(
    findImpactingFiles(
      ["packages/fullmag-py/src/fullmag/workspace.py", "packages/fullmag-py/src/fullmag/live/stream.py"],
      DEFAULT_WATCH_PATHS_BY_AREA.fdm,
    ),
    [],
  );

  // Verify extractNumericPayloadField handles multi-unit reference JSON smoothly
  const sphereRefJson = JSON.parse(
    readFileSync(
      path.join(catalog.scenarios_dir!, "demag-sphere-analytic", "references", "analytic_sphere.json"),
      "utf8",
    ),
  ) as unknown;
  assert.deepEqual(extractNumericPayloadField(sphereRefJson, "e_demag_j"), {
    value: 7.018385351885765e-17,
    unit: "J",
  });
});

test("mumag-sp4 comparison campaign passes MuMax3 Oracle and Fullmag runs end-to-end and impact.ts bounds multi-brace patterns", () => {
  const catalog = loadAndVerifyRepoSuitesCatalog();
  withTempStore((store) => {
    store.syncDeclarativeCatalog([...catalog.scenarios]);

    const commitSha = "d".repeat(40);
    const campaign = store.createComparisonCampaign("mumag-sp4", {
      include_mumax3_oracle: true,
      target_commit: commitSha,
      force_rerun: true,
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fdm-cpu-fp64",
            label: "FDM CPU FP64",
            discretization: "fdm",
            device: "cpu",
            precision: "double",
            execution_mode: "strict",
            integrator: "rk45",
          },
        },
      ],
    });

    const tGrid = Array.from({ length: 21 }, (_, k) => k * 5.0e-11);
    const mxOracle = tGrid.map((t) => Math.cos((Math.PI * t) / 2.768e-10));
    const myOracle = tGrid.map((t) => 0.73 * Math.sin((Math.PI * t) / 2.768e-10));

    // 1. Complete mandatory MuMax3 Oracle run (produces observables.json, series.json, final_m.ovf — NO field3d_comparison.json)
    const oracleClaim = store.claimNextAttempt({
      worker_id: "w-mumax3-sp4",
      worker_type: "runner-solver",
      capabilities: ["python3", "gpu", "mumax3", "nvidia-telemetry"],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.ok(oracleClaim, "Expected MuMax3 Oracle attempt for mumag-sp4 campaign");
    assert.equal(oracleClaim.timeout_s, 86_400);
    assert.equal(parseScenarioManifestYaml(readFileSync(
      path.join(catalog.scenarios_dir!, "mumag-sp4", "scenario.yaml"), "utf8",
    )).timeout_s, oracleClaim.timeout_s);
    store.uploadAttemptArtifact(oracleClaim.attempt_id, {
      worker_id: "w-mumax3-sp4",
      lease_token: oracleClaim.lease_token,
      lease_generation: oracleClaim.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({ mx_final: mxOracle[mxOracle.length - 1], my_final: myOracle[myOracle.length - 1] }),
        "utf8",
      ).toString("base64"),
    });
    store.uploadAttemptArtifact(oracleClaim.attempt_id, {
      worker_id: "w-mumax3-sp4",
      lease_token: oracleClaim.lease_token,
      lease_generation: oracleClaim.lease_generation,
      relative_path: "series.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({
          x_label: "t",
          x_unit: "s",
          x: tGrid,
          channels: {
            mx: { unit: "1", values: mxOracle },
            my: { unit: "1", values: myOracle },
          },
        }),
        "utf8",
      ).toString("base64"),
    });
    store.uploadAttemptArtifact(oracleClaim.attempt_id, {
      worker_id: "w-mumax3-sp4",
      lease_token: oracleClaim.lease_token,
      lease_generation: oracleClaim.lease_generation,
      relative_path: "final_m.ovf",
      content_type: "application/octet-stream",
      content_base64: Buffer.from("# OOMMF OVF 2.0\n# terminal switched OVF\n", "utf8").toString("base64"),
    });
    const oracleDone = store.completeAttempt(oracleClaim.attempt_id, {
      worker_id: "w-mumax3-sp4",
      lease_token: oracleClaim.lease_token,
      lease_generation: oracleClaim.lease_generation,
      status: "completed",
      resolved_profile: "mumax3-cuda-fp32",
      target_execution_id: "mumax3-sp4-exec-1",
      solver_completed: true,
      solver_duration_ms: 250,
      telemetry: {
        target_execution_id: "mumax3-sp4-exec-1",
        requested_profile: "mumax3-cuda-fp32",
        resolved_profile: "mumax3-cuda-fp32",
        telemetry_profile_version: "telemetry/v1-gpu",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.2,
        cpu_avg_pct: 25,
        cpu_peak_pct: 40,
        ram_peak_bytes: 128 * 1024 * 1024,
        gpu_device_id: "GPU-0",
        gpu_driver_version: "560.0",
        gpu_avg_util_pct: 75,
        gpu_peak_util_pct: 90,
        vram_peak_bytes: 256 * 1024 * 1024,
        telemetry_jsonl_path: null,
        telemetry_jsonl_sha256: null,
      },
      resolved_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        oracle_version: "mumax3.10",
        gpu_name: "RTX 4090",
      },
      fidelity_status: "verified",
    });
    assert.equal(
      oracleDone.verdict,
      "passed",
      `Expected MuMax3 Oracle run verdict=passed, got ${oracleDone.verdict} (${JSON.stringify(oracleDone.attempts[0]?.result?.verification_reasons)})`,
    );

    // 2. Complete Fullmag fdm-cpu-fp64 variant run (uploads observables.json, series.json, AND field3d_comparison.json)
    const fmClaim = store.claimNextAttempt({
      worker_id: "w-fm-cpu-sp4",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu", "fullmag-checkout-provision"],
      environment_ids: ["env-fullmag-solver", "env-fullmag-solver-gpu"],
    });
    assert.ok(fmClaim, "Expected Fullmag fdm-cpu-fp64 attempt for mumag-sp4 campaign");
    assert.equal(fmClaim.timeout_s, oracleClaim.timeout_s);
    store.uploadAttemptArtifact(fmClaim.attempt_id, {
      worker_id: "w-fm-cpu-sp4",
      lease_token: fmClaim.lease_token,
      lease_generation: fmClaim.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({
          t_mx_zero_s: 1.384e-10,
          mx_final: mxOracle[mxOracle.length - 1],
          my_final: myOracle[myOracle.length - 1],
        }),
        "utf8",
      ).toString("base64"),
    });
    store.uploadAttemptArtifact(fmClaim.attempt_id, {
      worker_id: "w-fm-cpu-sp4",
      lease_token: fmClaim.lease_token,
      lease_generation: fmClaim.lease_generation,
      relative_path: "series.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({
          x_label: "t",
          x_unit: "s",
          x: tGrid,
          channels: {
            mx: { unit: "1", values: mxOracle.map((v) => v * 0.998) },
            my: { unit: "1", values: myOracle.map((v) => v * 0.998) },
          },
        }),
        "utf8",
      ).toString("base64"),
    });
    store.uploadAttemptArtifact(fmClaim.attempt_id, {
      worker_id: "w-fm-cpu-sp4",
      lease_token: fmClaim.lease_token,
      lease_generation: fmClaim.lease_generation,
      relative_path: "field3d_comparison.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({
          quantity: "m",
          invariance: "none",
          interior_margin_cells: 1,
          rel_l2_global: 0.004,
          linf_global: 0.012,
          rel_l2_interior: 0.003,
          linf_interior: 0.009,
          rel_l2_boundary: 0.008,
          linf_boundary: 0.012,
          core_shift_nm: 0.0,
          skyrmion_charge_q: 0.0,
          skyrmion_charge_ref: 0.0,
          skyrmion_charge_err: 0.0,
          max_unit_norm_defect: 1.0e-12,
          volume_overlap_ratio: 1.0,
          assertions: {
            s_state_field3d: {
              quantity: "m",
              invariance: "none",
              interior_margin_cells: 1,
              rel_l2_global: 0.004,
              linf_global: 0.012,
              rel_l2_interior: 0.003,
              linf_interior: 0.009,
              rel_l2_boundary: 0.008,
              linf_boundary: 0.012,
              core_shift_nm: 0.0,
              skyrmion_charge_q: 0.0,
              skyrmion_charge_ref: 0.0,
              skyrmion_charge_err: 0.0,
              max_unit_norm_defect: 1.0e-12,
              volume_overlap_ratio: 1.0,
            },
          },
        }),
        "utf8",
      ).toString("base64"),
    });
    const fmDone = store.completeAttempt(fmClaim.attempt_id, {
      worker_id: "w-fm-cpu-sp4",
      lease_token: fmClaim.lease_token,
      lease_generation: fmClaim.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      executed_commit_sha: commitSha,
      target_execution_id: "fm-sp4-cpu-1",
      solver_completed: true,
      solver_duration_ms: 420,
      resolved_lane: "fdm_cpu",
      build_identity: {
        built_at_utc: "2026-12-13T08:00:00Z",
        git_commit: commitSha,
        worktree_state: "clean",
        source_snapshot_sha256: "f".repeat(64),
      },
      telemetry: {
        target_execution_id: "fm-sp4-cpu-1",
        requested_profile: "fullmag-fdm-cpu-fp64",
        resolved_profile: "fullmag-fdm-cpu-fp64",
        telemetry_profile_version: "telemetry/v1-cpu",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.4,
        cpu_avg_pct: 85,
        cpu_peak_pct: 95,
        ram_peak_bytes: 128 * 1024 * 1024,
        gpu_device_id: null,
        gpu_driver_version: null,
        gpu_avg_util_pct: null,
        gpu_peak_util_pct: null,
        vram_peak_bytes: null,
        telemetry_jsonl_path: null,
        telemetry_jsonl_sha256: null,
      },
      resolved_solver_spec: {
        engine: "fullmag",
        variant_id: "fdm-cpu-fp64",
        label: "FDM CPU FP64",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
        execution_mode: "strict",
        integrator: "rk45",
      },
      stages_provenance: [
        {
          stage_index: 1,
          stage_id: "stage_1_s_state",
          study_kind: "Relaxation",
          discretization: "fdm",
          device: "cpu",
          precision: "double",
          execution_mode: "strict",
          integrator: "rk45",
          fallback_occurred: false,
          gpu_uuid: null,
        },
        {
          stage_index: 2,
          stage_id: "stage_2_switch_h1",
          study_kind: "TimeEvolution",
          discretization: "fdm",
          device: "cpu",
          precision: "double",
          execution_mode: "strict",
          integrator: "rk45",
          fallback_occurred: false,
          gpu_uuid: null,
        },
      ],
      fidelity_status: "verified",
    });
    assert.equal(
      fmDone.verdict,
      "passed",
      `Expected Fullmag fdm-cpu-fp64 run verdict=passed, got ${fmDone.verdict} (${JSON.stringify(fmDone.attempts[0]?.result?.verification_reasons)})`,
    );
    assert.equal(fmDone.physics_verdict, "passed");

    const updatedCampaign = store.getCampaignDetail(campaign.campaign_id);
    assert.ok(updatedCampaign);
    assert.equal(updatedCampaign.status, "completed");
    const aggNode = updatedCampaign.nodes.find((n) => n.kind === "aggregation");
    assert.equal(
      aggNode?.physics_verdict,
      "passed",
      `Expected campaign aggregation physics_verdict=passed, got ${JSON.stringify(aggNode)}`,
    );
  });

  // Normal 2-group brace expansion (2 * 2 = 4 <= 32) expands cleanly, while pathological 25-group
  // brace pattern (2^25 = 33.5M naive combinations) stays O(1) bounded (< 20 ms)
  assert.deepEqual(
    findImpactingFiles(["docs/b/d.md", "docs/c/d.md"], ["docs/{a,b}/{c,d}.md"]),
    ["docs/b/d.md"],
  );
  const pathologicalPattern = `docs/${"{a,b}".repeat(25)}/readme.md`;
  const t0 = performance.now();
  const res = findImpactingFiles(["docs/other/readme.md"], [pathologicalPattern]);
  const elapsedMs = performance.now() - t0;
  assert.deepEqual(res, []);
  assert.ok(
    elapsedMs < 20,
    `Expected bounded brace expansion (< 20 ms) on 25-brace pattern, took ${elapsedMs.toFixed(1)} ms`,
  );
});

test("marks all 5 release_gate physics scenarios as needs_rerun on fullmag-mesh, fullmag-py-core, and DSL module changes", () => {
  const femMeshAndBridgeChanges = [
    "crates/fullmag-mesh/src/lib.rs",
    "crates/fullmag-py-core/src/lib.rs",
    "packages/fullmag-py/src/fullmag/_core.py",
    "packages/fullmag-py/src/fullmag/shapes.py",
    "packages/fullmag-py/src/fullmag/world/builder.py",
  ];
  assert.deepEqual(
    findImpactingFiles(femMeshAndBridgeChanges, DEFAULT_WATCH_PATHS_BY_AREA.fem),
    femMeshAndBridgeChanges,
  );
  const fdmBridgeChanges = femMeshAndBridgeChanges.slice(1);
  assert.deepEqual(
    findImpactingFiles(fdmBridgeChanges, DEFAULT_WATCH_PATHS_BY_AREA.fdm),
    fdmBridgeChanges,
  );

  const catalog = loadAndVerifyRepoSuitesCatalog();
  const releaseGateIds = [
    "anisenergy-parity-convergence",
    "regional-exchange-spatial-convergence",
    "mx3-demagcube-flower-state",
    "demag-sphere-analytic",
    "mumag-sp4",
  ] as const;

  const baseSha = "1".repeat(40);
  const headSha = "2".repeat(40);
  for (const id of releaseGateIds) {
    const entry = catalog.scenarios.find((s) => s.scenario_id === id);
    assert.ok(entry, `Missing release_gate scenario ${id}`);
    for (const changedFile of femMeshAndBridgeChanges) {
      const freshness = evaluateScenarioFreshness({
        scenario_id: id,
        product_area: (entry.product_area ?? "fem") as Parameters<typeof evaluateScenarioFreshness>[0]["product_area"],
        watch_paths: entry.watch_paths ?? null,
        active_version_id: "ver_1",
        ref_name: "master",
        remote_head_sha: headSha,
        remote_head_date: "2026-12-13T09:00:00Z",
        last_verified_run: {
          lab_run_id: "run_1",
          verdict: "passed",
          executed_commit_sha: baseSha,
          version_id: "ver_1",
          created_at: "2026-12-13T08:00:00Z",
        },
        commit_diff: {
          base_sha: baseSha,
          head_sha: headSha,
          status: "ahead",
          ahead_by: 1,
          behind_by: 0,
          changed_files: [changedFile],
          source: "provisioner_git",
          synced_at: "2026-12-13T09:00:00Z",
        },
      });
      assert.equal(
        freshness.status,
        "needs_rerun",
        `Expected ${id} to be needs_rerun when ${changedFile} changes, got ${freshness.status}`,
      );
      assert.deepEqual(freshness.impacting_files, [changedFile]);
    }
  }
});

test("verifyCatalogEntryFiles rejects assertion-list drift between catalog entry and scenario.yaml", () => {
  const tmpDir = mkdtempSync(path.join(os.tmpdir(), "fmv-assertion-drift-"));
  try {
    const scDir = path.join(tmpDir, "drift-study");
    mkdirSync(scDir, { recursive: true });
    writeFileSync(
      path.join(scDir, "scenario.py"),
      "import fullmag as fm\nstudy = fm.study('drift')\n",
      "utf8",
    );
    writeFileSync(
      path.join(scDir, "scenario.yaml"),
      [
        "schema_version: testlab/v1",
        "scenario_id: drift-study",
        "title: Assertion Drift Study",
        "goal: Detect assertion drift between repo-suites.json and scenario.yaml.",
        "mode: solver_headless",
        "entrypoint: scenario.py",
        "target: fullmag-solver",
        "profile: fullmag-solver-cpu",
        "timeout_s: 120",
        "steps:",
        "  - step_id: solve",
        "    action: Run solver",
        "assertions:",
        "  - assertion_id: solver_ok",
        "    step_id: solve",
        "    kind: solver.completed",
        "  - assertion_id: mx_gate",
        "    step_id: solve",
        "    kind: numeric.close",
        "    actual:",
        "      artifact: observables.json",
        "      field: mx_final",
        "    reference:",
        "      field: mx_final",
        "    expected_value: 1",
        '    unit: "1"',
        "    atol: 0.01",
        "    rtol: 0",
        "",
      ].join("\n"),
      "utf8",
    );

    assert.throws(
      () =>
        verifyCatalogEntryFiles(
          {
            scenario_id: "drift-study",
            catalog_tier: "release_gate",
            mode: "solver_headless",
            execution_adapter: "fullmag_solver",
            entrypoint: "scenario.py",
            assertions: [
              { assertion_id: "solver_ok", step_id: "solve", kind: "solver.completed" },
            ],
          },
          { scenariosDir: tmpDir },
        ),
      CatalogIntegrityError,
    );
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }
});
