import type {
  FunctionalVerdict,
  GuardianReport,
  UiGuardianPolicy,
  UiSeedSpec,
  UiStageSpec,
  VisualHygieneVerdict,
  WebGlProfile,
} from "./ui-stages.js";

export * from "./ui-stages.js";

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
  | "mumax3_oracle"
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

export type RunVerdict = Verdict;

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

export type ScenarioSchemaVersion = "testlab/v1" | "testlab/scenario-v1";

export type ToleranceProfileId =
  | "same_disc_fp64_cpu_gpu"
  | "fdm_fp64_vs_fp32"
  | "fdm_vs_mumax3_fp32"
  | "fdm_vs_fem_converged";

export type SweepApplicationScope = "all" | "finest_only";

export type PhysicsBaselineSource = "oracle_mumax3" | "baseline_variant" | "analytical";

export type Field3dInvarianceKind =
  | "none"
  | "collective_shift"
  | "discrete_group"
  | "zero_mean_gauge"
  | "u1_complex_phase";

/** Looser or tighter limits for evidence produced by one discretization. */
export interface AssertionLimitOverrides {
  readonly fdm?: Readonly<Record<string, number>>;
  readonly fem?: Readonly<Record<string, number>>;
}

export interface SweepPointConfig {
  readonly label: string;
  readonly value: number;
}

/** Refinement levels that belong to the test definition, ordered coarse to fine. */
export interface ManifestSweep {
  readonly param_name: string;
  readonly param_unit?: string;
  readonly points: readonly SweepPointConfig[];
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
    readonly oracle_run_id?: string;
    readonly oracle_artifact_path?: string;
    readonly oracle_artifact_sha256?: string;
  };
  readonly expected_value?: number | readonly number[] | null;
  readonly norm?: "abs" | "rel" | "l2" | "linf";
  readonly tolerance_profile?: ToleranceProfileId;
  readonly apply_on_sweep?: SweepApplicationScope;
  readonly source_line?: number | null;
  readonly unit: string;
  readonly atol: number;
  readonly rtol: number;
  readonly discretization_limits?: AssertionLimitOverrides;
  readonly description?: string;
}

export interface ParityCloseAssertion {
  readonly assertion_id: string;
  readonly step_id: string;
  readonly kind: "parity.close";
  readonly actual: {
    readonly artifact: string;
    readonly field: string;
  };
  readonly baseline: {
    readonly source: PhysicsBaselineSource;
    readonly variant_id?: string | null;
    readonly field: string;
  };
  readonly norm?: "abs" | "rel" | "l2" | "linf";
  readonly tolerance_profile?: ToleranceProfileId;
  readonly apply_on_sweep?: SweepApplicationScope;
  readonly source_line?: number | null;
  readonly unit: string;
  readonly atol: number;
  readonly rtol: number;
  readonly discretization_limits?: AssertionLimitOverrides;
  readonly description?: string;
}

export interface SeriesCloseAssertion {
  readonly assertion_id: string;
  readonly step_id?: string;
  readonly kind: "series.close";
  readonly metric: string;
  readonly unit: string;
  readonly artifact?: string;
  readonly baseline_source: PhysicsBaselineSource;
  readonly baseline_variant_id?: string | null;
  readonly max_rel_l2: number;
  readonly max_linf: number;
  readonly max_lag_s?: number | null;
  readonly max_switch_time_err_s?: number | null;
  readonly min_domain_coverage?: number | null;
  readonly tolerance_profile?: ToleranceProfileId;
  readonly apply_on_sweep?: SweepApplicationScope;
  readonly discretization_limits?: AssertionLimitOverrides;
  readonly description?: string;
}

export interface Field3dCloseAssertion {
  readonly assertion_id: string;
  readonly step_id?: string;
  readonly kind: "field3d.close";
  readonly quantity: string;
  readonly baseline_source: PhysicsBaselineSource;
  readonly baseline_variant_id?: string | null;
  readonly artifact?: string;
  readonly stage_id?: string | null;
  readonly invariance: Field3dInvarianceKind;
  readonly max_rel_l2_global?: number | null;
  readonly max_linf_global?: number | null;
  readonly max_rel_l2_interior?: number | null;
  readonly max_linf_interior?: number | null;
  readonly max_core_shift_nm?: number | null;
  readonly max_skyrmion_charge_err?: number | null;
  readonly max_unit_norm_defect?: number | null;
  readonly min_volume_overlap_ratio?: number | null;
  readonly interior_margin_cells?: number | null;
  readonly retain_raw_field_archive?: "on_failure" | "always" | "never";
  readonly tolerance_profile?: ToleranceProfileId;
  readonly apply_on_sweep?: SweepApplicationScope;
  readonly discretization_limits?: AssertionLimitOverrides;
  readonly description?: string;
}

export interface ConvergenceOrderAssertion {
  readonly assertion_id: string;
  readonly step_id?: string;
  readonly kind: "convergence.order";
  readonly metric: string;
  readonly artifact?: string;
  readonly min_order_p: number;
  readonly min_r2?: number;
  readonly require_monotonic_tail?: boolean;
  readonly noise_floor?: number | null;
  readonly max_finest_error?: number | null;
  readonly max_gci_fine?: number | null;
  readonly discretization_limits?: AssertionLimitOverrides;
  readonly description?: string;
}

export interface SpectrumPeaksAssertion {
  readonly assertion_id: string;
  readonly step_id?: string;
  readonly kind: "spectrum.peaks";
  readonly artifact: string;
  readonly expected_peaks_ghz?: readonly number[] | null;
  readonly baseline_source?: PhysicsBaselineSource | null;
  readonly baseline_variant_id?: string | null;
  readonly dispersion_relation?: "kittel" | "kalinikos_slavin" | null;
  readonly max_freq_err_ghz: number;
  readonly max_fwhm_rel_err?: number | null;
  readonly max_damping_rel_err?: number | null;
  readonly apply_on_sweep?: SweepApplicationScope;
  readonly description?: string;
}

export interface HysteresisMetricsAssertion {
  readonly assertion_id: string;
  readonly step_id?: string;
  readonly kind: "hysteresis.metrics";
  readonly artifact: string;
  readonly baseline_source?: PhysicsBaselineSource | null;
  readonly hc_expected_t?: number | null;
  readonly hc_atol_t?: number | null;
  readonly mr_expected?: number | null;
  readonly mr_atol?: number | null;
  readonly ms_sat_expected?: number | null;
  readonly ms_sat_atol?: number | null;
  readonly loop_area_expected?: number | null;
  readonly loop_area_rtol?: number | null;
  readonly heb_expected_t?: number | null;
  readonly heb_atol_t?: number | null;
  readonly max_branch_asymmetry?: number | null;
  readonly apply_on_sweep?: SweepApplicationScope;
  readonly description?: string;
}

export interface StochasticEnsembleAssertion {
  readonly assertion_id: string;
  readonly step_id?: string;
  readonly kind: "stochastic.ensemble";
  readonly artifact: string;
  readonly confidence_level: number;
  readonly max_ks_stat?: number | null;
  readonly mean_expected?: number | null;
  readonly mean_atol?: number | null;
  readonly variance_expected?: number | null;
  readonly variance_rtol?: number | null;
  readonly min_samples?: number | null;
  readonly description?: string;
}

export interface PerfRegressionAssertion {
  readonly assertion_id: string;
  readonly step_id?: string;
  readonly kind: "perf.regression";
  readonly ms_per_step_max_ratio?: number | null;
  readonly vram_max_ratio?: number | null;
  readonly max_ms_per_step?: number | null;
  readonly max_vram_bytes?: number | null;
  readonly require_same_gpu_uuid?: boolean;
  readonly description?: string;
}

export type ScenarioAssertion =
  | UiVisibleAssertion
  | UiTextAssertion
  | UiValueAssertion
  | SolverCompletedAssertion
  | NumericCloseAssertion
  | ParityCloseAssertion
  | SeriesCloseAssertion
  | Field3dCloseAssertion
  | ConvergenceOrderAssertion
  | SpectrumPeaksAssertion
  | HysteresisMetricsAssertion
  | StochasticEnsembleAssertion
  | PerfRegressionAssertion;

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
  readonly webgl_profile?: WebGlProfile;
  readonly ui_seed?: UiSeedSpec;
  readonly ui_stages?: readonly UiStageSpec[];
  readonly ui_guardian_policy?: UiGuardianPolicy;
  readonly functional_verdict?: FunctionalVerdict;
  readonly visual_hygiene?: VisualHygieneVerdict;
  readonly inputs: readonly ScenarioInputRef[];
  readonly default_sweep?: ManifestSweep;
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
  readonly schema_version?: ScenarioSchemaVersion;
  readonly scenario_id: string;
  readonly id?: string;
  readonly title: string;
  readonly name?: string;
  readonly goal?: string;
  readonly author?: string;
  readonly base_version_id?: string | null;
  readonly mode: unknown;
  readonly ui_scope?: unknown;
  readonly entrypoint?: unknown;
  readonly target?: string;
  readonly profile?: string;
  readonly timeout_s?: number;
  readonly webgl_profile?: WebGlProfile | null;
  readonly ui_seed?: UiSeedSpec | null;
  readonly ui_stages?: readonly UiStageSpec[] | null;
  readonly ui_guardian_policy?: UiGuardianPolicy | null;
  readonly functional_verdict?: FunctionalVerdict | null;
  readonly visual_hygiene?: VisualHygieneVerdict | null;
  readonly inputs?: readonly ScenarioInputRef[];
  readonly default_sweep?: ManifestSweep | null;
  readonly steps?: readonly ScenarioStep[];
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
  readonly catalog_tier?: CatalogTier;
  readonly source_kind?: StudySourceKind;
  readonly study_family?: string | null;
  readonly package_files?: Record<string, string> | null;
  readonly inline_references?: readonly ReferenceArtifactInput[] | null;
  readonly default_variants?: readonly StudyVariantConfigRecord[] | null;
  readonly fidelity_diagnostics?: readonly ImporterDiagnosticItem[] | null;
}

export type CreateScenarioDraftInput = ScenarioDraftInput;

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
  readonly source_kind?: StudySourceKind;
  readonly study_family?: string | null;
  readonly default_variants?: readonly StudyVariantConfigRecord[];
  readonly fidelity_diagnostics?: readonly ImporterDiagnosticItem[];
  readonly webgl_profile?: WebGlProfile | null;
  readonly ui_seed?: UiSeedSpec | null;
  readonly ui_stages?: readonly UiStageSpec[] | null;
  readonly ui_guardian_policy?: UiGuardianPolicy | null;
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
  readonly catalog_tier: CatalogTier;
  readonly archived_at: string | null;
  readonly archived_by?: string | null;
  readonly source_kind?: StudySourceKind;
  readonly study_family?: string | null;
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
  readonly host_node_id?: string | null;
  readonly gpu_model?: string | null;
  readonly gpu_uuid?: string | null;
  readonly executed_commit_sha?: string | null;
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

export interface GpuDeviceDescriptor {
  readonly uuid: string;
  readonly model: string;
  readonly index?: number | null;
  readonly vram_total_mb?: number | null;
}

export interface AllocatedGpuRecord {
  readonly node_id: string;
  readonly uuid: string;
  readonly model: string | null;
}

export interface GpuDeviceTelemetrySummary {
  readonly device_id: string;
  readonly model?: string | null;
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
  readonly node_id?: string | null;
  readonly gpu_uuid?: string | null;
  readonly gpu_model?: string | null;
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
  readonly allocated_node_id?: string | null;
  readonly allocated_gpu_uuid?: string | null;
  readonly allocated_gpu_model?: string | null;
  readonly confirmed_gpu_uuid?: string | null;
  readonly confirmed_gpu_model?: string | null;
  readonly requested_lane?: ExecutionLane | null;
  readonly executed_commit_date?: string | null;
  readonly executed_worktree_state?: "clean" | "dirty" | "unknown" | null;
  readonly executed_source_snapshot_sha256?: string | null;
  readonly executed_built_at_utc?: string | null;
  readonly executed_product_version?: string | null;
  readonly resolved_lane?: ExecutionLane | null;
  readonly solver_engine?: SolverEngineKind | null;
  readonly discretization?: SolverDiscretization | null;
  readonly device?: SolverDevice | null;
  readonly precision?: SolverPrecision | null;
  readonly requested_solver_spec?: SolverExecutionSpec | null;
  readonly resolved_solver_spec?: ResolvedSolverSpec | null;
  readonly execution_status?: ExecutionStatusKind | null;
  readonly fidelity_status?: FidelityStatusKind | null;
  readonly fidelity_checks?: readonly FidelityCheckRecord[];
  readonly physics_verdict?: PhysicsVerdictKind | null;
  readonly campaign_id?: string | null;
  readonly campaign_node_id?: string | null;
  readonly sweep_param_name?: string | null;
  readonly sweep_param_value?: string | null;
  readonly progress_pct?: number | null;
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
  readonly functional_verdict?: string | null;
  readonly visual_hygiene?: VisualHygieneVerdict | null;
  readonly guardian_summary?: Record<string, unknown> | null;
  readonly stages_provenance?: readonly StageProvenanceRecord[] | null;
  readonly fem_gpu_receipt?: FemGpuExecutionReceiptV1 | null;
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
  readonly allocated_node_id?: string | null;
  readonly allocated_gpu_uuid?: string | null;
  readonly allocated_gpu_model?: string | null;
  readonly confirmed_gpu_uuid?: string | null;
  readonly confirmed_gpu_model?: string | null;
  readonly requested_lane?: ExecutionLane | null;
  readonly executed_commit_date?: string | null;
  readonly executed_worktree_state?: "clean" | "dirty" | "unknown" | null;
  readonly executed_source_snapshot_sha256?: string | null;
  readonly executed_built_at_utc?: string | null;
  readonly executed_product_version?: string | null;
  readonly resolved_lane?: ExecutionLane | null;
  readonly solver_engine?: SolverEngineKind | null;
  readonly discretization?: SolverDiscretization | null;
  readonly device?: SolverDevice | null;
  readonly precision?: SolverPrecision | null;
  readonly requested_solver_spec?: SolverExecutionSpec | null;
  readonly resolved_solver_spec?: ResolvedSolverSpec | null;
  readonly execution_status?: ExecutionStatusKind | null;
  readonly fidelity_status?: FidelityStatusKind | null;
  readonly fidelity_checks?: readonly FidelityCheckRecord[];
  readonly physics_verdict?: PhysicsVerdictKind | null;
  readonly campaign_id?: string | null;
  readonly campaign_node_id?: string | null;
  readonly sweep_param_name?: string | null;
  readonly sweep_param_value?: string | null;
  readonly progress_pct?: number | null;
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
  readonly functional_verdict?: string | null;
  readonly visual_hygiene?: VisualHygieneVerdict | null;
  readonly guardian_summary?: Record<string, unknown> | null;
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
  readonly gpu_devices?: readonly GpuDeviceDescriptor[];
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
  readonly gpu_devices?: readonly GpuDeviceDescriptor[];
}

export interface WorkerClaimRequest {
  readonly worker_id: string;
  readonly worker_type: WorkerType;
  readonly node_id?: string | null;
  readonly supported_modes?: readonly ScenarioMode[];
  readonly capabilities?: readonly string[];
  readonly environment_ids?: readonly string[];
  readonly gpu_devices?: readonly GpuDeviceDescriptor[];
  readonly lease_ttl_s?: number;
}

export interface WorkerClaimAssignment {
  /** Validated binding for the ratio in the exact MuMax3 script handed to the worker. */
  readonly energy_ratio_expect?: { readonly label: string; readonly script_sha256: string } | null;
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
  readonly requested_solver_spec?: SolverExecutionSpec | null;
  readonly campaign_id?: string | null;
  readonly campaign_node_id?: string | null;
  readonly campaign_baseline_run_id?: string | null;
  readonly is_campaign_baseline?: boolean;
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
  readonly allocated_node_id?: string | null;
  readonly allocated_gpu?: AllocatedGpuRecord | null;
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
  readonly resolved_solver_spec?: ResolvedSolverSpec | null;
  readonly execution_node_id?: string | null;
  readonly confirmed_gpu_uuid?: string | null;
  readonly confirmed_gpu_model?: string | null;
  readonly fidelity_status?: FidelityStatusKind | null;
  readonly fidelity_checks?: readonly FidelityCheckRecord[];
  readonly unsupported_reason?: string | null;
  readonly target_execution_id?: string | null;
  readonly solver_duration_ms?: number | null;
  readonly evidence?: readonly Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">[];
  readonly cases?: readonly AttemptTestCaseInput[];
  readonly telemetry?: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null;
  readonly stages_provenance?: readonly StageProvenanceRecord[] | null;
  readonly fem_gpu_receipt?: FemGpuExecutionReceiptV1 | null;
  readonly fdm_gpu_receipt?: FdmGpuExecutionReceiptV2 | null;
  readonly functional_verdict?: FunctionalVerdict | (string & {}) | null;
  readonly visual_hygiene?: VisualHygieneVerdict | null;
  readonly guardian_summary?: GuardianReport | Record<string, unknown> | null;
  readonly message?: string;
}

export type WorkerCompleteRequest = WorkerCompleteAttemptRequest;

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
  readonly name?: string;
  readonly title?: string;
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
  readonly name?: string;
  readonly title?: string;
  readonly cron_expr?: string;
  readonly target_kind: "scenario" | "suite" | "pipeline";
  readonly target_id: string;
  readonly environment_id?: string | null;
  readonly target_checkout?: string | null;
  readonly target_ref_kind?: TargetRefKind | null;
  readonly target_ref?: string | null;
  readonly target_node_id?: string | null;
  readonly version_policy?: "active" | "latest";
  readonly interval_minutes?: number;
  readonly timezone?: string;
  readonly enabled?: boolean;
  readonly created_by?: string;
}

export type ScheduleTickResult = ScheduleOccurrenceRecord[] & {
  readonly triggered: number;
  readonly skipped_overlap: number;
  readonly failed: number;
};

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
  readonly gpu_devices?: readonly GpuDeviceDescriptor[];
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
    | "remote.updated"
    | "campaign.updated"
    | "provisioner.slots_updated"
    | "provisioner.builds_updated";
  readonly lab_run_id?: string;
  readonly attempt_id?: string;
  readonly payload: unknown;
  readonly emitted_at: string;
}

// ── FullMagValid Central Hub: Auth, Machine Tokens, Deduplication & GitHub Issues ──

export type HubUserRole = "admin" | "member";
export type RbacRole = "viewer" | "member" | "scientific_reviewer" | "admin";
export type CatalogTier = "exploratory" | "pr_gate" | "release_gate";
export type ProvisionJobLane = "build_up" | "cleanup" | "reconcile" | "fast_rpc";
export type ProvisionJobStatus = "queued" | "claimed" | "completed" | "failed" | "cancelled";
export type ProvisionSlotState =
  | "empty"
  | "preparing"
  | "warm_idle"
  | "promoting_frontend"
  | "leased"
  | "resetting"
  | "evicting"
  | "quarantined_blocked";

export interface AuthUserRecord {
  readonly user_id: string;
  readonly github_id: number;
  readonly github_login: string;
  readonly display_name: string | null;
  readonly avatar_url: string | null;
  readonly role: HubUserRole;
  readonly rbac_role: RbacRole;
  readonly created_at: string;
  readonly updated_at: string;
  readonly last_login_at: string;
}

export type UserRecord = AuthUserRecord;

export interface UserSessionRecord {
  readonly session_id: string;
  readonly user_id: string;
  readonly expires_at: string;
  readonly revoked_at: string | null;
  readonly created_at: string;
  readonly last_seen_at: string;
}

export const VALID_TOKEN_SCOPES = [
  "worker:solver",
  "worker:ui",
  "provisioner",
  "reporter",
  "ci:ingest",
  "ui:recorder",
  "operator",
] as const;

export type ApiTokenScope = (typeof VALID_TOKEN_SCOPES)[number];

export interface CreateApiTokenInput {
  readonly owner_user_id: string;
  readonly label: string;
  readonly scopes: readonly ApiTokenScope[];
  readonly worker_id?: string | null;
  readonly worker_type?: WorkerType | null;
  readonly allowed_environment_ids?: readonly string[];
  readonly expires_at?: string | null;
}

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
  readonly expires_at: string | null;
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
  readonly host_node_id?: string | null;
  readonly gpu_model?: string | null;
  readonly gpu_uuid?: string | null;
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
  readonly resolved_solver_spec?: ResolvedSolverSpec | null;
  readonly execution_node_id?: string | null;
  readonly confirmed_gpu_uuid?: string | null;
  readonly confirmed_gpu_model?: string | null;
  readonly fidelity_status?: FidelityStatusKind | null;
  readonly fidelity_checks?: readonly FidelityCheckRecord[];
  readonly unsupported_reason?: string | null;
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
  readonly default_sweep?: ManifestSweep | null;
  readonly scenario_id: string;
  readonly title: string;
  readonly goal: string;
  readonly mode: ScenarioMode;
  readonly ui_scope?: UiScope | null;
  readonly target: string;
  readonly profile: string;
  readonly timeout_s?: number;
  readonly catalog_tier?: CatalogTier;
  readonly test_level?: TestLevel;
  readonly purposes?: readonly string[];
  readonly product_area?: ProductArea;
  readonly evidence_tier?: EvidenceTier;
  readonly execution_adapter?: ExecutionAdapter;
  readonly requested_lane?: ExecutionLane | null;
  readonly repo_suite_key?: string | null;
  readonly watch_paths?: readonly string[];
  readonly command?: readonly string[];
  readonly docker_image?: string;
  readonly env?: Readonly<Record<string, string>>;
  readonly steps: readonly ScenarioStep[];
  readonly assertions: readonly ScenarioAssertion[];
  readonly entrypoint_source?: string;
  readonly source_kind?: StudySourceKind | null;
  readonly study_family?: string | null;
  readonly package_files?: Record<string, string>;
  readonly default_variants?: readonly StudyVariantConfigRecord[];
  readonly inline_references?: readonly ReferenceArtifactInput[];
  readonly webgl_profile?: WebGlProfile | null;
  readonly ui_seed?: UiSeedSpec | null;
  readonly ui_stages?: readonly UiStageSpec[];
  readonly ui_guardian_policy?: UiGuardianPolicy | null;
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

// ── FullMagValid v3: Physical Study Workbench, Solver Matrix, Fidelity Gate, MuMax3 Oracle & Convergence ──

export type StudySourceKind = "mx3" | "fullmag_python";
export type SolverEngineKind = "fullmag" | "mumax3";
export type SolverDiscretization = "fdm" | "fdm_multilayer" | "fem";
export type SolverDevice = "cpu" | "gpu";
export type SolverPrecision = "single" | "double";
export type SolverExecutionMode = "strict" | "extended" | "hybrid";
export type FemDemagStrategy = "auto" | "poisson_robin" | "poisson_dirichlet" | "fredkin_koehler";
export type FemDemagFormulation = FemDemagStrategy;
export type LlgIntegratorChoice = "heun" | "rk4" | "rk23" | "rk45" | "abm3";
export type RelaxationAlgorithmChoice =
  | "llg_overdamped"
  | "projected_gradient_bb"
  | "nonlinear_cg"
  | "tangent_plane_implicit";
export type RelaxationAlgorithmKind = RelaxationAlgorithmChoice;

export type ExecutionStatusKind =
  | "completed"
  | "failed"
  | "timed_out"
  | "infra_error"
  | "unsupported_combination"
  | "cancelled";

export type ExecutionStatus = ExecutionStatusKind | "crashed" | "canceled";

export type FidelityStatusKind =
  | "verified"
  | "warning"
  | "diverged"
  | "blocked_by_fidelity"
  | "not_applicable";

export type PhysicsVerdictKind =
  | "passed"
  | "failed"
  | "incomplete"
  | "blocked_by_fidelity"
  | "not_evaluated";

export interface FemAirboxConfig {
  readonly mode?: "auto" | "manual";
  readonly padding_factor: number;
  readonly boundary: "poisson_robin" | "poisson_dirichlet";
  readonly hmax_nm: number;
  readonly hmin_nm?: number | null;
  readonly growth_rate: number;
  readonly field_atol?: number | null;
  readonly field_rtol?: number | null;
  readonly max_dofs?: number | null;
  readonly force?: boolean;
  readonly optimize?: "Netgen" | "Gmsh" | "None" | null;
  readonly optimize_iterations?: number | null;
}

export interface SolverExecutionSpec {
  readonly engine: SolverEngineKind;
  readonly variant_id?: string | null;
  readonly label?: string | null;
  readonly discretization?: SolverDiscretization | null;
  readonly device: SolverDevice;
  readonly precision: SolverPrecision;
  readonly execution_mode?: SolverExecutionMode | null;
  readonly fem_demag?: FemDemagStrategy | null;
  readonly fem_airbox?: FemAirboxConfig | null;
  readonly integrator?: LlgIntegratorChoice | null;
  readonly relaxation?: RelaxationAlgorithmChoice | null;
  readonly script_path?: string | null;
  readonly effective_script_source?: "auto_generated" | "user_override" | null;
  readonly effective_script_sha256?: string | null;
  readonly oracle_cache_policy?: "reuse_by_script_hash" | "force_rerun" | null;
  readonly sweep_param_name?: string | null;
  readonly sweep_param_value?: string | null;
  readonly sweep_param_numeric?: number | null;
  readonly sweep_param_unit?: string | null;
}

export interface ResolvedSolverSpec {
  readonly engine: SolverEngineKind;
  readonly discretization?: SolverDiscretization | null;
  readonly device: SolverDevice;
  readonly precision: SolverPrecision;
  readonly fdm_precision_policy?: string | null;
  readonly execution_mode?: SolverExecutionMode | null;
  readonly fem_demag?: FemDemagStrategy | null;
  readonly integrator?: LlgIntegratorChoice | null;
  readonly relaxation?: RelaxationAlgorithmChoice | null;
  readonly oracle_version?: string | null;
  readonly gpu_arch?: string | null;
  readonly epilogue_version?: string | null;
  readonly gpu_name?: string | null;
  readonly gpu_model?: string | null;
  readonly gpu_uuid?: string | null;
  readonly host_node_id?: string | null;
  readonly cuda_version?: string | null;
  readonly script_sha256?: string | null;
}

export interface FidelityCheckRecord {
  readonly check_id: string;
  readonly label: string;
  readonly expected: unknown;
  readonly observed: unknown;
  readonly passed: boolean;
  readonly severity: "error" | "warning";
  readonly source_line?: number | null;
  readonly detail?: string | null;
}

export type ImporterDiagnosticSeverity =
  | "partial"
  | "approximated"
  | "unsupported"
  | "diverged";

export interface ImporterDiagnosticItem {
  readonly code?: string;
  readonly line?: number;
  readonly construct?: string;
  readonly symbol?: string;
  readonly message: string;
  readonly severity: ImporterDiagnosticSeverity;
}

export type FemGpuExecutionClass =
  | "device_resident"
  | "gpu_operator_host_solver"
  | "hybrid_cpu_poisson"
  | "cpu";

export interface FemGpuExecutionReceiptV1 {
  readonly requested?: string;
  readonly resolved?: string;
  readonly executed?: string;
  readonly execution_class: FemGpuExecutionClass;
  readonly device_ordinal?: number;
  readonly precision?: string;
  readonly integrator?: string;
  readonly required_operator_mask?: number;
  readonly resolved_device_operator_mask?: number;
  readonly resolved_host_operator_mask: number;
  readonly resolved_unknown_operator_mask?: number;
  readonly executed_device_operator_mask?: number;
  readonly executed_host_operator_mask: number;
  readonly executed_unknown_operator_mask?: number;
  readonly fallback_count: number;
  readonly accepted_step_count?: number;
  readonly rejected_attempt_count?: number;
  readonly failed_attempt_count?: number;
  readonly hot_loop_compute_h2d_bytes: number;
  readonly hot_loop_compute_d2h_bytes: number;
  readonly hot_loop_compute_host_sync_count?: number;
  readonly cuda_wait_mode?: Record<string, unknown> | null;
  readonly minimizer_algorithm?: string | null;
  readonly accounting_valid: boolean;
}

export type FdmGpuPrecisionContract =
  | "full_double.v1"
  | "single_storage_fp64_reduction.v1";

export interface FdmGpuExecutionReceiptV2 {
  readonly precision_contract: FdmGpuPrecisionContract;
  readonly requested?: string;
  readonly resolved?: string;
  readonly executed?: string;
  readonly fallback_count?: number;
  readonly hot_loop_full_vector_d2h_bytes?: number;
  readonly realization_id?: string | null;
  readonly accounting_valid?: boolean;
}

export interface StageProvenanceRecord {
  readonly stage_index: number;
  readonly stage_id: string;
  readonly study_kind: string;
  readonly discretization: SolverDiscretization;
  readonly device: SolverDevice;
  readonly precision: SolverPrecision;
  readonly execution_mode?: string | null;
  readonly fem_demag?: FemDemagFormulation | null;
  readonly integrator?: string | null;
  readonly relaxation?: RelaxationAlgorithmKind | null;
  readonly fallback_occurred: boolean;
  readonly gpu_uuid?: string | null;
  readonly fem_gpu_receipt?: FemGpuExecutionReceiptV1 | null;
  readonly fdm_gpu_receipt?: FdmGpuExecutionReceiptV2 | null;
}

export interface Mx3GeometrySummary {
  readonly static_probes_detected?: number;
  readonly grid_size?: readonly [number, number, number] | null;
  readonly cell_size_m?: readonly [number, number, number] | null;
  readonly pbc_repetitions?: readonly [number, number, number] | null;
  readonly shape_kind?: string | null;
  readonly region_count?: number;
  readonly stages_detected?: number;
  readonly [key: string]: unknown;
}

export interface Mx3CharacteristicLengthsNm {
  readonly l_ex_nm: number | null;
  readonly delta_w_nm: number | null;
}

export interface Mx3ValidBridgeOutput {
  readonly static_demag_bindings?: Mx3TranslateResponse["static_demag_bindings"];
  readonly canonical_python_script: string;
  readonly fem_python_script?: string | null;
  readonly extracted_expects: readonly Mx3ExpectExpression[];
  readonly fidelity_diagnostics: readonly ImporterDiagnosticItem[];
  readonly fidelity_status?: FidelityStatusKind;
  readonly geometry_summary: Mx3GeometrySummary | Record<string, unknown>;
  readonly characteristic_lengths_nm: Mx3CharacteristicLengthsNm;
  readonly heterogeneous_ms: boolean;
  readonly translator_source: "fullmag_importer" | "static_analyzer";
}

export interface Mx3ExpectExpression {
  readonly line: number;
  readonly label: string;
  readonly actual_expr: string;
  readonly expected_value: number | null;
  readonly tolerance: number | null;
  readonly kind?: "scalar" | "vector_component";
  readonly component?: "x" | "y" | "z" | null;
  readonly observable_key?: string;
  readonly unit?: string;
  /** The source observation needs manual review before creating a comparison. */
  readonly comparison_issue?: string;
}

export interface Mx3TranslateResponse {
  readonly translator_source: "fullmag_importer" | "static_analyzer";
  readonly study_py: string;
  readonly fem_study_py?: string;
  readonly diagnostics: readonly ImporterDiagnosticItem[];
  readonly fidelity_status: FidelityStatusKind;
  readonly extracted_expects: readonly Mx3ExpectExpression[];
  readonly detected_grid: readonly [number, number, number] | null;
  readonly detected_cell_m: readonly [number, number, number] | null;
  readonly stages_detected: number;
  /** Subset of stages_detected that sample a prescribed state without time integration. */
  readonly static_probes_detected?: number;
  /** Source-derived bindings for checking worker observations independently of the Python hook. */
  readonly static_demag_bindings?: readonly {
    readonly key: string;
    readonly stage_id: string;
    readonly axis: number;
    readonly m: readonly [number, number, number];
  }[];
}

export interface PlannerCapabilityCell {
  readonly cell_id: string;
  readonly engine: SolverEngineKind;
  readonly label: string;
  readonly discretization: SolverDiscretization | null;
  readonly device: SolverDevice;
  readonly precision: SolverPrecision;
  readonly fem_demag?: FemDemagStrategy | null;
  readonly requires_airbox: boolean;
  readonly supported: boolean;
  readonly precision_policy_id: string | null;
  readonly reason: string;
}

export interface StudyVariantConfigRecord {
  readonly variant_id: string;
  readonly label: string;
  readonly spec: SolverExecutionSpec;
  readonly enabled: boolean;
  readonly auto_generated_script?: string | null;
  readonly override_script?: string | null;
}

export interface RenderVariantsRequest {
  readonly study_py: string;
  readonly reference_mx3?: string | null;
  readonly variants: readonly StudyVariantConfigRecord[];
  readonly include_mumax3_oracle?: boolean;
  readonly mumax3_include_sweep?: boolean;
  readonly mumax3_force_rerun?: boolean;
  readonly sweep_param_name?: string | null;
  readonly sweep_param_unit?: string | null;
  readonly sweep_points?: readonly { readonly label: string; readonly value: number }[];
}

export interface RenderedVariantJobPreview {
  readonly job_index: number;
  readonly node_id: string;
  readonly variant_id: string;
  readonly label: string;
  readonly spec: SolverExecutionSpec;
  readonly script_filename: string;
  readonly script_source: "auto_generated" | "user_override" | "reference_mx3";
  readonly effective_script: string;
  readonly blocked: boolean;
  readonly block_reason: string | null;
  readonly target_environment_id: string;
  readonly preferred_worker_hint: string;
  readonly cache_policy: string;
}

export interface RenderVariantsResponse {
  readonly total_simulations: number;
  readonly runnable_simulations: number;
  readonly blocked_simulations: number;
  readonly jobs: readonly RenderedVariantJobPreview[];
  readonly worker_summary: readonly {
    readonly worker_hint: string;
    readonly environment_id: string;
    readonly job_count: number;
  }[];
  readonly capabilities: readonly PlannerCapabilityCell[];
}

export interface CampaignDagNodeRecord {
  readonly node_id: string;
  readonly kind: "root" | "oracle" | "variant_run" | "aggregation";
  readonly branch_id: string;
  readonly branch_label: string;
  readonly title: string;
  readonly subtitle: string;
  readonly lab_run_id: string | null;
  readonly attempt_id: string | null;
  readonly spec: SolverExecutionSpec | null;
  readonly resolved_spec: ResolvedSolverSpec | null;
  readonly status: "queued" | "running" | "completed" | "failed" | "cancelled";
  readonly execution_status: ExecutionStatusKind | null;
  readonly fidelity_status: FidelityStatusKind | null;
  readonly physics_verdict: PhysicsVerdictKind | null;
  readonly verdict: Verdict | null;
  readonly progress_pct: number;
  readonly worker_id: string | null;
  readonly host_node_id?: string | null;
  readonly gpu_model?: string | null;
  readonly gpu_uuid?: string | null;
  readonly commit_sha?: string | null;
  readonly duration_ms: number | null;
  readonly vram_peak_bytes: number | null;
  readonly ram_peak_bytes: number | null;
  readonly cache_hit: boolean;
  readonly primary_metric_label: string | null;
  readonly primary_metric_value: number | null;
  readonly primary_metric_unit: string | null;
  readonly tolerance_budget_pct: number | null;
}

export interface CampaignDagEdgeRecord {
  readonly from_node_id: string;
  readonly to_node_id: string;
  readonly style: "solid" | "reference_dashed";
}

export interface ComparisonCampaignRecord {
  readonly campaign_id: string;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly title: string;
  readonly target_ref_kind: TargetRefKind | null;
  readonly target_ref: string | null;
  readonly target_checkout: string | null;
  readonly target_commit_sha: string | null;
  readonly target_node_id: string | null;
  readonly target_dirty: boolean;
  readonly baseline_mode: "oracle_mumax3" | "baseline_variant" | "analytical";
  readonly baseline_run_id: string | null;
  readonly sweep_param_name: string | null;
  readonly sweep_param_unit: string | null;
  readonly status: "queued" | "running" | "completed" | "cancelled";
  readonly execution_summary: {
    readonly total: number;
    readonly completed: number;
    readonly running: number;
    readonly queued: number;
    readonly failed: number;
    readonly unsupported: number;
  };
  readonly fidelity_status: FidelityStatusKind;
  readonly physics_summary: {
    readonly passed: number;
    readonly warn: number;
    readonly failed: number;
    readonly blocked: number;
  };
  readonly run_ids: readonly string[];
  readonly nodes: readonly CampaignDagNodeRecord[];
  readonly edges: readonly CampaignDagEdgeRecord[];
  readonly requested_by: string;
  readonly created_at: string;
  readonly updated_at: string;
}

export interface CreateCampaignInput {
  readonly version_id?: string | null;
  readonly title?: string | null;
  readonly target_ref_kind?: TargetRefKind | null;
  readonly target_ref?: string | null;
  readonly target_checkout?: string | null;
  readonly target_commit?: string | null;
  readonly target_node_id?: string | null;
  readonly provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
  readonly force_rerun?: boolean;
  readonly include_mumax3_oracle?: boolean;
  readonly mumax3_include_sweep?: boolean;
  readonly mumax3_force_rerun?: boolean;
  readonly baseline_mode?: "oracle_mumax3" | "baseline_variant" | "analytical";
  readonly variants: readonly StudyVariantConfigRecord[];
  readonly sweep_param_name?: string | null;
  readonly sweep_param_unit?: string | null;
  readonly sweep_points?: readonly { readonly label: string; readonly value: number }[];
  readonly requested_by?: string;
  readonly idempotency_key?: string | null;
}

export interface AttemptNumericMetricRecord {
  readonly metric_id: string;
  readonly attempt_id: string;
  readonly lab_run_id: string;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly campaign_id: string | null;
  readonly metric_key: string;
  readonly unit: string;
  readonly actual_value: number;
  readonly expected_value: number | null;
  readonly abs_error: number | null;
  readonly rel_error: number | null;
  readonly tolerance_budget_pct: number | null;
  readonly solver_engine: SolverEngineKind;
  readonly discretization: SolverDiscretization | null;
  readonly device: SolverDevice;
  readonly precision: SolverPrecision;
  readonly variant_label: string;
  readonly sweep_param_name: string | null;
  readonly sweep_param_numeric: number | null;
  readonly commit_sha: string | null;
  readonly commit_date: string | null;
  readonly ref_name: string | null;
  readonly is_dirty: boolean;
  readonly verdict: Verdict | null;
  readonly duration_ms: number | null;
  readonly vram_peak_bytes: number | null;
  readonly ram_peak_bytes: number | null;
  readonly gpu_label: string | null;
  readonly node_id?: string | null;
  readonly gpu_model?: string | null;
  readonly gpu_uuid?: string | null;
  readonly created_at: string;
}

export interface AlignedSeriesChannel {
  readonly run_id: string;
  readonly label: string;
  readonly solver_engine: SolverEngineKind;
  readonly discretization: SolverDiscretization | null;
  /** Execution reported by the worker. An unconfirmed request is not a measurement. */
  readonly device: SolverDevice | null;
  readonly precision: SolverPrecision | null;
  readonly requested_device?: SolverDevice | null;
  readonly requested_precision?: SolverPrecision | null;
  readonly is_baseline: boolean;
  readonly comparison_issue?: "sweep_mismatch" | null;
  /** Times for these trajectory and residual samples. Omitted by legacy responses. */
  readonly x_values?: readonly number[];
  readonly commit_sha?: string | null;
  readonly host_node_id?: string | null;
  readonly gpu_model?: string | null;
  readonly gpu_uuid?: string | null;
  readonly y_values: readonly number[];
  readonly delta_values: readonly number[];
  readonly max_abs_error: number | null;
  readonly l2_error: number | null;
  readonly rel_l2_error: number | null;
  readonly rms_error: number | null;
  readonly tolerance_budget_pct: number | null;
  readonly passed: boolean | null;
  readonly duration_ms: number | null;
  readonly speedup_vs_baseline: number | null;
  readonly vram_peak_bytes: number | null;
  readonly ram_peak_bytes: number | null;
  readonly execution_status: ExecutionStatusKind | null;
  readonly fidelity_status: FidelityStatusKind | null;
  readonly physics_verdict: PhysicsVerdictKind | null;
}

export interface StudyResultsComparisonResponse {
  readonly scenario_id: string;
  readonly campaign_id: string | null;
  readonly metric_key: string;
  readonly x_label: string;
  readonly x_unit: string;
  readonly y_unit: string;
  readonly baseline_run_id: string | null;
  readonly x_values: readonly number[];
  readonly atol: number | null;
  readonly rtol: number | null;
  readonly available_metrics: readonly string[];
  readonly channels: readonly AlignedSeriesChannel[];
  readonly scalar_rows: readonly {
    readonly metric_key: string;
    readonly unit: string;
    readonly expected_value: number | null;
    readonly values_by_run_id: Record<
      string,
      {
        readonly actual: number;
        readonly abs_error: number | null;
        readonly rel_error: number | null;
        readonly tolerance_budget_pct: number | null;
      }
    >;
  }[];
}

export interface StudyMetricSeriesIdentity {
  readonly series_key: string;
  readonly label: string;
  readonly version_id: string;
  readonly version_number: number;
  readonly variant_id: string | null;
  readonly solver_engine: SolverEngineKind;
  readonly discretization: SolverDiscretization | null;
  readonly device: SolverDevice;
  readonly precision: SolverPrecision;
  readonly unit: string;
  readonly sweep_param_name: string | null;
  readonly sweep_param_unit: string | null;
}

export interface ConvergenceOrderSeries extends StudyMetricSeriesIdentity {
  readonly commit_sha: string | null;
  readonly points: readonly {
    readonly run_id: string;
    readonly param_label: string;
    readonly param_value: number;
    readonly error: number;
    readonly threshold: number | null;
    readonly passed: boolean | null;
  }[];
  readonly observed_order_p: number | null;
  readonly segment_orders: readonly number[];
  readonly plateau_detected: boolean;
  readonly finest_passed: boolean | null;
}

export interface StudyConvergenceResponse {
  readonly scenario_id: string;
  readonly campaign_id: string | null;
  readonly metric_key: string;
  readonly sweep_param_name: string;
  readonly sweep_param_unit: string;
  readonly inverse_param: boolean;
  readonly unit: string;
  readonly available_metrics: readonly string[];
  readonly excluded_attempt_count: number;
  readonly threshold: number | null;
  readonly target_order_p: number | null;
  readonly series: readonly ConvergenceOrderSeries[];
}

export interface CheckoutTrendSeries extends StudyMetricSeriesIdentity {
  readonly sweep_param_numeric: number | null;
  readonly sweep_param_value: string | null;
  readonly effective_script_sha256: string | null;
  readonly comparable: boolean;
  readonly expected_value: number | null;
  readonly threshold: number | null;
  readonly points: readonly CheckoutTrendPoint[];
}

export interface CheckoutTrendPoint {
  readonly commit_sha: string;
  readonly short_sha: string;
  readonly commit_date: string | null;
  readonly ref_label: string | null;
  readonly is_dirty: boolean;
  readonly run_count: number;
  readonly median_value: number;
  readonly min_value: number;
  readonly max_value: number;
  readonly stddev_value: number;
  readonly median_abs_error: number | null;
  readonly median_duration_ms: number | null;
  readonly median_vram_bytes: number | null;
  readonly criteria_versions: readonly string[];
  readonly gpu_labels: readonly string[];
  readonly gpu_uuids?: readonly string[];
  readonly runs: readonly {
    readonly attempt_id: string;
    readonly lab_run_id: string;
    readonly version_id: string;
    readonly actual_value: number;
    readonly abs_error: number | null;
    readonly verdict: Verdict | null;
    readonly duration_ms: number | null;
    readonly vram_peak_bytes?: number | null;
    readonly host_node_id?: string | null;
    readonly gpu_model?: string | null;
    readonly gpu_uuid?: string | null;
    readonly created_at: string;
  }[];
}

export interface StudyCheckoutTrendsResponse {
  readonly scenario_id: string;
  readonly metric_key: string;
  readonly unit: string;
  readonly available_metrics: readonly string[];
  readonly available_gpus?: readonly {
    readonly gpu_uuid: string;
    readonly gpu_model: string | null;
    readonly host_node_id: string | null;
  }[];
  readonly selected_gpu_uuid?: string | null;
  readonly excluded_attempt_count: number;
  /** Shared absolute error allowance, only if every displayed point agrees. */
  readonly threshold: number | null;
  readonly series: readonly CheckoutTrendSeries[];
}

export interface DraftCriteriaEvalRequest {
  readonly lab_run_id: string;
  readonly assertions: readonly ScenarioAssertion[];
  readonly inline_references?: readonly ReferenceArtifactInput[];
}

export interface DraftCriteriaEvalItem {
  readonly assertion_id: string;
  readonly kind: AssertionKind;
  readonly metric_key: string;
  readonly observed: number | null;
  readonly expected: number | null;
  readonly unit: string;
  readonly deviation: number | null;
  readonly allowed: number | null;
  readonly passed: boolean;
  readonly reason: string | null;
}

export interface DraftCriteriaEvalResponse {
  readonly lab_run_id: string;
  readonly scenario_id: string;
  readonly would_pass: boolean;
  readonly results: readonly DraftCriteriaEvalItem[];
}

export interface OvfSummaryRecord {
  readonly file: string;
  readonly source_path?: string;
  readonly sha256: string;
  readonly format: string;
  readonly endianness?: "little" | "big" | "text";
  readonly valuedim: number;
  readonly grid_nodes: readonly [number, number, number];
  readonly cell_size_m: readonly [number, number, number];
  readonly total_cells: number;
  readonly active_cells: number;
  readonly active_fraction: number;
  readonly ovf_masked_geometry: boolean;
  readonly ovf_mx_final: number;
  readonly ovf_my_final: number;
  readonly ovf_mz_final: number;
  readonly ovf_m_norm_final: number;
  readonly ovf_grid_mx_final: number;
  readonly ovf_grid_my_final: number;
  readonly ovf_grid_mz_final: number;
  readonly ovf_m_rms_x: number;
  readonly ovf_m_rms_y: number;
  readonly ovf_m_rms_z: number;
  readonly ovf_m_norm_max_err: number;
  readonly ovf_uploaded?: boolean;
  readonly ovf_upload_skipped_reason?: string | null;
}

export interface OracleReferenceResponse {
  readonly scenario_id: string;
  readonly version_id: string;
  readonly script_sha256: string | null;
  readonly found: boolean;
  readonly lab_run_id: string | null;
  readonly attempt_id: string | null;
  readonly status: string | null;
  readonly verdict: string | null;
  readonly oracle_version: string | null;
  readonly gpu_model: string | null;
  readonly created_at: string | null;
  readonly observables: Readonly<Record<string, number>>;
  readonly observable_artifact: { readonly path: string; readonly sha256: string } | null;
  readonly ovf_summary: OvfSummaryRecord | null;
  readonly inflight_run: {
    readonly lab_run_id: string;
    readonly attempt_id: string | null;
    readonly status: string;
  } | null;
}

// ── FullMagValid v4: 4-Lane Provisioner Queue, Slot Pool, RBAC, Four-Eyes Reviews, Audit Log & Release Gate ──

export interface ProvisionJobRecord {
  readonly job_id: string;
  readonly attempt_id: string | null;
  readonly node_id: string;
  readonly lane: ProvisionJobLane;
  readonly priority: number;
  readonly status: ProvisionJobStatus;
  readonly slot_id: string | null;
  readonly requested_commit_sha: string | null;
  readonly payload: Record<string, unknown>;
  readonly result: Record<string, unknown> | null;
  readonly error_code: string | null;
  readonly error_detail: string | null;
  readonly claimed_by: string | null;
  readonly lease_expires_at: string | null;
  readonly attempt_count: number;
  readonly created_at: string;
  readonly updated_at: string;
  readonly finished_at: string | null;
}

export interface ProvisionSlotRecord {
  readonly node_id: string;
  readonly slot_id: string;
  readonly compose_project: string;
  readonly state: ProvisionSlotState;
  readonly current_commit_sha: string | null;
  readonly frontend_ready: boolean;
  readonly leased_attempt_id: string | null;
  readonly leased_recorder_session_id: string | null;
  readonly free_disk_bytes: number | null;
  readonly block_reason: string | null;
  readonly updated_at: string;
}

export interface BuiltPackageRecord {
  readonly node_id: string;
  readonly package_key: string;
  readonly commit_sha: string;
  readonly commit_date: string | null;
  readonly commit_title: string | null;
  readonly runtime_source_digest: string | null;
  readonly source_dirty: boolean;
  readonly build_mode: string;
  readonly cuda_architectures: string | null;
  readonly compatible_with_node: boolean;
  readonly size_bytes: number;
  readonly built_at: string;
}

export interface SharedCacheVolumeStatus {
  readonly role: "packages" | "cargo" | "pnpm";
  readonly volume_name: string;
  readonly present: boolean;
  readonly retained_entries?: number | null;
  readonly max_entries?: number | null;
}

// Backward-compatible display defaults for the launcher artifact index.
// They do not limit group packages or authorize any TestLab eviction.
export const DEFAULT_ARTIFACT_INDEX_ENTRIES = 8;
export const DEFAULT_ARTIFACT_INDEX_BYTES = 64 * 1024 ** 3;

export type PostBuildCleanupStatus = "succeeded" | "partial" | "deferred_busy" | "failed";

export interface PostBuildCleanupReport {
  readonly ran_at: string;
  readonly trigger: "post_build" | "manual";
  readonly status: PostBuildCleanupStatus;
  readonly max_built_versions: number;
  readonly kept_built_versions: number;
  readonly evicted_package_keys: readonly string[];
  readonly removed_dev_tags: readonly string[];
  readonly removed_slot_images: readonly string[];
  readonly buildkit_summary: string | null;
  readonly free_disk_bytes_before: number | null;
  readonly free_disk_bytes_after: number | null;
  readonly errors: readonly string[];
}

export interface NodeBuildInventorySnapshot {
  readonly node_id: string;
  readonly active_cuda_architectures: string | null;
  readonly max_built_versions: number;
  readonly max_built_bytes: number;
  readonly free_disk_bytes: number | null;
  readonly disk_used_pct: number | null;
  readonly packages: readonly BuiltPackageRecord[];
  readonly shared_volumes: readonly SharedCacheVolumeStatus[];
  readonly last_cleanup: PostBuildCleanupReport | null;
  readonly updated_at: string;
}

export interface ProvisionerBuildsResponse {
  readonly slots: readonly ProvisionSlotRecord[];
  readonly inventories: readonly NodeBuildInventorySnapshot[];
  readonly max_built_versions_default: number;
}

export interface BatchRunRequest {
  readonly scenario_ids: readonly string[];
  readonly environment_id?: string | null;
  readonly target_checkout?: string | null;
  readonly target_commit?: string | null;
  readonly target_ref_kind?: TargetRefKind | null;
  readonly target_ref?: string | null;
  readonly target_node_id?: string | null;
  readonly requested_lane?: ExecutionLane | null;
  readonly target_dirty?: boolean;
  readonly force_rerun?: boolean;
  readonly provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
}

export interface BatchRunSkippedItem {
  readonly scenario_id: string;
  readonly reason: string;
}

export interface BatchRunResponse {
  readonly resolved_commit: string | null;
  readonly runs: readonly LabRunRecord[];
  readonly skipped: readonly BatchRunSkippedItem[];
}

export type ScientificReviewKind = "criteria_change_approval" | "exploratory_fidelity_waiver";

export interface ScientificReviewRecord {
  readonly review_id: string;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly review_kind: ScientificReviewKind;
  readonly author_user_id: string;
  readonly reviewer_user_id: string;
  readonly rationale: string;
  readonly diff_hash: string;
  readonly created_at: string;
}

export type SecurityAuditActorKind = "user" | "api_token" | "system";

export interface SecurityAuditLogEntry {
  readonly audit_id: number;
  readonly actor_kind: SecurityAuditActorKind;
  readonly actor_id: string;
  readonly action: string;
  readonly target_type: string;
  readonly target_id?: string | null;
  readonly ip_address?: string | null;
  readonly metadata?: Record<string, unknown>;
  readonly created_at: string;
}

export interface PaginatedRunsResponse {
  readonly runs: readonly LabRunRecord[];
  readonly next_cursor: string | null;
  readonly limit: number;
}

export interface ReleaseQualificationGateEntry {
  readonly scenario_id: string;
  readonly version_id: string;
  readonly package_sha256: string;
  readonly lab_run_id: string;
  readonly attempt_id: string | null;
  readonly verdict: Verdict;
  readonly fidelity_status: FidelityStatusKind | null;
  readonly visual_hygiene: VisualHygieneVerdict | null;
  readonly covered_lanes: readonly ExecutionLane[];
  readonly executed_commit_sha: string;
}

export interface ReleaseQualificationReceiptV1 {
  readonly schema_version: "fullmagvalid/release-qualification-receipt-v1";
  readonly receipt_id: string;
  readonly git_commit: string;
  readonly source_snapshot_sha256: string | null;
  readonly qualified_at: string;
  readonly hub_origin: string | null;
  readonly covered_lanes: readonly ExecutionLane[];
  readonly scenarios: readonly ReleaseQualificationGateEntry[];
  readonly signature_algorithm: "hmac-sha256" | "ed25519";
  readonly key_id?: string | null;
  readonly signature: string;
}

export type UiRecorderSessionMode = "local_headed" | "remote_stream";

export type UiRecorderSealModifier = "ctrl" | "alt";

export type UiRecorderBackgroundTracking = "track" | "ignore_explore";

export type UiRecorderSessionStatus =
  | "provisioning"
  | "dirty_prep"
  | "recording"
  | "saving"
  | "closed"
  | "failed";

export interface UiRecorderSessionRecord {
  readonly recorder_session_id: string;
  readonly scenario_id: string;
  readonly base_version_id: string | null;
  readonly mode: UiRecorderSessionMode;
  readonly node_id: string;
  readonly slot_id: string | null;
  readonly environment_id?: string | null;
  readonly allocated_gpu_uuid?: string | null;
  readonly target_commit_sha: string;
  readonly target_url?: string | null;
  readonly backend_api_url?: string | null;
  readonly webgl_profile: WebGlProfile;
  readonly viewport_spec: string;
  readonly seal_modifier: UiRecorderSealModifier;
  readonly background_tracking: UiRecorderBackgroundTracking;
  readonly status: UiRecorderSessionStatus;
  readonly auto_seed_captured: boolean;
  readonly draft_ui_seed: UiSeedSpec | null;
  readonly draft_ui_stages: readonly UiStageSpec[];
  readonly custom_blocks: Readonly<Record<string, string>>;
  readonly draft_fixture_paths?: readonly string[];
  readonly owner_user_id: string;
  readonly lease_expires_at: string;
  readonly created_at: string;
  readonly updated_at: string;
}

export interface CreateUiRecorderSessionInput {
  readonly scenario_id: string;
  readonly base_version_id?: string | null;
  readonly mode?: UiRecorderSessionMode;
  readonly node_id?: string | null;
  readonly slot_id?: string | null;
  readonly environment_id?: string | null;
  readonly gpu_uuid?: string | null;
  readonly target_commit_sha?: string | null;
  readonly webgl_profile?: WebGlProfile;
  readonly viewport_spec?: string;
  readonly seal_modifier?: UiRecorderSealModifier;
  readonly background_tracking?: UiRecorderBackgroundTracking;
  readonly custom_blocks?: Readonly<Record<string, string>>;
  readonly owner_user_id: string;
  readonly idle_timeout_s?: number;
}

export interface UpdateUiRecorderSessionDraftInput {
  readonly status?: UiRecorderSessionStatus;
  readonly slot_id?: string | null;
  readonly seal_modifier?: UiRecorderSealModifier;
  readonly background_tracking?: UiRecorderBackgroundTracking;
  readonly auto_seed_captured?: boolean;
  readonly draft_ui_seed?: UiSeedSpec | null;
  readonly draft_ui_stages?: readonly UiStageSpec[];
  readonly custom_blocks?: Readonly<Record<string, string>>;
  readonly draft_fixtures?: Readonly<Record<string, string>>;
  readonly idle_timeout_s?: number;
}
