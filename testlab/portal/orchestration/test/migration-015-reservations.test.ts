import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { it, type TestContext } from "node:test";

import { applyMigrations, seedDefaultEnvironments } from "../dist/migrations.js";

const migration = "015_ui_recorder_resource_reservations";

function beforeRecorderUpgrade(t: TestContext): DatabaseSync {
  const db = new DatabaseSync(":memory:");
  t.after(() => db.close());
  applyMigrations(db, { throughMigrationId: "014_oracle_cache_v4_attestation" });
  seedDefaultEnvironments(db);
  db.exec(`
    INSERT INTO scenarios (scenario_id, title, goal, author, mode, latest_version_id, created_at, updated_at)
      VALUES ('s', 'Cube', 'Verify', 'test', 'solver_headless', 'v', 'now', 'now');
    INSERT INTO scenario_versions (version_id, scenario_id, version_number, schema_version, mode,
      entrypoint, target_key, profile_key, timeout_s, goal, manifest_yaml, manifest_json,
      inputs_json, steps_json, assertions_json, package_sha256, created_by, created_at)
      VALUES ('v', 's', 1, 'testlab/v1', 'solver_headless', 'scenario.py', 'solver', 'gpu', 60,
        'Verify', '{}', '{}', '{}', '[]', '[]', 'hash', 'test', 'now');
    INSERT INTO lab_runs (lab_run_id, scenario_id, version_id, mode, environment_id,
      requested_profile, requested_by, created_at, updated_at)
      VALUES ('run', 's', 'v', 'solver_headless', 'env-solver-gpu', 'gpu', 'test', 'now', 'now');
    INSERT INTO run_attempts (attempt_id, lab_run_id, attempt_number, scenario_id, version_id,
      mode, environment_id, requested_profile, queued_at, created_at, updated_at)
      VALUES ('a', 'run', 1, 's', 'v', 'solver_headless', 'env-solver-gpu', 'gpu', 'now', 'now', 'now');
    INSERT INTO resource_reservations (reservation_id, attempt_id, environment_id, resource_kind,
      node_id, gpu_uuid, gpu_model, lease_generation, holder_worker_id, acquired_at, expires_at)
      VALUES ('lease', 'a', 'env-solver-gpu', 'solver_compute', 'node', 'GPU-1', 'card', 4, 'worker', 'now', 'later');
  `);
  return db;
}

it("015 checks copied leases in place without rescanning unrelated Hub history", (t) => {
  const db = beforeRecorderUpgrade(t);
  const old = db.prepare("SELECT *, NULL AS recorder_session_id FROM resource_reservations").get();
  const prepare = t.mock.method(db, "prepare");
  applyMigrations(db, { throughMigrationId: migration });
  const scans = prepare.mock.calls.filter(({ arguments: [sql] }) => /PRAGMA\s+foreign_key_check\s*;?$/i.test(sql));
  prepare.mock.restore();
  assert.equal(scans.length, 0);
  assert.deepEqual(db.prepare("SELECT * FROM resource_reservations").get(), old);
  assert.deepEqual(db.prepare("PRAGMA foreign_key_check").all(), []);
  db.exec("DELETE FROM run_attempts WHERE attempt_id = 'a'");
  assert.equal(db.prepare("SELECT * FROM resource_reservations").get(), undefined);
});

it("015 rolls back the schema, migration record and lease together if its parent is missing", (t) => {
  const db = beforeRecorderUpgrade(t);
  db.exec("PRAGMA foreign_keys = OFF; UPDATE resource_reservations SET attempt_id = 'missing';");
  const old = db.prepare("SELECT * FROM resource_reservations").get();
  assert.throws(() => applyMigrations(db), /foreign key/i);
  assert.equal(db.prepare("SELECT id FROM schema_migrations WHERE id = ?").get(migration), undefined);
  assert.deepEqual(db.prepare("SELECT * FROM resource_reservations").get(), old);
  assert.equal(db.prepare("PRAGMA foreign_keys").get()?.foreign_keys, 1);
  db.exec("UPDATE resource_reservations SET attempt_id = 'a'");
  applyMigrations(db);
  assert.equal(db.prepare("SELECT recorder_session_id FROM resource_reservations").get()?.recorder_session_id, null);
});

it("015 refuses to drop a table that would cascade into another table", (t) => {
  const db = beforeRecorderUpgrade(t);
  db.exec(`
    CREATE TABLE allocation_history (lease TEXT REFERENCES resource_reservations(reservation_id) ON DELETE CASCADE);
    INSERT INTO allocation_history VALUES ('lease');
  `);
  assert.throws(() => applyMigrations(db), /allocation_history/);
  assert.equal(db.prepare("SELECT lease FROM allocation_history").get()?.lease, "lease");
  assert.equal(db.prepare("SELECT id FROM schema_migrations WHERE id = ?").get(migration), undefined);
});
