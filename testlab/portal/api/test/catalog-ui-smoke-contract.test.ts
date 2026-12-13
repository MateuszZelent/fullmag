import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import YAML from "yaml";

import {
  parseScenarioManifestYaml,
  validateUiStagesManifest,
  type ScenarioAssertion,
  type UiActionSpec,
  type UiStageSpec,
} from "@testlab/contracts";
import {
  CatalogIntegrityError,
  loadAndVerifyRepoSuitesCatalog,
  TestLabStore,
  verifyCatalogEntryFiles,
} from "@testlab/orchestration";
import { compileUiStagesToPlaywrightSpec } from "@testlab/playwright/compiler";

test("every mode='ui' entry in repo-suites.json has real scenario.yaml, byte-synced scenario.spec.ts, on-disk ui_seed fixtures, and Guardian matrix coverage", () => {
  const repoSuitesUrl = new URL("../../../catalog/repo-suites.json", import.meta.url);
  const catalog = JSON.parse(readFileSync(repoSuitesUrl, "utf8")) as {
    scenarios: Array<Record<string, unknown>>;
  };

  assert.equal(
    catalog.scenarios.some((s) => s.scenario_id === "control-room-workspace-smoke"),
    false,
    "Fileless stub control-room-workspace-smoke must be replaced in repo-suites.json",
  );

  const uiEntries = catalog.scenarios.filter((s) => s.mode === "ui");
  assert.ok(uiEntries.length >= 2, `Expected >= 2 mode='ui' entries, found ${uiEntries.length}`);

  const smokeEntry = uiEntries.find((s) => s.scenario_id === "fullmag-control-room-smoke");
  assert.ok(smokeEntry, "Expected canonical pr_gate UI package fullmag-control-room-smoke");
  assert.equal(smokeEntry.ui_scope, "interface_only");
  assert.equal(smokeEntry.catalog_tier, "pr_gate");
  assert.equal(smokeEntry.webgl_profile, "swiftshader");
  assert.deepEqual(smokeEntry.purposes, ["smoke", "pr_gate", "regression"]);

  const e2eEntry = uiEntries.find((s) => s.scenario_id === "control-room-workspace-e2e");
  assert.ok(e2eEntry, "Expected canonical release_gate UI package control-room-workspace-e2e");
  assert.equal(e2eEntry.ui_scope, "interface_and_solver");
  assert.equal(e2eEntry.catalog_tier, "release_gate");
  assert.equal(e2eEntry.webgl_profile, "swiftshader");
  assert.deepEqual(e2eEntry.purposes, ["regression", "release_gate"]);

  for (const entry of uiEntries) {
    const scenarioId = String(entry.scenario_id);
    const dir = new URL(`../../../adapters/fullmag-scenarios/${scenarioId}/`, import.meta.url);
    const yamlUrl = new URL("scenario.yaml", dir);
    const specUrl = new URL("scenario.spec.ts", dir);

    assert.equal(existsSync(yamlUrl), true, `Missing scenario.yaml for ${scenarioId}`);
    assert.equal(existsSync(specUrl), true, `Missing scenario.spec.ts for ${scenarioId}`);

    const rawYaml = readFileSync(yamlUrl, "utf8");
    const manifest = YAML.parse(rawYaml) as Record<string, unknown>;
    const parsedManifest = parseScenarioManifestYaml(rawYaml);
    assert.equal(parsedManifest.scenario_id, scenarioId);

    const validation = validateUiStagesManifest(manifest);
    assert.equal(validation.ok, true, `${scenarioId}: ${JSON.stringify(validation.errors)}`);
    assert.ok(
      Array.isArray(validation.ui_stages) && validation.ui_stages.length > 0,
      `Expected non-empty ui_stages[] in ${scenarioId}`,
    );
    assert.ok(validation.ui_seed, `Expected ui_seed in ${scenarioId}`);
    assert.ok(validation.ui_guardian_policy, `Expected ui_guardian_policy in ${scenarioId}`);

    if (validation.ui_seed.kind === "python_script") {
      const seedUrl = new URL(validation.ui_seed.script_path, dir);
      assert.equal(
        existsSync(seedUrl),
        true,
        `Missing ui_seed.script_path '${validation.ui_seed.script_path}' for ${scenarioId}`,
      );
      const seedPy = readFileSync(seedUrl, "utf8");
      assert.ok(seedPy.trim().length > 0, `Empty ui_seed Python script for ${scenarioId}`);
      assert.match(seedPy, /import fullmag as fm/);
    } else if (validation.ui_seed.kind === "fms_archive") {
      const archiveUrl = new URL(validation.ui_seed.archive_path, dir);
      assert.equal(
        existsSync(archiveUrl),
        true,
        `Missing ui_seed.archive_path '${validation.ui_seed.archive_path}' for ${scenarioId}`,
      );
    }
    if (validation.ui_seed.workspace_state_path) {
      const wsUrl = new URL(validation.ui_seed.workspace_state_path, dir);
      assert.equal(
        existsSync(wsUrl),
        true,
        `Missing ui_seed.workspace_state_path '${validation.ui_seed.workspace_state_path}' for ${scenarioId}`,
      );
    }

    const catalogAssertions = Array.isArray(entry.assertions)
      ? (entry.assertions as ScenarioAssertion[]).map((a) => `${a.assertion_id}:${a.kind}`)
      : [];
    const manifestAssertions = parsedManifest.assertions.map((a) => `${a.assertion_id}:${a.kind}`);
    assert.deepEqual(
      catalogAssertions,
      manifestAssertions,
      `Assertion drift between repo-suites.json and scenario.yaml for ${scenarioId}`,
    );

    const existingSpec = readFileSync(specUrl, "utf8");
    assert.equal(
      existingSpec.includes("waitForTimeout"),
      false,
      `Forbidden waitForTimeout found in ${scenarioId}/scenario.spec.ts`,
    );
    const compiled = compileUiStagesToPlaywrightSpec(parsedManifest, existingSpec);
    assert.equal(
      existingSpec,
      compiled.specSource,
      `scenario.spec.ts is out of sync with ui_stages[] for ${scenarioId}`,
    );
  }

  // Verify specific multi-stage coverage on control-room-workspace-e2e
  const e2eYamlUrl = new URL(
    "../../../adapters/fullmag-scenarios/control-room-workspace-e2e/scenario.yaml",
    import.meta.url,
  );
  const e2eManifest = parseScenarioManifestYaml(readFileSync(e2eYamlUrl, "utf8"));
  const e2eStages: readonly UiStageSpec[] = e2eManifest.ui_stages ?? [];
  assert.ok(e2eStages.length >= 3, "Expected >= 3 stages in control-room-workspace-e2e");

  const allSetupActions: UiActionSpec[] = e2eStages.flatMap((st) => [...st.setup_actions]);
  const allSealActions: UiActionSpec[] = e2eStages.map((st) => st.seal_action);
  const allBarrierKinds = new Set(e2eStages.flatMap((st) => st.barriers.map((b) => b.kind)));

  assert.ok(
    [...allSetupActions, ...allSealActions].some(
      (a) =>
        (a.kind === "click" && a.target.strategy === "scene_node") || a.kind === "viewport3d_pick",
    ),
    "Expected object selection action in control-room-workspace-e2e",
  );
  assert.ok(
    allSetupActions.some(
      (a) =>
        a.kind === "click" &&
        a.target.strategy === "aria_role" &&
        a.target.scope === "#fm-inspector" &&
        a.target.role === "button" &&
        a.target.name === "Open Material" &&
        a.target.exact === true,
    ),
    "Expected InspectorShortcutCards 'Open Material' button click in control-room-workspace-e2e",
  );
  assert.ok(
    allSetupActions.some(
      (a) =>
        a.kind === "numeric_commit" &&
        a.target.strategy === "form_label" &&
        a.target.scope === "#fm-inspector" &&
        a.target.label === "Saturation magnetization" &&
        a.target.exact === true,
    ),
    "Expected exact form_label 'Saturation magnetization' numeric_commit in control-room-workspace-e2e",
  );
  assert.ok(
    allSealActions.some(
      (a) =>
        a.kind === "inspector_apply" &&
        a.assert_dom_root_preserved === true &&
        a.target.strategy === "aria_role" &&
        a.target.scope === "#fm-inspector" &&
        a.target.role === "button" &&
        a.target.name === "Apply" &&
        a.target.exact === undefined,
    ),
    "Expected non-exact Apply button inspector_apply (CommitBar kbd suffix compatible) with assert_dom_root_preserved: true",
  );
  assert.ok(
    allSealActions.some(
      (a) =>
        a.kind === "click" &&
        a.target.strategy === "aria_role" &&
        a.target.role === "tab" &&
        a.target.name === "Live Charts" &&
        a.target.exact === true,
    ),
    "Expected ViewportTabHost 'Live Charts' tab click in control-room-workspace-e2e",
  );
  assert.ok(allBarrierKinds.has("scene_revision_advance"), "Expected scene_revision_advance barrier");
  assert.ok(allBarrierKinds.has("mesh_build_completed"), "Expected mesh_build_completed barrier");
  assert.ok(
    allBarrierKinds.has("simulation_run_completed"),
    "Expected simulation_run_completed barrier",
  );
  assert.ok(
    (e2eManifest.ui_guardian_policy?.full_matrix_stages?.length ?? 0) >= 1 &&
      e2eStages.some((st) => st.guardian_checkpoint === "full_matrix"),
    "Expected GuardianSuite full_matrix coverage in control-room-workspace-e2e",
  );
});

test("verifyCatalogEntryFiles fails closed on missing ui_seed fixture files and syncDeclarativeCatalog qualifies both canonical UI gate packages idempotently", () => {
  const tmpDir = mkdtempSync(path.join(os.tmpdir(), "fmv-ui-seed-verify-"));
  try {
    const scDir = path.join(tmpDir, "missing-seed-ui");
    mkdirSync(scDir, { recursive: true });
    const badManifestYaml = [
      "schema_version: testlab/v1",
      "scenario_id: missing-seed-ui",
      "title: Missing UI Seed Fixture Check",
      "goal: Verify verifyCatalogEntryFiles rejects missing ui_seed fixture files fail-closed.",
      "mode: ui",
      "ui_scope: interface_only",
      "entrypoint: scenario.spec.ts",
      "target: fullmag-control-room",
      "profile: fullmag-chromium",
      "timeout_s: 120",
      "webgl_profile: swiftshader",
      "ui_seed:",
      "  kind: python_script",
      "  script_path: fixtures/auto_seed.py",
      "inputs: []",
      "steps: []",
      "assertions: []",
      "ui_stages:",
      "  - stage_id: stage_1",
      "    title: Open workspace",
      "    setup_actions: []",
      "    seal_action:",
      "      kind: noop_seal",
      "    barriers: []",
      "    assertions: []",
      "    guardian_checkpoint: quick",
      "",
    ].join("\n");
    writeFileSync(path.join(scDir, "scenario.yaml"), badManifestYaml, "utf8");
    const parsedBad = parseScenarioManifestYaml(badManifestYaml);
    writeFileSync(
      path.join(scDir, "scenario.spec.ts"),
      compileUiStagesToPlaywrightSpec(parsedBad).specSource,
      "utf8",
    );

    assert.throws(
      () =>
        verifyCatalogEntryFiles(
          {
            scenario_id: "missing-seed-ui",
            catalog_tier: "pr_gate",
            mode: "ui",
            execution_adapter: "playwright_ui",
          },
          { scenariosDir: tmpDir },
        ),
      CatalogIntegrityError,
    );
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }

  const verifiedCatalog = loadAndVerifyRepoSuitesCatalog();
  const storeDir = mkdtempSync(path.join(os.tmpdir(), "fmv-ui-catalog-sync-"));
  const store = new TestLabStore({
    dbPath: path.join(storeDir, "fmv.sqlite"),
    artifactsDir: path.join(storeDir, "artifacts"),
  });
  try {
    const first = store.syncDeclarativeCatalog(verifiedCatalog.scenarios);
    assert.equal(first.created, verifiedCatalog.scenarios.length);
    const second = store.syncDeclarativeCatalog(verifiedCatalog.scenarios);
    assert.equal(second.created, 0);
    assert.equal(second.updated, 0);
    assert.equal(second.unchanged, verifiedCatalog.scenarios.length);

    for (const [id, expectedTier, expectedScope] of [
      ["fullmag-control-room-smoke", "pr_gate", "interface_only"],
      ["control-room-workspace-e2e", "release_gate", "interface_and_solver"],
    ] as const) {
      const stored = store.getScenario(id);
      assert.ok(stored, `Expected synced scenario ${id}`);
      assert.equal(stored.status, "active");
      assert.equal(stored.catalog_tier, expectedTier);
      assert.equal(stored.ui_scope, expectedScope);
      assert.equal(stored.latest_version.qualification_status, "qualified");
      assert.equal(stored.latest_version.manifest.webgl_profile, "swiftshader");
      assert.equal(stored.latest_version.manifest.ui_seed?.kind, "python_script");
      assert.ok((stored.latest_version.manifest.ui_stages?.length ?? 0) >= 2);
      const seedFile = store.readVersionPackageFile(
        stored.latest_version_id,
        "fixtures/auto_seed.py",
      );
      assert.ok(seedFile && seedFile.content.includes("import fullmag as fm"));
    }
  } finally {
    store.close();
    rmSync(storeDir, { recursive: true, force: true });
  }
});

test("authoring UI template scenario.yaml and scenario.spec.ts remain byte-synced with compileUiStagesToPlaywrightSpec", () => {
  const templateDir = new URL("../../../authoring/templates/ui/", import.meta.url);
  const templateYaml = readFileSync(new URL("scenario.yaml", templateDir), "utf8");
  const templateSpec = readFileSync(new URL("scenario.spec.ts", templateDir), "utf8");
  const parsedTemplate = parseScenarioManifestYaml(templateYaml);
  const validated = validateUiStagesManifest(parsedTemplate);
  assert.equal(validated.ok, true, JSON.stringify(validated.errors));
  const compiled = compileUiStagesToPlaywrightSpec(parsedTemplate, templateSpec);
  assert.equal(templateSpec, compiled.specSource);
});
