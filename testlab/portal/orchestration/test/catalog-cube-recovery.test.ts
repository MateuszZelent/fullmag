import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";

import { loadAndVerifyRepoSuitesCatalog, TestLabStore } from "../dist/index.js";

const original = "mx3-demagcube";
const replacement = "mx3-demagcube-flower-state";
const flower = loadAndVerifyRepoSuitesCatalog().scenarios.find(s => s.scenario_id === replacement)!;
// The accidental assignment is history: it keeps the 100 nm package published at the time.
const previousGate = JSON.parse(
  readFileSync(new URL("./fixtures/legacy-demagcube-gate.json", import.meta.url), "utf8"),
);
const mesh = "N:=2\nc:=1e-9\nSetGridSize(N,N,N)\nSetCellSize(c,c,c)\nMsat=1/mu0\ntol:=5e-4\n";
const axes = ["x", "y", "z"];
const cube = mesh + axes.map((dir, i) => [
  "m = uniform(" + axes.map(axis => Number(axis === dir)).join(", ") + ")",
  ...axes.map((axis, j) => 'expect("k' + dir + axis + '", B_demag.Average()[' + j + "], " +
    (i === j ? "-1./3." : "0") + ", tol)"),
].join("\n")).join("\n\n");

function withLegacyHub(fn: (store: TestLabStore, root: string, dbPath: string) => void, source = cube) {
  const root = mkdtempSync(path.join(os.tmpdir(), "fmv-legacy-cube-"));
  const dbPath = path.join(root, "lab.sqlite");
  const store = new TestLabStore({ dbPath, artifactsDir: root });
  try {
    // Simulate the legacy assignment. The new importer rejects a conflicting
    // source before an unmanaged draft can reach this state.
    store.createScenarioDraft({
      scenario_id: original, source_kind: "mx3", mode: "solver_headless", catalog_managed: true,
      target: "fullmag-solver", profile: "fullmag-solver-cpu", title: "Cube",
      goal: "Compare the three static field averages.", author: "researcher",
      entrypoint_source: "# Manual study\n", package_files: { "reference.mx3": source },
      steps: [{ step_id: "s1", action: "Measure field." }],
      assertions: [
        { assertion_id: "ok", kind: "solver.completed", step_id: "s1" },
        { assertion_id: "kxx", kind: "numeric.close", step_id: "s1",
          actual: { artifact: "observables.json", field: "kxx" }, reference: { field: "kxx" },
          expected_value: -1/3, unit: "T", atol: 5e-4, rtol: 0 },
      ],
    });
    assert.equal(store.syncDeclarativeCatalog([previousGate]).updated, 1);
    const old = store.getScenario(original)!;
    assert.equal(old.active_version_id, original + "@v2");
    assert.equal(old.latest_version.created_by, "catalog");
    assert.equal(old.latest_version.package_sha256, "c5724cc588cb1e2a8692e1d614efd8e2a56306d0d34e08f729fce4435703b85b");
    fn(store, root, dbPath);
  } finally {
    store.close();
    rmSync(root, { recursive: true, force: true });
  }
}

test("renaming the flower gate releases only the accidental catalog assignment and keeps both snapshots", () => {
  withLegacyHub(store => {
    const before = store.getScenario(original)!;
    store.syncDeclarativeCatalog([]);
    assert.deepEqual(store.getScenario(original), before);
    store.syncDeclarativeCatalog([flower]);
    const released = store.getScenario(original)!;
    assert.equal(released.status, "draft");
    assert.equal(released.active_version_id, null);
    assert.equal(released.catalog_tier, "exploratory");
    assert.equal(released.catalog_managed, false);
    assert.equal(released.latest_version_id, before.latest_version_id);
    assert.deepEqual(released.versions, before.versions);
    const gate = store.getScenario(replacement)!;
    assert.equal(gate.active_version_id, replacement + "@v1");
    assert.equal(gate.catalog_tier, "release_gate");
    assert.equal(gate.latest_version.qualification_status, "qualified");
    const ids = (version: typeof gate.latest_version) =>
      version.default_variants?.map((variant) => variant.variant_id);
    assert.deepEqual(ids(gate.latest_version), ids(before.latest_version));
    store.syncDeclarativeCatalog([flower]);
    assert.deepEqual(store.getScenario(original), released);
    const audit = store.listSecurityAuditLog().filter(e => e.action === "scenario.catalog_import_restored");
    assert.equal(audit.length, 1);
    assert.equal(audit[0]!.actor_kind, "system");
    assert.equal(audit[0]!.target_id, original);
    assert.equal(audit[0]!.metadata.imported_version_id, original + "@v1");
    assert.equal(audit[0]!.metadata.previous_active_version_id, original + "@v2");
    assert.equal(audit[0]!.metadata.replacement_version_id, replacement + "@v1");
    const saved = store.createScenarioVersion(original, {
      ...before.versions[1]!.manifest, source_kind: "mx3", study_family: "magnetostatics_static_demag",
      entrypoint_source: "# Updated study\n", package_files: { "reference.mx3": cube },
    });
    assert.equal(saved.version.version_id, original + "@v3");
    assert.equal(saved.version.qualification_status, "draft");
    assert.equal(saved.scenario.title, "Cube");
    assert.equal(saved.scenario.study_family, "magnetostatics_static_demag");
    assert.equal(saved.scenario.catalog_managed, false);
    assert.equal(saved.scenario.active_version_id, null);
    assert.deepEqual(saved.scenario.versions.slice(1), before.versions);
  });
});

test("a missing or altered gate, unrelated import, or explicit operator decision cannot release a study", () => {
  withLegacyHub(store => {
    const before = store.getScenario(original)!;
    store.syncDeclarativeCatalog([{ ...flower, entrypoint_source: "# Different physics\n" }]);
    assert.deepEqual(store.getScenario(original), before);
    store.appendSecurityAuditLog({
      actor_kind: "user", actor_id: "admin", action: "scenario.catalog_tier_updated",
      target_type: "scenario", target_id: original, ip_address: null, metadata: {},
    });
    store.syncDeclarativeCatalog([flower]);
    assert.deepEqual(store.getScenario(original), before);
  });
  withLegacyHub(store => {
    const before = store.getScenario(original)!;
    store.syncDeclarativeCatalog([flower]);
    assert.deepEqual(store.getScenario(original), before);
  }, "SetGridSize(4,4,4)\n");
});

test("the imported package and audit log must both be intact for an ownership correction", () => {
  withLegacyHub((store, root, dbPath) => {
    const before = store.getScenario(original)!;
    const db = new DatabaseSync(dbPath);
    try {
      db.exec("CREATE TRIGGER reject_audit BEFORE INSERT ON security_audit_log " +
        "WHEN NEW.action = 'scenario.catalog_import_restored' BEGIN SELECT RAISE(ABORT, 'no audit'); END");
      assert.throws(() => store.syncDeclarativeCatalog([flower]), /no audit/);
      assert.deepEqual(store.getScenario(original), before);
      db.exec("DROP TRIGGER reject_audit");
      const hash = before.versions.at(-1)!.package_sha256;
      writeFileSync(path.join(root, "packages", hash, "scenario.py"), "# Corrupted import");
      store.syncDeclarativeCatalog([flower]);
      assert.deepEqual(store.getScenario(original), before);
      assert.equal(store.listSecurityAuditLog().length, 0);
    } finally { db.close(); }
  });
});
