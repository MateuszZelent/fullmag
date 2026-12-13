import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test, type TestContext } from "node:test";
import { TestLabStore } from "../dist/index.js";

const scenarioId = "results-history";
const draft = {
  scenario_id: scenarioId, title: "Test results", goal: "Compare measurements across checkouts",
  mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver-cpu",
  evidence_tier: "legacy_compat", entrypoint_source: "# study\n",
  package_files: { "observables.py": "# measure\n", "fixtures/input.txt": "3" },
  steps: [{ step_id: "s1", action: "Measure" }],
  assertions: [
    { assertion_id: "solver", step_id: "s1", kind: "solver.completed" },
    {
      assertion_id: "field", step_id: "s1", kind: "numeric.close",
      actual: { artifact: "observables.json", field: "field" }, reference: { field: "field" },
      expected_value: 10, atol: 1, rtol: 0.2, unit: "mT",
    },
  ],
} as const;
const spec = { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" } as const;

function fixture(t: TestContext) {
  const artifactsDir = mkdtempSync(path.join(tmpdir(), "testlab-history-"));
  const store = new TestLabStore({ artifactsDir, dbPath: ":memory:" });
  const db = store["db"];
  t.after(() => {
    store.close();
    rmSync(artifactsDir, { recursive: true, force: true });
  });
  const original = store.createScenarioDraft(draft);
  // Recreate old records with incomplete metadata without lowering worker validation.
  const insert = (sha: string, verdict: "passed" | "failed", overrides: {
    variant?: string; branch?: string; lane?: string; engine?: string; step?: number;
    resolved?: object | null; device?: string;
  } = {}) => {
    const { run } = store.enqueueRun({
      scenario_id: scenarioId, environment_id: "env-fullmag-solver", requested_solver_spec: spec,
      target_commit: sha.repeat(40), force_rerun: true,
    });
    const requested = {
      ...spec, engine: overrides.engine ?? spec.engine, device: overrides.device ?? "cpu",
      variant_id: overrides.variant ?? "reference", sweep_param_numeric: overrides.step ?? 1,
    };
    const resolved = overrides.resolved === undefined ? spec : overrides.resolved;
    db.prepare(
      "UPDATE lab_runs SET status='completed', verdict=?, requested_ref=?, resolved_lane=? WHERE lab_run_id=?",
    ).run(verdict, overrides.branch ?? "master", overrides.lane ?? "fdm_cpu", run.lab_run_id);
    for (const table of ["lab_runs", "run_attempts"]) {
      db.prepare("UPDATE " + table + " SET requested_solver_spec_json=?, resolved_solver_spec_json=?, " +
        "solver_engine=?, device=NULL, precision=NULL WHERE lab_run_id=?")
        .run(JSON.stringify(requested), resolved ? JSON.stringify(resolved) : null, requested.engine, run.lab_run_id);
    }
    return { runId: run.lab_run_id, attemptId: run.attempts[0]!.attempt_id };
  };
  return { artifactsDir, db, store, insert, original };
}

test("a metadata-only revision preserves the verified package and distinguishes an explicit replacement", t => {
  const { store, original } = fixture(t);
  const edit = { ...draft, title: "Updated results", entrypoint_source: undefined, package_files: undefined };
  const files = (sha: string) => store.readPackageBundle(sha)!.files;
  const kept = store.createScenarioVersion(scenarioId, edit, "metadata");
  const bundle = files(kept.version.package_sha256);
  assert.equal(bundle[kept.version.entrypoint], draft.entrypoint_source);
  assert.equal(bundle["observables.py"], draft.package_files["observables.py"]);
  assert.equal(bundle["fixtures/input.txt"], "3");
  assert.notEqual(bundle["scenario.yaml"], files(original.latest_version.package_sha256)["scenario.yaml"]);

  const changed = store.createScenarioVersion(scenarioId, { ...edit, entrypoint_source: "# changed\n" });
  assert.equal(files(changed.version.package_sha256)[changed.version.entrypoint], "# changed\n");
  assert.equal(files(changed.version.package_sha256)["fixtures/input.txt"], "3");
  const cleared = store.createScenarioVersion(scenarioId, { ...edit, package_files: {} });
  assert.deepEqual(Object.keys(files(cleared.version.package_sha256)), ["scenario.yaml"]);
  const replay = store.createScenarioVersion(scenarioId, edit, "metadata");
  assert.equal(replay.version.version_id, kept.version.version_id);
  assert.equal(replay.reused, true);
  assert.throws(() => store.createScenarioVersion(scenarioId, { ...edit, package_files: {} }, "metadata"));
});

test("legacy snapshots retain authored variants and exclude generated job scripts after SHA verification", t => {
  const { store, artifactsDir } = fixture(t);
  const authored = { ...draft.package_files, "variants/manual.py": "# authored\n" };
  const published = store.createScenarioVersion(scenarioId, { ...draft, package_files: authored });
  const campaign = store.createComparisonCampaign(scenarioId, {
    version_id: published.version.version_id, target_commit: "a".repeat(40),
    variants: [{ variant_id: "field", label: "Field", enabled: true, spec, override_script: "# job\n" }],
  });
  const scriptPath = campaign.nodes.find(node => node.kind === "variant_run")?.spec?.script_path;
  assert.ok(scriptPath);
  const hash = published.version.package_sha256;
  assert.equal(store.readPackageBundle(hash)!.files[scriptPath], undefined);
  const generated = store.readCampaignScriptFile(campaign.campaign_id, scriptPath);
  assert.ok(generated);
  // Recreate a pre-overlay package in the fixture. Current campaigns never append to it.
  writeFileSync(path.join(artifactsDir, "packages", hash, scriptPath), generated.content, { flag: "wx" });
  unlinkSync(store["snapshotIndexPath"](published.version.package_sha256));
  assert.deepEqual(store.listVersionPackageFiles(published.version.version_id), published.version.package_files);
  const edited = store.createScenarioVersion(scenarioId, {
    ...draft, title: "After campaign", package_files: undefined, entrypoint_source: undefined,
  });
  const bundle = store.readPackageBundle(edited.version.package_sha256)!.files;
  assert.equal(bundle[scriptPath], undefined);
  assert.equal(bundle["variants/manual.py"], "# authored\n");
  assert.equal(bundle["observables.py"], draft.package_files["observables.py"]);
  assert.equal(bundle[edited.version.entrypoint], draft.entrypoint_source);
  // The cheap cached list must not allow inheriting incomplete bytes.
  unlinkSync(store["snapshotIndexPath"](edited.version.package_sha256));
  assert.deepEqual(store.listPackageFiles(edited.version.package_sha256), edited.version.package_files);
  unlinkSync(path.join(artifactsDir, "packages", edited.version.package_sha256, "variants/manual.py"));
  assert.deepEqual(store.listPackageFiles(edited.version.package_sha256), edited.version.package_files);
  assert.throws(() => store.createScenarioVersion(scenarioId, { ...draft, package_files: undefined }), /pakiet/i);
});

for (const legacy of [false, true]) {
  test(`the ${legacy ? "legacy" : "new"} snapshot keeps authored A separate from both campaign scripts`, t => {
    checkCampaignSnapshot(t, legacy);
  });
}

function checkCampaignSnapshot(t: TestContext, legacy: boolean) {
  const { store, artifactsDir } = fixture(t);
  const authored = { ...draft.package_files, "variants/A.py": "# A\n" };
  const { version } = store.createScenarioVersion(scenarioId, { ...draft, package_files: authored });
  const { version_id: versionId, package_sha256: hash } = version;
  if (legacy) unlinkSync(store["snapshotIndexPath"](hash));
  const campaign = store.createComparisonCampaign(scenarioId, {
    version_id: versionId, target_commit: "a".repeat(40),
    variants: ["A", "B"].map(id => ({
      variant_id: id, label: id, enabled: true, spec, override_script: "# " + id + "\n",
    })),
  });
  const nodes = campaign.nodes.filter(n => n.kind === "variant_run");
  assert.equal(nodes.length, 2);
  for (const [index, node] of nodes.entries()) {
    const script = node.spec?.script_path;
    assert.ok(script && node.attempt_id);
    const overlay = store.readAttemptPackageBundle(node.attempt_id, hash);
    assert.equal(overlay?.files[script], index === 0 ? "# A\n" : "# B\n");
    assert.equal(store.readPackageBundle(hash)?.files[script], undefined);
  }
  assert.deepEqual(store.listPackageFiles(hash), version.package_files);
  assert.deepEqual(store.listVersionPackageFiles(versionId), version.package_files);
  assert.deepEqual(store.getVersion(versionId)?.package_files, version.package_files);
  assert.equal(store.readVersionPackageFile(versionId, "variants/A.py")?.content, "# A\n");
  // Verify that the list is durable even without this store's in-memory cache.
  const reader = new TestLabStore({ artifactsDir, dbPath: ":memory:" });
  try {
    assert.deepEqual(reader.listPackageFiles(hash), version.package_files);
  } finally {
    reader.close();
  }
  const edited = store.createScenarioVersion(scenarioId, {
    ...draft, title: "Keep A", package_files: undefined, entrypoint_source: undefined,
  });
  const files = store.readPackageBundle(edited.version.package_sha256)!.files;
  assert.equal(files["variants/A.py"], "# A\n");
  assert.equal(files["variants/B.py"], undefined);
  assert.equal(files["fixtures/input.txt"], "3");
}

test("ambiguous legacy A+B remains visible for explicit recovery without guessing the original subset", t => {
  const { store, db, artifactsDir } = fixture(t);
  const authored = { ...draft.package_files, "variants/A.py": "# A\n" };
  const { version } = store.createScenarioVersion(scenarioId, { ...draft, package_files: authored });
  const campaign = store.createComparisonCampaign(scenarioId, {
    version_id: version.version_id, target_commit: "a".repeat(40),
    variants: ["A", "B"].map(id => ({
      variant_id: id, label: id, enabled: true, spec, override_script: "# " + id + "\n",
    })),
  });
  // The old layout reused A and appended B without recording which files it had created.
  const legacyNodes = campaign.nodes.map(node => node.kind !== "variant_run" ? node : {
    ...node, spec: { ...node.spec, script_path: "variants/" + node.spec?.variant_id + ".py" },
  });
  db.prepare("UPDATE comparison_campaigns SET plan_nodes_json=? WHERE campaign_id=?")
    .run(JSON.stringify(legacyNodes), campaign.campaign_id);
  writeFileSync(path.join(artifactsDir, "packages", version.package_sha256, "variants/B.py"), "# B\n", { flag: "wx" });
  unlinkSync(store["snapshotIndexPath"](version.package_sha256));
  const files = store.listVersionPackageFiles(version.version_id);
  assert.ok(files.includes("variants/A.py") && files.includes("variants/B.py"));
  assert.throws(() => store.createScenarioVersion(scenarioId, { ...draft, package_files: undefined }), /pakiet/i);
  assert.equal(store.getScenario(scenarioId)?.latest_version_id, version.version_id);
  const restored = store.createScenarioVersion(scenarioId, { ...draft, package_files: authored });
  assert.deepEqual(restored.version.package_files, version.package_files);
});

test("a missing authored file cannot be replaced by a same-named campaign script in Studio", t => {
  const { store, artifactsDir } = fixture(t);
  const script = "variants/node-field-1.py";
  const { version } = store.createScenarioVersion(scenarioId, {
    ...draft, package_files: { ...draft.package_files, [script]: "# authored\n" },
  });
  const campaign = store.createComparisonCampaign(scenarioId, {
    version_id: version.version_id, target_commit: "a".repeat(40),
    variants: [{ variant_id: "field", label: "Field", enabled: true, spec, override_script: "# generated\n" }],
  });
  assert.equal(store.readCampaignScriptFile(campaign.campaign_id, script)?.content, "# generated\n");
  assert.equal(store.readVersionPackageFile(version.version_id, script)?.content, "# authored\n");
  unlinkSync(path.join(artifactsDir, "packages", version.package_sha256, script));
  assert.ok(store.listVersionPackageFiles(version.version_id).includes(script));
  assert.equal(store.readVersionPackageFile(version.version_id, script), null);
});

test("an independent retry keeps the original script across same-named campaign overlays", t => {
  const { store, artifactsDir, original } = fixture(t);
  const version = original.latest_version;
  const launch = (source: string) => store.createComparisonCampaign(scenarioId, {
    version_id: version.version_id, target_commit: "a".repeat(40), force_rerun: true,
    variants: [{ variant_id: "field", label: "Field", enabled: true, spec, override_script: source }],
  });
  const first = launch("# first\n");
  const second = launch("# second\n");
  const variant = first.nodes.find(n => n.kind === "variant_run");
  const script = variant?.spec?.script_path;
  assert.ok(script && variant.spec?.effective_script_sha256);
  assert.equal(second.nodes.find(n => n.kind === "variant_run")?.spec?.script_path, script);
  const input = {
    scenario_id: scenarioId, version_id: version.version_id, target_commit: "a".repeat(40),
    requested_solver_spec: variant.spec, force_rerun: true,
  };
  const again = store.enqueueRun(input).run;
  assert.equal(again.campaign_id, null);
  const attempt = again.attempts.at(-1)!;
  const bundle = () => store.readAttemptPackageBundle(attempt.attempt_id, version.package_sha256);
  assert.equal(bundle()?.files[script], "# first\n");
  assert.equal(store.readPackageBundle(version.package_sha256)?.files[script], undefined);
  const other = store.createScenarioVersion(scenarioId, { ...draft, title: "Other" });
  assert.throws(() => store.enqueueRun({ ...input, version_id: other.version_id }), /skrypt/i);
  unlinkSync(path.join(artifactsDir, "campaigns", first.campaign_id, script));
  assert.throws(bundle, /skrypt/i);
  assert.throws(() => store.enqueueRun(input), /skrypt/i);
});

test("metadata replay does not derive a package from a later revision, even if it is incomplete", t => {
  const { artifactsDir, store } = fixture(t);
  const edit = { ...draft, title: "Edit", package_files: undefined, entrypoint_source: undefined };
  const kept = store.createScenarioVersion(scenarioId, edit, "metadata-key");
  const later = store.createScenarioVersion(scenarioId, { ...draft, title: "Later", entrypoint_source: "# later\n" });
  const packages = path.join(artifactsDir, "packages");
  const before = readdirSync(packages);
  assert.equal(store.createScenarioVersion(scenarioId, edit, "metadata-key").version.version_id, kept.version.version_id);
  assert.deepEqual(readdirSync(packages), before);
  unlinkSync(path.join(packages, later.version.package_sha256, "observables.py"));
  const replay = store.createScenarioVersion(scenarioId, edit, "metadata-key");
  assert.equal(replay.reused, true);
  assert.equal(replay.version.version_id, kept.version.version_id);
  assert.equal(replay.version_id, kept.version_id);
  assert.equal(replay.scenario.latest_version_id, later.version.version_id);
  assert.throws(() => store.createScenarioVersion(scenarioId, { ...edit, title: "Different" }, "metadata-key"),
    { code: "IDEMPOTENCY_CONFLICT" });
});

test("incomplete inherited package fails before creating a revision", t => {
  const { artifactsDir, original, store } = fixture(t);
  unlinkSync(path.join(artifactsDir, "packages", original.latest_version.package_sha256, "observables.py"));
  assert.throws(() => store.createScenarioVersion(scenarioId, { ...draft, package_files: undefined }), /pakiet/i);
  assert.equal(store.getScenario(scenarioId)!.versions.length, 1);
});

test("regression compares distinct revisions of the same solver, variant, sweep, lane and branch", t => {
  const { store, insert } = fixture(t);
  const pass = insert("1", "passed");
  const firstFail = insert("2", "failed");
  insert("3", "passed", { variant: "other" });
  insert("4", "passed", { step: 2 });
  insert("5", "passed", { branch: "experiment" });
  insert("6", "passed", { lane: "fem_cpu" });
  insert("7", "passed");
  const failure = insert("7", "failed");
  insert("7", "passed", { engine: "mumax3" });
  const summary = store.getScenarioRegressionSummary(scenarioId);
  assert.equal(summary.state, "regressed");
  assert.equal(summary.latest_run?.lab_run_id, failure.runId);
  assert.equal(summary.first_failure?.lab_run_id, firstFail.runId);
  assert.equal(summary.last_comparable_pass?.lab_run_id, pass.runId);
});

test("a pass on the same commit or only in the oracle is never evidence of a regression", t => {
  const { store, insert } = fixture(t);
  insert("1", "passed", { engine: "mumax3" });
  assert.equal(store.getScenarioRegressionSummary(scenarioId).state, "no_data");
  insert("2", "passed");
  insert("2", "failed");
  const summary = store.getScenarioRegressionSummary(scenarioId);
  assert.equal(summary.state, "initial_failure");
  assert.equal(summary.last_comparable_pass, null);
});

test("channels separate device intent from execution even for historical rows with VRAM samples", t => {
  const { db, store, insert } = fixture(t);
  const cpu = insert("1", "passed", { device: "gpu" });
  const gpu = insert("2", "passed", { resolved: { ...spec, device: "gpu", gpu_name: "RTX", host_node_id: "node-2" } });
  const unknown = insert("3", "passed", { resolved: null, device: "gpu" });
  db.prepare("INSERT INTO attempt_telemetry_summary (attempt_id, requested_profile, vram_peak_bytes, recorded_at) " +
    "VALUES (?, ?, 4096, ?)").run(unknown.attemptId, draft.profile, new Date().toISOString());
  const { channels } = store.compareStudyResults({ scenarioId, runIds: [cpu.runId, gpu.runId, unknown.runId] });
  assert.deepEqual(channels.map(c => c.device), ["cpu", "gpu", null]);
  assert.deepEqual(channels.map(c => c.requested_device), ["gpu", "cpu", "gpu"]);
  assert.equal(channels[1]?.gpu_model, "RTX");
  assert.equal(channels[1]?.host_node_id, "node-2");
  assert.equal(channels[2]?.vram_peak_bytes, 4096);
  assert.equal(channels[2]?.precision, null);
  assert.doesNotMatch(channels[2]!.label, /CPU|GPU|FP64/i);
  const history = store.listScenarioHistory(scenarioId).items.find(r => r.lab_run_id === gpu.runId);
  assert.equal(history?.gpu_model, "RTX");
});

test("history sorts across page boundaries, preserves ties and rejects invalid sort input", t => {
  const { db, store, insert } = fixture(t);
  const ids = Array.from({ length: 53 }, (_, i) => {
    const row = insert("1", i % 2 ? "failed" : "passed");
    db.prepare("UPDATE run_attempts SET solver_duration_ms=? WHERE attempt_id=?").run(i, row.attemptId);
    return row.runId;
  });
  db.prepare("UPDATE lab_runs SET created_at='2026-12-01T10:00:00Z'").run();
  const history = (sort: string, direction: string, offset = 0) =>
    store.listScenarioHistory(scenarioId, { sort, direction, limit: 50, offset });
  const first = history("duration_ms", "asc");
  const last = history("duration_ms", "asc", 50);
  assert.equal(first.total, 53);
  assert.equal(first.items.length, 50);
  assert.equal(last.items.length, 3);
  assert.deepEqual([...first.items, ...last.items].map(r => r.lab_run_id), ids);
  assert.deepEqual(history("created_at", "desc", 50).items.map(r => r.lab_run_id), ids.slice(0, 3).reverse());
  assert.equal(history("verdict", "asc").items[0]?.verdict, "failed");
  assert.equal(history("duration_ms", "desc").items[0]?.duration_ms, 52);
  for (const key of ["lane", "source", "commit", "version"]) {
    assert.equal(history(key, "asc").items.length, 50);
  }
  assert.throws(() => history("toString", "asc"), /sortow/i);
  assert.throws(() => history("lane", "unexpected"), /sortow/i);
  assert.throws(() => history("lane", "asc", -1), /stron/i);
});

test("DAG diagnostics return only the last stderr lines in reading order, independent of stdout volume", t => {
  const { db, store, insert } = fixture(t);
  const { attemptId } = insert("1", "failed");
  const add = db.prepare("INSERT INTO attempt_logs (attempt_id, stage_key, stream, line, created_at) VALUES (?, ?, ?, ?, ?)");
  for (const [stream, line] of [["stderr", "old"], ["stdout", "out"], ["stderr", "one"], ["stderr", "two"], ["stdout", "end"]]) {
    add.run(attemptId, "compute", stream!, line!, "2026-12-01");
  }
  const lines = (tailStderr: boolean) => store.listAttemptLogs(attemptId, { stageKey: "compute", limit: 2, tailStderr });
  assert.deepEqual(lines(false).map(l => l.line), ["old", "out"]);
  assert.deepEqual(lines(true).map(l => l.line), ["one", "two"]);
});
