import type { DatabaseSync } from "node:sqlite";

interface Migration {
  readonly id: string;
  readonly sql: string;
  readonly disableForeignKeys?: boolean;
  readonly preCheck?: (db: DatabaseSync) => void;
  readonly postCommit?: (db: DatabaseSync) => void;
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
  {
    id: "009_fullmagvalid_v2_revision_freshness_ingest",
    sql: `
      -- 1. Scenario & version taxonomy, evidence tier, execution adapter, lane, and impact watch paths
      ALTER TABLE scenarios ADD COLUMN test_level TEXT NOT NULL DEFAULT 'integration';
      ALTER TABLE scenarios ADD COLUMN purposes_json TEXT NOT NULL DEFAULT '["regression"]';
      ALTER TABLE scenarios ADD COLUMN product_area TEXT NOT NULL DEFAULT 'other';
      ALTER TABLE scenarios ADD COLUMN evidence_tier TEXT NOT NULL DEFAULT 'legacy_compat';
      ALTER TABLE scenarios ADD COLUMN execution_adapter TEXT NOT NULL DEFAULT 'fullmag_solver';
      ALTER TABLE scenarios ADD COLUMN requested_lane TEXT;
      ALTER TABLE scenarios ADD COLUMN repo_suite_key TEXT;
      ALTER TABLE scenarios ADD COLUMN watch_paths_json TEXT NOT NULL DEFAULT '[]';
      ALTER TABLE scenarios ADD COLUMN catalog_managed INTEGER NOT NULL DEFAULT 0 CHECK (catalog_managed IN (0, 1));

      ALTER TABLE scenario_versions ADD COLUMN test_level TEXT NOT NULL DEFAULT 'integration';
      ALTER TABLE scenario_versions ADD COLUMN purposes_json TEXT NOT NULL DEFAULT '["regression"]';
      ALTER TABLE scenario_versions ADD COLUMN product_area TEXT NOT NULL DEFAULT 'other';
      ALTER TABLE scenario_versions ADD COLUMN evidence_tier TEXT NOT NULL DEFAULT 'legacy_compat';
      ALTER TABLE scenario_versions ADD COLUMN execution_adapter TEXT NOT NULL DEFAULT 'fullmag_solver';
      ALTER TABLE scenario_versions ADD COLUMN requested_lane TEXT;
      ALTER TABLE scenario_versions ADD COLUMN repo_suite_key TEXT;
      ALTER TABLE scenario_versions ADD COLUMN watch_paths_json TEXT NOT NULL DEFAULT '[]';

      -- Backfill existing scenario_versions (Choice 2a: strict evidence for fullmag-* targets, legacy_compat for neutral self-tests)
      UPDATE scenario_versions
         SET execution_adapter = CASE
               WHEN mode = 'ui' THEN 'playwright_ui'
               ELSE 'fullmag_solver'
             END,
             test_level = CASE
               WHEN mode = 'ui' THEN 'ui_e2e'
               ELSE 'physics_validation'
             END,
             product_area = CASE
               WHEN target_key LIKE 'fullmag-control-room%' OR mode = 'ui' THEN 'control_room'
               WHEN target_key LIKE 'fullmag-solver%' THEN 'fdm'
               ELSE 'other'
             END,
             evidence_tier = CASE
               WHEN target_key LIKE 'fullmag%' AND mode = 'ui' AND ui_scope = 'interface_only' THEN 'runtime_api'
               WHEN target_key LIKE 'fullmag%' THEN 'runtime_solver'
               ELSE 'legacy_compat'
             END;

      UPDATE scenarios
         SET execution_adapter = COALESCE(
               (SELECT sv.execution_adapter FROM scenario_versions sv WHERE sv.version_id = scenarios.latest_version_id),
               CASE WHEN mode = 'ui' THEN 'playwright_ui' ELSE 'fullmag_solver' END
             ),
             test_level = COALESCE(
               (SELECT sv.test_level FROM scenario_versions sv WHERE sv.version_id = scenarios.latest_version_id),
               CASE WHEN mode = 'ui' THEN 'ui_e2e' ELSE 'physics_validation' END
             ),
             product_area = COALESCE(
               (SELECT sv.product_area FROM scenario_versions sv WHERE sv.version_id = scenarios.latest_version_id),
               'other'
             ),
             evidence_tier = COALESCE(
               (SELECT sv.evidence_tier FROM scenario_versions sv WHERE sv.version_id = scenarios.latest_version_id),
               'legacy_compat'
             );

      -- 2. Provenance, build identity, lanes, target revision intent, and external CI metadata on runs & attempts
      ALTER TABLE lab_runs ADD COLUMN requested_target_kind TEXT;
      ALTER TABLE lab_runs ADD COLUMN requested_ref TEXT;
      ALTER TABLE lab_runs ADD COLUMN requested_node_id TEXT;
      ALTER TABLE lab_runs ADD COLUMN requested_lane TEXT;
      ALTER TABLE lab_runs ADD COLUMN executed_commit_date TEXT;
      ALTER TABLE lab_runs ADD COLUMN executed_worktree_state TEXT;
      ALTER TABLE lab_runs ADD COLUMN executed_source_snapshot_sha256 TEXT;
      ALTER TABLE lab_runs ADD COLUMN executed_built_at_utc TEXT;
      ALTER TABLE lab_runs ADD COLUMN executed_product_version TEXT;
      ALTER TABLE lab_runs ADD COLUMN resolved_lane TEXT;
      ALTER TABLE lab_runs ADD COLUMN provenance_completeness TEXT NOT NULL DEFAULT 'legacy';
      ALTER TABLE lab_runs ADD COLUMN missing_provenance_fields_json TEXT NOT NULL DEFAULT '[]';
      ALTER TABLE lab_runs ADD COLUMN external_source TEXT;
      ALTER TABLE lab_runs ADD COLUMN external_run_id TEXT;
      ALTER TABLE lab_runs ADD COLUMN external_run_attempt INTEGER;
      ALTER TABLE lab_runs ADD COLUMN external_job_id TEXT;
      ALTER TABLE lab_runs ADD COLUMN external_job_url TEXT;
      ALTER TABLE lab_runs ADD COLUMN external_pr_number INTEGER;
      ALTER TABLE lab_runs ADD COLUMN ingest_idempotency_key TEXT;

      ALTER TABLE run_attempts ADD COLUMN requested_target_kind TEXT;
      ALTER TABLE run_attempts ADD COLUMN requested_ref TEXT;
      ALTER TABLE run_attempts ADD COLUMN requested_node_id TEXT;
      ALTER TABLE run_attempts ADD COLUMN requested_lane TEXT;
      ALTER TABLE run_attempts ADD COLUMN executed_commit_date TEXT;
      ALTER TABLE run_attempts ADD COLUMN executed_worktree_state TEXT;
      ALTER TABLE run_attempts ADD COLUMN executed_source_snapshot_sha256 TEXT;
      ALTER TABLE run_attempts ADD COLUMN executed_built_at_utc TEXT;
      ALTER TABLE run_attempts ADD COLUMN executed_product_version TEXT;
      ALTER TABLE run_attempts ADD COLUMN resolved_lane TEXT;
      ALTER TABLE run_attempts ADD COLUMN provenance_completeness TEXT NOT NULL DEFAULT 'legacy';
      ALTER TABLE run_attempts ADD COLUMN missing_provenance_fields_json TEXT NOT NULL DEFAULT '[]';
      ALTER TABLE run_attempts ADD COLUMN external_source TEXT;
      ALTER TABLE run_attempts ADD COLUMN external_run_id TEXT;
      ALTER TABLE run_attempts ADD COLUMN external_run_attempt INTEGER;
      ALTER TABLE run_attempts ADD COLUMN external_job_id TEXT;
      ALTER TABLE run_attempts ADD COLUMN external_job_url TEXT;
      ALTER TABLE run_attempts ADD COLUMN external_pr_number INTEGER;

      -- 3. Multi-node worker binding & campaign target selection metadata
      ALTER TABLE workers ADD COLUMN node_id TEXT;
      ALTER TABLE test_suites ADD COLUMN selector_json TEXT;

      ALTER TABLE suite_runs ADD COLUMN target_ref_kind TEXT;
      ALTER TABLE suite_runs ADD COLUMN target_ref TEXT;
      ALTER TABLE suite_runs ADD COLUMN target_node_id TEXT;

      ALTER TABLE pipeline_runs ADD COLUMN target_ref_kind TEXT;
      ALTER TABLE pipeline_runs ADD COLUMN target_ref TEXT;
      ALTER TABLE pipeline_runs ADD COLUMN target_node_id TEXT;

      ALTER TABLE schedules ADD COLUMN target_ref_kind TEXT;
      ALTER TABLE schedules ADD COLUMN target_ref TEXT;
      ALTER TABLE schedules ADD COLUMN target_node_id TEXT;

      -- 4. Multi-node provisioner registry (replaces in-memory provisionerState singleton)
      CREATE TABLE IF NOT EXISTS runner_nodes (
        node_id TEXT PRIMARY KEY,
        hostname TEXT NOT NULL,
        display_name TEXT NOT NULL,
        main_repo TEXT,
        checkouts_json TEXT NOT NULL DEFAULT '[]',
        capabilities_json TEXT NOT NULL DEFAULT '[]',
        gpu_available INTEGER NOT NULL DEFAULT 0 CHECK (gpu_available IN (0, 1)),
        gpu_label TEXT,
        last_heartbeat_at TEXT NOT NULL,
        created_at TEXT NOT NULL
      );

      -- 5. Per-test-case records for unit, contract, repo_command, and CI-ingested suites
      CREATE TABLE IF NOT EXISTS attempt_test_cases (
        case_id TEXT PRIMARY KEY,
        attempt_id TEXT NOT NULL REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        suite_name TEXT,
        status TEXT NOT NULL CHECK (status IN ('passed', 'failed', 'skipped', 'error')),
        duration_ms REAL,
        message TEXT,
        created_at TEXT NOT NULL
      );

      -- 6. Continuous remote ref monitor (origin/master, tracked branches, open PRs)
      CREATE TABLE IF NOT EXISTS remote_refs (
        ref_name TEXT PRIMARY KEY,
        ref_kind TEXT NOT NULL CHECK (ref_kind IN ('branch', 'pr')),
        commit_sha TEXT NOT NULL,
        commit_date TEXT,
        commit_title TEXT,
        pr_number INTEGER,
        pr_title TEXT,
        pr_base_ref TEXT,
        source TEXT NOT NULL CHECK (source IN ('github_api', 'provisioner_git')),
        synced_at TEXT NOT NULL
      );

      -- 7. Cached Git commit diffs (used for impact/staleness analysis AND Git-aware GitHub Issues ancestry)
      CREATE TABLE IF NOT EXISTS commit_diffs (
        base_sha TEXT NOT NULL,
        head_sha TEXT NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('ahead', 'behind', 'diverged', 'identical', 'unknown')),
        ahead_by INTEGER NOT NULL DEFAULT 0,
        behind_by INTEGER NOT NULL DEFAULT 0,
        changed_files_json TEXT NOT NULL DEFAULT '[]',
        source TEXT NOT NULL CHECK (source IN ('github_api', 'provisioner_git')),
        synced_at TEXT NOT NULL,
        PRIMARY KEY (base_sha, head_sha)
      );

      CREATE INDEX IF NOT EXISTS idx_lab_runs_scenario_verdict_commit
        ON lab_runs(scenario_id, executed_commit_sha, created_at DESC);
      CREATE UNIQUE INDEX IF NOT EXISTS idx_lab_runs_ingest_key
        ON lab_runs(ingest_idempotency_key)
        WHERE ingest_idempotency_key IS NOT NULL;
      CREATE INDEX IF NOT EXISTS idx_attempt_cases_attempt
        ON attempt_test_cases(attempt_id, status);
      CREATE INDEX IF NOT EXISTS idx_remote_refs_kind_synced
        ON remote_refs(ref_kind, synced_at DESC);
    `,
  },
  {
    id: "010_fullmagvalid_v3_studies_campaigns_metrics",
    sql: `
      -- 1. Study metadata on scenarios and scenario_versions
      ALTER TABLE scenarios ADD COLUMN source_kind TEXT;
      ALTER TABLE scenarios ADD COLUMN study_family TEXT;

      ALTER TABLE scenario_versions ADD COLUMN source_kind TEXT;
      ALTER TABLE scenario_versions ADD COLUMN study_family TEXT;
      ALTER TABLE scenario_versions ADD COLUMN default_variants_json TEXT NOT NULL DEFAULT '[]';
      ALTER TABLE scenario_versions ADD COLUMN fidelity_diagnostics_json TEXT NOT NULL DEFAULT '[]';

      -- 2. Structured solver execution spec, 3-part verdict, and campaign membership on runs & attempts
      ALTER TABLE lab_runs ADD COLUMN solver_engine TEXT;
      ALTER TABLE lab_runs ADD COLUMN discretization TEXT;
      ALTER TABLE lab_runs ADD COLUMN device TEXT;
      ALTER TABLE lab_runs ADD COLUMN precision TEXT;
      ALTER TABLE lab_runs ADD COLUMN requested_solver_spec_json TEXT;
      ALTER TABLE lab_runs ADD COLUMN resolved_solver_spec_json TEXT;
      ALTER TABLE lab_runs ADD COLUMN execution_status TEXT;
      ALTER TABLE lab_runs ADD COLUMN fidelity_status TEXT;
      ALTER TABLE lab_runs ADD COLUMN fidelity_checks_json TEXT NOT NULL DEFAULT '[]';
      ALTER TABLE lab_runs ADD COLUMN physics_verdict TEXT;
      ALTER TABLE lab_runs ADD COLUMN campaign_id TEXT;
      ALTER TABLE lab_runs ADD COLUMN campaign_node_id TEXT;
      ALTER TABLE lab_runs ADD COLUMN sweep_param_name TEXT;
      ALTER TABLE lab_runs ADD COLUMN sweep_param_value TEXT;
      ALTER TABLE lab_runs ADD COLUMN progress_pct REAL;

      ALTER TABLE run_attempts ADD COLUMN solver_engine TEXT;
      ALTER TABLE run_attempts ADD COLUMN discretization TEXT;
      ALTER TABLE run_attempts ADD COLUMN device TEXT;
      ALTER TABLE run_attempts ADD COLUMN precision TEXT;
      ALTER TABLE run_attempts ADD COLUMN requested_solver_spec_json TEXT;
      ALTER TABLE run_attempts ADD COLUMN resolved_solver_spec_json TEXT;
      ALTER TABLE run_attempts ADD COLUMN execution_status TEXT;
      ALTER TABLE run_attempts ADD COLUMN fidelity_status TEXT;
      ALTER TABLE run_attempts ADD COLUMN fidelity_checks_json TEXT NOT NULL DEFAULT '[]';
      ALTER TABLE run_attempts ADD COLUMN physics_verdict TEXT;
      ALTER TABLE run_attempts ADD COLUMN campaign_id TEXT;
      ALTER TABLE run_attempts ADD COLUMN campaign_node_id TEXT;
      ALTER TABLE run_attempts ADD COLUMN sweep_param_name TEXT;
      ALTER TABLE run_attempts ADD COLUMN sweep_param_value TEXT;
      ALTER TABLE run_attempts ADD COLUMN progress_pct REAL;

      -- 3. Comparison & Convergence Campaigns (DAG orchestration across variants, sweeps & MuMax3 oracle)
      CREATE TABLE IF NOT EXISTS comparison_campaigns (
        campaign_id TEXT PRIMARY KEY,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        version_id TEXT NOT NULL REFERENCES scenario_versions(version_id),
        title TEXT NOT NULL,
        target_ref_kind TEXT,
        target_ref TEXT,
        target_checkout TEXT,
        target_commit_sha TEXT,
        target_node_id TEXT,
        target_dirty INTEGER NOT NULL DEFAULT 0 CHECK (target_dirty IN (0, 1)),
        baseline_mode TEXT NOT NULL DEFAULT 'baseline_variant' CHECK (
          baseline_mode IN ('oracle_mumax3', 'baseline_variant', 'analytical')
        ),
        baseline_run_id TEXT,
        sweep_param_name TEXT,
        sweep_param_unit TEXT,
        status TEXT NOT NULL DEFAULT 'queued' CHECK (
          status IN ('queued', 'running', 'completed', 'cancelled')
        ),
        plan_nodes_json TEXT NOT NULL DEFAULT '[]',
        plan_edges_json TEXT NOT NULL DEFAULT '[]',
        run_ids_json TEXT NOT NULL DEFAULT '[]',
        requested_by TEXT NOT NULL,
        idempotency_key TEXT UNIQUE,
        request_payload_hash TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      -- 4. Indexed numeric metrics per attempt (powers convergence plots & checkout regression trends)
      CREATE TABLE IF NOT EXISTS attempt_numeric_metrics (
        metric_id TEXT PRIMARY KEY,
        attempt_id TEXT NOT NULL REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        lab_run_id TEXT NOT NULL REFERENCES lab_runs(lab_run_id) ON DELETE CASCADE,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        version_id TEXT NOT NULL REFERENCES scenario_versions(version_id),
        campaign_id TEXT,
        metric_key TEXT NOT NULL,
        unit TEXT NOT NULL DEFAULT '1',
        actual_value REAL NOT NULL,
        expected_value REAL,
        abs_error REAL,
        rel_error REAL,
        tolerance_budget_pct REAL,
        solver_engine TEXT NOT NULL DEFAULT 'fullmag',
        discretization TEXT,
        device TEXT NOT NULL DEFAULT 'cpu',
        precision TEXT NOT NULL DEFAULT 'double',
        variant_label TEXT NOT NULL DEFAULT 'default',
        sweep_param_name TEXT,
        sweep_param_numeric REAL,
        commit_sha TEXT,
        commit_date TEXT,
        ref_name TEXT,
        is_dirty INTEGER NOT NULL DEFAULT 0 CHECK (is_dirty IN (0, 1)),
        verdict TEXT,
        duration_ms INTEGER,
        vram_peak_bytes INTEGER,
        ram_peak_bytes INTEGER,
        gpu_label TEXT,
        created_at TEXT NOT NULL,
        UNIQUE(attempt_id, metric_key)
      );

      -- 5. Independent MuMax3 Oracle cache (keyed by script SHA + MuMax3 version + GPU arch, NOT Fullmag commit)
      CREATE TABLE IF NOT EXISTS oracle_result_cache (
        oracle_cache_key TEXT PRIMARY KEY,
        script_sha256 TEXT NOT NULL,
        oracle_version TEXT NOT NULL,
        gpu_arch TEXT NOT NULL,
        lab_run_id TEXT NOT NULL REFERENCES lab_runs(lab_run_id) ON DELETE CASCADE,
        attempt_id TEXT NOT NULL REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        observables_json TEXT NOT NULL DEFAULT '{}',
        series_json TEXT,
        created_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_lab_runs_campaign
        ON lab_runs(campaign_id, created_at ASC)
        WHERE campaign_id IS NOT NULL;
      CREATE INDEX IF NOT EXISTS idx_campaigns_scenario_created
        ON comparison_campaigns(scenario_id, created_at DESC);
      CREATE INDEX IF NOT EXISTS idx_numeric_metrics_trends
        ON attempt_numeric_metrics(scenario_id, metric_key, solver_engine, discretization, device, precision, created_at ASC);
      CREATE INDEX IF NOT EXISTS idx_numeric_metrics_campaign
        ON attempt_numeric_metrics(campaign_id, metric_key)
        WHERE campaign_id IS NOT NULL;
      CREATE INDEX IF NOT EXISTS idx_oracle_cache_script
        ON oracle_result_cache(script_sha256, created_at DESC);
    `,
  },
  {
    id: "011_multi_gpu_per_uuid_scheduling",
    sql: `
      -- Replace coarse (environment_id, resource_kind) exclusivity with:
      -- 1. Physical GPU UUID exclusivity across environments and container hostnames
      -- 2. Environment + resource_kind exclusivity for non-GPU resources (browser_session, CPU solver_compute)
      DROP INDEX IF EXISTS idx_reservations_exclusive_active;

      ALTER TABLE resource_reservations ADD COLUMN node_id TEXT;
      ALTER TABLE resource_reservations ADD COLUMN gpu_uuid TEXT;
      ALTER TABLE resource_reservations ADD COLUMN gpu_model TEXT;

      CREATE UNIQUE INDEX IF NOT EXISTS idx_reservations_exclusive_gpu_active
        ON resource_reservations(gpu_uuid COLLATE NOCASE)
        WHERE status IN ('active', 'held_reconciling') AND gpu_uuid IS NOT NULL;

      CREATE UNIQUE INDEX IF NOT EXISTS idx_reservations_exclusive_env_active
        ON resource_reservations(environment_id, resource_kind)
        WHERE status IN ('active', 'held_reconciling') AND gpu_uuid IS NULL;

      CREATE INDEX IF NOT EXISTS idx_reservations_node_gpu
        ON resource_reservations(node_id, gpu_uuid, status);

      -- Per-node and per-worker visible GPU device inventories (NULL on workers = legacy unspecified)
      ALTER TABLE runner_nodes ADD COLUMN gpu_devices_json TEXT NOT NULL DEFAULT '[]';
      ALTER TABLE workers ADD COLUMN gpu_devices_json TEXT;

      -- Allocated and runtime-confirmed GPU & host provenance on attempts, runs, and indexed metrics
      ALTER TABLE run_attempts ADD COLUMN allocated_node_id TEXT;
      ALTER TABLE run_attempts ADD COLUMN allocated_gpu_uuid TEXT;
      ALTER TABLE run_attempts ADD COLUMN allocated_gpu_model TEXT;
      ALTER TABLE run_attempts ADD COLUMN confirmed_gpu_uuid TEXT;
      ALTER TABLE run_attempts ADD COLUMN confirmed_gpu_model TEXT;

      ALTER TABLE lab_runs ADD COLUMN allocated_node_id TEXT;
      ALTER TABLE lab_runs ADD COLUMN allocated_gpu_uuid TEXT;
      ALTER TABLE lab_runs ADD COLUMN allocated_gpu_model TEXT;
      ALTER TABLE lab_runs ADD COLUMN confirmed_gpu_uuid TEXT;
      ALTER TABLE lab_runs ADD COLUMN confirmed_gpu_model TEXT;

      ALTER TABLE attempt_numeric_metrics ADD COLUMN node_id TEXT;
      ALTER TABLE attempt_numeric_metrics ADD COLUMN gpu_uuid TEXT;
      ALTER TABLE attempt_numeric_metrics ADD COLUMN gpu_model TEXT;
    `,
  },
  {
    id: "012_fullmagvalid_v4_platform_and_stage_recorder",
    sql: `
      -- 1. Trwała kolejka provisionera z oddzielnym szybkim pasem cleanup/reconcile i TTL dzierżawy
      CREATE TABLE IF NOT EXISTS provision_jobs (
        job_id TEXT PRIMARY KEY,
        attempt_id TEXT REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        node_id TEXT NOT NULL,
        lane TEXT NOT NULL CHECK (lane IN ('build_up', 'cleanup', 'reconcile', 'fast_rpc')),
        priority INTEGER NOT NULL DEFAULT 50,
        status TEXT NOT NULL DEFAULT 'queued' CHECK (
          status IN ('queued', 'claimed', 'completed', 'failed', 'cancelled')
        ),
        slot_id TEXT,
        requested_commit_sha TEXT,
        payload_json TEXT NOT NULL,
        result_json TEXT,
        error_code TEXT,
        error_detail TEXT,
        claimed_by TEXT,
        lease_expires_at TEXT,
        attempt_count INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        finished_at TEXT
      );

      CREATE INDEX IF NOT EXISTS idx_provision_jobs_claim
        ON provision_jobs(node_id, lane, status, priority DESC, created_at ASC);

      CREATE INDEX IF NOT EXISTS idx_provision_jobs_lease
        ON provision_jobs(status, lease_expires_at)
        WHERE status = 'claimed';

      CREATE INDEX IF NOT EXISTS idx_provision_jobs_attempt
        ON provision_jobs(attempt_id, status);

      -- 2. Rejestr slotów valid-slot-1..K na węzłach wykonawczych
      CREATE TABLE IF NOT EXISTS provision_slots (
        node_id TEXT NOT NULL,
        slot_id TEXT NOT NULL,
        compose_project TEXT NOT NULL,
        state TEXT NOT NULL CHECK (
          state IN ('empty', 'preparing', 'warm_idle', 'promoting_frontend', 'leased', 'resetting', 'evicting', 'quarantined_blocked')
        ),
        current_commit_sha TEXT,
        frontend_ready INTEGER NOT NULL DEFAULT 0 CHECK (frontend_ready IN (0, 1)),
        leased_attempt_id TEXT,
        leased_recorder_session_id TEXT,
        free_disk_bytes INTEGER,
        block_reason TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (node_id, slot_id)
      );

      -- 3. Sesje interaktywnego nagrywania UI (Mode A + Mode B)
      CREATE TABLE IF NOT EXISTS ui_recorder_sessions (
        recorder_session_id TEXT PRIMARY KEY,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        base_version_id TEXT REFERENCES scenario_versions(version_id),
        mode TEXT NOT NULL CHECK (mode IN ('local_headed', 'remote_stream')),
        node_id TEXT NOT NULL DEFAULT 'local_workstation',
        slot_id TEXT,
        target_commit_sha TEXT NOT NULL,
        webgl_profile TEXT NOT NULL DEFAULT 'swiftshader' CHECK (webgl_profile IN ('swiftshader', 'nvidia_egl')),
        viewport_spec TEXT NOT NULL DEFAULT '1440x900',
        seal_modifier TEXT NOT NULL DEFAULT 'ctrl' CHECK (seal_modifier IN ('ctrl', 'alt')),
        background_tracking TEXT NOT NULL DEFAULT 'track' CHECK (background_tracking IN ('track', 'ignore_explore')),
        status TEXT NOT NULL DEFAULT 'provisioning' CHECK (
          status IN ('provisioning', 'dirty_prep', 'recording', 'saving', 'closed', 'failed')
        ),
        auto_seed_captured INTEGER NOT NULL DEFAULT 0 CHECK (auto_seed_captured IN (0, 1)),
        draft_ui_seed_json TEXT,
        draft_ui_stages_json TEXT NOT NULL DEFAULT '[]',
        custom_blocks_json TEXT NOT NULL DEFAULT '{}',
        owner_user_id TEXT NOT NULL,
        lease_expires_at TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );

      -- 4. Rozszerzenie werdyktu UI (GuardianSuite), wieloetapowej proweniencji, archiwizacji i katalogu Git vs Exploratory
      ALTER TABLE scenarios ADD COLUMN catalog_tier TEXT NOT NULL DEFAULT 'exploratory'
        CHECK (catalog_tier IN ('exploratory', 'pr_gate', 'release_gate'));
      ALTER TABLE scenarios ADD COLUMN archived_at TEXT;
      ALTER TABLE scenarios ADD COLUMN archived_by TEXT;

      ALTER TABLE scenario_versions ADD COLUMN ui_seed_json TEXT;
      ALTER TABLE scenario_versions ADD COLUMN ui_stages_json TEXT;
      ALTER TABLE scenario_versions ADD COLUMN ui_guardian_policy_json TEXT;
      ALTER TABLE scenario_versions ADD COLUMN webgl_profile TEXT;

      ALTER TABLE lab_runs ADD COLUMN functional_verdict TEXT;
      ALTER TABLE lab_runs ADD COLUMN visual_hygiene TEXT
        CHECK (visual_hygiene IS NULL OR visual_hygiene IN ('clean', 'warning', 'failed', 'not_applicable'));
      ALTER TABLE lab_runs ADD COLUMN guardian_summary_json TEXT;
      ALTER TABLE lab_runs ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1));

      ALTER TABLE run_attempts ADD COLUMN functional_verdict TEXT;
      ALTER TABLE run_attempts ADD COLUMN visual_hygiene TEXT
        CHECK (visual_hygiene IS NULL OR visual_hygiene IN ('clean', 'warning', 'failed', 'not_applicable'));
      ALTER TABLE run_attempts ADD COLUMN guardian_summary_json TEXT;
      ALTER TABLE run_attempts ADD COLUMN stages_provenance_json TEXT;
      ALTER TABLE run_attempts ADD COLUMN fem_gpu_receipt_json TEXT;
      ALTER TABLE run_attempts ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1));

      -- 5. Zespołowy RBAC, zasada dwóch par oczu, wygasanie tokenów i dziennik audytu bezpieczeństwa
      ALTER TABLE users ADD COLUMN rbac_role TEXT NOT NULL DEFAULT 'member'
        CHECK (rbac_role IN ('viewer', 'member', 'scientific_reviewer', 'admin'));
      UPDATE users SET rbac_role = role;

      ALTER TABLE api_tokens ADD COLUMN expires_at TEXT;

      CREATE TABLE IF NOT EXISTS scientific_reviews (
        review_id TEXT PRIMARY KEY,
        scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
        version_id TEXT NOT NULL REFERENCES scenario_versions(version_id) ON DELETE CASCADE,
        review_kind TEXT NOT NULL CHECK (review_kind IN ('criteria_change_approval', 'exploratory_fidelity_waiver')),
        author_user_id TEXT NOT NULL,
        reviewer_user_id TEXT NOT NULL CHECK (reviewer_user_id <> author_user_id),
        rationale TEXT NOT NULL,
        diff_hash TEXT NOT NULL,
        created_at TEXT NOT NULL
      );

      CREATE TABLE IF NOT EXISTS security_audit_log (
        audit_id INTEGER PRIMARY KEY AUTOINCREMENT,
        actor_kind TEXT NOT NULL CHECK (actor_kind IN ('user', 'api_token', 'system')),
        actor_id TEXT NOT NULL,
        action TEXT NOT NULL,
        target_type TEXT NOT NULL,
        target_id TEXT,
        ip_address TEXT,
        metadata_json TEXT NOT NULL DEFAULT '{}',
        created_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_security_audit_created
        ON security_audit_log(created_at DESC);

      -- 6. Indeks pokrywający dla szybkiej paginacji kursorowej GET /api/runs
      CREATE INDEX IF NOT EXISTS idx_lab_runs_cursor
        ON lab_runs(created_at DESC, lab_run_id DESC);

      CREATE INDEX IF NOT EXISTS idx_reservations_attempt
        ON resource_reservations(attempt_id, acquired_at ASC);

      CREATE INDEX IF NOT EXISTS idx_attempt_evidence_attempt
        ON attempt_evidence(attempt_id, observed_at ASC);
    `,
  },
  {
    id: "013_queue_and_history_indexes",
    sql: `
      CREATE INDEX IF NOT EXISTS idx_lab_runs_version_cursor ON lab_runs(scenario_id, version_id, created_at DESC, lab_run_id DESC);
      CREATE INDEX IF NOT EXISTS idx_evidence_attempt_passed ON attempt_evidence(attempt_id, passed);
    `,
  },
  {
    id: "014_oracle_cache_v4_attestation",
    sql: `
      ALTER TABLE oracle_result_cache ADD COLUMN epilogue_version TEXT NOT NULL DEFAULT 'fmv-epilogue-v2';
      ALTER TABLE oracle_result_cache ADD COLUMN observables_path TEXT;
      ALTER TABLE oracle_result_cache ADD COLUMN observables_sha256 TEXT;
      ALTER TABLE oracle_result_cache ADD COLUMN series_path TEXT;
      ALTER TABLE oracle_result_cache ADD COLUMN series_sha256 TEXT;
      ALTER TABLE oracle_result_cache ADD COLUMN ovf_path TEXT;
      ALTER TABLE oracle_result_cache ADD COLUMN ovf_sha256 TEXT;

      UPDATE oracle_result_cache
         SET epilogue_version = 'fmv-epilogue-v2'
       WHERE epilogue_version = 'ovf_epilogue_v2';

      CREATE INDEX IF NOT EXISTS idx_oracle_cache_v4_lookup
        ON oracle_result_cache(script_sha256, oracle_version, epilogue_version, created_at DESC);
    `,
  },
  {
    id: "015_ui_recorder_resource_reservations",
    // Only the child table changes. Keep foreign keys on so INSERT validates each
    // lease before COMMIT without a post-commit scan of unrelated run history.
    preCheck(db: DatabaseSync) {
      // DROP TABLE with FK enforcement would cascade into any unexpected child.
      const dependent = db
        .prepare(
          `SELECT s.name
             FROM sqlite_schema AS s JOIN pragma_foreign_key_list(s.name) AS fk
            WHERE s.type = 'table' AND fk."table" = 'resource_reservations' COLLATE NOCASE
            LIMIT 1`,
        )
        .get();
      if (dependent) {
        throw new Error(`Migration 015 aborted: '${dependent.name}' references resource_reservations.`);
      }
    },
    sql: `
      CREATE TABLE resource_reservations_v15 (
        reservation_id TEXT PRIMARY KEY,
        attempt_id TEXT REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
        recorder_session_id TEXT REFERENCES ui_recorder_sessions(recorder_session_id) ON DELETE CASCADE,
        environment_id TEXT NOT NULL REFERENCES environments(environment_id),
        resource_kind TEXT NOT NULL CHECK (resource_kind IN ('browser_session', 'solver_compute')),
        node_id TEXT,
        gpu_uuid TEXT,
        gpu_model TEXT,
        lease_generation INTEGER NOT NULL,
        holder_worker_id TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'released', 'held_reconciling')),
        acquired_at TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        released_at TEXT,
        CHECK (attempt_id IS NOT NULL OR recorder_session_id IS NOT NULL)
      );

      INSERT INTO resource_reservations_v15 (
        reservation_id, attempt_id, recorder_session_id, environment_id, resource_kind,
        node_id, gpu_uuid, gpu_model, lease_generation, holder_worker_id,
        status, acquired_at, expires_at, released_at
      )
      SELECT
        reservation_id, attempt_id, NULL, environment_id, resource_kind,
        node_id, gpu_uuid, gpu_model, lease_generation, holder_worker_id,
        status, acquired_at, expires_at, released_at
      FROM resource_reservations;

      DROP TABLE resource_reservations;
      ALTER TABLE resource_reservations_v15 RENAME TO resource_reservations;

      CREATE INDEX IF NOT EXISTS idx_reservations_active
        ON resource_reservations(environment_id, resource_kind, status);

      CREATE UNIQUE INDEX IF NOT EXISTS idx_reservations_exclusive_gpu_active
        ON resource_reservations(gpu_uuid COLLATE NOCASE)
        WHERE status IN ('active', 'held_reconciling') AND gpu_uuid IS NOT NULL;

      CREATE UNIQUE INDEX IF NOT EXISTS idx_reservations_exclusive_env_active
        ON resource_reservations(environment_id, resource_kind)
        WHERE status IN ('active', 'held_reconciling') AND gpu_uuid IS NULL;

      CREATE INDEX IF NOT EXISTS idx_reservations_node_gpu
        ON resource_reservations(node_id, gpu_uuid, status);

      CREATE INDEX IF NOT EXISTS idx_reservations_attempt
        ON resource_reservations(attempt_id, acquired_at ASC);

      CREATE INDEX IF NOT EXISTS idx_reservations_recorder_session
        ON resource_reservations(recorder_session_id, status)
        WHERE recorder_session_id IS NOT NULL;
    `,
  },
  {
    id: "016_remote_diff_bases",
    sql: `
      -- Match getMissingDiffPairs so each background poll can stream distinct
      -- revisions without fetching the full run rows on the Hub's request thread.
      CREATE INDEX IF NOT EXISTS idx_lab_runs_diff_base
        ON lab_runs(lower(trim(executed_commit_sha)))
        WHERE status = 'completed'
          AND verdict IN ('passed', 'failed')
          AND target_dirty = 0 AND commit_mismatch = 0
          AND executed_commit_sha IS NOT NULL;
    `,
  },
  {
    id: "017_node_build_inventory",
    sql: `
      -- Per-node inventory of built Fullmag backend packages in fullmag-shared-packages-v1,
      -- protected shared volumes status, and latest post-build cleanup report.
      CREATE TABLE IF NOT EXISTS node_build_inventories (
        node_id TEXT PRIMARY KEY,
        snapshot_json TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );
    `,
  },
  {
    id: "018_prune_obsolete_commit_diffs",
    sql: `
      -- Fast per-scenario latest verified commit lookup so freshness/diff discovery only
      -- tracks active scenario baselines instead of every historical commit in lab_runs.
      CREATE INDEX IF NOT EXISTS idx_lab_runs_scenario_diff_base
        ON lab_runs(scenario_id, created_at DESC)
        WHERE status = 'completed'
          AND verdict IN ('passed', 'failed')
          AND target_dirty = 0 AND commit_mismatch = 0
          AND executed_commit_sha IS NOT NULL;

      CREATE INDEX IF NOT EXISTS idx_lab_runs_scenario_ref_diff_base
        ON lab_runs(scenario_id, requested_ref, created_at DESC)
        WHERE status = 'completed'
          AND verdict IN ('passed', 'failed')
          AND target_dirty = 0 AND commit_mismatch = 0
          AND executed_commit_sha IS NOT NULL;

      -- Purge obsolete historical commit_diffs whose head_sha is no longer referenced by any remote ref.
      DELETE FROM commit_diffs
       WHERE head_sha NOT IN (
         SELECT lower(trim(commit_sha))
           FROM remote_refs
          WHERE commit_sha IS NOT NULL
       );

      -- Purge old terminal provision_jobs beyond the newest 200 (keeps recent diagnostics, drops stale RPC payloads).
      DELETE FROM provision_jobs
       WHERE status IN ('completed', 'failed', 'cancelled')
         AND job_id NOT IN (
           SELECT job_id
             FROM provision_jobs
            WHERE status IN ('completed', 'failed', 'cancelled')
            ORDER BY COALESCE(finished_at, updated_at, created_at) DESC
            LIMIT 200
         );

      -- Purge old passed CI test-case rows beyond the newest 10 CI runs per scenario (retains all failed/error cases).
      DELETE FROM attempt_test_cases
       WHERE status = 'passed'
         AND attempt_id IN (
           SELECT a.attempt_id
             FROM run_attempts a
            WHERE a.external_source IS NOT NULL
              AND a.attempt_id NOT IN (
                SELECT ranked.attempt_id
                  FROM (
                    SELECT attempt_id,
                           ROW_NUMBER() OVER (PARTITION BY scenario_id ORDER BY created_at DESC) AS rn
                      FROM run_attempts
                     WHERE external_source IS NOT NULL
                  ) ranked
                 WHERE ranked.rn <= 10
              )
         );

      -- Keep at most 5,000 most recent attempt_events rows.
      DELETE FROM attempt_events
       WHERE rowid NOT IN (
         SELECT rowid
           FROM attempt_events
          ORDER BY created_at DESC, rowid DESC
          LIMIT 5000
       );

      -- Trim any oversized per-attempt attempt_logs to at most 2,000 lines (first 50 + last 1,950).
      DELETE FROM attempt_logs
       WHERE log_id IN (
         SELECT log_id
           FROM (
             SELECT log_id,
                    ROW_NUMBER() OVER (PARTITION BY attempt_id ORDER BY log_id ASC) AS rn_asc,
                    ROW_NUMBER() OVER (PARTITION BY attempt_id ORDER BY log_id DESC) AS rn_desc
               FROM attempt_logs
           ) ranked
          WHERE ranked.rn_asc > 50 AND ranked.rn_desc > 1950
       );
    `,
    postCommit: (db) => {
      try {
        const freelist = db.prepare("PRAGMA freelist_count;").get() as
          | { freelist_count?: number }
          | undefined;
        if (Number(freelist?.freelist_count ?? 0) > 1024) {
          db.exec("VACUUM;");
          db.exec("PRAGMA wal_checkpoint(TRUNCATE);");
        }
      } catch {
        // Best-effort compaction; deleted rows are already committed safely.
      }
    },
  },
];

export function applyMigrations(
  db: DatabaseSync,
  options?: { readonly throughMigrationId?: string },
): void {
  if (
    options?.throughMigrationId !== undefined &&
    !MIGRATIONS.some((m) => m.id === options.throughMigrationId)
  ) {
    throw new Error(
      `Unknown throughMigrationId '${options.throughMigrationId}'. Available migrations: ${MIGRATIONS.map((m) => m.id).join(", ")}`,
    );
  }
  db.exec("PRAGMA journal_mode = WAL;");
  db.exec("PRAGMA synchronous = NORMAL;");
  db.exec("PRAGMA cache_size = -65536;");
  db.exec("PRAGMA temp_store = MEMORY;");
  db.exec("PRAGMA journal_size_limit = 33554432;");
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
    if (applied.has(migration.id)) {
      if (options?.throughMigrationId && migration.id === options.throughMigrationId) {
        break;
      }
      continue;
    }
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
    if (migration.postCommit) {
      migration.postCommit(db);
    }
    if (options?.throughMigrationId && migration.id === options.throughMigrationId) {
      break;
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
      name: "Fullmag Solver CPU (Docker DEV checkout)",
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
    {
      environment_id: "env-fullmag-solver-gpu",
      name: "Fullmag Solver GPU (Docker DEV checkout)",
      kind: "solver",
      supported_modes_json: JSON.stringify(["solver_headless"]),
      capabilities_json: JSON.stringify([
        "python3",
        "cpu",
        "gpu",
        "nvidia-telemetry",
        "fullmag-checkout-provision",
      ]),
      target_key: "fullmag-solver",
      default_profile: "fullmag-solver-gpu",
      target_url: null,
      hardware_profile_json: JSON.stringify({
        cpu_cores: 8,
        ram_gib: 32,
        gpu_available: true,
        gpu_label: "Fullmag Docker DEV CUDA GPU",
      }),
    },
    {
      environment_id: "env-fullmag-repo-unit",
      name: "Fullmag Repo Unit / Contract Runner (Docker izolowany)",
      kind: "solver",
      supported_modes_json: JSON.stringify(["solver_headless"]),
      capabilities_json: JSON.stringify([
        "repo-suite",
        "docker-isolated",
        "fullmag-checkout-provision",
      ]),
      target_key: "fullmag-repo-unit",
      default_profile: "repo-unit-isolated",
      target_url: null,
      hardware_profile_json: JSON.stringify({
        cpu_cores: 4,
        ram_gib: 8,
        gpu_available: false,
        gpu_label: null,
      }),
    },
    {
      environment_id: "env-github-ubuntu",
      name: "GitHub Actions (ubuntu-latest)",
      kind: "solver",
      supported_modes_json: JSON.stringify(["solver_headless"]),
      capabilities_json: JSON.stringify(["external-ci", "ubuntu"]),
      target_key: "github-actions",
      default_profile: "github-ubuntu-latest",
      target_url: null,
      hardware_profile_json: JSON.stringify({
        cpu_cores: 4,
        ram_gib: 16,
        gpu_available: false,
        gpu_label: null,
      }),
    },
    {
      environment_id: "env-github-windows",
      name: "GitHub Actions (windows-latest)",
      kind: "solver",
      supported_modes_json: JSON.stringify(["solver_headless"]),
      capabilities_json: JSON.stringify(["external-ci", "windows"]),
      target_key: "github-actions",
      default_profile: "github-windows-latest",
      target_url: null,
      hardware_profile_json: JSON.stringify({
        cpu_cores: 4,
        ram_gib: 16,
        gpu_available: false,
        gpu_label: null,
      }),
    },
    {
      environment_id: "env-mumax3-oracle",
      name: "MuMax3 Oracle (CUDA FP32 referencyjny)",
      kind: "solver",
      supported_modes_json: JSON.stringify(["solver_headless"]),
      capabilities_json: JSON.stringify([
        "mumax3",
        "gpu",
        "nvidia-telemetry",
        "docker-isolated",
      ]),
      target_key: "mumax3-oracle",
      default_profile: "mumax3-cuda-fp32",
      target_url: null,
      hardware_profile_json: JSON.stringify({
        cpu_cores: 8,
        ram_gib: 32,
        gpu_available: true,
        gpu_label: "MuMax3 CUDA FP32 Oracle",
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
