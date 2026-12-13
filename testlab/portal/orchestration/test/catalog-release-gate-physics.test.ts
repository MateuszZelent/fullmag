import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { parseScenarioManifestYaml } from "@testlab/contracts";
import {
  CatalogIntegrityError,
  DEFAULT_WATCH_PATHS_BY_AREA,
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
    "mx3-demagcube",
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

  for (const removedStub of ["mumag-sp4-fdm-cpu", "mumag-sp4-fdm-gpu", "mumag-sp4-fem-cpu"]) {
    assert.equal(
      catalog.scenarios.some((s) => s.scenario_id === removedStub),
      false,
      `Legacy dead stub ${removedStub} must be removed from repo-suites.json`,
    );
  }

  const uiSmoke = catalog.scenarios.find((s) => s.scenario_id === "control-room-workspace-smoke");
  assert.ok(uiSmoke);
  assert.equal(uiSmoke.catalog_tier, "exploratory");
  const uiPurposes = (uiSmoke.purposes ?? []) as string[];
  assert.equal(uiPurposes.includes("pr_gate"), false);
  assert.equal(uiPurposes.includes("release_gate"), false);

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

    const smokeStored = store.getScenario("control-room-workspace-smoke");
    assert.ok(smokeStored);
    assert.equal(smokeStored.catalog_tier, "exploratory");
    assert.notEqual(smokeStored.status, "active");
    assert.equal(smokeStored.active_version_id, null);
    assert.notEqual(smokeStored.latest_version.qualification_status, "qualified");
  });
});
