export type ScenarioMode = "solver_headless" | "ui";
export type UiScope = "interface_only" | "interface_and_solver";
export type ScenarioEntrypoint = "scenario.py" | "scenario.spec.ts";
export type ScenarioStatus = "draft" | "pending_verification" | "active" | "archived";
export type QualificationStatus = "draft" | "pending_verification" | "qualified" | "rejected";
export type WorkerType = "runner-solver" | "runner-ui";
export type ResourceKind = "browser_session" | "solver_compute";

export type TestLevel =
  | "unit"
  | "contract"
  | "integration"
  | "physics_validation"
  | "ui_e2e"
  | "performance";

export type ProductArea =
  | "fdm"
  | "fem"
  | "mesh"
  | "control_room"
  | "api"
  | "python_dsl"
  | "storage_build"
  | "docs_contracts"
  | "other";

export type EvidenceTier =
  | "source_unit"
  | "runtime_api"
  | "runtime_solver"
  | "legacy_compat";

export type ExecutionAdapter =
  | "fullmag_solver"
  | "playwright_ui"
  | "repo_command"
  | "external_ci";

export type ExecutionLane =
  | "fdm_cpu"
  | "fdm_gpu"
  | "fem_cpu"
  | "fem_gpu"
  | "auto";

export type ProvenanceCompleteness = "verified" | "incomplete_snapshot" | "legacy";

export type TargetRefKind =
  | "latest_remote_master"
  | "branch"
  | "commit_sha"
  | "worktree";

export type ScenarioFreshnessStatus =
  | "current"
  | "stale_unrelated"
  | "needs_rerun"
  | "never_run"
  | "unknown";

export interface BuildIdentitySnapshot {
  readonly built_at_utc: string | null;
  readonly git_commit: string | null;
  readonly worktree_state: "clean" | "dirty" | "unknown" | null;
  readonly source_snapshot_sha256: string | null;
  readonly product_version?: string | null;
}

export interface AttemptTestCaseInput {
  readonly name: string;
  readonly suite_name?: string | null;
  readonly status: "passed" | "failed" | "skipped" | "error";
  readonly duration_ms?: number | null;
  readonly message?: string | null;
}

export interface AttemptTestCaseRecord {
  readonly case_id: string;
  readonly attempt_id: string;
  readonly name: string;
  readonly suite_name: string | null;
  readonly status: "passed" | "failed" | "skipped" | "error";
  readonly duration_ms: number | null;
  readonly message: string | null;
  readonly created_at: string;
}

export type RunTriggerSource = "portal" | "ci" | "schedule" | "verification";
export type RunStatus = "queued" | "running" | "reconciling" | "completed" | "cancelled";
export type AttemptStatus =
  | "queued"
  | "claimed"
  | "running"
  | "reconciling"
  | "completed"
  | "failed"
  | "cancelled";
export type Verdict =
  | "passed"
  | "failed"
  | "incomplete"
  | "infra_error"
  | "timed_out"
  | "cancelled";

export type UiLocator =
  | { readonly test_id: string }
  | { readonly role: string; readonly name?: string };

export interface ScenarioInputRef {
  readonly input_id?: string;
  readonly path: string;
  readonly sha256: string;
  readonly source?: "fixture" | "artifact_store";
  readonly description?: string;
}

export interface ScenarioStep {
  readonly step_id: string;
  readonly action: string;
}

export interface UiVisibleAssertion {
  readonly assertion_id: string;
  readonly step_id: string;
  readonly kind: "ui.visible";
  readonly locator: UiLocator;
  readonly expected: boolean;
  readonly description?: string;
}

export interface UiTextAssertion {
  readonly assertion_id: string;
  readonly step_id: string;
  readonly kind: "ui.text";
  readonly locator: UiLocator;
  readonly expected: string;
  readonly description?: string;
}

export interface UiValueAssertion {
  readonly assertion_id: string;
  readonly step_id: string;
  readonly kind: "ui.value";
  readonly locator: UiLocator;
  readonly expected: string | number;
  readonly description?: string;
}

export interface SolverCompletedAssertion {
  readonly assertion_id: string;
  readonly step_id: string;
  readonly kind: "solver.completed";
  readonly expected_profile?: string;
  readonly description?: string;
}

export interface NumericCloseAssertion {
  readonly assertion_id: string;
  readonly step_id: string;
  readonly kind: "numeric.close";
  readonly actual: {
    readonly artifact: string;
    readonly field: string;
  };
  readonly reference: {
    readonly sha256?: string;
    readonly field: string;
    readonly source?: string;
  };
  readonly unit: string;
  readonly atol: number;
  readonly rtol: number;
  readonly description?: string;
}

export type ScenarioAssertion =
  | UiVisibleAssertion
  | UiTextAssertion
  | UiValueAssertion
  | SolverCompletedAssertion
  | NumericCloseAssertion;

export type AssertionKind = ScenarioAssertion["kind"];

export interface ScenarioManifestV1 {
  readonly schema_version: "testlab/v1";
  readonly scenario_id: string;
  readonly title: string;
  readonly goal?: string;
  readonly mode: ScenarioMode;
  readonly ui_scope?: UiScope;
  readonly entrypoint: ScenarioEntrypoint;
  readonly target: string;
  readonly profile: string;
  readonly timeout_s: number;
  readonly inputs: readonly ScenarioInputRef[];
  readonly steps: readonly ScenarioStep[];
  readonly assertions: readonly ScenarioAssertion[];
}

export interface ScenarioTestLayout {
  readonly directory: string;
  readonly manifest_path: string;
  readonly entrypoint_path: string;
  readonly entrypoint_filename: ScenarioEntrypoint;
  readonly fixtures_dir: string;
  readonly runner_service: WorkerType;
}

export interface ValidationIssue {
  readonly field: string;
  readonly code: string;
  readonly message: string;
}

export interface ScenarioDraftInput {
  readonly scenario_id: string;
  readonly title: string;
  readonly goal: string;
  readonly author?: string;
  readonly mode: unknown;
  readonly ui_scope?: unknown;
  readonly entrypoint?: unknown;
  readonly target?: string;
  readonly profile?: string;
  readonly timeout_s?: number;
  readonly inputs?: readonly ScenarioInputRef[];
  readonly steps: readonly ScenarioStep[];
  readonly assertions: readonly ScenarioAssertion[];
  readonly source_commit?: string | null;
  readonly authoring_session_id?: string | null;
  readonly entrypoint_source?: string | null;
  readonly fixtures?: Record<string, string> | null;
  readonly publish_candidate?: boolean;
  readonly client_id?: "portal" | "codex" | "gemini";
  readonly test_level?: TestLevel;
  readonly purposes?: readonly string[];
  readonly product_area?: ProductArea;
  readonly evidence_tier?: EvidenceTier;
  readonly execution_adapter?: ExecutionAdapter;
  readonly requested_lane?: ExecutionLane | null;
  readonly repo_suite_key?: string | null;
  readonly watch_paths?: readonly string[];
  readonly catalog_managed?: boolean;
}

export interface ScenarioVersionRecord {
  readonly version_id: string;
  readonly scenario_id: string;
  readonly version_number: number;
  readonly schema_version: "testlab/v1";
  readonly mode: ScenarioMode;
  readonly ui_scope: UiScope | null;
  readonly entrypoint: ScenarioEntrypoint;
  readonly target: string;
  readonly profile: string;
  readonly timeout_s: number;
  readonly goal: string;
  readonly manifest: ScenarioManifestV1;
  readonly manifest_yaml: string;
  readonly layout: ScenarioTestLayout;
  readonly source_commit: string | null;
  readonly package_sha256: string;
  readonly package_files: readonly string[];
  readonly authoring_session_id: string | null;
  readonly qualification_status: QualificationStatus;
  readonly test_level: TestLevel;
  readonly purposes: readonly string[];
  readonly product_area: ProductArea;
  readonly evidence_tier: EvidenceTier;
  readonly execution_adapter: ExecutionAdapter;
  readonly requested_lane: ExecutionLane | null;
  readonly repo_suite_key: string | null;
  readonly watch_paths: readonly string[];
  readonly created_by: string;
  readonly created_at: string;
}

export interface ScenarioFreshnessRecord {
  readonly scenario_id: string;
  readonly status: ScenarioFreshnessStatus;
  readonly ref_name: string;
  readonly remote_head_sha: string | null;
  readonly remote_head_date: string | null;
  readonly last_verified_run_id: string | null;
  readonly last_verified_verdict: Verdict | null;
  readonly last_verified_sha: string | null;
  readonly last_verified_at: string | null;
  readonly last_verified_version_id: string | null;
  readonly active_version_id: string | null;
  readonly scenario_version_changed: boolean;
  readonly commits_behind: number | null;
  readonly age_hours: number | null;
  readonly impacting_files: readonly string[];
  readonly unrelated_files_count: number;
  readonly watch_paths: readonly string[];
  readonly reason: string;
}

export interface ScenarioRecord {
  readonly scenario_id: string;
  readonly title: string;
  readonly goal: string;
  readonly author: string;
  readonly mode: ScenarioMode;
  readonly ui_scope: UiScope | null;
  readonly status: ScenarioStatus;
  readonly active_version_id: string | null;
  readonly latest_version_id: string;
  readonly latest_version_number: number;
  readonly layout: ScenarioTestLayout;
  readonly test_level: TestLevel;
  readonly purposes: readonly string[];
  readonly product_area: ProductArea;
  readonly evidence_tier: EvidenceTier;
  readonly execution_adapter: ExecutionAdapter;
  readonly requested_lane: ExecutionLane | null;
  readonly repo_suite_key: string | null;
  readonly watch_paths: readonly string[];
  readonly catalog_managed: boolean;
  readonly freshness?: ScenarioFreshnessRecord | null;
  readonly created_at: string;
  readonly updated_at: string;
}

export interface ScenarioDetailRecord extends ScenarioRecord {
  readonly latest_version: ScenarioVersionRecord;
  readonly versions: readonly ScenarioVersionRecord[];
}

export interface EnvironmentRecord {
  readonly environment_id: string;
  readonly name: string;
  readonly kind: "solver" | "ui" | "combined";
  readonly supported_modes: readonly ScenarioMode[];
  readonly capabilities: readonly string[];
  readonly target_key: string;
  readonly default_profile: string;
  readonly target_url: string | null;
  readonly hardware_profile: {
    readonly cpu_cores: number;
    readonly ram_gib: number;
    readonly gpu_available: boolean;
    readonly gpu_label?: string | null;
  };
  readonly status: "online" | "degraded" | "offline";
  readonly created_at: string;
  readonly updated_at: string;
}

export interface ReferenceArtifactRecord {
  readonly reference_id: string;
  readonly sha256: string;
  readonly name: string;
  readonly unit: string;
  readonly source_description: string;
  readonly approved_by: string;
  readonly approved_at: string;
  readonly storage_path: string;
  readonly metadata: Record<string, unknown>;
}

export interface ReferenceArtifactInput {
  readonly name: string;
  readonly unit: string;
  readonly source_description: string;
  readonly approved_by: string;
  readonly data: Record<string, unknown>;
  readonly metadata?: Record<string, unknown>;
}

export interface PackageBundleRecord {
  readonly package_sha256: string;
  readonly files: Record<string, string>;
}

export interface AttemptArtifactRecord {
  readonly artifact_id: string;
  readonly attempt_id: string;
  readonly relative_path: string;
  readonly content_type: string;
  readonly size_bytes: number;
  readonly sha256: string;
  readonly producer: "worker" | "observer" | "portal";
  readonly created_at: string;
}

export interface CertifiedAttemptResult {
  readonly schema_version: "testlab/result-v1";
  readonly lab_run_id: string;
  readonly attempt_id: string;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly mode: ScenarioMode;
  readonly ui_scope: UiScope | null;
  readonly environment_id: string;
  readonly requested_profile: string;
  readonly resolved_profile: string | null;
  readonly target_software_version: string | null;
  readonly target_execution_id: string | null;
  readonly package_sha256: string;
  readonly status: AttemptStatus;
  readonly verdict: Verdict;
  readonly verification_reasons: readonly string[];
  readonly physical_verification_passed: boolean | null;
  readonly telemetry_complete: boolean | null;
  readonly solver_duration_ms: number | null;
  readonly total_duration_ms: number | null;
  readonly queue_duration_ms: number | null;
  readonly assertions: readonly AttemptEvidenceRecord[];
  readonly telemetry_summary: AttemptTelemetrySummary | null;
  readonly artifacts: readonly AttemptArtifactRecord[];
  readonly certified_at: string;
}

export interface TelemetrySampleRow {
  readonly attempt_id: string;
  readonly target_execution_id: string;
  readonly t_ms: number;
  readonly metric: string;
  readonly scope: "process" | "cgroup" | "device" | "device_shared_context";
  readonly value: number | null;
  readonly unit: string;
  readonly device_id?: string;
  readonly unavailable_reason?: string;
}

export interface GpuDeviceTelemetrySummary {
  readonly device_id: string;
  readonly driver_version: string | null;
  readonly gpu_avg_util_pct: number | null;
  readonly gpu_peak_util_pct: number | null;
  readonly vram_peak_bytes: number | null;
}

export interface AttemptTelemetrySummary {
  readonly attempt_id: string;
  readonly target_execution_id: string | null;
  readonly requested_profile: string;
  readonly resolved_profile: string | null;
  readonly telemetry_profile_version: string;
  readonly telemetry_complete: boolean;
  readonly missing_required_metrics: readonly string[];
  readonly cpu_time_s: number | null;
  readonly cpu_avg_pct: number | null;
  readonly cpu_peak_pct: number | null;
  readonly ram_peak_bytes: number | null;
  readonly gpu_device_id: string | null;
  readonly gpu_driver_version: string | null;
  readonly gpu_avg_util_pct: number | null;
  readonly gpu_peak_util_pct: number | null;
  readonly vram_peak_bytes: number | null;
  readonly gpu_devices?: readonly GpuDeviceTelemetrySummary[];
  readonly telemetry_jsonl_path: string | null;
  readonly telemetry_jsonl_sha256: string | null;
  readonly recorded_at: string;
}

export interface AttemptEvidenceRecord {
  readonly evidence_id: string;
  readonly attempt_id: string;
  readonly assertion_id: string;
  readonly producer_id: string;
  readonly target_execution_id: string | null;
  readonly kind: AssertionKind;
  readonly artifact_path: string | null;
  readonly artifact_sha256: string | null;
  readonly reference_id: string | null;
  readonly expected: unknown;
  readonly observed: unknown;
  readonly deviation: Record<string, unknown> | null;
  readonly passed: boolean;
  readonly observed_at: string;
}

export interface ResourceReservationRecord {
  readonly reservation_id: string;
  readonly attempt_id: string;
  readonly environment_id: string;
  readonly resource_kind: ResourceKind;
  readonly lease_generation: number;
  readonly holder_worker_id: string;
  readonly status: "active" | "released" | "held_reconciling";
  readonly acquired_at: string;
  readonly expires_at: string;
  readonly released_at: string | null;
}

export type AttemptStageKey =
  | "checkout_build"
  | "readiness"
  | "execution"
  | "verification"
  | (string & {});

export type AttemptStageStatus =
  | "pending"
  | "running"
  | "completed"
  | "failed"
  | "skipped"
  | "cancelled";

export type AttemptLogStream = "build" | "system" | "step" | "stdout" | "stderr" | "verify";

export interface AttemptStageRecord {
  readonly stage_id: string;
  readonly attempt_id: string;
  readonly stage_key: AttemptStageKey;
  readonly title: string;
  readonly position: number;
  readonly status: AttemptStageStatus;
  readonly summary: string | null;
  readonly started_at: string | null;
  readonly finished_at: string | null;
  readonly duration_ms: number | null;
  readonly updated_at: string;
}

export interface AttemptLogEntry {
  readonly log_id: number;
  readonly attempt_id: string;
  readonly stage_key: AttemptStageKey;
  readonly stream: AttemptLogStream;
  readonly line: string;
  readonly created_at: string;
}

export interface LiveFrameRecord {
  readonly attempt_id: string;
  readonly lab_run_id: string;
  readonly seq: number;
  readonly mime_type: "image/jpeg" | "image/png";
  readonly width: number | null;
  readonly height: number | null;
  readonly url: string | null;
  readonly active_step: string | null;
  readonly active_action: string | null;
  readonly captured_at: string;
}

export interface RunAttemptRecord {
  readonly attempt_id: string;
  readonly lab_run_id: string;
  readonly attempt_number: number;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly mode: ScenarioMode;
  readonly ui_scope: UiScope | null;
  readonly environment_id: string;
  readonly requested_profile: string;
  readonly resolved_profile: string | null;
  readonly target_checkout: string | null;
  readonly target_commit: string | null;
  readonly requested_commit_sha?: string | null;
  readonly executed_commit_sha?: string | null;
  readonly commit_mismatch?: boolean;
  readonly requested_target_kind?: TargetRefKind | null;
  readonly requested_ref?: string | null;
  readonly requested_node_id?: string | null;
  readonly requested_lane?: ExecutionLane | null;
  readonly executed_commit_date?: string | null;
  readonly executed_worktree_state?: "clean" | "dirty" | "unknown" | null;
  readonly executed_source_snapshot_sha256?: string | null;
  readonly executed_built_at_utc?: string | null;
  readonly executed_product_version?: string | null;
  readonly resolved_lane?: ExecutionLane | null;
  readonly provenance_completeness?: ProvenanceCompleteness;
  readonly missing_provenance_fields?: readonly string[];
  readonly external_source?: string | null;
  readonly external_run_id?: string | null;
  readonly external_run_attempt?: number | null;
  readonly external_job_id?: string | null;
  readonly external_job_url?: string | null;
  readonly external_pr_number?: number | null;
  readonly target_dirty?: boolean;
  readonly validation_key?: string | null;
  readonly machine_id?: string | null;
  readonly triggered_by_user_id?: string | null;
  readonly github_issue_number?: number | null;
  readonly github_issue_url?: string | null;
  readonly provision_mode: "reuse_or_build" | "rebuild" | "none" | null;
  readonly target_software_version: string | null;
  readonly target_execution_id: string | null;
  readonly status: AttemptStatus;
  readonly verdict: Verdict | null;
  readonly wait_reason: string | null;
  readonly claimed_by_worker_id: string | null;
  readonly lease_generation: number;
  readonly lease_expires_at: string | null;
  readonly cancel_requested: boolean;
  readonly cancel_requested_at: string | null;
  readonly queued_at: string;
  readonly started_at: string | null;
  readonly finished_at: string | null;
  readonly solver_duration_ms: number | null;
  readonly stages: readonly AttemptStageRecord[];
  readonly reservations: readonly ResourceReservationRecord[];
  readonly evidence: readonly AttemptEvidenceRecord[];
  readonly cases?: readonly AttemptTestCaseRecord[];
  readonly telemetry: AttemptTelemetrySummary | null;
  readonly artifacts: readonly AttemptArtifactRecord[];
  readonly result: CertifiedAttemptResult | null;
}

export interface LabRunRecord {
  readonly lab_run_id: string;
  readonly trigger_source: RunTriggerSource;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly mode: ScenarioMode;
  readonly ui_scope: UiScope | null;
  readonly environment_id: string;
  readonly requested_profile: string;
  readonly target_checkout: string | null;
  readonly target_commit: string | null;
  readonly requested_commit_sha?: string | null;
  readonly executed_commit_sha?: string | null;
  readonly commit_mismatch?: boolean;
  readonly requested_target_kind?: TargetRefKind | null;
  readonly requested_ref?: string | null;
  readonly requested_node_id?: string | null;
  readonly requested_lane?: ExecutionLane | null;
  readonly executed_commit_date?: string | null;
  readonly executed_worktree_state?: "clean" | "dirty" | "unknown" | null;
  readonly executed_source_snapshot_sha256?: string | null;
  readonly executed_built_at_utc?: string | null;
  readonly executed_product_version?: string | null;
  readonly resolved_lane?: ExecutionLane | null;
  readonly provenance_completeness?: ProvenanceCompleteness;
  readonly missing_provenance_fields?: readonly string[];
  readonly external_source?: string | null;
  readonly external_run_id?: string | null;
  readonly external_run_attempt?: number | null;
  readonly external_job_id?: string | null;
  readonly external_job_url?: string | null;
  readonly external_pr_number?: number | null;
  readonly target_dirty?: boolean;
  readonly validation_key?: string | null;
  readonly machine_id?: string | null;
  readonly triggered_by_user_id?: string | null;
  readonly github_issue_number?: number | null;
  readonly github_issue_url?: string | null;
  readonly provision_mode: "reuse_or_build" | "rebuild" | "none" | null;
  readonly status: RunStatus;
  readonly verdict: Verdict | null;
  readonly idempotency_key: string | null;
  readonly requested_by: string;
  readonly cancel_requested_at: string | null;
  readonly created_at: string;
  readonly updated_at: string;
  readonly attempts: readonly RunAttemptRecord[];
}

export interface AttemptEventRecord {
  readonly event_id: string;
  readonly lab_run_id: string;
  readonly attempt_id: string | null;
  readonly seq: number;
  readonly level: "info" | "warn" | "error";
  readonly source: "portal" | "worker" | "verifier";
  readonly event_type: string;
  readonly message: string;
  readonly payload: Record<string, unknown>;
  readonly created_at: string;
}

export interface WorkerRegistrationRecord {
  readonly worker_id: string;
  readonly worker_type: WorkerType;
  readonly node_id?: string | null;
  readonly supported_modes: readonly ScenarioMode[];
  readonly capabilities: readonly string[];
  readonly environment_ids: readonly string[];
  readonly status: "online" | "busy" | "offline";
  readonly last_heartbeat_at: string;
  readonly created_at: string;
}

export interface WorkerRegisterInput {
  readonly worker_id: string;
  readonly worker_type: WorkerType;
  readonly node_id?: string | null;
  readonly supported_modes?: readonly ScenarioMode[];
  readonly capabilities?: readonly string[];
  readonly environment_ids?: readonly string[];
}

export interface WorkerClaimRequest {
  readonly worker_id: string;
  readonly worker_type: WorkerType;
  readonly node_id?: string | null;
  readonly supported_modes?: readonly ScenarioMode[];
  readonly capabilities?: readonly string[];
  readonly environment_ids?: readonly string[];
  readonly lease_ttl_s?: number;
}

export interface WorkerClaimAssignment {
  readonly attempt_id: string;
  readonly lab_run_id: string;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly mode: ScenarioMode;
  readonly ui_scope: UiScope | null;
  readonly environment: EnvironmentRecord;
  readonly requested_profile: string;
  readonly target_checkout?: string | null;
  readonly requested_commit_sha?: string | null;
  readonly requested_target_kind?: TargetRefKind | null;
  readonly requested_ref?: string | null;
  readonly requested_node_id?: string | null;
  readonly requested_lane?: ExecutionLane | null;
  readonly evidence_tier?: EvidenceTier;
  readonly execution_adapter?: ExecutionAdapter;
  readonly repo_suite_key?: string | null;
  readonly provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
  readonly timeout_s: number;
  readonly manifest: ScenarioManifestV1;
  readonly manifest_yaml: string;
  readonly package_sha256: string;
  readonly layout: ScenarioTestLayout;
  readonly required_resources: readonly ResourceKind[];
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly lease_expires_at: string;
}

export interface WorkerHeartbeatRequest {
  readonly worker_id: string;
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly lease_ttl_s?: number;
  readonly status?: "running" | "reconciling";
  readonly target_execution_id?: string;
}

export interface WorkerEventInput {
  readonly level?: "info" | "warn" | "error";
  readonly event_type: string;
  readonly message: string;
  readonly payload?: Record<string, unknown>;
}

export interface WorkerEventBatchRequest {
  readonly worker_id: string;
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly events: readonly WorkerEventInput[];
}

export interface WorkerStageUpdateRequest {
  readonly worker_id: string;
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly stage_key: AttemptStageKey;
  readonly title?: string;
  readonly position?: number;
  readonly status: AttemptStageStatus;
  readonly summary?: string | null;
  readonly target_commit?: string | null;
  readonly target_software_version?: string | null;
}

export interface WorkerLogLineInput {
  readonly stage_key: AttemptStageKey;
  readonly stream?: AttemptLogStream;
  readonly line: string;
  readonly created_at?: string;
}

export interface WorkerLogBatchRequest {
  readonly worker_id: string;
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly lines: readonly WorkerLogLineInput[];
}

export interface WorkerLiveFrameRequest {
  readonly worker_id: string;
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly mime_type?: "image/jpeg" | "image/png";
  readonly content_base64: string;
  readonly width?: number | null;
  readonly height?: number | null;
  readonly url?: string | null;
  readonly active_step?: string | null;
  readonly active_action?: string | null;
  readonly captured_at?: string;
}

export interface WorkerArtifactUploadRequest {
  readonly worker_id: string;
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly relative_path: string;
  readonly content_type?: string;
  readonly content_base64: string;
  readonly producer?: "worker" | "observer";
}

export interface WorkerCredentialBinding {
  readonly token: string;
  readonly worker_id: string;
  readonly worker_type: WorkerType;
  readonly allowed_environment_ids?: readonly string[];
}

export interface WorkerCompleteAttemptRequest {
  readonly worker_id: string;
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly status: "completed" | "failed" | "cancelled";
  readonly verdict?: Verdict;
  readonly verify_artifacts?: boolean;
  readonly solver_completed?: boolean;
  readonly solver_exit_code?: number | null;
  readonly target_confirmed_stopped?: boolean;
  readonly resolved_profile?: string;
  readonly target_software_version?: string;
  readonly target_commit?: string | null;
  readonly executed_commit_sha?: string | null;
  readonly executed_commit_date?: string | null;
  readonly build_identity?: BuildIdentitySnapshot | null;
  readonly resolved_lane?: ExecutionLane | null;
  readonly target_execution_id?: string | null;
  readonly solver_duration_ms?: number | null;
  readonly evidence?: readonly Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">[];
  readonly cases?: readonly AttemptTestCaseInput[];
  readonly telemetry?: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null;
  readonly message?: string;
}

export interface ReconcileAttemptInput {
  readonly confirmed_target_state: "stopped" | "completed" | "failed" | "not_started";
  readonly actor?: string;
  readonly actor_role?: ActorRole;
  readonly target_execution_id?: string | null;
  readonly note?: string | null;
}

export interface PortalStatusSnapshot {
  readonly service: "testlab-portal";
  readonly status: "ready";
  readonly schema_version: "testlab/v1";
  readonly storage: {
    readonly sqlite_path: string;
    readonly artifacts_dir: string;
    readonly persistent: boolean;
  };
  readonly counts: {
    readonly scenarios_total: number;
    readonly scenarios_solver_headless: number;
    readonly scenarios_ui: number;
    readonly queue_pending: number;
    readonly queue_running: number;
    readonly queue_reconciling: number;
    readonly runs_total: number;
  };
  readonly workers: {
    readonly solver_headless: {
      readonly online: number;
      readonly total: number;
      readonly status: "ready" | "standby";
    };
    readonly ui: {
      readonly online: number;
      readonly total: number;
      readonly status: "ready" | "standby";
    };
  };
  readonly server_started_at: string;
  readonly now: string;
}

export type AuthoringClientId = "portal" | "codex" | "gemini";
export type ActorRole = "reader" | "author" | "operator" | "activator" | "admin";

export interface AuthoringSessionActionRecord {
  readonly action_id: string;
  readonly session_id: string;
  readonly seq: number;
  readonly action_type: string;
  readonly selector_or_command: string | null;
  readonly observed_effect: string;
  readonly payload: Record<string, unknown>;
  readonly created_at: string;
}

export interface AuthoringSessionRecord {
  readonly session_id: string;
  readonly scenario_id: string;
  readonly mode: ScenarioMode;
  readonly ui_scope: UiScope | null;
  readonly environment_id: string;
  readonly client_id: AuthoringClientId;
  readonly author: string;
  readonly status: "active" | "finished" | "budget_exhausted" | "expired";
  readonly max_actions: number;
  readonly actions_used: number;
  readonly timeout_s: number;
  readonly expires_at: string;
  readonly evidence_ids: readonly string[];
  readonly actions: readonly AuthoringSessionActionRecord[];
  readonly created_at: string;
  readonly finished_at: string | null;
}

export interface VersionQualificationRecord {
  readonly qualification_id: string;
  readonly version_id: string;
  readonly scenario_id: string;
  readonly package_sha256: string;
  readonly environment_id: string;
  readonly requested_profile: string;
  readonly required_passes: number;
  readonly completed_passes: number;
  readonly failed_runs: number;
  readonly status: "running" | "qualified" | "rejected";
  readonly run_ids: readonly string[];
  readonly requested_by: string;
  readonly created_at: string;
  readonly finished_at: string | null;
}

export interface VersionActivationRecord {
  readonly activation_id: string;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly previous_version_id: string | null;
  readonly action: "activate" | "rollback";
  readonly actor: string;
  readonly actor_role: ActorRole;
  readonly criteria_changed: boolean;
  readonly reason: string | null;
  readonly created_at: string;
}

export interface VersionDiffLine {
  readonly type: "context" | "add" | "remove";
  readonly line: string;
}

export interface ScenarioVersionDiffRecord {
  readonly scenario_id: string;
  readonly target_version_id: string;
  readonly base_version_id: string | null;
  readonly criteria_changed: boolean;
  readonly metadata_changes: readonly {
    readonly field: string;
    readonly before: unknown;
    readonly after: unknown;
  }[];
  readonly steps_summary: {
    readonly added: readonly string[];
    readonly removed: readonly string[];
    readonly modified: readonly string[];
  };
  readonly assertions_summary: {
    readonly added: readonly string[];
    readonly removed: readonly string[];
    readonly modified: readonly string[];
  };
  readonly yaml_diff: readonly VersionDiffLine[];
  readonly entrypoint_diff: readonly VersionDiffLine[];
}

// ── Stage 4: Suites, Pipelines, Schedules, CI & Fullmag Provisioner ──

export interface TestSuiteRecord {
  readonly suite_id: string;
  readonly name: string;
  readonly description: string;
  readonly version_number: number;
  readonly scenario_ids: readonly string[];
  readonly selector?: SuiteSelector | null;
  readonly created_by: string;
  readonly created_at: string;
  readonly updated_at: string;
}

export interface TestSuiteInput {
  readonly suite_id?: string;
  readonly name: string;
  readonly description?: string;
  readonly scenario_ids: readonly string[];
  readonly selector?: SuiteSelector | null;
  readonly created_by?: string;
}

export interface PipelineStageDefinition {
  readonly stage_id: string;
  readonly name: string;
  readonly suite_id?: string | null;
  readonly scenario_ids?: readonly string[];
  readonly depends_on: readonly string[];
  readonly required: boolean;
}

export interface TestPipelineRecord {
  readonly pipeline_id: string;
  readonly name: string;
  readonly description: string;
  readonly version_number: number;
  readonly stages: readonly PipelineStageDefinition[];
  readonly created_by: string;
  readonly created_at: string;
  readonly updated_at: string;
}

export interface TestPipelineInput {
  readonly pipeline_id?: string;
  readonly name: string;
  readonly description?: string;
  readonly stages: readonly PipelineStageDefinition[];
  readonly created_by?: string;
}

export interface PipelineStageExecutionState {
  readonly stage_id: string;
  readonly name: string;
  readonly status: "pending" | "running" | "passed" | "failed" | "blocked" | "skipped";
  readonly blocked_reason: string | null;
  readonly run_ids: readonly string[];
}

export interface FrozenScenarioPin {
  readonly scenario_id: string;
  readonly version_id: string | null;
  readonly package_sha256: string | null;
  readonly missing?: boolean;
}

export interface SuiteRunRecord {
  readonly suite_run_id: string;
  readonly suite_id: string;
  readonly suite_version: number;
  readonly trigger_source: RunTriggerSource;
  readonly environment_id: string | null;
  readonly target_checkout: string | null;
  readonly target_commit: string | null;
  readonly target_ref_kind?: TargetRefKind | null;
  readonly target_ref?: string | null;
  readonly target_node_id?: string | null;
  readonly target_dirty: boolean;
  readonly status: "queued" | "running" | "completed" | "cancelled";
  readonly verdict: Verdict | null;
  readonly frozen_items: readonly FrozenScenarioPin[];
  readonly run_ids: readonly string[];
  readonly total_count: number;
  readonly passed_count: number;
  readonly failed_count: number;
  readonly incomplete_count: number;
  readonly requested_by: string;
  readonly created_at: string;
  readonly updated_at: string;
}

export interface PipelineRunRecord {
  readonly pipeline_run_id: string;
  readonly pipeline_id: string;
  readonly pipeline_version: number;
  readonly trigger_source: RunTriggerSource;
  readonly environment_id: string | null;
  readonly target_checkout: string | null;
  readonly target_commit?: string | null;
  readonly target_ref_kind?: TargetRefKind | null;
  readonly target_ref?: string | null;
  readonly target_node_id?: string | null;
  readonly target_dirty?: boolean;
  readonly status: "queued" | "running" | "completed" | "cancelled";
  readonly verdict: Verdict | null;
  readonly stages: readonly PipelineStageExecutionState[];
  readonly run_ids: readonly string[];
  readonly requested_by: string;
  readonly created_at: string;
  readonly updated_at: string;
}

export interface ScheduleRecord {
  readonly schedule_id: string;
  readonly name: string;
  readonly target_kind: "scenario" | "suite" | "pipeline";
  readonly target_id: string;
  readonly environment_id: string | null;
  readonly target_checkout: string | null;
  readonly target_ref_kind?: TargetRefKind | null;
  readonly target_ref?: string | null;
  readonly target_node_id?: string | null;
  readonly version_policy: "active" | "latest";
  readonly interval_minutes: number;
  readonly timezone: string;
  readonly enabled: boolean;
  readonly last_triggered_at: string | null;
  readonly next_run_at: string;
  readonly created_by: string;
  readonly created_at: string;
  readonly updated_at: string;
}

export interface ScheduleInput {
  readonly name: string;
  readonly target_kind: "scenario" | "suite" | "pipeline";
  readonly target_id: string;
  readonly environment_id?: string | null;
  readonly target_checkout?: string | null;
  readonly target_ref_kind?: TargetRefKind | null;
  readonly target_ref?: string | null;
  readonly target_node_id?: string | null;
  readonly version_policy?: "active" | "latest";
  readonly interval_minutes: number;
  readonly timezone?: string;
  readonly enabled?: boolean;
  readonly created_by?: string;
}

export interface ScheduleOccurrenceRecord {
  readonly occurrence_id: string;
  readonly schedule_id: string;
  readonly logical_key: string;
  readonly scheduled_for: string;
  readonly status: "triggered" | "skipped_overlap" | "failed";
  readonly lab_run_id: string | null;
  readonly pipeline_run_id: string | null;
  readonly detail: string | null;
  readonly created_at: string;
}

export interface ProvisionerCheckoutInfo {
  readonly checkout_id: string;
  readonly label: string;
  readonly path: string;
  readonly branch: string;
  readonly commit_sha: string;
  readonly commit_date?: string | null;
  readonly dirty?: boolean;
  readonly source_snapshot_sha256?: string | null;
  readonly node_id?: string | null;
  readonly compose_project: string;
  readonly is_main: boolean;
  readonly running: boolean;
  readonly healthy: boolean;
  readonly frontend_port: number | null;
}

export interface RunnerNodeRecord {
  readonly node_id: string;
  readonly hostname: string;
  readonly display_name: string;
  readonly main_repo: string | null;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly capabilities: readonly string[];
  readonly gpu_available: boolean;
  readonly gpu_label: string | null;
  readonly status: "online" | "offline";
  readonly last_heartbeat_at: string;
  readonly created_at: string;
}

export interface PortalStreamMessage {
  readonly type:
    | "snapshot"
    | "run.updated"
    | "stage.updated"
    | "log.appended"
    | "event.created"
    | "live_frame.updated"
    | "worker.updated"
    | "pipeline_run.updated"
    | "suite_run.updated"
    | "remote.updated";
  readonly lab_run_id?: string;
  readonly attempt_id?: string;
  readonly payload: unknown;
  readonly emitted_at: string;
}

// ── FullMagValid Central Hub: Auth, Machine Tokens, Deduplication & GitHub Issues ──

export type HubUserRole = "admin" | "member";

export interface AuthUserRecord {
  readonly user_id: string;
  readonly github_id: number;
  readonly github_login: string;
  readonly display_name: string | null;
  readonly avatar_url: string | null;
  readonly role: HubUserRole;
  readonly created_at: string;
  readonly updated_at: string;
  readonly last_login_at: string;
}

export interface UserSessionRecord {
  readonly session_id: string;
  readonly user_id: string;
  readonly expires_at: string;
  readonly revoked_at: string | null;
  readonly created_at: string;
  readonly last_seen_at: string;
}

export type ApiTokenScope =
  | "worker:solver"
  | "worker:ui"
  | "provisioner"
  | "reporter"
  | "operator"
  | "ci:ingest";

export interface ApiTokenRecord {
  readonly token_id: string;
  readonly owner_user_id: string;
  readonly owner_github_login?: string | null;
  readonly label: string;
  readonly token_prefix: string;
  readonly scopes: readonly ApiTokenScope[];
  readonly worker_id: string | null;
  readonly worker_type: WorkerType | null;
  readonly allowed_environment_ids: readonly string[];
  readonly created_at: string;
  readonly last_used_at: string | null;
  readonly revoked_at: string | null;
}

export type RunDedupStatus = "executed" | "cache_hit" | "in_progress";

export interface ValidationCacheLookupResult {
  readonly validation_key: string | null;
  readonly status: "miss" | "cache_hit" | "in_progress" | "ineligible_dirty";
  readonly existing_run: LabRunRecord | null;
}

export interface GitHubIssueLinkRecord {
  readonly link_id: string;
  readonly scenario_id: string;
  readonly profile: string;
  readonly repo: string;
  readonly issue_number: number;
  readonly issue_url: string;
  readonly state: "open" | "closed";
  readonly last_lab_run_id: string | null;
  readonly last_commit_sha: string | null;
  readonly created_at: string;
  readonly updated_at: string;
}

// ── FullMagValid v2: Remote Monitoring, History, Regression Matrix, CI Ingest & Catalog ──

export interface RemoteRefRecord {
  readonly ref_name: string;
  readonly ref_kind: "branch" | "pr";
  readonly commit_sha: string;
  readonly commit_date: string | null;
  readonly commit_title: string | null;
  readonly pr_number: number | null;
  readonly pr_title: string | null;
  readonly pr_base_ref: string | null;
  readonly source: "github_api" | "provisioner_git";
  readonly synced_at: string;
}

export interface CommitDiffRecord {
  readonly base_sha: string;
  readonly head_sha: string;
  readonly status: "ahead" | "behind" | "diverged" | "identical" | "unknown";
  readonly ahead_by: number;
  readonly behind_by: number;
  readonly changed_files: readonly string[];
  readonly source: "github_api" | "provisioner_git";
  readonly synced_at: string;
}

export interface ScenarioHistoryItem {
  readonly lab_run_id: string;
  readonly attempt_id: string | null;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly status: RunStatus;
  readonly verdict: Verdict | null;
  readonly trigger_source: RunTriggerSource;
  readonly requested_target_kind: TargetRefKind | null;
  readonly requested_ref: string | null;
  readonly target_checkout: string | null;
  readonly requested_commit_sha: string | null;
  readonly executed_commit_sha: string | null;
  readonly executed_commit_date: string | null;
  readonly commit_mismatch: boolean;
  readonly target_dirty: boolean;
  readonly executed_worktree_state: "clean" | "dirty" | "unknown" | null;
  readonly executed_source_snapshot_sha256: string | null;
  readonly executed_built_at_utc: string | null;
  readonly executed_product_version: string | null;
  readonly environment_id: string;
  readonly requested_profile: string;
  readonly resolved_profile: string | null;
  readonly requested_lane: ExecutionLane | null;
  readonly resolved_lane: ExecutionLane | null;
  readonly provenance_completeness: ProvenanceCompleteness;
  readonly missing_provenance_fields: readonly string[];
  readonly external_source: string | null;
  readonly external_run_id: string | null;
  readonly external_run_attempt: number | null;
  readonly external_job_id: string | null;
  readonly external_job_url: string | null;
  readonly external_pr_number: number | null;
  readonly requested_by: string;
  readonly machine_id: string | null;
  readonly duration_ms: number | null;
  readonly assertions_total: number;
  readonly assertions_failed: number;
  readonly cases_total: number;
  readonly cases_failed: number;
  readonly created_at: string;
  readonly finished_at: string | null;
}

export interface ScenarioHistoryResponse {
  readonly scenario_id: string;
  readonly total: number;
  readonly limit: number;
  readonly offset: number;
  readonly items: readonly ScenarioHistoryItem[];
}

export interface RegressionDiffAssertion {
  readonly assertion_id: string;
  readonly kind: string;
  readonly pass_observed: unknown;
  readonly fail_observed: unknown;
  readonly expected: unknown;
  readonly fail_deviation: Record<string, unknown> | null;
}

export interface RegressionDiffCase {
  readonly name: string;
  readonly suite_name: string | null;
  readonly pass_status: string | null;
  readonly fail_status: string;
  readonly message: string | null;
}

export interface ScenarioRegressionSummary {
  readonly scenario_id: string;
  readonly branch: string | null;
  readonly environment_id: string | null;
  readonly lane: string | null;
  readonly state: "passing" | "regressed" | "initial_failure" | "no_data";
  readonly latest_run: ScenarioHistoryItem | null;
  readonly last_comparable_pass: ScenarioHistoryItem | null;
  readonly first_failure: ScenarioHistoryItem | null;
  readonly scenario_version_changed: boolean;
  readonly changed_assertions: readonly RegressionDiffAssertion[];
  readonly changed_cases: readonly RegressionDiffCase[];
}

export interface RegressionMatrixColumn {
  readonly commit_sha: string;
  readonly short_sha: string;
  readonly commit_date: string | null;
  readonly ref_label: string | null;
  readonly built_at_utc: string | null;
  readonly latest_run_at: string;
}

export interface RegressionMatrixCell {
  readonly lab_run_id: string;
  readonly verdict: Verdict | null;
  readonly status: RunStatus;
  readonly version_id: string;
  readonly provenance_completeness: ProvenanceCompleteness;
  readonly target_dirty: boolean;
  readonly resolved_lane: ExecutionLane | null;
  readonly external_job_url: string | null;
  readonly created_at: string;
}

export interface RegressionMatrixRow {
  readonly scenario_id: string;
  readonly title: string;
  readonly test_level: TestLevel;
  readonly product_area: ProductArea;
  readonly purposes: readonly string[];
  readonly evidence_tier: EvidenceTier;
  readonly requested_lane: ExecutionLane | null;
  readonly freshness: ScenarioFreshnessRecord | null;
  readonly cells: Record<string, RegressionMatrixCell>;
}

export interface RegressionMatrixResponse {
  readonly branch: string;
  readonly remote_head_sha: string | null;
  readonly columns: readonly RegressionMatrixColumn[];
  readonly rows: readonly RegressionMatrixRow[];
  readonly summary: {
    readonly total_scenarios: number;
    readonly current_count: number;
    readonly stale_unrelated_count: number;
    readonly needs_rerun_count: number;
    readonly never_run_count: number;
    readonly unknown_count: number;
  };
}

export interface CiIngestRunRequest {
  readonly schema_version?: "fullmagvalid/ci-report-v1";
  readonly scenario_id: string;
  readonly provider: "github_actions" | "external";
  readonly repo?: string;
  readonly workflow?: string;
  readonly job_name?: string;
  readonly external_run_id: string;
  readonly external_run_attempt?: number;
  readonly external_job_id?: string | null;
  readonly external_job_url?: string | null;
  readonly external_pr_number?: number | null;
  readonly ref_name?: string | null;
  readonly commit_sha: string;
  readonly commit_date?: string | null;
  readonly worktree_state?: "clean" | "dirty" | "unknown";
  readonly source_snapshot_sha256?: string | null;
  readonly environment_id?: string | null;
  readonly profile?: string | null;
  readonly resolved_lane?: ExecutionLane | null;
  readonly target_execution_id?: string | null;
  readonly build_identity?: BuildIdentitySnapshot | null;
  readonly verdict: "passed" | "failed" | "cancelled" | "timed_out" | "infra_error";
  readonly duration_ms?: number | null;
  readonly requested_by?: string;
  readonly machine_id?: string | null;
  readonly cases?: readonly AttemptTestCaseInput[];
  readonly summary?: string | null;
  readonly started_at?: string | null;
  readonly finished_at?: string | null;
}

export interface CiIngestRunResponse {
  readonly run: LabRunRecord;
  readonly deduplicated: boolean;
  readonly ingest_idempotency_key: string;
}

export interface DeclarativeCatalogEntry {
  readonly scenario_id: string;
  readonly title: string;
  readonly goal: string;
  readonly mode: ScenarioMode;
  readonly ui_scope?: UiScope | null;
  readonly target: string;
  readonly profile: string;
  readonly timeout_s?: number;
  readonly test_level: TestLevel;
  readonly purposes: readonly string[];
  readonly product_area: ProductArea;
  readonly evidence_tier: EvidenceTier;
  readonly execution_adapter: ExecutionAdapter;
  readonly requested_lane?: ExecutionLane | null;
  readonly repo_suite_key?: string | null;
  readonly watch_paths?: readonly string[];
  readonly command?: readonly string[];
  readonly docker_image?: string;
  readonly steps: readonly ScenarioStep[];
  readonly assertions: readonly ScenarioAssertion[];
  readonly entrypoint_source?: string;
}

export interface SuiteSelector {
  readonly test_levels?: readonly TestLevel[];
  readonly purposes?: readonly string[];
  readonly product_areas?: readonly ProductArea[];
  readonly lanes?: readonly ExecutionLane[];
}

export type HubUpdaterState =
  | "idle"
  | "queued"
  | "checking"
  | "downloading"
  | "building"
  | "backing_up"
  | "swapping"
  | "verifying"
  | "succeeded"
  | "up_to_date"
  | "rolled_back"
  | "failed";

export interface HubBuildMetadata {
  readonly commit_sha: string | null;
  readonly branch: string | null;
  readonly source: string | null;
  readonly built_at: string | null;
  readonly previous_commit_sha?: string | null;
}

export interface HubUpdateSettings {
  readonly auto_update_enabled: boolean;
  readonly auto_update_only_when_idle: boolean;
}

export interface HubUpdateStatusSnapshot {
  readonly supported: boolean;
  readonly unsupported_reason: string | null;
  readonly updater_task_name: string | null;
  readonly target_branch: string;
  readonly repo: string;
  readonly installed_commit_sha: string | null;
  readonly installed_branch: string | null;
  readonly installed_source: string | null;
  readonly installed_built_at: string | null;
  readonly remote_commit_sha: string | null;
  readonly remote_commit_date: string | null;
  readonly remote_commit_title: string | null;
  readonly diff_status: "identical" | "ahead" | "behind" | "diverged" | "unknown" | null;
  readonly commits_behind: number | null;
  readonly testlab_files_changed: readonly string[];
  readonly testlab_files_changed_total: number;
  readonly update_available: boolean;
  readonly auto_update_eligible: boolean;
  readonly update_reason: string;
  readonly queue_busy: boolean;
  readonly queue_pending: number;
  readonly queue_running: number;
  readonly auto_update_enabled: boolean;
  readonly auto_update_only_when_idle: boolean;
  readonly updater_state: HubUpdaterState;
  readonly in_progress: boolean;
  readonly triggered_by: string | null;
  readonly last_started_at: string | null;
  readonly last_finished_at: string | null;
  readonly last_target_sha: string | null;
  readonly last_failed_target_sha: string | null;
  readonly last_error: string | null;
  readonly last_backup_path: string | null;
  readonly log_tail: string;
}
