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
  {
    id: "006_live_pipeline_stages_logs_and_stage4",
    sql: `
      ALTER TABLE lab_runs ADD COLUMN target_checkout TEXT;
      ALTER TABLE lab_runs ADD COLUMN target_commit TEXT;
      ALTER TABLE lab_runs ADD COLUMN provision_mode TEXT;

      ALTER TABLE run_attempts ADD COLUMN target_checkout TEXT;
      ALTER TABLE run_attempts ADD COLUMN target_commit TEXT;
      ALTER TABLE run_attempts ADD COLUMN provision_mode TEXT;

      CREATE TABLE IF NOT EXISTS attempt_stages (
        stage_id TEXT PRIMARY KEY,
        attempt_id TEXT NOT NULL REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        stage_key TEXT NOT NULL,
        title TEXT NOT NULL,
        position INTEGER NOT NULL,
        status TEXT NOT NULL DEFAULT 'pending' CHECK (
          status IN ('pending', 'running', 'completed', 'failed', 'skipped', 'cancelled')
        ),
        summary TEXT,
        started_at TEXT,
        finished_at TEXT,
        duration_ms INTEGER,
        updated_at TEXT NOT NULL,
        UNIQUE(attempt_id, stage_key)
      );

      CREATE INDEX IF NOT EXISTS idx_attempt_stages_attempt
        ON attempt_stages(attempt_id, position ASC);

      CREATE TABLE IF NOT EXISTS attempt_logs (
        log_id INTEGER PRIMARY KEY AUTOINCREMENT,
        attempt_id TEXT NOT NULL REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        stage_key TEXT NOT NULL,
        stream TEXT NOT NULL DEFAULT 'stdout' CHECK (
          stream IN ('build', 'system', 'step', 'stdout', 'stderr', 'verify')
        ),
        line TEXT NOT NULL,
        created_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_attempt_logs_attempt
        ON attempt_logs(attempt_id, log_id ASC);

      CREATE TABLE IF NOT EXISTS test_suites (
        suite_id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        description TEXT NOT NULL DEFAULT '',
        version_number INTEGER NOT NULL DEFAULT 1,
        scenario_ids_json TEXT NOT NULL DEFAULT '[]',
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS test_pipelines (
        pipeline_id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        description TEXT NOT NULL DEFAULT '',
        version_number INTEGER NOT NULL DEFAULT 1,
        stages_json TEXT NOT NULL DEFAULT '[]',
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS pipeline_runs (
        pipeline_run_id TEXT PRIMARY KEY,
        pipeline_id TEXT NOT NULL REFERENCES test_pipelines(pipeline_id) ON DELETE CASCADE,
        pipeline_version INTEGER NOT NULL,
        trigger_source TEXT NOT NULL DEFAULT 'portal' CHECK (
          trigger_source IN ('portal', 'ci', 'schedule', 'verification')
        ),
        environment_id TEXT,
        target_checkout TEXT,
        status TEXT NOT NULL DEFAULT 'queued' CHECK (
          status IN ('queued', 'running', 'completed', 'cancelled')
        ),
        verdict TEXT CHECK (
          verdict IS NULL OR verdict IN ('passed', 'failed', 'incomplete', 'infra_error', 'timed_out', 'cancelled')
        ),
        stage_states_json TEXT NOT NULL DEFAULT '[]',
        run_ids_json TEXT NOT NULL DEFAULT '[]',
        requested_by TEXT NOT NULL,
        idempotency_key TEXT UNIQUE,
        request_payload_hash TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_pipeline_runs_created
        ON pipeline_runs(created_at DESC);

      CREATE TABLE IF NOT EXISTS schedules (
        schedule_id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        target_kind TEXT NOT NULL CHECK (target_kind IN ('scenario', 'suite', 'pipeline')),
        target_id TEXT NOT NULL,
        environment_id TEXT,
        target_checkout TEXT,
        version_policy TEXT NOT NULL DEFAULT 'active' CHECK (version_policy IN ('active', 'latest')),
        interval_minutes INTEGER NOT NULL CHECK (interval_minutes >= 1),
        timezone TEXT NOT NULL DEFAULT 'UTC',
        enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
        last_triggered_at TEXT,
        next_run_at TEXT NOT NULL,
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS schedule_occurrences (
        occurrence_id TEXT PRIMARY KEY,
        schedule_id TEXT NOT NULL REFERENCES schedules(schedule_id) ON DELETE CASCADE,
        logical_key TEXT NOT NULL UNIQUE,
        scheduled_for TEXT NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('triggered', 'skipped_overlap', 'failed')),
        lab_run_id TEXT,
        pipeline_run_id TEXT,
        detail TEXT,
        created_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_schedule_occurrences_sched
        ON schedule_occurrences(schedule_id, created_at DESC);
    `,
  },
  {
    id: "007_fullmagvalid_auth_dedup_github_issues",
    sql: `
      CREATE TABLE IF NOT EXISTS users (
        user_id TEXT PRIMARY KEY,
        github_id INTEGER NOT NULL UNIQUE,
        github_login TEXT NOT NULL UNIQUE,
        display_name TEXT,
        avatar_url TEXT,
        role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('admin', 'member')),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        last_login_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS user_sessions (
        session_id TEXT PRIMARY KEY,
        user_id TEXT NOT NULL REFERENCES users(user_id) ON DELETE CASCADE,
        token_hash TEXT NOT NULL UNIQUE,
        expires_at TEXT NOT NULL,
        revoked_at TEXT,
        created_at TEXT NOT NULL,
        last_seen_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_user_sessions_user
        ON user_sessions(user_id, created_at DESC);

      CREATE TABLE IF NOT EXISTS api_tokens (
        token_id TEXT PRIMARY KEY,
        owner_user_id TEXT NOT NULL REFERENCES users(user_id) ON DELETE CASCADE,
        label TEXT NOT NULL,
        token_prefix TEXT NOT NULL,
        token_hash TEXT NOT NULL UNIQUE,
        scopes_json TEXT NOT NULL,
        worker_id TEXT,
        worker_type TEXT CHECK (worker_type IS NULL OR worker_type IN ('runner-solver', 'runner-ui')),
        allowed_environments_json TEXT NOT NULL DEFAULT '[]',
        created_at TEXT NOT NULL,
        last_used_at TEXT,
        revoked_at TEXT
      );

      CREATE INDEX IF NOT EXISTS idx_api_tokens_owner
        ON api_tokens(owner_user_id, created_at DESC);

      CREATE TABLE IF NOT EXISTS github_issue_links (
        link_id TEXT PRIMARY KEY,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        profile TEXT NOT NULL,
        repo TEXT NOT NULL,
        issue_number INTEGER NOT NULL,
        issue_url TEXT NOT NULL,
        state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'closed')),
        last_lab_run_id TEXT,
        last_commit_sha TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      CREATE UNIQUE INDEX IF NOT EXISTS idx_gh_issue_open_unique
        ON github_issue_links(scenario_id, profile)
        WHERE state = 'open';

      ALTER TABLE lab_runs ADD COLUMN target_dirty INTEGER NOT NULL DEFAULT 0 CHECK (target_dirty IN (0, 1));
      ALTER TABLE lab_runs ADD COLUMN validation_key TEXT;
      ALTER TABLE lab_runs ADD COLUMN machine_id TEXT;
      ALTER TABLE lab_runs ADD COLUMN triggered_by_user_id TEXT;
      ALTER TABLE lab_runs ADD COLUMN github_issue_number INTEGER;
      ALTER TABLE lab_runs ADD COLUMN github_issue_url TEXT;

      CREATE INDEX IF NOT EXISTS idx_lab_runs_validation_key
        ON lab_runs(validation_key, created_at DESC)
        WHERE validation_key IS NOT NULL;

      ALTER TABLE run_attempts ADD COLUMN target_dirty INTEGER NOT NULL DEFAULT 0 CHECK (target_dirty IN (0, 1));
    `,
  },
  {
    id: "008_phase0_soundness_and_frozen_campaigns",
    sql: `
      ALTER TABLE lab_runs ADD COLUMN requested_commit_sha TEXT;
      ALTER TABLE lab_runs ADD COLUMN executed_commit_sha TEXT;
      ALTER TABLE lab_runs ADD COLUMN commit_mismatch INTEGER NOT NULL DEFAULT 0 CHECK (commit_mismatch IN (0, 1));

      ALTER TABLE run_attempts ADD COLUMN requested_commit_sha TEXT;
      ALTER TABLE run_attempts ADD COLUMN executed_commit_sha TEXT;
      ALTER TABLE run_attempts ADD COLUMN commit_mismatch INTEGER NOT NULL DEFAULT 0 CHECK (commit_mismatch IN (0, 1));

      UPDATE lab_runs
         SET requested_commit_sha = target_commit,
             executed_commit_sha = target_commit
       WHERE target_commit IS NOT NULL AND requested_commit_sha IS NULL;

      UPDATE run_attempts
         SET requested_commit_sha = target_commit,
             executed_commit_sha = target_commit
       WHERE target_commit IS NOT NULL AND requested_commit_sha IS NULL;

      ALTER TABLE pipeline_runs ADD COLUMN target_commit TEXT;
      ALTER TABLE pipeline_runs ADD COLUMN target_dirty INTEGER NOT NULL DEFAULT 0 CHECK (target_dirty IN (0, 1));
      ALTER TABLE pipeline_runs ADD COLUMN force_rerun INTEGER NOT NULL DEFAULT 0 CHECK (force_rerun IN (0, 1));
      ALTER TABLE pipeline_runs ADD COLUMN frozen_stages_json TEXT;

      CREATE TABLE IF NOT EXISTS suite_runs (
        suite_run_id TEXT PRIMARY KEY,
        suite_id TEXT NOT NULL REFERENCES test_suites(suite_id) ON DELETE CASCADE,
        suite_version INTEGER NOT NULL,
        trigger_source TEXT NOT NULL DEFAULT 'portal' CHECK (
          trigger_source IN ('portal', 'ci', 'schedule', 'verification')
        ),
        environment_id TEXT,
        target_checkout TEXT,
        target_commit TEXT,
        target_dirty INTEGER NOT NULL DEFAULT 0 CHECK (target_dirty IN (0, 1)),
        force_rerun INTEGER NOT NULL DEFAULT 0 CHECK (force_rerun IN (0, 1)),
        status TEXT NOT NULL DEFAULT 'queued' CHECK (
          status IN ('queued', 'running', 'completed', 'cancelled')
        ),
        verdict TEXT CHECK (
          verdict IS NULL OR verdict IN ('passed', 'failed', 'incomplete', 'infra_error', 'timed_out', 'cancelled')
        ),
        frozen_items_json TEXT NOT NULL DEFAULT '[]',
        run_ids_json TEXT NOT NULL DEFAULT '[]',
        total_count INTEGER NOT NULL DEFAULT 0,
        passed_count INTEGER NOT NULL DEFAULT 0,
        failed_count INTEGER NOT NULL DEFAULT 0,
        incomplete_count INTEGER NOT NULL DEFAULT 0,
        requested_by TEXT NOT NULL,
        idempotency_key TEXT UNIQUE,
        request_payload_hash TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_suite_runs_created ON suite_runs(created_at DESC);
      CREATE INDEX IF NOT EXISTS idx_lab_runs_scenario_created ON lab_runs(scenario_id, created_at DESC);
      CREATE INDEX IF NOT EXISTS idx_lab_runs_executed_commit ON lab_runs(executed_commit_sha, created_at DESC)
        WHERE executed_commit_sha IS NOT NULL;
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
    {
      environment_id: "env-fullmag-ui",
      name: "Fullmag Control Room (Docker DEV checkout)",
      kind: "combined",
      supported_modes_json: JSON.stringify(["ui"]),
      capabilities_json: JSON.stringify([
        "chromium",
        "playwright",
        "trace-zip",
        "solver-evidence-read",
        "fullmag-checkout-provision",
      ]),
      target_key: "fullmag-control-room",
      default_profile: "fullmag-chromium",
      target_url: null,
      hardware_profile_json: JSON.stringify({
        cpu_cores: 8,
        ram_gib: 32,
        gpu_available: true,
        gpu_label: "Fullmag Docker DEV GPU/CPU",
      }),
    },
    {
      environment_id: "env-fullmag-solver",
      name: "Fullmag Solver (Docker DEV checkout)",
      kind: "solver",
      supported_modes_json: JSON.stringify(["solver_headless"]),
      capabilities_json: JSON.stringify([
        "python3",
        "cpu",
        "cgroup-telemetry",
        "fullmag-checkout-provision",
      ]),
      target_key: "fullmag-solver",
      default_profile: "fullmag-solver-cpu",
      target_url: null,
      hardware_profile_json: JSON.stringify({
        cpu_cores: 8,
        ram_gib: 32,
        gpu_available: false,
        gpu_label: null,
      }),
    },
  ];

  const stmt = db.prepare(`
    INSERT OR IGNORE INTO environments (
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
