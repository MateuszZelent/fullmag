import type { DatabaseSync } from "node:sqlite";

interface Migration {
  readonly id: string;
  readonly sql: string;
  readonly disableForeignKeys?: boolean;
  readonly preCheck?: (db: DatabaseSync) => void;
}

const MIGRATIONS: readonly Migration[] = [
  {
    id: "001_initial_testlab_v1",
    sql: `
      CREATE TABLE IF NOT EXISTS schema_migrations (
        id TEXT PRIMARY KEY,
        applied_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS environments (
        environment_id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('solver', 'ui', 'combined')),
        supported_modes_json TEXT NOT NULL,
        capabilities_json TEXT NOT NULL,
        target_key TEXT NOT NULL,
        default_profile TEXT NOT NULL,
        target_url TEXT,
        hardware_profile_json TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'online' CHECK (status IN ('online', 'degraded', 'offline')),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS scenarios (
        scenario_id TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        goal TEXT NOT NULL,
        author TEXT NOT NULL,
        mode TEXT NOT NULL CHECK (mode IN ('solver_headless', 'ui')),
        ui_scope TEXT CHECK (
          (mode = 'solver_headless' AND ui_scope IS NULL) OR
          (mode = 'ui' AND ui_scope IN ('interface_only', 'interface_and_solver'))
        ),
        status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'pending_verification', 'active', 'archived')),
        active_version_id TEXT,
        latest_version_id TEXT NOT NULL,
        latest_version_number INTEGER NOT NULL DEFAULT 1,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS scenario_versions (
        version_id TEXT PRIMARY KEY,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        version_number INTEGER NOT NULL,
        schema_version TEXT NOT NULL CHECK (schema_version = 'testlab/v1'),
        mode TEXT NOT NULL CHECK (mode IN ('solver_headless', 'ui')),
        ui_scope TEXT CHECK (
          (mode = 'solver_headless' AND ui_scope IS NULL) OR
          (mode = 'ui' AND ui_scope IN ('interface_only', 'interface_and_solver'))
        ),
        entrypoint TEXT NOT NULL CHECK (
          (mode = 'solver_headless' AND entrypoint = 'scenario.py') OR
          (mode = 'ui' AND entrypoint = 'scenario.spec.ts')
        ),
        target_key TEXT NOT NULL,
        profile_key TEXT NOT NULL,
        timeout_s INTEGER NOT NULL CHECK (timeout_s >= 1),
        goal TEXT NOT NULL,
        manifest_yaml TEXT NOT NULL,
        manifest_json TEXT NOT NULL,
        inputs_json TEXT NOT NULL,
        steps_json TEXT NOT NULL,
        assertions_json TEXT NOT NULL,
        source_commit TEXT,
        package_sha256 TEXT NOT NULL,
        authoring_session_id TEXT,
        qualification_status TEXT NOT NULL DEFAULT 'draft' CHECK (
          qualification_status IN ('draft', 'pending_verification', 'qualified', 'rejected')
        ),
        idempotency_key TEXT UNIQUE,
        request_payload_hash TEXT,
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE(scenario_id, version_number)
      );

      CREATE TABLE IF NOT EXISTS reference_artifacts (
        reference_id TEXT PRIMARY KEY,
        sha256 TEXT NOT NULL UNIQUE,
        name TEXT NOT NULL,
        unit TEXT NOT NULL,
        source_description TEXT NOT NULL,
        approved_by TEXT NOT NULL,
        approved_at TEXT NOT NULL,
        storage_path TEXT NOT NULL,
        metadata_json TEXT NOT NULL DEFAULT '{}',
        created_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS workers (
        worker_id TEXT PRIMARY KEY,
        worker_type TEXT NOT NULL CHECK (worker_type IN ('runner-solver', 'runner-ui')),
        supported_modes_json TEXT NOT NULL,
        capabilities_json TEXT NOT NULL,
        environment_ids_json TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'online' CHECK (status IN ('online', 'busy', 'offline')),
        last_heartbeat_at TEXT NOT NULL,
        created_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS lab_runs (
        lab_run_id TEXT PRIMARY KEY,
        trigger_source TEXT NOT NULL DEFAULT 'portal' CHECK (trigger_source IN ('portal', 'ci', 'schedule', 'verification')),
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id),
        version_id TEXT NOT NULL REFERENCES scenario_versions(version_id),
        mode TEXT NOT NULL CHECK (mode IN ('solver_headless', 'ui')),
        ui_scope TEXT CHECK (
          (mode = 'solver_headless' AND ui_scope IS NULL) OR
          (mode = 'ui' AND ui_scope IN ('interface_only', 'interface_and_solver'))
        ),
        environment_id TEXT NOT NULL REFERENCES environments(environment_id),
        requested_profile TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'running', 'reconciling', 'completed', 'cancelled')),
        verdict TEXT CHECK (verdict IS NULL OR verdict IN ('passed', 'failed', 'incomplete', 'infra_error', 'timed_out', 'cancelled')),
        idempotency_key TEXT UNIQUE,
        request_payload_hash TEXT,
        requested_by TEXT NOT NULL,
        cancel_requested_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS run_attempts (
        attempt_id TEXT PRIMARY KEY,
        lab_run_id TEXT NOT NULL REFERENCES lab_runs(lab_run_id) ON DELETE CASCADE,
        attempt_number INTEGER NOT NULL,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id),
        version_id TEXT NOT NULL REFERENCES scenario_versions(version_id),
        mode TEXT NOT NULL CHECK (mode IN ('solver_headless', 'ui')),
        ui_scope TEXT CHECK (
          (mode = 'solver_headless' AND ui_scope IS NULL) OR
          (mode = 'ui' AND ui_scope IN ('interface_only', 'interface_and_solver'))
        ),
        environment_id TEXT NOT NULL REFERENCES environments(environment_id),
        requested_profile TEXT NOT NULL,
        resolved_profile TEXT,
        target_software_version TEXT,
        target_execution_id TEXT,
        status TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'claimed', 'running', 'reconciling', 'completed', 'failed', 'cancelled')),
        verdict TEXT CHECK (verdict IS NULL OR verdict IN ('passed', 'failed', 'incomplete', 'infra_error', 'timed_out', 'cancelled')),
        wait_reason TEXT,
        claimed_by_worker_id TEXT,
        lease_token TEXT,
        lease_generation INTEGER NOT NULL DEFAULT 0,
        lease_expires_at TEXT,
        queued_at TEXT NOT NULL,
        started_at TEXT,
        finished_at TEXT,
        solver_duration_ms INTEGER,
        result_json TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE(lab_run_id, attempt_number)
      );

      CREATE TABLE IF NOT EXISTS resource_reservations (
        reservation_id TEXT PRIMARY KEY,
        attempt_id TEXT NOT NULL REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        environment_id TEXT NOT NULL REFERENCES environments(environment_id),
        resource_kind TEXT NOT NULL CHECK (resource_kind IN ('browser_session', 'solver_compute')),
        lease_generation INTEGER NOT NULL,
        holder_worker_id TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'released', 'held_reconciling')),
        acquired_at TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        released_at TEXT
      );

      CREATE TABLE IF NOT EXISTS attempt_evidence (
        evidence_id TEXT PRIMARY KEY,
        attempt_id TEXT NOT NULL REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        assertion_id TEXT NOT NULL,
        producer_id TEXT NOT NULL,
        target_execution_id TEXT,
        kind TEXT NOT NULL,
        artifact_path TEXT,
        artifact_sha256 TEXT,
        reference_id TEXT REFERENCES reference_artifacts(reference_id),
        expected_json TEXT,
        observed_json TEXT,
        deviation_json TEXT,
        passed INTEGER NOT NULL CHECK (passed IN (0, 1)),
        observed_at TEXT NOT NULL,
        created_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS attempt_telemetry_summary (
        attempt_id TEXT PRIMARY KEY REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        target_execution_id TEXT,
        requested_profile TEXT NOT NULL,
        resolved_profile TEXT,
        telemetry_profile_version TEXT NOT NULL DEFAULT 'telemetry/v1',
        telemetry_complete INTEGER NOT NULL DEFAULT 0 CHECK (telemetry_complete IN (0, 1)),
        missing_required_metrics_json TEXT NOT NULL DEFAULT '[]',
        cpu_time_s REAL,
        cpu_avg_pct REAL,
        cpu_peak_pct REAL,
        ram_peak_bytes INTEGER,
        gpu_device_id TEXT,
        gpu_driver_version TEXT,
        gpu_avg_util_pct REAL,
        gpu_peak_util_pct REAL,
        vram_peak_bytes INTEGER,
        telemetry_jsonl_path TEXT,
        telemetry_jsonl_sha256 TEXT,
        recorded_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS attempt_events (
        event_id TEXT PRIMARY KEY,
        lab_run_id TEXT NOT NULL REFERENCES lab_runs(lab_run_id) ON DELETE CASCADE,
        attempt_id TEXT REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        level TEXT NOT NULL DEFAULT 'info' CHECK (level IN ('info', 'warn', 'error')),
        source TEXT NOT NULL DEFAULT 'portal' CHECK (source IN ('portal', 'worker', 'verifier')),
        event_type TEXT NOT NULL,
        message TEXT NOT NULL,
        payload_json TEXT NOT NULL DEFAULT '{}',
        created_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_scenarios_mode ON scenarios(mode, updated_at DESC);
      CREATE INDEX IF NOT EXISTS idx_versions_scenario ON scenario_versions(scenario_id, version_number DESC);
      CREATE INDEX IF NOT EXISTS idx_attempts_queue ON run_attempts(status, mode, queued_at ASC);
      CREATE INDEX IF NOT EXISTS idx_reservations_active ON resource_reservations(environment_id, resource_kind, status);
      CREATE INDEX IF NOT EXISTS idx_events_run_seq ON attempt_events(lab_run_id, seq ASC);
    `,
  },
  {
    id: "002_active_reservation_unique_index",
    sql: `
      CREATE UNIQUE INDEX IF NOT EXISTS idx_reservations_exclusive_active
        ON resource_reservations(environment_id, resource_kind)
        WHERE status IN ('active', 'held_reconciling');
    `,
  },
  {
    id: "003_attempt_artifacts",
    sql: `
      CREATE TABLE IF NOT EXISTS attempt_artifacts (
        artifact_id TEXT PRIMARY KEY,
        attempt_id TEXT NOT NULL REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        relative_path TEXT NOT NULL,
        content_type TEXT NOT NULL,
        size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
        sha256 TEXT NOT NULL,
        producer TEXT NOT NULL DEFAULT 'worker' CHECK (producer IN ('worker', 'observer', 'portal')),
        created_at TEXT NOT NULL,
        UNIQUE(attempt_id, relative_path)
      );

      CREATE INDEX IF NOT EXISTS idx_attempt_artifacts_attempt
        ON attempt_artifacts(attempt_id, created_at ASC);
    `,
  },
  {
    id: "004_authoring_sessions_qualifications_activations",
    sql: `
      CREATE TABLE IF NOT EXISTS authoring_sessions (
        session_id TEXT PRIMARY KEY,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        mode TEXT NOT NULL CHECK (mode IN ('solver_headless', 'ui')),
        ui_scope TEXT CHECK (
          (mode = 'solver_headless' AND ui_scope IS NULL) OR
          (mode = 'ui' AND ui_scope IS NOT NULL AND ui_scope IN ('interface_only', 'interface_and_solver'))
        ),
        environment_id TEXT NOT NULL REFERENCES environments(environment_id),
        client_id TEXT NOT NULL CHECK (client_id IN ('portal', 'codex', 'gemini')),
        author TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'finished', 'budget_exhausted', 'expired')),
        max_actions INTEGER NOT NULL DEFAULT 25 CHECK (max_actions >= 1),
        actions_used INTEGER NOT NULL DEFAULT 0 CHECK (actions_used >= 0),
        timeout_s INTEGER NOT NULL DEFAULT 600 CHECK (timeout_s >= 10),
        expires_at TEXT NOT NULL,
        evidence_ids_json TEXT NOT NULL DEFAULT '[]',
        created_at TEXT NOT NULL,
        finished_at TEXT
      );

      CREATE TABLE IF NOT EXISTS authoring_session_actions (
        action_id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL REFERENCES authoring_sessions(session_id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        action_type TEXT NOT NULL,
        selector_or_command TEXT,
        observed_effect TEXT NOT NULL,
        payload_json TEXT NOT NULL DEFAULT '{}',
        created_at TEXT NOT NULL,
        UNIQUE(session_id, seq)
      );

      CREATE TABLE IF NOT EXISTS version_qualifications (
        qualification_id TEXT PRIMARY KEY,
        version_id TEXT NOT NULL REFERENCES scenario_versions(version_id) ON DELETE CASCADE,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        package_sha256 TEXT NOT NULL,
        environment_id TEXT NOT NULL REFERENCES environments(environment_id),
        requested_profile TEXT NOT NULL,
        required_passes INTEGER NOT NULL CHECK (required_passes >= 1),
        completed_passes INTEGER NOT NULL DEFAULT 0,
        failed_runs INTEGER NOT NULL DEFAULT 0,
        status TEXT NOT NULL DEFAULT 'running' CHECK (status IN ('running', 'qualified', 'rejected')),
        run_ids_json TEXT NOT NULL DEFAULT '[]',
        requested_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        finished_at TEXT
      );

      CREATE TABLE IF NOT EXISTS version_activations (
        activation_id TEXT PRIMARY KEY,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        version_id TEXT NOT NULL REFERENCES scenario_versions(version_id),
        previous_version_id TEXT,
        action TEXT NOT NULL CHECK (action IN ('activate', 'rollback')),
        actor TEXT NOT NULL,
        actor_role TEXT NOT NULL,
        criteria_changed INTEGER NOT NULL DEFAULT 0 CHECK (criteria_changed IN (0, 1)),
        reason TEXT,
        created_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_authoring_sessions_scenario
        ON authoring_sessions(scenario_id, created_at DESC);
      CREATE INDEX IF NOT EXISTS idx_qualifications_version
        ON version_qualifications(version_id, created_at DESC);
      CREATE INDEX IF NOT EXISTS idx_activations_scenario
        ON version_activations(scenario_id, created_at DESC);
    `,
  },
  {
    id: "005_strict_ui_scope_checks_and_multi_gpu_telemetry",
    disableForeignKeys: true,
    preCheck(db: DatabaseSync) {
      const tables = [
        "scenarios",
        "scenario_versions",
        "lab_runs",
        "run_attempts",
        "authoring_sessions",
      ];
      for (const table of tables) {
        const bad = db
          .prepare(
            `SELECT COUNT(*) AS cnt FROM ${table}
              WHERE (mode = 'solver_headless' AND ui_scope IS NOT NULL)
                 OR (mode = 'ui' AND (ui_scope IS NULL OR ui_scope NOT IN ('interface_only', 'interface_and_solver')))`,
          )
          .get() as { cnt: number };
        if (Number(bad.cnt) > 0) {
          throw new Error(
            `Migration 005 aborted: table '${table}' contains ${bad.cnt} invalid mode/ui_scope row(s).`,
          );
        }
      }
    },
    sql: `
      CREATE TABLE scenarios_v5 (
        scenario_id TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        goal TEXT NOT NULL,
        author TEXT NOT NULL,
        mode TEXT NOT NULL CHECK (mode IN ('solver_headless', 'ui')),
        ui_scope TEXT CHECK (
          (mode = 'solver_headless' AND ui_scope IS NULL) OR
          (mode = 'ui' AND ui_scope IS NOT NULL AND ui_scope IN ('interface_only', 'interface_and_solver'))
        ),
        status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'pending_verification', 'active', 'archived')),
        active_version_id TEXT,
        latest_version_id TEXT NOT NULL,
        latest_version_number INTEGER NOT NULL DEFAULT 1,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );
      INSERT INTO scenarios_v5 SELECT * FROM scenarios;
      DROP TABLE scenarios;
      ALTER TABLE scenarios_v5 RENAME TO scenarios;
      CREATE INDEX IF NOT EXISTS idx_scenarios_mode ON scenarios(mode, updated_at DESC);

      CREATE TABLE scenario_versions_v5 (
        version_id TEXT PRIMARY KEY,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        version_number INTEGER NOT NULL,
        schema_version TEXT NOT NULL CHECK (schema_version = 'testlab/v1'),
        mode TEXT NOT NULL CHECK (mode IN ('solver_headless', 'ui')),
        ui_scope TEXT CHECK (
          (mode = 'solver_headless' AND ui_scope IS NULL) OR
          (mode = 'ui' AND ui_scope IS NOT NULL AND ui_scope IN ('interface_only', 'interface_and_solver'))
        ),
        entrypoint TEXT NOT NULL CHECK (
          (mode = 'solver_headless' AND entrypoint = 'scenario.py') OR
          (mode = 'ui' AND entrypoint = 'scenario.spec.ts')
        ),
        target_key TEXT NOT NULL,
        profile_key TEXT NOT NULL,
        timeout_s INTEGER NOT NULL CHECK (timeout_s >= 1),
        goal TEXT NOT NULL,
        manifest_yaml TEXT NOT NULL,
        manifest_json TEXT NOT NULL,
        inputs_json TEXT NOT NULL,
        steps_json TEXT NOT NULL,
        assertions_json TEXT NOT NULL,
        source_commit TEXT,
        package_sha256 TEXT NOT NULL,
        authoring_session_id TEXT,
        qualification_status TEXT NOT NULL DEFAULT 'draft' CHECK (
          qualification_status IN ('draft', 'pending_verification', 'qualified', 'rejected')
        ),
        idempotency_key TEXT UNIQUE,
        request_payload_hash TEXT,
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE(scenario_id, version_number)
      );
      INSERT INTO scenario_versions_v5 SELECT * FROM scenario_versions;
      DROP TABLE scenario_versions;
      ALTER TABLE scenario_versions_v5 RENAME TO scenario_versions;
      CREATE INDEX IF NOT EXISTS idx_versions_scenario ON scenario_versions(scenario_id, version_number DESC);

      CREATE TABLE lab_runs_v5 (
        lab_run_id TEXT PRIMARY KEY,
        trigger_source TEXT NOT NULL DEFAULT 'portal' CHECK (trigger_source IN ('portal', 'ci', 'schedule', 'verification')),
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id),
        version_id TEXT NOT NULL REFERENCES scenario_versions(version_id),
        mode TEXT NOT NULL CHECK (mode IN ('solver_headless', 'ui')),
        ui_scope TEXT CHECK (
          (mode = 'solver_headless' AND ui_scope IS NULL) OR
          (mode = 'ui' AND ui_scope IS NOT NULL AND ui_scope IN ('interface_only', 'interface_and_solver'))
        ),
        environment_id TEXT NOT NULL REFERENCES environments(environment_id),
        requested_profile TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'running', 'reconciling', 'completed', 'cancelled')),
        verdict TEXT CHECK (verdict IS NULL OR verdict IN ('passed', 'failed', 'incomplete', 'infra_error', 'timed_out', 'cancelled')),
        idempotency_key TEXT UNIQUE,
        request_payload_hash TEXT,
        requested_by TEXT NOT NULL,
        cancel_requested_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );
      INSERT INTO lab_runs_v5 SELECT * FROM lab_runs;
      DROP TABLE lab_runs;
      ALTER TABLE lab_runs_v5 RENAME TO lab_runs;

      CREATE TABLE run_attempts_v5 (
        attempt_id TEXT PRIMARY KEY,
        lab_run_id TEXT NOT NULL REFERENCES lab_runs(lab_run_id) ON DELETE CASCADE,
        attempt_number INTEGER NOT NULL,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id),
        version_id TEXT NOT NULL REFERENCES scenario_versions(version_id),
        mode TEXT NOT NULL CHECK (mode IN ('solver_headless', 'ui')),
        ui_scope TEXT CHECK (
          (mode = 'solver_headless' AND ui_scope IS NULL) OR
          (mode = 'ui' AND ui_scope IS NOT NULL AND ui_scope IN ('interface_only', 'interface_and_solver'))
        ),
        environment_id TEXT NOT NULL REFERENCES environments(environment_id),
        requested_profile TEXT NOT NULL,
        resolved_profile TEXT,
        target_software_version TEXT,
        target_execution_id TEXT,
        status TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'claimed', 'running', 'reconciling', 'completed', 'failed', 'cancelled')),
        verdict TEXT CHECK (verdict IS NULL OR verdict IN ('passed', 'failed', 'incomplete', 'infra_error', 'timed_out', 'cancelled')),
        wait_reason TEXT,
        claimed_by_worker_id TEXT,
        lease_token TEXT,
        lease_generation INTEGER NOT NULL DEFAULT 0,
        lease_expires_at TEXT,
        queued_at TEXT NOT NULL,
        started_at TEXT,
        finished_at TEXT,
        solver_duration_ms INTEGER,
        result_json TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE(lab_run_id, attempt_number)
      );
      INSERT INTO run_attempts_v5 SELECT * FROM run_attempts;
      DROP TABLE run_attempts;
      ALTER TABLE run_attempts_v5 RENAME TO run_attempts;
      CREATE INDEX IF NOT EXISTS idx_attempts_queue ON run_attempts(status, mode, queued_at ASC);

      ALTER TABLE attempt_telemetry_summary ADD COLUMN gpu_devices_json TEXT NOT NULL DEFAULT '[]';
    `,
  },
];

export function applyMigrations(db: DatabaseSync): void {
  db.exec("PRAGMA journal_mode = WAL;");
  db.exec("PRAGMA foreign_keys = ON;");
  db.exec("PRAGMA busy_timeout = 5000;");
  db.exec(`
    CREATE TABLE IF NOT EXISTS schema_migrations (
      id TEXT PRIMARY KEY,
      applied_at TEXT NOT NULL
    );
  `);

  const appliedRows = db.prepare("SELECT id FROM schema_migrations").all() as Array<{ id: string }>;
  const applied = new Set(appliedRows.map((r) => r.id));

  for (const migration of MIGRATIONS) {
    if (applied.has(migration.id)) continue;
    if (migration.disableForeignKeys) {
      db.exec("PRAGMA foreign_keys = OFF;");
    }
    db.exec("BEGIN IMMEDIATE;");
    try {
      if (migration.preCheck) {
        migration.preCheck(db);
      }
      db.exec(migration.sql);
      db.prepare("INSERT INTO schema_migrations (id, applied_at) VALUES (?, ?)").run(
        migration.id,
        new Date().toISOString(),
      );
      db.exec("COMMIT;");
    } catch (error) {
      db.exec("ROLLBACK;");
      if (migration.disableForeignKeys) {
        db.exec("PRAGMA foreign_keys = ON;");
      }
      throw error;
    }
    if (migration.disableForeignKeys) {
      db.exec("PRAGMA foreign_keys = ON;");
      const fkViolations = db.prepare("PRAGMA foreign_key_check;").all();
      if (fkViolations.length > 0) {
        throw new Error(
          `Migration ${migration.id} left foreign key violations: ${JSON.stringify(fkViolations)}`,
        );
      }
    }
  }
}

export function seedDefaultEnvironments(db: DatabaseSync): void {
  const row = db.prepare("SELECT COUNT(*) as count FROM environments").get() as { count: number };
  if (row.count > 0) return;

  const now = new Date().toISOString();
  const defaults = [
    {
      environment_id: "env-solver-cpu",
      name: "Solver CPU (neutralny)",
      kind: "solver",
      supported_modes_json: JSON.stringify(["solver_headless"]),
      capabilities_json: JSON.stringify(["python3", "cpu", "cgroup-telemetry"]),
      target_key: "solver-runtime-cpu",
      default_profile: "solver-cpu-default",
      target_url: null,
      hardware_profile_json: JSON.stringify({
        cpu_cores: 8,
        ram_gib: 32,
        gpu_available: false,
        gpu_label: null,
      }),
    },
    {
      environment_id: "env-solver-gpu",
      name: "Solver GPU (neutralny)",
      kind: "solver",
      supported_modes_json: JSON.stringify(["solver_headless"]),
      capabilities_json: JSON.stringify(["python3", "cpu", "gpu", "nvidia-telemetry"]),
      target_key: "solver-runtime-gpu",
      default_profile: "solver-gpu-default",
      target_url: null,
      hardware_profile_json: JSON.stringify({
        cpu_cores: 8,
        ram_gib: 32,
        gpu_available: true,
        gpu_label: "Neutral CUDA Device",
      }),
    },
    {
      environment_id: "env-app-ui",
      name: "Aplikacja UI + Solver (neutralna)",
      kind: "combined",
      supported_modes_json: JSON.stringify(["ui"]),
      capabilities_json: JSON.stringify([
        "chromium",
        "playwright",
        "trace-zip",
        "solver-evidence-read",
      ]),
      target_key: "application-ui",
      default_profile: "chromium-headless",
      target_url: "http://target-app.internal:8080",
      hardware_profile_json: JSON.stringify({
        cpu_cores: 4,
        ram_gib: 16,
        gpu_available: false,
        gpu_label: null,
      }),
    },
  ];

  const stmt = db.prepare(`
    INSERT INTO environments (
      environment_id, name, kind, supported_modes_json, capabilities_json,
      target_key, default_profile, target_url, hardware_profile_json,
      status, created_at, updated_at
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'online', ?, ?)
  `);

  db.exec("BEGIN IMMEDIATE;");
  try {
    for (const env of defaults) {
      stmt.run(
        env.environment_id,
        env.name,
        env.kind,
        env.supported_modes_json,
        env.capabilities_json,
        env.target_key,
        env.default_profile,
        env.target_url,
        env.hardware_profile_json,
        now,
        now,
      );
    }
    db.exec("COMMIT;");
  } catch (error) {
    db.exec("ROLLBACK;");
    throw error;
  }
}
