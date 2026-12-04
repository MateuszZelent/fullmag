export type ScenarioMode = "solver_headless" | "ui";
export type UiScope = "interface_only" | "interface_and_solver";
export type ScenarioEntrypoint = "scenario.py" | "scenario.spec.ts";
export type ScenarioStatus = "draft" | "pending_verification" | "active" | "archived";
export type QualificationStatus = "draft" | "pending_verification" | "qualified" | "rejected";
export type WorkerType = "runner-solver" | "runner-ui";
export type ResourceKind = "browser_session" | "solver_compute";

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
  readonly created_by: string;
  readonly created_at: string;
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
  readonly reservations: readonly ResourceReservationRecord[];
  readonly evidence: readonly AttemptEvidenceRecord[];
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
  readonly supported_modes?: readonly ScenarioMode[];
  readonly capabilities?: readonly string[];
  readonly environment_ids?: readonly string[];
}

export interface WorkerClaimRequest {
  readonly worker_id: string;
  readonly worker_type: WorkerType;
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

export interface WorkerArtifactUploadRequest {
  readonly worker_id: string;
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly relative_path: string;
  readonly content_type?: string;
  readonly content_base64: string;
  readonly producer?: "worker" | "observer";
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
  readonly resolved_profile?: string;
  readonly target_software_version?: string;
  readonly target_execution_id?: string | null;
  readonly solver_duration_ms?: number | null;
  readonly evidence?: readonly Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">[];
  readonly telemetry?: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null;
  readonly message?: string;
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
