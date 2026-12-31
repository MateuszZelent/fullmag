import { createHash, randomBytes, randomUUID } from "node:crypto";
import { EventEmitter } from "node:events";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { gunzipSync, gzipSync } from "node:zlib";

import {
  DEFAULT_ARTIFACT_INDEX_BYTES,
  DEFAULT_ARTIFACT_INDEX_ENTRIES,
  expectedEntrypointForMode,
  hasEnergyRatioAssertion,
  hasOracleParityAssertions,
  resolveAssertionLimits,
  resolveCampaignSweep,
  isEvidenceTier,
  isExecutionAdapter,
  isExecutionLane,
  isProductArea,
  isSafeRelativePath,
  isScenarioMode,
  isTargetRefKind,
  isTestLevel,
  requiredResourcesForExecution,
  resolveTestRepositoryLayout,
  validateModeAndScope,
  validateScenarioDraftInput,
  VALID_TOKEN_SCOPES,
  workerTypeForMode,
  type ActorRole,
  type AlignedSeriesChannel,
  type AllocatedGpuRecord,
  type ApiTokenRecord,
  type ApiTokenScope,
  type AssertionKind,
  type AttemptArtifactRecord,
  type AttemptEvidenceRecord,
  type AttemptEventRecord,
  type AttemptLogEntry,
  type AttemptLogStream,
  type AttemptNumericMetricRecord,
  type AttemptStageKey,
  type AttemptStageRecord,
  type AttemptStageStatus,
  type AttemptTelemetrySummary,
  type AttemptTestCaseInput,
  type AttemptTestCaseRecord,
  type AuthUserRecord,
  type AuthoringClientId,
  type AuthoringSessionActionRecord,
  type AuthoringSessionRecord,
  type BuildIdentitySnapshot,
  type CampaignDagEdgeRecord,
  type CampaignDagNodeRecord,
  type CatalogTier,
  type CertifiedAttemptResult,
  type CheckoutTrendPoint,
  type CiIngestRunRequest,
  type CiIngestRunResponse,
  type CommitDiffRecord,
  type ComparisonCampaignRecord,
  type ConvergenceOrderAssertion,
  type ConvergenceOrderSeries,
  type CreateApiTokenInput,
  type CreateCampaignInput,
  type CreateUiRecorderSessionInput,
  type DeclarativeCatalogEntry,
  type DraftCriteriaEvalRequest,
  type DraftCriteriaEvalResponse,
  type EnvironmentRecord,
  type EvidenceTier,
  type ExecutionAdapter,
  type ExecutionLane,
  type ExecutionStatusKind,
  type FemGpuExecutionReceiptV1,
  type FidelityCheckRecord,
  type FidelityStatusKind,
  type Field3dCloseAssertion,
  type FrozenScenarioPin,
  type FunctionalVerdict,
  type GitHubIssueLinkRecord,
  type BatchRunSkippedItem,
  type BuiltPackageRecord,
  type GpuDeviceDescriptor,
  type GpuDeviceTelemetrySummary,
  type HubUserRole,
  type HysteresisMetricsAssertion,
  type ImporterDiagnosticItem,
  type LabRunRecord,
  type LiveFrameRecord,
  type NodeBuildInventorySnapshot,
  type NumericCloseAssertion,
  type OracleReferenceResponse,
  type OvfSummaryRecord,
  type PackageBundleRecord,
  type PaginatedRunsResponse,
  type ParityCloseAssertion,
  type PerfRegressionAssertion,
  type PhysicsBaselineSource,
  type PhysicsVerdictKind,
  type PipelineRunRecord,
  type PipelineStageDefinition,
  type PipelineStageExecutionState,
  type PortalStatusSnapshot,
  type PortalStreamMessage,
  type PostBuildCleanupReport,
  type PostBuildCleanupStatus,
  type ProductArea,
  type ProvenanceCompleteness,
  type ProvisionerCheckoutInfo,
  type ProvisionJobLane,
  type ProvisionJobRecord,
  type ProvisionJobStatus,
  type ProvisionSlotRecord,
  type ProvisionSlotState,
  type RbacRole,
  type ReconcileAttemptInput,
  type ReferenceArtifactInput,
  type ReferenceArtifactRecord,
  type RegressionDiffAssertion,
  type RegressionDiffCase,
  type RegressionMatrixCell,
  type RegressionMatrixColumn,
  type RegressionMatrixResponse,
  type RegressionMatrixRow,
  type RemoteRefRecord,
  type ResolvedSolverSpec,
  type ResourceReservationRecord,
  type RunAttemptRecord,
  type RunDedupStatus,
  type RunnerNodeRecord,
  type RunTriggerSource,
  type ScenarioAssertion,
  type ScenarioDetailRecord,
  type ScenarioDraftInput,
  type ScenarioFreshnessRecord,
  type ScenarioHistoryItem,
  type ScenarioHistoryResponse,
  type ScenarioManifestV1,
  type ScenarioMode,
  type ScenarioRecord,
  type ScenarioRegressionSummary,
  type SharedCacheVolumeStatus,
  type ScenarioVersionDiffRecord,
  type ScenarioVersionRecord,
  type ScheduleInput,
  type ScheduleOccurrenceRecord,
  type ScheduleTickResult,
  type ScientificReviewKind,
  type ScientificReviewRecord,
  type SecurityAuditActorKind,
  type SecurityAuditLogEntry,
  type SeriesCloseAssertion,
  type SolverDevice,
  type SolverDiscretization,
  type SolverEngineKind,
  type SolverExecutionSpec,
  type SolverPrecision,
  type SpectrumPeaksAssertion,
  type StageProvenanceRecord,
  type StochasticEnsembleAssertion,
  type StudyCheckoutTrendsResponse,
  type StudyConvergenceResponse,
  type StudyResultsComparisonResponse,
  type StudySourceKind,
  type StudyVariantConfigRecord,
  type SuiteRunRecord,
  type SuiteSelector,
  type ScheduleRecord,
  type TargetRefKind,
  type TestLevel,
  type TestPipelineInput,
  type TestPipelineRecord,
  type TestSuiteInput,
  type TestSuiteRecord,
  type UiGuardianPolicy,
  type UiRecorderBackgroundTracking,
  type UiRecorderSealModifier,
  type UiRecorderSessionMode,
  type UiRecorderSessionRecord,
  type UiRecorderSessionStatus,
  type UiScope,
  type UiSeedSpec,
  type UiStageSpec,
  type UpdateUiRecorderSessionDraftInput,
  type UserRecord,
  type UserSessionRecord,
  type ValidationCacheLookupResult,
  type Verdict,
  type VersionActivationRecord,
  type VersionQualificationRecord,
  type VisualHygieneVerdict,
  type WebGlProfile,
  type WorkerArtifactUploadRequest,
  type WorkerClaimAssignment,
  type WorkerClaimRequest,
  type WorkerCompleteAttemptRequest,
  type WorkerEventBatchRequest,
  type WorkerHeartbeatRequest,
  type WorkerLiveFrameRequest,
  type WorkerLogBatchRequest,
  type WorkerRegisterInput,
  type WorkerRegistrationRecord,
  type WorkerStageUpdateRequest,
  type WorkerType,
} from "@testlab/contracts";
import {
  alignAndCompareSeries,
  composeUiAttemptVerdict,
  computeObservedConvergenceOrder,
  evaluateAttemptVerdict,
  evaluateConvergenceOrder,
  evaluateDraftCriteriaOnMetrics,
  evaluateField3dClose,
  evaluateHysteresisMetrics,
  evaluateNumericClose,
  evaluatePerfRegression,
  evaluateSeriesClose,
  evaluateSpectrumPeaks,
  evaluateStochasticEnsemble,
  evaluateTelemetryCompleteness,
  evaluateThreePartVerdict,
  ENERGY_RATIO_CERTIFICATE,
  STATIC_DEMAG_CERTIFICATE,
  verifyStaticDemag,
  extractMicromagneticEnergyScaleInUnit,
  extractNumericPayloadField,
  isDimensionalEnergyUnit,
  parseSeriesArtifact,
  profileRequiresGpu,
  resolveNumericTolerances,
  verifyEnergyRatio,
  type ConvergencePoint,
  type EnsembleArtifact,
  type Field3dComparisonReport,
  type HysteresisArtifact,
  type ParsedSeriesTable,
  type SeriesCurve,
  type SpectrumArtifact,
} from "@testlab/verification";

import { ActivityTouchBuffer, type ActivityTouchFlushResult } from "./activity-touch-buffer.js";
import {
  CatalogIntegrityError,
  LEGACY_DECLARATIVE_STUB_HEADER,
} from "./catalog-loader.js";
import { buildScenarioVersionDiff, computeCriteriaDiffHash } from "./diff.js";
import {
  ConflictError,
  ForbiddenError,
  LeaseMismatchError,
  NotFoundError,
  TestLabError,
  ValidationError,
} from "./errors.js";
import { evaluateScenarioFreshness } from "./impact.js";
import { applyMigrations, seedDefaultEnvironments } from "./migrations.js";
import {
  analyzeMx3Source,
  canonicalSolverSpecHash,
  checkSolverSpecLegality,
  hasOnlyStaticProbes,
  renderVariantPlan,
  requestedStudyTimestepSeconds,
  solverSpecToEnvironmentId,
  solverSpecToLane,
  solverSpecToProfileKey,
} from "./study-codegen.js";

export interface TestLabStoreOptions {
  readonly dbPath: string;
  readonly artifactsDir: string;
}

export interface EnqueueRunInput {
  readonly scenario_id: string;
  readonly version_id?: string | null;
  readonly environment_id?: string | null;
  readonly requested_profile?: string | null;
  readonly target_checkout?: string | null;
  readonly target_commit?: string | null;
  readonly requested_target_kind?: TargetRefKind | null;
  readonly requested_ref?: string | null;
  readonly requested_node_id?: string | null;
  readonly requested_lane?: ExecutionLane | null;
  readonly requested_solver_spec?: SolverExecutionSpec | null;
  readonly campaign_id?: string | null;
  readonly campaign_node_id?: string | null;
  readonly sweep_param_name?: string | null;
  readonly sweep_param_value?: string | null;
  readonly target_dirty?: boolean;
  readonly force_rerun?: boolean;
  readonly machine_id?: string | null;
  readonly triggered_by_user_id?: string | null;
  readonly provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
  readonly trigger_source?: RunTriggerSource;
  readonly requested_by?: string;
  readonly idempotency_key?: string | null;
}

export interface EnqueueRunResult {
  readonly run: LabRunRecord;
  readonly reused: boolean;
  readonly dedup_status: RunDedupStatus;
}

const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;

export function computeValidationKey(input: {
  readonly commitSha: string | null | undefined;
  readonly targetDirty?: boolean;
  readonly scenarioId: string;
  readonly packageSha256: string;
  readonly requestedProfile: string;
  readonly environmentId?: string | null;
  readonly requestedLane?: ExecutionLane | null;
  readonly solverSpecHash?: string | null;
}): string | null {
  if (input.targetDirty) return null;
  const normalizedCommit = typeof input.commitSha === "string" ? input.commitSha.trim().toLowerCase() : "";
  if (!COMMIT_SHA_RE.test(normalizedCommit)) return null;
  const envId = typeof input.environmentId === "string" && input.environmentId.trim() ? input.environmentId.trim() : null;
  const lane = input.requestedLane && input.requestedLane !== "auto" ? input.requestedLane : null;
  const specHash =
    typeof input.solverSpecHash === "string" &&
    input.solverSpecHash.trim().length > 0 &&
    input.solverSpecHash !== "default"
      ? input.solverSpecHash.trim()
      : null;
  return sha256Json({
    v: 1,
    commit_sha: normalizedCommit,
    scenario_id: input.scenarioId.trim(),
    package_sha256: input.packageSha256.trim().toLowerCase(),
    profile: input.requestedProfile.trim(),
    ...(envId ? { environment_id: envId } : {}),
    ...(lane ? { requested_lane: lane } : {}),
    ...(specHash ? { solver_spec_hash: specHash } : {}),
  });
}

function resolveScenarioTaxonomy(
  input: Pick<
    ScenarioDraftInput,
    | "test_level"
    | "purposes"
    | "product_area"
    | "evidence_tier"
    | "execution_adapter"
    | "requested_lane"
    | "repo_suite_key"
    | "watch_paths"
    | "catalog_managed"
  >,
  manifest: ScenarioManifestV1,
): {
  test_level: TestLevel;
  purposes: string[];
  product_area: ProductArea;
  evidence_tier: EvidenceTier;
  execution_adapter: ExecutionAdapter;
  requested_lane: ExecutionLane | null;
  repo_suite_key: string | null;
  watch_paths: string[];
  catalog_managed: boolean;
} {
  const execution_adapter: ExecutionAdapter = isExecutionAdapter(input.execution_adapter)
    ? input.execution_adapter
    : manifest.mode === "ui"
      ? "playwright_ui"
      : manifest.target === "fullmag-repo-unit"
        ? "repo_command"
        : manifest.target === "github-actions"
          ? "external_ci"
          : "fullmag_solver";

  const test_level: TestLevel = isTestLevel(input.test_level)
    ? input.test_level
    : execution_adapter === "playwright_ui"
      ? "ui_e2e"
      : execution_adapter === "repo_command" || execution_adapter === "external_ci"
        ? "unit"
        : "physics_validation";

  const product_area: ProductArea = isProductArea(input.product_area)
    ? input.product_area
    : manifest.target.startsWith("fullmag-control-room") || manifest.mode === "ui"
      ? "control_room"
      : manifest.target.startsWith("fullmag-solver")
        ? "fdm"
        : manifest.target === "fullmag-repo-unit"
          ? "storage_build"
          : "other";

  const evidence_tier: EvidenceTier = isEvidenceTier(input.evidence_tier)
    ? input.evidence_tier
    : execution_adapter === "repo_command" || execution_adapter === "external_ci"
      ? "source_unit"
      : manifest.target.startsWith("fullmag") &&
          manifest.mode === "ui" &&
          manifest.ui_scope === "interface_only"
        ? "runtime_api"
        : manifest.target.startsWith("fullmag")
          ? "runtime_solver"
          : "legacy_compat";

  const purposes = Array.isArray(input.purposes) && input.purposes.length > 0
    ? Array.from(new Set(input.purposes.map((p) => String(p).trim()).filter(Boolean)))
    : ["regression"];

  const requested_lane: ExecutionLane | null = isExecutionLane(input.requested_lane)
    ? input.requested_lane
    : null;

  const repo_suite_key =
    typeof input.repo_suite_key === "string" && input.repo_suite_key.trim().length > 0
      ? input.repo_suite_key.trim()
      : null;

  const watch_paths = Array.isArray(input.watch_paths)
    ? Array.from(new Set(input.watch_paths.map((p) => String(p).trim()).filter(Boolean)))
    : [];

  return {
    test_level,
    purposes,
    product_area,
    evidence_tier,
    execution_adapter,
    requested_lane,
    repo_suite_key,
    watch_paths,
    catalog_managed: input.catalog_managed === true,
  };
}

export interface CreateScenarioVersionResult {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly version_id: string;
  readonly reused: boolean;
}

export interface SecurityAuditContext {
  readonly actor_kind?: SecurityAuditActorKind;
  readonly actor_id?: string;
  readonly ip_address?: string | null;
}

const VALID_VERDICTS: ReadonlySet<Verdict> = new Set<Verdict>([
  "passed",
  "failed",
  "incomplete",
  "infra_error",
  "timed_out",
  "cancelled",
]);

const VALID_RBAC_ROLES: ReadonlySet<RbacRole> = new Set<RbacRole>([
  "viewer",
  "member",
  "scientific_reviewer",
  "admin",
]);

function isRbacRole(value: unknown): value is RbacRole {
  return typeof value === "string" && VALID_RBAC_ROLES.has(value as RbacRole);
}

const VALID_CATALOG_TIERS: ReadonlySet<CatalogTier> = new Set<CatalogTier>([
  "exploratory",
  "pr_gate",
  "release_gate",
]);

export function isCatalogTier(value: unknown): value is CatalogTier {
  return typeof value === "string" && VALID_CATALOG_TIERS.has(value as CatalogTier);
}

function parseLeaseTtlSeconds(raw: unknown): number {
  if (raw === undefined) {
    return 120;
  }
  if (typeof raw !== "number" || !Number.isFinite(raw) || raw < 15 || raw > 3600) {
    throw new ValidationError("lease_ttl_s musi być skończoną liczbą sekund z zakresu 15..3600.", [
      {
        field: "lease_ttl_s",
        code: "INVALID_LEASE_TTL",
        message: "lease_ttl_s musi być skończoną liczbą z zakresu 15..3600.",
      },
    ]);
  }
  return raw;
}

function sha256Json(value: unknown): string {
  return createHash("sha256").update(JSON.stringify(value), "utf8").digest("hex");
}

export function computePackageSha256(
  manifestYaml: string,
  extraFiles: Record<string, string> = {},
): string {
  const hash = createHash("sha256");
  hash.update("scenario.yaml\0");
  hash.update(manifestYaml, "utf8");
  for (const key of Object.keys(extraFiles).sort()) {
    hash.update("\0");
    hash.update(key, "utf8");
    hash.update("\0");
    hash.update(extraFiles[key] ?? "", "utf8");
  }
  return hash.digest("hex");
}

const MAX_ARTIFACT_BYTES = 96 * 1024 * 1024;
export const STREAM_TEXT_REPORT_MAX_BYTES = 64 * 1024 * 1024;
export const STREAM_BINARY_ARCHIVE_MAX_BYTES = 512 * 1024 * 1024;
const SHA256_RE = /^[a-f0-9]{64}$/;
const SAFE_CAMPAIGN_ID_RE = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,127}$/;

const STREAM_TEXT_REPORT_EXTENSIONS = new Set([
  ".json",
  ".jsonl",
  ".ndjson",
  ".txt",
  ".log",
  ".csv",
  ".tsv",
  ".yaml",
  ".yml",
  ".xml",
  ".md",
  ".html",
  ".py",
  ".ts",
  ".js",
  ".mx3",
]);

const STREAM_BINARY_ARCHIVE_EXTENSIONS = new Set([
  ".bin",
  ".zst",
  ".zip",
  ".gz",
  ".tgz",
  ".tar",
  ".xz",
  ".bz2",
  ".7z",
  ".ovf",
  ".npz",
  ".npy",
  ".png",
  ".jpg",
  ".jpeg",
  ".webp",
  ".gif",
  ".webm",
  ".mp4",
  ".sqlite",
  ".db",
  ".wasm",
  ".pdf",
]);

export function resolveStreamArtifactMaxBytes(relativePath: string, contentType?: string): number {
  const lowerPath = relativePath.trim().toLowerCase();
  const ext = path.posix.extname(lowerPath);
  if (STREAM_BINARY_ARCHIVE_EXTENSIONS.has(ext)) {
    return STREAM_BINARY_ARCHIVE_MAX_BYTES;
  }
  if (STREAM_TEXT_REPORT_EXTENSIONS.has(ext)) {
    return STREAM_TEXT_REPORT_MAX_BYTES;
  }
  const normalizedCt = (contentType ?? "").split(";")[0]!.trim().toLowerCase();
  if (
    normalizedCt.startsWith("text/") ||
    normalizedCt === "application/json" ||
    normalizedCt === "application/x-ndjson" ||
    normalizedCt === "application/yaml" ||
    normalizedCt === "application/xml"
  ) {
    return STREAM_TEXT_REPORT_MAX_BYTES;
  }
  return STREAM_BINARY_ARCHIVE_MAX_BYTES;
}

export interface RegisterStreamedAttemptArtifactInput {
  readonly attempt_id: string;
  readonly worker_id: string;
  readonly lease_token: string;
  readonly lease_generation: number;
  readonly relative_path: string;
  readonly role: "worker" | "observer";
  readonly content_type: string;
  readonly staging_file_path: string;
  readonly expected_sha256: string;
  readonly computed_sha256: string;
  readonly byte_length: number;
}

export interface RetentionGcAttemptCandidateRow {
  readonly attempt_id: string;
  readonly lab_run_id: string;
  readonly scenario_id: string;
  readonly catalog_tier: CatalogTier;
  readonly pinned: boolean;
  readonly has_open_github_issue: boolean;
  readonly has_artifacts_or_logs: boolean;
  readonly already_purged: boolean;
  readonly finished_at: string | null;
  readonly updated_at: string;
  readonly created_at: string;
}
function isInverseGridSweepParam(paramName: string, unit: string): boolean {
  return /^(?:n[xyz]?|n_?(?:cells|grid|pts|points)|cells|mesh_?n|grid_?size|resolution)$/i.test(paramName.trim()) &&
    /^(?:cells|elements|nodes|points|count|1)?$/i.test(unit.trim());
}

function isDiscretizationSweep(name: string, unit: string, value: number): boolean {
  if (isInverseGridSweepParam(name, unit)) return Number.isSafeInteger(value);
  if (/^(?:dt|fix_?dt|time_?step|Δt)$/i.test(name)) return /^(?:f|p|n|u|µ|μ|m)?s$/.test(unit);
  return /^(?:h|h_?max|d[xyz]|cell_?size|mesh_?size|spacing)$/i.test(name) &&
    /^(?:n|u|µ|μ|m)?m$/.test(unit);
}

type StudyMetricRow = AttemptNumericMetricRecord & {
  readonly requested_solver_spec_json: string | null;
  readonly resolved_solver_spec_json: string | null;
  readonly attempt_sweep_name: string | null;
  readonly attempt_sweep_value: string | null;
  readonly campaign_sweep_unit: string | null;
  readonly executed_source_snapshot_sha256: string | null;
  readonly confirmed_gpu_uuid: string | null;
  readonly confirmed_gpu_model: string | null;
  readonly allocated_node_id: string | null;
  readonly eligible: number;
};

type MetricRevision = {
  readonly version_number: number;
  readonly study_family: string | null;
  readonly assertions: ScenarioManifestV1["assertions"];
};

type CachedJsonArtifactLoadResult =
  | { readonly status: "missing" }
  | { readonly status: "invalid_json"; readonly record: AttemptArtifactRecord }
  | { readonly status: "ok"; readonly record: AttemptArtifactRecord; readonly value: unknown };

// A pre-upgrade worker could certify an energy ratio without ever measuring a reset.
const energyProofSql = `EXISTS (
  SELECT 1 FROM json_each(a.fidelity_checks_json) proof
   WHERE proof.type = 'object'
     AND json_extract(proof.value, '$.check_id') = '${ENERGY_RATIO_CERTIFICATE}'
     AND json_type(proof.value, '$.passed') = 'true'
)`;
const eligibleEnergyAttemptSql = `(
  a.solver_engine = 'mumax3' OR NOT EXISTS (
    SELECT 1 FROM scenario_versions v, json_each(v.manifest_json, '$.assertions') rule
     WHERE v.version_id = a.version_id
       AND json_extract(rule.value, '$.kind') IN ('numeric.close', 'parity.close')
       AND json_extract(rule.value, '$.actual.artifact') = 'observables.json'
       AND json_extract(rule.value, '$.actual.field') = 'energy_ratio_R'
  ) OR ${energyProofSql}
)`;
const certifiedRunSql = `SELECT lab_run_id FROM lab_runs
  WHERE validation_key = ? AND status = 'completed' AND verdict IN ('passed', 'failed')
    AND (SELECT ${eligibleEnergyAttemptSql} FROM run_attempts a
          WHERE a.lab_run_id = lab_runs.lab_run_id ORDER BY a.attempt_number DESC LIMIT 1)
  ORDER BY created_at DESC LIMIT 1`;

// Older workers copied the allocated UUID from a model banner. For a physical
// allocation require one matching process observation, even on a cache hit.
// NULL (before GPU reservations) and node: (exclusive legacy grants) have no UUID.
const oracleGpuEvidenceSql = `(
  a.allocated_gpu_uuid IS NULL OR a.allocated_gpu_uuid LIKE 'node:%'
  OR (
    a.allocated_gpu_uuid = a.confirmed_gpu_uuid COLLATE NOCASE
    AND (
      SELECT COUNT(*) = 1 AND MAX(
        json_type(proof.value, '$.passed') = 'true'
        AND json_extract(proof.value, '$.expected') = a.allocated_gpu_uuid COLLATE NOCASE
        AND json_extract(proof.value, '$.observed') = a.confirmed_gpu_uuid COLLATE NOCASE
      )
      FROM json_each(a.fidelity_checks_json) proof
      WHERE proof.type = 'object' AND json_extract(proof.value, '$.check_id') = 'mumax3_compute_gpu'
    )
  )
)`;

// The numeric index may contain the worst component of a vector. It is not
// a scalar observation and the selected component can change between runs.
const scalarMetricSql = `NOT EXISTS (
  SELECT 1 FROM attempt_evidence vector
   WHERE vector.attempt_id = m.attempt_id
     AND vector.kind IN ('numeric.close', 'parity.close')
     AND COALESCE(json_extract(vector.observed_json, '$.field'), vector.assertion_id) = m.metric_key
     AND json_type(vector.observed_json, '$.value') = 'array'
)`;

const provenPhysicsFailureSql = `(
  (e.kind IN ('numeric.close', 'parity.close') AND json_extract(e.deviation_json, '$.reason') = 'TOLERANCE_EXCEEDED')
  OR (e.kind = 'convergence.order' AND COALESCE(json_extract(e.deviation_json, '$.reason'), '') IN (
    'CONVERGENCE_ORDER_BELOW_MINIMUM',
    'CONVERGENCE_R2_BELOW_MINIMUM',
    'NON_MONOTONIC_CONVERGENCE_TAIL',
    'FINEST_ERROR_EXCEEDED',
    'GCI_FINE_EXCEEDED'
  ))
  OR (e.kind IN ('series.close', 'field3d.close', 'spectrum.peaks', 'hysteresis.metrics', 'stochastic.ensemble', 'perf.regression')
    AND COALESCE(json_extract(e.deviation_json, '$.reason'), '') NOT LIKE 'MISSING_%'
    AND COALESCE(json_extract(e.deviation_json, '$.reason'), '') NOT LIKE 'INVALID_%'
    AND COALESCE(json_extract(e.deviation_json, '$.reason'), '') NOT IN ('UNIT_MISMATCH', 'BASELINE_PENDING', 'SWEEP_PENDING', ''))
)`;

// Keep proven tolerance failures for error plots, never incomplete executions.
const eligibleMeasurementSql = `(a.status = 'completed' AND a.execution_status = 'completed'
 AND (a.solver_engine IS NOT 'mumax3' OR ${oracleGpuEvidenceSql})
 AND ${eligibleEnergyAttemptSql}
 AND a.fidelity_status IN ('verified', 'warning', 'not_applicable')
 AND a.commit_mismatch = 0 AND a.provenance_completeness IN ('verified', 'legacy')
 AND a.physics_verdict IN ('passed', 'failed')
 AND (a.verdict = 'passed' OR (a.verdict = 'failed' AND EXISTS (
   SELECT 1 FROM attempt_evidence e WHERE e.attempt_id = a.attempt_id
     AND e.passed = 0 AND ${provenPhysicsFailureSql}
 )
 -- A numerical failure takes precedence over missing evidence in the
 -- verdict. Only retain it if the certificate records no other cause.
 AND json_array_length(a.result_json, '$.verification_reasons') = 1
 AND json_extract(a.result_json, '$.verification_reasons[0]') = 'ASSERTION_FAILED'))
 AND NOT EXISTS (
   SELECT 1 FROM attempt_evidence e WHERE e.attempt_id = a.attempt_id AND e.passed = 0
     AND NOT ${provenPhysicsFailureSql}
 ))`;

// Use the attempt that produced the measurement. A retry can change the parent
// run's verdict, device, and solver metadata without changing this evidence.
const studyMetricSelect = `
  SELECT m.*, a.requested_solver_spec_json, a.resolved_solver_spec_json,
         a.sweep_param_name AS attempt_sweep_name, a.sweep_param_value AS attempt_sweep_value,
         c.sweep_param_unit AS campaign_sweep_unit, a.executed_source_snapshot_sha256,
         a.confirmed_gpu_uuid, a.confirmed_gpu_model, a.allocated_node_id,
         (${scalarMetricSql} AND ${eligibleMeasurementSql}) AS eligible
    FROM attempt_numeric_metrics m
    JOIN run_attempts a ON a.attempt_id = m.attempt_id AND a.lab_run_id = m.lab_run_id
                       AND a.version_id = m.version_id AND a.scenario_id = m.scenario_id
    LEFT JOIN comparison_campaigns c ON c.campaign_id = a.campaign_id
   WHERE m.scenario_id = ?`;

interface HistoryAttempt {
  lab_run_id: string;
  attempt_id: string;
  attempt_number: number;
  resolved_solver_spec_json: string | null;
  confirmed_gpu_uuid: string | null;
  confirmed_gpu_model: string | null;
  resolved_profile: string | null;
  started_at: string | null;
  finished_at: string | null;
  solver_duration_ms: number | null;
  assertions_total: number | null;
  assertions_failed: number | null;
  cases_total: number | null;
  cases_failed: number | null;
}

const historySortExpressions = new Map([
  ["created_at", "created_at"],
  ["commit", "COALESCE(executed_commit_sha, target_commit, requested_commit_sha, '')"],
  ["lane", "COALESCE(resolved_lane, requested_lane, environment_id)"],
  ["version", "(SELECT version_number FROM scenario_versions v WHERE v.version_id = lab_runs.version_id)"],
  ["source", "COALESCE(external_source, trigger_source)"],
  ["verdict", `CASE verdict WHEN 'failed' THEN 1 WHEN 'infra_error' THEN 2 WHEN 'timed_out' THEN 3
    WHEN 'incomplete' THEN 4 WHEN 'cancelled' THEN 5 WHEN 'passed' THEN 6 ELSE 7 END`],
  ["duration_ms", `COALESCE((SELECT COALESCE(a.solver_duration_ms,
      MAX(0, ROUND((julianday(a.finished_at) - julianday(a.started_at)) * 86400000)))
    FROM run_attempts a WHERE a.lab_run_id = lab_runs.lab_run_id
    ORDER BY a.attempt_number DESC LIMIT 1), -1)`],
]);

function reportedGpuModel(resolved: ResolvedSolverSpec | null, confirmed: unknown): string | null {
  if (resolved?.device === "cpu") return null;
  for (const name of [confirmed, resolved?.gpu_model, resolved?.gpu_name]) {
    if (typeof name === "string" && name.trim() && !/^(?:GPU-|MIG-)/i.test(name.trim())) return name.trim();
  }
  return null;
}

function metricIdentity(row: StudyMetricRow, revision: MetricRevision, mode: "trend" | "convergence") {
  const request = parseJsonObjectSafe<SolverExecutionSpec>(row.requested_solver_spec_json);
  const resolved = parseJsonObjectSafe<ResolvedSolverSpec>(row.resolved_solver_spec_json);
  const variant = request?.variant_id?.trim() || null;
  const name = row.sweep_param_name?.trim() || request?.sweep_param_name?.trim() || row.attempt_sweep_name?.trim() || null;
  const raw = request?.sweep_param_value?.trim() || row.attempt_sweep_value?.trim() || null;
  const value = row.sweep_param_numeric ?? request?.sweep_param_numeric ?? null;
  const unit = request?.sweep_param_unit?.trim() || row.campaign_sweep_unit?.trim() ||
    (name && isInverseGridSweepParam(name, "") ? "cells" : null);
  const swept = name !== null || raw !== null || value !== null || unit !== null;
  const script = request?.effective_script_sha256 || resolved?.script_sha256 || null;
  const generated = request?.effective_script_source === "auto_generated" || request?.engine === "mumax3";
  const dirtySnapshot = row.is_dirty ? row.executed_source_snapshot_sha256 : null;
  const comparable = Boolean(
    request && resolved && row.commit_sha?.trim() && row.unit.trim() &&
    (!row.is_dirty || (mode === "convergence" && dirtySnapshot && SHA256_RE.test(dirtySnapshot))) &&
    (!swept || (name && unit && Number.isFinite(value))) &&
    (!request.effective_script_source || script) &&
    (!request.effective_script_sha256 || !resolved.script_sha256 || request.effective_script_sha256 === resolved.script_sha256)
  );
  // Generated scripts differ across a refinement axis. The pinned revision,
  // variant and execution protocol must stay fixed while this one value changes.
  const key = sha256Json({
    version: row.version_id, variant, metric: row.metric_key, metricUnit: row.unit,
    requested: request ? canonicalSolverSpecHash({
      ...request, sweep_param_name: null, sweep_param_value: null, sweep_param_numeric: null, sweep_param_unit: null,
      effective_script_sha256: null, script_path: script ? null : request.script_path,
    }) : null,
    resolved: resolved ? canonicalSolverSpecHash(resolved) : null,
    precisionPolicy: resolved?.fdm_precision_policy ?? null,
    oracleVersion: resolved?.oracle_version ?? null,
    source: request?.effective_script_source ?? null,
    script: mode === "convergence" && generated ? null : script ?? request?.script_path ?? null,
    name, unit, value: mode === "trend" ? value ?? raw : null,
    checkout: mode === "convergence" ? [row.commit_sha, dirtySnapshot] : null,
    isolated: comparable ? null : row.attempt_id,
  });
  const lane = row.solver_engine === "mumax3" ? "MuMax3" :
    [row.discretization?.toUpperCase(), row.device.toUpperCase(), row.precision === "single" ? "FP32" : "FP64"]
      .filter(Boolean).join(" ");
  const label = [
    resolved ? lane : "Niepotwierdzony solver", variant, resolved?.integrator ?? request?.integrator,
    resolved?.fem_demag ?? request?.fem_demag, "v" + revision.version_number,
    mode === "trend" && name ? `${name} = ${value ?? raw ?? "?"}${unit ? " " + unit : ""}` : null,
    mode === "convergence" ? row.commit_sha?.slice(0, 8) : null,
    !comparable ? "osobna próba" : null,
  ].filter(Boolean).join(" · ");
  return {
    identity: {
      series_key: key, label, version_id: row.version_id, version_number: revision.version_number,
      variant_id: variant, solver_engine: row.solver_engine, discretization: row.discretization,
      device: row.device, precision: row.precision, unit: row.unit,
      sweep_param_name: name, sweep_param_unit: unit,
    },
    comparable, effective_script_sha256: script, sweep_param_numeric: value, sweep_param_value: raw,
  };
}

function isPhysicsAssertionKind(kind: AssertionKind): boolean {
  return (
    kind === "numeric.close" ||
    kind === "parity.close" ||
    kind === "series.close" ||
    kind === "field3d.close" ||
    kind === "convergence.order" ||
    kind === "spectrum.peaks" ||
    kind === "hysteresis.metrics" ||
    kind === "stochastic.ensemble" ||
    kind === "perf.regression"
  );
}

function isDeferredPendingEvidence(e: {
  readonly passed: boolean;
  readonly deviation: unknown;
}): boolean {
  if (e.passed) return false;
  const reason = (e.deviation as Record<string, unknown> | null)?.reason;
  return reason === "BASELINE_PENDING" || reason === "SWEEP_PENDING";
}

function isSweepIncompleteEvidence(e: {
  readonly passed: boolean;
  readonly deviation: unknown;
}): boolean {
  if (e.passed) return false;
  const reason = (e.deviation as Record<string, unknown> | null)?.reason;
  return reason === "SWEEP_POINT_INCOMPLETE";
}

function isValidInlineExpectedNumericValue(
  value: unknown,
): value is number | readonly number[] {
  if (typeof value === "number") return Number.isFinite(value);
  return (
    Array.isArray(value) &&
    value.length > 0 &&
    value.every((entry) => typeof entry === "number" && Number.isFinite(entry))
  );
}

function extractEmbeddedConvergencePoints(
  payload: Record<string, unknown>,
  metric: string,
): ConvergencePoint[] | null {
  const candidates = [payload[metric], payload.points, payload.convergence_points];
  for (const cand of candidates) {
    if (!Array.isArray(cand) || cand.length < 2) continue;
    const pts: ConvergencePoint[] = [];
    for (const item of cand) {
      if (!item || typeof item !== "object" || Array.isArray(item)) continue;
      const obj = item as Record<string, unknown>;
      const rawH = obj.h ?? obj.step ?? obj.dx ?? obj.param_value;
      const rawErr = obj.error;
      if (
        typeof rawH === "number" &&
        Number.isFinite(rawH) &&
        rawH > 0 &&
        typeof rawErr === "number" &&
        Number.isFinite(rawErr) &&
        rawErr >= 0
      ) {
        pts.push({ h: rawH, error: rawErr });
      }
    }
    if (pts.length >= 2) {
      return pts;
    }
  }
  return null;
}

function metricError(row: StudyMetricRow, revision: MetricRevision) {
  const criteria = revision.assertions.filter((a): a is NumericCloseAssertion | ParityCloseAssertion =>
    (a.kind === "numeric.close" || a.kind === "parity.close") &&
    a.actual.field === row.metric_key && a.unit === row.unit);
  const criterion = criteria.length === 1 ? criteria[0] : null;
  if (criterion && row.expected_value !== null && row.abs_error !== null &&
      Number.isFinite(row.expected_value) && Number.isFinite(row.abs_error) && row.abs_error >= 0) {
    const resolved = resolveNumericTolerances({
      atol: criterion.atol,
      rtol: criterion.rtol,
      toleranceProfile: criterion.tolerance_profile ?? null,
      unit: criterion.unit,
    });
    const recoveredCertifiedThreshold =
      !resolved.valid &&
      resolved.reason === "MISSING_ENERGY_SCALE" &&
      typeof row.tolerance_budget_pct === "number" &&
      Number.isFinite(row.tolerance_budget_pct) &&
      row.tolerance_budget_pct > 0 &&
      row.abs_error > 0
        ? (row.abs_error * 100) / row.tolerance_budget_pct
        : null;
    const threshold = resolved.valid
      ? criterion.norm === "abs"
        ? resolved.atol
        : criterion.norm === "rel"
          ? resolved.rtol * Math.abs(row.expected_value)
          : resolved.atol + resolved.rtol * Math.abs(row.expected_value)
      : recoveredCertifiedThreshold;
    return { error: row.abs_error, threshold: threshold !== null && Number.isFinite(threshold) ? threshold : null };
  }
  const convRules = revision.assertions.filter(
    (a): a is ConvergenceOrderAssertion =>
      a.kind === "convergence.order" && a.metric === row.metric_key,
  );
  if (convRules.length > 0) {
    const convRule = convRules[0]!;
    const errVal =
      row.expected_value !== null &&
      row.abs_error !== null &&
      Number.isFinite(row.abs_error) &&
      row.abs_error >= 0
        ? row.abs_error
        : Number.isFinite(row.actual_value) && row.actual_value >= 0
          ? row.actual_value
          : null;
    if (errVal !== null) {
      const threshold =
        typeof convRule.max_finest_error === "number" && Number.isFinite(convRule.max_finest_error)
          ? convRule.max_finest_error
          : null;
      return { error: errVal, threshold };
    }
  }
  // Canonical dimensionless analytical exchange error observables remain valid without study_family hardcoding.
  if (row.unit === "1" &&
      ["energy_relative", "field_relative_l2", "amplitude_relative"].includes(row.metric_key) &&
      Number.isFinite(row.actual_value) && row.actual_value >= 0) {
    return { error: row.actual_value, threshold: null };
  }
  return null;
}

function sharedNumber(values: readonly (number | null)[]): number | null {
  return values.length && values.every((v) => v === values[0]) ? values[0]! : null;
}

// Cache, calibration and live campaign comparisons must apply the same proof to
// the exact attempt that owns the observations, including after a run is retried.
const eligibleOracleAttemptSql = `
  a.solver_engine = 'mumax3' AND a.status = 'completed'
  AND (a.execution_status = 'completed' OR (a.execution_status IS NULL AND a.verdict = 'passed'))
  AND (a.fidelity_status IS NULL OR a.fidelity_status NOT IN ('diverged', 'blocked_by_fidelity'))
  AND ${oracleGpuEvidenceSql}
  AND NOT EXISTS (
    SELECT 1 FROM attempt_evidence failed
    WHERE failed.attempt_id = a.attempt_id AND failed.kind = 'solver.completed' AND failed.passed = 0
  )
  AND NOT EXISTS (
    SELECT 1 FROM scenario_versions v, json_each(v.manifest_json, '$.assertions') required
    WHERE v.version_id = a.version_id AND json_extract(required.value, '$.kind') = 'solver.completed'
      AND NOT EXISTS (
        SELECT 1 FROM attempt_evidence proof
        WHERE proof.attempt_id = a.attempt_id AND proof.kind = 'solver.completed' AND proof.passed = 1
          AND proof.assertion_id = json_extract(required.value, '$.assertion_id')
      )
  )`;

function parseOraclePayload(json: string): Record<string, unknown> | null {
  const payload = parseJsonObjectSafe<Record<string, unknown>>(json);
  const wrapped = payload?.observables;
  return wrapped && typeof wrapped === "object" && !Array.isArray(wrapped)
    ? { ...wrapped, ...payload } : payload;
}

function scalarOracleObservations(payload: Record<string, unknown>): Record<string, number> {
  const keys = new Set(Object.keys(payload));
  for (const nested of [payload.fields, payload.values]) {
    if (nested && typeof nested === "object" && !Array.isArray(nested)) {
      for (const key of Object.keys(nested)) keys.add(key);
    }
  }
  const observations: Record<string, number> = {};
  for (const key of keys) {
    const field = extractNumericPayloadField(payload, key);
    if (typeof field?.value === "number" && Number.isFinite(field.value)) observations[key] = field.value;
  }
  return observations;
}

export const CANONICAL_MUMAX3_EPILOGUE_VERSION = "fmv-epilogue-v2";

function normalizeOracleEpilogueVersion(raw: string | null | undefined): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (trimmed === "ovf_epilogue_v2") return CANONICAL_MUMAX3_EPILOGUE_VERSION;
  return trimmed;
}

export interface LookupOracleCacheParams {
  readonly scriptSha256: string;
  readonly oracleVersion?: string | null;
  readonly gpuArch?: string | null;
  readonly epilogueVersion?: string | null;
  readonly requiredFields?: readonly string[];
  readonly excludeRunId?: string | null;
}

export interface CompleteWorkerAttemptOutcome {
  readonly run: LabRunRecord;
  readonly attempt: RunAttemptRecord | null;
  readonly result: CertifiedAttemptResult | null;
}

interface OracleCacheRow {
  oracle_cache_key: string;
  lab_run_id: string;
  attempt_id: string;
  oracle_version: string;
  gpu_arch: string;
  epilogue_version: string | null;
  observables_json: string;
  series_json: string | null;
  observables_path: string | null;
  observables_sha256: string | null;
  series_path: string | null;
  series_sha256: string | null;
  ovf_path: string | null;
  ovf_sha256: string | null;
  created_at: string;
  status: string;
  verdict: string | null;
}

function parseJsonObjectSafe<T>(raw: unknown): T | null {
  if (typeof raw !== "string" || !raw.trim()) return null;
  try {
    const parsed = JSON.parse(raw) as unknown;
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as T)
      : null;
  } catch {
    return null;
  }
}

function sanitizeRelativePath(raw: string, fieldName = "relative_path"): string {
  const trimmed = typeof raw === "string" ? raw.trim().replace(/\\/g, "/") : "";
  if (!trimmed || !isSafeRelativePath(trimmed)) {
    throw new ValidationError(`Nieprawidłowa ścieżka względna '${raw}'.`, [
      {
        field: fieldName,
        code: trimmed.includes("..") ? "PATH_TRAVERSAL" : "INVALID_RELATIVE_PATH",
        message: "Ścieżka musi być bezpieczną ścieżką względną wewnątrz katalogu docelowego.",
      },
    ]);
  }
  const normalized = path.posix.normalize(trimmed);
  if (
    !normalized ||
    !isSafeRelativePath(normalized) ||
    normalized === "." ||
    normalized === ".." ||
    normalized.startsWith("../") ||
    normalized.startsWith("/")
  ) {
    throw new ValidationError(`Ścieżka '${raw}' wychodzi poza katalog docelowy.`, [
      { field: fieldName, code: "PATH_TRAVERSAL", message: "Niedozwolony segment '..' w ścieżce." },
    ]);
  }
  return normalized;
}

function buildExtraPackageFiles(
  entrypoint: string,
  entrypointSource?: string | null,
  fixtures?: Record<string, string> | null,
  packageFiles?: Record<string, string> | null,
): Record<string, string> {
  const extraFiles = Object.create(null) as Record<string, string>;
  if (packageFiles && typeof packageFiles === "object" && !Array.isArray(packageFiles)) {
    for (const [rawKey, rawVal] of Object.entries(packageFiles)) {
      if (typeof rawVal !== "string") continue;
      const clean = sanitizeRelativePath(rawKey, "package_files");
      if (clean === "scenario.yaml") continue;
      extraFiles[clean] = rawVal;
    }
  }
  if (typeof entrypointSource === "string" && entrypointSource.trim().length > 0) {
    extraFiles[entrypoint] = entrypointSource;
  }
  if (fixtures && typeof fixtures === "object" && !Array.isArray(fixtures)) {
    for (const [rawKey, rawVal] of Object.entries(fixtures)) {
      if (typeof rawVal !== "string") continue;
      const clean = sanitizeRelativePath(rawKey, "fixtures");
      const targetKey = clean.startsWith("fixtures/") ? clean : `fixtures/${clean}`;
      extraFiles[targetKey] = rawVal;
    }
  }
  return extraFiles;
}

function sha256Buffer(buf: Buffer): string {
  return createHash("sha256").update(buf).digest("hex");
}

function validatePublishedCandidateFiles(
  manifest: ScenarioManifestV1,
  extraFiles: Record<string, string>,
): void {
  const entryContent = extraFiles[manifest.entrypoint];
  if (typeof entryContent !== "string" || entryContent.trim().length === 0) {
    throw new ValidationError(
      `Publikacja kandydata wymaga zawartości pliku wykonawczego '${manifest.entrypoint}'.`,
      [
        {
          field: "entrypoint_source",
          code: "MISSING_ENTRYPOINT_SOURCE",
          message: `Brak źródła pliku '${manifest.entrypoint}' podczas publikacji.`,
        },
      ],
    );
  }
  for (const [idx, inp] of manifest.inputs.entries()) {
    const isFixture = inp.source === "fixture" || inp.path.startsWith("fixtures/");
    if (!isFixture) continue;
    const normPath = inp.path.replace(/\\/g, "/");
    const fileKey = normPath.startsWith("fixtures/") ? normPath : `fixtures/${normPath}`;
    const content = extraFiles[fileKey];
    if (content === undefined) {
      throw new ValidationError(
        `Brak zadeklarowanego pliku wejściowego '${fileKey}' w publikowanym pakiecie.`,
        [
          {
            field: `inputs[${idx}].path`,
            code: "MISSING_FIXTURE_FILE",
            message: `Plik '${fileKey}' nie został dołączony do pakietu.`,
          },
        ],
      );
    }
    const actualSha = sha256Buffer(Buffer.from(content, "utf8"));
    if (actualSha !== inp.sha256.toLowerCase()) {
      throw new ValidationError(
        `Niezgodność skrótu SHA-256 pliku '${fileKey}' (oczekiwano ${inp.sha256}, obliczono ${actualSha}).`,
        [
          {
            field: `inputs[${idx}].sha256`,
            code: "FIXTURE_SHA256_MISMATCH",
            message: `Skrót SHA-256 pliku '${fileKey}' nie odpowiada manifestowi.`,
          },
        ],
      );
    }
  }
}

function isRealGpuUuid(uuid: string | null | undefined): uuid is string {
  if (typeof uuid !== "string") return false;
  const trimmed = uuid.trim();
  return /^(?:GPU-|MIG-)[^\s,]+$/i.test(trimmed);
}

function normalizeGpuDevices(raw: unknown): GpuDeviceDescriptor[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: GpuDeviceDescriptor[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const obj = item as Record<string, unknown>;
    const uuid = typeof obj.uuid === "string" ? obj.uuid.trim() : "";
    if (!isRealGpuUuid(uuid) || seen.has(uuid.toLowerCase())) continue;
    seen.add(uuid.toLowerCase());
    const model =
      typeof obj.model === "string" && obj.model.trim().length > 0
        ? obj.model.trim()
        : typeof obj.name === "string" && obj.name.trim().length > 0
          ? obj.name.trim()
          : "NVIDIA GPU";
    const indexVal =
      typeof obj.index === "number" && Number.isInteger(obj.index) && obj.index >= 0
        ? obj.index
        : null;
    const vramVal =
      typeof obj.vram_total_mb === "number" && Number.isFinite(obj.vram_total_mb) && obj.vram_total_mb > 0
        ? Math.round(obj.vram_total_mb)
        : null;
    out.push({
      uuid,
      model,
      index: indexVal,
      vram_total_mb: vramVal,
    });
  }
  return out;
}

function parseGpuDevicesJson(raw: unknown): GpuDeviceDescriptor[] | null {
  if (raw === null || raw === undefined) return null;
  if (typeof raw !== "string" || !raw.trim()) return null;
  try {
    return normalizeGpuDevices(JSON.parse(raw));
  } catch {
    return null;
  }
}

function formatGpuDevicesLabel(
  devices: readonly GpuDeviceDescriptor[],
  fallback?: string | null,
): string | null {
  if (devices.length === 0) {
    return fallback?.trim() || null;
  }
  const counts = new Map<string, number>();
  for (const d of devices) {
    counts.set(d.model, (counts.get(d.model) ?? 0) + 1);
  }
  return Array.from(counts.entries())
    .map(([model, count]) => (count > 1 ? `${count}× ${model}` : model))
    .join(", ");
}

function nowIso(): string {
  return new Date().toISOString();
}

function addSecondsIso(seconds: number): string {
  return new Date(Date.now() + seconds * 1000).toISOString();
}

export interface StoredLiveFrame {
  readonly meta: LiveFrameRecord;
  readonly buffer: Buffer;
}

export interface HeldReconcilingReservationRow {
  readonly reservation_id: string;
  readonly attempt_id: string;
  readonly lab_run_id: string;
  readonly environment_id: string;
  readonly resource_kind: ResourceReservationRecord["resource_kind"];
  readonly node_id: string | null;
  readonly allocated_node_id: string | null;
  readonly gpu_uuid: string | null;
  readonly gpu_model: string | null;
  readonly holder_worker_id: string;
  readonly target_execution_id: string | null;
  readonly requested_commit_sha: string | null;
}

export interface GpuQuarantineRecord {
  readonly gpu_uuid: string;
  readonly node_id: string | null;
  readonly consecutive_failures: number;
  readonly last_error: string;
  readonly quarantined_at: string;
  readonly last_attempt_id: string | null;
}

export interface ConfirmProvisionerReconcileCleanInput {
  readonly node_id?: string | null;
  readonly gpu_uuid?: string | null;
  readonly zero_active_compute_pids: boolean;
  readonly active_compute_pids?: readonly number[];
  readonly hardware_error?: string | null;
  readonly target_execution_id?: string | null;
  readonly note?: string | null;
}

export interface ConfirmProvisionerReconcileCleanResult {
  readonly attempt_id: string;
  readonly lab_run_id: string;
  readonly released: boolean;
  readonly already_reconciled: boolean;
  readonly gpu_uuid: string | null;
  readonly node_id: string | null;
  readonly consecutive_hardware_failures: number;
  readonly gpu_quarantined: boolean;
  readonly newly_quarantined: boolean;
  readonly quarantine_record: GpuQuarantineRecord | null;
  readonly run: LabRunRecord;
}

const GPU_HARDWARE_FAULT_RE =
  /\b(?:Xid\b[^\r\n]*|CUDA_ERROR_ECC[A-Z0-9_]*[^\r\n]*|uncorrectable\s+ECC[^\r\n]*|ECC\s+error[^\r\n]*|GPU\s+has\s+fallen\s+off\s+the\s+bus[^\r\n]*|GPU\s+is\s+lost[^\r\n]*|driver\s+hang[^\r\n]*)/i;

const MAX_CACHED_LIVE_FRAMES = 32;
const MAX_LIVE_FRAME_BYTES = 2 * 1024 * 1024;
const VALID_STAGE_STATUSES: ReadonlySet<AttemptStageStatus> = new Set([
  "pending",
  "running",
  "completed",
  "failed",
  "skipped",
  "cancelled",
]);
const VALID_LOG_STREAMS: ReadonlySet<AttemptLogStream> = new Set([
  "build",
  "system",
  "step",
  "stdout",
  "stderr",
  "verify",
]);
const VALID_PROVISION_JOB_LANES: ReadonlySet<ProvisionJobLane> = new Set([
  "build_up",
  "cleanup",
  "reconcile",
  "fast_rpc",
]);
const VALID_PROVISION_SLOT_STATES: ReadonlySet<ProvisionSlotState> = new Set([
  "empty",
  "preparing",
  "warm_idle",
  "promoting_frontend",
  "leased",
  "resetting",
  "evicting",
  "quarantined_blocked",
]);

function defaultProvisionJobPriority(lane: ProvisionJobLane): number {
  switch (lane) {
    case "fast_rpc":
      return 200;
    case "cleanup":
    case "reconcile":
      return 100;
    case "build_up":
      return 50;
  }
}

function defaultProvisionLeaseTtlSeconds(lane: ProvisionJobLane): number {
  switch (lane) {
    case "fast_rpc":
      return 15;
    case "cleanup":
    case "reconcile":
      return 60;
    case "build_up":
      return 120;
  }
}

function parsePlainJsonObject(raw: unknown): Record<string, unknown> {
  if (typeof raw !== "string" || raw.trim().length === 0) return {};
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
    return {};
  } catch {
    return {};
  }
}

function parsePlainJsonObjectOrNull(raw: unknown): Record<string, unknown> | null {
  if (raw === null || raw === undefined) return null;
  if (typeof raw !== "string" || raw.trim().length === 0) return null;
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
    return null;
  } catch {
    return null;
  }
}

// The original JSON values are arrays (paths) or objects (RPC results). A
// versioned JSON string is unambiguous and leaves old rows readable in place.
const GIT_JSON_PREFIX = '"fmv-git-gzip-v1:';
const MAX_GIT_JSON_BYTES = 4 * 1024 * 1024;

function encodeGitJson(json: string): string {
  const size = Buffer.byteLength(json);
  if (size < 4096 || size > MAX_GIT_JSON_BYTES) return json;
  const compressed = gzipSync(json, { level: 1 }).toString("base64");
  const encoded = GIT_JSON_PREFIX + compressed + '"';
  return encoded.length < size ? encoded : json;
}

function decodeGitJson(raw: string): string {
  if (!raw.startsWith('"')) return raw;
  if (!raw.startsWith(GIT_JSON_PREFIX) || !raw.endsWith('"') || raw.length > MAX_GIT_JSON_BYTES) {
    throw new Error("Invalid Git comparison encoding");
  }
  const bytes = Buffer.from(raw.slice(GIT_JSON_PREFIX.length, -1), "base64");
  return gunzipSync(bytes, { maxOutputLength: MAX_GIT_JSON_BYTES }).toString("utf8");
}

function isGitDiffJob(lane: unknown, payload: Record<string, unknown>): boolean {
  return lane === "fast_rpc" && payload.rpc_kind === "git_diff_files";
}

function encodeProvisionResult(
  job: Pick<ProvisionJobRecord, "lane" | "payload">,
  result: Record<string, unknown>,
): string {
  const json = JSON.stringify(result);
  return isGitDiffJob(job.lane, job.payload) ? encodeGitJson(json) : json;
}

function mapProvisionJobRow(row: Record<string, unknown>): ProvisionJobRecord {
  const payload = parsePlainJsonObject(row.payload_json);
  const result = isGitDiffJob(row.lane, payload) && typeof row.result_json === "string"
    ? decodeGitJson(row.result_json)
    : row.result_json;
  return {
    job_id: String(row.job_id),
    attempt_id: row.attempt_id === null || row.attempt_id === undefined ? null : String(row.attempt_id),
    node_id: String(row.node_id),
    lane: String(row.lane) as ProvisionJobLane,
    priority: Number(row.priority),
    status: String(row.status) as ProvisionJobStatus,
    slot_id: row.slot_id === null || row.slot_id === undefined ? null : String(row.slot_id),
    requested_commit_sha:
      row.requested_commit_sha === null || row.requested_commit_sha === undefined
        ? null
        : String(row.requested_commit_sha),
    payload,
    result: parsePlainJsonObjectOrNull(result),
    error_code: row.error_code === null || row.error_code === undefined ? null : String(row.error_code),
    error_detail: row.error_detail === null || row.error_detail === undefined ? null : String(row.error_detail),
    claimed_by: row.claimed_by === null || row.claimed_by === undefined ? null : String(row.claimed_by),
    lease_expires_at:
      row.lease_expires_at === null || row.lease_expires_at === undefined ? null : String(row.lease_expires_at),
    attempt_count: Number(row.attempt_count ?? 0),
    created_at: String(row.created_at),
    updated_at: String(row.updated_at),
    finished_at: row.finished_at === null || row.finished_at === undefined ? null : String(row.finished_at),
  };
}

// A checkout may finish after the worker stopped polling. Trust only the exact
// slot, network and workspace recorded by its provisioner, never an arbitrary
// target from a different owner. The provisioner rechecks live references.
function lateCheckoutCleanupPayload(row: Record<string, unknown>): Record<string, unknown> | null {
  const slot = mapProvisionSlotRow(row);
  const id = slot.leased_attempt_id;
  const sha = slot.current_commit_sha;
  const project = slot.compose_project;
  const attemptMode = typeof row.attempt_mode === "string" ? row.attempt_mode : "";
  const isUi = attemptMode === "ui";
  const isSolver = attemptMode === "solver_headless";
  if (!isUi && !isSolver) return null;
  const req = parsePlainJsonObject(row.payload_json);
  const res = parsePlainJsonObjectOrNull(row.result_json);
  if (!id || !/^att_[a-zA-Z0-9_-]{1,44}$/.test(id) || !sha || !/^[a-f0-9]{40}$/.test(sha)) return null;
  if (!/^valid-slot-[1-6]$/.test(slot.slot_id) ||
      !new RegExp(`^fullmag-worktree-${slot.slot_id}-[a-f0-9]{16}$`).test(project)) return null;
  const expectedNeedsFrontend = isUi;
  const reqNeedsFrontend = req.needs_frontend !== false;
  if ((req.mode !== "reuse_or_build" && req.mode !== "rebuild") ||
      reqNeedsFrontend !== expectedNeedsFrontend ||
      req.recorder_session_id != null || req.target_commit !== sha ||
      !row.claimed_by_worker_id || req.worker_id !== row.claimed_by_worker_id) return null;
  if (!res || res.slot_id !== slot.slot_id || res.compose_project !== project || res.commit_sha !== sha ||
      res.backend_container !== `${project}-backend-1` || res.ephemeral_dir !== `/tmp/testlab-ephemeral-${id}` ||
      (res.attached_network !== `${project}_fullmag` && res.attached_network !== `${project}_default`) ||
      typeof res.attached_container !== "string" || !/^[a-zA-Z0-9][a-zA-Z0-9_.-]+$/.test(res.attached_container)) {
    return null;
  }
  return {
    mode: "cleanup",
    reason: isUi ? "LATE_UI_CHECKOUT" : "LATE_SOLVER_CHECKOUT",
    worker_id: req.worker_id,
    checkout_id: slot.slot_id,
    needs_frontend: expectedNeedsFrontend,
    backend_container: res.backend_container,
    ephemeral_dir: res.ephemeral_dir,
    attached_network: res.attached_network,
    attached_container: res.attached_container,
  };
}

function mapProvisionSlotRow(row: Record<string, unknown>): ProvisionSlotRecord {
  return {
    node_id: String(row.node_id),
    slot_id: String(row.slot_id),
    compose_project: String(row.compose_project),
    state: String(row.state) as ProvisionSlotState,
    current_commit_sha:
      row.current_commit_sha === null || row.current_commit_sha === undefined
        ? null
        : String(row.current_commit_sha),
    frontend_ready: Number(row.frontend_ready) === 1,
    leased_attempt_id:
      row.leased_attempt_id === null || row.leased_attempt_id === undefined
        ? null
        : String(row.leased_attempt_id),
    leased_recorder_session_id:
      row.leased_recorder_session_id === null || row.leased_recorder_session_id === undefined
        ? null
        : String(row.leased_recorder_session_id),
    free_disk_bytes:
      row.free_disk_bytes === null || row.free_disk_bytes === undefined ? null : Number(row.free_disk_bytes),
    block_reason: row.block_reason === null || row.block_reason === undefined ? null : String(row.block_reason),
    updated_at: String(row.updated_at),
  };
}

export class TestLabStore {
  readonly dbPath: string;
  readonly artifactsDir: string;
  private readonly db: DatabaseSync;
  private readonly activityTouchBuffer: ActivityTouchBuffer;
  private readonly streamBus = new EventEmitter();
  private readonly liveFrames = new Map<string, StoredLiveFrame>();
  private readonly legacyPackagePaths = new Map<string, string[] | null>();
  private readonly gpuHardwareFailureStreaks = new Map<
    string,
    {
      gpu_uuid: string;
      node_id: string | null;
      count: number;
      last_error: string;
      last_attempt_id: string | null;
      counted_attempts: Set<string>;
    }
  >();
  private readonly quarantinedGpus = new Map<string, GpuQuarantineRecord>();
  private readonly evaluatedGpuHardwareFaultAttempts = new Set<string>();
  private readonly gpuStreakResetRowIdByKey = new Map<string, number>();
  private readonly gpuStreakResetAtByKey = new Map<string, string>();
  private static readonly MAX_ATTEMPT_LOG_LINES = 2000;
  private static readonly KEEP_HEAD_LOG_LINES = 50;
  private static readonly KEEP_TAIL_LOG_LINES = 1950;
  private static readonly MAX_ATTEMPT_LOG_LINE_CHARS = 4096;

  private liveFrameSeq = 0;
  private transactionDepth = 0;
  private deferredStreamMessages: PortalStreamMessage[] = [];
  // Defer automatic remote-sync commit_diffs pruning for one throttle window after startup so
  // initial boot/healthcheck verification never contends with bulk SQLite deletes on slow disks.
  private lastCommitDiffPruneAtMs = Date.now();

  constructor(options: TestLabStoreOptions) {
    this.dbPath = options.dbPath;
    this.artifactsDir = options.artifactsDir;
    this.streamBus.setMaxListeners(128);

    if (options.dbPath !== ":memory:") {
      mkdirSync(path.dirname(options.dbPath), { recursive: true });
    }
    mkdirSync(path.join(options.artifactsDir, "packages"), { recursive: true });
    mkdirSync(path.join(options.artifactsDir, "attempts"), { recursive: true });
    mkdirSync(path.join(options.artifactsDir, "references"), { recursive: true });
    mkdirSync(path.join(options.artifactsDir, "oracle-cache"), { recursive: true });
    mkdirSync(path.join(options.artifactsDir, "recorder-sessions"), { recursive: true });

    this.db = new DatabaseSync(options.dbPath);
    applyMigrations(this.db);
    seedDefaultEnvironments(this.db);
    this.hydrateGpuQuarantineStateFromAuditLog();
    this.activityTouchBuffer = new ActivityTouchBuffer(this.db, {
      runInTransaction: (fn) => this.runInTransaction(fn),
    });
  }

  subscribe(listener: (message: PortalStreamMessage) => void): () => void {
    this.streamBus.on("message", listener);
    return () => {
      this.streamBus.off("message", listener);
    };
  }

  private emitStream(
    type: PortalStreamMessage["type"],
    payload: unknown,
    scope?: { lab_run_id?: string; attempt_id?: string },
  ): void {
    const message: PortalStreamMessage = {
      type,
      ...(scope?.lab_run_id ? { lab_run_id: scope.lab_run_id } : {}),
      ...(scope?.attempt_id ? { attempt_id: scope.attempt_id } : {}),
      payload,
      emitted_at: nowIso(),
    };
    if (this.transactionDepth > 0) {
      this.deferredStreamMessages.push(message);
      return;
    }
    this.streamBus.emit("message", message);
  }

  flushActivityTouches(): ActivityTouchFlushResult {
    return this.activityTouchBuffer.flushNow();
  }

  close(): void {
    this.activityTouchBuffer.close();
    this.streamBus.removeAllListeners();
    this.liveFrames.clear();
    this.deferredStreamMessages = [];
    this.db.close();
  }

  private runInTransaction<T>(fn: () => T): T {
    if (this.transactionDepth > 0) {
      const sp = `sp_${this.transactionDepth}`;
      this.db.exec(`SAVEPOINT ${sp};`);
      this.transactionDepth += 1;
      try {
        const result = fn();
        this.transactionDepth -= 1;
        this.db.exec(`RELEASE SAVEPOINT ${sp};`);
        return result;
      } catch (error) {
        this.transactionDepth -= 1;
        try {
          this.db.exec(`ROLLBACK TO SAVEPOINT ${sp}; RELEASE SAVEPOINT ${sp};`);
        } catch {
          // Ignore savepoint rollback failure when transaction is already aborted.
        }
        throw error;
      }
    }

    this.db.exec("BEGIN IMMEDIATE;");
    this.transactionDepth = 1;
    try {
      const result = fn();
      this.transactionDepth = 0;
      this.db.exec("COMMIT;");
      const queued = this.deferredStreamMessages;
      this.deferredStreamMessages = [];
      for (const msg of queued) {
        this.streamBus.emit("message", msg);
      }
      return result;
    } catch (error) {
      this.transactionDepth = 0;
      this.deferredStreamMessages = [];
      try {
        this.db.exec("ROLLBACK;");
      } catch {
        // Ignore rollback failure when transaction is already aborted.
      }
      throw error;
    }
  }

  private snapshotIndexPath(hash: string): string {
    return path.join(this.artifactsDir, "packages", hash + ".paths.json");
  }

  private writePackageSnapshot(
    packageSha256: string,
    manifestYaml: string,
    extraFiles: Record<string, string>,
  ): void {
    this.writePackageDirectory(packageSha256, manifestYaml, extraFiles);
    this.writeSnapshotIndex(packageSha256, extraFiles);
  }

  private writeSnapshotIndex(packageSha256: string, extraFiles: Record<string, string>): void {
    // Older versions may mix authored files and campaign scripts. Keep the
    // list covered by the original SHA separate from the worker bundle.
    const index = this.snapshotIndexPath(packageSha256);
    if (existsSync(index)) return;
    const paths = ["scenario.yaml", ...Object.keys(extraFiles)].sort();
    const temporary = index + "." + randomUUID() + ".tmp";
    try {
      writeFileSync(temporary, JSON.stringify({ paths, digest: sha256Json([packageSha256, paths]) }), "utf8");
      renameSync(temporary, index);
    } finally {
      rmSync(temporary, { force: true });
    }
  }

  private writePackageDirectory(
    packageSha256: string,
    manifestYaml: string,
    extraFiles: Record<string, string> = {},
  ): void {
    const packagesRoot = path.join(this.artifactsDir, "packages");
    mkdirSync(packagesRoot, { recursive: true });
    const finalDir = path.join(packagesRoot, packageSha256);
    if (existsSync(path.join(finalDir, "scenario.yaml"))) {
      return;
    }

    const tmpDir = path.join(packagesRoot, `.tmp-${packageSha256.slice(0, 12)}-${randomUUID().slice(0, 8)}`);
    mkdirSync(tmpDir, { recursive: true });
    try {
      writeFileSync(path.join(tmpDir, "scenario.yaml"), manifestYaml, "utf8");
      for (const [relPath, content] of Object.entries(extraFiles)) {
        const safe = sanitizeRelativePath(relPath, "package_file");
        const target = path.resolve(tmpDir, safe);
        if (!target.startsWith(`${path.resolve(tmpDir)}${path.sep}`)) {
          throw new ValidationError(`Nieprawidłowa ścieżka pliku pakietu '${relPath}'.`);
        }
        mkdirSync(path.dirname(target), { recursive: true });
        writeFileSync(target, content, "utf8");
      }
      try {
        renameSync(tmpDir, finalDir);
      } catch (err) {
        if (!existsSync(path.join(finalDir, "scenario.yaml"))) {
          throw err;
        }
        rmSync(tmpDir, { recursive: true, force: true });
      }
    } catch (error) {
      rmSync(tmpDir, { recursive: true, force: true });
      throw error;
    }
  }

  private walkFilesRelative(rootDir: string, currentDir = rootDir, realRoot?: string): string[] {
    if (!existsSync(currentDir)) return [];
    let resolvedRoot: string;
    try {
      resolvedRoot = realRoot ?? realpathSync(rootDir);
    } catch {
      return [];
    }
    const results: string[] = [];
    for (const entry of readdirSync(currentDir)) {
      const fullPath = path.join(currentDir, entry);
      let stat: ReturnType<typeof lstatSync>;
      try {
        stat = lstatSync(fullPath);
      } catch {
        continue;
      }
      if (stat.isSymbolicLink()) continue;
      let realFull: string;
      try {
        realFull = realpathSync(fullPath);
      } catch {
        continue;
      }
      if (!realFull.startsWith(`${resolvedRoot}${path.sep}`)) {
        continue;
      }
      if (stat.isDirectory()) {
        results.push(...this.walkFilesRelative(rootDir, fullPath, resolvedRoot));
      } else if (stat.isFile()) {
        results.push(path.relative(rootDir, fullPath).replace(/\\/g, "/"));
      }
    }
    return results.sort();
  }

  listPackageFiles(packageSha256: string): string[] {
    if (!SHA256_RE.test(packageSha256)) return [];
    const index = this.snapshotIndexPath(packageSha256);
    if (lstatSync(index, { throwIfNoEntry: false })?.isFile()) {
      try {
        const { paths, digest } = JSON.parse(readFileSync(index, "utf8"));
        if (Array.isArray(paths) && paths.includes("scenario.yaml") &&
            paths.every(p => typeof p === "string" && isSafeRelativePath(p)) &&
            digest === sha256Json([packageSha256, paths])) return paths;
      } catch {
        // A missing or unreadable index is equivalent to a pre-index package.
      }
    }
    const cached = this.legacyPackagePaths.get(packageSha256);
    if (cached) return [...cached];
    const dir = path.join(this.artifactsDir, "packages", packageSha256);
    const files = this.walkFilesRelative(dir);
    if (!files.length) return ["scenario.yaml"];
    if (cached === null || !files.some(p => p.startsWith("variants/"))) return files;
    const verified = this.recoverLegacyPackagePaths(packageSha256, files);
    if (this.legacyPackagePaths.size >= 256) {
      this.legacyPackagePaths.delete(this.legacyPackagePaths.keys().next().value!);
    }
    this.legacyPackagePaths.set(packageSha256, verified);
    // Leave ambiguous packages visible for manual recovery. Inheritance still
    // requires an exact SHA and never silently discards an authored file.
    return verified ? [...verified] : files;
  }

  private recoverLegacyPackagePaths(hash: string, paths: string[]): string[] | null {
    const { "scenario.yaml": yaml, ...files } = this.readPackageFiles(hash, paths)?.files ?? {};
    if (!yaml) return null;
    const matches = (entries: Record<string, string>) => computePackageSha256(yaml, entries) === hash;
    if (matches(files)) return ["scenario.yaml", ...Object.keys(files)].sort();
    const base = Object.fromEntries(Object.entries(files).filter(([p]) => !p.startsWith("variants/")));
    if (matches(base)) return ["scenario.yaml", ...Object.keys(base)].sort();
    // Old plans did not record whether a script already existed. Try one
    // deterministic candidate with job paths removed, never a subset search.
    const jobs = this.db.prepare(`
      SELECT DISTINCT json_extract(n.value, '$.spec.script_path') AS script
        FROM comparison_campaigns c JOIN scenario_versions v ON v.version_id = c.version_id
        JOIN json_each(c.plan_nodes_json) n
       WHERE v.package_sha256 = ? AND json_extract(n.value, '$.lab_run_id') IS NOT NULL
         AND json_extract(n.value, '$.spec.script_path') LIKE 'variants/%'
    `).all(hash);
    for (const job of jobs) delete files[String(job.script)];
    return matches(files) ? ["scenario.yaml", ...Object.keys(files)].sort() : null;
  }

  readPackageBundle(packageSha256: string): PackageBundleRecord | null {
    return this.readPackageFiles(packageSha256);
  }

  private verifiedSnapshotFiles(version: ScenarioVersionRecord): Record<string, string> | null {
    const { package_sha256: hash, package_files: paths } = version;
    const { "scenario.yaml": yaml, ...files } = this.readPackageFiles(hash, paths)?.files ?? {};
    return yaml && computePackageSha256(yaml, files) === hash ? files : null;
  }

  private readPackageFiles(packageSha256: string, selected?: readonly string[]): PackageBundleRecord | null {
    if (!SHA256_RE.test(packageSha256)) return null;
    const dir = path.join(this.artifactsDir, "packages", packageSha256);
    if (!existsSync(dir)) return null;
    const realDir = realpathSync(dir);
    const relPaths = selected ?? this.walkFilesRelative(dir, dir, realDir);
    if (relPaths.length === 0) return null;
    const files = Object.create(null) as Record<string, string>;
    for (const rel of relPaths) {
      if (!isSafeRelativePath(rel)) continue;
      const fullPath = path.resolve(dir, rel);
      try {
        const st = lstatSync(fullPath);
        if (st.isSymbolicLink() || !st.isFile()) continue;
        const realFull = realpathSync(fullPath);
        if (!realFull.startsWith(`${realDir}${path.sep}`)) continue;
        files[rel] = readFileSync(realFull, "utf8");
      } catch {
        continue;
      }
    }
    return { package_sha256: packageSha256, files };
  }

  listVersionPackageFiles(versionId: string): string[] {
    const version = this.getVersion(versionId);
    if (!version) {
      throw new NotFoundError(`Nie znaleziono wersji '${versionId}'.`);
    }
    return [...version.package_files];
  }

  readVersionPackageFile(
    versionId: string,
    relativePath: string,
  ): { readonly relative_path: string; readonly content: string; readonly sha256: string } | null {
    const version = this.getVersion(versionId);
    if (!version) {
      throw new NotFoundError(`Nie znaleziono wersji '${versionId}'.`);
    }
    if (!isSafeRelativePath(relativePath)) {
      throw new ValidationError(`Nieprawidłowa ścieżka pliku pakietu '${relativePath}'.`, [
        {
          field: "path",
          code: "INVALID_RELATIVE_PATH",
          message: "Ścieżka pliku musi być bezpieczną ścieżką względną wewnątrz pakietu wersji.",
        },
      ]);
    }
    const safeRel = sanitizeRelativePath(relativePath, "path");
    const pkgDir = path.resolve(this.artifactsDir, "packages", version.package_sha256);
    const fullPath = path.resolve(pkgDir, safeRel);
    if (!fullPath.startsWith(`${pkgDir}${path.sep}`)) {
      throw new ValidationError(`Ścieżka '${relativePath}' wychodzi poza katalog pakietu.`);
    }
    if (existsSync(pkgDir)) {
      let st: ReturnType<typeof lstatSync> | null = null;
      try {
        st = lstatSync(fullPath);
      } catch {
        st = null;
      }
      if (st) {
        if (st.isSymbolicLink()) {
          throw new ValidationError(`Dowiązanie symboliczne '${relativePath}' jest zabronione w pakiecie wersji.`, [
            {
              field: "path",
              code: "SYMLINK_FORBIDDEN",
              message: "Pliki pakietu nie mogą być dowiązaniami symbolicznymi.",
            },
          ]);
        }
        if (st.isFile()) {
          const realPkgDir = realpathSync(pkgDir);
          const realFullPath = realpathSync(fullPath);
          if (!realFullPath.startsWith(`${realPkgDir}${path.sep}`)) {
            throw new ValidationError(`Ścieżka '${relativePath}' wychodzi poza katalog pakietu.`);
          }
          const buf = readFileSync(realFullPath);
          return {
            relative_path: safeRel,
            content: buf.toString("utf8"),
            sha256: sha256Buffer(buf),
          };
        }
      }
    }
    if (safeRel === "scenario.yaml") {
      const buf = Buffer.from(version.manifest_yaml, "utf8");
      return {
        relative_path: "scenario.yaml",
        content: version.manifest_yaml,
        sha256: sha256Buffer(buf),
      };
    }
    // A missing file declared by the version must fail the Studio read.
    // Only paths outside its manifest may refer to a campaign overlay.
    if (safeRel.startsWith("variants/") && !version.package_files.includes(safeRel)) {
      const campaignRows = this.db
        .prepare(
          `SELECT campaign_id FROM comparison_campaigns
            WHERE version_id = ?
            ORDER BY created_at DESC, rowid DESC`,
        )
        .all(version.version_id) as Array<{ campaign_id: string }>;
      for (const row of campaignRows) {
        const overlay = this.readCampaignScriptFile(String(row.campaign_id), safeRel);
        if (overlay) {
          return overlay;
        }
      }
    }
    return null;
  }

  readCampaignScriptFile(
    campaignId: string,
    relativePath: string,
  ): { readonly relative_path: string; readonly content: string; readonly sha256: string } | null {
    const cleanCampaignId = typeof campaignId === "string" ? campaignId.trim() : "";
    if (!SAFE_CAMPAIGN_ID_RE.test(cleanCampaignId)) {
      throw new ValidationError(`Nieprawidłowy identyfikator kampanii '${campaignId}'.`);
    }
    if (!isSafeRelativePath(relativePath)) {
      throw new ValidationError(`Nieprawidłowa ścieżka pliku kampanii '${relativePath}'.`, [
        {
          field: "path",
          code: "INVALID_RELATIVE_PATH",
          message: "Ścieżka pliku musi być bezpieczną ścieżką względną wewnątrz nakładki kampanii.",
        },
      ]);
    }
    const safeRel = sanitizeRelativePath(relativePath, "path");
    const campaignDir = path.resolve(this.artifactsDir, "campaigns", cleanCampaignId);
    const fullPath = path.resolve(campaignDir, safeRel);
    if (!fullPath.startsWith(`${campaignDir}${path.sep}`)) {
      throw new ValidationError(`Ścieżka '${relativePath}' wychodzi poza katalog kampanii.`);
    }
    if (!existsSync(campaignDir)) {
      return null;
    }
    let dirStat: ReturnType<typeof lstatSync>;
    try {
      dirStat = lstatSync(campaignDir);
    } catch {
      return null;
    }
    if (dirStat.isSymbolicLink() || !dirStat.isDirectory()) {
      throw new ValidationError("Katalog kampanii nie może być dowiązaniem symbolicznym.");
    }
    let st: ReturnType<typeof lstatSync> | null = null;
    try {
      st = lstatSync(fullPath);
    } catch {
      st = null;
    }
    if (!st) return null;
    if (st.isSymbolicLink()) {
      throw new ValidationError(`Dowiązanie symboliczne '${relativePath}' jest zabronione w katalogu kampanii.`, [
        {
          field: "path",
          code: "SYMLINK_FORBIDDEN",
          message: "Pliki kampanii nie mogą być dowiązaniami symbolicznymi.",
        },
      ]);
    }
    if (!st.isFile()) return null;
    const realCampaignDir = realpathSync(campaignDir);
    const realFullPath = realpathSync(fullPath);
    if (!realFullPath.startsWith(`${realCampaignDir}${path.sep}`)) {
      throw new ValidationError(`Ścieżka '${relativePath}' wychodzi poza katalog kampanii.`);
    }
    const buf = readFileSync(realFullPath);
    return {
      relative_path: safeRel,
      content: buf.toString("utf8"),
      sha256: sha256Buffer(buf),
    };
  }

  // A standalone retry must never join the original campaign. Match the
  // immutable version and digest, since multiple overlays can use the same path.
  private findRetryScript(
    version: Pick<ScenarioVersionRecord, "scenario_id" | "version_id" | "package_sha256">,
    spec: SolverExecutionSpec | null,
    base?: PackageBundleRecord,
  ) {
    const script = typeof spec?.script_path === "string" ? spec.script_path.trim() : "";
    const digest = spec?.effective_script_sha256;
    if (!script.startsWith("variants/") || !digest) return null;
    if (!isSafeRelativePath(script) || !SHA256_RE.test(digest)) {
      throw new ValidationError("Nieprawidłowa ścieżka lub skrót skryptu wariantu.");
    }
    const original = (base ?? this.readPackageFiles(version.package_sha256, [script]))?.files[script];
    if (original !== undefined && sha256Buffer(Buffer.from(original, "utf8")) === digest) {
      // Authored and pre-overlay scripts are already part of the worker bundle.
      return null;
    }
    const rows = this.db.prepare(`
      SELECT DISTINCT r.campaign_id FROM lab_runs r
        JOIN comparison_campaigns c ON c.campaign_id = r.campaign_id AND c.version_id = r.version_id
       WHERE r.scenario_id = ? AND r.version_id = ?
         AND json_extract(r.requested_solver_spec_json, '$.script_path') = ?
         AND json_extract(r.requested_solver_spec_json, '$.effective_script_sha256') = ?
    `).all(version.scenario_id, version.version_id, script, digest);
    for (const row of rows) {
      const file = this.readCampaignScriptFile(String(row.campaign_id), script);
      if (file?.sha256 === digest) return file;
    }
    throw new ValidationError("Brakuje oryginalnego skryptu wariantu. Sprawdź wersję i plan kampanii.");
  }

  readAttemptPackageBundle(
    attemptId: string,
    packageSha256: string,
    workerId?: string | null,
  ): PackageBundleRecord | null {
    if (!SHA256_RE.test(packageSha256)) return null;
    const cleanAttemptId = typeof attemptId === "string" ? attemptId.trim() : "";
    if (!cleanAttemptId) return null;
    const attempt = this.db
      .prepare(
        `SELECT version_id, campaign_id, claimed_by_worker_id, requested_solver_spec_json
           FROM run_attempts
          WHERE attempt_id = ?`,
      )
      .get(cleanAttemptId) as
      | {
          version_id: string;
          campaign_id: string | null;
          claimed_by_worker_id: string | null;
          requested_solver_spec_json: string | null;
        }
      | undefined;
    if (!attempt) return null;
    if (
      workerId &&
      attempt.claimed_by_worker_id !== null &&
      String(attempt.claimed_by_worker_id) !== workerId
    ) {
      throw new ForbiddenError(
        `Próba '${cleanAttemptId}' nie należy do wykonawcy '${workerId}'.`,
      );
    }
    const version = this.getVersion(String(attempt.version_id));
    if (!version || version.package_sha256 !== packageSha256) {
      return null;
    }
    const basePkg = this.readPackageBundle(packageSha256);
    if (!basePkg) return null;

    const campaignId =
      typeof attempt.campaign_id === "string" && attempt.campaign_id.trim().length > 0
        ? attempt.campaign_id.trim()
        : null;
    const spec =
      typeof attempt.requested_solver_spec_json === "string" &&
      attempt.requested_solver_spec_json.trim().length > 0
        ? parseJsonObjectSafe<SolverExecutionSpec>(attempt.requested_solver_spec_json)
        : null;
    const scriptPath = typeof spec?.script_path === "string" ? spec.script_path.trim() : "";
    if (!scriptPath || !isSafeRelativePath(scriptPath)) {
      return basePkg;
    }

    const overlay = campaignId
      ? this.readCampaignScriptFile(campaignId, scriptPath)
      : this.findRetryScript(version, spec, basePkg);
    if (!overlay) {
      return basePkg;
    }
    if (
      typeof spec?.effective_script_sha256 === "string" &&
      spec.effective_script_sha256.length === 64 &&
      overlay.sha256 !== spec.effective_script_sha256
    ) {
      throw new ValidationError(
        `Niezgodność skrótu SHA-256 skryptu wariantu kampanii '${overlay.relative_path}'.`,
      );
    }

    const mergedFiles = Object.create(null) as Record<string, string>;
    for (const [rel, text] of Object.entries(basePkg.files)) {
      mergedFiles[rel] = text;
    }
    mergedFiles[overlay.relative_path] = overlay.content;
    return {
      package_sha256: packageSha256,
      files: mergedFiles,
    };
  }

  private persistCampaignScriptInternal(
    campaignId: string,
    nodeId: string,
    preferredRelPath: string,
    content: string,
    jobIndex?: number,
  ): { readonly scriptPath: string; readonly scriptSha: string } {
    const cleanCampaignId = typeof campaignId === "string" ? campaignId.trim() : "";
    if (!SAFE_CAMPAIGN_ID_RE.test(cleanCampaignId)) {
      throw new ValidationError(`Nieprawidłowy identyfikator kampanii '${campaignId}'.`);
    }
    const rawSanitized = (typeof nodeId === "string" ? nodeId.trim() : "").replace(
      /[^a-zA-Z0-9_-]/g,
      "_",
    );
    if (!rawSanitized) {
      throw new ValidationError(`Nieprawidłowy identyfikator węzła kampanii '${nodeId}'.`);
    }
    const explicitSuffix =
      typeof jobIndex === "number" && Number.isInteger(jobIndex) && jobIndex >= 0
        ? `-${jobIndex}`
        : null;
    let safeNodeStem: string;
    if (explicitSuffix) {
      const baseStem = rawSanitized.endsWith(explicitSuffix)
        ? rawSanitized.slice(0, -explicitSuffix.length)
        : rawSanitized;
      const maxStemLen = Math.max(1, 96 - explicitSuffix.length);
      safeNodeStem = `${(baseStem || "node").slice(0, maxStemLen)}${explicitSuffix}`;
    } else {
      const trailingIdxMatch = rawSanitized.match(/^(.+?)(-\d+)$/);
      if (trailingIdxMatch && rawSanitized.length > 96) {
        const [, stemPart, suffixPart] = trailingIdxMatch;
        const maxStemLen = Math.max(1, 96 - suffixPart!.length);
        safeNodeStem = `${stemPart!.slice(0, maxStemLen)}${suffixPart!}`;
      } else {
        safeNodeStem = rawSanitized.slice(0, 96);
      }
    }
    const ext =
      typeof preferredRelPath === "string" && preferredRelPath.trim().toLowerCase().endsWith(".mx3")
        ? ".mx3"
        : ".py";
    const scriptPath = `variants/${safeNodeStem}${ext}`;
    if (!isSafeRelativePath(scriptPath)) {
      throw new ValidationError(`Nieprawidłowa ścieżka skryptu kampanii '${scriptPath}'.`, [
        {
          field: "script_path",
          code: "INVALID_RELATIVE_PATH",
          message: "Ścieżka skryptu musi być bezpieczną ścieżką względną.",
        },
      ]);
    }

    const contentBuf = Buffer.from(content, "utf8");
    const scriptSha = sha256Buffer(contentBuf);

    const campaignsRoot = path.resolve(this.artifactsDir, "campaigns");
    mkdirSync(campaignsRoot, { recursive: true });
    const campaignDir = path.resolve(campaignsRoot, cleanCampaignId);
    if (!campaignDir.startsWith(`${campaignsRoot}${path.sep}`)) {
      throw new ValidationError("Ścieżka kampanii wychodzi poza katalog artifacts/campaigns.");
    }
    mkdirSync(campaignDir, { recursive: true });
    const dirStat = lstatSync(campaignDir);
    if (dirStat.isSymbolicLink() || !dirStat.isDirectory()) {
      throw new ValidationError("Niedozwolone dowiązanie symboliczne w katalogu kampanii.");
    }
    const realCampaignDir = realpathSync(campaignDir);

    const variantsDir = path.join(campaignDir, "variants");
    if (existsSync(variantsDir)) {
      const vStat = lstatSync(variantsDir);
      if (vStat.isSymbolicLink() || !vStat.isDirectory()) {
        throw new ValidationError("Niedozwolone dowiązanie symboliczne w katalogu variants kampanii.");
      }
    } else {
      mkdirSync(variantsDir);
    }
    const realVariantsDir = realpathSync(variantsDir);
    if (!realVariantsDir.startsWith(`${realCampaignDir}${path.sep}`)) {
      throw new ValidationError("Ścieżka variants wychodzi poza katalog kampanii.");
    }

    const targetPath = path.resolve(campaignDir, scriptPath);
    if (!targetPath.startsWith(`${campaignDir}${path.sep}`)) {
      throw new ValidationError(`Ścieżka skryptu '${scriptPath}' wychodzi poza katalog kampanii.`);
    }

    if (existsSync(targetPath)) {
      const existingStat = lstatSync(targetPath);
      if (existingStat.isSymbolicLink() || !existingStat.isFile()) {
        throw new ValidationError(`Ścieżka skryptu '${scriptPath}' wskazuje na niedozwolony wpis.`);
      }
      const realExisting = realpathSync(targetPath);
      if (!realExisting.startsWith(`${realCampaignDir}${path.sep}`)) {
        throw new ValidationError(`Ścieżka skryptu '${scriptPath}' wychodzi poza katalog kampanii.`);
      }
      const existingSha = sha256Buffer(readFileSync(realExisting));
      if (existingSha === scriptSha) {
        return { scriptPath, scriptSha };
      }
      throw new ConflictError(`Kolizja pliku skryptu kampanii '${scriptPath}'.`, "SCRIPT_HASH_COLLISION");
    }

    const tmpPath = path.join(
      realVariantsDir,
      `.tmp-${scriptSha.slice(0, 12)}-${randomUUID().slice(0, 8)}`,
    );
    try {
      writeFileSync(tmpPath, contentBuf);
      renameSync(tmpPath, targetPath);
    } catch (err) {
      try {
        rmSync(tmpPath, { force: true });
      } catch {
        // Ignore cleanup error
      }
      throw err;
    }

    const realWritten = realpathSync(targetPath);
    if (!realWritten.startsWith(`${realCampaignDir}${path.sep}`)) {
      throw new ValidationError(`Ścieżka skryptu '${scriptPath}' wychodzi poza katalog kampanii.`);
    }
    return { scriptPath, scriptSha };
  }

  private mapEnvironment(row: Record<string, unknown>): EnvironmentRecord {
    return {
      environment_id: String(row.environment_id),
      name: String(row.name),
      kind: row.kind as EnvironmentRecord["kind"],
      supported_modes: JSON.parse(String(row.supported_modes_json)) as ScenarioMode[],
      capabilities: JSON.parse(String(row.capabilities_json)) as string[],
      target_key: String(row.target_key),
      default_profile: String(row.default_profile),
      target_url: row.target_url === null ? null : String(row.target_url),
      hardware_profile: JSON.parse(
        String(row.hardware_profile_json),
      ) as EnvironmentRecord["hardware_profile"],
      status: row.status as EnvironmentRecord["status"],
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  private mapVersion(row: Record<string, unknown>): ScenarioVersionRecord {
    const mode = row.mode as ScenarioMode;
    const scenarioId = String(row.scenario_id);
    const parsedPurposes =
      typeof row.purposes_json === "string" && row.purposes_json.trim()
        ? (JSON.parse(row.purposes_json) as string[])
        : ["regression"];
    const parsedWatch =
      typeof row.watch_paths_json === "string" && row.watch_paths_json.trim()
        ? (JSON.parse(row.watch_paths_json) as string[])
        : [];
    const manifest = JSON.parse(String(row.manifest_json)) as ScenarioManifestV1;
    const parsedUiSeed =
      typeof row.ui_seed_json === "string" && row.ui_seed_json.trim()
        ? (JSON.parse(row.ui_seed_json) as UiSeedSpec)
        : (manifest.ui_seed ?? null);
    const parsedUiStages =
      typeof row.ui_stages_json === "string" && row.ui_stages_json.trim()
        ? (JSON.parse(row.ui_stages_json) as UiStageSpec[])
        : (manifest.ui_stages ?? null);
    const parsedUiGuardianPolicy =
      typeof row.ui_guardian_policy_json === "string" && row.ui_guardian_policy_json.trim()
        ? (JSON.parse(row.ui_guardian_policy_json) as UiGuardianPolicy)
        : (manifest.ui_guardian_policy ?? null);
    const resolvedWebglProfile: WebGlProfile | null =
      row.webgl_profile === "swiftshader" || row.webgl_profile === "nvidia_egl"
        ? row.webgl_profile
        : (manifest.webgl_profile ?? null);
    return {
      version_id: String(row.version_id),
      scenario_id: scenarioId,
      version_number: Number(row.version_number),
      schema_version: "testlab/v1",
      mode,
      ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
      entrypoint: row.entrypoint as ScenarioVersionRecord["entrypoint"],
      target: String(row.target_key),
      profile: String(row.profile_key),
      timeout_s: Number(row.timeout_s),
      goal: String(row.goal),
      manifest,
      manifest_yaml: String(row.manifest_yaml),
      layout: resolveTestRepositoryLayout(scenarioId, mode),
      source_commit: row.source_commit === null ? null : String(row.source_commit),
      package_sha256: String(row.package_sha256),
      package_files: this.listPackageFiles(String(row.package_sha256)),
      authoring_session_id:
        row.authoring_session_id === null ? null : String(row.authoring_session_id),
      qualification_status:
        row.qualification_status as ScenarioVersionRecord["qualification_status"],
      test_level: isTestLevel(row.test_level) ? row.test_level : "integration",
      purposes: parsedPurposes,
      product_area: isProductArea(row.product_area) ? row.product_area : "other",
      evidence_tier: isEvidenceTier(row.evidence_tier) ? row.evidence_tier : "legacy_compat",
      execution_adapter: isExecutionAdapter(row.execution_adapter)
        ? row.execution_adapter
        : mode === "ui"
          ? "playwright_ui"
          : "fullmag_solver",
      requested_lane: isExecutionLane(row.requested_lane) ? row.requested_lane : null,
      repo_suite_key:
        row.repo_suite_key === null || row.repo_suite_key === undefined
          ? null
          : String(row.repo_suite_key),
      watch_paths: parsedWatch,
      source_kind:
        row.source_kind === "mx3" || row.source_kind === "fullmag_python"
          ? (row.source_kind as StudySourceKind)
          : undefined,
      study_family:
        row.study_family === null || row.study_family === undefined
          ? null
          : String(row.study_family),
      default_variants:
        typeof row.default_variants_json === "string" && row.default_variants_json.trim()
          ? (JSON.parse(row.default_variants_json) as StudyVariantConfigRecord[])
          : [],
      fidelity_diagnostics:
        typeof row.fidelity_diagnostics_json === "string" && row.fidelity_diagnostics_json.trim()
          ? (JSON.parse(row.fidelity_diagnostics_json) as ImporterDiagnosticItem[])
          : [],
      webgl_profile: resolvedWebglProfile,
      ui_seed: parsedUiSeed,
      ui_stages: parsedUiStages,
      ui_guardian_policy: parsedUiGuardianPolicy,
      created_by: String(row.created_by),
      created_at: String(row.created_at),
    };
  }

  private mapScenario(row: Record<string, unknown>): ScenarioRecord {
    const mode = row.mode as ScenarioMode;
    const scenarioId = String(row.scenario_id);
    const parsedPurposes =
      typeof row.purposes_json === "string" && row.purposes_json.trim()
        ? (JSON.parse(row.purposes_json) as string[])
        : ["regression"];
    const parsedWatch =
      typeof row.watch_paths_json === "string" && row.watch_paths_json.trim()
        ? (JSON.parse(row.watch_paths_json) as string[])
        : [];
    return {
      scenario_id: scenarioId,
      title: String(row.title),
      goal: String(row.goal),
      author: String(row.author),
      mode,
      ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
      status: row.status as ScenarioRecord["status"],
      active_version_id: row.active_version_id === null ? null : String(row.active_version_id),
      latest_version_id: String(row.latest_version_id),
      latest_version_number: Number(row.latest_version_number),
      layout: resolveTestRepositoryLayout(scenarioId, mode),
      test_level: isTestLevel(row.test_level) ? row.test_level : "integration",
      purposes: parsedPurposes,
      product_area: isProductArea(row.product_area) ? row.product_area : "other",
      evidence_tier: isEvidenceTier(row.evidence_tier) ? row.evidence_tier : "legacy_compat",
      execution_adapter: isExecutionAdapter(row.execution_adapter)
        ? row.execution_adapter
        : mode === "ui"
          ? "playwright_ui"
          : "fullmag_solver",
      requested_lane: isExecutionLane(row.requested_lane) ? row.requested_lane : null,
      repo_suite_key:
        row.repo_suite_key === null || row.repo_suite_key === undefined
          ? null
          : String(row.repo_suite_key),
      watch_paths: parsedWatch,
      catalog_managed: Boolean(Number(row.catalog_managed ?? 0)),
      catalog_tier: isCatalogTier(row.catalog_tier) ? row.catalog_tier : "exploratory",
      archived_at:
        row.archived_at === null || row.archived_at === undefined ? null : String(row.archived_at),
      archived_by:
        row.archived_by === null || row.archived_by === undefined ? null : String(row.archived_by),
      source_kind:
        row.source_kind === "mx3" || row.source_kind === "fullmag_python"
          ? (row.source_kind as StudySourceKind)
          : undefined,
      study_family:
        row.study_family === null || row.study_family === undefined
          ? null
          : String(row.study_family),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listEnvironments(): EnvironmentRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM environments ORDER BY environment_id ASC")
      .all() as Record<string, unknown>[];
    return rows.map((row) => this.mapEnvironment(row));
  }

  getEnvironment(environmentId: string): EnvironmentRecord | null {
    const row = this.db
      .prepare("SELECT * FROM environments WHERE environment_id = ?")
      .get(environmentId) as Record<string, unknown> | undefined;
    return row ? this.mapEnvironment(row) : null;
  }

  listScenarios(
    filter: {
      mode?: string | null;
      status?: string | null;
      q?: string | null;
      test_level?: string | null;
      purpose?: string | null;
      product_area?: string | null;
      evidence_tier?: string | null;
      execution_adapter?: string | null;
      requested_lane?: string | null;
      catalog_tier?: string | null;
      include_archived?: boolean;
      include_freshness?: boolean;
      ref_name?: string | null;
    } = {},
  ): ScenarioRecord[] {
    const clauses: string[] = [];
    const params: (string | number | null)[] = [];

    if (filter.include_archived === false) {
      clauses.push("archived_at IS NULL AND status <> 'archived'");
    }

    if (filter.catalog_tier) {
      clauses.push("catalog_tier = ?");
      params.push(filter.catalog_tier);
    }

    if (filter.mode) {
      if (!isScenarioMode(filter.mode)) {
        throw new ValidationError("Nieprawidłowy filtr mode.", [
          {
            field: "mode",
            code: "INVALID_MODE",
            message: "Filtr mode musi mieć wartość 'solver_headless' albo 'ui'.",
          },
        ]);
      }
      clauses.push("mode = ?");
      params.push(filter.mode);
    }

    if (filter.status) {
      clauses.push("status = ?");
      params.push(filter.status);
    }

    if (filter.test_level) {
      clauses.push("test_level = ?");
      params.push(filter.test_level);
    }

    if (filter.product_area) {
      clauses.push("product_area = ?");
      params.push(filter.product_area);
    }

    if (filter.evidence_tier) {
      clauses.push("evidence_tier = ?");
      params.push(filter.evidence_tier);
    }

    if (filter.execution_adapter) {
      clauses.push("execution_adapter = ?");
      params.push(filter.execution_adapter);
    }

    if (filter.requested_lane) {
      clauses.push("requested_lane = ?");
      params.push(filter.requested_lane);
    }

    if (filter.q && filter.q.trim().length > 0) {
      const pattern = `%${filter.q.trim().toLowerCase()}%`;
      clauses.push(
        "(LOWER(scenario_id) LIKE ? OR LOWER(title) LIKE ? OR LOWER(goal) LIKE ?)",
      );
      params.push(pattern, pattern, pattern);
    }

    const where = clauses.length > 0 ? `WHERE ${clauses.join(" AND ")}` : "";
    const rows = this.db
      .prepare(`SELECT * FROM scenarios ${where} ORDER BY updated_at DESC, scenario_id ASC`)
      .all(...params) as Record<string, unknown>[];
    let scenarios = rows.map((r) => this.mapScenario(r));
    if (filter.purpose && filter.purpose.trim().length > 0) {
      const wanted = filter.purpose.trim();
      scenarios = scenarios.filter((s) => s.purposes.includes(wanted));
    }
    if (filter.include_freshness) {
      const refName = filter.ref_name?.trim() || "master";
      const remoteRef = this.getRemoteRef(refName);
      const diffCache = new Map<string, CommitDiffRecord | null>();
      const nowMs = Date.now();
      scenarios = scenarios.map((s) => ({
        ...s,
        freshness: this.computeScenarioFreshness(s, refName, remoteRef, diffCache, nowMs),
      }));
    }
    return scenarios;
  }

  getScenario(scenarioId: string): ScenarioDetailRecord | null {
    const scenarioRow = this.db
      .prepare("SELECT * FROM scenarios WHERE scenario_id = ?")
      .get(scenarioId) as Record<string, unknown> | undefined;
    if (!scenarioRow) return null;

    const versionRows = this.db
      .prepare(
        "SELECT * FROM scenario_versions WHERE scenario_id = ? ORDER BY version_number DESC",
      )
      .all(scenarioId) as Record<string, unknown>[];
    const versions = versionRows.map((row) => this.mapVersion(row));
    const latest = versions[0];
    if (!latest) return null;

    return {
      ...this.mapScenario(scenarioRow),
      latest_version: latest,
      versions,
    };
  }

  getVersion(versionId: string): ScenarioVersionRecord | null {
    const row = this.db
      .prepare("SELECT * FROM scenario_versions WHERE version_id = ?")
      .get(versionId) as Record<string, unknown> | undefined;
    return row ? this.mapVersion(row) : null;
  }

  deleteScenario(
    scenarioId: string,
    audit?: SecurityAuditContext,
  ): { deleted: boolean; scenario_id: string; removed_runs: number } {
    const existing = this.db
      .prepare("SELECT scenario_id, catalog_managed, catalog_tier FROM scenarios WHERE scenario_id = ?")
      .get(scenarioId) as
      | { scenario_id: string; catalog_managed?: number | null; catalog_tier?: string | null }
      | undefined;
    if (!existing) {
      throw new NotFoundError(`Scenariusz '${scenarioId}' nie istnieje.`);
    }

    const activeAttempt = this.db
      .prepare(
        `SELECT attempt_id, status FROM run_attempts
          WHERE scenario_id = ? AND status IN ('queued', 'claimed', 'running', 'reconciling')
          LIMIT 1`,
      )
      .get(scenarioId) as { attempt_id: string; status: string } | undefined;
    if (activeAttempt) {
      throw new ConflictError(
        `Nie można usunąć scenariusza '${scenarioId}', ponieważ próba '${activeAttempt.attempt_id}' jest aktywna (${activeAttempt.status}). Anuluj uruchomienie przed usunięciem.`,
        "SCENARIO_HAS_ACTIVE_RUNS",
      );
    }

    const catalogManaged = Boolean(Number(existing.catalog_managed ?? 0));
    const catalogTier: CatalogTier = isCatalogTier(existing.catalog_tier)
      ? existing.catalog_tier
      : "exploratory";
    const hasQualifiedVersion = Boolean(
      this.db
        .prepare(
          "SELECT 1 FROM scenario_versions WHERE scenario_id = ? AND qualification_status = 'qualified' LIMIT 1",
        )
        .get(scenarioId),
    );
    const hasQualificationHistory = Boolean(
      this.db
        .prepare("SELECT 1 FROM version_qualifications WHERE scenario_id = ? LIMIT 1")
        .get(scenarioId),
    );
    const hasActivationHistory = Boolean(
      this.db
        .prepare("SELECT 1 FROM version_activations WHERE scenario_id = ? LIMIT 1")
        .get(scenarioId),
    );
    const hasExecutedRunHistory = Boolean(
      this.db
        .prepare(
          `SELECT 1 FROM lab_runs WHERE scenario_id = ? AND status = 'completed'
           UNION ALL
           SELECT 1 FROM run_attempts WHERE scenario_id = ? AND (status = 'completed' OR started_at IS NOT NULL)
           LIMIT 1`,
        )
        .get(scenarioId, scenarioId),
    );
    if (
      catalogManaged ||
      catalogTier !== "exploratory" ||
      hasQualifiedVersion ||
      hasQualificationHistory ||
      hasActivationHistory ||
      hasExecutedRunHistory
    ) {
      throw new ConflictError(
        `Nie można trwale usunąć scenariusza '${scenarioId}' posiadającego historię kwalifikacyjną lub należącego do bramek katalogowych. Użyj miękkiej archiwizacji (POST /api/scenarios/${scenarioId}/archive).`,
        "SCENARIO_HISTORY_PROTECTED",
      );
    }

    const attemptRows = this.db
      .prepare("SELECT attempt_id FROM run_attempts WHERE scenario_id = ?")
      .all(scenarioId) as Array<{ attempt_id: string }>;
    const runCountRow = this.db
      .prepare("SELECT COUNT(*) AS cnt FROM lab_runs WHERE scenario_id = ?")
      .get(scenarioId) as { cnt: number };
    const removedRuns = Number(runCountRow?.cnt ?? 0);

    this.runInTransaction(() => {
      this.db.prepare("DELETE FROM version_activations WHERE scenario_id = ?").run(scenarioId);
      this.db.prepare("DELETE FROM version_qualifications WHERE scenario_id = ?").run(scenarioId);
      this.db.prepare("DELETE FROM authoring_sessions WHERE scenario_id = ?").run(scenarioId);
      this.db.prepare("DELETE FROM run_attempts WHERE scenario_id = ?").run(scenarioId);
      this.db.prepare("DELETE FROM lab_runs WHERE scenario_id = ?").run(scenarioId);
      this.db
        .prepare("DELETE FROM schedules WHERE target_kind = 'scenario' AND target_id = ?")
        .run(scenarioId);
      this.db.prepare("DELETE FROM scenarios WHERE scenario_id = ?").run(scenarioId);
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "system",
        actor_id: audit?.actor_id ?? "system",
        action: "scenario.deleted",
        target_type: "scenario",
        target_id: scenarioId,
        ip_address: audit?.ip_address ?? null,
        metadata: { removed_runs: removedRuns },
      });
    });

    for (const row of attemptRows) {
      this.liveFrames.delete(row.attempt_id);
      const attemptDir = path.join(this.artifactsDir, "attempts", row.attempt_id);
      try {
        rmSync(attemptDir, { recursive: true, force: true });
      } catch {
        // Best-effort cleanup of attempt artifacts.
      }
    }

    return {
      deleted: true,
      scenario_id: scenarioId,
      removed_runs: removedRuns,
    };
  }

  archiveScenario(
    scenarioId: string,
    archivedBy: string,
    audit?: SecurityAuditContext,
  ): ScenarioRecord {
    const existing = this.db
      .prepare("SELECT scenario_id FROM scenarios WHERE scenario_id = ?")
      .get(scenarioId) as { scenario_id: string } | undefined;
    if (!existing) {
      throw new NotFoundError(`Scenariusz '${scenarioId}' nie istnieje.`);
    }
    const actor = typeof archivedBy === "string" && archivedBy.trim().length > 0 ? archivedBy.trim() : "admin";
    const now = nowIso();
    this.runInTransaction(() => {
      this.db
        .prepare(
          `UPDATE scenarios
              SET status = 'archived', archived_at = ?, archived_by = ?, updated_at = ?
            WHERE scenario_id = ?`,
        )
        .run(now, actor, now, scenarioId);
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? actor,
        action: "scenario.archived",
        target_type: "scenario",
        target_id: scenarioId,
        ip_address: audit?.ip_address ?? null,
        metadata: { archived_by: actor, archived_at: now },
      });
    });
    const updated = this.getScenario(scenarioId);
    if (!updated) {
      throw new NotFoundError(`Scenariusz '${scenarioId}' nie istnieje.`);
    }
    return updated;
  }

  private prepareDraftWithInlineReferences(
    rawInput: ScenarioDraftInput,
    fallbackAuthor: string,
  ): ScenarioDraftInput {
    const input: ScenarioDraftInput =
      rawInput.execution_adapter === undefined && rawInput.target === "fullmag-repo-unit"
        ? { ...rawInput, execution_adapter: "repo_command" }
        : rawInput.execution_adapter === undefined && rawInput.target === "github-actions"
          ? { ...rawInput, execution_adapter: "external_ci" }
          : rawInput;
    const inlineRefs = Array.isArray(input.inline_references) ? input.inline_references : [];
    const registeredByName = new Map<string, ReferenceArtifactRecord>();
    for (const ref of inlineRefs) {
      const rec = this.registerReferenceArtifact(ref);
      registeredByName.set(rec.name, rec);
    }

    if (!Array.isArray(input.assertions) || input.assertions.length === 0) {
      return input;
    }

    let changed = false;
    const author =
      typeof input.author === "string" && input.author.trim().length > 0
        ? input.author.trim()
        : fallbackAuthor;

    const resolvedAssertions = input.assertions.map((raw) => {
      if (!raw || typeof raw !== "object" || (raw as { kind?: unknown }).kind !== "numeric.close") {
        return raw;
      }
      const assertion = raw as NumericCloseAssertion;
      const existingSha =
        typeof assertion.reference?.sha256 === "string"
          ? assertion.reference.sha256.trim().toLowerCase()
          : "";
      if (SHA256_RE.test(existingSha)) {
        return raw;
      }
      if (existingSha && registeredByName.has(existingSha)) {
        changed = true;
        return {
          ...assertion,
          reference: {
            ...assertion.reference,
            sha256: registeredByName.get(existingSha)!.sha256,
          },
        };
      }
      if (
        typeof assertion.expected_value === "number" &&
        Number.isFinite(assertion.expected_value)
      ) {
        const fieldName =
          typeof assertion.reference?.field === "string" && assertion.reference.field.trim().length > 0
            ? assertion.reference.field.trim()
            : assertion.actual?.field || assertion.assertion_id;
        const unit =
          typeof assertion.unit === "string" && assertion.unit.trim().length > 0
            ? assertion.unit.trim()
            : "1";
        const refRecord = this.registerReferenceArtifact({
          name: `${input.scenario_id ?? "study"}:${assertion.assertion_id}`,
          unit,
          source_description: `Inline expected value for ${assertion.assertion_id}`,
          approved_by: author,
          data: { [fieldName]: assertion.expected_value },
        });
        changed = true;
        return {
          ...assertion,
          reference: {
            sha256: refRecord.sha256,
            field: fieldName,
          },
        };
      }
      return raw;
    });

    return changed ? { ...input, assertions: resolvedAssertions } : input;
  }

  createScenarioDraft(
    rawInput: ScenarioDraftInput,
    idempotencyKey?: string | null,
    options?: { readonly audit?: SecurityAuditContext },
  ): ScenarioDetailRecord {
    const input = this.prepareDraftWithInlineReferences(rawInput, "operator");
    const validation = validateScenarioDraftInput(input);
    if (!validation.ok || !validation.manifest || !validation.manifest_yaml) {
      throw new ValidationError("Walidacja szkicu scenariusza nie powiodła się.", validation.errors);
    }

    const manifest = validation.manifest;
    const manifestYaml = validation.manifest_yaml;
    const extraFiles = buildExtraPackageFiles(
      manifest.entrypoint,
      input.entrypoint_source,
      input.fixtures,
      input.package_files,
    );
    const isCandidatePublish = input.publish_candidate === true;
    if (isCandidatePublish) {
      validatePublishedCandidateFiles(manifest, extraFiles);
    }
    const packageSha256 = computePackageSha256(manifestYaml, extraFiles);
    const author =
      typeof input.author === "string" && input.author.trim().length > 0
        ? input.author.trim()
        : "operator";
    if (input.catalog_tier !== undefined && !isCatalogTier(input.catalog_tier)) {
      throw new ValidationError(
        "Nieprawidłowa wartość catalog_tier (dozwolone: exploratory, pr_gate, release_gate).",
      );
    }
    const catalogTier: CatalogTier = input.catalog_tier ?? "exploratory";
    const sourceKind: StudySourceKind | null =
      input.source_kind === "mx3" || input.source_kind === "fullmag_python"
        ? input.source_kind
        : null;
    const studyFamily =
      typeof input.study_family === "string" && input.study_family.trim().length > 0
        ? input.study_family.trim()
        : null;
    const defaultVariants = Array.isArray(input.default_variants) ? input.default_variants : [];
    const fidelityDiagnostics = Array.isArray(input.fidelity_diagnostics)
      ? input.fidelity_diagnostics
      : [];
    const key = idempotencyKey && idempotencyKey.trim().length > 0 ? idempotencyKey.trim() : null;
    const sourceCommit =
      typeof input.source_commit === "string" && input.source_commit.trim().length > 0
        ? input.source_commit.trim()
        : null;
    const authoringSessionId =
      typeof input.authoring_session_id === "string" && input.authoring_session_id.trim().length > 0
        ? input.authoring_session_id.trim()
        : null;
    const clientId = input.client_id ?? null;
    const payloadHash = sha256Json({
      manifest,
      author,
      extraFiles,
      isCandidatePublish,
      source_commit: sourceCommit,
      authoring_session_id: authoringSessionId,
      client_id: clientId,
      ...(input.catalog_tier ? { catalog_tier: catalogTier } : {}),
      ...(sourceKind ? { source_kind: sourceKind } : {}),
      ...(studyFamily ? { study_family: studyFamily } : {}),
    });
    const initialQualStatus = isCandidatePublish ? "pending_verification" : "draft";
    const initialScenarioStatus = isCandidatePublish ? "pending_verification" : "draft";

    // Write content-addressed package atomically BEFORE committing SQLite transaction.
    this.writePackageSnapshot(packageSha256, manifestYaml, extraFiles);

    const createdId = this.runInTransaction(() => {
      if (key) {
        const existingByKey = this.db
          .prepare("SELECT scenario_id, request_payload_hash FROM scenario_versions WHERE idempotency_key = ?")
          .get(key) as { scenario_id: string; request_payload_hash: string | null } | undefined;
        if (existingByKey) {
          if (existingByKey.request_payload_hash !== payloadHash) {
            throw new ConflictError(
              "Klucz idempotencji został już użyty dla innej treści scenariusza.",
              "IDEMPOTENCY_CONFLICT",
            );
          }
          return existingByKey.scenario_id;
        }
      }

      const existing = this.db
        .prepare("SELECT scenario_id FROM scenarios WHERE scenario_id = ?")
        .get(manifest.scenario_id) as { scenario_id: string } | undefined;
      if (existing) {
        throw new ConflictError(
          `Scenariusz o identyfikatorze '${manifest.scenario_id}' już istnieje.`,
          "SCENARIO_ALREADY_EXISTS",
        );
      }

      const now = nowIso();
      const versionId = `${manifest.scenario_id}@v1`;
      const taxonomy = resolveScenarioTaxonomy(input, manifest);

      this.db
        .prepare(
          `INSERT INTO scenarios (
            scenario_id, title, goal, author, mode, ui_scope, status,
            active_version_id, latest_version_id, latest_version_number,
            test_level, purposes_json, product_area, evidence_tier,
            execution_adapter, requested_lane, repo_suite_key, watch_paths_json,
            catalog_managed, catalog_tier, source_kind, study_family, created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          manifest.scenario_id,
          manifest.title,
          manifest.goal ?? "",
          author,
          manifest.mode,
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
          initialScenarioStatus,
          versionId,
          taxonomy.test_level,
          JSON.stringify(taxonomy.purposes),
          taxonomy.product_area,
          taxonomy.evidence_tier,
          taxonomy.execution_adapter,
          taxonomy.requested_lane,
          taxonomy.repo_suite_key,
          JSON.stringify(taxonomy.watch_paths),
          taxonomy.catalog_managed ? 1 : 0,
          catalogTier,
          sourceKind,
          studyFamily,
          now,
          now,
        );

      this.db
        .prepare(
          `INSERT INTO scenario_versions (
            version_id, scenario_id, version_number, schema_version,
            mode, ui_scope, entrypoint, target_key, profile_key, timeout_s,
            goal, manifest_yaml, manifest_json, inputs_json, steps_json,
            assertions_json, source_commit, package_sha256, authoring_session_id,
            qualification_status, test_level, purposes_json, product_area,
            evidence_tier, execution_adapter, requested_lane, repo_suite_key,
            watch_paths_json, source_kind, study_family, default_variants_json,
            fidelity_diagnostics_json, ui_seed_json, ui_stages_json,
            ui_guardian_policy_json, webgl_profile, idempotency_key,
            request_payload_hash, created_by, created_at
          ) VALUES (?, ?, 1, 'testlab/v1', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          versionId,
          manifest.scenario_id,
          manifest.mode,
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
          manifest.entrypoint,
          manifest.target,
          manifest.profile,
          manifest.timeout_s,
          manifest.goal ?? "",
          manifestYaml,
          JSON.stringify(manifest),
          JSON.stringify(manifest.inputs),
          JSON.stringify(manifest.steps),
          JSON.stringify(manifest.assertions),
          sourceCommit,
          packageSha256,
          authoringSessionId,
          initialQualStatus,
          taxonomy.test_level,
          JSON.stringify(taxonomy.purposes),
          taxonomy.product_area,
          taxonomy.evidence_tier,
          taxonomy.execution_adapter,
          taxonomy.requested_lane,
          taxonomy.repo_suite_key,
          JSON.stringify(taxonomy.watch_paths),
          sourceKind,
          studyFamily,
          JSON.stringify(defaultVariants),
          JSON.stringify(fidelityDiagnostics),
          manifest.ui_seed ? JSON.stringify(manifest.ui_seed) : null,
          manifest.ui_stages ? JSON.stringify(manifest.ui_stages) : null,
          manifest.ui_guardian_policy ? JSON.stringify(manifest.ui_guardian_policy) : null,
          manifest.webgl_profile ?? null,
          key,
          payloadHash,
          author,
          now,
        );

      if (options?.audit && (catalogTier === "pr_gate" || catalogTier === "release_gate")) {
        this.appendSecurityAuditLog({
          actor_kind: options.audit.actor_kind ?? "system",
          actor_id: options.audit.actor_id ?? author,
          action: "scenario.catalog_tier_updated",
          target_type: "scenario",
          target_id: manifest.scenario_id,
          ip_address: options.audit.ip_address ?? null,
          metadata: {
            previous_catalog_tier: null,
            catalog_tier: catalogTier,
            version_id: versionId,
          },
        });
      }

      return manifest.scenario_id;
    });

    const detail = this.getScenario(createdId);
    if (!detail) {
      throw new Error("Failed to read newly created scenario.");
    }
    return detail;
  }

  createScenarioVersion(
    scenarioId: string,
    rawInput: Omit<ScenarioDraftInput, "scenario_id"> & { scenario_id?: string },
    idempotencyKey?: string | null,
    options?: {
      readonly actor_rbac_role?: RbacRole;
      readonly audit?: SecurityAuditContext;
      readonly internalCatalogSync?: boolean;
    },
  ): CreateScenarioVersionResult {
    const existingScenario = this.getScenario(scenarioId);
    if (!existingScenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }

    if (rawInput.catalog_tier !== undefined && !isCatalogTier(rawInput.catalog_tier)) {
      throw new ValidationError(
        "Nieprawidłowa wartość catalog_tier (dozwolone: exploratory, pr_gate, release_gate).",
      );
    }

    const input = this.prepareDraftWithInlineReferences(
      { ...rawInput, scenario_id: scenarioId },
      existingScenario.author,
    );

    if (input.catalog_tier !== undefined && !isCatalogTier(input.catalog_tier)) {
      throw new ValidationError(
        "Nieprawidłowa wartość catalog_tier (dozwolone: exploratory, pr_gate, release_gate).",
      );
    }

    const requestedCatalogTier: CatalogTier | undefined = input.catalog_tier;
    const tierChanged =
      requestedCatalogTier !== undefined && requestedCatalogTier !== existingScenario.catalog_tier;
    if (tierChanged && options?.internalCatalogSync !== true && options?.actor_rbac_role !== "admin") {
      this.appendSecurityAuditLog({
        actor_kind: options?.audit?.actor_kind ?? "system",
        actor_id: options?.audit?.actor_id ?? "system",
        action: "scenario.catalog_tier_mutation_denied",
        target_type: "scenario",
        target_id: scenarioId,
        ip_address: options?.audit?.ip_address ?? null,
        metadata: {
          operation: "create_version",
          previous_catalog_tier: existingScenario.catalog_tier,
          requested_catalog_tier: requestedCatalogTier,
          actor_rbac_role: options?.actor_rbac_role ?? null,
        },
      });
      throw new ForbiddenError(
        `Zmiana warstwy catalog_tier scenariusza '${scenarioId}' (${existingScenario.catalog_tier} -> ${requestedCatalogTier}) wymaga autoryzacji administratora ('admin').`,
      );
    }

    const modeCandidate = input.mode ?? existingScenario.mode;
    const modeCheck = validateModeAndScope(modeCandidate, input.ui_scope);
    if (!modeCheck.ok) {
      throw new ValidationError("Nieprawidłowa kombinacja trybu i zakresu.", modeCheck.errors);
    }
    if (modeCheck.mode !== existingScenario.mode) {
      throw new ValidationError("Zmiana głównego trybu istniejącego scenariusza nie jest dozwolona.", [
        {
          field: "mode",
          code: "MODE_IMMUTABLE",
          message: `Scenariusz '${scenarioId}' należy do trybu '${existingScenario.mode}'.`,
        },
      ]);
    }

    const validation = validateScenarioDraftInput({
      ...input,
      scenario_id: scenarioId,
      mode: modeCheck.mode,
      ui_scope: modeCheck.ui_scope ?? undefined,
    });
    if (!validation.ok || !validation.manifest || !validation.manifest_yaml) {
      throw new ValidationError("Walidacja nowej wersji scenariusza nie powiodła się.", validation.errors);
    }

    const manifest = validation.manifest;
    const manifestYaml = validation.manifest_yaml;
    const suppliedFiles = buildExtraPackageFiles(
      manifest.entrypoint,
      input.entrypoint_source,
      input.fixtures,
      input.package_files,
    );
    const isCandidatePublish = input.publish_candidate === true;
    const requestedBaseVersionId =
      typeof input.base_version_id === "string" && input.base_version_id.trim().length > 0
        ? input.base_version_id.trim()
        : null;
    const resolvedBaseVersion = requestedBaseVersionId
      ? (existingScenario.versions.find((v) => v.version_id === requestedBaseVersionId) ?? null)
      : existingScenario.latest_version;
    if (requestedBaseVersionId && !resolvedBaseVersion) {
      throw new ValidationError(
        `Nie znaleziono wersji bazowej '${requestedBaseVersionId}' w scenariuszu '${scenarioId}'.`,
      );
    }
    const baseForDefaults = resolvedBaseVersion ?? existingScenario.latest_version;
    // Editing metadata may omit the package. Explicit bundles (including {}),
    // candidate publications and catalog snapshots remain complete replacements.
    const inheritFiles = input.package_files == null && !isCandidatePublish && !input.catalog_managed;
    const author =
      typeof input.author === "string" && input.author.trim().length > 0
        ? input.author.trim()
        : existingScenario.author;
    const sourceKind: StudySourceKind | null =
      input.source_kind === "mx3" || input.source_kind === "fullmag_python"
        ? input.source_kind
        : (existingScenario.source_kind ?? null);
    const studyFamily =
      typeof input.study_family === "string" && input.study_family.trim().length > 0
        ? input.study_family.trim()
        : (existingScenario.study_family ?? null);
    const defaultVariants = Array.isArray(input.default_variants)
      ? input.default_variants
      : (baseForDefaults.default_variants ?? []);
    const fidelityDiagnostics = Array.isArray(input.fidelity_diagnostics)
      ? input.fidelity_diagnostics
      : (baseForDefaults.fidelity_diagnostics ?? []);
    const key = idempotencyKey && idempotencyKey.trim().length > 0 ? idempotencyKey.trim() : null;
    const sourceCommit =
      typeof input.source_commit === "string" && input.source_commit.trim().length > 0
        ? input.source_commit.trim()
        : null;
    const authoringSessionId =
      typeof input.authoring_session_id === "string" && input.authoring_session_id.trim().length > 0
        ? input.authoring_session_id.trim()
        : null;
    const clientId = input.client_id ?? null;
    const payloadHash = sha256Json({
      scenarioId,
      manifest,
      author,
      extraFiles: suppliedFiles,
      ...(inheritFiles ? { inheritFiles } : {}),
      ...(requestedBaseVersionId ? { base_version_id: requestedBaseVersionId } : {}),
      isCandidatePublish,
      source_commit: sourceCommit,
      authoring_session_id: authoringSessionId,
      client_id: clientId,
      ...(requestedCatalogTier !== undefined ? { catalog_tier: requestedCatalogTier } : {}),
    });
    const nextQualStatus = isCandidatePublish ? "pending_verification" : "draft";

    const findReplay = () => {
      if (!key) return null;
      const previous = this.db.prepare(
        "SELECT version_id, scenario_id, request_payload_hash FROM scenario_versions WHERE idempotency_key = ?",
      ).get(key);
      if (!previous) return null;
      if (previous.scenario_id !== scenarioId || previous.request_payload_hash !== payloadHash) {
        throw new ConflictError(
          "Klucz idempotencji został już użyty dla innej treści wersji.",
          "IDEMPOTENCY_CONFLICT",
        );
      }
      return String(previous.version_id);
    };
    // A replay refers to the version originally saved, not to the current
    // package. Do not copy, validate or persist a later revision's files.
    const savedId = findReplay();
    if (savedId) {
      const scenario = existingScenario.versions.some(v => v.version_id === savedId)
        ? existingScenario : this.getScenario(scenarioId);
      const version = scenario?.versions.find(v => v.version_id === savedId);
      if (!scenario || !version) throw new NotFoundError(`Nie znaleziono zapisanej wersji '${savedId}'.`);
      return { scenario, version, version_id: version.version_id, reused: true };
    }

    let extraFiles = suppliedFiles;
    if (inheritFiles) {
      const files = this.verifiedSnapshotFiles(baseForDefaults);
      if (!files) {
        throw new ValidationError("Nie można odtworzyć pełnego pakietu poprzedniej wersji. Prześlij komplet plików.");
      }
      extraFiles = { ...files, ...suppliedFiles };
    }
    if (isCandidatePublish) validatePublishedCandidateFiles(manifest, extraFiles);
    const packageSha256 = computePackageSha256(manifestYaml, extraFiles);

    // Write content-addressed package atomically BEFORE committing SQLite transaction.
    this.writePackageSnapshot(packageSha256, manifestYaml, extraFiles);

    const outcome = this.runInTransaction(() => {
      // Another writer may have committed between the first lookup and BEGIN.
      const replay = findReplay();
      if (replay) return { versionId: replay, reused: true };

      const row = this.db
        .prepare("SELECT latest_version_number FROM scenarios WHERE scenario_id = ?")
        .get(scenarioId) as { latest_version_number: number } | undefined;
      if (!row) {
        throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
      }

      const nextNumber = Number(row.latest_version_number) + 1;
      const versionId = `${scenarioId}@v${nextNumber}`;
      const now = nowIso();
      const taxonomy = resolveScenarioTaxonomy(
        {
          test_level: input.test_level ?? existingScenario.test_level,
          purposes: input.purposes ?? existingScenario.purposes,
          product_area: input.product_area ?? existingScenario.product_area,
          evidence_tier: input.evidence_tier ?? existingScenario.evidence_tier,
          execution_adapter: input.execution_adapter ?? existingScenario.execution_adapter,
          requested_lane:
            input.requested_lane !== undefined ? input.requested_lane : existingScenario.requested_lane,
          repo_suite_key:
            input.repo_suite_key !== undefined ? input.repo_suite_key : existingScenario.repo_suite_key,
          watch_paths: input.watch_paths ?? existingScenario.watch_paths,
          catalog_managed: existingScenario.catalog_managed,
        },
        manifest,
      );

      this.db
        .prepare(
          `INSERT INTO scenario_versions (
            version_id, scenario_id, version_number, schema_version,
            mode, ui_scope, entrypoint, target_key, profile_key, timeout_s,
            goal, manifest_yaml, manifest_json, inputs_json, steps_json,
            assertions_json, source_commit, package_sha256, authoring_session_id,
            qualification_status, test_level, purposes_json, product_area,
            evidence_tier, execution_adapter, requested_lane, repo_suite_key,
            watch_paths_json, source_kind, study_family, default_variants_json,
            fidelity_diagnostics_json, ui_seed_json, ui_stages_json,
            ui_guardian_policy_json, webgl_profile, idempotency_key,
            request_payload_hash, created_by, created_at
          ) VALUES (?, ?, ?, 'testlab/v1', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          versionId,
          scenarioId,
          nextNumber,
          manifest.mode,
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
          manifest.entrypoint,
          manifest.target,
          manifest.profile,
          manifest.timeout_s,
          manifest.goal ?? "",
          manifestYaml,
          JSON.stringify(manifest),
          JSON.stringify(manifest.inputs),
          JSON.stringify(manifest.steps),
          JSON.stringify(manifest.assertions),
          sourceCommit,
          packageSha256,
          authoringSessionId,
          nextQualStatus,
          taxonomy.test_level,
          JSON.stringify(taxonomy.purposes),
          taxonomy.product_area,
          taxonomy.evidence_tier,
          taxonomy.execution_adapter,
          taxonomy.requested_lane,
          taxonomy.repo_suite_key,
          JSON.stringify(taxonomy.watch_paths),
          sourceKind,
          studyFamily,
          JSON.stringify(defaultVariants),
          JSON.stringify(fidelityDiagnostics),
          manifest.ui_seed ? JSON.stringify(manifest.ui_seed) : null,
          manifest.ui_stages ? JSON.stringify(manifest.ui_stages) : null,
          manifest.ui_guardian_policy ? JSON.stringify(manifest.ui_guardian_policy) : null,
          manifest.webgl_profile ?? null,
          key,
          payloadHash,
          author,
          now,
        );

      const nextScenarioStatus =
        existingScenario.status === "active"
          ? "active"
          : isCandidatePublish
            ? "pending_verification"
            : existingScenario.status;

      const nextCatalogTier: CatalogTier =
        tierChanged && (options?.internalCatalogSync === true || options?.actor_rbac_role === "admin")
          ? requestedCatalogTier!
          : existingScenario.catalog_tier;

      this.db
        .prepare(
          `UPDATE scenarios
             SET title = ?, goal = ?, ui_scope = ?, status = ?, latest_version_id = ?,
                 latest_version_number = ?, test_level = ?, purposes_json = ?,
                 product_area = ?, evidence_tier = ?, execution_adapter = ?,
                 requested_lane = ?, repo_suite_key = ?, watch_paths_json = ?,
                 catalog_tier = ?, source_kind = ?, study_family = ?, updated_at = ?
           WHERE scenario_id = ?`,
        )
        .run(
          manifest.title,
          manifest.goal ?? "",
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
          nextScenarioStatus,
          versionId,
          nextNumber,
          taxonomy.test_level,
          JSON.stringify(taxonomy.purposes),
          taxonomy.product_area,
          taxonomy.evidence_tier,
          taxonomy.execution_adapter,
          taxonomy.requested_lane,
          taxonomy.repo_suite_key,
          JSON.stringify(taxonomy.watch_paths),
          nextCatalogTier,
          sourceKind,
          studyFamily,
          now,
          scenarioId,
        );

      if (nextCatalogTier !== existingScenario.catalog_tier && options?.internalCatalogSync !== true) {
        this.appendSecurityAuditLog({
          actor_kind: options?.audit?.actor_kind ?? "system",
          actor_id: options?.audit?.actor_id ?? author,
          action: "scenario.catalog_tier_updated",
          target_type: "scenario",
          target_id: scenarioId,
          ip_address: options?.audit?.ip_address ?? null,
          metadata: {
            previous_catalog_tier: existingScenario.catalog_tier,
            catalog_tier: nextCatalogTier,
            version_id: versionId,
          },
        });
      }

      return { versionId, reused: false };
    });

    const updated = this.getScenario(scenarioId);
    const version = this.getVersion(outcome.versionId);
    if (!updated || !version) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }
    return {
      scenario: updated,
      version,
      version_id: version.version_id,
      reused: outcome.reused,
    };
  }

  private mapReference(row: Record<string, unknown>): ReferenceArtifactRecord {
    return {
      reference_id: String(row.reference_id),
      sha256: String(row.sha256),
      name: String(row.name),
      unit: String(row.unit),
      source_description: String(row.source_description),
      approved_by: String(row.approved_by),
      approved_at: String(row.approved_at),
      storage_path: String(row.storage_path),
      metadata: JSON.parse(String(row.metadata_json)) as Record<string, unknown>,
    };
  }

  registerReferenceArtifact(input: ReferenceArtifactInput): ReferenceArtifactRecord {
    const name = typeof input.name === "string" ? input.name.trim() : "";
    const unit = typeof input.unit === "string" ? input.unit.trim() : "";
    const sourceDescription =
      typeof input.source_description === "string" ? input.source_description.trim() : "";
    const approvedBy = typeof input.approved_by === "string" ? input.approved_by.trim() : "";

    if (!name || !unit || !sourceDescription || !approvedBy) {
      throw new ValidationError(
        "Wzorzec wymaga pól: name, unit, source_description oraz approved_by.",
      );
    }
    if (!input.data || typeof input.data !== "object" || Array.isArray(input.data)) {
      throw new ValidationError("Pole data wzorca musi być obiektem JSON z wartościami liczbowymi.");
    }

    const canonicalObj = {
      unit,
      ...input.data,
    };
    const serialized = Buffer.from(JSON.stringify(canonicalObj, null, 2), "utf8");
    const sha256 = sha256Buffer(serialized);
    const relativeStoragePath = `references/${sha256}.json`;
    const fullPath = path.join(this.artifactsDir, relativeStoragePath);
    mkdirSync(path.dirname(fullPath), { recursive: true });
    writeFileSync(fullPath, serialized);

    const refId = this.runInTransaction(() => {
      const existing = this.db
        .prepare("SELECT reference_id FROM reference_artifacts WHERE sha256 = ?")
        .get(sha256) as { reference_id: string } | undefined;
      if (existing) {
        return existing.reference_id;
      }
      const now = nowIso();
      const referenceId = `ref_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      this.db
        .prepare(
          `INSERT INTO reference_artifacts (
            reference_id, sha256, name, unit, source_description,
            approved_by, approved_at, storage_path, metadata_json, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          referenceId,
          sha256,
          name,
          unit,
          sourceDescription,
          approvedBy,
          now,
          relativeStoragePath,
          JSON.stringify(input.metadata ?? {}),
          now,
        );
      return referenceId;
    });

    const found = this.getReferenceArtifact(refId);
    if (!found) {
      throw new Error("Failed to read registered reference artifact.");
    }
    return found;
  }

  listReferenceArtifacts(): ReferenceArtifactRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM reference_artifacts ORDER BY created_at DESC")
      .all() as Record<string, unknown>[];
    return rows.map((row) => this.mapReference(row));
  }

  getReferenceArtifact(idOrSha256: string): ReferenceArtifactRecord | null {
    const row = this.db
      .prepare("SELECT * FROM reference_artifacts WHERE reference_id = ? OR sha256 = ?")
      .get(idOrSha256, idOrSha256.toLowerCase()) as Record<string, unknown> | undefined;
    return row ? this.mapReference(row) : null;
  }

  private mapAttemptArtifact(row: Record<string, unknown>): AttemptArtifactRecord {
    return {
      artifact_id: String(row.artifact_id),
      attempt_id: String(row.attempt_id),
      relative_path: String(row.relative_path),
      content_type: String(row.content_type),
      size_bytes: Number(row.size_bytes),
      sha256: String(row.sha256),
      producer: row.producer as AttemptArtifactRecord["producer"],
      created_at: String(row.created_at),
    };
  }

  private writeAttemptArtifactInternal(params: {
    attemptId: string;
    relativePath: string;
    contentType: string;
    content: Buffer;
    producer: "worker" | "observer" | "portal";
  }): AttemptArtifactRecord {
    const safeRel = sanitizeRelativePath(params.relativePath, "relative_path");
    const attemptDir = path.resolve(this.artifactsDir, "attempts", params.attemptId);
    const targetPath = path.resolve(attemptDir, safeRel);
    if (!targetPath.startsWith(`${attemptDir}${path.sep}`)) {
      throw new ValidationError("Ścieżka artefaktu wychodzi poza katalog próby.");
    }
    mkdirSync(path.dirname(targetPath), { recursive: true });
    writeFileSync(targetPath, params.content);

    const sha256 = sha256Buffer(params.content);
    const now = nowIso();
    const existing = this.db
      .prepare("SELECT artifact_id FROM attempt_artifacts WHERE attempt_id = ? AND relative_path = ?")
      .get(params.attemptId, safeRel) as { artifact_id: string } | undefined;

    const artifactId = existing?.artifact_id ?? `art_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    if (existing) {
      this.db
        .prepare(
          `UPDATE attempt_artifacts
              SET content_type = ?, size_bytes = ?, sha256 = ?, producer = ?, created_at = ?
            WHERE artifact_id = ?`,
        )
        .run(params.contentType, params.content.length, sha256, params.producer, now, artifactId);
    } else {
      this.db
        .prepare(
          `INSERT INTO attempt_artifacts (
            artifact_id, attempt_id, relative_path, content_type,
            size_bytes, sha256, producer, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          artifactId,
          params.attemptId,
          safeRel,
          params.contentType,
          params.content.length,
          sha256,
          params.producer,
          now,
        );
    }

    return {
      artifact_id: artifactId,
      attempt_id: params.attemptId,
      relative_path: safeRel,
      content_type: params.contentType,
      size_bytes: params.content.length,
      sha256,
      producer: params.producer,
      created_at: now,
    };
  }

  uploadAttemptArtifact(
    attemptId: string,
    req: WorkerArtifactUploadRequest,
  ): AttemptArtifactRecord {
    if (typeof req.content_base64 !== "string") {
      throw new ValidationError("Pole content_base64 jest wymagane.");
    }
    const content = Buffer.from(req.content_base64, "base64");
    if (content.length > MAX_ARTIFACT_BYTES) {
      throw new ValidationError(
        `Rozmiar artefaktu przekracza limit ${Math.round(MAX_ARTIFACT_BYTES / (1024 * 1024))} MiB.`,
      );
    }
    const safeRel = sanitizeRelativePath(req.relative_path, "relative_path");
    const rawContentType =
      typeof req.content_type === "string" && req.content_type.trim().length > 0
        ? req.content_type.trim()
        : "application/octet-stream";
    if (/[\r\n]/.test(rawContentType)) {
      throw new ValidationError("Pole content_type nie może zawierać znaków nowej linii.");
    }
    const contentType = rawContentType;
    const producer: "worker" | "observer" = req.producer === "observer" ? "observer" : "worker";

    this.reconcileExpiredLeases();
    return this.runInTransaction(() => {
      const now = nowIso();
      this.assertValidLease(attemptId, req.worker_id, req.lease_token, req.lease_generation, now);
      return this.writeAttemptArtifactInternal({
        attemptId,
        relativePath: safeRel,
        contentType,
        content,
        producer,
      });
    });
  }

  assertActiveAttemptLease(
    attemptId: string,
    workerId: string,
    leaseToken: string,
    leaseGeneration: number,
  ): void {
    this.reconcileExpiredLeases();
    this.assertValidLease(attemptId, workerId, leaseToken, leaseGeneration, nowIso());
  }

  createArtifactStreamStagingPath(attemptId: string): string {
    const safeAttemptTag = attemptId.replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 64) || "attempt";
    const stagingRoot = path.resolve(this.artifactsDir, ".stream-staging");
    mkdirSync(stagingRoot, { recursive: true });
    return path.join(stagingRoot, `${safeAttemptTag}-${randomUUID()}.tmp`);
  }

  registerStreamedAttemptArtifact(input: RegisterStreamedAttemptArtifactInput): AttemptArtifactRecord {
    const cleanupStaging = () => {
      if (typeof input.staging_file_path === "string" && input.staging_file_path.length > 0) {
        try {
          rmSync(input.staging_file_path, { force: true });
        } catch {
          // Best-effort cleanup of staging file on rejection.
        }
      }
    };

    try {
      if (!isSafeRelativePath(input.relative_path)) {
        throw new ValidationError(`Nieprawidłowa ścieżka artefaktu '${input.relative_path}'.`, [
          {
            field: "path",
            code: "INVALID_RELATIVE_PATH",
            message: "Ścieżka artefaktu musi być bezpieczną ścieżką względną bez '..'.",
          },
        ]);
      }
      const safeRel = sanitizeRelativePath(input.relative_path, "relative_path");

      if (input.role !== "worker" && input.role !== "observer") {
        throw new ValidationError(`Nieprawidłowa rola producenta artefaktu '${String(input.role)}'.`, [
          {
            field: "role",
            code: "INVALID_ARTIFACT_ROLE",
            message: "Dozwolone wartości role to 'worker' albo 'observer'.",
          },
        ]);
      }

      const rawContentType =
        typeof input.content_type === "string" && input.content_type.trim().length > 0
          ? input.content_type.trim()
          : "application/octet-stream";
      if (/[\r\n]/.test(rawContentType)) {
        throw new ValidationError("Pole content_type nie może zawierać znaków nowej linii.");
      }

      const expectedSha =
        typeof input.expected_sha256 === "string" ? input.expected_sha256.trim().toLowerCase() : "";
      const computedSha =
        typeof input.computed_sha256 === "string" ? input.computed_sha256.trim().toLowerCase() : "";
      if (!SHA256_RE.test(expectedSha)) {
        throw new ValidationError("Nagłówek X-Content-Sha256 musi być 64-znakowym skrótem hex SHA-256.", [
          {
            field: "X-Content-Sha256",
            code: "INVALID_SHA256_HEADER",
            message: "Oczekiwano 64 znaków szesnastkowych SHA-256.",
          },
        ]);
      }
      if (!SHA256_RE.test(computedSha) || computedSha !== expectedSha) {
        throw new ValidationError(
          `Niezgodność skrótu SHA-256 strumienia dla '${safeRel}' (oczekiwano ${expectedSha}, obliczono ${computedSha || "brak"}).`,
          [
            {
              field: "X-Content-Sha256",
              code: "ARTIFACT_SHA256_MISMATCH",
              message: "Obliczony skrót SHA-256 nie zgadza się z X-Content-Sha256.",
            },
          ],
        );
      }

      if (
        typeof input.byte_length !== "number" ||
        !Number.isInteger(input.byte_length) ||
        input.byte_length < 0
      ) {
        throw new ValidationError("Nieprawidłowa długość strumienia byte_length.");
      }
      const maxAllowedBytes = resolveStreamArtifactMaxBytes(safeRel, rawContentType);
      if (input.byte_length > maxAllowedBytes) {
        throw new TestLabError(
          413,
          "PAYLOAD_TOO_LARGE",
          `Rozmiar artefaktu '${safeRel}' przekracza limit ${Math.round(maxAllowedBytes / (1024 * 1024))} MiB.`,
        );
      }

      let stagingStat: ReturnType<typeof lstatSync>;
      try {
        stagingStat = lstatSync(input.staging_file_path);
      } catch {
        throw new ValidationError("Brak pliku tymczasowego przesłanego strumienia artefaktu.");
      }
      if (stagingStat.isSymbolicLink() || !stagingStat.isFile()) {
        throw new ValidationError("Plik tymczasowy artefaktu musi być zwykłym plikiem.");
      }
      if (stagingStat.size !== input.byte_length) {
        throw new ValidationError(
          `Niezgodność rozmiaru pliku tymczasowego (${stagingStat.size} B vs ${input.byte_length} B).`,
        );
      }

      this.reconcileExpiredLeases();
      return this.runInTransaction(() => {
        const now = nowIso();
        this.assertValidLease(
          input.attempt_id,
          input.worker_id,
          input.lease_token,
          input.lease_generation,
          now,
        );

        const attemptsRoot = path.resolve(this.artifactsDir, "attempts");
        mkdirSync(attemptsRoot, { recursive: true });
        const attemptDir = path.resolve(attemptsRoot, input.attempt_id);
        if (!attemptDir.startsWith(`${attemptsRoot}${path.sep}`)) {
          throw new ValidationError("Nieprawidłowy identyfikator próby dla ścieżki artefaktu.");
        }
        const finalPath = path.resolve(attemptDir, safeRel);
        if (!finalPath.startsWith(`${attemptDir}${path.sep}`)) {
          throw new ValidationError("Ścieżka artefaktu wychodzi poza katalog próby.");
        }

        const relSegments = safeRel.split("/");
        let walkDir = attemptDir;
        mkdirSync(walkDir, { recursive: true });
        if (lstatSync(walkDir).isSymbolicLink()) {
          throw new ValidationError("Katalog próby nie może być dowiązaniem symbolicznym.");
        }
        for (let i = 0; i < relSegments.length - 1; i += 1) {
          walkDir = path.join(walkDir, relSegments[i]!);
          if (existsSync(walkDir)) {
            const st = lstatSync(walkDir);
            if (st.isSymbolicLink() || !st.isDirectory()) {
              throw new ValidationError("Niedozwolony katalog lub dowiązanie symboliczne w ścieżce artefaktu.");
            }
          } else {
            mkdirSync(walkDir);
          }
        }
        if (existsSync(finalPath) && lstatSync(finalPath).isSymbolicLink()) {
          throw new ValidationError("Docelowa ścieżka artefaktu nie może być dowiązaniem symbolicznym.");
        }

        try {
          renameSync(input.staging_file_path, finalPath);
        } catch (renameErr) {
          const code = (renameErr as NodeJS.ErrnoException | undefined)?.code;
          if (code === "EXDEV") {
            copyFileSync(input.staging_file_path, finalPath);
            rmSync(input.staging_file_path, { force: true });
          } else {
            throw renameErr;
          }
        }

        const existing = this.db
          .prepare(
            "SELECT artifact_id FROM attempt_artifacts WHERE attempt_id = ? AND relative_path = ?",
          )
          .get(input.attempt_id, safeRel) as { artifact_id: string } | undefined;

        const artifactId =
          existing?.artifact_id ?? `art_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
        if (existing) {
          this.db
            .prepare(
              `UPDATE attempt_artifacts
                  SET content_type = ?, size_bytes = ?, sha256 = ?, producer = ?, created_at = ?
                WHERE artifact_id = ?`,
            )
            .run(
              rawContentType,
              input.byte_length,
              computedSha,
              input.role,
              now,
              artifactId,
            );
        } else {
          this.db
            .prepare(
              `INSERT INTO attempt_artifacts (
                artifact_id, attempt_id, relative_path, content_type,
                size_bytes, sha256, producer, created_at
              ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
            )
            .run(
              artifactId,
              input.attempt_id,
              safeRel,
              rawContentType,
              input.byte_length,
              computedSha,
              input.role,
              now,
            );
        }

        return {
          artifact_id: artifactId,
          attempt_id: input.attempt_id,
          relative_path: safeRel,
          content_type: rawContentType,
          size_bytes: input.byte_length,
          sha256: computedSha,
          producer: input.role,
          created_at: now,
        };
      });
    } catch (err) {
      cleanupStaging();
      throw err;
    }
  }

  listAttemptArtifacts(attemptId: string): AttemptArtifactRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM attempt_artifacts WHERE attempt_id = ? ORDER BY created_at ASC, relative_path ASC")
      .all(attemptId) as Record<string, unknown>[];
    return rows.map((row) => this.mapAttemptArtifact(row));
  }

  resolveAttemptArtifactFilePath(
    attemptId: string,
    relativePath: string,
  ): { record: AttemptArtifactRecord; fullPath: string; sizeBytes: number } | null {
    const safeRel = sanitizeRelativePath(relativePath, "relative_path");
    const row = this.db
      .prepare("SELECT * FROM attempt_artifacts WHERE attempt_id = ? AND relative_path = ?")
      .get(attemptId, safeRel) as Record<string, unknown> | undefined;
    if (!row) return null;
    const record = this.mapAttemptArtifact(row);
    const attemptsRoot = path.resolve(this.artifactsDir, "attempts");
    const attemptDir = path.resolve(attemptsRoot, attemptId);
    if (!attemptDir.startsWith(`${attemptsRoot}${path.sep}`)) {
      return null;
    }
    const fullPath = path.resolve(attemptDir, record.relative_path);
    if (!fullPath.startsWith(`${attemptDir}${path.sep}`)) {
      return null;
    }
    try {
      const st = lstatSync(fullPath);
      if (st.isSymbolicLink() || !st.isFile()) {
        return null;
      }
      return { record, fullPath, sizeBytes: st.size };
    } catch {
      return null;
    }
  }

  readAttemptArtifactFile(
    attemptId: string,
    relativePath: string,
  ): { record: AttemptArtifactRecord; content: Buffer } | null {
    const resolved = this.resolveAttemptArtifactFilePath(attemptId, relativePath);
    if (!resolved) return null;
    return { record: resolved.record, content: readFileSync(resolved.fullPath) };
  }

  getAttemptResult(attemptId: string): CertifiedAttemptResult | null {
    const row = this.db
      .prepare("SELECT result_json FROM run_attempts WHERE attempt_id = ?")
      .get(attemptId) as { result_json: string | null } | undefined;
    if (!row || !row.result_json) return null;
    return JSON.parse(row.result_json) as CertifiedAttemptResult;
  }

  private appendEventInternal(params: {
    lab_run_id: string;
    attempt_id: string | null;
    level: "info" | "warn" | "error";
    source: "portal" | "worker" | "verifier";
    event_type: string;
    message: string;
    payload?: Record<string, unknown>;
  }): AttemptEventRecord {
    const seqRow = this.db
      .prepare("SELECT COALESCE(MAX(seq), 0) as max_seq FROM attempt_events WHERE lab_run_id = ?")
      .get(params.lab_run_id) as { max_seq: number };
    const seq = Number(seqRow.max_seq) + 1;
    const event_id = `evt_${randomUUID().slice(0, 12)}`;
    const created_at = nowIso();
    const payload = params.payload ?? {};

    this.db
      .prepare(
        `INSERT INTO attempt_events (
          event_id, lab_run_id, attempt_id, seq, level, source,
          event_type, message, payload_json, created_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        event_id,
        params.lab_run_id,
        params.attempt_id,
        seq,
        params.level,
        params.source,
        params.event_type,
        params.message,
        JSON.stringify(payload),
        created_at,
      );

    return {
      event_id,
      lab_run_id: params.lab_run_id,
      attempt_id: params.attempt_id,
      seq,
      level: params.level,
      source: params.source,
      event_type: params.event_type,
      message: params.message,
      payload,
      created_at,
    };
  }

  private hydrateAttemptsForRun(
    labRunId: string,
    cancelRequestedAt: string | null,
  ): RunAttemptRecord[] {
    return (
      this.hydrateAttemptsBatch(
        [{ lab_run_id: labRunId, cancel_requested_at: cancelRequestedAt }],
        "full",
      ).get(labRunId) ?? []
    );
  }

  private queryInChunks(
    ids: readonly string[],
    buildSql: (placeholders: string) => string,
  ): Record<string, unknown>[] {
    if (ids.length === 0) return [];
    const CHUNK = 500;
    if (ids.length <= CHUNK) {
      const ph = ids.map(() => "?").join(",");
      return this.db.prepare(buildSql(ph)).all(...ids) as Record<string, unknown>[];
    }
    const acc: Record<string, unknown>[] = [];
    for (let offset = 0; offset < ids.length; offset += CHUNK) {
      const slice = ids.slice(offset, offset + CHUNK);
      const ph = slice.map(() => "?").join(",");
      const part = this.db.prepare(buildSql(ph)).all(...slice) as Record<string, unknown>[];
      acc.push(...part);
    }
    return acc;
  }

  private hydrateAttemptsBatch(
    runsMeta: ReadonlyArray<{
      readonly lab_run_id: string;
      readonly cancel_requested_at: string | null;
    }>,
    view: "summary" | "full",
  ): Map<string, RunAttemptRecord[]> {
    const out = new Map<string, RunAttemptRecord[]>();
    if (runsMeta.length === 0) return out;

    const cancelByRunId = new Map<string, string | null>();
    for (const meta of runsMeta) {
      out.set(meta.lab_run_id, []);
      cancelByRunId.set(meta.lab_run_id, meta.cancel_requested_at);
    }
    const runIds = Array.from(cancelByRunId.keys());

    const attemptRows = this.queryInChunks(
      runIds,
      (ph) =>
        `SELECT * FROM run_attempts WHERE lab_run_id IN (${ph}) ORDER BY lab_run_id ASC, attempt_number ASC`,
    );
    if (attemptRows.length === 0) {
      return out;
    }

    const attemptIds = attemptRows.map((r) => String(r.attempt_id));
    const reservationRows = this.queryInChunks(
      attemptIds,
      (ph) =>
        `SELECT * FROM resource_reservations WHERE attempt_id IN (${ph}) ORDER BY acquired_at ASC`,
    );
    const telemetryRows = this.queryInChunks(
      attemptIds,
      (ph) => `SELECT * FROM attempt_telemetry_summary WHERE attempt_id IN (${ph})`,
    );

    const reservationsByAttempt = new Map<string, ResourceReservationRecord[]>();
    for (const r of reservationRows) {
      const attId = String(r.attempt_id);
      let bucket = reservationsByAttempt.get(attId);
      if (!bucket) {
        bucket = [];
        reservationsByAttempt.set(attId, bucket);
      }
      bucket.push({
        reservation_id: String(r.reservation_id),
        attempt_id: attId,
        environment_id: String(r.environment_id),
        resource_kind: r.resource_kind as ResourceReservationRecord["resource_kind"],
        node_id: r.node_id === null || r.node_id === undefined ? null : String(r.node_id),
        gpu_uuid: r.gpu_uuid === null || r.gpu_uuid === undefined ? null : String(r.gpu_uuid),
        gpu_model: r.gpu_model === null || r.gpu_model === undefined ? null : String(r.gpu_model),
        lease_generation: Number(r.lease_generation),
        holder_worker_id: String(r.holder_worker_id),
        status: r.status as ResourceReservationRecord["status"],
        acquired_at: String(r.acquired_at),
        expires_at: String(r.expires_at),
        released_at: r.released_at === null ? null : String(r.released_at),
      });
    }

    const telemetryByAttempt = new Map<string, AttemptTelemetrySummary>();
    for (const telemetryRow of telemetryRows) {
      const attId = String(telemetryRow.attempt_id);
      telemetryByAttempt.set(attId, {
        attempt_id: attId,
        target_execution_id:
          telemetryRow.target_execution_id === null
            ? null
            : String(telemetryRow.target_execution_id),
        requested_profile: String(telemetryRow.requested_profile),
        resolved_profile:
          telemetryRow.resolved_profile === null ? null : String(telemetryRow.resolved_profile),
        telemetry_profile_version: String(telemetryRow.telemetry_profile_version),
        telemetry_complete: Number(telemetryRow.telemetry_complete) === 1,
        missing_required_metrics: JSON.parse(
          String(telemetryRow.missing_required_metrics_json),
        ) as string[],
        cpu_time_s: telemetryRow.cpu_time_s === null ? null : Number(telemetryRow.cpu_time_s),
        cpu_avg_pct: telemetryRow.cpu_avg_pct === null ? null : Number(telemetryRow.cpu_avg_pct),
        cpu_peak_pct:
          telemetryRow.cpu_peak_pct === null ? null : Number(telemetryRow.cpu_peak_pct),
        ram_peak_bytes:
          telemetryRow.ram_peak_bytes === null ? null : Number(telemetryRow.ram_peak_bytes),
        gpu_device_id:
          telemetryRow.gpu_device_id === null ? null : String(telemetryRow.gpu_device_id),
        gpu_driver_version:
          telemetryRow.gpu_driver_version === null
            ? null
            : String(telemetryRow.gpu_driver_version),
        gpu_avg_util_pct:
          telemetryRow.gpu_avg_util_pct === null ? null : Number(telemetryRow.gpu_avg_util_pct),
        gpu_peak_util_pct:
          telemetryRow.gpu_peak_util_pct === null ? null : Number(telemetryRow.gpu_peak_util_pct),
        vram_peak_bytes:
          telemetryRow.vram_peak_bytes === null ? null : Number(telemetryRow.vram_peak_bytes),
        gpu_devices: telemetryRow.gpu_devices_json
          ? (JSON.parse(String(telemetryRow.gpu_devices_json)) as GpuDeviceTelemetrySummary[])
          : [],
        telemetry_jsonl_path:
          telemetryRow.telemetry_jsonl_path === null
            ? null
            : String(telemetryRow.telemetry_jsonl_path),
        telemetry_jsonl_sha256:
          telemetryRow.telemetry_jsonl_sha256 === null
            ? null
            : String(telemetryRow.telemetry_jsonl_sha256),
        recorded_at: String(telemetryRow.recorded_at),
      });
    }

    const evidenceByAttempt = new Map<string, AttemptEvidenceRecord[]>();
    const artifactsByAttempt = new Map<string, AttemptArtifactRecord[]>();
    const stagesByAttempt = new Map<string, AttemptStageRecord[]>();
    const casesByAttempt = new Map<string, AttemptTestCaseRecord[]>();

    if (view === "full") {
      const evidenceRows = this.queryInChunks(
        attemptIds,
        (ph) => `SELECT * FROM attempt_evidence WHERE attempt_id IN (${ph}) ORDER BY observed_at ASC`,
      );
      for (const e of evidenceRows) {
        const attId = String(e.attempt_id);
        let bucket = evidenceByAttempt.get(attId);
        if (!bucket) {
          bucket = [];
          evidenceByAttempt.set(attId, bucket);
        }
        bucket.push({
          evidence_id: String(e.evidence_id),
          attempt_id: attId,
          assertion_id: String(e.assertion_id),
          producer_id: String(e.producer_id),
          target_execution_id:
            e.target_execution_id === null ? null : String(e.target_execution_id),
          kind: e.kind as AttemptEvidenceRecord["kind"],
          artifact_path: e.artifact_path === null ? null : String(e.artifact_path),
          artifact_sha256: e.artifact_sha256 === null ? null : String(e.artifact_sha256),
          reference_id: e.reference_id === null ? null : String(e.reference_id),
          expected: e.expected_json ? JSON.parse(String(e.expected_json)) : null,
          observed: e.observed_json ? JSON.parse(String(e.observed_json)) : null,
          deviation: e.deviation_json ? JSON.parse(String(e.deviation_json)) : null,
          passed: Number(e.passed) === 1,
          observed_at: String(e.observed_at),
        });
      }

      const artifactRows = this.queryInChunks(
        attemptIds,
        (ph) =>
          `SELECT * FROM attempt_artifacts WHERE attempt_id IN (${ph}) ORDER BY created_at ASC, relative_path ASC`,
      );
      for (const a of artifactRows) {
        const attId = String(a.attempt_id);
        let bucket = artifactsByAttempt.get(attId);
        if (!bucket) {
          bucket = [];
          artifactsByAttempt.set(attId, bucket);
        }
        bucket.push(this.mapAttemptArtifact(a));
      }

      const stageRows = this.queryInChunks(
        attemptIds,
        (ph) =>
          `SELECT * FROM attempt_stages WHERE attempt_id IN (${ph}) ORDER BY position ASC, stage_id ASC`,
      );
      for (const s of stageRows) {
        const attId = String(s.attempt_id);
        let bucket = stagesByAttempt.get(attId);
        if (!bucket) {
          bucket = [];
          stagesByAttempt.set(attId, bucket);
        }
        bucket.push(this.mapAttemptStage(s));
      }

      const caseRows = this.queryInChunks(
        attemptIds,
        (ph) =>
          `SELECT * FROM attempt_test_cases WHERE attempt_id IN (${ph}) ORDER BY created_at ASC, name ASC`,
      );
      for (const c of caseRows) {
        const attId = String(c.attempt_id);
        let bucket = casesByAttempt.get(attId);
        if (!bucket) {
          bucket = [];
          casesByAttempt.set(attId, bucket);
        }
        bucket.push({
          case_id: String(c.case_id),
          attempt_id: attId,
          name: String(c.name),
          suite_name:
            c.suite_name === null || c.suite_name === undefined ? null : String(c.suite_name),
          status: c.status as AttemptTestCaseRecord["status"],
          duration_ms:
            c.duration_ms === null || c.duration_ms === undefined ? null : Number(c.duration_ms),
          message: c.message === null || c.message === undefined ? null : String(c.message),
          created_at: String(c.created_at),
        });
      }
    }

    for (const row of attemptRows) {
      const attemptId = String(row.attempt_id);
      const labRunId = String(row.lab_run_id);
      const cancelRequestedAt = cancelByRunId.get(labRunId) ?? null;
      const parsedResult =
        typeof row.result_json === "string" && row.result_json.length > 0
          ? (JSON.parse(row.result_json) as CertifiedAttemptResult)
          : null;

      const attemptRecord: RunAttemptRecord = {
        attempt_id: attemptId,
        lab_run_id: labRunId,
        attempt_number: Number(row.attempt_number),
        scenario_id: String(row.scenario_id),
        version_id: String(row.version_id),
        mode: row.mode as ScenarioMode,
        ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
        environment_id: String(row.environment_id),
        requested_profile: String(row.requested_profile),
        resolved_profile: row.resolved_profile === null ? null : String(row.resolved_profile),
        target_checkout:
          row.target_checkout === null || row.target_checkout === undefined
            ? null
            : String(row.target_checkout),
        target_commit:
          row.target_commit === null || row.target_commit === undefined
            ? null
            : String(row.target_commit),
        requested_commit_sha:
          row.requested_commit_sha === null || row.requested_commit_sha === undefined
            ? null
            : String(row.requested_commit_sha),
        executed_commit_sha:
          row.executed_commit_sha === null || row.executed_commit_sha === undefined
            ? null
            : String(row.executed_commit_sha),
        commit_mismatch: Boolean(Number(row.commit_mismatch ?? 0)),
        requested_target_kind: isTargetRefKind(row.requested_target_kind)
          ? row.requested_target_kind
          : null,
        requested_ref:
          row.requested_ref === null || row.requested_ref === undefined
            ? null
            : String(row.requested_ref),
        requested_node_id:
          row.requested_node_id === null || row.requested_node_id === undefined
            ? null
            : String(row.requested_node_id),
        allocated_node_id:
          row.allocated_node_id === null || row.allocated_node_id === undefined
            ? null
            : String(row.allocated_node_id),
        allocated_gpu_uuid:
          row.allocated_gpu_uuid === null || row.allocated_gpu_uuid === undefined
            ? null
            : String(row.allocated_gpu_uuid),
        allocated_gpu_model:
          row.allocated_gpu_model === null || row.allocated_gpu_model === undefined
            ? null
            : String(row.allocated_gpu_model),
        confirmed_gpu_uuid:
          row.confirmed_gpu_uuid === null || row.confirmed_gpu_uuid === undefined
            ? null
            : String(row.confirmed_gpu_uuid),
        confirmed_gpu_model:
          row.confirmed_gpu_model === null || row.confirmed_gpu_model === undefined
            ? null
            : String(row.confirmed_gpu_model),
        requested_lane: isExecutionLane(row.requested_lane) ? row.requested_lane : null,
        executed_commit_date:
          row.executed_commit_date === null || row.executed_commit_date === undefined
            ? null
            : String(row.executed_commit_date),
        executed_worktree_state:
          row.executed_worktree_state === "clean" ||
          row.executed_worktree_state === "dirty" ||
          row.executed_worktree_state === "unknown"
            ? row.executed_worktree_state
            : null,
        executed_source_snapshot_sha256:
          row.executed_source_snapshot_sha256 === null ||
          row.executed_source_snapshot_sha256 === undefined
            ? null
            : String(row.executed_source_snapshot_sha256),
        executed_built_at_utc:
          row.executed_built_at_utc === null || row.executed_built_at_utc === undefined
            ? null
            : String(row.executed_built_at_utc),
        executed_product_version:
          row.executed_product_version === null || row.executed_product_version === undefined
            ? null
            : String(row.executed_product_version),
        resolved_lane: isExecutionLane(row.resolved_lane) ? row.resolved_lane : null,
        solver_engine:
          row.solver_engine === "fullmag" || row.solver_engine === "mumax3"
            ? (row.solver_engine as SolverEngineKind)
            : null,
        discretization:
          row.discretization === "fdm" ||
          row.discretization === "fdm_multilayer" ||
          row.discretization === "fem"
            ? (row.discretization as SolverDiscretization)
            : null,
        device:
          row.device === "cpu" || row.device === "gpu" ? (row.device as SolverDevice) : null,
        precision:
          row.precision === "single" || row.precision === "double"
            ? (row.precision as SolverPrecision)
            : null,
        requested_solver_spec:
          typeof row.requested_solver_spec_json === "string" && row.requested_solver_spec_json.trim()
            ? (JSON.parse(row.requested_solver_spec_json) as SolverExecutionSpec)
            : null,
        resolved_solver_spec:
          typeof row.resolved_solver_spec_json === "string" && row.resolved_solver_spec_json.trim()
            ? (JSON.parse(row.resolved_solver_spec_json) as ResolvedSolverSpec)
            : null,
        execution_status:
          typeof row.execution_status === "string"
            ? (row.execution_status as ExecutionStatusKind)
            : null,
        fidelity_status:
          typeof row.fidelity_status === "string"
            ? (row.fidelity_status as FidelityStatusKind)
            : null,
        fidelity_checks:
          typeof row.fidelity_checks_json === "string" && row.fidelity_checks_json.trim()
            ? (JSON.parse(row.fidelity_checks_json) as FidelityCheckRecord[])
            : [],
        physics_verdict:
          typeof row.physics_verdict === "string"
            ? (row.physics_verdict as PhysicsVerdictKind)
            : null,
        campaign_id:
          row.campaign_id === null || row.campaign_id === undefined
            ? null
            : String(row.campaign_id),
        campaign_node_id:
          row.campaign_node_id === null || row.campaign_node_id === undefined
            ? null
            : String(row.campaign_node_id),
        sweep_param_name:
          row.sweep_param_name === null || row.sweep_param_name === undefined
            ? null
            : String(row.sweep_param_name),
        sweep_param_value:
          row.sweep_param_value === null || row.sweep_param_value === undefined
            ? null
            : String(row.sweep_param_value),
        progress_pct:
          row.progress_pct === null || row.progress_pct === undefined
            ? null
            : Number(row.progress_pct),
        provenance_completeness:
          row.provenance_completeness === "verified" ||
          row.provenance_completeness === "incomplete_snapshot"
            ? row.provenance_completeness
            : "legacy",
        missing_provenance_fields:
          typeof row.missing_provenance_fields_json === "string" &&
          row.missing_provenance_fields_json.trim()
            ? (JSON.parse(row.missing_provenance_fields_json) as string[])
            : [],
        external_source:
          row.external_source === null || row.external_source === undefined
            ? null
            : String(row.external_source),
        external_run_id:
          row.external_run_id === null || row.external_run_id === undefined
            ? null
            : String(row.external_run_id),
        external_run_attempt:
          row.external_run_attempt === null || row.external_run_attempt === undefined
            ? null
            : Number(row.external_run_attempt),
        external_job_id:
          row.external_job_id === null || row.external_job_id === undefined
            ? null
            : String(row.external_job_id),
        external_job_url:
          row.external_job_url === null || row.external_job_url === undefined
            ? null
            : String(row.external_job_url),
        external_pr_number:
          row.external_pr_number === null || row.external_pr_number === undefined
            ? null
            : Number(row.external_pr_number),
        target_dirty: Boolean(row.target_dirty),
        provision_mode:
          row.provision_mode === null || row.provision_mode === undefined
            ? null
            : (String(row.provision_mode) as RunAttemptRecord["provision_mode"]),
        target_software_version:
          row.target_software_version === null ? null : String(row.target_software_version),
        target_execution_id:
          row.target_execution_id === null ? null : String(row.target_execution_id),
        status: row.status as RunAttemptRecord["status"],
        verdict: row.verdict === null ? null : (row.verdict as RunAttemptRecord["verdict"]),
        wait_reason: row.wait_reason === null ? null : String(row.wait_reason),
        claimed_by_worker_id:
          row.claimed_by_worker_id === null ? null : String(row.claimed_by_worker_id),
        lease_generation: Number(row.lease_generation),
        lease_expires_at: row.lease_expires_at === null ? null : String(row.lease_expires_at),
        cancel_requested: cancelRequestedAt !== null,
        cancel_requested_at: cancelRequestedAt,
        queued_at: String(row.queued_at),
        started_at: row.started_at === null ? null : String(row.started_at),
        finished_at: row.finished_at === null ? null : String(row.finished_at),
        solver_duration_ms:
          row.solver_duration_ms === null ? null : Number(row.solver_duration_ms),
        stages: stagesByAttempt.get(attemptId) ?? [],
        reservations: reservationsByAttempt.get(attemptId) ?? [],
        evidence: evidenceByAttempt.get(attemptId) ?? [],
        cases: casesByAttempt.get(attemptId) ?? [],
        telemetry: telemetryByAttempt.get(attemptId) ?? null,
        artifacts: artifactsByAttempt.get(attemptId) ?? [],
        functional_verdict:
          row.functional_verdict === null || row.functional_verdict === undefined
            ? null
            : String(row.functional_verdict),
        visual_hygiene:
          row.visual_hygiene === "clean" ||
          row.visual_hygiene === "warning" ||
          row.visual_hygiene === "failed" ||
          row.visual_hygiene === "not_applicable"
            ? (row.visual_hygiene as VisualHygieneVerdict)
            : null,
        guardian_summary:
          typeof row.guardian_summary_json === "string" && row.guardian_summary_json.trim()
            ? (JSON.parse(row.guardian_summary_json) as Record<string, unknown>)
            : null,
        stages_provenance:
          typeof row.stages_provenance_json === "string" && row.stages_provenance_json.trim()
            ? (JSON.parse(row.stages_provenance_json) as StageProvenanceRecord[])
            : null,
        fem_gpu_receipt:
          typeof row.fem_gpu_receipt_json === "string" && row.fem_gpu_receipt_json.trim()
            ? (JSON.parse(row.fem_gpu_receipt_json) as FemGpuExecutionReceiptV1)
            : null,
        result: parsedResult,
      };

      const runBucket = out.get(labRunId);
      if (runBucket) {
        runBucket.push(attemptRecord);
      } else {
        out.set(labRunId, [attemptRecord]);
      }
    }

    return out;
  }

  private hydrateRunsBatch(
    rows: readonly Record<string, unknown>[],
    view: "summary" | "full",
  ): LabRunRecord[] {
    if (rows.length === 0) return [];
    const runsMeta = rows.map((row) => ({
      lab_run_id: String(row.lab_run_id),
      cancel_requested_at:
        row.cancel_requested_at === null || row.cancel_requested_at === undefined
          ? null
          : String(row.cancel_requested_at),
    }));
    const attemptsByRun = this.hydrateAttemptsBatch(runsMeta, view);
    return rows.map((row) =>
      this.mapRun(row, attemptsByRun.get(String(row.lab_run_id)) ?? []),
    );
  }

  private hydrateRunsByIdsBatch(
    runIds: readonly string[],
    view: "summary" | "full",
  ): Map<string, LabRunRecord> {
    const out = new Map<string, LabRunRecord>();
    const uniqueIds = Array.from(
      new Set(runIds.map((id) => (typeof id === "string" ? id.trim() : "")).filter(Boolean)),
    );
    if (uniqueIds.length === 0) return out;
    const rows = this.queryInChunks(
      uniqueIds,
      (ph) => `SELECT * FROM lab_runs WHERE lab_run_id IN (${ph})`,
    );
    const hydrated = this.hydrateRunsBatch(rows, view);
    for (const run of hydrated) {
      out.set(run.lab_run_id, run);
    }
    return out;
  }

  private mapAttemptStage(row: Record<string, unknown>): AttemptStageRecord {
    return {
      stage_id: String(row.stage_id),
      attempt_id: String(row.attempt_id),
      stage_key: String(row.stage_key) as AttemptStageKey,
      title: String(row.title),
      position: Number(row.position),
      status: String(row.status) as AttemptStageStatus,
      summary: row.summary === null || row.summary === undefined ? null : String(row.summary),
      started_at: row.started_at === null || row.started_at === undefined ? null : String(row.started_at),
      finished_at: row.finished_at === null || row.finished_at === undefined ? null : String(row.finished_at),
      duration_ms:
        row.duration_ms === null || row.duration_ms === undefined ? null : Number(row.duration_ms),
      updated_at: String(row.updated_at),
    };
  }

  private mapRun(
    row: Record<string, unknown>,
    prehydratedAttempts?: RunAttemptRecord[],
  ): LabRunRecord {
    const labRunId = String(row.lab_run_id);
    const cancelRequestedAt =
      row.cancel_requested_at === null ? null : String(row.cancel_requested_at);
    return {
      lab_run_id: labRunId,
      trigger_source: row.trigger_source as RunTriggerSource,
      scenario_id: String(row.scenario_id),
      version_id: String(row.version_id),
      mode: row.mode as ScenarioMode,
      ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
      environment_id: String(row.environment_id),
      requested_profile: String(row.requested_profile),
      target_checkout:
        row.target_checkout === null || row.target_checkout === undefined
          ? null
          : String(row.target_checkout),
      target_commit:
        row.target_commit === null || row.target_commit === undefined
          ? null
          : String(row.target_commit),
      requested_commit_sha:
        row.requested_commit_sha === null || row.requested_commit_sha === undefined
          ? null
          : String(row.requested_commit_sha),
      executed_commit_sha:
        row.executed_commit_sha === null || row.executed_commit_sha === undefined
          ? null
          : String(row.executed_commit_sha),
      commit_mismatch: Boolean(Number(row.commit_mismatch ?? 0)),
      requested_target_kind: isTargetRefKind(row.requested_target_kind)
        ? row.requested_target_kind
        : null,
      requested_ref:
        row.requested_ref === null || row.requested_ref === undefined
          ? null
          : String(row.requested_ref),
      requested_node_id:
        row.requested_node_id === null || row.requested_node_id === undefined
          ? null
          : String(row.requested_node_id),
      allocated_node_id:
        row.allocated_node_id === null || row.allocated_node_id === undefined
          ? null
          : String(row.allocated_node_id),
      allocated_gpu_uuid:
        row.allocated_gpu_uuid === null || row.allocated_gpu_uuid === undefined
          ? null
          : String(row.allocated_gpu_uuid),
      allocated_gpu_model:
        row.allocated_gpu_model === null || row.allocated_gpu_model === undefined
          ? null
          : String(row.allocated_gpu_model),
      confirmed_gpu_uuid:
        row.confirmed_gpu_uuid === null || row.confirmed_gpu_uuid === undefined
          ? null
          : String(row.confirmed_gpu_uuid),
      confirmed_gpu_model:
        row.confirmed_gpu_model === null || row.confirmed_gpu_model === undefined
          ? null
          : String(row.confirmed_gpu_model),
      requested_lane: isExecutionLane(row.requested_lane) ? row.requested_lane : null,
      executed_commit_date:
        row.executed_commit_date === null || row.executed_commit_date === undefined
          ? null
          : String(row.executed_commit_date),
      executed_worktree_state:
        row.executed_worktree_state === "clean" ||
        row.executed_worktree_state === "dirty" ||
        row.executed_worktree_state === "unknown"
          ? row.executed_worktree_state
          : null,
      executed_source_snapshot_sha256:
        row.executed_source_snapshot_sha256 === null ||
        row.executed_source_snapshot_sha256 === undefined
          ? null
          : String(row.executed_source_snapshot_sha256),
      executed_built_at_utc:
        row.executed_built_at_utc === null || row.executed_built_at_utc === undefined
          ? null
          : String(row.executed_built_at_utc),
      executed_product_version:
        row.executed_product_version === null || row.executed_product_version === undefined
          ? null
          : String(row.executed_product_version),
      resolved_lane: isExecutionLane(row.resolved_lane) ? row.resolved_lane : null,
      solver_engine:
        row.solver_engine === "fullmag" || row.solver_engine === "mumax3"
          ? (row.solver_engine as SolverEngineKind)
          : null,
      discretization:
        row.discretization === "fdm" ||
        row.discretization === "fdm_multilayer" ||
        row.discretization === "fem"
          ? (row.discretization as SolverDiscretization)
          : null,
      device:
        row.device === "cpu" || row.device === "gpu" ? (row.device as SolverDevice) : null,
      precision:
        row.precision === "single" || row.precision === "double"
          ? (row.precision as SolverPrecision)
          : null,
      requested_solver_spec:
        typeof row.requested_solver_spec_json === "string" && row.requested_solver_spec_json.trim()
          ? (JSON.parse(row.requested_solver_spec_json) as SolverExecutionSpec)
          : null,
      resolved_solver_spec:
        typeof row.resolved_solver_spec_json === "string" && row.resolved_solver_spec_json.trim()
          ? (JSON.parse(row.resolved_solver_spec_json) as ResolvedSolverSpec)
          : null,
      execution_status:
        typeof row.execution_status === "string"
          ? (row.execution_status as ExecutionStatusKind)
          : null,
      fidelity_status:
        typeof row.fidelity_status === "string"
          ? (row.fidelity_status as FidelityStatusKind)
          : null,
      fidelity_checks:
        typeof row.fidelity_checks_json === "string" && row.fidelity_checks_json.trim()
          ? (JSON.parse(row.fidelity_checks_json) as FidelityCheckRecord[])
          : [],
      physics_verdict:
        typeof row.physics_verdict === "string"
          ? (row.physics_verdict as PhysicsVerdictKind)
          : null,
      campaign_id:
        row.campaign_id === null || row.campaign_id === undefined
          ? null
          : String(row.campaign_id),
      campaign_node_id:
        row.campaign_node_id === null || row.campaign_node_id === undefined
          ? null
          : String(row.campaign_node_id),
      sweep_param_name:
        row.sweep_param_name === null || row.sweep_param_name === undefined
          ? null
          : String(row.sweep_param_name),
      sweep_param_value:
        row.sweep_param_value === null || row.sweep_param_value === undefined
          ? null
          : String(row.sweep_param_value),
      progress_pct:
        row.progress_pct === null || row.progress_pct === undefined
          ? null
          : Number(row.progress_pct),
      provenance_completeness:
        row.provenance_completeness === "verified" ||
        row.provenance_completeness === "incomplete_snapshot"
          ? row.provenance_completeness
          : "legacy",
      missing_provenance_fields:
        typeof row.missing_provenance_fields_json === "string" &&
        row.missing_provenance_fields_json.trim()
          ? (JSON.parse(row.missing_provenance_fields_json) as string[])
          : [],
      external_source:
        row.external_source === null || row.external_source === undefined
          ? null
          : String(row.external_source),
      external_run_id:
        row.external_run_id === null || row.external_run_id === undefined
          ? null
          : String(row.external_run_id),
      external_run_attempt:
        row.external_run_attempt === null || row.external_run_attempt === undefined
          ? null
          : Number(row.external_run_attempt),
      external_job_id:
        row.external_job_id === null || row.external_job_id === undefined
          ? null
          : String(row.external_job_id),
      external_job_url:
        row.external_job_url === null || row.external_job_url === undefined
          ? null
          : String(row.external_job_url),
      external_pr_number:
        row.external_pr_number === null || row.external_pr_number === undefined
          ? null
          : Number(row.external_pr_number),
      target_dirty: Boolean(Number(row.target_dirty ?? 0)),
      validation_key:
        row.validation_key === null || row.validation_key === undefined
          ? null
          : String(row.validation_key),
      machine_id:
        row.machine_id === null || row.machine_id === undefined
          ? null
          : String(row.machine_id),
      triggered_by_user_id:
        row.triggered_by_user_id === null || row.triggered_by_user_id === undefined
          ? null
          : String(row.triggered_by_user_id),
      github_issue_number:
        row.github_issue_number === null || row.github_issue_number === undefined
          ? null
          : Number(row.github_issue_number),
      github_issue_url:
        row.github_issue_url === null || row.github_issue_url === undefined
          ? null
          : String(row.github_issue_url),
      provision_mode:
        row.provision_mode === null || row.provision_mode === undefined
          ? null
          : (String(row.provision_mode) as LabRunRecord["provision_mode"]),
      status: row.status as LabRunRecord["status"],
      verdict: row.verdict === null ? null : (row.verdict as LabRunRecord["verdict"]),
      idempotency_key: row.idempotency_key === null ? null : String(row.idempotency_key),
      requested_by: String(row.requested_by),
      cancel_requested_at: cancelRequestedAt,
      functional_verdict:
        row.functional_verdict === null || row.functional_verdict === undefined
          ? null
          : String(row.functional_verdict),
      visual_hygiene:
        row.visual_hygiene === "clean" ||
        row.visual_hygiene === "warning" ||
        row.visual_hygiene === "failed" ||
        row.visual_hygiene === "not_applicable"
          ? (row.visual_hygiene as VisualHygieneVerdict)
          : null,
      guardian_summary:
        typeof row.guardian_summary_json === "string" && row.guardian_summary_json.trim()
          ? (JSON.parse(row.guardian_summary_json) as Record<string, unknown>)
          : null,
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
      attempts: prehydratedAttempts ?? this.hydrateAttemptsForRun(labRunId, cancelRequestedAt),
    };
  }

  enqueueRun(input: EnqueueRunInput): EnqueueRunResult {
    const scenarioId = typeof input.scenario_id === "string" ? input.scenario_id.trim() : "";
    if (!scenarioId) {
      throw new ValidationError("Pole scenario_id jest wymagane.", [
        { field: "scenario_id", code: "INVALID_SCENARIO_ID", message: "Podaj scenario_id." },
      ]);
    }

    const rawVersionId =
      typeof input.version_id === "string" && input.version_id.trim().length > 0
        ? input.version_id.trim()
        : null;
    const rawEnvironmentId =
      typeof input.environment_id === "string" && input.environment_id.trim().length > 0
        ? input.environment_id.trim()
        : null;
    const rawRequestedProfile =
      typeof input.requested_profile === "string" && input.requested_profile.trim().length > 0
        ? input.requested_profile.trim()
        : null;
    const rawTargetCheckout =
      typeof input.target_checkout === "string" && input.target_checkout.trim().length > 0
        ? input.target_checkout.trim()
        : null;
    const rawTargetCommit =
      typeof input.target_commit === "string" && input.target_commit.trim().length > 0
        ? input.target_commit.trim().toLowerCase()
        : null;
    const requestedTargetKind: TargetRefKind | null = isTargetRefKind(input.requested_target_kind)
      ? input.requested_target_kind
      : null;
    const requestedRef =
      typeof input.requested_ref === "string" && input.requested_ref.trim().length > 0
        ? input.requested_ref.trim()
        : null;
    const requestedNodeId =
      typeof input.requested_node_id === "string" && input.requested_node_id.trim().length > 0
        ? input.requested_node_id.trim()
        : null;
    const rawRequestedLane: ExecutionLane | null = isExecutionLane(input.requested_lane)
      ? input.requested_lane
      : null;
    const requestedSolverSpec: SolverExecutionSpec | null = input.requested_solver_spec ?? null;
    if (requestedSolverSpec) {
      const legality = checkSolverSpecLegality(requestedSolverSpec);
      if (!legality.supported) {
        throw new ValidationError(`Kombinacja solvera zablokowana przez planner: ${legality.reason}`, [
          {
            field: "requested_solver_spec",
            code: "UNSUPPORTED_SOLVER_COMBINATION",
            message: legality.reason,
          },
        ]);
      }
    }
    const campaignId =
      typeof input.campaign_id === "string" && input.campaign_id.trim().length > 0
        ? input.campaign_id.trim()
        : null;
    const campaignNodeId =
      typeof input.campaign_node_id === "string" && input.campaign_node_id.trim().length > 0
        ? input.campaign_node_id.trim()
        : null;
    const sweepParamName =
      typeof input.sweep_param_name === "string" && input.sweep_param_name.trim().length > 0
        ? input.sweep_param_name.trim()
        : (requestedSolverSpec?.sweep_param_name ?? null);
    const sweepParamValue =
      typeof input.sweep_param_value === "string" && input.sweep_param_value.trim().length > 0
        ? input.sweep_param_value.trim()
        : (requestedSolverSpec?.sweep_param_value ?? null);
    const targetDirty = Boolean(input.target_dirty);
    const forceRerun = Boolean(input.force_rerun);
    const machineId =
      typeof input.machine_id === "string" && input.machine_id.trim().length > 0
        ? input.machine_id.trim()
        : requestedNodeId;
    const triggeredByUserId =
      typeof input.triggered_by_user_id === "string" && input.triggered_by_user_id.trim().length > 0
        ? input.triggered_by_user_id.trim()
        : null;
    const rawProvisionMode =
      input.provision_mode === "reuse_or_build" ||
      input.provision_mode === "rebuild" ||
      input.provision_mode === "none"
        ? input.provision_mode
        : null;
    const triggerSource: RunTriggerSource = input.trigger_source ?? "portal";
    const requestedBy =
      typeof input.requested_by === "string" && input.requested_by.trim().length > 0
        ? input.requested_by.trim()
        : "operator";
    const key =
      typeof input.idempotency_key === "string" && input.idempotency_key.trim().length > 0
        ? input.idempotency_key.trim()
        : null;

    // Hash the normalized raw request BEFORE resolving mutable defaults (active/latest version, default env).
    const payloadHash = sha256Json({
      scenario_id: scenarioId,
      version_id: rawVersionId,
      environment_id: rawEnvironmentId,
      requested_profile: rawRequestedProfile,
      ...(rawTargetCheckout ? { target_checkout: rawTargetCheckout } : {}),
      ...(rawTargetCommit ? { target_commit: rawTargetCommit } : {}),
      ...(requestedTargetKind ? { requested_target_kind: requestedTargetKind } : {}),
      ...(requestedRef ? { requested_ref: requestedRef } : {}),
      ...(requestedNodeId ? { requested_node_id: requestedNodeId } : {}),
      ...(rawRequestedLane ? { requested_lane: rawRequestedLane } : {}),
      ...(requestedSolverSpec ? { requested_solver_spec: requestedSolverSpec } : {}),
      ...(campaignId ? { campaign_id: campaignId } : {}),
      ...(campaignNodeId ? { campaign_node_id: campaignNodeId } : {}),
      ...(targetDirty ? { target_dirty: true } : {}),
      ...(forceRerun ? { force_rerun: true } : {}),
      ...(machineId ? { machine_id: machineId } : {}),
      ...(rawProvisionMode ? { provision_mode: rawProvisionMode } : {}),
      trigger_source: triggerSource,
      requested_by: requestedBy,
    });

    this.reconcileExpiredLeases();
    const outcome = this.runInTransaction(() => {
      if (key) {
        const existing = this.db
          .prepare("SELECT lab_run_id, request_payload_hash, status, target_dirty FROM lab_runs WHERE idempotency_key = ?")
          .get(key) as
          | { lab_run_id: string; request_payload_hash: string | null; status: string; target_dirty: number }
          | undefined;
        if (existing) {
          if (existing.request_payload_hash !== payloadHash) {
            throw new ConflictError(
              "Powtórzony klucz idempotencji z inną treścią żądania RUN.",
              "IDEMPOTENCY_CONFLICT",
            );
          }
          const replayStatus: RunDedupStatus =
            existing.status === "queued" || existing.status === "running"
              ? "in_progress"
              : existing.target_dirty
                ? "executed"
                : "cache_hit";
          return { labRunId: existing.lab_run_id, reused: true, dedupStatus: replayStatus };
        }
      }

      const scenario = this.getScenario(scenarioId);
      if (!scenario) {
        throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
      }

      const pinnedVersionId =
        rawVersionId ?? scenario.active_version_id ?? scenario.latest_version_id;
      const version = this.getVersion(pinnedVersionId);
      if (!version || version.scenario_id !== scenario.scenario_id) {
        throw new NotFoundError(
          `Wersja '${pinnedVersionId}' nie należy do scenariusza '${scenario.scenario_id}'.`,
        );
      }

      // Verify before accepting a retry and again when serving the attempt.
      if (!campaignId) this.findRetryScript(version, requestedSolverSpec);

      const requestedLane: ExecutionLane | null =
        rawRequestedLane ??
        (requestedSolverSpec ? solverSpecToLane(requestedSolverSpec) : null) ??
        version.requested_lane ??
        null;
      const requestedProfile =
        rawRequestedProfile ??
        (requestedSolverSpec ? solverSpecToProfileKey(requestedSolverSpec) : null) ??
        version.profile;
      const isMumaxOracle = requestedSolverSpec?.engine === "mumax3";
      const needsGpu =
        isMumaxOracle ||
        requestedSolverSpec?.device === "gpu" ||
        profileRequiresGpu(requestedProfile) ||
        requestedLane === "fdm_gpu" ||
        requestedLane === "fem_gpu";
      const envs = this.listEnvironments();

      const envSatisfiesCapabilities = (env: EnvironmentRecord): boolean => {
        if (!env.supported_modes.includes(version.mode)) return false;
        if (isMumaxOracle) {
          return (
            env.capabilities.includes("mumax3") &&
            env.hardware_profile.gpu_available === true &&
            env.capabilities.includes("gpu")
          );
        }
        if (needsGpu) {
          return env.hardware_profile.gpu_available === true && env.capabilities.includes("gpu");
        }
        return true;
      };

      const effectiveRawEnvId =
        rawEnvironmentId ??
        (requestedSolverSpec ? solverSpecToEnvironmentId(requestedSolverSpec) : null);

      let resolvedEnv: EnvironmentRecord | undefined;
      if (effectiveRawEnvId) {
        resolvedEnv = envs.find((e) => e.environment_id === effectiveRawEnvId);
        if (!resolvedEnv && rawEnvironmentId) {
          throw new ValidationError("Brak zarejestrowanego środowiska dla wybranego scenariusza.", [
            {
              field: "environment_id",
              code: "ENVIRONMENT_NOT_FOUND",
              message: `Środowisko '${rawEnvironmentId}' nie istnieje.`,
            },
          ]);
        }
        if (resolvedEnv) {
          if (!resolvedEnv.supported_modes.includes(version.mode)) {
            throw new ValidationError(
              `Środowisko '${resolvedEnv.environment_id}' nie obsługuje trybu '${version.mode}'.`,
              [
                {
                  field: "environment_id",
                  code: "ENVIRONMENT_MODE_MISMATCH",
                  message: `Środowisko '${resolvedEnv.environment_id}' obsługuje tryby: ${resolvedEnv.supported_modes.join(", ")}.`,
                },
              ],
            );
          }
          if (needsGpu && !envSatisfiesCapabilities(resolvedEnv)) {
            throw new ValidationError(
              `Profil GPU '${requestedProfile}' nie może zostać przypisany do środowiska CPU '${resolvedEnv.environment_id}' (brak cichego fallbacku CPU).`,
              [
                {
                  field: "environment_id",
                  code: "ENVIRONMENT_CAPABILITY_MISMATCH",
                  message: `Środowisko '${resolvedEnv.environment_id}' nie udostępnia wymaganego zasobu GPU.`,
                },
              ],
            );
          }
          if (!requestedSolverSpec && !isMumaxOracle && rawEnvironmentId) {
            const registeredTargetOwner = envs.find(
              (e) =>
                e.supported_modes.includes(version.mode) &&
                e.target_key === version.target &&
                envSatisfiesCapabilities(e),
            );
            if (registeredTargetOwner && resolvedEnv.target_key !== version.target) {
              throw new ValidationError(
                `Scenariusz '${scenario.scenario_id}' wymaga celu '${version.target}' (środowisko '${registeredTargetOwner.environment_id}'), nie '${resolvedEnv.environment_id}' (cel '${resolvedEnv.target_key}').`,
                [
                  {
                    field: "environment_id",
                    code: "ENVIRONMENT_TARGET_MISMATCH",
                    message: `Wybierz środowisko '${registeredTargetOwner.environment_id}' dla celu '${version.target}'.`,
                  },
                ],
              );
            }
          }
        }
      }
      if (!resolvedEnv) {
        const compatible = envs.filter(envSatisfiesCapabilities);
        // Exact target_key ownership MUST take precedence over generic checkout-provisioner matching
        // (e.g. `fullmag-repo-unit` -> `env-fullmag-repo-unit`, not `env-fullmag-solver`).
        resolvedEnv =
          (isMumaxOracle
            ? compatible.find((e) => e.status === "online" && e.environment_id === "env-mumax3-oracle")
            : undefined) ??
          compatible.find((e) => e.status === "online" && e.target_key === version.target) ??
          (rawTargetCheckout
            ? compatible.find(
                (e) => e.status === "online" && e.capabilities.includes("fullmag-checkout-provision"),
              )
            : undefined) ??
          compatible.find((e) => e.status === "online" && e.default_profile === requestedProfile) ??
          compatible.find(
            (e) => e.status === "online" && !e.capabilities.includes("fullmag-checkout-provision"),
          ) ??
          compatible.find((e) => e.status === "online") ??
          compatible[0];

        if (!resolvedEnv) {
          throw new ValidationError(
            needsGpu
              ? `Brak środowiska z obsługą GPU dla profilu '${requestedProfile}' (brak cichego fallbacku CPU).`
              : "Brak zarejestrowanego środowiska dla wybranego scenariusza.",
            [
              {
                field: "environment_id",
                code: needsGpu ? "ENVIRONMENT_CAPABILITY_MISMATCH" : "ENVIRONMENT_NOT_FOUND",
                message: needsGpu
                  ? `Żadne środowisko nie spełnia wymagań profilu GPU '${requestedProfile}'.`
                  : "Wskaż poprawne środowisko obsługujące tryb scenariusza.",
              },
            ],
          );
        }
      }

      const initialWaitReason =
        resolvedEnv.status !== "online"
          ? `Środowisko ${resolvedEnv.environment_id} jest niedostępne (${resolvedEnv.status})`
          : isMumaxOracle
            ? "Oczekuje na dostępnego wykonawcę z obsługą MuMax3 Oracle (CUDA GPU)"
            : needsGpu
              ? `Oczekuje na dostępnego wykonawcę z obsługą GPU (${requestedProfile})`
              : "Oczekuje na dostępnego wykonawcę";

      if (requestedNodeId?.startsWith("microlab-") &&
          (isMumaxOracle || version.mode !== "solver_headless" || targetDirty ||
           rawProvisionMode === "rebuild" ||
           !["env-fullmag-solver", "env-fullmag-solver-gpu"].includes(resolvedEnv.environment_id))) {
        throw new ValidationError("MicroLab obsługuje tylko solver Fullmaga z gotowego obrazu PCSS.");
      }

      // Independent MuMax3 Oracle cache lookup (independent of Fullmag commit SHA)
      if (
        isMumaxOracle &&
        !forceRerun &&
        requestedSolverSpec?.oracle_cache_policy !== "force_rerun"
      ) {
        let oracleScriptSha = requestedSolverSpec?.effective_script_sha256 ?? null;
        if (!oracleScriptSha) {
          const scriptPath = requestedSolverSpec?.script_path || "reference.mx3";
          try {
            const campaignFile =
              input.campaign_id && input.campaign_id.trim().length > 0
                ? this.readCampaignScriptFile(input.campaign_id.trim(), scriptPath)
                : null;
            const fileRec =
              campaignFile ?? this.readVersionPackageFile(version.version_id, scriptPath);
            if (fileRec) oracleScriptSha = fileRec.sha256;
          } catch {
            oracleScriptSha = null;
          }
        }
        if (oracleScriptSha) {
          const baselineFields = version.manifest.assertions
            .filter((rule): rule is ParityCloseAssertion => rule.kind === "parity.close" && rule.baseline.source === "oracle_mumax3")
            .map(rule => rule.baseline.field);
          if (hasEnergyRatioAssertion(version.manifest.assertions)) baselineFields.push("energy_ratio_R");
          const oracleHit = this.lookupOracleCache({
            scriptSha256: oracleScriptSha,
            epilogueVersion: CANONICAL_MUMAX3_EPILOGUE_VERSION,
            requiredFields: baselineFields,
          });
          if (oracleHit) {
            return {
              labRunId: oracleHit.lab_run_id,
              reused: true,
              dedupStatus: "cache_hit" as RunDedupStatus,
            };
          }
        }
      }

      const solverSpecHash = requestedSolverSpec
        ? canonicalSolverSpecHash(requestedSolverSpec)
        : null;

      // A local result cannot satisfy an explicit PCSS dispatch or vice versa.
      const validationKey = isMumaxOracle || requestedNodeId?.startsWith("microlab-")
        ? null
        : computeValidationKey({
            commitSha: rawTargetCommit,
            targetDirty,
            scenarioId: scenario.scenario_id,
            packageSha256: version.package_sha256,
            requestedProfile,
            environmentId: resolvedEnv.environment_id,
            requestedLane,
            solverSpecHash,
          });

      if (validationKey && !forceRerun) {
        const certifiedHit = this.db
          .prepare(certifiedRunSql)
          .get(validationKey) as { lab_run_id: string } | undefined;
        if (certifiedHit) {
          return {
            labRunId: certifiedHit.lab_run_id,
            reused: true,
            dedupStatus: "cache_hit" as RunDedupStatus,
          };
        }

        const inflightHit = this.db
          .prepare(
            `SELECT lab_run_id FROM lab_runs
             WHERE validation_key = ? AND status IN ('queued', 'running')
             ORDER BY created_at DESC LIMIT 1`,
          )
          .get(validationKey) as { lab_run_id: string } | undefined;
        if (inflightHit) {
          return {
            labRunId: inflightHit.lab_run_id,
            reused: true,
            dedupStatus: "in_progress" as RunDedupStatus,
          };
        }
      }

      const now = nowIso();
      const labRunId = `run_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      const attemptId = `att_${randomUUID().replace(/-/g, "").slice(0, 12)}`;

      const solverEngine = requestedSolverSpec?.engine ?? null;
      const solverDiscretization = requestedSolverSpec?.discretization ?? null;
      const solverDevice = requestedSolverSpec?.device ?? null;
      const solverPrecision = requestedSolverSpec?.precision ?? null;
      const requestedSolverSpecJson = requestedSolverSpec
        ? JSON.stringify(requestedSolverSpec)
        : null;

      this.db
        .prepare(
          `INSERT INTO lab_runs (
            lab_run_id, trigger_source, scenario_id, version_id, mode, ui_scope,
            environment_id, requested_profile, target_checkout, target_commit,
            requested_commit_sha, executed_commit_sha, commit_mismatch,
            requested_target_kind, requested_ref, requested_node_id, requested_lane,
            solver_engine, discretization, device, precision,
            requested_solver_spec_json, campaign_id, campaign_node_id,
            sweep_param_name, sweep_param_value, progress_pct,
            target_dirty, validation_key, machine_id, triggered_by_user_id,
            provision_mode, status, verdict, idempotency_key,
            request_payload_hash, requested_by, cancel_requested_at, created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, 0, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?, ?, ?, 'queued', NULL, ?, ?, ?, NULL, ?, ?)`,
        )
        .run(
          labRunId,
          triggerSource,
          scenario.scenario_id,
          version.version_id,
          version.mode,
          version.ui_scope,
          resolvedEnv.environment_id,
          requestedProfile,
          rawTargetCheckout,
          rawTargetCommit,
          rawTargetCommit,
          requestedTargetKind,
          requestedRef,
          requestedNodeId,
          requestedLane,
          solverEngine,
          solverDiscretization,
          solverDevice,
          solverPrecision,
          requestedSolverSpecJson,
          campaignId,
          campaignNodeId,
          sweepParamName,
          sweepParamValue,
          targetDirty ? 1 : 0,
          validationKey,
          machineId,
          triggeredByUserId,
          rawProvisionMode,
          key,
          payloadHash,
          requestedBy,
          now,
          now,
        );

      this.db
        .prepare(
          `INSERT INTO run_attempts (
            attempt_id, lab_run_id, attempt_number, scenario_id, version_id,
            mode, ui_scope, environment_id, requested_profile,
            target_checkout, target_commit, requested_commit_sha, executed_commit_sha, commit_mismatch,
            requested_target_kind, requested_ref, requested_node_id, requested_lane,
            solver_engine, discretization, device, precision,
            requested_solver_spec_json, campaign_id, campaign_node_id,
            sweep_param_name, sweep_param_value, progress_pct,
            target_dirty, provision_mode,
            status, wait_reason, lease_generation, queued_at, created_at, updated_at
          ) VALUES (?, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, 0, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, 'queued', ?, 0, ?, ?, ?)`,
        )
        .run(
          attemptId,
          labRunId,
          scenario.scenario_id,
          version.version_id,
          version.mode,
          version.ui_scope,
          resolvedEnv.environment_id,
          requestedProfile,
          rawTargetCheckout,
          rawTargetCommit,
          rawTargetCommit,
          requestedTargetKind,
          requestedRef,
          requestedNodeId,
          requestedLane,
          solverEngine,
          solverDiscretization,
          solverDevice,
          solverPrecision,
          requestedSolverSpecJson,
          campaignId,
          campaignNodeId,
          sweepParamName,
          sweepParamValue,
          targetDirty ? 1 : 0,
          rawProvisionMode,
          initialWaitReason,
          now,
          now,
          now,
        );

      const defaultStages: Array<{ key: AttemptStageKey; title: string; position: number }> = [
        {
          key: "checkout_build",
          title: rawTargetCheckout
            ? `Przygotowanie checkoutu (${rawTargetCheckout}) i budowanie kontenera`
            : "Przygotowanie środowiska i kontenera celu",
          position: 1,
        },
        {
          key: "readiness",
          title: "Gotowość celu i healthcheck",
          position: 2,
        },
        {
          key: "execution",
          title:
            version.mode === "ui"
              ? "Wykonanie testu UI (Playwright Chromium)"
              : "Wykonanie testu solverowego (Python)",
          position: 3,
        },
        {
          key: "verification",
          title: "Weryfikacja portalu i certyfikacja wyniku",
          position: 4,
        },
      ];
      const stageStmt = this.db.prepare(
        `INSERT INTO attempt_stages (
          stage_id, attempt_id, stage_key, title, position, status, summary,
          started_at, finished_at, duration_ms, updated_at
        ) VALUES (?, ?, ?, ?, ?, 'pending', NULL, NULL, NULL, NULL, ?)`,
      );
      for (const st of defaultStages) {
        stageStmt.run(
          `stg_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
          attemptId,
          st.key,
          st.title,
          st.position,
          now,
        );
      }

      this.db
        .prepare(
          `INSERT INTO attempt_logs (attempt_id, stage_key, stream, line, created_at)
           VALUES (?, 'checkout_build', 'system', ?, ?)`,
        )
        .run(
          attemptId,
          `Zlecono wykonanie ${labRunId} (${version.version_id}) w środowisku ${resolvedEnv.environment_id}${rawTargetCheckout ? ` [checkout: ${rawTargetCheckout}]` : ""}. ${initialWaitReason}.`,
          now,
        );

      this.appendEventInternal({
        lab_run_id: labRunId,
        attempt_id: attemptId,
        level: "info",
        source: "portal",
        event_type: "run.queued",
        message: `Dodano próbę ${attemptId} (${version.version_id}) do trwałej kolejki w środowisku ${resolvedEnv.environment_id}.`,
        payload: {
          scenario_id: scenario.scenario_id,
          version_id: version.version_id,
          mode: version.mode,
          ui_scope: version.ui_scope,
          environment_id: resolvedEnv.environment_id,
          requested_profile: requestedProfile,
          required_resources: requiredResourcesForExecution(version.mode, version.ui_scope),
        },
      });

      return { labRunId, reused: false, dedupStatus: "executed" as RunDedupStatus };
    });

    const run = this.getRun(outcome.labRunId);
    if (!run) {
      throw new Error("Failed to read newly queued run.");
    }
    if (!outcome.reused) {
      this.emitStream("run.updated", { run }, { lab_run_id: run.lab_run_id });
    }
    return { run, reused: outcome.reused, dedup_status: outcome.dedupStatus };
  }

  listRuns(filter: { mode?: string | null; status?: string | null; limit?: number | null } = {}): LabRunRecord[] {
    this.reconcileExpiredLeases();
    const clauses: string[] = [];
    const params: (string | number)[] = [];
    if (filter.mode) {
      if (!isScenarioMode(filter.mode)) {
        throw new ValidationError("Nieprawidłowy filtr mode.");
      }
      clauses.push("mode = ?");
      params.push(filter.mode);
    }
    if (filter.status) {
      clauses.push("status = ?");
      params.push(filter.status);
    }
    const where = clauses.length > 0 ? `WHERE ${clauses.join(" AND ")}` : "";
    const limitSql =
      typeof filter.limit === "number" && Number.isFinite(filter.limit) && filter.limit > 0
        ? " LIMIT ?"
        : "";
    if (limitSql) {
      params.push(Math.floor(filter.limit!));
    }
    const rows = this.db
      .prepare(`SELECT * FROM lab_runs ${where} ORDER BY created_at DESC, lab_run_id DESC${limitSql}`)
      .all(...params) as Record<string, unknown>[];
    return this.hydrateRunsBatch(rows, "full");
  }

  listRunsPage(options?: {
    limit?: number;
    cursor?: string | null;
    query?: string | null;
    scenario_id?: string | null;
    version_id?: string | null;
    campaign_id?: string | null;
    status?: string | null;
    mode?: string | null;
    view?: "summary" | "full";
  }): PaginatedRunsResponse {
    const safeLimit =
      typeof options?.limit === "number" && Number.isFinite(options.limit)
        ? Math.max(1, Math.min(200, Math.floor(options.limit)))
        : 50;
    const view: "summary" | "full" = options?.view === "full" ? "full" : "summary";
    if (view === "full") {
      this.reconcileExpiredLeases();
    }

    const clauses: string[] = [];
    const params: (string | number)[] = [];

    const scenarioId = options?.scenario_id?.trim() || "";
    if (scenarioId) {
      clauses.push("scenario_id = ?");
      params.push(scenarioId);
    }
    const versionId = options?.version_id?.trim();
    if (versionId) {
      clauses.push("version_id = ?");
      params.push(versionId);
    }
    const query = options?.query?.trim();
    if (query) {
      if (query.length > 200) throw new ValidationError("Wyszukiwany tekst może mieć najwyżej 200 znaków.");
      // Search literal identifiers and revisions before taking the page.
      const columns = ["lab_run_id", "scenario_id", "version_id", "environment_id", "target_commit", "executed_commit_sha"];
      clauses.push("(" + columns.map(column => "instr(lower(" + column + "), ?) > 0").join(" OR ") + ")");
      params.push(...columns.map(() => query.toLowerCase()));
    }
    const campaignId = options?.campaign_id?.trim() || "";
    if (campaignId) {
      clauses.push("campaign_id = ?");
      params.push(campaignId);
    }
    const status = options?.status?.trim() || "";
    if (status) {
      clauses.push("status = ?");
      params.push(status);
    }
    const mode = options?.mode?.trim() || "";
    if (mode) {
      if (!isScenarioMode(mode)) {
        throw new ValidationError("Nieprawidłowy filtr mode.");
      }
      clauses.push("mode = ?");
      params.push(mode);
    }

    const rawCursor = options?.cursor?.trim() || "";
    if (rawCursor) {
      const sepIdx = rawCursor.indexOf("|");
      if (sepIdx <= 0 || sepIdx === rawCursor.length - 1) {
        throw new ValidationError(
          "Nieprawidłowy kursor paginacji (oczekiwano '<created_at>|<lab_run_id>').",
        );
      }
      const cursorCreatedAt = rawCursor.slice(0, sepIdx);
      const cursorRunId = rawCursor.slice(sepIdx + 1);
      clauses.push("(created_at, lab_run_id) < (?, ?)");
      params.push(cursorCreatedAt, cursorRunId);
    }

    const where = clauses.length > 0 ? `WHERE ${clauses.join(" AND ")}` : "";
    const rows = this.db
      .prepare(
        `SELECT * FROM lab_runs ${where} ORDER BY created_at DESC, lab_run_id DESC LIMIT ?`,
      )
      .all(...params, safeLimit + 1) as Record<string, unknown>[];

    const hasMore = rows.length > safeLimit;
    const pageRows = hasMore ? rows.slice(0, safeLimit) : rows;
    const lastRow = pageRows[pageRows.length - 1];
    const nextCursor =
      hasMore && lastRow ? `${String(lastRow.created_at)}|${String(lastRow.lab_run_id)}` : null;

    return {
      runs: this.hydrateRunsBatch(pageRows, view),
      next_cursor: nextCursor,
      limit: safeLimit,
    };
  }

  listCompletedRunsForScenarioCommit(scenarioId: string, commitSha: string): LabRunRecord[] {
    const trimmedScenario = typeof scenarioId === "string" ? scenarioId.trim() : "";
    const trimmedSha = typeof commitSha === "string" ? commitSha.trim().toLowerCase() : "";
    if (!trimmedScenario || !trimmedSha) return [];
    const rows = this.db
      .prepare(
        `SELECT * FROM lab_runs
          WHERE scenario_id = ?
            AND status = 'completed'
            AND (executed_commit_sha = ? OR (executed_commit_sha IS NULL AND target_commit = ?))
          ORDER BY created_at DESC, lab_run_id DESC`,
      )
      .all(trimmedScenario, trimmedSha, trimmedSha) as Record<string, unknown>[];
    return this.hydrateRunsBatch(rows, "summary");
  }

  seedSyntheticRunsForBenchmark(scenarioId: string, count: number): void {
    const trimmedId = typeof scenarioId === "string" ? scenarioId.trim() : "";
    if (!trimmedId) {
      throw new ValidationError("Pole scenario_id jest wymagane.");
    }
    const safeCount = Math.max(0, Math.floor(count));
    if (safeCount === 0) return;

    const scenario = this.getScenario(trimmedId);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${trimmedId}'.`);
    }
    const versionId = scenario.active_version_id ?? scenario.latest_version_id;
    const version = this.getVersion(versionId);
    if (!version) {
      throw new NotFoundError(`Nie znaleziono wersji '${versionId}' scenariusza '${trimmedId}'.`);
    }
    const matchedEnv = this.listEnvironments().find((e) =>
      e.supported_modes.includes(version.mode),
    );
    const environmentId =
      matchedEnv?.environment_id ??
      (version.mode === "ui" ? "env-app-ui" : "env-solver-cpu");
    const resourceKind = version.mode === "ui" ? "browser_session" : "solver_compute";

    this.runInTransaction(() => {
      const insertRun = this.db.prepare(
        `INSERT INTO lab_runs (
          lab_run_id, trigger_source, scenario_id, version_id, mode, ui_scope,
          environment_id, requested_profile, status, verdict, requested_by, created_at, updated_at
        ) VALUES (?, 'portal', ?, ?, ?, ?, ?, ?, 'completed', 'passed', 'benchmark-seed', ?, ?)`,
      );
      const insertAttempt = this.db.prepare(
        `INSERT INTO run_attempts (
          attempt_id, lab_run_id, attempt_number, scenario_id, version_id, mode, ui_scope,
          environment_id, requested_profile, resolved_profile, target_execution_id,
          status, verdict, claimed_by_worker_id, lease_generation,
          queued_at, started_at, finished_at, solver_duration_ms, created_at, updated_at
        ) VALUES (?, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?, 'completed', 'passed', 'worker-bench', 1, ?, ?, ?, 42, ?, ?)`,
      );
      const insertReservation = this.db.prepare(
        `INSERT INTO resource_reservations (
          reservation_id, attempt_id, environment_id, resource_kind,
          lease_generation, holder_worker_id, status, acquired_at, expires_at, released_at
        ) VALUES (?, ?, ?, ?, 1, 'worker-bench', 'released', ?, ?, ?)`,
      );
      const insertTelemetry = this.db.prepare(
        `INSERT INTO attempt_telemetry_summary (
          attempt_id, target_execution_id, requested_profile, resolved_profile,
          telemetry_profile_version, telemetry_complete, missing_required_metrics_json,
          cpu_time_s, cpu_avg_pct, cpu_peak_pct, ram_peak_bytes, gpu_devices_json, recorded_at
        ) VALUES (?, ?, ?, ?, 'telemetry/v1', 1, '[]', 0.04, 25.0, 50.0, 33554432, '[]', ?)`,
      );
      const insertArtifact = this.db.prepare(
        `INSERT INTO attempt_artifacts (
          artifact_id, attempt_id, relative_path, content_type,
          size_bytes, sha256, producer, created_at
        ) VALUES (?, ?, ?, 'application/json', 32, ?, 'worker', ?)`,
      );

      const baseMs = Date.UTC(2026, 11, 1, 0, 0, 0);
      const dummySha = "0".repeat(64);
      for (let i = 0; i < safeCount; i += 1) {
        const pad = String(i + 1).padStart(6, "0");
        const labRunId = `run_bench_${scenario.scenario_id}_${pad}`;
        const attemptId = `att_bench_${scenario.scenario_id}_${pad}`;
        const reservationId = `res_bench_${scenario.scenario_id}_${pad}`;
        const execId = `bench-exec-${pad}`;
        // Pair timestamps so cursor tie-breaking (created_at = ? AND lab_run_id < ?) is exercised
        const createdAt = new Date(baseMs + Math.floor(i / 2) * 1000).toISOString();

        insertRun.run(
          labRunId,
          scenario.scenario_id,
          version.version_id,
          version.mode,
          version.ui_scope,
          environmentId,
          version.profile,
          createdAt,
          createdAt,
        );
        insertAttempt.run(
          attemptId,
          labRunId,
          scenario.scenario_id,
          version.version_id,
          version.mode,
          version.ui_scope,
          environmentId,
          version.profile,
          version.profile,
          execId,
          createdAt,
          createdAt,
          createdAt,
          createdAt,
          createdAt,
        );
        insertReservation.run(
          reservationId,
          attemptId,
          environmentId,
          resourceKind,
          createdAt,
          createdAt,
          createdAt,
        );
        insertTelemetry.run(
          attemptId,
          execId,
          version.profile,
          version.profile,
          createdAt,
        );
        if (i >= safeCount - 64) {
          insertArtifact.run(
            `art_bench_${scenario.scenario_id}_${pad}`,
            attemptId,
            "observables.json",
            dummySha,
            createdAt,
          );
        }
      }
    });
  }

  getRun(labRunId: string): LabRunRecord | null {
    this.reconcileExpiredLeases();
    const row = this.db
      .prepare("SELECT * FROM lab_runs WHERE lab_run_id = ?")
      .get(labRunId) as Record<string, unknown> | undefined;
    return row ? (this.hydrateRunsBatch([row], "full")[0] ?? null) : null;
  }

  getRunEvents(labRunId: string): AttemptEventRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM attempt_events WHERE lab_run_id = ? ORDER BY seq ASC")
      .all(labRunId) as Record<string, unknown>[];
    return rows.map((row) => ({
      event_id: String(row.event_id),
      lab_run_id: String(row.lab_run_id),
      attempt_id: row.attempt_id === null ? null : String(row.attempt_id),
      seq: Number(row.seq),
      level: row.level as AttemptEventRecord["level"],
      source: row.source as AttemptEventRecord["source"],
      event_type: String(row.event_type),
      message: String(row.message),
      payload: JSON.parse(String(row.payload_json)) as Record<string, unknown>,
      created_at: String(row.created_at),
    }));
  }

  listRecentEvents(limit = 50): AttemptEventRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM attempt_events ORDER BY created_at DESC, seq DESC LIMIT ?")
      .all(Math.max(1, Math.min(200, limit))) as Record<string, unknown>[];
    return rows.map((row) => ({
      event_id: String(row.event_id),
      lab_run_id: String(row.lab_run_id),
      attempt_id: row.attempt_id === null ? null : String(row.attempt_id),
      seq: Number(row.seq),
      level: row.level as AttemptEventRecord["level"],
      source: row.source as AttemptEventRecord["source"],
      event_type: String(row.event_type),
      message: String(row.message),
      payload: JSON.parse(String(row.payload_json)) as Record<string, unknown>,
      created_at: String(row.created_at),
    }));
  }

  cancelRun(labRunId: string, requestedBy = "operator"): LabRunRecord {
    this.runInTransaction(() => {
      const now = nowIso();
      this.transitionExpiredLeasesToReconciling(now);
      const runRow = this.db
        .prepare("SELECT * FROM lab_runs WHERE lab_run_id = ?")
        .get(labRunId) as Record<string, unknown> | undefined;
      if (!runRow) {
        throw new NotFoundError(`Nie znaleziono wykonania '${labRunId}'.`);
      }
      if (runRow.status === "completed" || runRow.status === "cancelled") {
        return;
      }

      const attempts = this.db
        .prepare("SELECT attempt_id, status FROM run_attempts WHERE lab_run_id = ?")
        .all(labRunId) as Array<{ attempt_id: string; status: string }>;

      const allQueued = attempts.every((a) => a.status === "queued");
      if (allQueued) {
        this.db
          .prepare(
            `UPDATE run_attempts
                SET status = 'cancelled', verdict = 'cancelled',
                    execution_status = 'cancelled', physics_verdict = 'not_evaluated',
                    wait_reason = NULL, finished_at = ?, updated_at = ?
              WHERE lab_run_id = ? AND status = 'queued'`,
          )
          .run(now, now, labRunId);
        this.db
          .prepare(
            `UPDATE lab_runs
                SET status = 'cancelled', verdict = 'cancelled',
                    execution_status = 'cancelled', physics_verdict = 'not_evaluated',
                    cancel_requested_at = ?, updated_at = ?
              WHERE lab_run_id = ?`,
          )
          .run(now, now, labRunId);
        this.appendEventInternal({
          lab_run_id: labRunId,
          attempt_id: attempts[0]?.attempt_id ?? null,
          level: "warn",
          source: "portal",
          event_type: "run.cancelled",
          message: `Anulowano oczekujące zlecenie ${labRunId} przez ${requestedBy}.`,
          payload: { requested_by: requestedBy },
        });
        this.reevaluatePendingParityForCampaignsInternal(labRunId, now, false);
      } else if (runRow.cancel_requested_at === null) {
        this.db
          .prepare(
            `UPDATE lab_runs
                SET cancel_requested_at = ?, updated_at = ?
              WHERE lab_run_id = ?`,
          )
          .run(now, now, labRunId);
        this.appendEventInternal({
          lab_run_id: labRunId,
          attempt_id: attempts[attempts.length - 1]?.attempt_id ?? null,
          level: "warn",
          source: "portal",
          event_type: "run.cancel_requested",
          message: `Zarejestrowano żądanie anulowania ${labRunId}; oczekiwanie na rozliczenie u wykonawcy.`,
          payload: { requested_by: requestedBy },
        });
      }
    });

    this.advancePipelineRunsForRun(labRunId);
    this.advanceSuiteRunsForRun(labRunId);
    this.refreshCampaignForRun(labRunId);

    const updated = this.getRun(labRunId);
    if (!updated) {
      throw new NotFoundError(`Nie znaleziono wykonania '${labRunId}'.`);
    }
    this.emitStream("run.updated", { run: updated }, { lab_run_id: updated.lab_run_id });
    return updated;
  }

  private validateWorkerModes(
    workerType: WorkerType,
    supportedModes?: readonly ScenarioMode[],
  ): ScenarioMode[] {
    const allowedMode: ScenarioMode =
      workerType === "runner-ui" ? "ui" : "solver_headless";
    if (!supportedModes || supportedModes.length === 0) {
      return [allowedMode];
    }
    for (const mode of supportedModes) {
      if (!isScenarioMode(mode) || mode !== allowedMode) {
        throw new ValidationError(
          `Wykonawca typu '${workerType}' może obsługiwać wyłącznie tryb '${allowedMode}'.`,
          [
            {
              field: "supported_modes",
              code: "WORKER_MODE_MISMATCH",
              message: `Niezgodny tryb '${String(mode)}' dla workera '${workerType}'.`,
            },
          ],
        );
      }
    }
    return [allowedMode];
  }

  registerWorker(input: WorkerRegisterInput): WorkerRegistrationRecord {
    const workerId = typeof input.worker_id === "string" ? input.worker_id.trim() : "";
    if (!workerId) {
      throw new ValidationError("worker_id jest wymagany.");
    }
    if (input.worker_type !== "runner-solver" && input.worker_type !== "runner-ui") {
      throw new ValidationError("worker_type musi mieć wartość 'runner-solver' albo 'runner-ui'.");
    }

    const modes = this.validateWorkerModes(input.worker_type, input.supported_modes);
    const capabilities = Array.isArray(input.capabilities) ? input.capabilities.map(String) : [];
    const environmentIds = Array.isArray(input.environment_ids)
      ? input.environment_ids.map(String)
      : [];
    const nodeId =
      typeof input.node_id === "string" && input.node_id.trim().length > 0
        ? input.node_id.trim()
        : null;
    const hasExplicitGpuDevices = Array.isArray(input.gpu_devices);
    const gpuDevicesJson = hasExplicitGpuDevices
      ? JSON.stringify(normalizeGpuDevices(input.gpu_devices))
      : null;
    const now = nowIso();

    this.runInTransaction(() => {
      const existing = this.db
        .prepare("SELECT worker_id, worker_type, gpu_devices_json FROM workers WHERE worker_id = ?")
        .get(workerId) as
        | { worker_id: string; worker_type: string; gpu_devices_json: string | null }
        | undefined;
      if (existing) {
        if (existing.worker_type !== input.worker_type) {
          throw new ConflictError(
            `Wykonawca '${workerId}' jest już zarejestrowany jako '${existing.worker_type}' i nie może zmienić typu na '${input.worker_type}'.`,
            "WORKER_TYPE_IMMUTABLE",
          );
        }
        const stillBusy = this.db
          .prepare(
            `SELECT 1 FROM resource_reservations
              WHERE holder_worker_id = ? AND status = 'active'
              LIMIT 1`,
          )
          .get(workerId);
        const nextGpuDevicesJson = hasExplicitGpuDevices
          ? gpuDevicesJson
          : existing.gpu_devices_json;
        this.db
          .prepare(
            `UPDATE workers
                SET supported_modes_json = ?, capabilities_json = ?,
                    environment_ids_json = ?, node_id = COALESCE(?, node_id),
                    gpu_devices_json = ?,
                    status = ?, last_heartbeat_at = ?
              WHERE worker_id = ?`,
          )
          .run(
            JSON.stringify(modes),
            JSON.stringify(capabilities),
            JSON.stringify(environmentIds),
            nodeId,
            nextGpuDevicesJson,
            stillBusy ? "busy" : "online",
            now,
            workerId,
          );
      } else {
        this.db
          .prepare(
            `INSERT INTO workers (
              worker_id, worker_type, node_id, supported_modes_json, capabilities_json,
              environment_ids_json, gpu_devices_json, status, last_heartbeat_at, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, 'online', ?, ?)`,
          )
          .run(
            workerId,
            input.worker_type,
            nodeId,
            JSON.stringify(modes),
            JSON.stringify(capabilities),
            JSON.stringify(environmentIds),
            gpuDevicesJson,
            now,
            now,
          );
      }
    });

    const found = this.listWorkers().find((w) => w.worker_id === workerId);
    if (!found) {
      throw new Error("Failed to register worker.");
    }
    return found;
  }

  listWorkers(): WorkerRegistrationRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM workers ORDER BY last_heartbeat_at DESC")
      .all() as Record<string, unknown>[];
    const staleThreshold = Date.now() - 60_000;
    return rows.map((row) => {
      const lastHb = String(row.last_heartbeat_at);
      const isOnline = Date.parse(lastHb) >= staleThreshold && row.status !== "offline";
      const gpuDevices = parseGpuDevicesJson(row.gpu_devices_json);
      return {
        worker_id: String(row.worker_id),
        worker_type: row.worker_type as WorkerType,
        node_id: row.node_id === null || row.node_id === undefined ? null : String(row.node_id),
        supported_modes: JSON.parse(String(row.supported_modes_json)) as ScenarioMode[],
        capabilities: JSON.parse(String(row.capabilities_json)) as string[],
        environment_ids: JSON.parse(String(row.environment_ids_json)) as string[],
        ...(gpuDevices !== null ? { gpu_devices: gpuDevices } : {}),
        status: isOnline ? (row.status as WorkerRegistrationRecord["status"]) : "offline",
        last_heartbeat_at: lastHb,
        created_at: String(row.created_at),
      };
    });
  }

  private reconcileExpiredLeases(): void {
    const now = nowIso();
    const hasExpiredRecorder = this.db
      .prepare(
        `SELECT 1 FROM ui_recorder_sessions
          WHERE status NOT IN ('closed', 'failed')
            AND lease_expires_at IS NOT NULL
            AND lease_expires_at <= ?
          LIMIT 1`,
      )
      .get(now);
    if (hasExpiredRecorder) {
      this.runInTransaction(() => {
        this.expireIdleUiRecorderSessionsInternal(now);
      });
    }
    const hasExpired = this.db
      .prepare(
        `SELECT 1 FROM run_attempts
          WHERE status IN ('claimed', 'running')
            AND lease_expires_at IS NOT NULL
            AND lease_expires_at < ?
          LIMIT 1`,
      )
      .get(now);
    if (!hasExpired) return;
    this.transitionExpiredLeasesToReconciling(now);
  }

  transitionExpiredLeasesToReconciling(referenceNowIso?: string): number {
    let now: string;
    if (referenceNowIso !== undefined) {
      const parsed = Date.parse(referenceNowIso);
      if (Number.isNaN(parsed)) {
        throw new ValidationError("Parametr nowIso musi być prawidłowym znacznikiem czasu ISO-8601.");
      }
      now = new Date(parsed).toISOString();
    } else {
      now = nowIso();
    }

    return this.runInTransaction(() => {
      const expired = this.db
        .prepare(
          `SELECT attempt_id, lab_run_id, claimed_by_worker_id, lease_generation
             FROM run_attempts
            WHERE status IN ('claimed', 'running')
              AND lease_expires_at IS NOT NULL
              AND lease_expires_at < ?`,
        )
        .all(now) as Array<{
        attempt_id: string;
        lab_run_id: string;
        claimed_by_worker_id: string | null;
        lease_generation: number;
      }>;

      for (const row of expired) {
        this.db
          .prepare(
            `UPDATE run_attempts
                SET status = 'reconciling',
                    wait_reason = 'Utracono kontakt z wykonawcą — wymagane uzgodnienie stanu próby',
                    updated_at = ?
              WHERE attempt_id = ?`,
          )
          .run(now, row.attempt_id);
        this.db
          .prepare("UPDATE lab_runs SET status = 'reconciling', updated_at = ? WHERE lab_run_id = ?")
          .run(now, row.lab_run_id);
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'held_reconciling'
              WHERE attempt_id = ? AND status = 'active'`,
          )
          .run(row.attempt_id);
        this.appendEventInternal({
          lab_run_id: row.lab_run_id,
          attempt_id: row.attempt_id,
          level: "warn",
          source: "portal",
          event_type: "attempt.reconciling",
          message: `Wygasła dzierżawa próby ${row.attempt_id} (worker ${row.claimed_by_worker_id ?? "unknown"}, gen ${row.lease_generation}). Rezerwacja zasobu utrzymana do uzgodnienia.`,
          payload: {
            worker_id: row.claimed_by_worker_id,
            lease_generation: row.lease_generation,
          },
        });
      }

      return expired.length;
    });
  }

  claimNextAttempt(request: WorkerClaimRequest): WorkerClaimAssignment | null {
    const workerId = typeof request.worker_id === "string" ? request.worker_id.trim() : "";
    if (!workerId) {
      throw new ValidationError("worker_id jest wymagany.");
    }
    if (request.worker_type !== "runner-solver" && request.worker_type !== "runner-ui") {
      throw new ValidationError("worker_type musi mieć wartość 'runner-solver' albo 'runner-ui'.");
    }

    const allowedModes = this.validateWorkerModes(request.worker_type, request.supported_modes);
    const allowedMode = allowedModes[0]!;
    const leaseTtlS = parseLeaseTtlSeconds(request.lease_ttl_s);

    const assignment = this.runInTransaction(() => {
      const now = nowIso();
      this.transitionExpiredLeasesToReconciling(now);
      this.expireIdleUiRecorderSessionsInternal(now);

      // Preserve previously registered worker type & environment restrictions instead of silently overwriting them.
      const existingWorker = this.db
        .prepare("SELECT * FROM workers WHERE worker_id = ?")
        .get(workerId) as Record<string, unknown> | undefined;

      let effectiveCapabilities: string[];
      let restrictedEnvs: Set<string> | null = null;
      let effectiveNodeId: string | null =
        typeof request.node_id === "string" && request.node_id.trim().length > 0
          ? request.node_id.trim()
          : null;
      const requestHasExplicitGpus = Array.isArray(request.gpu_devices);
      let explicitWorkerGpus: GpuDeviceDescriptor[] | null = requestHasExplicitGpus
        ? normalizeGpuDevices(request.gpu_devices)
        : null;

      if (existingWorker) {
        if (String(existingWorker.worker_type) !== request.worker_type) {
          throw new ConflictError(
            `Wykonawca '${workerId}' jest zarejestrowany jako '${String(existingWorker.worker_type)}', nie '${request.worker_type}'.`,
            "WORKER_TYPE_MISMATCH",
          );
        }
        if (!effectiveNodeId && typeof existingWorker.node_id === "string" && existingWorker.node_id.trim()) {
          effectiveNodeId = existingWorker.node_id.trim();
        }
        if (!requestHasExplicitGpus) {
          explicitWorkerGpus = parseGpuDevicesJson(existingWorker.gpu_devices_json);
        }
        const registeredCaps = JSON.parse(String(existingWorker.capabilities_json)) as string[];
        const registeredEnvs = JSON.parse(String(existingWorker.environment_ids_json)) as string[];
        effectiveCapabilities =
          Array.isArray(request.capabilities) && request.capabilities.length > 0
            ? request.capabilities.map(String)
            : registeredCaps;

        const reqEnvs =
          Array.isArray(request.environment_ids) && request.environment_ids.length > 0
            ? request.environment_ids.map(String)
            : null;
        if (registeredEnvs.length > 0 && reqEnvs) {
          restrictedEnvs = new Set(reqEnvs.filter((id) => registeredEnvs.includes(id)));
        } else if (registeredEnvs.length > 0) {
          restrictedEnvs = new Set(registeredEnvs);
        } else if (reqEnvs) {
          restrictedEnvs = new Set(reqEnvs);
        }

        const nextGpuJson = requestHasExplicitGpus
          ? JSON.stringify(explicitWorkerGpus ?? [])
          : (existingWorker.gpu_devices_json as string | null) ?? null;

        this.db
          .prepare(
            "UPDATE workers SET node_id = COALESCE(?, node_id), gpu_devices_json = ?, last_heartbeat_at = ? WHERE worker_id = ?",
          )
          .run(effectiveNodeId, nextGpuJson, now, workerId);
      } else {
        effectiveCapabilities = Array.isArray(request.capabilities)
          ? request.capabilities.map(String)
          : [];
        const initialEnvs = Array.isArray(request.environment_ids)
          ? request.environment_ids.map(String)
          : [];
        if (initialEnvs.length > 0) {
          restrictedEnvs = new Set(initialEnvs);
        }
        this.db
          .prepare(
            `INSERT INTO workers (
              worker_id, worker_type, node_id, supported_modes_json, capabilities_json,
              environment_ids_json, gpu_devices_json, status, last_heartbeat_at, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, 'online', ?, ?)`,
          )
          .run(
            workerId,
            request.worker_type,
            effectiveNodeId,
            JSON.stringify(allowedModes),
            JSON.stringify(effectiveCapabilities),
            JSON.stringify(initialEnvs),
            requestHasExplicitGpus ? JSON.stringify(explicitWorkerGpus ?? []) : null,
            now,
            now,
          );
      }

      const resolvedNodeId = effectiveNodeId ?? "local-node";
      const nodeRow = effectiveNodeId
        ? (this.db
            .prepare("SELECT gpu_devices_json, gpu_available, gpu_label FROM runner_nodes WHERE node_id = ?")
            .get(effectiveNodeId) as
            | { gpu_devices_json?: string | null; gpu_available?: number; gpu_label?: string | null }
            | undefined)
        : undefined;
      const nodeDiscoveredGpus = parseGpuDevicesJson(nodeRow?.gpu_devices_json) ?? [];
      const nodeGpuByUuid = new Map(nodeDiscoveredGpus.map((d) => [d.uuid, d]));

      const candidates = this.db
        .prepare(
          `SELECT * FROM run_attempts
            WHERE status = 'queued' AND mode = ?
            ORDER BY queued_at ASC, attempt_number ASC`,
        )
        .all(allowedMode) as Record<string, unknown>[];

      for (const candidate of candidates) {
        const attemptId = String(candidate.attempt_id);
        const envId = String(candidate.environment_id);
        if (restrictedEnvs && !restrictedEnvs.has(envId)) {
          continue;
        }
        const candidateNodeId =
          typeof candidate.requested_node_id === "string" && candidate.requested_node_id.trim()
            ? candidate.requested_node_id.trim()
            : null;
        // PCSS consumes a project allocation. Unpinned work must stay local.
        if (Boolean(candidateNodeId?.startsWith("microlab-")) !== effectiveCapabilities.includes("microlab")) {
          continue;
        }
        if (candidateNodeId && effectiveNodeId !== candidateNodeId) {
          continue;
        }

        const mode = candidate.mode as ScenarioMode;
        const uiScope = candidate.ui_scope === null ? null : (candidate.ui_scope as UiScope);
        if (workerTypeForMode(mode) !== request.worker_type) {
          continue;
        }

        const environment = this.getEnvironment(envId);
        if (!environment || environment.status === "offline") {
          this.db
            .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
            .run(`Środowisko ${envId} jest niedostępne (offline)`, now, attemptId);
          continue;
        }

        const version = this.getVersion(String(candidate.version_id));
        if (!version) {
          continue;
        }

        const requestedProfile = String(candidate.requested_profile);
        const candidateSolverEngine =
          candidate.solver_engine === "mumax3" || candidate.solver_engine === "fullmag"
            ? String(candidate.solver_engine)
            : null;
        const candidateLabRunId = String(candidate.lab_run_id);
        const candidateCampId =
          typeof candidate.campaign_id === "string" && candidate.campaign_id.trim()
            ? candidate.campaign_id.trim()
            : null;
        const candidateReqSpec =
          typeof candidate.requested_solver_spec_json === "string" &&
          candidate.requested_solver_spec_json.trim()
            ? parseJsonObjectSafe<SolverExecutionSpec>(candidate.requested_solver_spec_json)
            : null;

        let resolvedCampaignBaselineRunId: string | null = null;
        let isCandidateCampaignBaseline = false;
        if (candidateCampId) {
          const membership = this.getCampaignMembershipInternal(candidateCampId);
          resolvedCampaignBaselineRunId = membership.baselineRunId;

          const field3dRules = version.manifest.assertions.filter(
            (a): a is Field3dCloseAssertion => a.kind === "field3d.close",
          );
          if (field3dRules.length === 0) {
            isCandidateCampaignBaseline =
              membership.baselineRunId !== null && membership.baselineRunId === candidateLabRunId;
          } else {
            const isNonFinestSweep = this.isNonFinestCampaignSweepPointInternal({
              campaignId: candidateCampId,
              requestedSpec: candidateReqSpec,
              solverEngine: candidateSolverEngine,
            });

            const resolveVariantBaselineRunId = (targetVariantId: string): string | null => {
              if (membership.runIds.length === 0) return null;
              const placeholders = membership.runIds.map(() => "?").join(",");
              const runRows = this.db
                .prepare(
                  `SELECT lab_run_id, requested_solver_spec_json, sweep_param_value
                     FROM lab_runs
                    WHERE lab_run_id IN (${placeholders})
                    ORDER BY created_at ASC`,
                )
                .all(...membership.runIds) as Array<{
                lab_run_id: string;
                requested_solver_spec_json: string | null;
                sweep_param_value: string | null;
              }>;
              const matchingVariant = runRows.filter((row) => {
                const sp = parseJsonObjectSafe<SolverExecutionSpec>(row.requested_solver_spec_json);
                return (sp?.variant_id?.trim() ?? null) === targetVariantId;
              });
              if (matchingVariant.length === 0) return null;
              const candSweepNum =
                typeof candidateReqSpec?.sweep_param_numeric === "number" &&
                Number.isFinite(candidateReqSpec.sweep_param_numeric)
                  ? candidateReqSpec.sweep_param_numeric
                  : null;
              const candSweepStr =
                (typeof candidate.sweep_param_value === "string" &&
                  candidate.sweep_param_value.trim()) ||
                candidateReqSpec?.sweep_param_value?.trim() ||
                null;
              const sameSweep = matchingVariant.find((row) => {
                const sp = parseJsonObjectSafe<SolverExecutionSpec>(row.requested_solver_spec_json);
                const rowNum =
                  typeof sp?.sweep_param_numeric === "number" && Number.isFinite(sp.sweep_param_numeric)
                    ? sp.sweep_param_numeric
                    : null;
                if (candSweepNum !== null || rowNum !== null) {
                  return candSweepNum !== null && rowNum === candSweepNum;
                }
                const rowStr = row.sweep_param_value?.trim() || sp?.sweep_param_value?.trim() || null;
                return candSweepStr === rowStr;
              });
              return (sameSweep ?? matchingVariant[0])!.lab_run_id;
            };

            const isRunNonTerminal = (runId: string): boolean => {
              const row = this.db
                .prepare("SELECT status FROM lab_runs WHERE lab_run_id = ?")
                .get(runId) as { status?: string | null } | undefined;
              if (!row || typeof row.status !== "string") return false;
              return row.status !== "completed" && row.status !== "cancelled";
            };

            let waitingFor3dBaseline = false;
            for (const f3d of field3dRules) {
              const explicitVar = f3d.baseline_variant_id?.trim() || null;
              if (f3d.baseline_source === "baseline_variant" && explicitVar) {
                const varBaseRunId = resolveVariantBaselineRunId(explicitVar);
                if (varBaseRunId) {
                  resolvedCampaignBaselineRunId = varBaseRunId;
                }
              }

              const isSelfBaseline = this.isBaselineRunForSourceInternal({
                baselineSource: f3d.baseline_source,
                baselineVariantId: explicitVar,
                labRunId: candidateLabRunId,
                solverEngine: candidateSolverEngine,
                requestedSpec: candidateReqSpec,
                campaignBaselineRunId: membership.baselineRunId,
              });
              if (isSelfBaseline) {
                isCandidateCampaignBaseline = true;
                resolvedCampaignBaselineRunId = candidateLabRunId;
                continue;
              }
              if (f3d.apply_on_sweep === "finest_only" && isNonFinestSweep) {
                continue;
              }

              if (f3d.baseline_source === "oracle_mumax3") {
                const oracleBaseRunId =
                  membership.baselineRunId ??
                  (() => {
                    if (membership.runIds.length === 0) return null;
                    const ph = membership.runIds.map(() => "?").join(",");
                    const r = this.db
                      .prepare(
                        `SELECT lab_run_id FROM lab_runs
                          WHERE lab_run_id IN (${ph}) AND solver_engine = 'mumax3'
                          ORDER BY created_at ASC LIMIT 1`,
                      )
                      .get(...membership.runIds) as { lab_run_id: string } | undefined;
                    return r?.lab_run_id ?? null;
                  })();
                if (oracleBaseRunId && oracleBaseRunId !== candidateLabRunId) {
                  const refMx3 = this.readVersionPackageFile(version.version_id, "reference.mx3");
                  const cacheHit = refMx3
                    ? this.lookupOracleCache({
                        scriptSha256: refMx3.sha256,
                        epilogueVersion: CANONICAL_MUMAX3_EPILOGUE_VERSION,
                      })
                    : null;
                  const hasVerifiedOvf = Boolean(
                    cacheHit &&
                      ((cacheHit.ovf_path && cacheHit.ovf_sha256) ||
                        this.readAttemptArtifactFile(cacheHit.attempt_id, "final_m.ovf") !== null),
                  );
                  if (!hasVerifiedOvf && isRunNonTerminal(oracleBaseRunId)) {
                    waitingFor3dBaseline = true;
                    break;
                  }
                }
              } else if (f3d.baseline_source === "baseline_variant") {
                const targetBaseRunId = explicitVar
                  ? (resolveVariantBaselineRunId(explicitVar) ?? membership.baselineRunId)
                  : membership.baselineRunId;
                if (
                  targetBaseRunId &&
                  targetBaseRunId !== candidateLabRunId &&
                  isRunNonTerminal(targetBaseRunId)
                ) {
                  waitingFor3dBaseline = true;
                  break;
                }
              }
            }

            if (waitingFor3dBaseline) {
              this.db
                .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
                .run("waiting_for_campaign_3d_baseline", now, attemptId);
              continue;
            }
            if (candidate.wait_reason === "waiting_for_campaign_3d_baseline") {
              this.db
                .prepare("UPDATE run_attempts SET wait_reason = NULL, updated_at = ? WHERE attempt_id = ?")
                .run(now, attemptId);
            }
          }
        }
        if (candidateSolverEngine === "mumax3") {
          const workerHasMumax =
            effectiveCapabilities.includes("mumax3") ||
            effectiveCapabilities.includes("mumax3_oracle");
          if (!workerHasMumax) {
            this.db
              .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
              .run(
                `Oczekuje na wykonawcę z obsługą MuMax3 Oracle (capability 'mumax3' lub 'mumax3_oracle') w środowisku ${envId}`,
                now,
                attemptId,
              );
            continue;
          }
        }
        const attemptRequiresGpu =
          profileRequiresGpu(requestedProfile) ||
          candidateSolverEngine === "mumax3" ||
          candidate.device === "gpu" ||
          candidate.requested_lane === "fdm_gpu" ||
          candidate.requested_lane === "fem_gpu";
        if (attemptRequiresGpu) {
          if (!environment.hardware_profile.gpu_available || !environment.capabilities.includes("gpu")) {
            this.db
              .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
              .run(
                `Środowisko ${envId} nie spełnia wymagania GPU dla profilu ${requestedProfile}`,
                now,
                attemptId,
              );
            continue;
          }
          const workerHasGpuCapability =
            effectiveCapabilities.length === 0 ||
            effectiveCapabilities.includes("gpu") ||
            effectiveCapabilities.includes("nvidia-telemetry") ||
            (explicitWorkerGpus !== null && explicitWorkerGpus.length > 0);
          if (!workerHasGpuCapability) {
            this.db
              .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
              .run(
                `Oczekuje na wykonawcę z obsługą GPU (${requestedProfile}) w środowisku ${envId}`,
                now,
                attemptId,
              );
            continue;
          }
          if (explicitWorkerGpus !== null && explicitWorkerGpus.length === 0) {
            this.db
              .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
              .run(
                `Wykonawca ${workerId} na węźle ${resolvedNodeId} nie ma widocznych kart GPU dla profilu ${requestedProfile}`,
                now,
                attemptId,
              );
            continue;
          }
        }

        const requiredResources = requiredResourcesForExecution(mode, uiScope);
        let blockedResource: string | null = null;
        let allocatedGpu: AllocatedGpuRecord | null = null;

        for (const resourceKind of requiredResources) {
          // Respect active authoring/demonstration sessions reserving the same environment & resource.
          const activeSession = this.db
            .prepare(
              `SELECT session_id, mode, ui_scope
                 FROM authoring_sessions
                WHERE environment_id = ?
                  AND status = 'active'
                  AND expires_at > ?
                LIMIT 1`,
            )
            .get(envId, now) as
            | { session_id: string; mode: ScenarioMode; ui_scope: UiScope | null }
            | undefined;
          if (
            activeSession &&
            requiredResourcesForExecution(activeSession.mode, activeSession.ui_scope).includes(
              resourceKind,
            )
          ) {
            blockedResource = `${resourceKind} (zajęty przez sesję demonstracji ${activeSession.session_id})`;
            break;
          }

          if (resourceKind === "solver_compute" && attemptRequiresGpu) {
            // Container hostnames can differ even when workers see the same physical GPU.
            // If worker explicitly reported visible GPUs, ONLY those cards are eligible for this worker
            // (cards invisible inside a container are strictly excluded).
            const workerVisibleGpus: GpuDeviceDescriptor[] =
              explicitWorkerGpus !== null
                ? explicitWorkerGpus.map((d) => {
                    const nodeMeta = nodeGpuByUuid.get(d.uuid);
                    return {
                      uuid: d.uuid,
                      model:
                        d.model && d.model !== "NVIDIA GPU"
                          ? d.model
                          : (nodeMeta?.model ?? d.model),
                      index: d.index ?? nodeMeta?.index ?? null,
                      vram_total_mb: d.vram_total_mb ?? nodeMeta?.vram_total_mb ?? null,
                    };
                  })
                : [{
                    // A legacy worker cannot pin or identify a card. Reserve GPU execution exclusively.
                    uuid: `node:${resolvedNodeId}:gpu-0`,
                    model: nodeRow?.gpu_label ?? environment.hardware_profile.gpu_label ?? "CUDA GPU",
                    index: null,
                    vram_total_mb: null,
                  }];

            if (workerVisibleGpus.length === 0) {
              blockedResource = `gpu (brak widocznych kart GPU u wykonawcy ${workerId} na węźle ${resolvedNodeId})`;
              break;
            }

            // Migration 011 cannot identify the host/card of a pre-existing claim.
            // Wait for that ownership to be reconciled, even across environments.
            // Post-migration CPU reservations carry a node_id and do not enter this guard.
            const legacySolverHolder = this.db
              .prepare(
                `SELECT attempt_id, status
                   FROM resource_reservations
                  WHERE resource_kind = 'solver_compute'
                    AND node_id IS NULL AND gpu_uuid IS NULL
                    AND status IN ('active', 'held_reconciling')
                  ORDER BY acquired_at, reservation_id
                  LIMIT 1`,
              )
              .get() as { attempt_id: string; status: string } | undefined;
            if (legacySolverHolder) {
              blockedResource = `GPU (rezerwacja solvera sprzed migracji bez przypisanego węzła i GPU: ${legacySolverHolder.attempt_id}, stan ${legacySolverHolder.status})`;
              break;
            }

            const busyGpuRows = this.db
              .prepare(
                `SELECT gpu_uuid, COALESCE(attempt_id, recorder_session_id, reservation_id) AS attempt_id, status
                   FROM resource_reservations
                  WHERE resource_kind = 'solver_compute' AND gpu_uuid IS NOT NULL
                    AND status IN ('active', 'held_reconciling')`,
              )
              .all() as Array<{ gpu_uuid: string; attempt_id: string; status: string }>;
            const exclusiveHolder = busyGpuRows.find(
              (row) => explicitWorkerGpus === null || !isRealGpuUuid(row.gpu_uuid),
            );
            if (exclusiveHolder) {
              blockedResource = `GPU (rezerwacja bez potwierdzonego przypisania karty: ${exclusiveHolder.attempt_id}, stan ${exclusiveHolder.status})`;
              break;
            }
            const holders = new Map(busyGpuRows.map((row) => [row.gpu_uuid.toLowerCase(), row]));
            const eligibleGpus = workerVisibleGpus.filter(
              (gpu) => !this.quarantinedGpus.has(gpu.uuid.toLowerCase()),
            );
            if (eligibleGpus.length === 0) {
              const quarantinedList = workerVisibleGpus.map(({ uuid }) => {
                const q = this.quarantinedGpus.get(uuid.toLowerCase());
                return q ? `${q.gpu_uuid} (gpu_quarantined)` : uuid;
              });
              blockedResource = `GPU na węźle ${resolvedNodeId} (wszystkie karty w kwarantannie sprzętowej: ${quarantinedList.join(", ")})`;
              break;
            }
            const freeGpu = eligibleGpus.find((gpu) => !holders.has(gpu.uuid.toLowerCase()));
            if (!freeGpu) {
              const occupied = workerVisibleGpus.map(({ uuid }) => {
                const q = this.quarantinedGpus.get(uuid.toLowerCase());
                if (q) {
                  return `${uuid} (gpu_quarantined)`;
                }
                const holder = holders.get(uuid.toLowerCase())!;
                return `${uuid}→${holder.attempt_id} (${holder.status})`;
              });
              blockedResource = `GPU na węźle ${resolvedNodeId} (wszystkie karty zajęte: ${occupied.join(", ")})`;
              break;
            }

            allocatedGpu = {
              node_id: resolvedNodeId,
              uuid: freeGpu.uuid,
              model: freeGpu.model,
            };
          } else {
            const busy = this.db
              .prepare(
                `SELECT reservation_id, COALESCE(attempt_id, recorder_session_id, reservation_id) AS attempt_id, status
                   FROM resource_reservations
                  WHERE environment_id = ?
                    AND resource_kind = ?
                    AND gpu_uuid IS NULL
                    AND status IN ('active', 'held_reconciling')
                  LIMIT 1`,
              )
              .get(envId, resourceKind) as
              | { reservation_id: string; attempt_id: string; status: string }
              | undefined;
            if (busy) {
              blockedResource = `${resourceKind} (zajęty przez próbę ${busy.attempt_id}, stan ${busy.status})`;
              break;
            }
          }
        }

        if (blockedResource) {
          this.db
            .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
            .run(`Oczekuje na zasób ${blockedResource} w środowisku ${envId}`, now, attemptId);
          continue;
        }

        const nextGeneration = Number(candidate.lease_generation) + 1;
        const leaseToken = `lease_${randomUUID().replace(/-/g, "")}`;
        const leaseExpiresAt = addSecondsIso(leaseTtlS);

        this.db
          .prepare(
            `UPDATE run_attempts
                SET status = 'claimed',
                    wait_reason = NULL,
                    claimed_by_worker_id = ?,
                    allocated_node_id = ?,
                    allocated_gpu_uuid = ?,
                    allocated_gpu_model = ?,
                    lease_token = ?,
                    lease_generation = ?,
                    lease_expires_at = ?,
                    started_at = COALESCE(started_at, ?),
                    updated_at = ?
              WHERE attempt_id = ?`,
          )
          .run(
            workerId,
            resolvedNodeId,
            allocatedGpu?.uuid ?? null,
            allocatedGpu?.model ?? null,
            leaseToken,
            nextGeneration,
            leaseExpiresAt,
            now,
            now,
            attemptId,
          );

        this.db
          .prepare(
            `UPDATE lab_runs
                SET status = 'running',
                    allocated_node_id = ?,
                    allocated_gpu_uuid = ?,
                    allocated_gpu_model = ?,
                    confirmed_gpu_uuid = NULL,
                    confirmed_gpu_model = NULL,
                    updated_at = ?
              WHERE lab_run_id = ?`,
          )
          .run(
            resolvedNodeId,
            allocatedGpu?.uuid ?? null,
            allocatedGpu?.model ?? null,
            now,
            String(candidate.lab_run_id),
          );

        for (const resourceKind of requiredResources) {
          const resGpu = resourceKind === "solver_compute" ? allocatedGpu : null;
          this.db
            .prepare(
              `INSERT INTO resource_reservations (
                reservation_id, attempt_id, environment_id, resource_kind,
                node_id, gpu_uuid, gpu_model,
                lease_generation, holder_worker_id, status, acquired_at, expires_at, released_at
              ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'active', ?, ?, NULL)`,
            )
            .run(
              `res_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
              attemptId,
              envId,
              resourceKind,
              resolvedNodeId,
              resGpu?.uuid ?? null,
              resGpu?.model ?? null,
              nextGeneration,
              workerId,
              now,
              leaseExpiresAt,
            );
        }

        this.db
          .prepare("UPDATE workers SET status = 'busy', last_heartbeat_at = ? WHERE worker_id = ?")
          .run(now, workerId);

        this.appendEventInternal({
          lab_run_id: String(candidate.lab_run_id),
          attempt_id: attemptId,
          level: "info",
          source: "portal",
          event_type: "attempt.claimed",
          message: allocatedGpu
            ? `Przydzielono próbę ${attemptId} wykonawcy ${workerId} (${request.worker_type}, gen ${nextGeneration}) na węźle ${resolvedNodeId} — GPU ${allocatedGpu.model ?? "CUDA"} (${allocatedGpu.uuid}).`
            : `Przydzielono próbę ${attemptId} wykonawcy ${workerId} (${request.worker_type}, gen ${nextGeneration}).`,
          payload: {
            worker_id: workerId,
            worker_type: request.worker_type,
            node_id: resolvedNodeId,
            allocated_gpu: allocatedGpu,
            lease_generation: nextGeneration,
            required_resources: requiredResources,
          },
        });

        return {
          attempt_id: attemptId,
          lab_run_id: String(candidate.lab_run_id),
          scenario_id: version.scenario_id,
          version_id: version.version_id,
          mode: version.mode,
          ui_scope: version.ui_scope,
          environment,
          requested_profile: String(candidate.requested_profile),
          target_checkout:
            candidate.target_checkout === null || candidate.target_checkout === undefined
              ? null
              : String(candidate.target_checkout),
          requested_commit_sha:
            candidate.requested_commit_sha === null || candidate.requested_commit_sha === undefined
              ? null
              : String(candidate.requested_commit_sha),
          requested_target_kind: isTargetRefKind(candidate.requested_target_kind)
            ? candidate.requested_target_kind
            : null,
          requested_ref:
            candidate.requested_ref === null || candidate.requested_ref === undefined
              ? null
              : String(candidate.requested_ref),
          requested_node_id:
            candidate.requested_node_id === null || candidate.requested_node_id === undefined
              ? null
              : String(candidate.requested_node_id),
          requested_lane: isExecutionLane(candidate.requested_lane)
            ? candidate.requested_lane
            : version.requested_lane,
          requested_solver_spec:
            typeof candidate.requested_solver_spec_json === "string" &&
            candidate.requested_solver_spec_json.trim()
              ? (JSON.parse(candidate.requested_solver_spec_json) as SolverExecutionSpec)
              : null,
          campaign_id: candidateCampId,
          campaign_node_id:
            candidate.campaign_node_id === null || candidate.campaign_node_id === undefined
              ? null
              : String(candidate.campaign_node_id),
          campaign_baseline_run_id: resolvedCampaignBaselineRunId,
          is_campaign_baseline: candidateCampId ? isCandidateCampaignBaseline : false,
          evidence_tier: version.evidence_tier,
          execution_adapter:
            candidate.solver_engine === "mumax3" ? "mumax3_oracle" : version.execution_adapter,
          repo_suite_key: version.repo_suite_key,
          provision_mode:
            candidate.provision_mode === null || candidate.provision_mode === undefined
              ? null
              : (String(candidate.provision_mode) as WorkerClaimAssignment["provision_mode"]),
          timeout_s: version.timeout_s,
          manifest: version.manifest,
          manifest_yaml: version.manifest_yaml,
          package_sha256: version.package_sha256,
          layout: version.layout,
          required_resources: requiredResources,
          allocated_node_id: resolvedNodeId,
          allocated_gpu: allocatedGpu,
          lease_token: leaseToken,
          lease_generation: nextGeneration,
          lease_expires_at: leaseExpiresAt,
        };
      }

      return null;
    });

    if (assignment) {
      this.refreshCampaignForRun(assignment.lab_run_id);
      const updatedRun = this.getRun(assignment.lab_run_id);
      if (updatedRun) {
        this.emitStream(
          "run.updated",
          { run: updatedRun },
          { lab_run_id: assignment.lab_run_id, attempt_id: assignment.attempt_id },
        );
      }
    }
    if (assignment?.execution_adapter === "mumax3_oracle" && hasEnergyRatioAssertion(assignment.manifest.assertions)) {
      // Resolve outside the reservation transaction. A label, by itself, is not an observable.
      const spec = assignment.requested_solver_spec;
      const scriptPath = spec?.script_path || "reference.mx3";
      try {
        const overlay = assignment.campaign_id
          ? this.readCampaignScriptFile(assignment.campaign_id, scriptPath)
          : this.findRetryScript(assignment, spec);
        const script = overlay ?? this.readVersionPackageFile(assignment.version_id, scriptPath);
        if (script && (!spec?.effective_script_sha256 || script.sha256 === spec.effective_script_sha256)) {
          const expects = analyzeMx3Source(script.content).extracted_expects;
          const ratios = expects.filter(e => !e.comparison_issue && e.observable_key === "energy_ratio_R");
          const label = ratios[0]?.label.trim();
          if (label && ratios.length === 1 && expects.filter(e => e.label.trim() === label).length === 1) {
            return { ...assignment, energy_ratio_expect: { label, script_sha256: script.sha256 } };
          }
        }
      } catch {
        // The worker still reports a missing/invalid package through the normal readiness path.
      }
      return { ...assignment, energy_ratio_expect: null };
    }
    return assignment;
  }

  /**
   * Atomically reverts a freshly claimed attempt back to `queued` when the HTTP response
   * carrying the claim assignment could not be delivered to the worker (e.g. client timeout
   * or socket disconnect). Guards strictly on `(status = 'claimed', claimed_by_worker_id,
   * lease_generation)` and preserves monotonic `lease_generation` fencing.
   */
  releaseUndeliveredClaim(
    attemptId: string,
    workerId: string,
    leaseGeneration: number,
  ): boolean {
    const cleanAttemptId = attemptId.trim();
    const cleanWorkerId = workerId.trim();
    if (!cleanAttemptId || !cleanWorkerId || !Number.isInteger(leaseGeneration) || leaseGeneration < 1) {
      return false;
    }

    const outcome = this.runInTransaction<{ labRunId: string; cancelled: boolean } | null>(() => {
      const row = this.db
        .prepare(
          `SELECT a.lab_run_id, a.status, a.claimed_by_worker_id, a.lease_generation,
                  r.cancel_requested_at
             FROM run_attempts a
             JOIN lab_runs r ON r.lab_run_id = a.lab_run_id
            WHERE a.attempt_id = ?`,
        )
        .get(cleanAttemptId) as
        | {
            lab_run_id: string;
            status: string;
            claimed_by_worker_id: string | null;
            lease_generation: number;
            cancel_requested_at: string | null;
          }
        | undefined;
      if (
        !row ||
        row.status !== "claimed" ||
        row.claimed_by_worker_id !== cleanWorkerId ||
        Number(row.lease_generation) !== leaseGeneration
      ) {
        return null;
      }

      const now = nowIso();
      const wasCancelRequested = row.cancel_requested_at !== null;
      if (wasCancelRequested) {
        this.db
          .prepare(
            `UPDATE run_attempts
                SET status = 'cancelled',
                    verdict = 'cancelled',
                    execution_status = 'cancelled',
                    physics_verdict = 'not_evaluated',
                    wait_reason = NULL,
                    lease_token = NULL,
                    lease_expires_at = NULL,
                    finished_at = ?,
                    updated_at = ?
              WHERE attempt_id = ?
                AND status = 'claimed'
                AND claimed_by_worker_id = ?
                AND lease_generation = ?`,
          )
          .run(now, now, cleanAttemptId, cleanWorkerId, leaseGeneration);

        this.db
          .prepare(
            `UPDATE lab_runs
                SET status = 'cancelled',
                    verdict = 'cancelled',
                    execution_status = 'cancelled',
                    physics_verdict = 'not_evaluated',
                    updated_at = ?
              WHERE lab_run_id = ?
                AND status = 'running'`,
          )
          .run(now, row.lab_run_id);
      } else {
        this.db
          .prepare(
            `UPDATE run_attempts
                SET status = 'queued',
                    wait_reason = NULL,
                    claimed_by_worker_id = NULL,
                    allocated_node_id = NULL,
                    allocated_gpu_uuid = NULL,
                    allocated_gpu_model = NULL,
                    lease_token = NULL,
                    lease_expires_at = NULL,
                    started_at = NULL,
                    updated_at = ?
              WHERE attempt_id = ?
                AND status = 'claimed'
                AND claimed_by_worker_id = ?
                AND lease_generation = ?`,
          )
          .run(now, cleanAttemptId, cleanWorkerId, leaseGeneration);

        this.db
          .prepare(
            `UPDATE lab_runs
                SET status = 'queued',
                    allocated_node_id = NULL,
                    allocated_gpu_uuid = NULL,
                    allocated_gpu_model = NULL,
                    updated_at = ?
              WHERE lab_run_id = ?
                AND status = 'running'`,
          )
          .run(now, row.lab_run_id);
      }

      this.db
        .prepare(
          `UPDATE resource_reservations
              SET status = 'released',
                  released_at = ?
            WHERE attempt_id = ?
              AND lease_generation = ?
              AND status = 'active'`,
        )
        .run(now, cleanAttemptId, leaseGeneration);

      const stillBusy = this.db
        .prepare(
          `SELECT 1 FROM run_attempts
            WHERE claimed_by_worker_id = ?
              AND status IN ('claimed', 'running')
            LIMIT 1`,
        )
        .get(cleanWorkerId);
      if (!stillBusy) {
        this.db
          .prepare("UPDATE workers SET status = 'online', last_heartbeat_at = ? WHERE worker_id = ?")
          .run(now, cleanWorkerId);
      }

      this.appendEventInternal({
        lab_run_id: row.lab_run_id,
        attempt_id: cleanAttemptId,
        level: "warn",
        source: "portal",
        event_type: wasCancelRequested ? "run.cancelled" : "attempt.claim_undelivered",
        message: wasCancelRequested
          ? `Zakończono anulowanie próby ${cleanAttemptId} (wykonawca ${cleanWorkerId}, gen ${leaseGeneration}) — połączenie HTTP przerwano przed doręczeniem.`
          : `Cofnięto przydział próby ${cleanAttemptId} (wykonawca ${cleanWorkerId}, gen ${leaseGeneration}) — rozłączone połączenie HTTP przed doręczeniem odpowiedzi.`,
        payload: {
          worker_id: cleanWorkerId,
          lease_generation: leaseGeneration,
          cancelled: wasCancelRequested,
        },
      });

      if (wasCancelRequested) {
        this.reevaluatePendingParityForCampaignsInternal(row.lab_run_id, now, false);
      }

      return { labRunId: row.lab_run_id, cancelled: wasCancelRequested };
    });

    if (!outcome) return false;
    if (outcome.cancelled) {
      this.advancePipelineRunsForRun(outcome.labRunId);
      this.advanceSuiteRunsForRun(outcome.labRunId);
    }
    this.refreshCampaignForRun(outcome.labRunId);
    const updatedRun = this.getRun(outcome.labRunId);
    if (updatedRun) {
      this.emitStream(
        "run.updated",
        { run: updatedRun },
        { lab_run_id: outcome.labRunId, attempt_id: cleanAttemptId },
      );
    }
    return true;
  }

  private assertValidLease(
    attemptId: string,
    workerId: string,
    leaseToken: string,
    leaseGeneration: number,
    now: string,
  ): Record<string, unknown> {
    const attempt = this.db
      .prepare("SELECT * FROM run_attempts WHERE attempt_id = ?")
      .get(attemptId) as Record<string, unknown> | undefined;
    if (!attempt) {
      throw new NotFoundError(`Nie znaleziono próby '${attemptId}'.`);
    }
    const status = String(attempt.status);
    if (status !== "claimed" && status !== "running") {
      throw new LeaseMismatchError(
        `Próba '${attemptId}' nie ma aktywnej dzierżawy (bieżący stan: '${status}').`,
      );
    }
    // Check lease expiry INSIDE the write transaction to avoid race windows between check and lock.
    if (attempt.lease_expires_at !== null && String(attempt.lease_expires_at) < now) {
      throw new LeaseMismatchError(
        `Dzierżawa próby '${attemptId}' wygasła (${String(attempt.lease_expires_at)} < ${now}).`,
      );
    }
    if (
      attempt.claimed_by_worker_id !== workerId ||
      attempt.lease_token !== leaseToken ||
      typeof leaseGeneration !== "number" ||
      !Number.isInteger(leaseGeneration) ||
      Number(attempt.lease_generation) !== leaseGeneration
    ) {
      throw new LeaseMismatchError(
        `Niezgodność właściciela lub generacji rezerwacji dla próby '${attemptId}'.`,
      );
    }
    return attempt;
  }

  heartbeatAttempt(attemptId: string, req: WorkerHeartbeatRequest): RunAttemptRecord {
    const leaseTtlS = parseLeaseTtlSeconds(req.lease_ttl_s);
    if (req.status !== undefined && req.status !== "running" && req.status !== "reconciling") {
      throw new ValidationError("status w heartbeat musi mieć wartość 'running' albo 'reconciling'.", [
        {
          field: "status",
          code: "INVALID_HEARTBEAT_STATUS",
          message: "Dozwolone wartości statusu w heartbeat to 'running' albo 'reconciling'.",
        },
      ]);
    }
    this.reconcileExpiredLeases();

    const labRunId = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const nextExpiry = addSecondsIso(leaseTtlS);
      const nextStatus =
        req.status ?? (attempt.status === "claimed" ? "running" : String(attempt.status));
      const targetId = req.target_execution_id?.trim() || null;
      if (attempt.solver_engine === "mumax3" && targetId && attempt.target_execution_id &&
          attempt.target_execution_id !== targetId) {
        throw new ConflictError("Próba MuMax3 ma już inne aktywne zadanie.", "TARGET_EXECUTION_ID_MISMATCH");
      }

      this.db
        .prepare(
          `UPDATE run_attempts
              SET status = ?,
                  lease_expires_at = ?,
                  target_execution_id = COALESCE(?, target_execution_id),
                  updated_at = ?
            WHERE attempt_id = ?`,
        )
        .run(nextStatus, nextExpiry, targetId, now, attemptId);

      if (nextStatus === "reconciling") {
        this.db
          .prepare("UPDATE lab_runs SET status = 'reconciling', updated_at = ? WHERE lab_run_id = ?")
          .run(now, String(attempt.lab_run_id));
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'held_reconciling', expires_at = ?
              WHERE attempt_id = ? AND lease_generation = ? AND status = 'active'`,
          )
          .run(nextExpiry, attemptId, req.lease_generation);
      } else {
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET expires_at = ?
              WHERE attempt_id = ? AND lease_generation = ? AND status = 'active'`,
          )
          .run(nextExpiry, attemptId, req.lease_generation);
      }

      this.db
        .prepare("UPDATE workers SET last_heartbeat_at = ? WHERE worker_id = ?")
        .run(now, req.worker_id);

      return String(attempt.lab_run_id);
    });

    const run = this.getRun(labRunId);
    const updated = run?.attempts.find((a) => a.attempt_id === attemptId);
    if (!updated) throw new NotFoundError(`Nie znaleziono próby '${attemptId}'.`);
    return updated;
  }

  appendAttemptEvents(attemptId: string, req: WorkerEventBatchRequest): AttemptEventRecord[] {
    if (!Array.isArray(req.events) || req.events.length === 0) {
      throw new ValidationError("events musi być niepustą tablicą zdarzeń.");
    }
    this.reconcileExpiredLeases();

    const createdEvents = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const labRunId = String(attempt.lab_run_id);
      const created: AttemptEventRecord[] = [];
      for (const item of req.events) {
        created.push(
          this.appendEventInternal({
            lab_run_id: labRunId,
            attempt_id: attemptId,
            level: item.level ?? "info",
            source: "worker",
            event_type: item.event_type,
            message: item.message,
            payload: item.payload ?? {},
          }),
        );
      }
      return { labRunId, created };
    });

    for (const evt of createdEvents.created) {
      this.emitStream("event.created", { event: evt }, { lab_run_id: createdEvents.labRunId, attempt_id: attemptId });
    }
    return createdEvents.created;
  }

  listAttemptStages(attemptId: string): AttemptStageRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM attempt_stages WHERE attempt_id = ? ORDER BY position ASC, stage_id ASC")
      .all(attemptId) as Record<string, unknown>[];
    return rows.map((row) => this.mapAttemptStage(row));
  }

  listAttemptLogs(
    attemptId: string,
    options: { stageKey?: string | null; afterLogId?: number; limit?: number; tailStderr?: boolean } = {},
  ): AttemptLogEntry[] {
    const clauses: string[] = ["attempt_id = ?"];
    const params: Array<string | number> = [attemptId];
    if (options.stageKey) {
      clauses.push("stage_key = ?");
      params.push(options.stageKey);
    }
    if (typeof options.afterLogId === "number" && Number.isFinite(options.afterLogId) && options.afterLogId > 0) {
      clauses.push("log_id > ?");
      params.push(Math.floor(options.afterLogId));
    }
    if (options.tailStderr) clauses.push("stream = 'stderr'");
    const bounded = Math.max(1, Math.min(2000, Math.floor(options.limit ?? 800)));
    params.push(bounded);
    const rows = this.db
      .prepare(
        `SELECT * FROM attempt_logs
          WHERE ${clauses.join(" AND ")}
          ORDER BY log_id ${options.tailStderr ? "DESC" : "ASC"}
          LIMIT ?`,
      )
      .all(...params) as Record<string, unknown>[];
    if (options.tailStderr) rows.reverse();
    return rows.map((row) => ({
      log_id: Number(row.log_id),
      attempt_id: String(row.attempt_id),
      stage_key: String(row.stage_key) as AttemptStageKey,
      stream: String(row.stream) as AttemptLogStream,
      line: String(row.line),
      created_at: String(row.created_at),
    }));
  }

  updateAttemptStage(attemptId: string, req: WorkerStageUpdateRequest): AttemptStageRecord {
    const stageKey = typeof req.stage_key === "string" ? req.stage_key.trim() : "";
    if (!stageKey) {
      throw new ValidationError("stage_key jest wymagany.");
    }
    if (!VALID_STAGE_STATUSES.has(req.status)) {
      throw new ValidationError(`Nieprawidłowy status etapu '${String(req.status)}'.`);
    }
    this.reconcileExpiredLeases();

    const result = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const labRunId = String(attempt.lab_run_id);

      const existing = this.db
        .prepare("SELECT * FROM attempt_stages WHERE attempt_id = ? AND stage_key = ?")
        .get(attemptId, stageKey) as Record<string, unknown> | undefined;

      const isTerminal =
        req.status === "completed" ||
        req.status === "failed" ||
        req.status === "skipped" ||
        req.status === "cancelled";

      if (existing) {
        const startedAt =
          existing.started_at !== null && existing.started_at !== undefined
            ? String(existing.started_at)
            : req.status === "running" || isTerminal
              ? now
              : null;
        const finishedAt = isTerminal ? now : null;
        const durationMs =
          startedAt && finishedAt
            ? Math.max(0, Date.parse(finishedAt) - Date.parse(startedAt))
            : null;
        this.db
          .prepare(
            `UPDATE attempt_stages
                SET title = COALESCE(?, title),
                    status = ?,
                    summary = COALESCE(?, summary),
                    started_at = ?,
                    finished_at = ?,
                    duration_ms = ?,
                    updated_at = ?
              WHERE stage_id = ?`,
          )
          .run(
            req.title ?? null,
            req.status,
            req.summary !== undefined ? req.summary : null,
            startedAt,
            finishedAt,
            durationMs,
            now,
            String(existing.stage_id),
          );
      } else {
        const maxPos = this.db
          .prepare("SELECT COALESCE(MAX(position), 0) AS mp FROM attempt_stages WHERE attempt_id = ?")
          .get(attemptId) as { mp: number };
        const pos = typeof req.position === "number" ? req.position : Number(maxPos.mp) + 1;
        const startedAt = req.status === "running" || isTerminal ? now : null;
        const finishedAt = isTerminal ? now : null;
        this.db
          .prepare(
            `INSERT INTO attempt_stages (
              stage_id, attempt_id, stage_key, title, position, status, summary,
              started_at, finished_at, duration_ms, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
          )
          .run(
            `stg_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
            attemptId,
            stageKey,
            req.title ?? stageKey,
            pos,
            req.status,
            req.summary ?? null,
            startedAt,
            finishedAt,
            startedAt && finishedAt ? 0 : null,
            now,
          );
      }

      if (req.target_commit || req.target_software_version) {
        const reportedSha =
          typeof req.target_commit === "string" && req.target_commit.trim().length > 0
            ? req.target_commit.trim().toLowerCase()
            : null;
        if (reportedSha) {
          const runMeta = this.db
            .prepare(
              `SELECT r.scenario_id, r.version_id, r.environment_id, r.requested_profile,
                      r.requested_lane, r.target_dirty, r.requested_commit_sha, v.package_sha256
                 FROM lab_runs r
                 JOIN scenario_versions v ON v.version_id = r.version_id
                WHERE r.lab_run_id = ?`,
            )
            .get(labRunId) as
            | {
                scenario_id: string;
                version_id: string;
                environment_id: string;
                requested_profile: string;
                requested_lane: string | null;
                target_dirty: number;
                requested_commit_sha: string | null;
                package_sha256: string;
              }
            | undefined;
          const requestedSha =
            typeof runMeta?.requested_commit_sha === "string" &&
            runMeta.requested_commit_sha.trim().length > 0
              ? runMeta.requested_commit_sha.trim().toLowerCase()
              : null;
          const isCommitMismatch = Boolean(requestedSha && reportedSha !== requestedSha);
          const requestedSpec = parseJsonObjectSafe<SolverExecutionSpec>(attempt.requested_solver_spec_json);
          const computedKey =
            !isCommitMismatch && runMeta && requestedSpec?.engine !== "mumax3" && attempt.solver_engine !== "mumax3"
              ? computeValidationKey({
                  commitSha: reportedSha,
                  targetDirty: Boolean(runMeta.target_dirty),
                  scenarioId: runMeta.scenario_id,
                  packageSha256: runMeta.package_sha256,
                  requestedProfile: runMeta.requested_profile,
                  environmentId: runMeta.environment_id,
                  requestedLane: isExecutionLane(runMeta.requested_lane) ? runMeta.requested_lane : null,
                  solverSpecHash: requestedSpec ? canonicalSolverSpecHash(requestedSpec) : null,
                })
              : null;
          this.db
            .prepare(
              `UPDATE run_attempts
                  SET target_commit = ?,
                      executed_commit_sha = ?,
                      commit_mismatch = CASE WHEN ? = 1 THEN 1 ELSE commit_mismatch END,
                      target_software_version = COALESCE(?, target_software_version),
                      updated_at = ?
                WHERE attempt_id = ?`,
            )
            .run(
              reportedSha,
              reportedSha,
              isCommitMismatch ? 1 : 0,
              req.target_software_version ?? null,
              now,
              attemptId,
            );
          this.db
            .prepare(
              `UPDATE lab_runs
                  SET target_commit = ?,
                      executed_commit_sha = ?,
                      commit_mismatch = CASE WHEN ? = 1 THEN 1 ELSE commit_mismatch END,
                      validation_key = ?,
                      updated_at = ?
                WHERE lab_run_id = ?`,
            )
            .run(
              reportedSha,
              reportedSha,
              isCommitMismatch ? 1 : 0,
              isCommitMismatch ? null : computedKey,
              now,
              labRunId,
            );
        } else {
          this.db
            .prepare(
              `UPDATE run_attempts
                  SET target_software_version = COALESCE(?, target_software_version),
                      updated_at = ?
                WHERE attempt_id = ?`,
            )
            .run(req.target_software_version ?? null, now, attemptId);
        }
      }

      const stageRow = this.db
        .prepare("SELECT * FROM attempt_stages WHERE attempt_id = ? AND stage_key = ?")
        .get(attemptId, stageKey) as Record<string, unknown>;
      return { labRunId, stage: this.mapAttemptStage(stageRow) };
    });

    this.emitStream(
      "stage.updated",
      { stage: result.stage },
      { lab_run_id: result.labRunId, attempt_id: attemptId },
    );
    const updatedRun = this.getRun(result.labRunId);
    if (updatedRun) {
      this.emitStream("run.updated", { run: updatedRun }, { lab_run_id: result.labRunId, attempt_id: attemptId });
    }
    return result.stage;
  }

  appendAttemptLogs(attemptId: string, req: WorkerLogBatchRequest): AttemptLogEntry[] {
    if (!Array.isArray(req.lines) || req.lines.length === 0) {
      throw new ValidationError("lines musi być niepustą tablicą wierszy logu.");
    }
    this.reconcileExpiredLeases();

    const result = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const labRunId = String(attempt.lab_run_id);
      const stmt = this.db.prepare(
        `INSERT INTO attempt_logs (attempt_id, stage_key, stream, line, created_at)
         VALUES (?, ?, ?, ?, ?)`,
      );
      const entries: AttemptLogEntry[] = [];
      for (const item of req.lines.slice(0, 500)) {
        const stageKey = typeof item.stage_key === "string" && item.stage_key.trim() ? item.stage_key.trim() : "execution";
        const stream: AttemptLogStream =
          item.stream && VALID_LOG_STREAMS.has(item.stream) ? item.stream : "stdout";
        const line = String(item.line ?? "").slice(0, TestLabStore.MAX_ATTEMPT_LOG_LINE_CHARS);
        const createdAt = typeof item.created_at === "string" && item.created_at ? item.created_at : now;
        const info = stmt.run(attemptId, stageKey, stream, line, createdAt);
        entries.push({
          log_id: Number(info.lastInsertRowid),
          attempt_id: attemptId,
          stage_key: stageKey as AttemptStageKey,
          stream,
          line,
          created_at: createdAt,
        });
      }
      this.trimAttemptLogsUnlocked(attemptId);
      return { labRunId, entries };
    });

    this.emitStream(
      "log.appended",
      { entries: result.entries },
      { lab_run_id: result.labRunId, attempt_id: attemptId },
    );
    return result.entries;
  }

  private trimAttemptLogsUnlocked(attemptId: string): number {
    const countRow = this.db
      .prepare("SELECT COUNT(*) AS cnt FROM attempt_logs WHERE attempt_id = ?")
      .get(attemptId) as { cnt?: number } | undefined;
    if (Number(countRow?.cnt ?? 0) <= TestLabStore.MAX_ATTEMPT_LOG_LINES) {
      return 0;
    }
    const headCutoff = this.db
      .prepare(
        `SELECT log_id FROM attempt_logs
          WHERE attempt_id = ?
          ORDER BY log_id ASC
          LIMIT 1 OFFSET ?`,
      )
      .get(attemptId, TestLabStore.KEEP_HEAD_LOG_LINES - 1) as { log_id?: number } | undefined;
    const tailCutoff = this.db
      .prepare(
        `SELECT log_id FROM attempt_logs
          WHERE attempt_id = ?
          ORDER BY log_id DESC
          LIMIT 1 OFFSET ?`,
      )
      .get(attemptId, TestLabStore.KEEP_TAIL_LOG_LINES - 1) as { log_id?: number } | undefined;
    if (
      headCutoff?.log_id === undefined ||
      tailCutoff?.log_id === undefined ||
      tailCutoff.log_id <= headCutoff.log_id
    ) {
      return 0;
    }
    const del = this.db
      .prepare(
        `DELETE FROM attempt_logs
          WHERE attempt_id = ?
            AND log_id > ?
            AND log_id < ?`,
      )
      .run(attemptId, headCutoff.log_id, tailCutoff.log_id);
    return Number(del.changes ?? 0);
  }

  appendProvisionerLogs(
    attemptId: string,
    lines: readonly { stage_key?: string; stream?: AttemptLogStream; line: string; created_at?: string }[],
  ): AttemptLogEntry[] {
    if (!Array.isArray(lines) || lines.length === 0) return [];
    const attempt = this.db
      .prepare("SELECT lab_run_id FROM run_attempts WHERE attempt_id = ?")
      .get(attemptId) as { lab_run_id: string } | undefined;
    if (!attempt) return [];
    const labRunId = String(attempt.lab_run_id);
    const now = nowIso();
    const entries: AttemptLogEntry[] = [];
    this.runInTransaction(() => {
      const stmt = this.db.prepare(
        `INSERT INTO attempt_logs (attempt_id, stage_key, stream, line, created_at)
         VALUES (?, ?, ?, ?, ?)`,
      );
      for (const item of lines.slice(0, 500)) {
        const stageKey = (item.stage_key?.trim() || "checkout_build") as AttemptStageKey;
        const stream: AttemptLogStream =
          item.stream && VALID_LOG_STREAMS.has(item.stream) ? item.stream : "build";
        const line = String(item.line ?? "").slice(0, TestLabStore.MAX_ATTEMPT_LOG_LINE_CHARS);
        const createdAt = item.created_at || now;
        const info = stmt.run(attemptId, stageKey, stream, line, createdAt);
        entries.push({
          log_id: Number(info.lastInsertRowid),
          attempt_id: attemptId,
          stage_key: stageKey,
          stream,
          line,
          created_at: createdAt,
        });
      }
      this.trimAttemptLogsUnlocked(attemptId);
    });
    this.emitStream("log.appended", { entries }, { lab_run_id: labRunId, attempt_id: attemptId });
    return entries;
  }

  setLiveFrame(attemptId: string, req: WorkerLiveFrameRequest): LiveFrameRecord {
    if (typeof req.content_base64 !== "string" || req.content_base64.length === 0) {
      throw new ValidationError("content_base64 jest wymagany dla podglądu na żywo.");
    }
    const buf = Buffer.from(req.content_base64, "base64");
    if (buf.length === 0 || buf.length > MAX_LIVE_FRAME_BYTES) {
      throw new ValidationError("Rozmiar klatki podglądu musi mieścić się w zakresie 1 B .. 2 MiB.");
    }

    const now = nowIso();
    const attempt = this.assertValidLease(
      attemptId,
      req.worker_id,
      req.lease_token,
      req.lease_generation,
      now,
    );
    const labRunId = String(attempt.lab_run_id);
    const seq = ++this.liveFrameSeq;
    const mimeType = req.mime_type === "image/png" ? "image/png" : "image/jpeg";
    const meta: LiveFrameRecord = {
      attempt_id: attemptId,
      lab_run_id: labRunId,
      seq,
      mime_type: mimeType,
      width: typeof req.width === "number" ? req.width : null,
      height: typeof req.height === "number" ? req.height : null,
      url: typeof req.url === "string" ? req.url : null,
      active_step: typeof req.active_step === "string" ? req.active_step : null,
      active_action: typeof req.active_action === "string" ? req.active_action : null,
      captured_at: typeof req.captured_at === "string" ? req.captured_at : now,
    };

    if (this.liveFrames.size >= MAX_CACHED_LIVE_FRAMES && !this.liveFrames.has(attemptId)) {
      const oldestKey = this.liveFrames.keys().next().value;
      if (oldestKey) this.liveFrames.delete(oldestKey);
    }
    this.liveFrames.set(attemptId, { meta, buffer: buf });
    this.emitStream(
      "live_frame.updated",
      { frame: meta },
      { lab_run_id: labRunId, attempt_id: attemptId },
    );
    return meta;
  }

  getLiveFrame(attemptId: string): StoredLiveFrame | null {
    return this.liveFrames.get(attemptId) ?? null;
  }

  private staticDemagBindings(version: ScenarioVersionRecord) {
    if (version.source_kind !== "mx3" || !version.package_files.includes("reference.mx3")) return null;
    // The version, not a worker-supplied check, selects the protocol. Preserve
    // existing dynamic studies that use the same reference for manual scripts.
    // Verify both files together before trusting the entrypoint to opt out.
    const files = this.verifiedSnapshotFiles(version);
    const entry = files?.[version.entrypoint];
    const source = files?.["reference.mx3"];
    if (!entry || !source) return [];
    if (!hasOnlyStaticProbes(entry)) return null;
    const bindings = analyzeMx3Source(source).static_demag_bindings;
    if (bindings?.length) return bindings;
    // A reference without reproducible demag bindings cannot certify these
    // measurements. Other quantities may have their own manual reporting hook.
    return /\bB_demag\s*\.\s*Average\s*\(/i.test(source) ? [] : null;
  }

  private hasExploratoryFidelityWaiverReview(version: ScenarioVersionRecord): boolean {
    const authorUserId = this.resolveAuthorUserId(version.created_by);
    const reviewRow = this.db
      .prepare(
        `SELECT r.review_id, r.reviewer_user_id, u.rbac_role, u.github_login
           FROM scientific_reviews r
           JOIN users u ON u.user_id = r.reviewer_user_id
          WHERE r.scenario_id = ?
            AND r.version_id = ?
            AND r.review_kind = 'exploratory_fidelity_waiver'
            AND r.reviewer_user_id <> r.author_user_id
            AND r.reviewer_user_id <> ?
            AND u.rbac_role IN ('scientific_reviewer', 'admin')
          ORDER BY r.created_at DESC
          LIMIT 1`,
      )
      .get(version.scenario_id, version.version_id, authorUserId) as
      | { review_id: string; reviewer_user_id: string; rbac_role: string; github_login: string }
      | undefined;
    return Boolean(
      reviewRow &&
        reviewRow.github_login.trim().toLowerCase() !== version.created_by.trim().toLowerCase(),
    );
  }

  private evaluateVersionFidelityDiagnosticsGate(
    version: ScenarioVersionRecord | null,
    isMumaxOracleAttempt: boolean,
  ): {
    readonly state: "clear" | "waived_exploratory" | "blocked";
    readonly codes: readonly string[];
  } {
    if (!version || isMumaxOracleAttempt) {
      return { state: "clear", codes: [] };
    }
    const diagnostics = Array.isArray(version.fidelity_diagnostics)
      ? version.fidelity_diagnostics
      : [];
    const blocking = diagnostics.filter(
      (d) => d && (d.severity === "unsupported" || d.severity === "diverged"),
    );
    if (blocking.length === 0) {
      return { state: "clear", codes: [] };
    }
    const seen = new Set<string>();
    const codes: string[] = [];
    for (const d of blocking) {
      const raw =
        d.code?.trim() || d.symbol?.trim() || d.construct?.trim() || "UNSPECIFIED_DIAGNOSTIC";
      if (!seen.has(raw)) {
        seen.add(raw);
        codes.push(raw);
      }
    }
    const scenarioRow = this.db
      .prepare("SELECT catalog_tier FROM scenarios WHERE scenario_id = ?")
      .get(version.scenario_id) as { catalog_tier?: string | null } | undefined;
    const catalogTier = (scenarioRow?.catalog_tier ?? "exploratory") as CatalogTier;
    if (catalogTier === "exploratory" && this.hasExploratoryFidelityWaiverReview(version)) {
      return { state: "waived_exploratory", codes };
    }
    return { state: "blocked", codes };
  }

  completeWorkerAttempt(
    attemptId: string,
    req: WorkerCompleteAttemptRequest,
    serverTrust?: {
      readonly trustedEquivalentBinaryCommitSha?: string | null;
      readonly trustedEquivalentCheckoutCommitSha?: string | null;
    },
  ): CompleteWorkerAttemptOutcome {
    const run = this.completeAttempt(attemptId, req, serverTrust);
    const attempt = run.attempts.find((a) => a.attempt_id === attemptId) ?? null;
    const result = attempt?.result ?? this.getAttemptResult(attemptId);
    return { run, attempt, result };
  }

  completeAttempt(
    attemptId: string,
    req: WorkerCompleteAttemptRequest,
    serverTrust?: {
      readonly trustedEquivalentBinaryCommitSha?: string | null;
      readonly trustedEquivalentCheckoutCommitSha?: string | null;
    },
  ): LabRunRecord {
    if (req.status !== "completed" && req.status !== "failed" && req.status !== "cancelled") {
      throw new ValidationError("status musi mieć wartość 'completed', 'failed' albo 'cancelled'.", [
        {
          field: "status",
          code: "INVALID_COMPLETION_STATUS",
          message: "Dozwolone statusy zakończenia próby to 'completed', 'failed' albo 'cancelled'.",
        },
      ]);
    }
    if (req.verdict !== undefined && !VALID_VERDICTS.has(req.verdict)) {
      throw new ValidationError(`Nieprawidłowy werdykt '${String(req.verdict)}'.`, [
        {
          field: "verdict",
          code: "INVALID_VERDICT",
          message:
            "Dozwolone werdykty to passed, failed, incomplete, infra_error, timed_out lub cancelled.",
        },
      ]);
    }
    this.reconcileExpiredLeases();

    const completionOutcome = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const version = this.getVersion(String(attempt.version_id));
      const submittedId = typeof attempt.target_execution_id === "string" ? attempt.target_execution_id.trim() : "";
      const reportedId = req.target_execution_id?.trim();
      // Fullmag replaces its provisional ID with the final native run ID.
      // A MuMax3 launch has one immutable ID throughout its lifetime.
      const conflictingOracleId = attempt.solver_engine === "mumax3" &&
        Boolean(submittedId && reportedId && submittedId !== reportedId);
      const targetExecutionId = conflictingOracleId ? submittedId :
        req.target_execution_id === undefined ? submittedId || null : reportedId || null;

      const uploadedArtifacts = this.listAttemptArtifacts(attemptId);
      const artifactByPath = new Map<string, AttemptArtifactRecord>(
        uploadedArtifacts.map((a) => [a.relative_path, a]),
      );

      const workerEvidenceList = Array.isArray(req.evidence) ? req.evidence : [];
      const workerEvidenceByAssertion = new Map<
        string,
        Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">
      >();
      for (const item of workerEvidenceList) {
        workerEvidenceByAssertion.set(item.assertion_id, item);
      }

      const finalEvidenceItems: Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">[] = [];
      const portalIncompleteReasons: string[] = [];

      const findAttemptArtifact = (declaredArtifactPath: string): AttemptArtifactRecord | null => {
        const cleaned = declaredArtifactPath.trim().replace(/\\/g, "/").replace(/^\.\//, "");
        if (artifactByPath.has(cleaned)) return artifactByPath.get(cleaned)!;
        if (cleaned.startsWith("output/") && artifactByPath.has(cleaned.slice("output/".length))) {
          return artifactByPath.get(cleaned.slice("output/".length))!;
        }
        const prefixed = `output/${cleaned}`;
        if (artifactByPath.has(prefixed)) return artifactByPath.get(prefixed)!;
        return null;
      };

      const attemptJsonCache = new Map<string, CachedJsonArtifactLoadResult>();
      const attemptSeriesCache = new Map<
        string,
        { readonly parsed: ParsedSeriesTable; readonly record: AttemptArtifactRecord } | null
      >();

      let executionManifest: {
        stages_provenance?: readonly StageProvenanceRecord[] | null;
        fem_gpu_receipt?: FemGpuExecutionReceiptV1 | null;
      } | null = null;
      if (req.stages_provenance === undefined || req.fem_gpu_receipt === undefined) {
        const manifestArt =
          findAttemptArtifact("fullmag_execution.json") ??
          findAttemptArtifact("execution_manifest.json");
        if (manifestArt && manifestArt.producer === "worker") {
          const manifestFile = this.readAttemptArtifactFile(attemptId, manifestArt.relative_path);
          if (manifestFile && sha256Buffer(manifestFile.content) === manifestArt.sha256) {
            executionManifest = parseJsonObjectSafe<{
              stages_provenance?: readonly StageProvenanceRecord[] | null;
              fem_gpu_receipt?: FemGpuExecutionReceiptV1 | null;
            }>(manifestFile.content.toString("utf8"));
          }
        }
      }
      const stagesProvenance: readonly StageProvenanceRecord[] | null = Array.isArray(
        req.stages_provenance,
      )
        ? req.stages_provenance
        : Array.isArray(executionManifest?.stages_provenance)
          ? executionManifest.stages_provenance
          : null;
      const femGpuReceipt: FemGpuExecutionReceiptV1 | null =
        req.fem_gpu_receipt !== undefined
          ? (req.fem_gpu_receipt ?? null)
          : executionManifest?.fem_gpu_receipt &&
              typeof executionManifest.fem_gpu_receipt === "object" &&
              !Array.isArray(executionManifest.fem_gpu_receipt)
            ? executionManifest.fem_gpu_receipt
            : null;
      const stagesProvenanceJson = stagesProvenance ? JSON.stringify(stagesProvenance) : null;
      const femGpuReceiptJson = femGpuReceipt ? JSON.stringify(femGpuReceipt) : null;

      const evaluateNumericAssertionFromArtifacts = (
        assertion: NumericCloseAssertion,
      ): {
        evidence: Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id"> | null;
        incompleteReason: string | null;
      } => {
        const loadedActual = this.readCachedAttemptJsonArtifactInternal(
          attemptId,
          assertion.actual.artifact,
          {
            uploadedArtifacts,
            jsonCache: attemptJsonCache,
          },
        );
        if (loadedActual.status === "missing") {
          return {
            evidence: null,
            incompleteReason: `MISSING_ACTUAL_ARTIFACT:${assertion.assertion_id}:${assertion.actual.artifact}`,
          };
        }
        if (loadedActual.status === "invalid_json") {
          return {
            evidence: {
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "numeric.close",
              artifact_path: loadedActual.record.relative_path,
              artifact_sha256: loadedActual.record.sha256,
              reference_id: null,
              expected: null,
              observed: null,
              deviation: { reason: "INVALID_ACTUAL_JSON" },
              passed: false,
              observed_at: now,
            },
            incompleteReason: null,
          };
        }

        const actualArtifact = loadedActual.record;
        const actualJson = loadedActual.value;
        const refSha = assertion.reference.sha256?.trim().toLowerCase() ?? "";

        let extractedActual = extractNumericPayloadField(
          actualJson,
          assertion.actual.field,
          assertion.unit,
        );
        if (
          !extractedActual &&
          assertion.actual.artifact === "observables.json" &&
          (assertion.actual.field === "t_mx_zero_s" ||
            assertion.actual.field === "mx_zero_crossing_s")
        ) {
          const seriesForCrossing = this.readParsedAttemptSeriesInternal(attemptId, undefined, {
            seriesCache: attemptSeriesCache,
            uploadedArtifacts,
          });
          const mxCurve = seriesForCrossing?.parsed.columns.mx;
          if (seriesForCrossing && mxCurve) {
            const xs = seriesForCrossing.parsed.xValues;
            const ys = mxCurve;
            const nPts = Math.min(xs.length, ys.length);

            let stageStartOffsetS = 0;
            const rawSeriesLoaded = this.readCachedAttemptJsonArtifactInternal(
              attemptId,
              "series.json",
              { uploadedArtifacts, jsonCache: attemptJsonCache },
            );
            if (
              rawSeriesLoaded.status === "ok" &&
              rawSeriesLoaded.value &&
              typeof rawSeriesLoaded.value === "object" &&
              !Array.isArray(rawSeriesLoaded.value)
            ) {
              const boundaries = (rawSeriesLoaded.value as Record<string, unknown>)
                .stage_boundaries;
              if (Array.isArray(boundaries) && boundaries.length >= 2 && nPts >= 2) {
                const lastBnd = boundaries[boundaries.length - 1] as
                  | Record<string, unknown>
                  | undefined;
                const explicitStart =
                  typeof lastBnd?.t_start === "number" && Number.isFinite(lastBnd.t_start)
                    ? lastBnd.t_start
                    : typeof lastBnd?.t_start_s === "number" && Number.isFinite(lastBnd.t_start_s)
                      ? lastBnd.t_start_s
                      : null;
                let priorDurationS = 0;
                for (let bIdx = 0; bIdx < boundaries.length - 1; bIdx += 1) {
                  const bnd = boundaries[bIdx] as Record<string, unknown> | undefined;
                  const endObj = bnd?.end as Record<string, unknown> | undefined;
                  const startObj = bnd?.start as Record<string, unknown> | undefined;
                  const endT =
                    typeof endObj?.time === "number" && Number.isFinite(endObj.time)
                      ? endObj.time
                      : 0;
                  const startT =
                    typeof startObj?.time === "number" && Number.isFinite(startObj.time)
                      ? startObj.time
                      : 0;
                  priorDurationS += Math.max(0, endT - Math.min(0, startT));
                }
                const lastEndObj = lastBnd?.end as Record<string, unknown> | undefined;
                const lastSpanS =
                  typeof lastEndObj?.time === "number" && Number.isFinite(lastEndObj.time)
                    ? lastEndObj.time
                    : 0;
                const candidateOffsetS =
                  explicitStart !== null && explicitStart > 0 ? explicitStart : priorDurationS;
                const lastX = xs[nPts - 1]!;
                if (
                  candidateOffsetS > 0 &&
                  lastX > candidateOffsetS + 1.0e-15 &&
                  (lastSpanS <= 0 || lastX > lastSpanS * 1.05)
                ) {
                  stageStartOffsetS = candidateOffsetS;
                }
              }
            }

            for (let k = 1; k < nPts; k += 1) {
              const t0 = xs[k - 1]!;
              const t1 = xs[k]!;
              if (stageStartOffsetS > 0 && t0 < stageStartOffsetS - 1.0e-15) {
                continue;
              }
              const v0 = ys[k - 1]!;
              const v1 = ys[k]!;
              if (
                Number.isFinite(t0) &&
                Number.isFinite(t1) &&
                Number.isFinite(v0) &&
                Number.isFinite(v1) &&
                t1 > t0 &&
                ((v0 > 0 && v1 <= 0) || (v0 < 0 && v1 >= 0))
              ) {
                const denom = v0 - v1;
                const crossingS =
                  t0 + (denom !== 0 ? v0 / denom : 0) * (t1 - t0) - stageStartOffsetS;
                extractedActual = { value: Math.max(0, crossingS), unit: "s" };
                break;
              }
            }
          }
        }
        if (!extractedActual) {
          return {
            evidence: null,
            incompleteReason: `MISSING_ACTUAL_FIELD:${assertion.assertion_id}:${assertion.actual.field}`,
          };
        }

        const actualUnit = (extractedActual.unit ?? assertion.unit).trim();

        // Support inline expected_value (scalar or vector) when no external reference artifact SHA is pinned.
        if (!refSha && isValidInlineExpectedNumericValue(assertion.expected_value)) {
          const scaleFloor = this.resolveAttemptEnergyScaleForUnitInternal({
            attemptId,
            unit: assertion.unit,
            actualPayload: actualJson,
            uploadedArtifacts,
            jsonCache: attemptJsonCache,
          });
          const comparison = evaluateNumericClose({
            actual: extractedActual.value,
            reference: assertion.expected_value,
            atol: assertion.atol,
            rtol: assertion.rtol,
            norm: assertion.norm,
            toleranceProfile: assertion.tolerance_profile ?? null,
            scaleFloor,
            actualUnit,
            referenceUnit: assertion.unit,
            expectedUnit: assertion.unit,
          });
          return {
            evidence: {
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "numeric.close",
              artifact_path: actualArtifact.relative_path,
              artifact_sha256: actualArtifact.sha256,
              reference_id: null,
              expected: {
                value: assertion.expected_value,
                unit: assertion.unit,
                field: assertion.reference.field,
              },
              observed: {
                value: extractedActual.value,
                unit: actualUnit,
                field: assertion.actual.field,
              },
              deviation: {
                max_deviation: comparison.maxDeviation,
                allowed_tolerance: comparison.allowedTolerance,
                worst_index: comparison.worstIndex,
                reason: comparison.reason,
                norm: assertion.norm ?? "linf",
                tolerance_profile: assertion.tolerance_profile ?? null,
                atol: assertion.atol,
                rtol: assertion.rtol,
                actual_unit: actualUnit,
                reference_unit: assertion.unit,
                assertion_unit: assertion.unit,
              },
              passed: comparison.passed,
              observed_at: now,
            },
            incompleteReason: null,
          };
        }

        if (!refSha) {
          return {
            evidence: null,
            incompleteReason: `MISSING_REFERENCE_ARTIFACT:${assertion.assertion_id}:NO_SHA256`,
          };
        }

        const refRecord = this.getReferenceArtifact(refSha);
        if (!refRecord) {
          return {
            evidence: null,
            incompleteReason: `MISSING_REFERENCE_ARTIFACT:${assertion.assertion_id}:${refSha}`,
          };
        }

        const refFullPath = path.resolve(this.artifactsDir, refRecord.storage_path);
        if (!existsSync(refFullPath)) {
          return {
            evidence: null,
            incompleteReason: `MISSING_REFERENCE_FILE:${assertion.assertion_id}:${refSha}`,
          };
        }

        const refBytes = readFileSync(refFullPath);
        const actualRefSha = sha256Buffer(refBytes);
        if (actualRefSha !== refSha) {
          return {
            evidence: null,
            incompleteReason: `REFERENCE_SHA_MISMATCH:${assertion.assertion_id}`,
          };
        }

        let refJson: unknown;
        try {
          refJson = JSON.parse(refBytes.toString("utf8"));
        } catch {
          return {
            evidence: null,
            incompleteReason: `INVALID_REFERENCE_JSON:${assertion.assertion_id}`,
          };
        }

        const extractedRef = extractNumericPayloadField(
          refJson,
          assertion.reference.field,
          refRecord.unit,
        );
        if (!extractedRef) {
          return {
            evidence: null,
            incompleteReason: `MISSING_REFERENCE_FIELD:${assertion.assertion_id}:${assertion.reference.field}`,
          };
        }

        const refRecordUnit = refRecord.unit.trim();
        const refPayloadUnit = extractedRef.unit?.trim() ?? null;
        const refUnitConflict = Boolean(refPayloadUnit && refRecordUnit && refPayloadUnit !== refRecordUnit);
        const referenceUnit = refUnitConflict
          ? `${refPayloadUnit}!=${refRecordUnit}`
          : (refPayloadUnit ?? refRecordUnit);

        const scaleFloor = this.resolveAttemptEnergyScaleForUnitInternal({
          attemptId,
          unit: assertion.unit,
          actualPayload: actualJson,
          referencePayload: refJson,
          uploadedArtifacts,
          jsonCache: attemptJsonCache,
        });

        const comparison = evaluateNumericClose({
          actual: extractedActual.value,
          reference: extractedRef.value,
          atol: assertion.atol,
          rtol: assertion.rtol,
          norm: assertion.norm,
          toleranceProfile: assertion.tolerance_profile ?? null,
          scaleFloor,
          actualUnit,
          referenceUnit,
          expectedUnit: assertion.unit,
        });

        return {
          evidence: {
            assertion_id: assertion.assertion_id,
            producer_id: "portal-verifier",
            target_execution_id: targetExecutionId,
            kind: "numeric.close",
            artifact_path: actualArtifact.relative_path,
            artifact_sha256: actualArtifact.sha256,
            reference_id: refRecord.reference_id,
            expected: {
              value: extractedRef.value,
              unit: refPayloadUnit ?? refRecordUnit,
              reference_sha256: refSha,
              field: assertion.reference.field,
            },
            observed: {
              value: extractedActual.value,
              unit: actualUnit,
              field: assertion.actual.field,
            },
            deviation: {
              max_deviation: comparison.maxDeviation,
              allowed_tolerance: comparison.allowedTolerance,
              worst_index: comparison.worstIndex,
              reason: comparison.reason,
              atol: assertion.atol,
              rtol: assertion.rtol,
              actual_unit: actualUnit,
              reference_unit: refPayloadUnit ?? refRecordUnit,
              assertion_unit: assertion.unit,
            },
            passed: comparison.passed,
            observed_at: now,
          },
          incompleteReason: null,
        };
      };

      const attemptCampId =
        typeof attempt.campaign_id === "string" && attempt.campaign_id.trim()
          ? attempt.campaign_id.trim()
          : null;
      const attemptReqSpecForAssertions = parseJsonObjectSafe<SolverExecutionSpec>(
        attempt.requested_solver_spec_json,
      );
      const attemptSolverEngine =
        attempt.solver_engine === null || attempt.solver_engine === undefined
          ? null
          : String(attempt.solver_engine);
      const attemptMembership = attemptCampId
        ? this.getCampaignMembershipInternal(attemptCampId)
        : null;
      const currentSweepValueForAssertions =
        typeof attempt.sweep_param_value === "string" && attempt.sweep_param_value.trim()
          ? attempt.sweep_param_value.trim()
          : (attemptReqSpecForAssertions?.sweep_param_value ?? null);
      const isNonFinestSweepPoint = this.isNonFinestCampaignSweepPointInternal({
        campaignId: attemptCampId,
        requestedSpec: attemptReqSpecForAssertions,
        solverEngine: attemptSolverEngine,
      });

      const readParsedAttemptSeries = (
        targetAttemptId: string,
        preferredArtifact?: string,
      ): { readonly parsed: ParsedSeriesTable; readonly record: AttemptArtifactRecord } | null =>
        this.readParsedAttemptSeriesInternal(targetAttemptId, preferredArtifact, {
          seriesCache: attemptSeriesCache,
          uploadedArtifacts: targetAttemptId === attemptId ? uploadedArtifacts : undefined,
        });

      const deferredPerfAssertions: PerfRegressionAssertion[] = [];

      const evidenceTier: EvidenceTier = version?.evidence_tier ?? "legacy_compat";
      const requiresSolver =
        version !== null &&
        evidenceTier !== "source_unit" &&
        (version.mode === "solver_headless" ||
          (version.mode === "ui" && version.ui_scope === "interface_and_solver"));

      const fidelityChecks: FidelityCheckRecord[] = Array.isArray(req.fidelity_checks)
        ? req.fidelity_checks.filter((c) => c && c.check_id !== ENERGY_RATIO_CERTIFICATE && c.check_id !== STATIC_DEMAG_CERTIFICATE)
        : [];
      if (
        version &&
        requiresSolver &&
        req.status === "completed" &&
        attempt.solver_engine !== "mumax3"
      ) {
        const readProof = (name: string) => {
          const record = findAttemptArtifact(name);
          if (!record || record.producer !== "worker") return null;
          const file = this.readAttemptArtifactFile(attemptId, record.relative_path);
          if (!file || sha256Buffer(file.content) !== record.sha256) return null;
          return parseJsonObjectSafe<Record<string, unknown>>(file.content.toString("utf8"));
        };
        if (hasEnergyRatioAssertion(version.manifest.assertions)) {
          fidelityChecks.push(
            verifyEnergyRatio({
              checks: fidelityChecks,
              target: targetExecutionId,
              resolved: req.resolved_solver_spec ?? null,
              requestedIntegrator: attemptReqSpecForAssertions?.integrator ?? null,
              requestedStepSeconds: requestedStudyTimestepSeconds(attemptReqSpecForAssertions),
              observables: readProof("observables.json"),
              series: readProof("series.json"),
            }),
          );
        }
        const bindings = this.staticDemagBindings(version);
        if (bindings) {
          fidelityChecks.push(verifyStaticDemag({
            bindings, checks: fidelityChecks, target: targetExecutionId,
            observables: readProof("observables.json"), series: readProof("series.json"),
          }));
        }
      }

      const isMumaxOracleAttempt =
        attempt.solver_engine === "mumax3" ||
        attemptReqSpecForAssertions?.engine === "mumax3" ||
        req.resolved_solver_spec?.engine === "mumax3";
      const fidelityDiagGate = this.evaluateVersionFidelityDiagnosticsGate(
        version,
        isMumaxOracleAttempt,
      );
      let effectiveExplicitFidelityStatus: FidelityStatusKind | null = req.fidelity_status ?? null;
      if (fidelityDiagGate.state === "blocked") {
        effectiveExplicitFidelityStatus = "blocked_by_fidelity";
      } else if (fidelityDiagGate.state === "waived_exploratory") {
        if (
          effectiveExplicitFidelityStatus !== "diverged" &&
          effectiveExplicitFidelityStatus !== "blocked_by_fidelity"
        ) {
          effectiveExplicitFidelityStatus = "warning";
        }
      }

      if (version) {
        const handledIds = new Set<string>();
        const evidenceDiscretization =
          req.resolved_solver_spec?.discretization ?? attemptReqSpecForAssertions?.discretization;
        for (const declared of version.manifest.assertions) {
          const assertion = resolveAssertionLimits(declared, evidenceDiscretization);
          if (assertion.kind === "numeric.close") {
            if (req.status === "completed") {
              handledIds.add(assertion.assertion_id);
              if (assertion.apply_on_sweep === "finest_only" && isNonFinestSweepPoint) {
                const res = evaluateNumericAssertionFromArtifacts(assertion);
                finalEvidenceItems.push(
                  res.evidence
                    ? {
                        ...res.evidence,
                        deviation: {
                          ...(res.evidence.deviation ?? {}),
                          note: "SKIPPED_NON_FINEST_SWEEP_POINT",
                          apply_on_sweep: "finest_only",
                        },
                        passed: true,
                      }
                    : {
                        assertion_id: assertion.assertion_id,
                        producer_id: "portal-verifier",
                        target_execution_id: targetExecutionId,
                        kind: "numeric.close",
                        artifact_path: null,
                        artifact_sha256: null,
                        reference_id: null,
                        expected: { field: assertion.reference.field, unit: assertion.unit },
                        observed: null,
                        deviation: {
                          note: "SKIPPED_NON_FINEST_SWEEP_POINT",
                          apply_on_sweep: "finest_only",
                        },
                        passed: true,
                        observed_at: now,
                      },
                );
                continue;
              }
              // Unconditionally verify numeric.close against uploaded attempt artifacts and approved reference_artifacts.
              const res = evaluateNumericAssertionFromArtifacts(assertion);
              if (res.evidence) {
                finalEvidenceItems.push(res.evidence);
              }
              if (res.incompleteReason) {
                portalIncompleteReasons.push(res.incompleteReason);
              }
              continue;
            }
          } else if (assertion.kind === "parity.close") {
            if (req.status === "completed") {
              handledIds.add(assertion.assertion_id);
              const parityAssertion = assertion as ParityCloseAssertion;
              const isCurrentBaseline = this.isBaselineRunForParityAssertion({
                assertion: parityAssertion,
                labRunId: String(attempt.lab_run_id),
                solverEngine: attemptSolverEngine,
                requestedSpec: attemptReqSpecForAssertions,
                campaignBaselineRunId: attemptMembership?.baselineRunId ?? null,
              });
              if (
                !isCurrentBaseline &&
                parityAssertion.apply_on_sweep === "finest_only" &&
                isNonFinestSweepPoint
              ) {
                finalEvidenceItems.push({
                  assertion_id: parityAssertion.assertion_id,
                  producer_id: "portal-verifier",
                  target_execution_id: targetExecutionId,
                  kind: "parity.close",
                  artifact_path: null,
                  artifact_sha256: null,
                  reference_id: null,
                  expected: {
                    field: parityAssertion.baseline.field,
                    unit: parityAssertion.unit,
                  },
                  observed: null,
                  deviation: {
                    note: "SKIPPED_NON_FINEST_SWEEP_POINT",
                    apply_on_sweep: "finest_only",
                  },
                  passed: true,
                  observed_at: now,
                });
                continue;
              }
              const loadedActual = this.readCachedAttemptJsonArtifactInternal(
                attemptId,
                parityAssertion.actual.artifact,
                {
                  uploadedArtifacts,
                  jsonCache: attemptJsonCache,
                },
              );
              if (loadedActual.status === "missing") {
                portalIncompleteReasons.push(
                  `MISSING_ACTUAL_ARTIFACT:${parityAssertion.assertion_id}:${parityAssertion.actual.artifact}`,
                );
                continue;
              }
              const actualArtifact = loadedActual.record;
              const actualJson = loadedActual.status === "ok" ? loadedActual.value : null;
              const campId = attemptCampId;
              const attemptReqSpec = attemptReqSpecForAssertions;
              const targetField = isCurrentBaseline
                ? parityAssertion.baseline.field
                : parityAssertion.actual.field;
              const targetValue = actualJson
                ? extractNumericPayloadField(actualJson, targetField, parityAssertion.unit)
                : null;
              const observedField = !targetValue && isCurrentBaseline ? parityAssertion.actual.field : targetField;
              const extractedActual = targetValue ?? (actualJson && observedField !== targetField
                ? extractNumericPayloadField(actualJson, observedField, parityAssertion.unit)
                : null);
              if (!extractedActual) {
                portalIncompleteReasons.push(
                  `MISSING_ACTUAL_FIELD:${parityAssertion.assertion_id}:${targetField}`,
                );
                continue;
              }
              const defaultBaselineLabel =
                parityAssertion.baseline.variant_id ?? parityAssertion.baseline.source;
              const currentSweepValue = currentSweepValueForAssertions;

              if (isCurrentBaseline) {
                // Baseline / MuMax3 oracle run itself: record observed reference metric cleanly.
                finalEvidenceItems.push({
                  assertion_id: parityAssertion.assertion_id,
                  producer_id: "portal-verifier",
                  target_execution_id: targetExecutionId,
                  kind: "parity.close",
                  artifact_path: actualArtifact.relative_path,
                  artifact_sha256: actualArtifact.sha256,
                  reference_id: null,
                  expected: {
                    baseline_variant: defaultBaselineLabel,
                    field: parityAssertion.baseline.field,
                    unit: parityAssertion.unit,
                  },
                  observed: {
                    value: extractedActual.value,
                    unit: extractedActual.unit ?? parityAssertion.unit,
                    field: observedField,
                  },
                  deviation: { note: "BASELINE_RECORDED" },
                  passed: true,
                  observed_at: now,
                });
              } else {
                const baselineMatch = this.findParityBaselineMetricInternal({
                  campaignId: campId,
                  versionId: String(attempt.version_id),
                  currentLabRunId: String(attempt.lab_run_id),
                  assertion: parityAssertion,
                  sweepParamValue: currentSweepValue,
                  sweepSpec: attemptReqSpec,
                });
                if (baselineMatch) {
                  const scaleFloor = this.resolveAttemptEnergyScaleForUnitInternal({
                    attemptId,
                    unit: parityAssertion.unit,
                    actualPayload: actualJson,
                    referencePayload: baselineMatch.baselinePayload,
                    baselineAttemptId: baselineMatch.baselineAttemptId,
                    uploadedArtifacts,
                    jsonCache: attemptJsonCache,
                  });
                  const cmp = evaluateNumericClose({
                    actual: extractedActual.value,
                    reference: baselineMatch.value,
                    atol: parityAssertion.atol,
                    rtol: parityAssertion.rtol,
                    norm: parityAssertion.norm,
                    toleranceProfile: parityAssertion.tolerance_profile ?? null,
                    scaleFloor,
                    actualUnit: extractedActual.unit ?? parityAssertion.unit,
                    referenceUnit: baselineMatch.unit,
                    expectedUnit: parityAssertion.unit,
                  });
                  finalEvidenceItems.push({
                    assertion_id: parityAssertion.assertion_id,
                    producer_id: "portal-verifier",
                    target_execution_id: targetExecutionId,
                    kind: "parity.close",
                    artifact_path: actualArtifact.relative_path,
                    artifact_sha256: actualArtifact.sha256,
                    reference_id: null,
                    expected: {
                      value: baselineMatch.value,
                      baseline_variant: baselineMatch.label,
                      baseline_run_id: baselineMatch.baselineRunId,
                      field: parityAssertion.baseline.field,
                      unit: baselineMatch.unit,
                    },
                    observed: {
                      value: extractedActual.value,
                      unit: extractedActual.unit ?? parityAssertion.unit,
                      field: parityAssertion.actual.field,
                    },
                    deviation: {
                      max_deviation: cmp.maxDeviation,
                      allowed_tolerance: cmp.allowedTolerance,
                      worst_index: cmp.worstIndex,
                      reason: cmp.reason,
                      norm: parityAssertion.norm ?? "linf",
                      tolerance_profile: parityAssertion.tolerance_profile ?? null,
                      atol: parityAssertion.atol,
                      rtol: parityAssertion.rtol,
                    },
                    passed: cmp.passed,
                    observed_at: now,
                  });
                } else {
                  // Never emit false-green before baseline completes: mark pending so verdict is incomplete until baseline completes.
                  const pendingScaleFloor = this.resolveAttemptEnergyScaleForUnitInternal({
                    attemptId,
                    unit: parityAssertion.unit,
                    actualPayload: actualJson,
                    uploadedArtifacts,
                    jsonCache: attemptJsonCache,
                  });
                  portalIncompleteReasons.push(`BASELINE_PENDING:${parityAssertion.assertion_id}`);
                  finalEvidenceItems.push({
                    assertion_id: parityAssertion.assertion_id,
                    producer_id: "portal-verifier",
                    target_execution_id: targetExecutionId,
                    kind: "parity.close",
                    artifact_path: actualArtifact.relative_path,
                    artifact_sha256: actualArtifact.sha256,
                    reference_id: null,
                    expected: {
                      baseline_variant: defaultBaselineLabel,
                      field: parityAssertion.baseline.field,
                      unit: parityAssertion.unit,
                    },
                    observed: {
                      value: extractedActual.value,
                      unit: extractedActual.unit ?? parityAssertion.unit,
                      field: parityAssertion.actual.field,
                      ...(pendingScaleFloor !== null ? { scale_floor: pendingScaleFloor } : {}),
                    },
                    deviation: { reason: "BASELINE_PENDING" },
                    passed: false,
                    observed_at: now,
                  });
                }
              }
              continue;
            }
          } else if (assertion.kind === "series.close" && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            const isCurrentBaseline = this.isBaselineRunForSourceInternal({
              baselineSource: assertion.baseline_source,
              baselineVariantId: assertion.baseline_variant_id ?? null,
              labRunId: String(attempt.lab_run_id),
              solverEngine: attemptSolverEngine,
              requestedSpec: attemptReqSpecForAssertions,
              campaignBaselineRunId: attemptMembership?.baselineRunId ?? null,
            });
            if (
              !isCurrentBaseline &&
              assertion.apply_on_sweep === "finest_only" &&
              isNonFinestSweepPoint
            ) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "series.close",
                artifact_path: null,
                artifact_sha256: null,
                reference_id: null,
                expected: { metric: assertion.metric, unit: assertion.unit },
                observed: null,
                deviation: {
                  note: "SKIPPED_NON_FINEST_SWEEP_POINT",
                  apply_on_sweep: "finest_only",
                },
                passed: true,
                observed_at: now,
              });
              continue;
            }

            const seriesLoaded = readParsedAttemptSeries(attemptId, assertion.artifact);
            if (!seriesLoaded) {
              portalIncompleteReasons.push(
                `MISSING_SERIES_ARTIFACT:${assertion.assertion_id}:${assertion.artifact ?? "series.json"}`,
              );
              continue;
            }
            const candCol = seriesLoaded.parsed.columns[assertion.metric];
            if (!candCol) {
              portalIncompleteReasons.push(
                `MISSING_SERIES_METRIC:${assertion.assertion_id}:${assertion.metric}`,
              );
              continue;
            }

            if (isCurrentBaseline) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "series.close",
                artifact_path: seriesLoaded.record.relative_path,
                artifact_sha256: seriesLoaded.record.sha256,
                reference_id: null,
                expected: {
                  baseline_source: assertion.baseline_source,
                  metric: assertion.metric,
                  unit: assertion.unit,
                },
                observed: {
                  metric: assertion.metric,
                  unit: seriesLoaded.parsed.units[assertion.metric] ?? assertion.unit,
                  point_count: candCol.length,
                },
                deviation: { note: "BASELINE_RECORDED" },
                passed: true,
                observed_at: now,
              });
              continue;
            }

            const candidateCurve: SeriesCurve = {
              x: seriesLoaded.parsed.xValues,
              y: candCol,
              unit: seriesLoaded.parsed.units[assertion.metric] ?? assertion.unit,
              xUnit: seriesLoaded.parsed.xUnit,
            };
            const baselineSeries = this.findBaselineSeriesCurveInternal({
              campaignId: attemptCampId,
              versionId: String(attempt.version_id),
              currentLabRunId: String(attempt.lab_run_id),
              assertion,
              candidateSeries: seriesLoaded.parsed,
              sweepParamValue: currentSweepValueForAssertions,
              sweepSpec: attemptReqSpecForAssertions,
              seriesCache: attemptSeriesCache,
            });
            if (baselineSeries) {
              const outcome = evaluateSeriesClose(
                baselineSeries.curve,
                candidateCurve,
                assertion,
              );
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "series.close",
                artifact_path: seriesLoaded.record.relative_path,
                artifact_sha256: seriesLoaded.record.sha256,
                reference_id: null,
                expected: {
                  ...outcome.expected,
                  baseline_variant: baselineSeries.label,
                  baseline_run_id: baselineSeries.baselineRunId,
                },
                observed: outcome.observed,
                deviation: outcome.deviation,
                passed: outcome.passed,
                observed_at: now,
              });
            } else {
              portalIncompleteReasons.push(`BASELINE_PENDING:${assertion.assertion_id}`);
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "series.close",
                artifact_path: seriesLoaded.record.relative_path,
                artifact_sha256: seriesLoaded.record.sha256,
                reference_id: null,
                expected: {
                  baseline_source: assertion.baseline_source,
                  metric: assertion.metric,
                  unit: assertion.unit,
                },
                observed: {
                  metric: assertion.metric,
                  unit: candidateCurve.unit,
                  point_count: candCol.length,
                },
                deviation: { reason: "BASELINE_PENDING" },
                passed: false,
                observed_at: now,
              });
            }
            continue;
          } else if (assertion.kind === "field3d.close" && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            const isCurrentBaseline = this.isBaselineRunForSourceInternal({
              baselineSource: assertion.baseline_source,
              baselineVariantId: assertion.baseline_variant_id ?? null,
              labRunId: String(attempt.lab_run_id),
              solverEngine: attemptSolverEngine,
              requestedSpec: attemptReqSpecForAssertions,
              campaignBaselineRunId: attemptMembership?.baselineRunId ?? null,
            });
            if (
              !isCurrentBaseline &&
              assertion.apply_on_sweep === "finest_only" &&
              isNonFinestSweepPoint
            ) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "field3d.close",
                artifact_path: null,
                artifact_sha256: null,
                reference_id: null,
                expected: { quantity: assertion.quantity, invariance: assertion.invariance },
                observed: null,
                deviation: {
                  note: "SKIPPED_NON_FINEST_SWEEP_POINT",
                  apply_on_sweep: "finest_only",
                },
                passed: true,
                observed_at: now,
              });
              continue;
            }

            const declaredPath =
              assertion.artifact && !assertion.artifact.toLowerCase().endsWith(".ovf")
                ? assertion.artifact
                : "field3d_comparison.json";
            let loadedReport = this.readCachedAttemptJsonArtifactInternal(
              attemptId,
              declaredPath,
              {
                uploadedArtifacts,
                jsonCache: attemptJsonCache,
              },
            );
            if (loadedReport.status === "missing" && declaredPath !== "field3d_comparison.json") {
              loadedReport = this.readCachedAttemptJsonArtifactInternal(
                attemptId,
                "field3d_comparison.json",
                {
                  uploadedArtifacts,
                  jsonCache: attemptJsonCache,
                },
              );
            }

            if (
              loadedReport.status === "missing" &&
              (isCurrentBaseline || attemptSolverEngine === "mumax3")
            ) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "field3d.close",
                artifact_path: null,
                artifact_sha256: null,
                reference_id: null,
                expected: {
                  baseline_source: assertion.baseline_source,
                  quantity: assertion.quantity,
                },
                observed: { quantity: assertion.quantity },
                deviation: { note: "BASELINE_RECORDED" },
                passed: true,
                observed_at: now,
              });
              continue;
            }

            if (loadedReport.status === "missing") {
              portalIncompleteReasons.push(
                `MISSING_FIELD3D_REPORT:${assertion.assertion_id}:${declaredPath}`,
              );
              continue;
            }
            const reportArt = loadedReport.record;
            const reportJson =
              loadedReport.status === "ok" &&
              loadedReport.value &&
              typeof loadedReport.value === "object" &&
              !Array.isArray(loadedReport.value)
                ? (loadedReport.value as Field3dComparisonReport)
                : null;
            if (!reportJson) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "field3d.close",
                artifact_path: reportArt.relative_path,
                artifact_sha256: reportArt.sha256,
                reference_id: null,
                expected: { quantity: assertion.quantity },
                observed: null,
                deviation: { reason: "INVALID_FIELD3D_REPORT" },
                passed: false,
                observed_at: now,
              });
              continue;
            }

            const outcome = evaluateField3dClose(reportJson, assertion);
            finalEvidenceItems.push({
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "field3d.close",
              artifact_path: reportArt.relative_path,
              artifact_sha256: reportArt.sha256,
              reference_id: null,
              expected: outcome.expected,
              observed: outcome.observed,
              deviation: outcome.deviation,
              passed: outcome.passed,
              observed_at: now,
            });
            continue;
          } else if (assertion.kind === "spectrum.peaks" && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            const needsBaselineSpectrum =
              Boolean(assertion.baseline_source) &&
              assertion.baseline_source !== "analytical" &&
              !(Array.isArray(assertion.expected_peaks_ghz) && assertion.expected_peaks_ghz.length > 0) &&
              !assertion.dispersion_relation;
            const isCurrentBaseline =
              needsBaselineSpectrum &&
              this.isBaselineRunForSourceInternal({
                baselineSource: assertion.baseline_source!,
                baselineVariantId: assertion.baseline_variant_id ?? null,
                labRunId: String(attempt.lab_run_id),
                solverEngine: attemptSolverEngine,
                requestedSpec: attemptReqSpecForAssertions,
                campaignBaselineRunId: attemptMembership?.baselineRunId ?? null,
              });

            if (
              !isCurrentBaseline &&
              assertion.apply_on_sweep === "finest_only" &&
              isNonFinestSweepPoint
            ) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "spectrum.peaks",
                artifact_path: null,
                artifact_sha256: null,
                reference_id: null,
                expected: { artifact: assertion.artifact },
                observed: null,
                deviation: {
                  note: "SKIPPED_NON_FINEST_SWEEP_POINT",
                  apply_on_sweep: "finest_only",
                },
                passed: true,
                observed_at: now,
              });
              continue;
            }

            const specPath = assertion.artifact || "spectrum.json";
            const loadedSpec = this.readCachedAttemptJsonArtifactInternal(attemptId, specPath, {
              uploadedArtifacts,
              jsonCache: attemptJsonCache,
            });
            if (loadedSpec.status === "missing") {
              portalIncompleteReasons.push(
                `MISSING_SPECTRUM_ARTIFACT:${assertion.assertion_id}:${specPath}`,
              );
              continue;
            }
            const specArt = loadedSpec.record;
            const specJson =
              loadedSpec.status === "ok" &&
              loadedSpec.value &&
              typeof loadedSpec.value === "object" &&
              !Array.isArray(loadedSpec.value)
                ? (loadedSpec.value as SpectrumArtifact)
                : null;
            if (!specJson) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "spectrum.peaks",
                artifact_path: specArt.relative_path,
                artifact_sha256: specArt.sha256,
                reference_id: null,
                expected: null,
                observed: null,
                deviation: { reason: "INVALID_SPECTRUM_JSON" },
                passed: false,
                observed_at: now,
              });
              continue;
            }

            if (isCurrentBaseline) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "spectrum.peaks",
                artifact_path: specArt.relative_path,
                artifact_sha256: specArt.sha256,
                reference_id: null,
                expected: { baseline_source: assertion.baseline_source },
                observed: specJson,
                deviation: { note: "BASELINE_RECORDED" },
                passed: true,
                observed_at: now,
              });
              continue;
            }

            let baselineSpectrum: SpectrumArtifact | null = null;
            if (needsBaselineSpectrum) {
              baselineSpectrum = this.findBaselineJsonArtifactInternal<SpectrumArtifact>({
                campaignId: attemptCampId,
                versionId: String(attempt.version_id),
                currentLabRunId: String(attempt.lab_run_id),
                baselineSource: assertion.baseline_source!,
                baselineVariantId: assertion.baseline_variant_id ?? null,
                artifactPath: specPath,
                sweepParamValue: currentSweepValueForAssertions,
                sweepSpec: attemptReqSpecForAssertions,
                jsonCache: attemptJsonCache,
              });
              if (!baselineSpectrum) {
                portalIncompleteReasons.push(`BASELINE_PENDING:${assertion.assertion_id}`);
                finalEvidenceItems.push({
                  assertion_id: assertion.assertion_id,
                  producer_id: "portal-verifier",
                  target_execution_id: targetExecutionId,
                  kind: "spectrum.peaks",
                  artifact_path: specArt.relative_path,
                  artifact_sha256: specArt.sha256,
                  reference_id: null,
                  expected: { baseline_source: assertion.baseline_source },
                  observed: specJson,
                  deviation: { reason: "BASELINE_PENDING" },
                  passed: false,
                  observed_at: now,
                });
                continue;
              }
            }

            const outcome = evaluateSpectrumPeaks(specJson, assertion, baselineSpectrum);
            finalEvidenceItems.push({
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "spectrum.peaks",
              artifact_path: specArt.relative_path,
              artifact_sha256: specArt.sha256,
              reference_id: null,
              expected: outcome.expected,
              observed: outcome.observed,
              deviation: outcome.deviation,
              passed: outcome.passed,
              observed_at: now,
            });
            continue;
          } else if (assertion.kind === "hysteresis.metrics" && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            const hasMissingInlineExpected =
              (assertion.hc_atol_t != null && assertion.hc_expected_t == null) ||
              (assertion.mr_atol != null && assertion.mr_expected == null) ||
              (assertion.ms_sat_atol != null && assertion.ms_sat_expected == null) ||
              (assertion.loop_area_rtol != null && assertion.loop_area_expected == null) ||
              (assertion.heb_atol_t != null && assertion.heb_expected_t == null);
            const needsBaselineHyst =
              Boolean(assertion.baseline_source) &&
              assertion.baseline_source !== "analytical" &&
              hasMissingInlineExpected;
            const isCurrentBaseline =
              needsBaselineHyst &&
              this.isBaselineRunForSourceInternal({
                baselineSource: assertion.baseline_source!,
                baselineVariantId: null,
                labRunId: String(attempt.lab_run_id),
                solverEngine: attemptSolverEngine,
                requestedSpec: attemptReqSpecForAssertions,
                campaignBaselineRunId: attemptMembership?.baselineRunId ?? null,
              });

            if (
              !isCurrentBaseline &&
              assertion.apply_on_sweep === "finest_only" &&
              isNonFinestSweepPoint
            ) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "hysteresis.metrics",
                artifact_path: null,
                artifact_sha256: null,
                reference_id: null,
                expected: { artifact: assertion.artifact },
                observed: null,
                deviation: {
                  note: "SKIPPED_NON_FINEST_SWEEP_POINT",
                  apply_on_sweep: "finest_only",
                },
                passed: true,
                observed_at: now,
              });
              continue;
            }

            const hystPath = assertion.artifact || "hysteresis.json";
            const loadedHyst = this.readCachedAttemptJsonArtifactInternal(attemptId, hystPath, {
              uploadedArtifacts,
              jsonCache: attemptJsonCache,
            });
            if (loadedHyst.status === "missing") {
              portalIncompleteReasons.push(
                `MISSING_HYSTERESIS_ARTIFACT:${assertion.assertion_id}:${hystPath}`,
              );
              continue;
            }
            const hystArt = loadedHyst.record;
            const hystJson =
              loadedHyst.status === "ok" &&
              loadedHyst.value &&
              typeof loadedHyst.value === "object" &&
              !Array.isArray(loadedHyst.value)
                ? (loadedHyst.value as HysteresisArtifact)
                : null;
            if (!hystJson) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "hysteresis.metrics",
                artifact_path: hystArt.relative_path,
                artifact_sha256: hystArt.sha256,
                reference_id: null,
                expected: null,
                observed: null,
                deviation: { reason: "INVALID_HYSTERESIS_JSON" },
                passed: false,
                observed_at: now,
              });
              continue;
            }

            if (isCurrentBaseline) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "hysteresis.metrics",
                artifact_path: hystArt.relative_path,
                artifact_sha256: hystArt.sha256,
                reference_id: null,
                expected: { baseline_source: assertion.baseline_source },
                observed: hystJson,
                deviation: { note: "BASELINE_RECORDED" },
                passed: true,
                observed_at: now,
              });
              continue;
            }

            let baselineHyst: HysteresisArtifact | null = null;
            if (needsBaselineHyst) {
              baselineHyst = this.findBaselineJsonArtifactInternal<HysteresisArtifact>({
                campaignId: attemptCampId,
                versionId: String(attempt.version_id),
                currentLabRunId: String(attempt.lab_run_id),
                baselineSource: assertion.baseline_source!,
                baselineVariantId: null,
                artifactPath: hystPath,
                sweepParamValue: currentSweepValueForAssertions,
                sweepSpec: attemptReqSpecForAssertions,
                jsonCache: attemptJsonCache,
              });
              if (!baselineHyst) {
                portalIncompleteReasons.push(`BASELINE_PENDING:${assertion.assertion_id}`);
                finalEvidenceItems.push({
                  assertion_id: assertion.assertion_id,
                  producer_id: "portal-verifier",
                  target_execution_id: targetExecutionId,
                  kind: "hysteresis.metrics",
                  artifact_path: hystArt.relative_path,
                  artifact_sha256: hystArt.sha256,
                  reference_id: null,
                  expected: { baseline_source: assertion.baseline_source },
                  observed: hystJson,
                  deviation: { reason: "BASELINE_PENDING" },
                  passed: false,
                  observed_at: now,
                });
                continue;
              }
            }

            const outcome = evaluateHysteresisMetrics(hystJson, assertion, baselineHyst);
            finalEvidenceItems.push({
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "hysteresis.metrics",
              artifact_path: hystArt.relative_path,
              artifact_sha256: hystArt.sha256,
              reference_id: null,
              expected: outcome.expected,
              observed: outcome.observed,
              deviation: outcome.deviation,
              passed: outcome.passed,
              observed_at: now,
            });
            continue;
          } else if (assertion.kind === "stochastic.ensemble" && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            const ensPath = assertion.artifact || "ensemble_summary.json";
            const loadedEns = this.readCachedAttemptJsonArtifactInternal(attemptId, ensPath, {
              uploadedArtifacts,
              jsonCache: attemptJsonCache,
            });
            if (loadedEns.status === "missing") {
              portalIncompleteReasons.push(
                `MISSING_ENSEMBLE_ARTIFACT:${assertion.assertion_id}:${ensPath}`,
              );
              continue;
            }
            const ensArt = loadedEns.record;
            const ensJson =
              loadedEns.status === "ok" &&
              loadedEns.value &&
              typeof loadedEns.value === "object" &&
              !Array.isArray(loadedEns.value)
                ? (loadedEns.value as EnsembleArtifact)
                : null;
            if (!ensJson) {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "stochastic.ensemble",
                artifact_path: ensArt.relative_path,
                artifact_sha256: ensArt.sha256,
                reference_id: null,
                expected: null,
                observed: null,
                deviation: { reason: "INVALID_ENSEMBLE_JSON" },
                passed: false,
                observed_at: now,
              });
              continue;
            }
            const outcome = evaluateStochasticEnsemble(ensJson, assertion);
            finalEvidenceItems.push({
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "stochastic.ensemble",
              artifact_path: ensArt.relative_path,
              artifact_sha256: ensArt.sha256,
              reference_id: null,
              expected: outcome.expected,
              observed: outcome.observed,
              deviation: outcome.deviation,
              passed: outcome.passed,
              observed_at: now,
            });
            continue;
          } else if (assertion.kind === "convergence.order" && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            if (attemptSolverEngine === "mumax3") {
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "convergence.order",
                artifact_path: null,
                artifact_sha256: null,
                reference_id: null,
                expected: { metric: assertion.metric, min_order_p: assertion.min_order_p },
                observed: null,
                deviation: { note: "BASELINE_RECORDED" },
                passed: true,
                observed_at: now,
              });
              continue;
            }

            if (
              attemptCampId &&
              attemptReqSpecForAssertions &&
              typeof attemptReqSpecForAssertions.sweep_param_numeric === "number" &&
              Number.isFinite(attemptReqSpecForAssertions.sweep_param_numeric) &&
              attemptReqSpecForAssertions.sweep_param_numeric > 0
            ) {
              const currentMetricPoint = this.extractAttemptConvergencePointErrorInternal({
                attemptId,
                assertion,
                uploadedArtifacts,
                pendingEvidence: finalEvidenceItems,
                jsonCache: attemptJsonCache,
              });
              if (currentMetricPoint.baselinePending) {
                portalIncompleteReasons.push(`SWEEP_PENDING:${assertion.assertion_id}`);
                finalEvidenceItems.push({
                  assertion_id: assertion.assertion_id,
                  producer_id: "portal-verifier",
                  target_execution_id: targetExecutionId,
                  kind: "convergence.order",
                  artifact_path: currentMetricPoint.artifactPath,
                  artifact_sha256: currentMetricPoint.artifactSha256,
                  reference_id: null,
                  expected: { metric: assertion.metric, min_order_p: assertion.min_order_p },
                  observed: null,
                  deviation: { reason: "SWEEP_PENDING", detail: "BASELINE_PENDING" },
                  passed: false,
                  observed_at: now,
                });
                continue;
              }
              if (currentMetricPoint.error === null) {
                portalIncompleteReasons.push(
                  `MISSING_CONVERGENCE_METRIC:${assertion.assertion_id}:${assertion.metric}`,
                );
                continue;
              }
              const preThreePart = evaluateThreePartVerdict({
                baseExecutionStatus: "completed",
                basePhysicsVerdict: "passed",
                requestedSpec: attemptReqSpecForAssertions,
                resolvedSpec: req.resolved_solver_spec ?? null,
                fidelityChecks,
                stagesProvenance,
                explicitFidelityStatus: effectiveExplicitFidelityStatus,
                unsupportedReason: req.unsupported_reason ?? null,
              });
              const currentFailureKind: "failed" | "incomplete" | null =
                preThreePart.fidelityStatus === "diverged" || req.verdict === "failed"
                  ? "failed"
                  : preThreePart.fidelityStatus === "blocked_by_fidelity" ||
                      req.verdict === "infra_error" ||
                      req.verdict === "timed_out" ||
                      req.verdict === "incomplete"
                    ? "incomplete"
                    : null;
              const sweepStatus = this.collectCampaignVariantSweepPointsInternal({
                campaignId: attemptCampId,
                assertion,
                currentLabRunId: String(attempt.lab_run_id),
                requestedSpec: attemptReqSpecForAssertions,
                currentError: currentMetricPoint.error,
                currentFailureKind,
                jsonCache: attemptJsonCache,
              });
              if (sweepStatus.state === "pending") {
                portalIncompleteReasons.push(`SWEEP_PENDING:${assertion.assertion_id}`);
                finalEvidenceItems.push({
                  assertion_id: assertion.assertion_id,
                  producer_id: "portal-verifier",
                  target_execution_id: targetExecutionId,
                  kind: "convergence.order",
                  artifact_path: currentMetricPoint.artifactPath,
                  artifact_sha256: currentMetricPoint.artifactSha256,
                  reference_id: null,
                  expected: { metric: assertion.metric, min_order_p: assertion.min_order_p },
                  observed: { point_error: currentMetricPoint.error },
                  deviation: {
                    reason: "SWEEP_PENDING",
                    completed_points: sweepStatus.points.length,
                    planned_points: sweepStatus.plannedCount,
                  },
                  passed: false,
                  observed_at: now,
                });
                continue;
              }
              if (sweepStatus.state === "failed") {
                finalEvidenceItems.push({
                  assertion_id: assertion.assertion_id,
                  producer_id: "portal-verifier",
                  target_execution_id: targetExecutionId,
                  kind: "convergence.order",
                  artifact_path: currentMetricPoint.artifactPath,
                  artifact_sha256: currentMetricPoint.artifactSha256,
                  reference_id: null,
                  expected: { metric: assertion.metric, min_order_p: assertion.min_order_p },
                  observed: {
                    point_error: currentMetricPoint.error,
                    completed_points: sweepStatus.points.length,
                    planned_points: sweepStatus.plannedCount,
                  },
                  deviation: {
                    reason: "SWEEP_POINT_FAILED",
                    detail: sweepStatus.detail,
                    failed_run_id: sweepStatus.failedRunId,
                    planned_points: sweepStatus.plannedCount,
                  },
                  passed: false,
                  observed_at: now,
                });
                continue;
              }
              if (sweepStatus.state === "incomplete") {
                portalIncompleteReasons.push(`SWEEP_INCOMPLETE:${assertion.assertion_id}`);
                finalEvidenceItems.push({
                  assertion_id: assertion.assertion_id,
                  producer_id: "portal-verifier",
                  target_execution_id: targetExecutionId,
                  kind: "convergence.order",
                  artifact_path: currentMetricPoint.artifactPath,
                  artifact_sha256: currentMetricPoint.artifactSha256,
                  reference_id: null,
                  expected: { metric: assertion.metric, min_order_p: assertion.min_order_p },
                  observed: {
                    point_error: currentMetricPoint.error,
                    completed_points: sweepStatus.points.length,
                    planned_points: sweepStatus.plannedCount,
                  },
                  deviation: {
                    reason: "SWEEP_POINT_INCOMPLETE",
                    detail: sweepStatus.detail,
                    failed_run_id: sweepStatus.failedRunId,
                    planned_points: sweepStatus.plannedCount,
                  },
                  passed: false,
                  observed_at: now,
                });
                continue;
              }
              const outcome = evaluateConvergenceOrder(sweepStatus.points, assertion);
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "convergence.order",
                artifact_path: currentMetricPoint.artifactPath,
                artifact_sha256: currentMetricPoint.artifactSha256,
                reference_id: null,
                expected: outcome.expected,
                observed: outcome.observed,
                deviation: outcome.deviation,
                passed: outcome.passed,
                observed_at: now,
              });
              continue;
            }

            // Standalone single-attempt embedded points array fallback
            const convArtPath = assertion.artifact ?? "observables.json";
            const convArt =
              findAttemptArtifact(convArtPath) ?? findAttemptArtifact("convergence.json");
            const convFile = convArt
              ? this.readAttemptArtifactFile(attemptId, convArt.relative_path)
              : null;
            const convPayload = convFile
              ? parseJsonObjectSafe<Record<string, unknown>>(convFile.content.toString("utf8"))
              : null;
            const embeddedPts = convPayload
              ? extractEmbeddedConvergencePoints(convPayload, assertion.metric)
              : null;
            if (!embeddedPts) {
              portalIncompleteReasons.push(`SWEEP_PENDING:${assertion.assertion_id}`);
              finalEvidenceItems.push({
                assertion_id: assertion.assertion_id,
                producer_id: "portal-verifier",
                target_execution_id: targetExecutionId,
                kind: "convergence.order",
                artifact_path: convArt?.relative_path ?? null,
                artifact_sha256: convArt?.sha256 ?? null,
                reference_id: null,
                expected: { metric: assertion.metric, min_order_p: assertion.min_order_p },
                observed: null,
                deviation: { reason: "SWEEP_PENDING" },
                passed: false,
                observed_at: now,
              });
              continue;
            }
            const outcome = evaluateConvergenceOrder(embeddedPts, assertion);
            finalEvidenceItems.push({
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "convergence.order",
              artifact_path: convArt?.relative_path ?? null,
              artifact_sha256: convArt?.sha256 ?? null,
              reference_id: null,
              expected: outcome.expected,
              observed: outcome.observed,
              deviation: outcome.deviation,
              passed: outcome.passed,
              observed_at: now,
            });
            continue;
          } else if (assertion.kind === "perf.regression" && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            deferredPerfAssertions.push(assertion);
            continue;
          } else if (assertion.kind === "solver.completed" && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            const workerEv = workerEvidenceByAssertion.get(assertion.assertion_id);
            const hasExecId = Boolean(targetExecutionId && targetExecutionId.trim().length > 0);
            const requestedProf = String(attempt.requested_profile);
            const resolvedProf = req.resolved_profile?.trim() ?? "";

            if (
              workerEv &&
              workerEv.target_execution_id &&
              targetExecutionId &&
              workerEv.target_execution_id !== targetExecutionId
            ) {
              portalIncompleteReasons.push(
                `TARGET_EXECUTION_MISMATCH:${assertion.assertion_id}`,
              );
              continue;
            }

            if (!hasExecId) {
              portalIncompleteReasons.push(`MISSING_TARGET_EXECUTION_ID:${assertion.assertion_id}`);
              continue;
            }

            if (!resolvedProf) {
              portalIncompleteReasons.push(`MISSING_RESOLVED_PROFILE:${assertion.assertion_id}`);
              continue;
            }

            const workerSolverProof =
              workerEv !== undefined &&
              workerEv.kind === "solver.completed" &&
              typeof workerEv.producer_id === "string" &&
              workerEv.producer_id.trim().length > 0 &&
              workerEv.passed === true;
            const solverDone = req.solver_completed === true || workerSolverProof;
            if (req.solver_completed === undefined && !workerEv) {
              portalIncompleteReasons.push(`MISSING_SOLVER_COMPLETION_PROOF:${assertion.assertion_id}`);
              continue;
            }

            const parsedReqSpec = parseJsonObjectSafe<SolverExecutionSpec>(
              attempt.requested_solver_spec_json,
            );
            const hasVariantOverride = parsedReqSpec !== null;
            if (parsedReqSpec && !req.resolved_solver_spec) {
              portalIncompleteReasons.push(`MISSING_RESOLVED_SOLVER_SPEC:${assertion.assertion_id}`);
              continue;
            }

            const expectedProfileMatches = hasVariantOverride
              ? true
              : !assertion.expected_profile || resolvedProf === assertion.expected_profile;
            const gpuFallbackBlocked = parsedReqSpec
              ? parsedReqSpec.device !== "gpu" || req.resolved_solver_spec?.device === "gpu"
              : !profileRequiresGpu(requestedProf) || profileRequiresGpu(resolvedProf);
            const deviceMatches =
              !parsedReqSpec ||
              !parsedReqSpec.device ||
              req.resolved_solver_spec?.device === parsedReqSpec.device;
            const precisionFallbackBlocked =
              !parsedReqSpec ||
              !parsedReqSpec.precision ||
              req.resolved_solver_spec?.precision === parsedReqSpec.precision;
            const engineMatches =
              !parsedReqSpec ||
              !parsedReqSpec.engine ||
              req.resolved_solver_spec?.engine === parsedReqSpec.engine;
            const discretizationMatches =
              !parsedReqSpec ||
              !parsedReqSpec.discretization ||
              req.resolved_solver_spec?.discretization === parsedReqSpec.discretization;
            const femDemagMatches =
              !parsedReqSpec ||
              !parsedReqSpec.fem_demag ||
              parsedReqSpec.fem_demag === "auto" ||
              req.resolved_solver_spec?.fem_demag === parsedReqSpec.fem_demag;
            const profileMatches =
              expectedProfileMatches &&
              gpuFallbackBlocked &&
              deviceMatches &&
              precisionFallbackBlocked &&
              engineMatches &&
              discretizationMatches &&
              femDemagMatches;
            const mismatchReason = !gpuFallbackBlocked
              ? "GPU_FALLBACK_FORBIDDEN"
              : !deviceMatches
                ? "DEVICE_MISMATCH"
                : !precisionFallbackBlocked
                  ? "PRECISION_MISMATCH"
                  : !engineMatches
                    ? "ENGINE_MISMATCH"
                    : !discretizationMatches
                      ? "DISCRETIZATION_MISMATCH"
                      : !femDemagMatches
                        ? "FEM_DEMAG_MISMATCH"
                        : "PROFILE_MISMATCH";

            finalEvidenceItems.push({
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "solver.completed",
              artifact_path: workerEv?.artifact_path ?? null,
              artifact_sha256: workerEv?.artifact_sha256 ?? null,
              reference_id: null,
              expected: {
                completed: true,
                ...(assertion.expected_profile ? { profile: assertion.expected_profile } : {}),
                ...(profileRequiresGpu(requestedProf) || parsedReqSpec?.device === "gpu"
                  ? { requires_gpu: true }
                  : {}),
              },
              observed: {
                completed: solverDone,
                profile: resolvedProf,
                exit_code: req.solver_exit_code ?? null,
                target_execution_id: targetExecutionId,
              },
              deviation: profileMatches
                ? solverDone
                  ? null
                  : { reason: "SOLVER_NOT_COMPLETED" }
                : {
                    reason: mismatchReason,
                    expected_profile: assertion.expected_profile ?? requestedProf,
                    resolved_profile: resolvedProf,
                  },
              passed: solverDone && profileMatches,
              observed_at: now,
            });
            continue;
          } else if (
            (assertion.kind === "ui.visible" ||
              assertion.kind === "ui.text" ||
              assertion.kind === "ui.value") &&
            req.status === "completed"
          ) {
            const workerEv = workerEvidenceByAssertion.get(assertion.assertion_id);
            if (!workerEv) {
              continue;
            }
            handledIds.add(assertion.assertion_id);

            const producerId =
              typeof workerEv.producer_id === "string" ? workerEv.producer_id.trim() : "";
            if (!producerId) {
              portalIncompleteReasons.push(`MISSING_EVIDENCE_PRODUCER:${assertion.assertion_id}`);
              continue;
            }

            if (
              workerEv.target_execution_id &&
              targetExecutionId &&
              workerEv.target_execution_id !== targetExecutionId
            ) {
              portalIncompleteReasons.push(
                `TARGET_EXECUTION_MISMATCH:${assertion.assertion_id}`,
              );
              continue;
            }

            if (workerEv.artifact_path) {
              const linkedArt = findAttemptArtifact(workerEv.artifact_path);
              if (!linkedArt) {
                portalIncompleteReasons.push(
                  `MISSING_EVIDENCE_ARTIFACT:${assertion.assertion_id}:${workerEv.artifact_path}`,
                );
                continue;
              }
              if (workerEv.artifact_sha256 && linkedArt.sha256 !== workerEv.artifact_sha256) {
                portalIncompleteReasons.push(
                  `EVIDENCE_ARTIFACT_SHA_MISMATCH:${assertion.assertion_id}`,
                );
                continue;
              }
            }

            if (workerEv.kind !== assertion.kind) {
              finalEvidenceItems.push({
                ...workerEv,
                producer_id: producerId,
                expected: assertion.expected,
                deviation: {
                  reason: "ASSERTION_KIND_MISMATCH",
                  expected_kind: assertion.kind,
                  observed_kind: workerEv.kind,
                },
                passed: false,
              });
              continue;
            }

            let observedValid = false;
            let matchesExpected = false;
            if (assertion.kind === "ui.visible") {
              if (typeof workerEv.observed === "boolean") {
                observedValid = true;
                matchesExpected = workerEv.observed === assertion.expected;
              }
            } else if (assertion.kind === "ui.text") {
              if (typeof workerEv.observed === "string") {
                observedValid = true;
                matchesExpected = workerEv.observed.includes(assertion.expected);
              }
            } else if (assertion.kind === "ui.value") {
              if (
                typeof workerEv.observed === "string" ||
                (typeof workerEv.observed === "number" && Number.isFinite(workerEv.observed))
              ) {
                observedValid = true;
                if (typeof assertion.expected === "number") {
                  matchesExpected =
                    typeof workerEv.observed === "number"
                      ? workerEv.observed === assertion.expected
                      : workerEv.observed === String(assertion.expected);
                } else {
                  matchesExpected = String(workerEv.observed) === assertion.expected;
                }
              }
            }

            if (!observedValid) {
              portalIncompleteReasons.push(`INVALID_OBSERVED_VALUE:${assertion.assertion_id}`);
              continue;
            }

            const verifiedPassed = matchesExpected && workerEv.passed === true;
            finalEvidenceItems.push({
              ...workerEv,
              producer_id: producerId,
              expected: assertion.expected,
              deviation: verifiedPassed
                ? null
                : (workerEv.deviation ?? {
                    reason: "OBSERVED_VALUE_MISMATCH",
                    expected: assertion.expected,
                    observed: workerEv.observed,
                  }),
              passed: verifiedPassed,
            });
            continue;
          }

          const workerEv = workerEvidenceByAssertion.get(assertion.assertion_id);
          if (workerEv) {
            handledIds.add(assertion.assertion_id);
            finalEvidenceItems.push(workerEv);
          }
        }

        // Preserve any extra non-manifest evidence items submitted by observer/worker
        for (const extra of workerEvidenceList) {
          if (!handledIds.has(extra.assertion_id)) {
            finalEvidenceItems.push(extra);
          }
        }
      } else {
        finalEvidenceItems.push(...workerEvidenceList);
      }

      const persistedEvidence: AttemptEvidenceRecord[] = [];
      for (const ev of finalEvidenceItems) {
        const evidenceId = `ev_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
        const observedAt = ev.observed_at ?? now;
        const evTargetExecId = ev.target_execution_id ?? targetExecutionId;
        this.db
          .prepare(
            `INSERT INTO attempt_evidence (
              evidence_id, attempt_id, assertion_id, producer_id,
              target_execution_id, kind, artifact_path, artifact_sha256,
              reference_id, expected_json, observed_json, deviation_json,
              passed, observed_at, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
          )
          .run(
            evidenceId,
            attemptId,
            ev.assertion_id,
            ev.producer_id,
            evTargetExecId,
            ev.kind,
            ev.artifact_path ?? null,
            ev.artifact_sha256 ?? null,
            ev.reference_id ?? null,
            JSON.stringify(ev.expected ?? null),
            JSON.stringify(ev.observed ?? null),
            ev.deviation ? JSON.stringify(ev.deviation) : null,
            ev.passed === true ? 1 : 0,
            observedAt,
            now,
          );
        persistedEvidence.push({
          evidence_id: evidenceId,
          attempt_id: attemptId,
          assertion_id: ev.assertion_id,
          producer_id: ev.producer_id,
          target_execution_id: evTargetExecId,
          kind: ev.kind,
          artifact_path: ev.artifact_path ?? null,
          artifact_sha256: ev.artifact_sha256 ?? null,
          reference_id: ev.reference_id ?? null,
          expected: ev.expected ?? null,
          observed: ev.observed ?? null,
          deviation: ev.deviation ?? null,
          passed: ev.passed === true,
          observed_at: observedAt,
        });
      }

      const persistedCases: AttemptTestCaseRecord[] = [];
      if (Array.isArray(req.cases) && req.cases.length > 0) {
        const caseStmt = this.db.prepare(
          `INSERT INTO attempt_test_cases (
            case_id, attempt_id, name, suite_name, status, duration_ms, message, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
        );
        for (const item of req.cases) {
          const caseId = `tc_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
          const name = typeof item.name === "string" && item.name.trim() ? item.name.trim() : "unnamed_case";
          const suiteName =
            typeof item.suite_name === "string" && item.suite_name.trim()
              ? item.suite_name.trim()
              : null;
          const status: AttemptTestCaseRecord["status"] =
            item.status === "passed" ||
            item.status === "failed" ||
            item.status === "skipped" ||
            item.status === "error"
              ? item.status
              : "error";
          const durationMs =
            typeof item.duration_ms === "number" && Number.isFinite(item.duration_ms)
              ? item.duration_ms
              : null;
          const message =
            typeof item.message === "string" && item.message.trim().length > 0
              ? item.message.trim().slice(0, 4000)
              : null;
          caseStmt.run(caseId, attemptId, name, suiteName, status, durationMs, message, now);
          persistedCases.push({
            case_id: caseId,
            attempt_id: attemptId,
            name,
            suite_name: suiteName,
            status,
            duration_ms: durationMs,
            message,
            created_at: now,
          });
        }
      }

      let telemetryComplete: boolean | null = null;
      let persistedTelemetry: AttemptTelemetrySummary | null = null;

      if (req.telemetry || (requiresSolver && req.status === "completed")) {
        const requestedProfileForTelemetry = String(attempt.requested_profile);
        const completeness = evaluateTelemetryCompleteness(
          requestedProfileForTelemetry,
          req.telemetry ?? null,
          req.solver_duration_ms ??
            (attempt.solver_duration_ms === null ? null : Number(attempt.solver_duration_ms)),
        );
        let computedComplete = completeness.complete;
        const t = req.telemetry;

        if (
          t?.target_execution_id &&
          targetExecutionId &&
          t.target_execution_id !== targetExecutionId
        ) {
          computedComplete = false;
          portalIncompleteReasons.push("TELEMETRY_EXECUTION_MISMATCH");
        }
        if (t?.telemetry_jsonl_path && t.telemetry_jsonl_sha256) {
          const uploadedTel = findAttemptArtifact(t.telemetry_jsonl_path);
          if (uploadedTel && uploadedTel.sha256 !== t.telemetry_jsonl_sha256) {
            computedComplete = false;
            portalIncompleteReasons.push("TELEMETRY_JSONL_SHA_MISMATCH");
          }
        }

        telemetryComplete = computedComplete;
        const gpuDevices: readonly GpuDeviceTelemetrySummary[] = Array.isArray(t?.gpu_devices)
          ? t.gpu_devices
          : [];
        const telemetrySummary: AttemptTelemetrySummary = {
          attempt_id: attemptId,
          target_execution_id: t?.target_execution_id ?? targetExecutionId,
          requested_profile: requestedProfileForTelemetry,
          resolved_profile: t?.resolved_profile ?? req.resolved_profile ?? null,
          telemetry_profile_version: t?.telemetry_profile_version ?? completeness.profile.version,
          telemetry_complete: computedComplete,
          missing_required_metrics: completeness.missingRequiredMetrics,
          cpu_time_s: t?.cpu_time_s ?? null,
          cpu_avg_pct: t?.cpu_avg_pct ?? null,
          cpu_peak_pct: t?.cpu_peak_pct ?? null,
          ram_peak_bytes: t?.ram_peak_bytes ?? null,
          gpu_device_id: t?.gpu_device_id ?? null,
          gpu_driver_version: t?.gpu_driver_version ?? null,
          gpu_avg_util_pct: t?.gpu_avg_util_pct ?? null,
          gpu_peak_util_pct: t?.gpu_peak_util_pct ?? null,
          vram_peak_bytes: t?.vram_peak_bytes ?? null,
          gpu_devices: gpuDevices,
          telemetry_jsonl_path: t?.telemetry_jsonl_path ?? null,
          telemetry_jsonl_sha256: t?.telemetry_jsonl_sha256 ?? null,
          recorded_at: now,
        };
        persistedTelemetry = telemetrySummary;

        this.db
          .prepare(
            `INSERT OR REPLACE INTO attempt_telemetry_summary (
              attempt_id, target_execution_id, requested_profile, resolved_profile,
              telemetry_profile_version, telemetry_complete, missing_required_metrics_json,
              cpu_time_s, cpu_avg_pct, cpu_peak_pct, ram_peak_bytes,
              gpu_device_id, gpu_driver_version, gpu_avg_util_pct, gpu_peak_util_pct,
              vram_peak_bytes, gpu_devices_json, telemetry_jsonl_path, telemetry_jsonl_sha256, recorded_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
          )
          .run(
            telemetrySummary.attempt_id,
            telemetrySummary.target_execution_id,
            telemetrySummary.requested_profile,
            telemetrySummary.resolved_profile,
            telemetrySummary.telemetry_profile_version,
            telemetrySummary.telemetry_complete ? 1 : 0,
            JSON.stringify(telemetrySummary.missing_required_metrics),
            telemetrySummary.cpu_time_s,
            telemetrySummary.cpu_avg_pct,
            telemetrySummary.cpu_peak_pct,
            telemetrySummary.ram_peak_bytes,
            telemetrySummary.gpu_device_id,
            telemetrySummary.gpu_driver_version,
            telemetrySummary.gpu_avg_util_pct,
            telemetrySummary.gpu_peak_util_pct,
            telemetrySummary.vram_peak_bytes,
            JSON.stringify(gpuDevices),
            telemetrySummary.telemetry_jsonl_path,
            telemetrySummary.telemetry_jsonl_sha256,
            telemetrySummary.recorded_at,
          );
      }

      const buildIdentity = req.build_identity ?? null;
      const buildCommit =
        typeof buildIdentity?.git_commit === "string" && buildIdentity.git_commit.trim().length > 0
          ? buildIdentity.git_commit.trim().toLowerCase()
          : null;
      const requestedShaAtComplete =
        typeof attempt.requested_commit_sha === "string" && attempt.requested_commit_sha.trim().length > 0
          ? attempt.requested_commit_sha.trim().toLowerCase()
          : null;
      const reportedCompleteSha =
        typeof (req.executed_commit_sha ?? req.target_commit) === "string" &&
        String(req.executed_commit_sha ?? req.target_commit).trim().length > 0
          ? String(req.executed_commit_sha ?? req.target_commit).trim().toLowerCase()
          : null;
      const stageReportedSha =
        typeof attempt.executed_commit_sha === "string" && attempt.executed_commit_sha.trim().length > 0
          ? attempt.executed_commit_sha.trim().toLowerCase()
          : null;
      const effectiveExecutedSha =
        reportedCompleteSha ??
        buildCommit ??
        stageReportedSha;
      const binaryMatchesGit = (gitSha: string, binSha: string): boolean => {
        if (gitSha === binSha) return true;
        if (binSha.length >= 7 && gitSha.startsWith(binSha)) return true;
        if (gitSha.length >= 7 && binSha.startsWith(gitSha)) return true;
        return false;
      };
      // Server-only trust granted strictly when the authenticated host provisioner
      // proved via git diff that every change between buildCommit and checkoutSha
      // lies outside solver/runtime code (e.g. testlab/ or docs/) on a clean tree.
      const trustedBinarySha =
        typeof serverTrust?.trustedEquivalentBinaryCommitSha === "string" &&
        /^[0-9a-f]{7,40}$/i.test(serverTrust.trustedEquivalentBinaryCommitSha.trim())
          ? serverTrust.trustedEquivalentBinaryCommitSha.trim().toLowerCase()
          : null;
      const trustedCheckoutSha =
        typeof serverTrust?.trustedEquivalentCheckoutCommitSha === "string" &&
        /^[0-9a-f]{7,40}$/i.test(serverTrust.trustedEquivalentCheckoutCommitSha.trim())
          ? serverTrust.trustedEquivalentCheckoutCommitSha.trim().toLowerCase()
          : null;
      const binaryTrustedForSha = (gitSha: string, binSha: string): boolean => {
        if (binaryMatchesGit(gitSha, binSha)) return true;
        return Boolean(
          trustedBinarySha &&
            trustedCheckoutSha &&
            !Boolean(Number(attempt.target_dirty ?? 0)) &&
            binaryMatchesGit(gitSha, trustedCheckoutSha) &&
            binaryMatchesGit(binSha, trustedBinarySha),
        );
      };
      const checkoutShaForBinaryCheck = reportedCompleteSha ?? stageReportedSha;
      const hasBinaryCommitMismatch = Boolean(
        checkoutShaForBinaryCheck &&
          buildCommit &&
          !binaryTrustedForSha(checkoutShaForBinaryCheck, buildCommit),
      );
      const hasCommitMismatch =
        Boolean(Number(attempt.commit_mismatch ?? 0)) ||
        hasBinaryCommitMismatch ||
        Boolean(
          requestedShaAtComplete &&
            effectiveExecutedSha &&
            !binaryMatchesGit(requestedShaAtComplete, effectiveExecutedSha),
        ) ||
        Boolean(
          requestedShaAtComplete &&
            buildCommit &&
            !binaryTrustedForSha(requestedShaAtComplete, buildCommit),
        );

      const executedCommitDate =
        typeof req.executed_commit_date === "string" && req.executed_commit_date.trim().length > 0
          ? req.executed_commit_date.trim()
          : null;
      const executedWorktreeState: "clean" | "dirty" | "unknown" | null =
        buildIdentity?.worktree_state === "clean" ||
        buildIdentity?.worktree_state === "dirty" ||
        buildIdentity?.worktree_state === "unknown"
          ? buildIdentity.worktree_state
          : Boolean(Number(attempt.target_dirty ?? 0))
            ? "dirty"
            : "clean";
      const executedSnapshotSha =
        typeof buildIdentity?.source_snapshot_sha256 === "string" &&
        buildIdentity.source_snapshot_sha256.trim().length > 0
          ? buildIdentity.source_snapshot_sha256.trim()
          : null;
      const executedBuiltAt =
        typeof buildIdentity?.built_at_utc === "string" && buildIdentity.built_at_utc.trim().length > 0
          ? buildIdentity.built_at_utc.trim()
          : null;
      const executedProductVersion =
        typeof buildIdentity?.product_version === "string" &&
        buildIdentity.product_version.trim().length > 0
          ? buildIdentity.product_version.trim()
          : req.target_software_version ?? null;
      const requestedLane: ExecutionLane | null = isExecutionLane(attempt.requested_lane)
        ? attempt.requested_lane
        : version?.requested_lane ?? null;
      const resolvedLane: ExecutionLane | null = isExecutionLane(req.resolved_lane)
        ? req.resolved_lane
        : null;

      // Graduated Evidence Tier verification (Wariant A)
      const missingProvenanceFields: string[] = [];
      let provenanceCompleteness: ProvenanceCompleteness = "legacy";
      let laneMismatch = false;
      const evidenceReasons: string[] = [];

      if (evidenceTier === "source_unit") {
        if (!effectiveExecutedSha) {
          missingProvenanceFields.push("executed_commit_sha");
          if (req.status === "completed") {
            evidenceReasons.push("MISSING_EXECUTED_COMMIT_SHA");
          }
        }
        if (
          executedWorktreeState === "dirty" &&
          (!executedSnapshotSha || executedSnapshotSha === "unknown")
        ) {
          missingProvenanceFields.push("source_snapshot_sha256");
          provenanceCompleteness = "incomplete_snapshot";
        } else {
          provenanceCompleteness = effectiveExecutedSha ? "verified" : "incomplete_snapshot";
        }
        if (req.status === "completed") {
          if (persistedCases.length === 0) {
            evidenceReasons.push("MISSING_TEST_CASES");
          } else if (persistedCases.some((c) => c.status === "failed" || c.status === "error")) {
            evidenceReasons.push("TEST_CASE_FAILED");
          }
        }
      } else if (evidenceTier === "runtime_api" || evidenceTier === "runtime_solver") {
        const isMumaxAttempt = attempt.solver_engine === "mumax3";
        if (isMumaxAttempt) {
          const oracleVersion = req.resolved_solver_spec?.oracle_version ?? req.target_software_version;
          if (!oracleVersion) {
            missingProvenanceFields.push("resolved_solver_spec.oracle_version");
          }
          provenanceCompleteness = oracleVersion ? "verified" : "incomplete_snapshot";
        } else {
          if (!buildIdentity || !buildCommit) {
            missingProvenanceFields.push("build_identity.git_commit");
          }
          if (!buildIdentity || !executedBuiltAt) {
            missingProvenanceFields.push("build_identity.built_at_utc");
          }
          if (!executedSnapshotSha || executedSnapshotSha.toLowerCase() === "unknown") {
            missingProvenanceFields.push("build_identity.source_snapshot_sha256");
          }
          if (req.status === "completed" && (!buildIdentity || !buildCommit || !executedBuiltAt)) {
            evidenceReasons.push("MISSING_BUILD_IDENTITY");
          }
          if (evidenceTier === "runtime_solver" && req.status === "completed") {
            if (!targetExecutionId || targetExecutionId.startsWith("exec_")) {
              missingProvenanceFields.push("target_execution_id");
              evidenceReasons.push("UNVERIFIED_EXECUTION_ID");
            }
            if (!resolvedLane) {
              missingProvenanceFields.push("resolved_lane");
              evidenceReasons.push("MISSING_RESOLVED_LANE");
            } else if (requestedLane && requestedLane !== "auto" && resolvedLane !== requestedLane) {
              laneMismatch = true;
              evidenceReasons.push(`LANE_MISMATCH:requested=${requestedLane}:resolved=${resolvedLane}`);
            }
          }
          const hasCoreIdentity = Boolean(buildCommit && executedBuiltAt);
          const hasValidSnapshot = Boolean(
            executedSnapshotSha && executedSnapshotSha.toLowerCase() !== "unknown",
          );
          provenanceCompleteness =
            hasCoreIdentity && hasValidSnapshot
              ? "verified"
              : hasCoreIdentity
                ? "incomplete_snapshot"
                : "incomplete_snapshot";
        }
      } else {
        // legacy_compat (neutral self-tests)
        if (buildCommit && executedBuiltAt) {
          provenanceCompleteness =
            executedSnapshotSha && executedSnapshotSha.toLowerCase() !== "unknown"
              ? "verified"
              : "incomplete_snapshot";
        } else {
          provenanceCompleteness = "legacy";
        }
      }

      const allocatedNodeId =
        typeof attempt.allocated_node_id === "string" && attempt.allocated_node_id.trim().length > 0
          ? attempt.allocated_node_id.trim()
          : typeof req.execution_node_id === "string" && req.execution_node_id.trim().length > 0
            ? req.execution_node_id.trim()
            : typeof req.resolved_solver_spec?.host_node_id === "string" &&
                req.resolved_solver_spec.host_node_id.trim().length > 0
              ? req.resolved_solver_spec.host_node_id.trim()
              : null;
      const allocatedGpuUuid =
        typeof attempt.allocated_gpu_uuid === "string" && attempt.allocated_gpu_uuid.trim().length > 0
          ? attempt.allocated_gpu_uuid.trim()
          : null;
      const observedUuids = [req.confirmed_gpu_uuid, req.resolved_solver_spec?.gpu_uuid]
        .filter(isRealGpuUuid)
        .map((uuid) => uuid.trim());
      const reportedIds = new Set(observedUuids.map((uuid) => uuid.toLowerCase()));
      const reportedGpuUuid = reportedIds.size === 1 ? observedUuids[0]! : null;
      const hasGpuUuidMismatch = reportedIds.size > 1 || (
        isRealGpuUuid(allocatedGpuUuid) && reportedGpuUuid !== null &&
        allocatedGpuUuid.toLowerCase() !== reportedGpuUuid.toLowerCase()
      );
      // Apply the cache's proof rule even to a completion from a pre-upgrade worker.
      const missingProcessProof = attempt.solver_engine === "mumax3" && isRealGpuUuid(allocatedGpuUuid) &&
        reportedGpuUuid !== null && !hasGpuUuidMismatch && !this.db.prepare(
          `SELECT 1 FROM (SELECT ? AS allocated_gpu_uuid, ? AS confirmed_gpu_uuid, ? AS fidelity_checks_json) a
            WHERE ${oracleGpuEvidenceSql}`,
        ).get(allocatedGpuUuid, reportedGpuUuid, JSON.stringify(req.fidelity_checks ?? []));
      const confirmedGpuUuid = missingProcessProof ? null : reportedGpuUuid;
      const confirmedGpuModel = [
        req.confirmed_gpu_model, req.resolved_solver_spec?.gpu_model, req.resolved_solver_spec?.gpu_name,
      ].find((name) => typeof name === "string" && name.trim() && !/^(?:GPU-|MIG-)/i.test(name.trim()))?.trim() ?? null;
      if ((evidenceTier === "runtime_solver" || attempt.solver_engine === "mumax3") &&
          req.status === "completed" && isRealGpuUuid(allocatedGpuUuid) && !confirmedGpuUuid && !hasGpuUuidMismatch) {
        missingProvenanceFields.push("confirmed_gpu_uuid");
        evidenceReasons.push("GPU_UUID_UNVERIFIED");
        provenanceCompleteness = "incomplete_snapshot";
      }

      if (deferredPerfAssertions.length > 0 && version && req.status === "completed") {
        const effSolverDurationMs =
          req.solver_duration_ms ??
          (attempt.solver_duration_ms === null ? null : Number(attempt.solver_duration_ms));
        const effEngine =
          req.resolved_solver_spec?.engine ??
          attemptReqSpecForAssertions?.engine ??
          (attemptSolverEngine === "mumax3" ? "mumax3" : "fullmag");
        const effDisc =
          req.resolved_solver_spec?.discretization ??
          attemptReqSpecForAssertions?.discretization ??
          (typeof attempt.discretization === "string" ? attempt.discretization : "");
        const effDev =
          req.resolved_solver_spec?.device ??
          attemptReqSpecForAssertions?.device ??
          (typeof attempt.device === "string" ? attempt.device : "");
        const effPrec =
          req.resolved_solver_spec?.precision ??
          attemptReqSpecForAssertions?.precision ??
          (typeof attempt.precision === "string" ? attempt.precision : "");
        const effSweepName =
          (typeof attempt.sweep_param_name === "string" && attempt.sweep_param_name.trim()) ||
          (attemptReqSpecForAssertions?.sweep_param_name?.trim() ?? "");
        const effSweepVal = currentSweepValueForAssertions ?? "";

        for (const perfRule of deferredPerfAssertions) {
          const perfEv = this.evaluatePerfRegressionForAttemptInternal({
            attemptId,
            scenarioId: String(attempt.scenario_id),
            versionId: String(attempt.version_id),
            targetExecutionId,
            requestedProfile: String(attempt.requested_profile),
            telemetry: persistedTelemetry,
            solverDurationMs: effSolverDurationMs,
            stagesProvenance,
            femGpuReceipt,
            hostNodeId: allocatedNodeId,
            gpuUuid: confirmedGpuUuid,
            solverEngine: effEngine,
            discretization: effDisc || "",
            device: effDev || "",
            precision: effPrec || "",
            sweepParamName: effSweepName,
            sweepParamValue: effSweepVal,
            assertion: perfRule,
            now,
          });
          if (perfEv.incompleteReason) {
            portalIncompleteReasons.push(perfEv.incompleteReason);
          }
          if (perfEv.evidence) {
            const evidenceId = `ev_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
            this.db
              .prepare(
                `INSERT INTO attempt_evidence (
                  evidence_id, attempt_id, assertion_id, producer_id,
                  target_execution_id, kind, artifact_path, artifact_sha256,
                  reference_id, expected_json, observed_json, deviation_json,
                  passed, observed_at, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
              )
              .run(
                evidenceId,
                attemptId,
                perfEv.evidence.assertion_id,
                perfEv.evidence.producer_id,
                perfEv.evidence.target_execution_id ?? targetExecutionId,
                perfEv.evidence.kind,
                perfEv.evidence.artifact_path ?? null,
                perfEv.evidence.artifact_sha256 ?? null,
                perfEv.evidence.reference_id ?? null,
                JSON.stringify(perfEv.evidence.expected ?? null),
                JSON.stringify(perfEv.evidence.observed ?? null),
                perfEv.evidence.deviation ? JSON.stringify(perfEv.evidence.deviation) : null,
                perfEv.evidence.passed ? 1 : 0,
                now,
                now,
              );
            persistedEvidence.push({
              evidence_id: evidenceId,
              attempt_id: attemptId,
              assertion_id: perfEv.evidence.assertion_id,
              producer_id: perfEv.evidence.producer_id,
              target_execution_id: perfEv.evidence.target_execution_id ?? targetExecutionId,
              kind: perfEv.evidence.kind,
              artifact_path: perfEv.evidence.artifact_path ?? null,
              artifact_sha256: perfEv.evidence.artifact_sha256 ?? null,
              reference_id: perfEv.evidence.reference_id ?? null,
              expected: perfEv.evidence.expected ?? null,
              observed: perfEv.evidence.observed ?? null,
              deviation: perfEv.evidence.deviation ?? null,
              passed: perfEv.evidence.passed,
              observed_at: now,
            });
          }
        }
      }

      let finalVerdict: Verdict;
      let portalUiAssertionVerdict: FunctionalVerdict | null = null;
      let evaluationReasons: string[] = [...portalIncompleteReasons, ...evidenceReasons];
      if (conflictingOracleId) evaluationReasons.push("TARGET_EXECUTION_ID_MISMATCH");
      if (hasGpuUuidMismatch) {
        evaluationReasons.push(
          `GPU_UUID_MISMATCH:allocated=${allocatedGpuUuid}:confirmed=${observedUuids.join(",")}`,
        );
      }
      if (hasCommitMismatch) {
        evaluationReasons.push(
          hasBinaryCommitMismatch
            ? `BINARY_COMMIT_MISMATCH:git=${reportedCompleteSha ?? "unknown"}:binary=${buildCommit ?? "unknown"}`
            : `COMMIT_SHA_MISMATCH:requested=${requestedShaAtComplete ?? "unknown"}:executed=${effectiveExecutedSha ?? "unknown"}`,
        );
      }
      if (req.status === "cancelled") {
        finalVerdict = "cancelled";
      } else if (hasCommitMismatch || hasGpuUuidMismatch || conflictingOracleId ||
          (allocatedGpuUuid && req.status === "completed" && req.target_confirmed_stopped === false)) {
        finalVerdict = "infra_error";
      } else if (laneMismatch) {
        finalVerdict = "failed";
      } else if (req.verdict === "infra_error" || req.verdict === "timed_out") {
        finalVerdict = req.verdict;
      } else if (version && evidenceTier === "source_unit") {
        const hasFailedCases = persistedCases.some((c) => c.status === "failed" || c.status === "error");
        if (req.status === "failed" || hasFailedCases) {
          finalVerdict = "failed";
        } else if (evidenceReasons.length > 0 || portalIncompleteReasons.length > 0) {
          finalVerdict = "incomplete";
        } else {
          finalVerdict = "passed";
        }
      } else if (version) {
        const verdictEvidence = persistedEvidence.filter(
          (e) => !isDeferredPendingEvidence(e) && !isSweepIncompleteEvidence(e),
        );
        const evaluation = evaluateAttemptVerdict({
          mode: version.mode,
          uiScope: version.ui_scope,
          requiredAssertionIds: version.manifest.assertions.map((a) => a.assertion_id),
          evidence: verdictEvidence.map((e) => ({
            assertion_id: e.assertion_id,
            passed: e.passed === true,
          })),
          targetExecutionId,
          telemetryComplete,
        });
        evaluationReasons = Array.from(
          new Set([
            ...portalIncompleteReasons,
            ...evidenceReasons,
            ...evaluation.reasons,
          ]),
        );
        if (attempt.mode === "ui") {
          if (evaluation.verdict === "failed") {
            portalUiAssertionVerdict = "failed";
          } else if (
            evaluation.verdict === "incomplete" ||
            portalIncompleteReasons.length > 0 ||
            evidenceReasons.length > 0
          ) {
            portalUiAssertionVerdict = "incomplete";
          } else {
            portalUiAssertionVerdict = "passed";
          }
        }
        if (req.status === "failed") {
          finalVerdict = req.verdict === "incomplete" ? "incomplete" : "failed";
        } else if (
          (req.verdict === "failed" || req.verdict === "incomplete") &&
          evaluation.verdict === "passed"
        ) {
          finalVerdict = req.verdict;
        } else if (
          (portalIncompleteReasons.length > 0 || evidenceReasons.length > 0) &&
          evaluation.verdict === "passed"
        ) {
          finalVerdict = "incomplete";
        } else {
          finalVerdict = evaluation.verdict;
        }
      } else {
        finalVerdict = req.status === "failed" ? "failed" : "incomplete";
      }

      const physicsEvidence = persistedEvidence.filter((e) => isPhysicsAssertionKind(e.kind));
      const physicalVerificationPassed =
        physicsEvidence.length > 0 ? physicsEvidence.every((e) => e.passed) : null;

      const requestedSpecObj: SolverExecutionSpec | null =
        typeof attempt.requested_solver_spec_json === "string" &&
        attempt.requested_solver_spec_json.trim()
          ? (JSON.parse(String(attempt.requested_solver_spec_json)) as SolverExecutionSpec)
          : null;
      const baseExecStatus: ExecutionStatusKind =
        req.status === "cancelled"
          ? "cancelled"
          : finalVerdict === "timed_out"
            ? "timed_out"
            : finalVerdict === "infra_error"
              ? "infra_error"
              : req.status === "failed"
                ? "failed"
                : "completed";
      const threePart = evaluateThreePartVerdict({
        baseExecutionStatus: baseExecStatus,
        basePhysicsVerdict: finalVerdict,
        requestedSpec: requestedSpecObj,
        resolvedSpec: req.resolved_solver_spec ?? null,
        fidelityChecks,
        stagesProvenance,
        explicitFidelityStatus: effectiveExplicitFidelityStatus,
        unsupportedReason: req.unsupported_reason ?? null,
        commitMismatch: hasCommitMismatch,
      });

      // Enforce 3-part orthogonal gate (fidelity divergence / precision or device fallback blocks 'passed').
      if (threePart.overallVerdict !== finalVerdict) {
        finalVerdict = threePart.overallVerdict;
      }
      for (const reason of threePart.reasons) {
        if (!evaluationReasons.includes(reason)) {
          evaluationReasons.push(reason);
        }
      }
      if (fidelityDiagGate.state === "blocked") {
        const diagReason = `BLOCKED_BY_FIDELITY_DIAGNOSTIC:${fidelityDiagGate.codes.join(",")}`;
        if (!evaluationReasons.includes(diagReason)) {
          evaluationReasons.push(diagReason);
        }
      } else if (fidelityDiagGate.state === "waived_exploratory") {
        if (!evaluationReasons.includes("WAIVED_EXPLORATORY")) {
          evaluationReasons.push("WAIVED_EXPLORATORY");
        }
      }

      const preUiVerdict: Verdict = finalVerdict;
      let persistedFunctionalVerdict: string | null = null;
      let persistedVisualHygiene: VisualHygieneVerdict | null = null;
      let persistedGuardianSummaryJson: string | null = null;

      if (attempt.mode === "ui") {
        const rawSummary =
          req.guardian_summary &&
          typeof req.guardian_summary === "object" &&
          !Array.isArray(req.guardian_summary)
            ? (req.guardian_summary as Record<string, unknown>)
            : null;
        persistedGuardianSummaryJson = rawSummary ? JSON.stringify(rawSummary) : null;

        const summaryHygiene = rawSummary?.visual_hygiene ?? rawSummary?.status;
        const candidateHygiene = req.visual_hygiene ?? summaryHygiene;
        const effectiveVisualHygiene: VisualHygieneVerdict =
          candidateHygiene === "clean" ||
          candidateHygiene === "warning" ||
          candidateHygiene === "failed" ||
          candidateHygiene === "not_applicable"
            ? candidateHygiene
            : "not_applicable";

        const uiExecutionStatus =
          req.status === "cancelled" || threePart.executionStatus === "cancelled"
            ? ("cancelled" as const)
            : preUiVerdict === "timed_out" || threePart.executionStatus === "timed_out"
              ? ("timed_out" as const)
              : preUiVerdict === "infra_error" || threePart.executionStatus === "infra_error"
                ? ("infra_error" as const)
                : ("completed" as const);

        const reqFunc =
          req.functional_verdict === "passed" ||
          req.functional_verdict === "failed" ||
          req.functional_verdict === "incomplete"
            ? (req.functional_verdict as FunctionalVerdict)
            : null;

        let effectiveFunctionalVerdict: FunctionalVerdict;
        if (uiExecutionStatus !== "completed") {
          effectiveFunctionalVerdict = reqFunc === "failed" ? "failed" : "incomplete";
        } else if (
          preUiVerdict === "failed" ||
          laneMismatch ||
          threePart.overallVerdict === "failed" ||
          threePart.executionStatus === "failed" ||
          threePart.fidelityStatus === "diverged" ||
          portalUiAssertionVerdict === "failed" ||
          reqFunc === "failed"
        ) {
          effectiveFunctionalVerdict = "failed";
        } else if (portalUiAssertionVerdict === "incomplete" || reqFunc === "incomplete") {
          effectiveFunctionalVerdict = "incomplete";
        } else if (reqFunc === "passed") {
          effectiveFunctionalVerdict = "passed";
        } else {
          effectiveFunctionalVerdict =
            preUiVerdict === "passed"
              ? "passed"
              : preUiVerdict === "incomplete"
                ? "incomplete"
                : "failed";
        }

        const guardianPolicy =
          version?.ui_guardian_policy ?? version?.manifest.ui_guardian_policy ?? null;
        const failOnWarning = Boolean(guardianPolicy?.fail_on_warning);

        const composedUi = composeUiAttemptVerdict({
          executionStatus: uiExecutionStatus,
          functionalVerdict: effectiveFunctionalVerdict,
          visualHygiene: effectiveVisualHygiene,
          failOnWarning,
        });

        const hasExplicitUiVerdictAxes =
          req.visual_hygiene !== undefined ||
          req.functional_verdict !== undefined ||
          req.guardian_summary !== undefined;

        if (hasExplicitUiVerdictAxes && uiExecutionStatus === "completed") {
          const uiVerdictRank: Readonly<Record<Verdict, number>> = {
            passed: 0,
            incomplete: 1,
            failed: 2,
            timed_out: 3,
            infra_error: 4,
            cancelled: 5,
          };
          const normalizedComposedVerdict: Verdict =
            (composedUi.verdict as string) === "canceled" ? "cancelled" : composedUi.verdict;
          finalVerdict =
            uiVerdictRank[normalizedComposedVerdict] > uiVerdictRank[preUiVerdict]
              ? normalizedComposedVerdict
              : preUiVerdict;
          for (const code of composedUi.reasonCodes) {
            if (!evaluationReasons.includes(code)) {
              evaluationReasons.push(code);
            }
          }
        }

        persistedFunctionalVerdict = effectiveFunctionalVerdict;
        persistedVisualHygiene = effectiveVisualHygiene;
      }

      const resolvedSolverSpecJson = req.resolved_solver_spec
        ? JSON.stringify(req.resolved_solver_spec)
        : null;
      const fidelityChecksJson = JSON.stringify(fidelityChecks);
      const solverSpecHashForCache = requestedSpecObj
        ? canonicalSolverSpecHash(requestedSpecObj)
        : null;

      const queuedMs = Date.parse(String(attempt.queued_at));
      const startedMs = attempt.started_at ? Date.parse(String(attempt.started_at)) : null;
      const finishedMs = Date.parse(now);
      const queueDurationMs =
        Number.isFinite(queuedMs) && startedMs !== null && Number.isFinite(startedMs)
          ? Math.max(0, startedMs - queuedMs)
          : null;
      const totalDurationMs =
        startedMs !== null && Number.isFinite(startedMs) && Number.isFinite(finishedMs)
          ? Math.max(0, finishedMs - startedMs)
          : null;

      const certifiedResult: CertifiedAttemptResult = {
        schema_version: "testlab/result-v1",
        lab_run_id: String(attempt.lab_run_id),
        attempt_id: attemptId,
        scenario_id: String(attempt.scenario_id),
        version_id: String(attempt.version_id),
        mode: attempt.mode as ScenarioMode,
        ui_scope: attempt.ui_scope === null ? null : (attempt.ui_scope as UiScope),
        environment_id: String(attempt.environment_id),
        requested_profile: String(attempt.requested_profile),
        resolved_profile:
          req.resolved_profile ??
          (attempt.resolved_profile === null ? null : String(attempt.resolved_profile)),
        target_software_version:
          req.target_software_version ??
          (attempt.target_software_version === null
            ? null
            : String(attempt.target_software_version)),
        target_execution_id: targetExecutionId,
        package_sha256: version?.package_sha256 ?? "",
        status: req.status,
        verdict: finalVerdict,
        verification_reasons: evaluationReasons,
        physical_verification_passed:
          threePart.fidelityStatus === "diverged" ||
          threePart.fidelityStatus === "blocked_by_fidelity"
            ? false
            : physicalVerificationPassed,
        telemetry_complete: telemetryComplete,
        solver_duration_ms:
          req.solver_duration_ms ??
          (attempt.solver_duration_ms === null ? null : Number(attempt.solver_duration_ms)),
        total_duration_ms: totalDurationMs,
        queue_duration_ms: queueDurationMs,
        assertions: persistedEvidence,
        telemetry_summary: persistedTelemetry,
        artifacts: uploadedArtifacts,
        host_node_id: allocatedNodeId,
        gpu_model: confirmedGpuModel,
        gpu_uuid: confirmedGpuUuid,
        executed_commit_sha: effectiveExecutedSha,
        certified_at: now,
      };

      const resultBuffer = Buffer.from(JSON.stringify(certifiedResult, null, 2), "utf8");
      const resultArtifactRecord = this.writeAttemptArtifactInternal({
        attemptId,
        relativePath: "result.json",
        contentType: "application/json; charset=utf-8",
        content: resultBuffer,
        producer: "portal",
      });

      const finalResultWithSelf: CertifiedAttemptResult = {
        ...certifiedResult,
        artifacts: [
          ...uploadedArtifacts.filter((a) => a.relative_path !== "result.json"),
          resultArtifactRecord,
        ],
      };
      const finalResultText = JSON.stringify(finalResultWithSelf, null, 2);
      this.writeAttemptArtifactInternal({
        attemptId,
        relativePath: "result.json",
        contentType: "application/json; charset=utf-8",
        content: Buffer.from(finalResultText, "utf8"),
        producer: "portal",
      });

      // A failed GPU job or cancelled Docker client can leave the solver running.
      // Keep the heartbeat ID for recovery even if the worker has no native result.
      const submittedTargetId = targetExecutionId || submittedId || null;
      const needsReconciliation = conflictingOracleId ||
        (allocatedGpuUuid !== null && req.target_confirmed_stopped === false) ||
        (Boolean(submittedTargetId) && req.target_confirmed_stopped !== true &&
         (finalVerdict === "timed_out" || finalVerdict === "infra_error" ||
          (allocatedGpuUuid !== null && req.status !== "completed")));

      const nextAttemptStatus = needsReconciliation ? "reconciling" : req.status;
      const targetDescription = submittedTargetId ? `zadania ${submittedTargetId}` : `próby ${attemptId}`;
      const nextWaitReason = needsReconciliation
        ? `Wymagane uzgodnienie stanu ${targetDescription} po werdykcie ${finalVerdict}`
        : null;
      const fencedGeneration = needsReconciliation
        ? Number(attempt.lease_generation) + 1
        : Number(attempt.lease_generation);

      this.db
        .prepare(
          `UPDATE run_attempts
              SET status = ?,
                  verdict = ?,
                  wait_reason = ?,
                  lease_token = NULL,
                  lease_generation = ?,
                  resolved_profile = COALESCE(?, resolved_profile),
                  target_software_version = COALESCE(?, target_software_version),
                  target_commit = COALESCE(?, target_commit),
                  executed_commit_sha = COALESCE(?, executed_commit_sha),
                  executed_commit_date = COALESCE(?, executed_commit_date),
                  executed_worktree_state = COALESCE(?, executed_worktree_state),
                  executed_source_snapshot_sha256 = COALESCE(?, executed_source_snapshot_sha256),
                  executed_built_at_utc = COALESCE(?, executed_built_at_utc),
                  executed_product_version = COALESCE(?, executed_product_version),
                  resolved_lane = COALESCE(?, resolved_lane),
                  resolved_solver_spec_json = COALESCE(?, resolved_solver_spec_json),
                  allocated_node_id = COALESCE(?, allocated_node_id),
                  confirmed_gpu_uuid = ?,
                  confirmed_gpu_model = ?,
                  execution_status = ?,
                  fidelity_status = ?,
                  fidelity_checks_json = ?,
                  physics_verdict = ?,
                  functional_verdict = ?,
                  visual_hygiene = ?,
                  guardian_summary_json = COALESCE(?, guardian_summary_json),
                  stages_provenance_json = COALESCE(?, stages_provenance_json),
                  fem_gpu_receipt_json = COALESCE(?, fem_gpu_receipt_json),
                  progress_pct = 100,
                  provenance_completeness = ?,
                  missing_provenance_fields_json = ?,
                  commit_mismatch = CASE WHEN ? = 1 THEN 1 ELSE commit_mismatch END,
                  target_execution_id = ?,
                  solver_duration_ms = COALESCE(?, solver_duration_ms),
                  result_json = ?,
                  finished_at = ?,
                  updated_at = ?
            WHERE attempt_id = ?`,
        )
        .run(
          nextAttemptStatus,
          finalVerdict,
          nextWaitReason,
          fencedGeneration,
          req.resolved_profile ?? null,
          req.target_software_version ?? null,
          effectiveExecutedSha,
          effectiveExecutedSha,
          executedCommitDate,
          executedWorktreeState,
          executedSnapshotSha,
          executedBuiltAt,
          executedProductVersion,
          resolvedLane,
          resolvedSolverSpecJson,
          allocatedNodeId,
          confirmedGpuUuid,
          confirmedGpuModel,
          threePart.executionStatus,
          threePart.fidelityStatus,
          fidelityChecksJson,
          threePart.physicsVerdict,
          persistedFunctionalVerdict,
          persistedVisualHygiene,
          persistedGuardianSummaryJson,
          stagesProvenanceJson,
          femGpuReceiptJson,
          provenanceCompleteness,
          JSON.stringify(missingProvenanceFields),
          hasCommitMismatch ? 1 : 0,
          needsReconciliation ? submittedTargetId : targetExecutionId,
          req.solver_duration_ms ?? null,
          finalResultText,
          needsReconciliation ? null : now,
          now,
          attemptId,
        );

      const nextRunStatus = needsReconciliation
        ? "reconciling"
        : req.status === "cancelled"
          ? "cancelled"
          : "completed";
      const effectiveTargetDirty =
        Boolean(Number(attempt.target_dirty ?? 0)) || executedWorktreeState === "dirty";
      const cacheEligible =
        !needsReconciliation &&
        attempt.solver_engine !== "mumax3" &&
        !hasCommitMismatch &&
        !effectiveTargetDirty &&
        Boolean(effectiveExecutedSha) &&
        (finalVerdict === "passed" || finalVerdict === "failed");
      const finalValidationKey =
        cacheEligible && version
          ? computeValidationKey({
              commitSha: effectiveExecutedSha,
              targetDirty: false,
              scenarioId: String(attempt.scenario_id),
              packageSha256: version.package_sha256,
              requestedProfile: String(attempt.requested_profile),
              environmentId: String(attempt.environment_id),
              requestedLane,
              solverSpecHash: solverSpecHashForCache,
            })
          : null;
      this.db
        .prepare(
          `UPDATE lab_runs
              SET status = ?,
                  verdict = ?,
                  target_dirty = CASE WHEN ? = 1 THEN 1 ELSE target_dirty END,
                  target_commit = COALESCE(?, target_commit),
                  executed_commit_sha = COALESCE(?, executed_commit_sha),
                  executed_commit_date = COALESCE(?, executed_commit_date),
                  executed_worktree_state = COALESCE(?, executed_worktree_state),
                  executed_source_snapshot_sha256 = COALESCE(?, executed_source_snapshot_sha256),
                  executed_built_at_utc = COALESCE(?, executed_built_at_utc),
                  executed_product_version = COALESCE(?, executed_product_version),
                  resolved_lane = COALESCE(?, resolved_lane),
                  resolved_solver_spec_json = COALESCE(?, resolved_solver_spec_json),
                  allocated_node_id = COALESCE(?, allocated_node_id),
                  confirmed_gpu_uuid = ?,
                  confirmed_gpu_model = ?,
                  execution_status = ?,
                  fidelity_status = ?,
                  fidelity_checks_json = ?,
                  physics_verdict = ?,
                  functional_verdict = ?,
                  visual_hygiene = ?,
                  guardian_summary_json = COALESCE(?, guardian_summary_json),
                  progress_pct = 100,
                  provenance_completeness = ?,
                  missing_provenance_fields_json = ?,
                  commit_mismatch = CASE WHEN ? = 1 THEN 1 ELSE commit_mismatch END,
                  validation_key = ?,
                  updated_at = ?
            WHERE lab_run_id = ?`,
        )
        .run(
          nextRunStatus,
          finalVerdict,
          effectiveTargetDirty ? 1 : 0,
          effectiveExecutedSha,
          effectiveExecutedSha,
          executedCommitDate,
          executedWorktreeState,
          executedSnapshotSha,
          executedBuiltAt,
          executedProductVersion,
          resolvedLane,
          resolvedSolverSpecJson,
          allocatedNodeId,
          confirmedGpuUuid,
          confirmedGpuModel,
          threePart.executionStatus,
          threePart.fidelityStatus,
          fidelityChecksJson,
          threePart.physicsVerdict,
          persistedFunctionalVerdict,
          persistedVisualHygiene,
          persistedGuardianSummaryJson,
          provenanceCompleteness,
          JSON.stringify(missingProvenanceFields),
          hasCommitMismatch ? 1 : 0,
          finalValidationKey,
          now,
          String(attempt.lab_run_id),
        );

      // Index scalar numeric metrics for convergence plots & cross-checkout trend charts.
      this.indexAttemptNumericMetricsInternal({
        attemptId,
        labRunId: String(attempt.lab_run_id),
        scenarioId: String(attempt.scenario_id),
        versionId: String(attempt.version_id),
        campaignId:
          attempt.campaign_id === null || attempt.campaign_id === undefined
            ? null
            : String(attempt.campaign_id),
        requestedSpec: requestedSpecObj,
        resolvedSpec: req.resolved_solver_spec ?? null,
        commitSha: effectiveExecutedSha,
        commitDate: executedCommitDate,
        refName:
          attempt.requested_ref === null || attempt.requested_ref === undefined
            ? null
            : String(attempt.requested_ref),
        isDirty: effectiveTargetDirty,
        verdict: finalVerdict,
        durationMs:
          req.solver_duration_ms ??
          (attempt.solver_duration_ms === null ? null : Number(attempt.solver_duration_ms)) ??
          totalDurationMs,
        vramPeakBytes: persistedTelemetry?.vram_peak_bytes ?? null,
        ramPeakBytes: persistedTelemetry?.ram_peak_bytes ?? null,
        gpuLabel: confirmedGpuModel,
        nodeId: allocatedNodeId,
        gpuUuid: confirmedGpuUuid,
        gpuModel: confirmedGpuModel,
        evidence: persistedEvidence,
        uploadedArtifacts,
        now,
      });

      // Populate independent MuMax3 oracle cache when MuMax3 completed cleanly without fidelity divergence
      // (even during recalibration when stale frozen or Fullmag-only numeric.close assertions exist).
      const isOracleBaselineEligible = attempt.solver_engine === "mumax3" && Boolean(
        this.db.prepare(`SELECT 1 FROM run_attempts a WHERE a.attempt_id = ? AND ${eligibleOracleAttemptSql}`).get(attemptId),
      );

      if (isOracleBaselineEligible) {
        this.recordOracleCacheInternal({
          attemptId,
          labRunId: String(attempt.lab_run_id),
          versionId: String(attempt.version_id),
          requestedSpec: requestedSpecObj,
          resolvedSpec: req.resolved_solver_spec ?? null,
          uploadedArtifacts,
          now,
        });
      }

      // Re-evaluate sibling campaign attempts waiting on BASELINE_PENDING (when this run can supply a baseline)
      // and SWEEP_PENDING convergence.order assertions whenever a campaign sweep attempt reaches any terminal state.
      const canSupplyBaseline =
        req.status === "completed" &&
        threePart.fidelityStatus !== "diverged" &&
        (finalVerdict === "passed" || isOracleBaselineEligible);
      const reevaluatedRunIds = !needsReconciliation
        ? this.reevaluatePendingParityForCampaignsInternal(
            String(attempt.lab_run_id),
            now,
            canSupplyBaseline,
          )
        : [];

      if (needsReconciliation) {
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'held_reconciling'
              WHERE attempt_id = ? AND status = 'active'`,
          )
          .run(attemptId);
      } else {
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'released', released_at = ?
              WHERE attempt_id = ? AND status IN ('active', 'held_reconciling')`,
          )
          .run(now, attemptId);
      }

      const workerStillBusy = this.db
        .prepare(
          `SELECT 1 FROM resource_reservations
            WHERE holder_worker_id = ? AND status = 'active'
            LIMIT 1`,
        )
        .get(req.worker_id);
      this.db
        .prepare("UPDATE workers SET status = ?, last_heartbeat_at = ? WHERE worker_id = ?")
        .run(workerStillBusy ? "busy" : "online", now, req.worker_id);

      // Finalize any still-running worker stages and record the portal verification stage cleanly.
      const terminalFallbackStatus: AttemptStageStatus =
        req.status === "cancelled"
          ? "cancelled"
          : finalVerdict === "passed"
            ? "completed"
            : "failed";
      const runningStages = this.db
        .prepare("SELECT stage_id, started_at FROM attempt_stages WHERE attempt_id = ? AND status = 'running'")
        .all(attemptId) as Array<{ stage_id: string; started_at: string | null }>;
      for (const st of runningStages) {
        const dur = st.started_at ? Math.max(0, Date.parse(now) - Date.parse(st.started_at)) : 0;
        this.db
          .prepare(
            `UPDATE attempt_stages
                SET status = ?, finished_at = ?, duration_ms = ?, updated_at = ?
              WHERE stage_id = ?`,
          )
          .run(terminalFallbackStatus, now, dur, now, st.stage_id);
      }

      const verifyStageStatus: AttemptStageStatus =
        req.status === "cancelled"
          ? "cancelled"
          : finalVerdict === "passed"
            ? "completed"
            : "failed";
      const verifySummary =
        evaluationReasons.length > 0
          ? `Werdykt: ${finalVerdict} (${evaluationReasons.join(", ")})`
          : `Werdykt portalu: ${finalVerdict} (${persistedEvidence.filter((e) => e.passed).length}/${persistedEvidence.length} asercji OK)`;

      this.db
        .prepare(
          `UPDATE attempt_stages
              SET status = ?,
                  summary = ?,
                  started_at = COALESCE(started_at, ?),
                  finished_at = ?,
                  duration_ms = COALESCE(duration_ms, 0),
                  updated_at = ?
            WHERE attempt_id = ? AND stage_key = 'verification'`,
        )
        .run(verifyStageStatus, verifySummary, now, now, now, attemptId);

      const verifyLines: string[] = [
        `[PORTAL VERIFIER] Certyfikacja próby ${attemptId} (${String(attempt.version_id)})`,
        `  status=${nextAttemptStatus} · verdict=${finalVerdict} · profile=${certifiedResult.resolved_profile ?? certifiedResult.requested_profile}`,
        `  assertions=${persistedEvidence.filter((e) => e.passed).length}/${persistedEvidence.length} passed · telemetry=${telemetryComplete === null ? "n/a" : telemetryComplete ? "complete" : "incomplete"}`,
      ];
      if (evaluationReasons.length > 0) {
        verifyLines.push(`  reasons=${evaluationReasons.join(", ")}`);
      }
      if (req.message) {
        verifyLines.push(`  worker_note=${req.message}`);
      }
      const vLogStmt = this.db.prepare(
        `INSERT INTO attempt_logs (attempt_id, stage_key, stream, line, created_at)
         VALUES (?, 'verification', 'verify', ?, ?)`,
      );
      for (const line of verifyLines) {
        vLogStmt.run(attemptId, line, now);
      }

      this.appendEventInternal({
        lab_run_id: String(attempt.lab_run_id),
        attempt_id: attemptId,
        level: finalVerdict === "passed" ? "info" : "warn",
        source: "verifier",
        event_type: needsReconciliation ? "attempt.reconciling_required" : "attempt.completed",
        message:
          req.message ??
          (needsReconciliation
            ? `Próba ${attemptId} (${finalVerdict}) wstrzymała zasób w stanie held_reconciling do potwierdzenia zatrzymania ${targetDescription}.`
            : `Zakończono próbę ${attemptId} ze statusem ${req.status} i werdyktem ${finalVerdict}.`),
        payload: {
          status: nextAttemptStatus,
          verdict: finalVerdict,
          target_execution_id: needsReconciliation ? submittedTargetId : targetExecutionId,
          needs_reconciliation: needsReconciliation,
          verification_reasons: evaluationReasons,
        },
      });

      if (!needsReconciliation) {
        const completedGpuUuid = confirmedGpuUuid ?? allocatedGpuUuid;
        if (
          req.status === "completed" &&
          completedGpuUuid &&
          !this.detectAttemptHardwareFaultInternal(attemptId)
        ) {
          this.recordGpuHardwareOutcome({
            gpu_uuid: completedGpuUuid,
            node_id: allocatedNodeId,
            attempt_id: attemptId,
            hardware_error: null,
          });
        }
        this.updateQualificationsForRunInternal(String(attempt.lab_run_id), finalVerdict, now);
      }

      return { labRunId: String(attempt.lab_run_id), reevaluatedRunIds };
    });

    const { labRunId, reevaluatedRunIds } = completionOutcome;
    this.advancePipelineRunsForRun(labRunId);
    this.advanceSuiteRunsForRun(labRunId);
    for (const siblingRunId of reevaluatedRunIds) {
      this.advancePipelineRunsForRun(siblingRunId);
      this.advanceSuiteRunsForRun(siblingRunId);
      const siblingRun = this.getRun(siblingRunId);
      if (siblingRun) {
        this.emitStream("run.updated", { run: siblingRun }, { lab_run_id: siblingRunId });
      }
    }
    this.refreshCampaignForRun(labRunId);

    const run = this.getRun(labRunId);
    if (!run) throw new NotFoundError(`Nie znaleziono wykonania '${labRunId}'.`);
    this.emitStream("run.updated", { run }, { lab_run_id: labRunId, attempt_id: attemptId });
    return run;
  }

  reconcileAttempt(
    attemptId: string,
    input: ReconcileAttemptInput,
    audit?: SecurityAuditContext,
  ): LabRunRecord {
    const allowedStates = new Set(["stopped", "completed", "failed", "not_started"]);
    if (!allowedStates.has(input.confirmed_target_state)) {
      throw new ValidationError(
        "confirmed_target_state musi mieć wartość 'stopped', 'completed', 'failed' albo 'not_started'.",
        [
          {
            field: "confirmed_target_state",
            code: "INVALID_CONFIRMED_TARGET_STATE",
            message: "Dozwolone stany potwierdzenia na celu: stopped, completed, failed, not_started.",
          },
        ],
      );
    }

    const actorRole: ActorRole = input.actor_role ?? "operator";
    if (actorRole !== "operator" && actorRole !== "activator" && actorRole !== "admin") {
      throw new ForbiddenError(
        `Rola '${actorRole}' nie ma uprawnień do uzgadniania i zwalniania rezerwacji zasobu.`,
      );
    }
    const actor =
      typeof input.actor === "string" && input.actor.trim().length > 0
        ? input.actor.trim()
        : "operator";

    const { labRunId, reevaluatedRunIds } = this.runInTransaction(() => {
      const now = nowIso();
      this.transitionExpiredLeasesToReconciling(now);

      const attempt = this.db
        .prepare("SELECT * FROM run_attempts WHERE attempt_id = ?")
        .get(attemptId) as Record<string, unknown> | undefined;
      if (!attempt) {
        throw new NotFoundError(`Nie znaleziono próby '${attemptId}'.`);
      }
      if (String(attempt.status) !== "reconciling") {
        throw new ConflictError(
          `Próba '${attemptId}' nie znajduje się w stanie uzgadniania (bieżący stan: '${String(attempt.status)}').`,
          "ATTEMPT_NOT_RECONCILING",
        );
      }

      const prevGen = Number(attempt.lease_generation);
      const fencedGen = prevGen + 1;
      const existingVerdict = attempt.verdict === null ? null : (attempt.verdict as Verdict);
      const finalVerdict: Verdict =
        existingVerdict === "timed_out" || existingVerdict === "infra_error" ||
        existingVerdict === "cancelled" || existingVerdict === "failed"
          ? existingVerdict
          : "incomplete";
      const submittedId = typeof attempt.target_execution_id === "string"
        ? attempt.target_execution_id.trim() : "";
      if (input.target_execution_id != null && typeof input.target_execution_id !== "string") {
        throw new ValidationError("Pole target_execution_id musi być identyfikatorem tekstowym.");
      }
      const confirmedId = input.target_execution_id?.trim();
      if (submittedId && confirmedId && submittedId !== confirmedId) {
        throw new ConflictError(
          "Potwierdzenie dotyczy innego zadania niż przypisane do tej próby.",
          "TARGET_EXECUTION_ID_MISMATCH",
        );
      }
      const targetExecId = submittedId || confirmedId || null;

      this.db
        .prepare(
          `UPDATE run_attempts
              SET status = ?,
                  verdict = ?,
                  wait_reason = NULL,
                  lease_token = NULL,
                  lease_generation = ?,
                  target_execution_id = ?,
                  finished_at = COALESCE(finished_at, ?),
                  updated_at = ?
            WHERE attempt_id = ?`,
        )
        .run(finalVerdict === "cancelled" ? "cancelled" : "failed", finalVerdict,
          fencedGen, targetExecId, now, now, attemptId);

      this.db
        .prepare(
          `UPDATE lab_runs
              SET status = ?, verdict = ?, updated_at = ?
            WHERE lab_run_id = ?`,
        )
        .run(finalVerdict === "cancelled" ? "cancelled" : "completed", finalVerdict,
          now, String(attempt.lab_run_id));

      this.db
        .prepare(
          `UPDATE resource_reservations
              SET status = 'released', released_at = ?
            WHERE attempt_id = ? AND status IN ('active', 'held_reconciling')`,
        )
        .run(now, attemptId);

      if (attempt.claimed_by_worker_id) {
        const workerStillBusy = this.db
          .prepare(
            `SELECT 1 FROM resource_reservations
              WHERE holder_worker_id = ? AND status = 'active'
              LIMIT 1`,
          )
          .get(String(attempt.claimed_by_worker_id));
        if (!workerStillBusy) {
          this.db
            .prepare("UPDATE workers SET status = 'online' WHERE worker_id = ? AND status = 'busy'")
            .run(String(attempt.claimed_by_worker_id));
        }
      }

      this.appendEventInternal({
        lab_run_id: String(attempt.lab_run_id),
        attempt_id: attemptId,
        level: "info",
        source: "portal",
        event_type: "attempt.reconciled",
        message: `Uzgodniono stan próby ${attemptId} (cel: ${input.confirmed_target_state}, odcięto gen ${prevGen} -> ${fencedGen}) i zwolniono rezerwację zasobu.`,
        payload: {
          confirmed_target_state: input.confirmed_target_state,
          actor,
          actor_role: actorRole,
          previous_lease_generation: prevGen,
          fenced_lease_generation: fencedGen,
          target_execution_id: targetExecId,
          verdict: finalVerdict,
          note: input.note ?? null,
        },
      });

      this.updateQualificationsForRunInternal(String(attempt.lab_run_id), finalVerdict, now);
      const reevaluatedRunIds = this.reevaluatePendingParityForCampaignsInternal(
        String(attempt.lab_run_id),
        now,
        false,
      );
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? actor,
        action: "attempt.reconciled",
        target_type: "run_attempt",
        target_id: attemptId,
        ip_address: audit?.ip_address ?? null,
        metadata: {
          lab_run_id: String(attempt.lab_run_id),
          confirmed_target_state: input.confirmed_target_state,
          verdict: finalVerdict,
        },
      });
      return { labRunId: String(attempt.lab_run_id), reevaluatedRunIds };
    });

    this.advancePipelineRunsForRun(labRunId);
    this.advanceSuiteRunsForRun(labRunId);
    for (const siblingRunId of reevaluatedRunIds) {
      this.advancePipelineRunsForRun(siblingRunId);
      this.advanceSuiteRunsForRun(siblingRunId);
      const siblingRun = this.getRun(siblingRunId);
      if (siblingRun) {
        this.emitStream("run.updated", { run: siblingRun }, { lab_run_id: siblingRunId });
      }
    }
    this.refreshCampaignForRun(labRunId);
    const run = this.getRun(labRunId);
    if (!run) throw new NotFoundError(`Nie znaleziono wykonania '${labRunId}'.`);
    return run;
  }

  private updateQualificationsForRunInternal(
    labRunId: string,
    finalVerdict: Verdict,
    now: string,
  ): void {
    const runningQuals = this.db
      .prepare("SELECT * FROM version_qualifications WHERE status = 'running'")
      .all() as Record<string, unknown>[];

    for (const q of runningQuals) {
      const runIds = JSON.parse(String(q.run_ids_json)) as string[];
      if (!runIds.includes(labRunId)) continue;

      const qualificationId = String(q.qualification_id);
      const versionId = String(q.version_id);
      const requiredPasses = Number(q.required_passes);
      let completedPasses = Number(q.completed_passes);
      let failedRuns = Number(q.failed_runs);

      if (finalVerdict === "passed") {
        completedPasses += 1;
      } else {
        failedRuns += 1;
      }

      if (failedRuns > 0) {
        this.db
          .prepare(
            `UPDATE version_qualifications
                SET completed_passes = ?, failed_runs = ?, status = 'rejected', finished_at = ?
              WHERE qualification_id = ?`,
          )
          .run(completedPasses, failedRuns, now, qualificationId);
        this.db
          .prepare(
            `UPDATE scenario_versions
                SET qualification_status = 'rejected'
              WHERE version_id = ?`,
          )
          .run(versionId);
        // Cancel remaining queued sibling runs for this failed qualification.
        for (const siblingId of runIds) {
          if (siblingId === labRunId) continue;
          this.db
            .prepare(
              `UPDATE run_attempts
                  SET status = 'cancelled', verdict = 'cancelled',
                      wait_reason = 'Anulowano po niepowodzeniu wcześniejszej próby kwalifikacji',
                      finished_at = ?, updated_at = ?
                WHERE lab_run_id = ? AND status = 'queued'`,
            )
            .run(now, now, siblingId);
          this.db
            .prepare(
              `UPDATE lab_runs
                  SET status = 'cancelled', verdict = 'cancelled', cancel_requested_at = ?, updated_at = ?
                WHERE lab_run_id = ? AND status = 'queued'`,
            )
            .run(now, now, now, siblingId);
        }
      } else if (completedPasses >= requiredPasses) {
        this.db
          .prepare(
            `UPDATE version_qualifications
                SET completed_passes = ?, failed_runs = ?, status = 'qualified', finished_at = ?
              WHERE qualification_id = ?`,
          )
          .run(completedPasses, failedRuns, now, qualificationId);
        this.db
          .prepare(
            `UPDATE scenario_versions
                SET qualification_status = 'qualified'
              WHERE version_id = ?`,
          )
          .run(versionId);
      } else {
        this.db
          .prepare(
            `UPDATE version_qualifications
                SET completed_passes = ?, failed_runs = ?
              WHERE qualification_id = ?`,
          )
          .run(completedPasses, failedRuns, qualificationId);
      }
    }
  }

  private expireAuthoringSessionsInternal(now: string): void {
    this.db
      .prepare(
        `UPDATE authoring_sessions
            SET status = 'expired', finished_at = COALESCE(finished_at, ?)
          WHERE status = 'active' AND expires_at <= ?`,
      )
      .run(now, now);
  }

  private mapAuthoringSession(row: Record<string, unknown>): AuthoringSessionRecord {
    const sessionId = String(row.session_id);
    const actionRows = this.db
      .prepare("SELECT * FROM authoring_session_actions WHERE session_id = ? ORDER BY seq ASC")
      .all(sessionId) as Record<string, unknown>[];
    const actions: AuthoringSessionActionRecord[] = actionRows.map((a) => ({
      action_id: String(a.action_id),
      session_id: sessionId,
      seq: Number(a.seq),
      action_type: String(a.action_type),
      selector_or_command: a.selector_or_command === null ? null : String(a.selector_or_command),
      observed_effect: String(a.observed_effect),
      payload: JSON.parse(String(a.payload_json)) as Record<string, unknown>,
      created_at: String(a.created_at),
    }));
    return {
      session_id: sessionId,
      scenario_id: String(row.scenario_id),
      mode: row.mode as ScenarioMode,
      ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
      environment_id: String(row.environment_id),
      client_id: row.client_id as AuthoringClientId,
      author: String(row.author),
      status: row.status as AuthoringSessionRecord["status"],
      max_actions: Number(row.max_actions),
      actions_used: Number(row.actions_used),
      timeout_s: Number(row.timeout_s),
      expires_at: String(row.expires_at),
      evidence_ids: JSON.parse(String(row.evidence_ids_json)) as string[],
      actions,
      created_at: String(row.created_at),
      finished_at: row.finished_at === null ? null : String(row.finished_at),
    };
  }

  startAuthoringSession(
    input: {
      readonly scenario_id: string;
      readonly environment_id?: string | null;
      readonly client_id?: AuthoringClientId;
      readonly author?: string;
      readonly max_actions?: number;
      readonly timeout_s?: number;
    },
    audit?: SecurityAuditContext,
  ): AuthoringSessionRecord {
    const scenario = this.getScenario(input.scenario_id);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${input.scenario_id}'.`);
    }
    const clientId: AuthoringClientId =
      input.client_id === "codex" || input.client_id === "gemini" ? input.client_id : "portal";
    const envs = this.listEnvironments();
    const resolvedEnv = input.environment_id
      ? envs.find((e) => e.environment_id === input.environment_id)
      : envs.find((e) => e.supported_modes.includes(scenario.mode));
    if (!resolvedEnv || !resolvedEnv.supported_modes.includes(scenario.mode)) {
      throw new ValidationError("Środowisko sesji demonstracji nie obsługuje trybu scenariusza.");
    }
    const maxActions =
      typeof input.max_actions === "number" && Number.isInteger(input.max_actions) && input.max_actions >= 1 && input.max_actions <= 200
        ? input.max_actions
        : 25;
    const timeoutS =
      typeof input.timeout_s === "number" && Number.isInteger(input.timeout_s) && input.timeout_s >= 10 && input.timeout_s <= 14_400
        ? input.timeout_s
        : 1800;
    const author =
      typeof input.author === "string" && input.author.trim().length > 0
        ? input.author.trim()
        : clientId;

    const sessionId = this.runInTransaction(() => {
      const now = nowIso();
      this.transitionExpiredLeasesToReconciling(now);
      this.expireAuthoringSessionsInternal(now);
      this.expireIdleUiRecorderSessionsInternal(now);

      const reqResources = requiredResourcesForExecution(scenario.mode, scenario.ui_scope);
      for (const resKind of reqResources) {
        const busyRun = this.db
          .prepare(
            `SELECT COALESCE(attempt_id, recorder_session_id, reservation_id) AS attempt_id FROM resource_reservations
              WHERE environment_id = ? AND resource_kind = ? AND status IN ('active', 'held_reconciling')
              LIMIT 1`,
          )
          .get(resolvedEnv.environment_id, resKind) as { attempt_id: string } | undefined;
        if (busyRun) {
          throw new ConflictError(
            `Zasób ${resKind} w środowisku ${resolvedEnv.environment_id} jest zajęty przez próbę ${busyRun.attempt_id}.`,
            "RESOURCE_BUSY",
          );
        }
        const busySession = this.db
          .prepare(
            `SELECT session_id, mode, ui_scope FROM authoring_sessions
              WHERE environment_id = ? AND status = 'active' AND expires_at > ?
              LIMIT 1`,
          )
          .get(resolvedEnv.environment_id, now) as
          | { session_id: string; mode: ScenarioMode; ui_scope: UiScope | null }
          | undefined;
        if (
          busySession &&
          requiredResourcesForExecution(busySession.mode, busySession.ui_scope).includes(resKind)
        ) {
          throw new ConflictError(
            `Zasób ${resKind} w środowisku ${resolvedEnv.environment_id} jest zajęty przez sesję ${busySession.session_id}.`,
            "RESOURCE_BUSY",
          );
        }
      }

      const id = `auth_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      const expiresAt = addSecondsIso(timeoutS);
      this.db
        .prepare(
          `INSERT INTO authoring_sessions (
            session_id, scenario_id, mode, ui_scope, environment_id, client_id,
            author, status, max_actions, actions_used, timeout_s, expires_at,
            evidence_ids_json, created_at, finished_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, 'active', ?, 0, ?, ?, '[]', ?, NULL)`,
        )
        .run(
          id,
          scenario.scenario_id,
          scenario.mode,
          scenario.ui_scope,
          resolvedEnv.environment_id,
          clientId,
          author,
          maxActions,
          timeoutS,
          expiresAt,
          now,
        );
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? author,
        action: "authoring_session.started",
        target_type: "authoring_session",
        target_id: id,
        ip_address: audit?.ip_address ?? null,
        metadata: {
          scenario_id: scenario.scenario_id,
          environment_id: resolvedEnv.environment_id,
          client_id: clientId,
        },
      });
      return id;
    });

    return this.getAuthoringSession(sessionId)!;
  }

  recordAuthoringSessionAction(
    sessionId: string,
    input: {
      readonly action_type: string;
      readonly selector_or_command?: string | null;
      readonly observed_effect: string;
      readonly payload?: Record<string, unknown>;
    },
  ): AuthoringSessionRecord {
    const actionType = typeof input.action_type === "string" ? input.action_type.trim() : "";
    const observedEffect =
      typeof input.observed_effect === "string" ? input.observed_effect.trim() : "";
    if (!actionType || !observedEffect) {
      throw new ValidationError("Akcja demonstracji wymaga pól action_type oraz observed_effect.");
    }

    this.runInTransaction(() => {
      const now = nowIso();
      this.expireAuthoringSessionsInternal(now);
      const row = this.db
        .prepare("SELECT * FROM authoring_sessions WHERE session_id = ?")
        .get(sessionId) as Record<string, unknown> | undefined;
      if (!row) {
        throw new NotFoundError(`Nie znaleziono sesji demonstracji '${sessionId}'.`);
      }
      if (row.status !== "active") {
        throw new ConflictError(
          `Sesja demonstracji '${sessionId}' nie jest aktywna (stan: ${String(row.status)}).`,
          "SESSION_NOT_ACTIVE",
        );
      }

      const mode = row.mode as ScenarioMode;
      const uiScope = row.ui_scope === null ? null : (row.ui_scope as UiScope);
      const isUiAction = actionType.startsWith("ui.");
      const isSolverAction = actionType.startsWith("solver.");
      if (mode === "solver_headless" && !isSolverAction) {
        throw new ValidationError("Sesja solver_headless dopuszcza wyłącznie operacje 'solver.*'.");
      }
      if (mode === "ui" && uiScope === "interface_only" && !isUiAction) {
        throw new ValidationError("Sesja ui (interface_only) dopuszcza wyłącznie operacje 'ui.*'.");
      }
      if (mode === "ui" && uiScope === "interface_and_solver" && !isUiAction && !isSolverAction) {
        throw new ValidationError(
          "Sesja ui (interface_and_solver) dopuszcza operacje 'ui.*' lub 'solver.*'.",
        );
      }

      const actionsUsed = Number(row.actions_used);
      const maxActions = Number(row.max_actions);
      const seq = actionsUsed + 1;
      const actionId = `act_${randomUUID().replace(/-/g, "").slice(0, 12)}`;

      this.db
        .prepare(
          `INSERT INTO authoring_session_actions (
            action_id, session_id, seq, action_type, selector_or_command,
            observed_effect, payload_json, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          actionId,
          sessionId,
          seq,
          actionType,
          input.selector_or_command ?? null,
          observedEffect,
          JSON.stringify(input.payload ?? {}),
          now,
        );

      const evidenceIds = JSON.parse(String(row.evidence_ids_json)) as string[];
      evidenceIds.push(actionId);
      const exhausted = seq >= maxActions;

      this.db
        .prepare(
          `UPDATE authoring_sessions
              SET actions_used = ?,
                  evidence_ids_json = ?,
                  status = ?,
                  finished_at = ?
            WHERE session_id = ?`,
        )
        .run(
          seq,
          JSON.stringify(evidenceIds),
          exhausted ? "budget_exhausted" : "active",
          exhausted ? now : null,
          sessionId,
        );
    });

    return this.getAuthoringSession(sessionId)!;
  }

  finishAuthoringSession(sessionId: string): AuthoringSessionRecord {
    this.runInTransaction(() => {
      const now = nowIso();
      const row = this.db
        .prepare("SELECT status FROM authoring_sessions WHERE session_id = ?")
        .get(sessionId) as { status: string } | undefined;
      if (!row) {
        throw new NotFoundError(`Nie znaleziono sesji demonstracji '${sessionId}'.`);
      }
      if (row.status === "active") {
        this.db
          .prepare(
            `UPDATE authoring_sessions
                SET status = 'finished', finished_at = ?
              WHERE session_id = ?`,
          )
          .run(now, sessionId);
      }
    });
    return this.getAuthoringSession(sessionId)!;
  }

  getAuthoringSession(sessionId: string): AuthoringSessionRecord | null {
    const now = nowIso();
    this.expireAuthoringSessionsInternal(now);
    const row = this.db
      .prepare("SELECT * FROM authoring_sessions WHERE session_id = ?")
      .get(sessionId) as Record<string, unknown> | undefined;
    return row ? this.mapAuthoringSession(row) : null;
  }

  listAuthoringSessions(scenarioId?: string | null): AuthoringSessionRecord[] {
    const now = nowIso();
    this.expireAuthoringSessionsInternal(now);
    const rows = scenarioId
      ? (this.db
          .prepare(
            "SELECT * FROM authoring_sessions WHERE scenario_id = ? ORDER BY created_at DESC",
          )
          .all(scenarioId) as Record<string, unknown>[])
      : (this.db
          .prepare("SELECT * FROM authoring_sessions ORDER BY created_at DESC LIMIT 50")
          .all() as Record<string, unknown>[]);
    return rows.map((r) => this.mapAuthoringSession(r));
  }

  diffScenarioVersions(
    targetVersionId: string,
    againstVersionId?: string | null,
  ): ScenarioVersionDiffRecord {
    const target = this.getVersion(targetVersionId);
    if (!target) {
      throw new NotFoundError(`Nie znaleziono wersji '${targetVersionId}'.`);
    }
    const scenario = this.getScenario(target.scenario_id);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${target.scenario_id}'.`);
    }

    let base: ScenarioVersionRecord | null = null;
    if (againstVersionId && againstVersionId.trim().length > 0) {
      const candidate = this.getVersion(againstVersionId.trim());
      if (!candidate || candidate.scenario_id !== target.scenario_id) {
        throw new NotFoundError(`Wersja bazowa '${againstVersionId}' nie należy do scenariusza.`);
      }
      base = candidate;
    } else if (scenario.active_version_id && scenario.active_version_id !== target.version_id) {
      base = this.getVersion(scenario.active_version_id);
    } else {
      base =
        scenario.versions.find((v) => v.version_number < target.version_number) ?? null;
    }

    const targetPkg = this.readPackageBundle(target.package_sha256);
    const basePkg = base ? this.readPackageBundle(base.package_sha256) : null;

    return buildScenarioVersionDiff({
      target,
      targetEntrypointSource: targetPkg?.files[target.entrypoint] ?? "",
      base,
      baseEntrypointSource: base ? (basePkg?.files[base.entrypoint] ?? "") : "",
    });
  }

  private mapQualification(row: Record<string, unknown>): VersionQualificationRecord {
    return {
      qualification_id: String(row.qualification_id),
      version_id: String(row.version_id),
      scenario_id: String(row.scenario_id),
      package_sha256: String(row.package_sha256),
      environment_id: String(row.environment_id),
      requested_profile: String(row.requested_profile),
      required_passes: Number(row.required_passes),
      completed_passes: Number(row.completed_passes),
      failed_runs: Number(row.failed_runs),
      status: row.status as VersionQualificationRecord["status"],
      run_ids: JSON.parse(String(row.run_ids_json)) as string[],
      requested_by: String(row.requested_by),
      created_at: String(row.created_at),
      finished_at: row.finished_at === null ? null : String(row.finished_at),
    };
  }

  startVersionQualification(
    versionId: string,
    input: {
      readonly environment_id?: string | null;
      readonly requested_profile?: string | null;
      readonly required_passes?: number;
      readonly requested_by?: string;
    } = {},
  ): VersionQualificationRecord {
    const version = this.getVersion(versionId);
    if (!version) {
      throw new NotFoundError(`Nie znaleziono wersji '${versionId}'.`);
    }
    const pkg = this.readPackageBundle(version.package_sha256);
    if (!pkg || !pkg.files[version.entrypoint]) {
      throw new ValidationError(
        `Wersja '${versionId}' nie zawiera pliku wykonawczego '${version.entrypoint}' — najpierw opublikuj pakiet przez testlab publish.`,
      );
    }

    const defaultPasses = version.timeout_s <= 300 ? 3 : 1;
    const requiredPasses =
      typeof input.required_passes === "number" &&
      Number.isInteger(input.required_passes) &&
      input.required_passes >= 1 &&
      input.required_passes <= 5
        ? input.required_passes
        : defaultPasses;
    const requestedBy =
      typeof input.requested_by === "string" && input.requested_by.trim().length > 0
        ? input.requested_by.trim()
        : "verifier";

    const runIds: string[] = [];
    let resolvedEnvId = "";
    let resolvedProfile = "";

    for (let i = 0; i < requiredPasses; i += 1) {
      const { run } = this.enqueueRun({
        scenario_id: version.scenario_id,
        version_id: version.version_id,
        environment_id: input.environment_id ?? undefined,
        requested_profile: input.requested_profile ?? undefined,
        trigger_source: "verification",
        requested_by: requestedBy,
      });
      runIds.push(run.lab_run_id);
      resolvedEnvId = run.environment_id;
      resolvedProfile = run.requested_profile;
    }

    const qualId = `qual_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const now = nowIso();
    this.runInTransaction(() => {
      this.db
        .prepare(
          `INSERT INTO version_qualifications (
            qualification_id, version_id, scenario_id, package_sha256,
            environment_id, requested_profile, required_passes,
            completed_passes, failed_runs, status, run_ids_json,
            requested_by, created_at, finished_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, 0, 0, 'running', ?, ?, ?, NULL)`,
        )
        .run(
          qualId,
          version.version_id,
          version.scenario_id,
          version.package_sha256,
          resolvedEnvId,
          resolvedProfile,
          requiredPasses,
          JSON.stringify(runIds),
          requestedBy,
          now,
        );
      this.db
        .prepare("UPDATE scenario_versions SET qualification_status = 'pending_verification' WHERE version_id = ?")
        .run(version.version_id);
    });

    return this.listVersionQualifications(version.version_id).find(
      (q) => q.qualification_id === qualId,
    )!;
  }

  listVersionQualifications(versionId: string): VersionQualificationRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM version_qualifications WHERE version_id = ? ORDER BY created_at DESC")
      .all(versionId) as Record<string, unknown>[];
    return rows.map((r) => this.mapQualification(r));
  }

  markVersionQualifiedForTest(versionId: string): void {
    const version = this.getVersion(versionId);
    if (!version) {
      throw new NotFoundError(`Nie znaleziono wersji '${versionId}'.`);
    }
    this.db
      .prepare("UPDATE scenario_versions SET qualification_status = 'qualified' WHERE version_id = ?")
      .run(version.version_id);
  }

  private resolveAuthorUserId(rawCreatedBy: string): string {
    const trimmed = typeof rawCreatedBy === "string" ? rawCreatedBy.trim() : "";
    if (!trimmed) return "unknown";
    const row = this.db
      .prepare(
        `SELECT user_id FROM users
          WHERE user_id = ? OR LOWER(github_login) = LOWER(?)
          LIMIT 1`,
      )
      .get(trimmed, trimmed) as { user_id: string } | undefined;
    return row ? String(row.user_id) : trimmed;
  }

  private mapScientificReview(row: Record<string, unknown>): ScientificReviewRecord {
    return {
      review_id: String(row.review_id),
      scenario_id: String(row.scenario_id),
      version_id: String(row.version_id),
      review_kind: row.review_kind as ScientificReviewKind,
      author_user_id: String(row.author_user_id),
      reviewer_user_id: String(row.reviewer_user_id),
      rationale: String(row.rationale),
      diff_hash: String(row.diff_hash),
      created_at: String(row.created_at),
    };
  }

  listScientificReviews(versionId: string): ScientificReviewRecord[] {
    const rows = this.db
      .prepare(
        "SELECT * FROM scientific_reviews WHERE version_id = ? ORDER BY created_at DESC, review_id DESC",
      )
      .all(versionId) as Record<string, unknown>[];
    return rows.map((row) => this.mapScientificReview(row));
  }

  createScientificReview(
    input: {
      readonly scenario_id?: string;
      readonly version_id: string;
      readonly review_kind: ScientificReviewKind;
      readonly reviewer_user_id: string;
      readonly rationale: string;
    },
    audit?: SecurityAuditContext,
  ): ScientificReviewRecord {
    if (
      input.review_kind !== "criteria_change_approval" &&
      input.review_kind !== "exploratory_fidelity_waiver"
    ) {
      throw new ValidationError(
        "Nieprawidłowa wartość review_kind (dozwolone: criteria_change_approval, exploratory_fidelity_waiver).",
      );
    }
    const rationale = typeof input.rationale === "string" ? input.rationale.trim() : "";
    if (!rationale) {
      throw new ValidationError("Pole rationale recenzji naukowej jest wymagane.");
    }
    const version = this.getVersion(input.version_id);
    if (!version) {
      throw new NotFoundError(`Nie znaleziono wersji '${input.version_id}'.`);
    }
    if (
      typeof input.scenario_id === "string" &&
      input.scenario_id.trim().length > 0 &&
      input.scenario_id.trim() !== version.scenario_id
    ) {
      throw new ValidationError(
        `Wersja '${version.version_id}' nie należy do scenariusza '${input.scenario_id}'.`,
      );
    }
    const scenario = this.getScenario(version.scenario_id);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${version.scenario_id}'.`);
    }

    const reviewerKey = typeof input.reviewer_user_id === "string" ? input.reviewer_user_id.trim() : "";
    if (!reviewerKey) {
      throw new ForbiddenError("Recenzja naukowa wymaga zidentyfikowanego recenzenta.");
    }
    const reviewerRow = this.db
      .prepare(
        `SELECT * FROM users
          WHERE user_id = ? OR LOWER(github_login) = LOWER(?)
          LIMIT 1`,
      )
      .get(reviewerKey, reviewerKey) as Record<string, unknown> | undefined;
    if (!reviewerRow) {
      throw new ForbiddenError("Recenzent naukowy musi być zarejestrowanym użytkownikiem Huba.");
    }
    const reviewer = this.mapUser(reviewerRow);
    if (reviewer.rbac_role !== "scientific_reviewer" && reviewer.rbac_role !== "admin") {
      throw new ForbiddenError(
        `Rola '${reviewer.rbac_role}' nie posiada uprawnień do wystawiania recenzji naukowych (wymagana: scientific_reviewer lub admin).`,
      );
    }

    const authorUserId = this.resolveAuthorUserId(version.created_by);
    if (
      reviewer.user_id === authorUserId ||
      reviewer.github_login.toLowerCase() === version.created_by.trim().toLowerCase()
    ) {
      throw new ForbiddenError(
        "Zasada dwóch par oczu zabrania zatwierdzania własnej wersji badania (reviewer_user_id !== author_user_id).",
      );
    }

    const baseVersionId =
      scenario.active_version_id && scenario.active_version_id !== version.version_id
        ? scenario.active_version_id
        : null;
    const diff = baseVersionId
      ? this.diffScenarioVersions(version.version_id, baseVersionId)
      : this.diffScenarioVersions(version.version_id);
    const diffHash = computeCriteriaDiffHash(diff);
    const reviewId = `rev_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const now = nowIso();

    this.runInTransaction(() => {
      this.db
        .prepare(
          `INSERT INTO scientific_reviews (
            review_id, scenario_id, version_id, review_kind,
            author_user_id, reviewer_user_id, rationale, diff_hash, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          reviewId,
          version.scenario_id,
          version.version_id,
          input.review_kind,
          authorUserId,
          reviewer.user_id,
          rationale,
          diffHash,
          now,
        );
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? reviewer.user_id,
        action: "version.scientific_review_created",
        target_type: "scenario_version",
        target_id: version.version_id,
        ip_address: audit?.ip_address ?? null,
        metadata: {
          review_id: reviewId,
          scenario_id: version.scenario_id,
          review_kind: input.review_kind,
          author_user_id: authorUserId,
          reviewer_user_id: reviewer.user_id,
          diff_hash: diffHash,
        },
      });
    });

    const created = this.db
      .prepare("SELECT * FROM scientific_reviews WHERE review_id = ?")
      .get(reviewId) as Record<string, unknown>;
    return this.mapScientificReview(created);
  }

  private mapActivation(row: Record<string, unknown>): VersionActivationRecord {
    return {
      activation_id: String(row.activation_id),
      scenario_id: String(row.scenario_id),
      version_id: String(row.version_id),
      previous_version_id:
        row.previous_version_id === null ? null : String(row.previous_version_id),
      action: row.action as VersionActivationRecord["action"],
      actor: String(row.actor),
      actor_role: row.actor_role as ActorRole,
      criteria_changed: Number(row.criteria_changed) === 1,
      reason: row.reason === null ? null : String(row.reason),
      created_at: String(row.created_at),
    };
  }

  listVersionActivations(scenarioId: string): VersionActivationRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM version_activations WHERE scenario_id = ? ORDER BY created_at DESC")
      .all(scenarioId) as Record<string, unknown>[];
    return rows.map((r) => this.mapActivation(r));
  }

  private hasIndependentCriteriaReview(
    version: ScenarioVersionRecord,
    diff: ScenarioVersionDiffRecord,
  ): boolean {
    const expectedDiffHash = computeCriteriaDiffHash(diff);
    const authorUserId = this.resolveAuthorUserId(version.created_by);
    const reviewRow = this.db
      .prepare(
        `SELECT r.review_id, r.reviewer_user_id, u.rbac_role, u.github_login
           FROM scientific_reviews r
           JOIN users u ON u.user_id = r.reviewer_user_id
          WHERE r.scenario_id = ?
            AND r.version_id = ?
            AND r.review_kind = 'criteria_change_approval'
            AND r.diff_hash = ?
            AND r.reviewer_user_id <> ?
            AND u.rbac_role IN ('scientific_reviewer', 'admin')
          ORDER BY r.created_at DESC
          LIMIT 1`,
      )
      .get(version.scenario_id, version.version_id, expectedDiffHash, authorUserId) as
      | { review_id: string; reviewer_user_id: string; rbac_role: string; github_login: string }
      | undefined;
    return Boolean(
      reviewRow &&
        reviewRow.github_login.trim().toLowerCase() !== version.created_by.trim().toLowerCase(),
    );
  }

  activateScenarioVersion(
    versionId: string,
    input: {
      readonly actor?: string;
      readonly actor_role?: ActorRole;
      readonly actor_rbac_role?: RbacRole;
      readonly expected_previous_version_id?: string | null;
      readonly criteria_review_approved?: boolean;
      readonly reason?: string | null;
    } = {},
    audit?: SecurityAuditContext,
  ): { scenario: ScenarioDetailRecord; activation: VersionActivationRecord } {
    const role: ActorRole = input.actor_role ?? "activator";
    if (role !== "activator" && role !== "admin") {
      throw new ForbiddenError(
        `Rola '${role}' nie posiada uprawnień do aktywacji wersji scenariusza.`,
      );
    }

    const version = this.getVersion(versionId);
    if (!version) {
      throw new NotFoundError(`Nie znaleziono wersji '${versionId}'.`);
    }
    if (version.qualification_status !== "qualified") {
      throw new ConflictError(
        `Wersja '${versionId}' nie przeszła kwalifikacji (bieżący stan: '${version.qualification_status}').`,
        "VERSION_NOT_QUALIFIED",
      );
    }

    const scenarioBefore = this.getScenario(version.scenario_id);
    if (!scenarioBefore) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${version.scenario_id}'.`);
    }

    const baseVersionId =
      scenarioBefore.active_version_id && scenarioBefore.active_version_id !== versionId
        ? scenarioBefore.active_version_id
        : null;
    const diff = baseVersionId ? this.diffScenarioVersions(versionId, baseVersionId) : null;
    const criteriaChanged = diff?.criteria_changed ?? false;
    const isProtectedGate =
      scenarioBefore.catalog_tier === "pr_gate" || scenarioBefore.catalog_tier === "release_gate";

    if (criteriaChanged && diff) {
      const hasIndependentScientificReview = this.hasIndependentCriteriaReview(version, diff);

      if (isProtectedGate) {
        if (!hasIndependentScientificReview) {
          throw new ConflictError(
            "Zmiana kryteriów, wzorca lub tolerancji na bramce pr_gate/release_gate wymaga niezależnej recenzji naukowej w scientific_reviews (zasada dwóch par oczu: reviewer !== author).",
            "FOUR_EYES_REVIEW_REQUIRED",
          );
        }
      } else if (!hasIndependentScientificReview && input.criteria_review_approved !== true) {
        throw new ConflictError(
          "Zmiana kryteriów, wzorca lub tolerancji wymaga jawnego zatwierdzenia przeglądu merytorycznego (criteria_review_approved: true).",
          "CRITERIA_REVIEW_REQUIRED",
        );
      }
    }

    if (
      isProtectedGate &&
      input.actor_rbac_role !== undefined &&
      input.actor_rbac_role !== "scientific_reviewer" &&
      input.actor_rbac_role !== "admin"
    ) {
      throw new ForbiddenError(
        `Aktywacja wersji na bramce '${scenarioBefore.catalog_tier}' wymaga roli 'scientific_reviewer' lub 'admin'.`,
      );
    }

    const actor =
      typeof input.actor === "string" && input.actor.trim().length > 0
        ? input.actor.trim()
        : "operator";

    const activationId = this.runInTransaction(() => {
      const currentRow = this.db
        .prepare("SELECT active_version_id FROM scenarios WHERE scenario_id = ?")
        .get(version.scenario_id) as { active_version_id: string | null } | undefined;
      if (!currentRow) {
        throw new NotFoundError(`Nie znaleziono scenariusza '${version.scenario_id}'.`);
      }

      if (
        input.expected_previous_version_id !== undefined &&
        currentRow.active_version_id !== input.expected_previous_version_id
      ) {
        throw new ConflictError(
          `Konflikt aktywnej wersji: oczekiwano '${String(input.expected_previous_version_id)}', bieżąca aktywna to '${String(currentRow.active_version_id)}'. Wymagany ponowny przegląd.`,
          "ACTIVE_VERSION_CONFLICT",
        );
      }

      const now = nowIso();
      const id = `actv_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      this.db
        .prepare(
          `UPDATE scenarios
              SET active_version_id = ?, status = 'active', archived_at = NULL, archived_by = NULL, updated_at = ?
            WHERE scenario_id = ?`,
        )
        .run(version.version_id, now, version.scenario_id);

      this.db
        .prepare(
          `INSERT INTO version_activations (
            activation_id, scenario_id, version_id, previous_version_id,
            action, actor, actor_role, criteria_changed, reason, created_at
          ) VALUES (?, ?, ?, ?, 'activate', ?, ?, ?, ?, ?)`,
        )
        .run(
          id,
          version.scenario_id,
          version.version_id,
          currentRow.active_version_id,
          actor,
          role,
          criteriaChanged ? 1 : 0,
          input.reason ?? null,
          now,
        );
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? actor,
        action: "version.activated",
        target_type: "scenario_version",
        target_id: version.version_id,
        ip_address: audit?.ip_address ?? null,
        metadata: {
          activation_id: id,
          scenario_id: version.scenario_id,
          previous_version_id: currentRow.active_version_id,
          criteria_changed: criteriaChanged,
        },
      });
      return id;
    });

    const updated = this.getScenario(version.scenario_id)!;
    const activation = this.listVersionActivations(version.scenario_id).find(
      (a) => a.activation_id === activationId,
    )!;
    return { scenario: updated, activation };
  }

  rollbackScenarioVersion(
    scenarioId: string,
    input: {
      readonly target_version_id?: string | null;
      readonly expected_previous_version_id?: string | null;
      readonly actor?: string;
      readonly actor_role?: ActorRole;
      readonly actor_rbac_role?: RbacRole;
      readonly reason?: string | null;
    } = {},
    audit?: SecurityAuditContext,
  ): { scenario: ScenarioDetailRecord; activation: VersionActivationRecord } {
    const role: ActorRole = input.actor_role ?? "activator";
    if (role !== "activator" && role !== "admin") {
      throw new ForbiddenError(
        `Rola '${role}' nie posiada uprawnień do cofnięcia aktywnej wersji.`,
      );
    }

    const scenario = this.getScenario(scenarioId);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }

    if (
      (scenario.catalog_tier === "pr_gate" || scenario.catalog_tier === "release_gate") &&
      input.actor_rbac_role !== undefined &&
      input.actor_rbac_role !== "scientific_reviewer" &&
      input.actor_rbac_role !== "admin"
    ) {
      throw new ForbiddenError(
        `Cofnięcie wersji na bramce '${scenario.catalog_tier}' wymaga roli 'scientific_reviewer' lub 'admin'.`,
      );
    }

    const history = this.listVersionActivations(scenarioId);
    let targetVersionId = input.target_version_id?.trim() || null;
    if (!targetVersionId) {
      const prev = history.find(
        (h) =>
          h.previous_version_id &&
          h.previous_version_id !== scenario.active_version_id &&
          this.getVersion(h.previous_version_id)?.qualification_status === "qualified",
      );
      targetVersionId = prev?.previous_version_id ?? null;
    }

    if (!targetVersionId) {
      throw new ConflictError(
        "Brak poprzedniej zakwalifikowanej wersji do cofnięcia.",
        "NO_ROLLBACK_TARGET",
      );
    }

    const targetVersion = this.getVersion(targetVersionId);
    if (!targetVersion || targetVersion.scenario_id !== scenarioId) {
      throw new NotFoundError(`Wersja '${targetVersionId}' nie należy do scenariusza '${scenarioId}'.`);
    }
    const wasPreviouslyActive = history.some(
      (h) => h.version_id === targetVersionId || h.previous_version_id === targetVersionId,
    );
    if (!wasPreviouslyActive || targetVersionId === scenario.active_version_id) {
      throw new ConflictError(
        `Wersja '${targetVersionId}' nie była wcześniej aktywna (lub jest już aktywna) i nie stanowi prawidłowego celu rollbacku.`,
        "INVALID_ROLLBACK_TARGET",
      );
    }
    if (targetVersion.qualification_status !== "qualified") {
      throw new ConflictError(
        `Docelowa wersja cofnięcia '${targetVersionId}' nie jest zakwalifikowana.`,
        "VERSION_NOT_QUALIFIED",
      );
    }

    const baseVersionId =
      scenario.active_version_id && scenario.active_version_id !== targetVersion.version_id
        ? scenario.active_version_id
        : null;
    const diff = baseVersionId
      ? this.diffScenarioVersions(targetVersion.version_id, baseVersionId)
      : null;
    const criteriaChanged = diff?.criteria_changed ?? false;
    const isProtectedGate =
      scenario.catalog_tier === "pr_gate" || scenario.catalog_tier === "release_gate";
    if (isProtectedGate && criteriaChanged && diff) {
      if (!this.hasIndependentCriteriaReview(targetVersion, diff)) {
        throw new ConflictError(
          "Cofnięcie do wersji zmieniającej kryteria na bramce pr_gate/release_gate wymaga niezależnej recenzji naukowej w scientific_reviews (zasada dwóch par oczu: reviewer !== author).",
          "FOUR_EYES_REVIEW_REQUIRED",
        );
      }
    }

    const actor =
      typeof input.actor === "string" && input.actor.trim().length > 0
        ? input.actor.trim()
        : "operator";

    const activationId = this.runInTransaction(() => {
      const currentRow = this.db
        .prepare("SELECT active_version_id FROM scenarios WHERE scenario_id = ?")
        .get(scenarioId) as { active_version_id: string | null } | undefined;
      if (!currentRow) {
        throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
      }
      if (
        input.expected_previous_version_id !== undefined &&
        currentRow.active_version_id !== input.expected_previous_version_id
      ) {
        throw new ConflictError(
          `Konflikt aktywnej wersji przy rollbacku: oczekiwano '${String(input.expected_previous_version_id)}', bieżąca to '${String(currentRow.active_version_id)}'.`,
          "ACTIVE_VERSION_CONFLICT",
        );
      }

      const now = nowIso();
      const id = `actv_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      this.db
        .prepare(
          `UPDATE scenarios
              SET active_version_id = ?, status = 'active', archived_at = NULL, archived_by = NULL, updated_at = ?
            WHERE scenario_id = ?`,
        )
        .run(targetVersion.version_id, now, scenarioId);

      this.db
        .prepare(
          `INSERT INTO version_activations (
            activation_id, scenario_id, version_id, previous_version_id,
            action, actor, actor_role, criteria_changed, reason, created_at
          ) VALUES (?, ?, ?, ?, 'rollback', ?, ?, ?, ?, ?)`,
        )
        .run(
          id,
          scenarioId,
          targetVersion.version_id,
          currentRow.active_version_id,
          actor,
          role,
          criteriaChanged ? 1 : 0,
          input.reason ?? "Cofnięcie do poprzedniej zakwalifikowanej wersji",
          now,
        );
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? actor,
        action: "version.rolled_back",
        target_type: "scenario_version",
        target_id: targetVersion.version_id,
        ip_address: audit?.ip_address ?? null,
        metadata: {
          activation_id: id,
          scenario_id: scenarioId,
          previous_version_id: currentRow.active_version_id,
          criteria_changed: criteriaChanged,
        },
      });
      return id;
    });

    const updated = this.getScenario(scenarioId)!;
    const activation = this.listVersionActivations(scenarioId).find(
      (a) => a.activation_id === activationId,
    )!;
    return { scenario: updated, activation };
  }

  getStatusSnapshot(serverStartedAt: string): PortalStatusSnapshot {
    this.reconcileExpiredLeases();
    const scenarioCounts = this.db
      .prepare(
        `SELECT
           COUNT(*) AS total,
           SUM(CASE WHEN mode = 'solver_headless' THEN 1 ELSE 0 END) AS solver_headless,
           SUM(CASE WHEN mode = 'ui' THEN 1 ELSE 0 END) AS ui
         FROM scenarios`,
      )
      .get() as { total: number; solver_headless: number | null; ui: number | null };

    const queueCounts = this.db
      .prepare(
        `SELECT
           SUM(CASE WHEN status = 'queued' THEN 1 ELSE 0 END) AS pending,
           SUM(CASE WHEN status IN ('claimed', 'running') THEN 1 ELSE 0 END) AS running,
           SUM(CASE WHEN status = 'reconciling' THEN 1 ELSE 0 END) AS reconciling
         FROM run_attempts`,
      )
      .get() as {
      pending: number | null;
      running: number | null;
      reconciling: number | null;
    };

    const runsTotal = this.db
      .prepare("SELECT COUNT(*) AS total FROM lab_runs")
      .get() as { total: number };

    const workers = this.listWorkers();
    const solverWorkers = workers.filter((w) => w.worker_type === "runner-solver");
    const uiWorkers = workers.filter((w) => w.worker_type === "runner-ui");
    const solverOnline = solverWorkers.filter((w) => w.status !== "offline").length;
    const uiOnline = uiWorkers.filter((w) => w.status !== "offline").length;

    return {
      service: "testlab-portal",
      status: "ready",
      schema_version: "testlab/v1",
      storage: {
        sqlite_path: this.dbPath,
        artifacts_dir: this.artifactsDir,
        persistent: this.dbPath !== ":memory:",
      },
      counts: {
        scenarios_total: Number(scenarioCounts.total ?? 0),
        scenarios_solver_headless: Number(scenarioCounts.solver_headless ?? 0),
        scenarios_ui: Number(scenarioCounts.ui ?? 0),
        queue_pending: Number(queueCounts.pending ?? 0),
        queue_running: Number(queueCounts.running ?? 0),
        queue_reconciling: Number(queueCounts.reconciling ?? 0),
        runs_total: Number(runsTotal.total ?? 0),
      },
      workers: {
        solver_headless: {
          online: solverOnline,
          total: solverWorkers.length,
          status: solverOnline > 0 ? "ready" : "standby",
        },
        ui: {
          online: uiOnline,
          total: uiWorkers.length,
          status: uiOnline > 0 ? "ready" : "standby",
        },
      },
      server_started_at: serverStartedAt,
      now: nowIso(),
    };
  }

  // ── Stage 4: Suites, Pipelines (DAG + dependency gating), Schedules & Consistent Backup ──

  private mapSuite(row: Record<string, unknown>): TestSuiteRecord {
    return {
      suite_id: String(row.suite_id),
      name: String(row.name),
      description: String(row.description ?? ""),
      version_number: Number(row.version_number),
      scenario_ids: JSON.parse(String(row.scenario_ids_json)) as string[],
      selector:
        typeof row.selector_json === "string" && row.selector_json.trim()
          ? (JSON.parse(row.selector_json) as SuiteSelector)
          : null,
      created_by: String(row.created_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listSuites(): TestSuiteRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM test_suites ORDER BY updated_at DESC")
      .all() as Record<string, unknown>[];
    return rows.map((r) => this.mapSuite(r));
  }

  getSuite(suiteId: string): TestSuiteRecord | null {
    const row = this.db
      .prepare("SELECT * FROM test_suites WHERE suite_id = ?")
      .get(suiteId) as Record<string, unknown> | undefined;
    return row ? this.mapSuite(row) : null;
  }

  createSuite(input: TestSuiteInput): TestSuiteRecord {
    const rawName =
      typeof input.name === "string" && input.name.trim()
        ? input.name
        : typeof input.title === "string"
          ? input.title
          : "";
    const name = rawName.trim();
    if (!name) throw new ValidationError("Nazwa zestawu jest wymagana.");
    const scenarioIds = Array.isArray(input.scenario_ids)
      ? Array.from(new Set(input.scenario_ids.map((s) => String(s).trim()).filter(Boolean)))
      : [];
    const selectorJson = input.selector ? JSON.stringify(input.selector) : null;
    if (scenarioIds.length === 0 && !selectorJson) {
      throw new ValidationError("Zestaw musi zawierać co najmniej jeden scenariusz lub selektor.");
    }
    for (const sid of scenarioIds) {
      if (!this.getScenario(sid)) {
        throw new ValidationError(`Scenariusz '${sid}' nie istnieje w katalogu.`);
      }
    }
    const suiteId =
      typeof input.suite_id === "string" && /^[a-z0-9][a-z0-9-_]{1,62}$/.test(input.suite_id.trim())
        ? input.suite_id.trim()
        : `suite_${randomUUID().replace(/-/g, "").slice(0, 10)}`;
    const now = nowIso();
    this.runInTransaction(() => {
      if (this.getSuite(suiteId)) {
        throw new ConflictError(`Zestaw '${suiteId}' już istnieje.`, "SUITE_EXISTS");
      }
      this.db
        .prepare(
          `INSERT INTO test_suites (
            suite_id, name, description, version_number, scenario_ids_json, selector_json,
            created_by, created_at, updated_at
          ) VALUES (?, ?, ?, 1, ?, ?, ?, ?, ?)`,
        )
        .run(
          suiteId,
          name,
          typeof input.description === "string" ? input.description.trim() : "",
          JSON.stringify(scenarioIds),
          selectorJson,
          input.created_by?.trim() || "operator",
          now,
          now,
        );
    });
    return this.getSuite(suiteId)!;
  }

  updateSuite(suiteId: string, patch: Partial<TestSuiteInput>): TestSuiteRecord {
    const existing = this.getSuite(suiteId);
    if (!existing) throw new NotFoundError(`Nie znaleziono zestawu '${suiteId}'.`);
    const nextName =
      typeof patch.name === "string" && patch.name.trim()
        ? patch.name.trim()
        : typeof patch.title === "string" && patch.title.trim()
          ? patch.title.trim()
          : existing.name;
    const nextDesc =
      typeof patch.description === "string" ? patch.description.trim() : existing.description;
    const nextScenarioIds = Array.isArray(patch.scenario_ids)
      ? Array.from(new Set(patch.scenario_ids.map((s) => String(s).trim()).filter(Boolean)))
      : [...existing.scenario_ids];
    const nextSelector = patch.selector !== undefined ? patch.selector : (existing.selector ?? null);
    if (nextScenarioIds.length === 0 && !nextSelector) {
      throw new ValidationError("Zestaw musi zawierać co najmniej jeden scenariusz lub selektor.");
    }
    for (const sid of nextScenarioIds) {
      if (!this.getScenario(sid)) {
        throw new ValidationError(`Scenariusz '${sid}' nie istnieje w katalogu.`);
      }
    }
    const now = nowIso();
    this.db
      .prepare(
        `UPDATE test_suites
            SET name = ?, description = ?, version_number = version_number + 1,
                scenario_ids_json = ?, selector_json = ?, updated_at = ?
          WHERE suite_id = ?`,
      )
      .run(
        nextName,
        nextDesc,
        JSON.stringify(nextScenarioIds),
        nextSelector ? JSON.stringify(nextSelector) : null,
        now,
        suiteId,
      );
    return this.getSuite(suiteId)!;
  }

  private mapSuiteRun(row: Record<string, unknown>): SuiteRunRecord {
    return {
      suite_run_id: String(row.suite_run_id),
      suite_id: String(row.suite_id),
      suite_version: Number(row.suite_version),
      trigger_source: row.trigger_source as RunTriggerSource,
      environment_id: row.environment_id === null ? null : String(row.environment_id),
      target_checkout: row.target_checkout === null ? null : String(row.target_checkout),
      target_commit: row.target_commit === null ? null : String(row.target_commit),
      target_ref_kind: isTargetRefKind(row.target_ref_kind) ? row.target_ref_kind : null,
      target_ref:
        row.target_ref === null || row.target_ref === undefined ? null : String(row.target_ref),
      target_node_id:
        row.target_node_id === null || row.target_node_id === undefined
          ? null
          : String(row.target_node_id),
      target_dirty: Boolean(Number(row.target_dirty ?? 0)),
      status: row.status as SuiteRunRecord["status"],
      verdict: row.verdict === null ? null : (row.verdict as Verdict),
      frozen_items: JSON.parse(String(row.frozen_items_json ?? "[]")) as FrozenScenarioPin[],
      run_ids: JSON.parse(String(row.run_ids_json ?? "[]")) as string[],
      total_count: Number(row.total_count ?? 0),
      passed_count: Number(row.passed_count ?? 0),
      failed_count: Number(row.failed_count ?? 0),
      incomplete_count: Number(row.incomplete_count ?? 0),
      requested_by: String(row.requested_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listSuiteRuns(limit = 50): SuiteRunRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM suite_runs ORDER BY created_at DESC LIMIT ?")
      .all(Math.max(1, Math.min(200, limit))) as Record<string, unknown>[];
    return rows.map((r) => this.mapSuiteRun(r));
  }

  getSuiteRun(suiteRunId: string): SuiteRunRecord | null {
    const row = this.db
      .prepare("SELECT * FROM suite_runs WHERE suite_run_id = ?")
      .get(suiteRunId) as Record<string, unknown> | undefined;
    return row ? this.mapSuiteRun(row) : null;
  }

  private recomputeSuiteRun(suiteRunId: string): SuiteRunRecord | null {
    const srun = this.getSuiteRun(suiteRunId);
    if (!srun) return null;
    const missingCount = srun.frozen_items.filter((it) => it.missing).length;
    const totalCount = srun.frozen_items.length;
    const childRuns = srun.run_ids
      .map((rid) => this.getRun(rid))
      .filter((r): r is LabRunRecord => r !== null);

    let passedCount = 0;
    let failedCount = missingCount;
    let incompleteCount = 0;
    let anyActive = false;

    for (const run of childRuns) {
      if (run.status === "queued" || run.status === "running" || run.status === "reconciling") {
        anyActive = true;
      } else if (run.verdict === "passed") {
        passedCount += 1;
      } else if (run.verdict === "incomplete") {
        incompleteCount += 1;
      } else {
        failedCount += 1;
      }
    }

    const expectedRuns = totalCount - missingCount;
    if (childRuns.length < expectedRuns) {
      failedCount += expectedRuns - childRuns.length;
    }

    let finalStatus: SuiteRunRecord["status"] = anyActive ? "running" : "completed";
    let finalVerdict: Verdict | null = null;
    if (!anyActive) {
      if (totalCount === 0 || missingCount > 0 || failedCount > 0) {
        finalVerdict = "failed";
      } else if (incompleteCount > 0) {
        finalVerdict = "incomplete";
      } else if (passedCount === totalCount) {
        finalVerdict = "passed";
      } else {
        finalVerdict = "failed";
      }
      finalStatus = "completed";
    }

    const now = nowIso();
    this.db
      .prepare(
        `UPDATE suite_runs
            SET status = ?, verdict = ?, total_count = ?, passed_count = ?,
                failed_count = ?, incomplete_count = ?, updated_at = ?
          WHERE suite_run_id = ?`,
      )
      .run(
        finalStatus,
        finalVerdict,
        totalCount,
        passedCount,
        failedCount,
        incompleteCount,
        now,
        suiteRunId,
      );
    return this.getSuiteRun(suiteRunId);
  }

  private advanceSuiteRunsForRun(labRunId: string): void {
    const activeRows = this.db
      .prepare("SELECT suite_run_id, run_ids_json FROM suite_runs WHERE status IN ('queued', 'running')")
      .all() as Array<{ suite_run_id: string; run_ids_json: string }>;
    for (const row of activeRows) {
      const runIds = JSON.parse(row.run_ids_json) as string[];
      if (runIds.includes(labRunId)) {
        this.recomputeSuiteRun(row.suite_run_id);
      }
    }
  }

  private freezeScenarioIds(scenarioIds: readonly string[]): FrozenScenarioPin[] {
    const unique = Array.from(new Set(scenarioIds));
    return unique.map((sid) => {
      const scenario = this.getScenario(sid);
      if (!scenario) {
        return { scenario_id: sid, version_id: null, package_sha256: null, missing: true };
      }
      const pinnedVersionId = scenario.active_version_id ?? scenario.latest_version_id;
      const version = this.getVersion(pinnedVersionId);
      if (!version) {
        return { scenario_id: sid, version_id: null, package_sha256: null, missing: true };
      }
      return {
        scenario_id: sid,
        version_id: version.version_id,
        package_sha256: version.package_sha256,
        missing: false,
      };
    });
  }

  runSuite(
    suiteId: string,
    options: {
      environment_id?: string | null;
      target_checkout?: string | null;
      target_commit?: string | null;
      target_ref_kind?: TargetRefKind | null;
      target_ref?: string | null;
      target_node_id?: string | null;
      requested_lane?: ExecutionLane | null;
      target_dirty?: boolean;
      force_rerun?: boolean;
      machine_id?: string | null;
      provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
      trigger_source?: RunTriggerSource;
      requested_by?: string;
      idempotency_key?: string | null;
    } = {},
  ): { suite: TestSuiteRecord; suite_run: SuiteRunRecord; runs: LabRunRecord[] } {
    const suite = this.getSuite(suiteId);
    if (!suite) throw new NotFoundError(`Nie znaleziono zestawu '${suiteId}'.`);

    const suiteIdemKey = options.idempotency_key ? `suite:${options.idempotency_key}` : null;
    if (suiteIdemKey) {
      const existingRow = this.db
        .prepare("SELECT suite_run_id FROM suite_runs WHERE idempotency_key = ?")
        .get(suiteIdemKey) as { suite_run_id: string } | undefined;
      if (existingRow) {
        const existingSuiteRun = this.getSuiteRun(existingRow.suite_run_id)!;
        const existingRuns = existingSuiteRun.run_ids
          .map((rid) => this.getRun(rid))
          .filter((r): r is LabRunRecord => r !== null);
        return { suite, suite_run: existingSuiteRun, runs: existingRuns };
      }
    }

    // Resolve dynamic selector (if present) merged with explicit scenario_ids before freezing campaign.
    const resolvedIds = new Set<string>(suite.scenario_ids);
    if (suite.selector) {
      const allScenarios = this.listScenarios();
      for (const sc of allScenarios) {
        if (suite.selector.test_levels?.length && !suite.selector.test_levels.includes(sc.test_level)) {
          continue;
        }
        if (
          suite.selector.product_areas?.length &&
          !suite.selector.product_areas.includes(sc.product_area)
        ) {
          continue;
        }
        if (
          suite.selector.purposes?.length &&
          !suite.selector.purposes.some((p) => sc.purposes.includes(p))
        ) {
          continue;
        }
        if (
          suite.selector.lanes?.length &&
          (!sc.requested_lane || !suite.selector.lanes.includes(sc.requested_lane))
        ) {
          continue;
        }
        resolvedIds.add(sc.scenario_id);
      }
    }
    const frozenItems = this.freezeScenarioIds(Array.from(resolvedIds));
    const targetCommit =
      typeof options.target_commit === "string" && options.target_commit.trim().length > 0
        ? options.target_commit.trim().toLowerCase()
        : null;
    const targetRefKind: TargetRefKind | null = isTargetRefKind(options.target_ref_kind)
      ? options.target_ref_kind
      : null;
    const targetRef =
      typeof options.target_ref === "string" && options.target_ref.trim().length > 0
        ? options.target_ref.trim()
        : null;
    const targetNodeId =
      typeof options.target_node_id === "string" && options.target_node_id.trim().length > 0
        ? options.target_node_id.trim()
        : null;
    const targetDirty = Boolean(options.target_dirty);
    const forceRerun = Boolean(options.force_rerun);
    const runs: LabRunRecord[] = [];
    for (const pin of frozenItems) {
      if (pin.missing || !pin.version_id) continue;
      const scenario = this.getScenario(pin.scenario_id);
      if (!scenario) continue;
      const envForScenario =
        options.environment_id &&
        this.getEnvironment(options.environment_id)?.supported_modes.includes(scenario.mode)
          ? options.environment_id
          : null;
      const { run } = this.enqueueRun({
        scenario_id: pin.scenario_id,
        version_id: pin.version_id,
        environment_id: envForScenario,
        target_checkout: options.target_checkout ?? null,
        target_commit: targetCommit,
        requested_target_kind: targetRefKind,
        requested_ref: targetRef,
        requested_node_id: targetNodeId,
        requested_lane: options.requested_lane ?? null,
        target_dirty: targetDirty,
        force_rerun: forceRerun,
        machine_id: options.machine_id ?? targetNodeId,
        provision_mode: options.provision_mode ?? null,
        trigger_source: options.trigger_source ?? "portal",
        requested_by: options.requested_by ?? "operator",
        idempotency_key: options.idempotency_key ? `${options.idempotency_key}:${pin.scenario_id}` : null,
      });
      runs.push(run);
    }

    const now = nowIso();
    const suiteRunId = `srun_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    this.db
      .prepare(
        `INSERT INTO suite_runs (
          suite_run_id, suite_id, suite_version, trigger_source,
          environment_id, target_checkout, target_commit, target_ref_kind, target_ref, target_node_id,
          target_dirty, force_rerun,
          status, verdict, frozen_items_json, run_ids_json,
          total_count, passed_count, failed_count, incomplete_count,
          requested_by, idempotency_key, request_payload_hash, created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'running', NULL, ?, ?, ?, 0, 0, 0, ?, ?, NULL, ?, ?)`,
      )
      .run(
        suiteRunId,
        suite.suite_id,
        suite.version_number,
        options.trigger_source ?? "portal",
        options.environment_id ?? null,
        options.target_checkout ?? null,
        targetCommit,
        targetRefKind,
        targetRef,
        targetNodeId,
        targetDirty ? 1 : 0,
        forceRerun ? 1 : 0,
        JSON.stringify(frozenItems),
        JSON.stringify(runs.map((r) => r.lab_run_id)),
        frozenItems.length,
        options.requested_by ?? "operator",
        options.idempotency_key ? `suite:${options.idempotency_key}` : null,
        now,
        now,
      );
    const suiteRun = this.recomputeSuiteRun(suiteRunId)!;
    this.emitStream("suite_run.updated", { suite_run: suiteRun });
    return { suite, suite_run: suiteRun, runs };
  }

  private validatePipelineDag(stages: readonly PipelineStageDefinition[]): PipelineStageDefinition[] {
    if (!Array.isArray(stages) || stages.length === 0) {
      throw new ValidationError("Pipeline musi zawierać co najmniej jeden etap.");
    }
    const normalized: PipelineStageDefinition[] = [];
    const ids = new Set<string>();
    for (const raw of stages) {
      const stageId = typeof raw.stage_id === "string" ? raw.stage_id.trim() : "";
      const name = typeof raw.name === "string" ? raw.name.trim() : "";
      if (!stageId || !name) {
        throw new ValidationError("Każdy etap pipeline'u wymaga stage_id oraz name.");
      }
      if (ids.has(stageId)) {
        throw new ValidationError(`Zduplikowany identyfikator etapu '${stageId}'.`);
      }
      ids.add(stageId);
      const deps: string[] = Array.isArray(raw.depends_on)
        ? Array.from(new Set(raw.depends_on.map((d: unknown) => String(d).trim()).filter(Boolean)))
        : [];
      const scenarioIds: string[] = Array.isArray(raw.scenario_ids)
        ? Array.from(new Set(raw.scenario_ids.map((s: unknown) => String(s).trim()).filter(Boolean)))
        : [];
      const suiteId = typeof raw.suite_id === "string" && raw.suite_id.trim() ? raw.suite_id.trim() : null;
      if (!suiteId && scenarioIds.length === 0) {
        throw new ValidationError(`Etap '${stageId}' musi wskazywać suite_id albo scenario_ids.`);
      }
      if (suiteId && !this.getSuite(suiteId)) {
        throw new ValidationError(`Etap '${stageId}' wskazuje nieistniejący zestaw '${suiteId}'.`);
      }
      for (const sid of scenarioIds) {
        if (!this.getScenario(sid)) {
          throw new ValidationError(`Etap '${stageId}' wskazuje nieistniejący scenariusz '${sid}'.`);
        }
      }
      normalized.push({
        stage_id: stageId,
        name,
        suite_id: suiteId,
        scenario_ids: scenarioIds,
        depends_on: deps,
        required: raw.required !== false,
      });
    }

    // Reject unknown dependencies and cycles (Kahn / DFS three-color check) per v3.2 §6.
    const byId = new Map(normalized.map((s) => [s.stage_id, s]));
    for (const st of normalized) {
      for (const dep of st.depends_on) {
        if (!byId.has(dep)) {
          throw new ValidationError(`Etap '${st.stage_id}' zależy od nieistniejącego etapu '${dep}'.`);
        }
        if (dep === st.stage_id) {
          throw new ValidationError(`Wykryto cykl zależności w etapie '${st.stage_id}'.`, [
            { field: "stages", code: "PIPELINE_CYCLE", message: `Cykl w etapie '${st.stage_id}'.` },
          ]);
        }
      }
    }
    const color = new Map<string, 0 | 1 | 2>();
    const visit = (id: string): void => {
      color.set(id, 1);
      const node = byId.get(id)!;
      for (const dep of node.depends_on) {
        const c = color.get(dep) ?? 0;
        if (c === 1) {
          throw new ValidationError(`Wykryto cykl zależności w definicji pipeline'u (${id} -> ${dep}).`, [
            { field: "stages", code: "PIPELINE_CYCLE", message: "Definicja pipeline'u zawiera cykl." },
          ]);
        }
        if (c === 0) visit(dep);
      }
      color.set(id, 2);
    };
    for (const st of normalized) {
      if ((color.get(st.stage_id) ?? 0) === 0) visit(st.stage_id);
    }
    return normalized;
  }

  private mapPipeline(row: Record<string, unknown>): TestPipelineRecord {
    return {
      pipeline_id: String(row.pipeline_id),
      name: String(row.name),
      description: String(row.description ?? ""),
      version_number: Number(row.version_number),
      stages: JSON.parse(String(row.stages_json)) as PipelineStageDefinition[],
      created_by: String(row.created_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listPipelines(): TestPipelineRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM test_pipelines ORDER BY updated_at DESC")
      .all() as Record<string, unknown>[];
    return rows.map((r) => this.mapPipeline(r));
  }

  getPipeline(pipelineId: string): TestPipelineRecord | null {
    const row = this.db
      .prepare("SELECT * FROM test_pipelines WHERE pipeline_id = ?")
      .get(pipelineId) as Record<string, unknown> | undefined;
    return row ? this.mapPipeline(row) : null;
  }

  createPipeline(input: TestPipelineInput): TestPipelineRecord {
    const name = typeof input.name === "string" ? input.name.trim() : "";
    if (!name) throw new ValidationError("Nazwa pipeline'u jest wymagana.");
    const stages = this.validatePipelineDag(input.stages);
    const pipelineId =
      typeof input.pipeline_id === "string" && /^[a-z0-9][a-z0-9-_]{1,62}$/.test(input.pipeline_id.trim())
        ? input.pipeline_id.trim()
        : `pipe_${randomUUID().replace(/-/g, "").slice(0, 10)}`;
    const now = nowIso();
    this.runInTransaction(() => {
      if (this.getPipeline(pipelineId)) {
        throw new ConflictError(`Pipeline '${pipelineId}' już istnieje.`, "PIPELINE_EXISTS");
      }
      this.db
        .prepare(
          `INSERT INTO test_pipelines (
            pipeline_id, name, description, version_number, stages_json,
            created_by, created_at, updated_at
          ) VALUES (?, ?, ?, 1, ?, ?, ?, ?)`,
        )
        .run(
          pipelineId,
          name,
          typeof input.description === "string" ? input.description.trim() : "",
          JSON.stringify(stages),
          input.created_by?.trim() || "operator",
          now,
          now,
        );
    });
    return this.getPipeline(pipelineId)!;
  }

  updatePipeline(pipelineId: string, patch: Partial<TestPipelineInput>): TestPipelineRecord {
    const existing = this.getPipeline(pipelineId);
    if (!existing) throw new NotFoundError(`Nie znaleziono pipeline'u '${pipelineId}'.`);
    const nextName =
      typeof patch.name === "string" && patch.name.trim() ? patch.name.trim() : existing.name;
    const nextDesc =
      typeof patch.description === "string" ? patch.description.trim() : existing.description;
    const nextStages = patch.stages ? this.validatePipelineDag(patch.stages) : existing.stages;
    const now = nowIso();
    this.db
      .prepare(
        `UPDATE test_pipelines
            SET name = ?, description = ?, version_number = version_number + 1,
                stages_json = ?, updated_at = ?
          WHERE pipeline_id = ?`,
      )
      .run(nextName, nextDesc, JSON.stringify(nextStages), now, pipelineId);
    return this.getPipeline(pipelineId)!;
  }

  private mapPipelineRun(row: Record<string, unknown>): PipelineRunRecord {
    return {
      pipeline_run_id: String(row.pipeline_run_id),
      pipeline_id: String(row.pipeline_id),
      pipeline_version: Number(row.pipeline_version),
      trigger_source: row.trigger_source as RunTriggerSource,
      environment_id: row.environment_id === null ? null : String(row.environment_id),
      target_checkout: row.target_checkout === null ? null : String(row.target_checkout),
      target_commit:
        row.target_commit === null || row.target_commit === undefined
          ? null
          : String(row.target_commit),
      target_ref_kind: isTargetRefKind(row.target_ref_kind) ? row.target_ref_kind : null,
      target_ref:
        row.target_ref === null || row.target_ref === undefined ? null : String(row.target_ref),
      target_node_id:
        row.target_node_id === null || row.target_node_id === undefined
          ? null
          : String(row.target_node_id),
      target_dirty: Boolean(Number(row.target_dirty ?? 0)),
      status: row.status as PipelineRunRecord["status"],
      verdict: row.verdict === null ? null : (row.verdict as Verdict),
      stages: JSON.parse(String(row.stage_states_json)) as PipelineStageExecutionState[],
      run_ids: JSON.parse(String(row.run_ids_json)) as string[],
      requested_by: String(row.requested_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listPipelineRuns(limit = 50): PipelineRunRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM pipeline_runs ORDER BY created_at DESC LIMIT ?")
      .all(Math.max(1, Math.min(200, limit))) as Record<string, unknown>[];
    return rows.map((r) => this.mapPipelineRun(r));
  }

  getPipelineRun(pipelineRunId: string): PipelineRunRecord | null {
    const row = this.db
      .prepare("SELECT * FROM pipeline_runs WHERE pipeline_run_id = ?")
      .get(pipelineRunId) as Record<string, unknown> | undefined;
    return row ? this.mapPipelineRun(row) : null;
  }

  startPipelineRun(
    pipelineId: string,
    options: {
      environment_id?: string | null;
      target_checkout?: string | null;
      target_commit?: string | null;
      target_ref_kind?: TargetRefKind | null;
      target_ref?: string | null;
      target_node_id?: string | null;
      target_dirty?: boolean;
      force_rerun?: boolean;
      provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
      trigger_source?: RunTriggerSource;
      requested_by?: string;
      idempotency_key?: string | null;
    } = {},
  ): { pipeline_run: PipelineRunRecord; reused: boolean } {
    const pipeline = this.getPipeline(pipelineId);
    if (!pipeline) throw new NotFoundError(`Nie znaleziono pipeline'u '${pipelineId}'.`);
    const targetCommit =
      typeof options.target_commit === "string" && options.target_commit.trim().length > 0
        ? options.target_commit.trim().toLowerCase()
        : null;
    const targetRefKind: TargetRefKind | null = isTargetRefKind(options.target_ref_kind)
      ? options.target_ref_kind
      : null;
    const targetRef =
      typeof options.target_ref === "string" && options.target_ref.trim().length > 0
        ? options.target_ref.trim()
        : null;
    const targetNodeId =
      typeof options.target_node_id === "string" && options.target_node_id.trim().length > 0
        ? options.target_node_id.trim()
        : null;
    const targetDirty = Boolean(options.target_dirty);
    const forceRerun = Boolean(options.force_rerun);
    const key = options.idempotency_key?.trim() || null;
    const payloadHash = sha256Json({
      pipeline_id: pipelineId,
      environment_id: options.environment_id ?? null,
      target_checkout: options.target_checkout ?? null,
      target_commit: targetCommit,
      target_ref_kind: targetRefKind,
      target_ref: targetRef,
      target_node_id: targetNodeId,
      target_dirty: targetDirty,
      force_rerun: forceRerun,
      trigger_source: options.trigger_source ?? "portal",
      requested_by: options.requested_by ?? "operator",
    });

    if (key) {
      const existing = this.db
        .prepare("SELECT pipeline_run_id, request_payload_hash FROM pipeline_runs WHERE idempotency_key = ?")
        .get(key) as { pipeline_run_id: string; request_payload_hash: string | null } | undefined;
      if (existing) {
        if (existing.request_payload_hash !== payloadHash) {
          throw new ConflictError(
            "Powtórzony klucz idempotencji z inną treścią żądania pipeline'u.",
            "IDEMPOTENCY_CONFLICT",
          );
        }
        return { pipeline_run: this.getPipelineRun(existing.pipeline_run_id)!, reused: true };
      }
    }

    const now = nowIso();
    const pipelineRunId = `prun_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const frozenStages = pipeline.stages.map((st) => {
      const ids: string[] = [];
      if (st.suite_id) {
        const suite = this.getSuite(st.suite_id);
        if (suite) ids.push(...suite.scenario_ids);
      }
      if (st.scenario_ids) {
        ids.push(...st.scenario_ids);
      }
      return {
        stage_id: st.stage_id,
        name: st.name,
        depends_on: [...st.depends_on],
        required: st.required !== false,
        frozen_scenarios: this.freezeScenarioIds(ids),
      };
    });
    const initialStages: PipelineStageExecutionState[] = pipeline.stages.map((st) => ({
      stage_id: st.stage_id,
      name: st.name,
      status: "pending",
      blocked_reason: null,
      run_ids: [],
    }));

    this.db
      .prepare(
        `INSERT INTO pipeline_runs (
          pipeline_run_id, pipeline_id, pipeline_version, trigger_source,
          environment_id, target_checkout, target_commit, target_ref_kind, target_ref, target_node_id,
          target_dirty, force_rerun,
          frozen_stages_json, status, verdict,
          stage_states_json, run_ids_json, requested_by,
          idempotency_key, request_payload_hash, created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'running', NULL, ?, '[]', ?, ?, ?, ?, ?)`,
      )
      .run(
        pipelineRunId,
        pipeline.pipeline_id,
        pipeline.version_number,
        options.trigger_source ?? "portal",
        options.environment_id ?? null,
        options.target_checkout ?? null,
        targetCommit,
        targetRefKind,
        targetRef,
        targetNodeId,
        targetDirty ? 1 : 0,
        forceRerun ? 1 : 0,
        JSON.stringify(frozenStages),
        JSON.stringify(initialStages),
        options.requested_by ?? "operator",
        key,
        payloadHash,
        now,
        now,
      );

    this.advanceSinglePipelineRun(pipelineRunId, options.provision_mode ?? null);
    const finalRecord = this.getPipelineRun(pipelineRunId)!;
    this.emitStream("pipeline_run.updated", { pipeline_run: finalRecord });
    return { pipeline_run: finalRecord, reused: false };
  }

  private advancePipelineRunsForRun(labRunId: string): void {
    const activeRows = this.db
      .prepare("SELECT pipeline_run_id, run_ids_json FROM pipeline_runs WHERE status IN ('queued', 'running')")
      .all() as Array<{ pipeline_run_id: string; run_ids_json: string }>;
    for (const row of activeRows) {
      const runIds = JSON.parse(row.run_ids_json) as string[];
      if (runIds.includes(labRunId)) {
        this.advanceSinglePipelineRun(row.pipeline_run_id, null);
      }
    }
  }

  private advanceSinglePipelineRun(
    pipelineRunId: string,
    provisionMode: "reuse_or_build" | "rebuild" | "none" | null,
  ): void {
    const rawRow = this.db
      .prepare("SELECT * FROM pipeline_runs WHERE pipeline_run_id = ?")
      .get(pipelineRunId) as Record<string, unknown> | undefined;
    if (!rawRow) return;
    const prun = this.mapPipelineRun(rawRow);
    if (prun.status === "completed" || prun.status === "cancelled") return;
    const pipeline = this.getPipeline(prun.pipeline_id);

    interface FrozenPipelineStage {
      readonly stage_id: string;
      readonly name: string;
      readonly depends_on: readonly string[];
      readonly required: boolean;
      readonly frozen_scenarios: readonly FrozenScenarioPin[];
    }

    let frozenStages: FrozenPipelineStage[];
    if (rawRow.frozen_stages_json) {
      frozenStages = JSON.parse(String(rawRow.frozen_stages_json)) as FrozenPipelineStage[];
    } else if (pipeline) {
      frozenStages = pipeline.stages.map((st) => {
        const ids: string[] = [];
        if (st.suite_id) {
          const suite = this.getSuite(st.suite_id);
          if (suite) ids.push(...suite.scenario_ids);
        }
        if (st.scenario_ids) ids.push(...st.scenario_ids);
        return {
          stage_id: st.stage_id,
          name: st.name,
          depends_on: st.depends_on,
          required: st.required !== false,
          frozen_scenarios: this.freezeScenarioIds(ids),
        };
      });
    } else {
      return;
    }

    const inheritedCommit =
      rawRow.target_commit === null || rawRow.target_commit === undefined
        ? null
        : String(rawRow.target_commit);
    const inheritedDirty = Boolean(Number(rawRow.target_dirty ?? 0));
    const inheritedForceRerun = Boolean(Number(rawRow.force_rerun ?? 0));

    const defsById = new Map(frozenStages.map((s) => [s.stage_id, s]));
    const states: PipelineStageExecutionState[] = prun.stages.map((s) => ({ ...s, run_ids: [...s.run_ids] }));
    const allRunIds = new Set<string>(prun.run_ids);

    // 1. Refresh running stages from their underlying LabRuns
    for (let i = 0; i < states.length; i += 1) {
      const st = states[i]!;
      if (st.status !== "running") continue;
      const def = defsById.get(st.stage_id);
      const runs = st.run_ids.map((id) => this.getRun(id)).filter((r): r is LabRunRecord => r !== null);
      if (runs.length < st.run_ids.length) {
        states[i] = {
          ...st,
          status: "failed",
          blocked_reason: "Brak części wyników wykonań potomnych w wymaganym etapie.",
        };
        continue;
      }
      if (runs.length === 0) {
        states[i] = {
          ...st,
          status: def?.required !== false ? "failed" : "skipped",
          blocked_reason: def?.required !== false ? "EMPTY_REQUIRED_STAGE" : null,
        };
        continue;
      }
      const allTerminal = runs.every((r) => r.status === "completed" || r.status === "cancelled");
      if (!allTerminal) continue;
      const expectedCount = def?.frozen_scenarios.length ?? st.run_ids.length;
      const allPassed = runs.length === expectedCount && runs.every((r) => r.verdict === "passed");
      states[i] = {
        ...st,
        status: allPassed ? "passed" : "failed",
        blocked_reason: allPassed ? null : st.blocked_reason,
      };
    }

    // 2. Evaluate pending stages: block if required dependency failed/blocked, dispatch if all deps satisfied
    let progress = true;
    while (progress) {
      progress = false;
      const byId = new Map(states.map((s) => [s.stage_id, s]));
      for (let i = 0; i < states.length; i += 1) {
        const st = states[i]!;
        if (st.status !== "pending") continue;
        const def = defsById.get(st.stage_id);
        if (!def) continue;

        const failedDep = def.depends_on.find((depId) => {
          const depState = byId.get(depId);
          const depDef = defsById.get(depId);
          return (
            depState &&
            (depState.status === "failed" ||
              depState.status === "blocked" ||
              (depState.status === "skipped" && depDef?.required !== false)) &&
            depDef?.required !== false
          );
        });
        if (failedDep) {
          states[i] = {
            ...st,
            status: "blocked",
            blocked_reason: `Zatrzymany przez niezaliczony wymagany etap '${failedDep}'.`,
          };
          progress = true;
          continue;
        }

        const depsReady = def.depends_on.every((depId) => {
          const depState = byId.get(depId);
          const depDef = defsById.get(depId);
          return (
            depState &&
            (depState.status === "passed" ||
              ((depState.status === "failed" || depState.status === "skipped") &&
                depDef?.required === false))
          );
        });
        if (!depsReady) continue;

        const missingIds: string[] = [];
        const dispatchedIds: string[] = [];
        for (const pin of def.frozen_scenarios) {
          if (pin.missing || !pin.version_id) {
            missingIds.push(pin.scenario_id);
            continue;
          }
          const scenario = this.getScenario(pin.scenario_id);
          if (!scenario) {
            missingIds.push(pin.scenario_id);
            continue;
          }
          const envForScenario =
            prun.environment_id &&
            this.getEnvironment(prun.environment_id)?.supported_modes.includes(scenario.mode)
              ? prun.environment_id
              : null;
          const { run } = this.enqueueRun({
            scenario_id: pin.scenario_id,
            version_id: pin.version_id,
            environment_id: envForScenario,
            target_checkout: prun.target_checkout,
            target_commit: inheritedCommit,
            requested_target_kind: prun.target_ref_kind ?? null,
            requested_ref: prun.target_ref ?? null,
            requested_node_id: prun.target_node_id ?? null,
            target_dirty: inheritedDirty,
            force_rerun: inheritedForceRerun,
            provision_mode: provisionMode,
            trigger_source: prun.trigger_source,
            requested_by: prun.requested_by,
          });
          dispatchedIds.push(run.lab_run_id);
          allRunIds.add(run.lab_run_id);
        }

        if (def.required !== false && (missingIds.length > 0 || dispatchedIds.length === 0)) {
          states[i] = {
            ...st,
            status: "failed",
            blocked_reason:
              missingIds.length > 0
                ? `MISSING_REQUIRED_SCENARIO:${missingIds.join(",")}`
                : "EMPTY_REQUIRED_STAGE",
            run_ids: dispatchedIds,
          };
        } else if (dispatchedIds.length === 0) {
          states[i] = {
            ...st,
            status: "skipped",
            run_ids: [],
          };
        } else {
          // Immediately evaluate in case all dispatched runs were already terminal cache hits!
          const dispatchedRuns = dispatchedIds
            .map((id) => this.getRun(id))
            .filter((r): r is LabRunRecord => r !== null);
          const allTerminal =
            dispatchedRuns.length === dispatchedIds.length &&
            dispatchedRuns.every((r) => r.status === "completed" || r.status === "cancelled");
          if (allTerminal) {
            const allPassed = dispatchedRuns.every((r) => r.verdict === "passed");
            states[i] = {
              ...st,
              status: allPassed ? "passed" : "failed",
              run_ids: dispatchedIds,
            };
          } else {
            states[i] = {
              ...st,
              status: "running",
              run_ids: dispatchedIds,
            };
          }
        }
        progress = true;
      }
    }

    const anyActive = states.some((s) => s.status === "pending" || s.status === "running");
    let finalStatus: PipelineRunRecord["status"] = anyActive ? "running" : "completed";
    let finalVerdict: Verdict | null = null;
    if (!anyActive) {
      const requiredStages = states.filter((s) => defsById.get(s.stage_id)?.required !== false);
      const anyRequiredNotPassed = requiredStages.some((s) => s.status !== "passed");
      const totalExecutedRequiredRuns = requiredStages.reduce((acc, s) => acc + s.run_ids.length, 0);
      finalVerdict =
        anyRequiredNotPassed || (requiredStages.length > 0 && totalExecutedRequiredRuns === 0)
          ? "failed"
          : "passed";
      finalStatus = "completed";
    }

    const now = nowIso();
    this.db
      .prepare(
        `UPDATE pipeline_runs
            SET status = ?, verdict = ?, stage_states_json = ?, run_ids_json = ?, updated_at = ?
          WHERE pipeline_run_id = ?`,
      )
      .run(
        finalStatus,
        finalVerdict,
        JSON.stringify(states),
        JSON.stringify(Array.from(allRunIds)),
        now,
        pipelineRunId,
      );

    const updated = this.getPipelineRun(pipelineRunId);
    if (updated) {
      this.emitStream("pipeline_run.updated", { pipeline_run: updated });
    }
  }

  private mapSchedule(row: Record<string, unknown>): ScheduleRecord {
    return {
      schedule_id: String(row.schedule_id),
      name: String(row.name),
      target_kind: row.target_kind as ScheduleRecord["target_kind"],
      target_id: String(row.target_id),
      environment_id: row.environment_id === null ? null : String(row.environment_id),
      target_checkout: row.target_checkout === null ? null : String(row.target_checkout),
      target_ref_kind: isTargetRefKind(row.target_ref_kind) ? row.target_ref_kind : null,
      target_ref:
        row.target_ref === null || row.target_ref === undefined ? null : String(row.target_ref),
      target_node_id:
        row.target_node_id === null || row.target_node_id === undefined
          ? null
          : String(row.target_node_id),
      version_policy: row.version_policy as ScheduleRecord["version_policy"],
      interval_minutes: Number(row.interval_minutes),
      timezone: String(row.timezone),
      enabled: Number(row.enabled) === 1,
      last_triggered_at: row.last_triggered_at === null ? null : String(row.last_triggered_at),
      next_run_at: String(row.next_run_at),
      created_by: String(row.created_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  private deriveIntervalMinutesFromCron(cronExpr: string): number {
    const parts = cronExpr.trim().split(/\s+/);
    if (parts.length !== 5) {
      throw new ValidationError(
        "Pole cron_expr musi być poprawnym 5-polowym wyrażeniem cron (np. '0 2 * * *').",
      );
    }
    const [minField, hourField, domField, , dowField] = parts as [
      string,
      string,
      string,
      string,
      string,
    ];
    if (minField === "*" && hourField === "*") {
      return 1;
    }
    const stepMin = minField.match(/^\*\/(\d+)$/);
    if (stepMin && hourField === "*") {
      return Math.max(1, Math.min(43200, Number(stepMin[1])));
    }
    const stepHour = hourField.match(/^\*\/(\d+)$/);
    if (stepHour) {
      return Math.max(1, Math.min(43200, Number(stepHour[1]) * 60));
    }
    if (hourField === "*") {
      return 60;
    }
    if (dowField !== "*" && domField === "*") {
      return 10080;
    }
    return 1440;
  }

  listSchedules(): ScheduleRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM schedules ORDER BY created_at DESC")
      .all() as Record<string, unknown>[];
    return rows.map((r) => this.mapSchedule(r));
  }

  getSchedule(scheduleId: string): ScheduleRecord | null {
    const row = this.db
      .prepare("SELECT * FROM schedules WHERE schedule_id = ?")
      .get(scheduleId) as Record<string, unknown> | undefined;
    return row ? this.mapSchedule(row) : null;
  }

  listScheduleOccurrences(scheduleId: string, limit = 30): ScheduleOccurrenceRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM schedule_occurrences WHERE schedule_id = ? ORDER BY created_at DESC LIMIT ?")
      .all(scheduleId, Math.max(1, Math.min(200, limit))) as Record<string, unknown>[];
    return rows.map((r) => ({
      occurrence_id: String(r.occurrence_id),
      schedule_id: String(r.schedule_id),
      logical_key: String(r.logical_key),
      scheduled_for: String(r.scheduled_for),
      status: r.status as ScheduleOccurrenceRecord["status"],
      lab_run_id: r.lab_run_id === null ? null : String(r.lab_run_id),
      pipeline_run_id: r.pipeline_run_id === null ? null : String(r.pipeline_run_id),
      detail: r.detail === null ? null : String(r.detail),
      created_at: String(r.created_at),
    }));
  }

  createSchedule(input: ScheduleInput): ScheduleRecord {
    const rawName =
      typeof input.name === "string" && input.name.trim()
        ? input.name
        : typeof input.title === "string"
          ? input.title
          : "";
    const name = rawName.trim();
    if (!name) throw new ValidationError("Nazwa harmonogramu jest wymagana.");
    if (input.target_kind !== "scenario" && input.target_kind !== "suite" && input.target_kind !== "pipeline") {
      throw new ValidationError("target_kind musi być 'scenario', 'suite' albo 'pipeline'.");
    }
    const targetId = typeof input.target_id === "string" ? input.target_id.trim() : "";
    if (!targetId) throw new ValidationError("target_id jest wymagany.");
    if (input.target_kind === "scenario" && !this.getScenario(targetId)) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${targetId}'.`);
    }
    if (input.target_kind === "suite" && !this.getSuite(targetId)) {
      throw new NotFoundError(`Nie znaleziono zestawu '${targetId}'.`);
    }
    if (input.target_kind === "pipeline" && !this.getPipeline(targetId)) {
      throw new NotFoundError(`Nie znaleziono pipeline'u '${targetId}'.`);
    }
    const resolvedInterval =
      input.interval_minutes !== undefined
        ? input.interval_minutes
        : typeof input.cron_expr === "string" && input.cron_expr.trim()
          ? this.deriveIntervalMinutesFromCron(input.cron_expr)
          : NaN;
    if (!Number.isInteger(resolvedInterval) || resolvedInterval < 1 || resolvedInterval > 43200) {
      throw new ValidationError("interval_minutes musi być liczbą całkowitą z zakresu 1..43200.");
    }
    const targetCheckout =
      typeof input.target_checkout === "string" && input.target_checkout.trim()
        ? input.target_checkout.trim()
        : null;
    const targetRefKind: TargetRefKind | null = isTargetRefKind(input.target_ref_kind)
      ? input.target_ref_kind
      : targetCheckout
        ? null
        : "latest_remote_master";
    const targetRef =
      typeof input.target_ref === "string" && input.target_ref.trim()
        ? input.target_ref.trim()
        : targetRefKind === "latest_remote_master"
          ? "master"
          : null;
    const targetNodeId =
      typeof input.target_node_id === "string" && input.target_node_id.trim()
        ? input.target_node_id.trim()
        : null;
    const now = nowIso();
    const nextRunAt = new Date(Date.now() + resolvedInterval * 60_000).toISOString();
    const scheduleId = `sch_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    this.db
      .prepare(
        `INSERT INTO schedules (
          schedule_id, name, target_kind, target_id, environment_id, target_checkout,
          target_ref_kind, target_ref, target_node_id,
          version_policy, interval_minutes, timezone, enabled,
          last_triggered_at, next_run_at, created_by, created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?, ?)`,
      )
      .run(
        scheduleId,
        name,
        input.target_kind,
        targetId,
        input.environment_id ?? null,
        targetCheckout,
        targetRefKind,
        targetRef,
        targetNodeId,
        input.version_policy === "latest" ? "latest" : "active",
        resolvedInterval,
        input.timezone?.trim() || "Europe/Warsaw",
        input.enabled === false ? 0 : 1,
        nextRunAt,
        input.created_by?.trim() || "operator",
        now,
        now,
      );
    return this.getSchedule(scheduleId)!;
  }

  updateSchedule(
    scheduleId: string,
    patch: Partial<Pick<ScheduleInput, "name" | "enabled" | "interval_minutes" | "timezone" | "environment_id" | "target_checkout" | "version_policy">>,
  ): ScheduleRecord {
    const existing = this.getSchedule(scheduleId);
    if (!existing) throw new NotFoundError(`Nie znaleziono harmonogramu '${scheduleId}'.`);
    const nextInterval = patch.interval_minutes ?? existing.interval_minutes;
    if (!Number.isInteger(nextInterval) || nextInterval < 1 || nextInterval > 43200) {
      throw new ValidationError("interval_minutes musi być liczbą całkowitą z zakresu 1..43200.");
    }
    const now = nowIso();
    this.db
      .prepare(
        `UPDATE schedules
            SET name = ?, enabled = ?, interval_minutes = ?, timezone = ?,
                environment_id = ?, target_checkout = ?, version_policy = ?, updated_at = ?
          WHERE schedule_id = ?`,
      )
      .run(
        patch.name?.trim() || existing.name,
        (patch.enabled ?? existing.enabled) ? 1 : 0,
        nextInterval,
        patch.timezone?.trim() || existing.timezone,
        patch.environment_id !== undefined ? patch.environment_id : existing.environment_id,
        patch.target_checkout !== undefined ? patch.target_checkout : existing.target_checkout,
        patch.version_policy ?? existing.version_policy,
        now,
        scheduleId,
      );
    return this.getSchedule(scheduleId)!;
  }

  tickSchedules(referenceTimeIso = nowIso()): ScheduleTickResult {
    const dueRows = this.db
      .prepare("SELECT * FROM schedules WHERE enabled = 1 AND next_run_at <= ?")
      .all(referenceTimeIso) as Record<string, unknown>[];
    const triggered: ScheduleOccurrenceRecord[] = [];

    for (const row of dueRows) {
      const sched = this.mapSchedule(row);
      const scheduledFor = sched.next_run_at;
      const logicalKey = `${sched.schedule_id}:${scheduledFor}`;
      const already = this.db
        .prepare("SELECT 1 FROM schedule_occurrences WHERE logical_key = ?")
        .get(logicalKey);
      if (already) continue;

      const occId = `occ_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      const now = referenceTimeIso;
      const nextMs = Math.max(Date.parse(scheduledFor), Date.parse(now)) + sched.interval_minutes * 60_000;
      const nextRunAt = new Date(nextMs).toISOString();

      let labRunId: string | null = null;
      let pipelineRunId: string | null = null;
      let status: ScheduleOccurrenceRecord["status"] = "triggered";
      let detail: string | null = null;

      const effectiveRefKind: TargetRefKind | null =
        sched.target_ref_kind ?? (sched.target_checkout ? null : "latest_remote_master");
      const effectiveRef: string | null =
        sched.target_ref ?? (effectiveRefKind === "latest_remote_master" ? "master" : null);
      let resolvedCommitSha: string | null = null;
      if (effectiveRefKind === "latest_remote_master") {
        resolvedCommitSha =
          this.getRemoteRef(effectiveRef || "master")?.commit_sha?.trim().toLowerCase() ?? null;
      } else if (effectiveRefKind === "branch" && effectiveRef) {
        resolvedCommitSha = this.getRemoteRef(effectiveRef)?.commit_sha?.trim().toLowerCase() ?? null;
      } else if (
        effectiveRefKind === "commit_sha" &&
        effectiveRef &&
        COMMIT_SHA_RE.test(effectiveRef.trim())
      ) {
        resolvedCommitSha = effectiveRef.trim().toLowerCase();
      }
      const pinnedRefKind: TargetRefKind | null = resolvedCommitSha ? effectiveRefKind : null;
      const pinnedRef: string | null = resolvedCommitSha ? effectiveRef : null;

      try {
        if (sched.target_kind === "scenario") {
          const scenario = this.getScenario(sched.target_id);
          if (!scenario) throw new Error(`Brak scenariusza ${sched.target_id}`);
          const versionId =
            sched.version_policy === "active"
              ? (scenario.active_version_id ?? scenario.latest_version_id)
              : scenario.latest_version_id;
          const activeOverlap = this.db
            .prepare(
              "SELECT lab_run_id FROM lab_runs WHERE scenario_id = ? AND trigger_source = 'schedule' AND status IN ('queued', 'running', 'reconciling') LIMIT 1",
            )
            .get(sched.target_id) as { lab_run_id: string } | undefined;
          if (activeOverlap) {
            status = "skipped_overlap";
            detail = `Pominięto z powodu aktywnego wykonania ${activeOverlap.lab_run_id}.`;
          } else {
            const { run } = this.enqueueRun({
              scenario_id: sched.target_id,
              version_id: versionId,
              environment_id: sched.environment_id,
              target_checkout: sched.target_checkout,
              target_commit: resolvedCommitSha,
              requested_target_kind: pinnedRefKind,
              requested_ref: pinnedRef,
              requested_node_id: sched.target_node_id ?? null,
              trigger_source: "schedule",
              requested_by: `schedule:${sched.schedule_id}`,
              idempotency_key: `sched:${logicalKey}`,
            });
            labRunId = run.lab_run_id;
            detail = `Uruchomiono ${run.lab_run_id} (${run.version_id}).`;
          }
        } else if (sched.target_kind === "suite") {
          const res = this.runSuite(sched.target_id, {
            environment_id: sched.environment_id,
            target_checkout: sched.target_checkout,
            target_commit: resolvedCommitSha,
            target_ref_kind: pinnedRefKind,
            target_ref: pinnedRef,
            target_node_id: sched.target_node_id ?? null,
            trigger_source: "schedule",
            requested_by: `schedule:${sched.schedule_id}`,
            idempotency_key: `sched:${logicalKey}`,
          });
          labRunId = res.runs[0]?.lab_run_id ?? null;
          detail = `Zlecono zestaw '${res.suite.name}' (${res.runs.length} scenariuszy).`;
        } else {
          const activeOverlap = this.db
            .prepare(
              "SELECT pipeline_run_id FROM pipeline_runs WHERE pipeline_id = ? AND status IN ('queued', 'running') LIMIT 1",
            )
            .get(sched.target_id) as { pipeline_run_id: string } | undefined;
          if (activeOverlap) {
            status = "skipped_overlap";
            detail = `Pominięto z powodu aktywnego pipeline'u ${activeOverlap.pipeline_run_id}.`;
          } else {
            const res = this.startPipelineRun(sched.target_id, {
              environment_id: sched.environment_id,
              target_checkout: sched.target_checkout,
              target_commit: resolvedCommitSha,
              target_ref_kind: pinnedRefKind,
              target_ref: pinnedRef,
              target_node_id: sched.target_node_id ?? null,
              trigger_source: "schedule",
              requested_by: `schedule:${sched.schedule_id}`,
              idempotency_key: `sched:${logicalKey}`,
            });
            pipelineRunId = res.pipeline_run.pipeline_run_id;
            detail = `Uruchomiono pipeline ${pipelineRunId}.`;
          }
        }
      } catch (err) {
        status = "failed";
        detail = err instanceof Error ? err.message : String(err);
      }

      this.db
        .prepare(
          `INSERT INTO schedule_occurrences (
            occurrence_id, schedule_id, logical_key, scheduled_for, status,
            lab_run_id, pipeline_run_id, detail, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(occId, sched.schedule_id, logicalKey, scheduledFor, status, labRunId, pipelineRunId, detail, now);

      this.db
        .prepare("UPDATE schedules SET last_triggered_at = ?, next_run_at = ?, updated_at = ? WHERE schedule_id = ?")
        .run(now, nextRunAt, now, sched.schedule_id);

      triggered.push({
        occurrence_id: occId,
        schedule_id: sched.schedule_id,
        logical_key: logicalKey,
        scheduled_for: scheduledFor,
        status,
        lab_run_id: labRunId,
        pipeline_run_id: pipelineRunId,
        detail,
        created_at: now,
      });
    }
    return Object.assign(triggered, {
      triggered: triggered.filter((occ) => occ.status === "triggered").length,
      skipped_overlap: triggered.filter((occ) => occ.status === "skipped_overlap").length,
      failed: triggered.filter((occ) => occ.status === "failed").length,
    });
  }

  exportSqliteBackup(destFilePath: string): { path: string; size_bytes: number; sha256: string } {
    const resolved = path.resolve(destFilePath);
    mkdirSync(path.dirname(resolved), { recursive: true });
    if (existsSync(resolved)) {
      rmSync(resolved, { force: true });
    }
    // Consistent online SQLite snapshot safe under WAL mode.
    const escaped = resolved.replace(/'/g, "''");
    this.db.exec(`VACUUM INTO '${escaped}';`);
    const buf = readFileSync(resolved);
    return {
      path: resolved,
      size_bytes: buf.length,
      sha256: sha256Buffer(buf),
    };
  }

  // ── FullMagValid Hub: Users, Sessions, Machine API Tokens, Dedup Lookup & GitHub Issues ──

  private mapUser(row: Record<string, unknown>): AuthUserRecord {
    const rbacRole: RbacRole = isRbacRole(row.rbac_role)
      ? row.rbac_role
      : row.role === "admin"
        ? "admin"
        : "member";
    return {
      user_id: String(row.user_id),
      github_id: Number(row.github_id),
      github_login: String(row.github_login),
      display_name: row.display_name === null || row.display_name === undefined ? null : String(row.display_name),
      avatar_url: row.avatar_url === null || row.avatar_url === undefined ? null : String(row.avatar_url),
      role: rbacRole === "admin" || row.role === "admin" ? "admin" : "member",
      rbac_role: rbacRole,
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
      last_login_at: String(row.last_login_at),
    };
  }

  private mapApiToken(row: Record<string, unknown>): ApiTokenRecord {
    return {
      token_id: String(row.token_id),
      owner_user_id: String(row.owner_user_id),
      owner_github_login:
        row.owner_github_login === null || row.owner_github_login === undefined
          ? null
          : String(row.owner_github_login),
      label: String(row.label),
      token_prefix: String(row.token_prefix),
      scopes: JSON.parse(String(row.scopes_json || "[]")) as ApiTokenScope[],
      worker_id: row.worker_id === null || row.worker_id === undefined ? null : String(row.worker_id),
      worker_type:
        row.worker_type === "runner-solver" || row.worker_type === "runner-ui" ? row.worker_type : null,
      allowed_environment_ids: JSON.parse(String(row.allowed_environments_json || "[]")) as string[],
      expires_at: row.expires_at === null || row.expires_at === undefined ? null : String(row.expires_at),
      created_at: String(row.created_at),
      last_used_at: row.last_used_at === null || row.last_used_at === undefined ? null : String(row.last_used_at),
      revoked_at: row.revoked_at === null || row.revoked_at === undefined ? null : String(row.revoked_at),
    };
  }

  private mapGitHubIssueLink(row: Record<string, unknown>): GitHubIssueLinkRecord {
    return {
      link_id: String(row.link_id),
      scenario_id: String(row.scenario_id),
      profile: String(row.profile),
      repo: String(row.repo),
      issue_number: Number(row.issue_number),
      issue_url: String(row.issue_url),
      state: row.state === "closed" ? "closed" : "open",
      last_lab_run_id:
        row.last_lab_run_id === null || row.last_lab_run_id === undefined ? null : String(row.last_lab_run_id),
      last_commit_sha:
        row.last_commit_sha === null || row.last_commit_sha === undefined ? null : String(row.last_commit_sha),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  upsertGitHubUser(input: {
    readonly github_id: number;
    readonly github_login: string;
    readonly display_name?: string | null;
    readonly avatar_url?: string | null;
    readonly role?: HubUserRole;
    readonly is_bootstrap_admin?: boolean;
  }): UserRecord {
    const now = nowIso();
    const login = input.github_login.trim();
    if (!login || !Number.isInteger(input.github_id) || input.github_id === 0 || input.github_id < -1) {
      throw new ValidationError("Nieprawidłowe dane użytkownika GitHub.");
    }
    const isBootstrapAdmin = input.is_bootstrap_admin === true || input.role === "admin";
    const existing = this.db
      .prepare("SELECT * FROM users WHERE github_id = ?")
      .get(input.github_id) as Record<string, unknown> | undefined;

    if (existing) {
      const existingRbacRole: RbacRole = isRbacRole(existing.rbac_role)
        ? existing.rbac_role
        : existing.role === "admin"
          ? "admin"
          : "member";
      const nextRbacRole: RbacRole = isBootstrapAdmin ? "admin" : existingRbacRole;
      const nextRole: HubUserRole = nextRbacRole === "admin" ? "admin" : "member";
      this.db
        .prepare(
          `UPDATE users
           SET github_login = ?, display_name = ?, avatar_url = ?, role = ?, rbac_role = ?, updated_at = ?, last_login_at = ?
           WHERE user_id = ?`,
        )
        .run(
          login,
          input.display_name ?? null,
          input.avatar_url ?? null,
          nextRole,
          nextRbacRole,
          now,
          now,
          String(existing.user_id),
        );
      const updated = this.db
        .prepare("SELECT * FROM users WHERE user_id = ?")
        .get(String(existing.user_id)) as Record<string, unknown>;
      return this.mapUser(updated);
    }

    const userId = `usr_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const rbacRole: RbacRole = isBootstrapAdmin ? "admin" : "member";
    const role: HubUserRole = rbacRole === "admin" ? "admin" : "member";
    this.db
      .prepare(
        `INSERT INTO users (
          user_id, github_id, github_login, display_name, avatar_url, role, rbac_role, created_at, updated_at, last_login_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        userId,
        input.github_id,
        login,
        input.display_name ?? null,
        input.avatar_url ?? null,
        role,
        rbacRole,
        now,
        now,
        now,
      );
    const created = this.db
      .prepare("SELECT * FROM users WHERE user_id = ?")
      .get(userId) as Record<string, unknown>;
    return this.mapUser(created);
  }

  getUser(userId: string): UserRecord | null {
    const trimmed = typeof userId === "string" ? userId.trim() : "";
    if (!trimmed) return null;
    const row = this.db
      .prepare("SELECT * FROM users WHERE user_id = ?")
      .get(trimmed) as Record<string, unknown> | undefined;
    return row ? this.mapUser(row) : null;
  }

  listUsers(): UserRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM users ORDER BY created_at ASC")
      .all() as Record<string, unknown>[];
    return rows.map((row) => this.mapUser(row));
  }

  setUserRbacRole(
    userId: string,
    rbacRole: RbacRole,
    audit?: SecurityAuditContext,
  ): UserRecord {
    if (!isRbacRole(rbacRole)) {
      throw new ValidationError(
        "Nieprawidłowa rola RBAC (dozwolone: viewer, member, scientific_reviewer, admin).",
      );
    }
    const existing = this.db
      .prepare("SELECT * FROM users WHERE user_id = ?")
      .get(userId) as Record<string, unknown> | undefined;
    if (!existing) {
      throw new NotFoundError(`Nie znaleziono użytkownika '${userId}'.`);
    }
    const previousRbacRole: RbacRole = isRbacRole(existing.rbac_role)
      ? existing.rbac_role
      : existing.role === "admin"
        ? "admin"
        : "member";
    const legacyRole: HubUserRole = rbacRole === "admin" ? "admin" : "member";
    const now = nowIso();
    this.runInTransaction(() => {
      this.db
        .prepare("UPDATE users SET rbac_role = ?, role = ?, updated_at = ? WHERE user_id = ?")
        .run(rbacRole, legacyRole, now, userId);
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "system",
        actor_id: audit?.actor_id ?? "system",
        action: "user.role_updated",
        target_type: "user",
        target_id: userId,
        ip_address: audit?.ip_address ?? null,
        metadata: {
          previous_rbac_role: previousRbacRole,
          rbac_role: rbacRole,
        },
      });
    });
    const updated = this.db
      .prepare("SELECT * FROM users WHERE user_id = ?")
      .get(userId) as Record<string, unknown>;
    return this.mapUser(updated);
  }

  createUserSession(
    userId: string,
    ttlSeconds: number,
  ): { readonly rawToken: string; readonly session: UserSessionRecord } {
    const now = new Date();
    const nowStr = now.toISOString();
    const expiresAt = new Date(now.getTime() + Math.max(60, ttlSeconds) * 1000).toISOString();
    const sessionId = `ses_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const rawToken = `fmvs_${randomBytes(32).toString("base64url")}`;
    const tokenHash = createHash("sha256").update(rawToken, "utf8").digest("hex");

    this.db
      .prepare(
        `INSERT INTO user_sessions (
          session_id, user_id, token_hash, expires_at, revoked_at, created_at, last_seen_at
        ) VALUES (?, ?, ?, ?, NULL, ?, ?)`,
      )
      .run(sessionId, userId, tokenHash, expiresAt, nowStr, nowStr);

    return {
      rawToken,
      session: {
        session_id: sessionId,
        user_id: userId,
        expires_at: expiresAt,
        revoked_at: null,
        created_at: nowStr,
        last_seen_at: nowStr,
      },
    };
  }

  resolveUserSession(
    rawToken: string,
  ): { readonly user: AuthUserRecord; readonly session: UserSessionRecord } | null {
    const trimmed = rawToken.trim();
    if (!trimmed) return null;
    const tokenHash = createHash("sha256").update(trimmed, "utf8").digest("hex");
    const row = this.db
      .prepare(
        `SELECT s.session_id, s.user_id, s.expires_at, s.revoked_at, s.created_at AS session_created_at, s.last_seen_at,
                u.github_id, u.github_login, u.display_name, u.avatar_url, u.role, u.rbac_role,
                u.created_at AS user_created_at, u.updated_at AS user_updated_at, u.last_login_at
         FROM user_sessions s
         JOIN users u ON u.user_id = s.user_id
         WHERE s.token_hash = ?`,
      )
      .get(tokenHash) as Record<string, unknown> | undefined;
    if (!row) return null;
    if (row.revoked_at !== null) return null;
    if (Date.parse(String(row.expires_at)) <= Date.now()) return null;

    const now = nowIso();
    this.activityTouchBuffer.recordSessionSeen(String(row.session_id), now);

    const rbacRole: RbacRole = isRbacRole(row.rbac_role)
      ? row.rbac_role
      : row.role === "admin"
        ? "admin"
        : "member";

    return {
      user: {
        user_id: String(row.user_id),
        github_id: Number(row.github_id),
        github_login: String(row.github_login),
        display_name: row.display_name === null ? null : String(row.display_name),
        avatar_url: row.avatar_url === null ? null : String(row.avatar_url),
        role: rbacRole === "admin" || row.role === "admin" ? "admin" : "member",
        rbac_role: rbacRole,
        created_at: String(row.user_created_at),
        updated_at: String(row.user_updated_at),
        last_login_at: String(row.last_login_at),
      },
      session: {
        session_id: String(row.session_id),
        user_id: String(row.user_id),
        expires_at: String(row.expires_at),
        revoked_at: null,
        created_at: String(row.session_created_at),
        last_seen_at: now,
      },
    };
  }

  revokeUserSession(rawToken: string): void {
    const trimmed = rawToken.trim();
    if (!trimmed) return;
    const tokenHash = createHash("sha256").update(trimmed, "utf8").digest("hex");
    this.db
      .prepare("UPDATE user_sessions SET revoked_at = ? WHERE token_hash = ? AND revoked_at IS NULL")
      .run(nowIso(), tokenHash);
  }

  assertWorkerOwnsActiveAttempt(attemptId: string, workerId: string): void {
    const row = this.db
      .prepare(
        `SELECT status, claimed_by_worker_id
           FROM run_attempts
          WHERE attempt_id = ?`,
      )
      .get(attemptId) as { status: string; claimed_by_worker_id: string | null } | undefined;
    if (!row) {
      throw new NotFoundError(`Nie znaleziono próby '${attemptId}'.`);
    }
    if (row.claimed_by_worker_id !== workerId || (row.status !== "running" && row.status !== "reconciling")) {
      throw new ForbiddenError(
        `Wykonawca '${workerId}' nie posiada aktywnej dzierżawy próby '${attemptId}'.`,
      );
    }
  }

  createApiToken(
    input: CreateApiTokenInput,
    audit?: SecurityAuditContext,
  ): { readonly rawToken: string; readonly token: ApiTokenRecord; readonly record: ApiTokenRecord } {
    const label = typeof input.label === "string" ? input.label.trim() : "";
    if (!label) {
      throw new ValidationError("Pole label tokenu jest wymagane.");
    }
    const validScopes = new Set<string>(VALID_TOKEN_SCOPES);
    if (!Array.isArray(input.scopes) || input.scopes.length === 0) {
      throw new ValidationError("Token musi posiadać co najmniej jeden zakres uprawnień (scope).");
    }
    for (const s of input.scopes) {
      if (typeof s !== "string" || !validScopes.has(s)) {
        throw new ValidationError(`Nieprawidłowy zakres tokenu API: '${String(s)}'.`);
      }
    }
    const scopes = Array.from(new Set(input.scopes));
    const workerId = input.worker_id?.trim() || null;
    const workerType = input.worker_type ?? null;
    if (workerType !== null && workerType !== "runner-solver" && workerType !== "runner-ui") {
      throw new ValidationError("Nieprawidłowa wartość worker_type (dozwolone: runner-solver, runner-ui).");
    }
    if ((scopes.includes("worker:solver") || scopes.includes("worker:ui")) && (!workerId || !workerType)) {
      throw new ValidationError("Token workera wymaga worker_id oraz worker_type.");
    }
    const now = nowIso();
    let expiresAt: string | null;
    if (input.expires_at === undefined) {
      expiresAt = new Date(Date.parse(now) + 90 * 86_400_000).toISOString();
    } else if (input.expires_at === null) {
      expiresAt = null;
    } else if (typeof input.expires_at === "string") {
      const trimmedExp = input.expires_at.trim();
      const parsedExp = Date.parse(trimmedExp);
      if (!trimmedExp || Number.isNaN(parsedExp)) {
        throw new ValidationError("Pole expires_at musi być prawidłowym znacznikiem czasu ISO-8601 lub null.");
      }
      expiresAt = new Date(parsedExp).toISOString();
    } else {
      throw new ValidationError("Pole expires_at musi być prawidłowym znacznikiem czasu ISO-8601 lub null.");
    }

    const tokenId = `tok_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const rawToken = `fmv_${randomBytes(32).toString("base64url")}`;
    const tokenPrefix = rawToken.slice(0, 12);
    const tokenHash = createHash("sha256").update(rawToken, "utf8").digest("hex");
    const allowedEnvs = (input.allowed_environment_ids ?? []).map((e) => e.trim()).filter(Boolean);

    const record = this.runInTransaction(() => {
      this.db
        .prepare(
          `INSERT INTO api_tokens (
            token_id, owner_user_id, label, token_prefix, token_hash, scopes_json,
            worker_id, worker_type, allowed_environments_json, expires_at, created_at, last_used_at, revoked_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL)`,
        )
        .run(
          tokenId,
          input.owner_user_id,
          label,
          tokenPrefix,
          tokenHash,
          JSON.stringify(scopes),
          workerId,
          workerType,
          JSON.stringify(allowedEnvs),
          expiresAt,
          now,
        );

      const row = this.db
        .prepare(
          `SELECT t.*, u.github_login AS owner_github_login
           FROM api_tokens t LEFT JOIN users u ON u.user_id = t.owner_user_id
           WHERE t.token_id = ?`,
        )
        .get(tokenId) as Record<string, unknown>;
      const created = this.mapApiToken(row);
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? input.owner_user_id,
        action: "api_token.created",
        target_type: "api_token",
        target_id: created.token_id,
        ip_address: audit?.ip_address ?? null,
        metadata: {
          owner_user_id: created.owner_user_id,
          label: created.label,
          token_prefix: created.token_prefix,
          scopes: created.scopes,
          expires_at: created.expires_at,
        },
      });
      return created;
    });
    return { rawToken, token: record, record };
  }

  listApiTokens(ownerUserId?: string): ApiTokenRecord[] {
    const rows = ownerUserId
      ? (this.db
          .prepare(
            `SELECT t.*, u.github_login AS owner_github_login
             FROM api_tokens t LEFT JOIN users u ON u.user_id = t.owner_user_id
             WHERE t.owner_user_id = ?
             ORDER BY t.created_at DESC`,
          )
          .all(ownerUserId) as Record<string, unknown>[])
      : (this.db
          .prepare(
            `SELECT t.*, u.github_login AS owner_github_login
             FROM api_tokens t LEFT JOIN users u ON u.user_id = t.owner_user_id
             ORDER BY t.created_at DESC`,
          )
          .all() as Record<string, unknown>[]);
    return rows.map((r) => {
      const pendingUsedAt = this.activityTouchBuffer.getPendingTokenTouch(String(r.token_id));
      return this.mapApiToken(pendingUsedAt ? { ...r, last_used_at: pendingUsedAt } : r);
    });
  }

  resolveApiToken(rawToken: string): ApiTokenRecord | null {
    const trimmed = rawToken.trim();
    if (!trimmed.startsWith("fmv_")) return null;
    const tokenHash = createHash("sha256").update(trimmed, "utf8").digest("hex");
    const row = this.db
      .prepare(
        `SELECT t.*, u.github_login AS owner_github_login
         FROM api_tokens t LEFT JOIN users u ON u.user_id = t.owner_user_id
         WHERE t.token_hash = ? AND t.revoked_at IS NULL`,
      )
      .get(tokenHash) as Record<string, unknown> | undefined;
    if (!row) return null;
    if (row.expires_at !== null && row.expires_at !== undefined) {
      const expiresAtMs = Date.parse(String(row.expires_at));
      if (Number.isNaN(expiresAtMs) || expiresAtMs <= Date.now()) {
        return null;
      }
    }
    const now = nowIso();
    this.activityTouchBuffer.recordTokenUsed(String(row.token_id), now);
    return this.mapApiToken({ ...row, last_used_at: now });
  }

  revokeApiToken(
    tokenId: string,
    actorUserId: string,
    isAdmin: boolean,
    audit?: SecurityAuditContext,
  ): boolean {
    const existing = this.db
      .prepare("SELECT token_id, owner_user_id, revoked_at FROM api_tokens WHERE token_id = ?")
      .get(tokenId) as { token_id: string; owner_user_id: string; revoked_at: string | null } | undefined;
    if (!existing || existing.revoked_at !== null) return false;
    if (!isAdmin && existing.owner_user_id !== actorUserId) return false;
    this.runInTransaction(() => {
      this.db.prepare("UPDATE api_tokens SET revoked_at = ? WHERE token_id = ?").run(nowIso(), tokenId);
      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? actorUserId,
        action: "api_token.revoked",
        target_type: "api_token",
        target_id: tokenId,
        ip_address: audit?.ip_address ?? null,
        metadata: { owner_user_id: existing.owner_user_id },
      });
    });
    return true;
  }

  appendSecurityAuditLog(
    entry: Omit<SecurityAuditLogEntry, "audit_id" | "created_at">,
  ): SecurityAuditLogEntry {
    const actorKind: SecurityAuditActorKind =
      entry.actor_kind === "user" || entry.actor_kind === "api_token" || entry.actor_kind === "system"
        ? entry.actor_kind
        : "system";
    const actorId =
      typeof entry.actor_id === "string" && entry.actor_id.trim().length > 0
        ? entry.actor_id.trim()
        : "system";
    const action = typeof entry.action === "string" ? entry.action.trim() : "";
    const targetType = typeof entry.target_type === "string" ? entry.target_type.trim() : "";
    if (!action || !targetType) {
      throw new ValidationError("Wpis security_audit_log wymaga pól action oraz target_type.");
    }
    const targetId =
      typeof entry.target_id === "string" && entry.target_id.trim().length > 0
        ? entry.target_id.trim()
        : null;
    const ipAddress =
      typeof entry.ip_address === "string" && entry.ip_address.trim().length > 0
        ? entry.ip_address.trim()
        : null;
    const metadata =
      entry.metadata && typeof entry.metadata === "object" && !Array.isArray(entry.metadata)
        ? entry.metadata
        : {};
    const now = nowIso();
    const res = this.db
      .prepare(
        `INSERT INTO security_audit_log (
          actor_kind, actor_id, action, target_type, target_id, ip_address, metadata_json, created_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        actorKind,
        actorId,
        action,
        targetType,
        targetId,
        ipAddress,
        JSON.stringify(metadata),
        now,
      );
    return {
      audit_id: Number(res.lastInsertRowid),
      actor_kind: actorKind,
      actor_id: actorId,
      action,
      target_type: targetType,
      target_id: targetId,
      ip_address: ipAddress,
      metadata,
      created_at: now,
    };
  }

  listSecurityAuditLog(options: { readonly limit?: number } = {}): SecurityAuditLogEntry[] {
    const rawLimit = options.limit ?? 100;
    const limit =
      typeof rawLimit === "number" && Number.isFinite(rawLimit)
        ? Math.min(1000, Math.max(1, Math.trunc(rawLimit)))
        : 100;
    const rows = this.db
      .prepare(
        `SELECT audit_id, actor_kind, actor_id, action, target_type, target_id, ip_address, metadata_json, created_at
           FROM security_audit_log
          ORDER BY audit_id DESC
          LIMIT ?`,
      )
      .all(limit) as Record<string, unknown>[];
    return rows.map((row) => ({
      audit_id: Number(row.audit_id),
      actor_kind: (
        row.actor_kind === "user" || row.actor_kind === "api_token" ? row.actor_kind : "system"
      ) as SecurityAuditActorKind,
      actor_id: String(row.actor_id),
      action: String(row.action),
      target_type: String(row.target_type),
      target_id: row.target_id === null || row.target_id === undefined ? null : String(row.target_id),
      ip_address: row.ip_address === null || row.ip_address === undefined ? null : String(row.ip_address),
      metadata: parseJsonObjectSafe<Record<string, unknown>>(String(row.metadata_json || "{}")) ?? {},
      created_at: String(row.created_at),
    }));
  }

  lookupValidationCache(input: {
    readonly scenario_id: string;
    readonly version_id?: string | null;
    readonly environment_id?: string | null;
    readonly target_commit: string | null;
    readonly target_dirty?: boolean;
    readonly requested_profile?: string | null;
    readonly requested_lane?: string | null;
  }): ValidationCacheLookupResult {
    if (input.target_dirty) {
      return { validation_key: null, status: "ineligible_dirty", existing_run: null };
    }
    this.reconcileExpiredLeases();
    const scenario = this.getScenario(input.scenario_id);
    if (!scenario) {
      return { validation_key: null, status: "miss", existing_run: null };
    }
    const pinnedVersionId = input.version_id ?? scenario.active_version_id ?? scenario.latest_version_id;
    const version = this.getVersion(pinnedVersionId);
    if (!version || version.scenario_id !== scenario.scenario_id) {
      return { validation_key: null, status: "miss", existing_run: null };
    }
    const profile = input.requested_profile?.trim() || version.profile;
    const requestedLane: ExecutionLane | null = isExecutionLane(input.requested_lane)
      ? input.requested_lane
      : version.requested_lane ?? null;
    let resolvedEnvId = input.environment_id?.trim() || null;
    if (!resolvedEnvId) {
      const needsGpu = profileRequiresGpu(profile);
      const envs = this.listEnvironments().filter(
        (e) =>
          e.supported_modes.includes(version.mode) &&
          (!needsGpu || (e.hardware_profile.gpu_available === true && e.capabilities.includes("gpu"))),
      );
      const picked =
        envs.find((e) => e.status === "online" && e.target_key === version.target) ??
        envs.find((e) => e.status === "online" && e.default_profile === profile) ??
        envs.find((e) => e.status === "online" && !e.capabilities.includes("fullmag-checkout-provision")) ??
        envs.find((e) => e.status === "online") ??
        envs[0];
      resolvedEnvId = picked?.environment_id ?? null;
    }
    const validationKey = computeValidationKey({
      commitSha: input.target_commit,
      targetDirty: false,
      scenarioId: scenario.scenario_id,
      packageSha256: version.package_sha256,
      requestedProfile: profile,
      environmentId: resolvedEnvId,
      requestedLane,
    });
    if (!validationKey) {
      return { validation_key: null, status: "miss", existing_run: null };
    }
    const certifiedHit = this.db
      .prepare(certifiedRunSql)
      .get(validationKey) as { lab_run_id: string } | undefined;
    if (certifiedHit) {
      return {
        validation_key: validationKey,
        status: "cache_hit",
        existing_run: this.getRun(certifiedHit.lab_run_id),
      };
    }
    const inflightHit = this.db
      .prepare(
        `SELECT lab_run_id FROM lab_runs
         WHERE validation_key = ? AND status IN ('queued', 'running')
         ORDER BY created_at DESC LIMIT 1`,
      )
      .get(validationKey) as { lab_run_id: string } | undefined;
    if (inflightHit) {
      return {
        validation_key: validationKey,
        status: "in_progress",
        existing_run: this.getRun(inflightHit.lab_run_id),
      };
    }
    return { validation_key: validationKey, status: "miss", existing_run: null };
  }

  getOpenGitHubIssueLink(scenarioId: string, profile: string): GitHubIssueLinkRecord | null {
    const row = this.db
      .prepare(
        `SELECT * FROM github_issue_links
         WHERE scenario_id = ? AND profile = ? AND state = 'open'
         ORDER BY updated_at DESC LIMIT 1`,
      )
      .get(scenarioId, profile) as Record<string, unknown> | undefined;
    return row ? this.mapGitHubIssueLink(row) : null;
  }

  upsertGitHubIssueLink(input: {
    readonly scenario_id: string;
    readonly profile: string;
    readonly repo: string;
    readonly issue_number: number;
    readonly issue_url: string;
    readonly state: "open" | "closed";
    readonly last_lab_run_id?: string | null;
    readonly last_commit_sha?: string | null;
  }): GitHubIssueLinkRecord {
    const now = nowIso();
    const existing = this.db
      .prepare(
        `SELECT * FROM github_issue_links
         WHERE scenario_id = ? AND profile = ? AND issue_number = ?`,
      )
      .get(input.scenario_id, input.profile, input.issue_number) as Record<string, unknown> | undefined;

    let linkId: string;
    if (existing) {
      linkId = String(existing.link_id);
      this.db
        .prepare(
          `UPDATE github_issue_links
           SET state = ?, issue_url = ?, last_lab_run_id = ?, last_commit_sha = ?, updated_at = ?
           WHERE link_id = ?`,
        )
        .run(
          input.state,
          input.issue_url,
          input.last_lab_run_id ?? null,
          input.last_commit_sha ?? null,
          now,
          linkId,
        );
    } else {
      linkId = `ghl_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      this.db
        .prepare(
          `INSERT INTO github_issue_links (
            link_id, scenario_id, profile, repo, issue_number, issue_url, state,
            last_lab_run_id, last_commit_sha, created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          linkId,
          input.scenario_id,
          input.profile,
          input.repo,
          input.issue_number,
          input.issue_url,
          input.state,
          input.last_lab_run_id ?? null,
          input.last_commit_sha ?? null,
          now,
          now,
        );
    }

    if (input.last_lab_run_id) {
      this.db
        .prepare(
          `UPDATE lab_runs
           SET github_issue_number = ?, github_issue_url = ?, updated_at = ?
           WHERE lab_run_id = ?`,
        )
        .run(input.issue_number, input.issue_url, now, input.last_lab_run_id);
      const updatedRun = this.getRun(input.last_lab_run_id);
      if (updatedRun) {
        this.emitStream("run.updated", { run: updatedRun }, { lab_run_id: updatedRun.lab_run_id });
      }
    }

    const row = this.db
      .prepare("SELECT * FROM github_issue_links WHERE link_id = ?")
      .get(linkId) as Record<string, unknown>;
    return this.mapGitHubIssueLink(row);
  }

  // ── FullMagValid v2: Multi-node Runner Registry, Remote Monitoring, Impact Freshness, History, Matrix, CI Ingest & Catalog ──

  upsertRunnerNode(input: {
    readonly node_id: string;
    readonly hostname?: string | null;
    readonly display_name?: string | null;
    readonly main_repo?: string | null;
    readonly checkouts?: readonly ProvisionerCheckoutInfo[];
    readonly capabilities?: readonly string[];
    readonly gpu_available?: boolean;
    readonly gpu_label?: string | null;
    readonly gpu_devices?: readonly GpuDeviceDescriptor[];
  }): RunnerNodeRecord {
    const nodeId = input.node_id.trim();
    if (!nodeId) {
      throw new ValidationError("node_id jest wymagany.");
    }
    const hostname = (input.hostname?.trim() || nodeId).slice(0, 128);
    const displayName = (input.display_name?.trim() || hostname).slice(0, 128);
    const mainRepo = input.main_repo?.trim() || null;
    const checkouts = Array.isArray(input.checkouts)
      ? input.checkouts.map((c) => ({ ...c, node_id: nodeId }))
      : [];
    const capabilities = Array.isArray(input.capabilities) ? input.capabilities.map(String) : [];
    const gpuDevices = normalizeGpuDevices(input.gpu_devices);
    const gpuAvailable = input.gpu_available === true || gpuDevices.length > 0 ? 1 : 0;
    const gpuLabel = formatGpuDevicesLabel(gpuDevices, input.gpu_label);
    const now = nowIso();

    const existing = this.db
      .prepare("SELECT node_id, created_at FROM runner_nodes WHERE node_id = ?")
      .get(nodeId) as { node_id: string; created_at: string } | undefined;

    if (existing) {
      this.db
        .prepare(
          `UPDATE runner_nodes
              SET hostname = ?, display_name = ?, main_repo = ?,
                  checkouts_json = ?, capabilities_json = ?,
                  gpu_available = ?, gpu_label = ?, gpu_devices_json = ?, last_heartbeat_at = ?
            WHERE node_id = ?`,
        )
        .run(
          hostname,
          displayName,
          mainRepo,
          JSON.stringify(checkouts),
          JSON.stringify(capabilities),
          gpuAvailable,
          gpuLabel,
          JSON.stringify(gpuDevices),
          now,
          nodeId,
        );
    } else {
      this.db
        .prepare(
          `INSERT INTO runner_nodes (
            node_id, hostname, display_name, main_repo, checkouts_json,
            capabilities_json, gpu_available, gpu_label, gpu_devices_json, last_heartbeat_at, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          nodeId,
          hostname,
          displayName,
          mainRepo,
          JSON.stringify(checkouts),
          JSON.stringify(capabilities),
          gpuAvailable,
          gpuLabel,
          JSON.stringify(gpuDevices),
          now,
          now,
        );
    }
    return this.getRunnerNode(nodeId)!;
  }

  private mapRunnerNode(row: Record<string, unknown>): RunnerNodeRecord {
    const lastHb = String(row.last_heartbeat_at);
    const online = Date.now() - Date.parse(lastHb) < 45_000;
    const gpuDevices = parseGpuDevicesJson(row.gpu_devices_json) ?? [];
    return {
      node_id: String(row.node_id),
      hostname: String(row.hostname),
      display_name: String(row.display_name),
      main_repo: row.main_repo === null || row.main_repo === undefined ? null : String(row.main_repo),
      checkouts: JSON.parse(String(row.checkouts_json ?? "[]")) as ProvisionerCheckoutInfo[],
      capabilities: JSON.parse(String(row.capabilities_json ?? "[]")) as string[],
      gpu_available: Boolean(Number(row.gpu_available ?? 0)) || gpuDevices.length > 0,
      gpu_label:
        row.gpu_label === null || row.gpu_label === undefined
          ? formatGpuDevicesLabel(gpuDevices, null)
          : String(row.gpu_label),
      gpu_devices: gpuDevices,
      status: online ? "online" : "offline",
      last_heartbeat_at: lastHb,
      created_at: String(row.created_at),
    };
  }

  listRunnerNodes(): RunnerNodeRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM runner_nodes ORDER BY last_heartbeat_at DESC, node_id ASC")
      .all() as Record<string, unknown>[];
    return rows.map((r) => this.mapRunnerNode(r));
  }

  getRunnerNode(nodeId: string): RunnerNodeRecord | null {
    const row = this.db
      .prepare("SELECT * FROM runner_nodes WHERE node_id = ?")
      .get(nodeId) as Record<string, unknown> | undefined;
    return row ? this.mapRunnerNode(row) : null;
  }

  // ── Remote Refs & Commit Diffs (Continuous Remote HEAD + Path-Impact Monitor) ──

  private mapRemoteRef(row: Record<string, unknown>): RemoteRefRecord {
    return {
      ref_name: String(row.ref_name),
      ref_kind: row.ref_kind === "pr" ? "pr" : "branch",
      commit_sha: String(row.commit_sha),
      commit_date:
        row.commit_date === null || row.commit_date === undefined ? null : String(row.commit_date),
      commit_title:
        row.commit_title === null || row.commit_title === undefined ? null : String(row.commit_title),
      pr_number:
        row.pr_number === null || row.pr_number === undefined ? null : Number(row.pr_number),
      pr_title:
        row.pr_title === null || row.pr_title === undefined ? null : String(row.pr_title),
      pr_base_ref:
        row.pr_base_ref === null || row.pr_base_ref === undefined ? null : String(row.pr_base_ref),
      source: row.source === "github_api" ? "github_api" : "provisioner_git",
      synced_at: String(row.synced_at),
    };
  }

  private upsertRemoteRefUnlocked(input: {
    readonly ref_name: string;
    readonly ref_kind: "branch" | "pr";
    readonly commit_sha: string;
    readonly commit_date?: string | null;
    readonly commit_title?: string | null;
    readonly pr_number?: number | null;
    readonly pr_title?: string | null;
    readonly pr_base_ref?: string | null;
    readonly source: "github_api" | "provisioner_git";
  }): { saved: RemoteRefRecord; changed: boolean } {
    const refName = input.ref_name.trim();
    const sha = input.commit_sha.trim().toLowerCase();
    if (!refName || !COMMIT_SHA_RE.test(sha)) {
      throw new ValidationError(`Nieprawidłowy ref '${refName}' lub SHA '${sha}'.`);
    }
    const prev = this.getRemoteRef(refName);
    const nextCommitTitle = input.commit_title ? input.commit_title.slice(0, 240) : null;
    const nextPrTitle = input.pr_title ? input.pr_title.slice(0, 240) : null;
    const nextPrNumber = input.pr_number ?? null;
    const nextPrBaseRef = input.pr_base_ref ?? null;
    const changed =
      !prev ||
      prev.commit_sha !== sha ||
      prev.ref_kind !== input.ref_kind ||
      (nextCommitTitle !== null && prev.commit_title !== nextCommitTitle) ||
      prev.pr_number !== nextPrNumber ||
      prev.pr_title !== nextPrTitle ||
      prev.pr_base_ref !== nextPrBaseRef;

    const now = nowIso();
    this.db
      .prepare(
        `INSERT INTO remote_refs (
          ref_name, ref_kind, commit_sha, commit_date, commit_title,
          pr_number, pr_title, pr_base_ref, source, synced_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(ref_name) DO UPDATE SET
          ref_kind = excluded.ref_kind,
          commit_sha = excluded.commit_sha,
          commit_date = COALESCE(excluded.commit_date, remote_refs.commit_date),
          commit_title = COALESCE(excluded.commit_title, remote_refs.commit_title),
          pr_number = excluded.pr_number,
          pr_title = excluded.pr_title,
          pr_base_ref = excluded.pr_base_ref,
          source = excluded.source,
          synced_at = excluded.synced_at`,
      )
      .run(
        refName,
        input.ref_kind,
        sha,
        input.commit_date ?? null,
        nextCommitTitle,
        nextPrNumber,
        nextPrTitle,
        nextPrBaseRef,
        input.source,
        now,
      );
    const saved = this.getRemoteRef(refName)!;
    return { saved, changed };
  }

  upsertRemoteRef(
    input: {
      readonly ref_name: string;
      readonly ref_kind: "branch" | "pr";
      readonly commit_sha: string;
      readonly commit_date?: string | null;
      readonly commit_title?: string | null;
      readonly pr_number?: number | null;
      readonly pr_title?: string | null;
      readonly pr_base_ref?: string | null;
      readonly source: "github_api" | "provisioner_git";
    },
    options?: { readonly emitEvent?: boolean },
  ): RemoteRefRecord {
    const { saved, changed } = this.upsertRemoteRefUnlocked(input);
    if (options?.emitEvent !== false && changed) {
      this.emitStream("remote.updated", { ref: saved });
    }
    return saved;
  }

  upsertRemoteRefsBatch(
    inputs: ReadonlyArray<{
      readonly ref_name: string;
      readonly ref_kind: "branch" | "pr";
      readonly commit_sha: string;
      readonly commit_date?: string | null;
      readonly commit_title?: string | null;
      readonly pr_number?: number | null;
      readonly pr_title?: string | null;
      readonly pr_base_ref?: string | null;
      readonly source: "github_api" | "provisioner_git";
    }>,
    options?: { readonly emitEvent?: boolean },
  ): { upserted: number; changed: number } {
    if (inputs.length === 0) {
      return { upserted: 0, changed: 0 };
    }
    const result = this.runInTransaction(() => {
      let upserted = 0;
      let changed = 0;
      for (const item of inputs) {
        const res = this.upsertRemoteRefUnlocked(item);
        upserted += 1;
        if (res.changed) changed += 1;
      }
      return { upserted, changed };
    });
    if (result.changed > 0) {
      this.pruneObsoleteCommitDiffs();
    }
    if (options?.emitEvent !== false && result.changed > 0) {
      this.emitStream("remote.updated", {
        refs_upserted: result.upserted,
        refs_changed: result.changed,
      });
    }
    return result;
  }

  notifyRemoteUpdated(payload?: {
    readonly refs_changed?: number;
    readonly diffs_changed?: number;
    readonly ci_reports_ingested?: number;
    readonly source?: string;
  }): void {
    this.emitStream("remote.updated", payload ?? {});
  }

  getRemoteRef(refName: string): RemoteRefRecord | null {
    const row = this.db
      .prepare("SELECT * FROM remote_refs WHERE ref_name = ?")
      .get(refName.trim()) as Record<string, unknown> | undefined;
    return row ? this.mapRemoteRef(row) : null;
  }

  listRemoteRefs(refKind?: "branch" | "pr"): RemoteRefRecord[] {
    const rows = refKind
      ? (this.db
          .prepare("SELECT * FROM remote_refs WHERE ref_kind = ? ORDER BY synced_at DESC, ref_name ASC")
          .all(refKind) as Record<string, unknown>[])
      : (this.db
          .prepare("SELECT * FROM remote_refs ORDER BY CASE WHEN ref_name = 'master' THEN 0 WHEN ref_kind = 'branch' THEN 1 ELSE 2 END, ref_name ASC")
          .all() as Record<string, unknown>[]);
    return rows.map((r) => this.mapRemoteRef(r));
  }

  pruneClosedRemotePrs(openPrRefNames: readonly string[]): void {
    const openSet = new Set(openPrRefNames);
    const existing = this.listRemoteRefs("pr");
    for (const pr of existing) {
      if (!openSet.has(pr.ref_name)) {
        this.db.prepare("DELETE FROM remote_refs WHERE ref_name = ?").run(pr.ref_name);
      }
    }
  }

  upsertCommitDiff(input: {
    readonly base_sha: string;
    readonly head_sha: string;
    readonly status: CommitDiffRecord["status"];
    readonly ahead_by: number;
    readonly behind_by: number;
    readonly changed_files: readonly string[];
    readonly source: "github_api" | "provisioner_git";
  }): CommitDiffRecord {
    const base = input.base_sha.trim().toLowerCase();
    const head = input.head_sha.trim().toLowerCase();
    if (!COMMIT_SHA_RE.test(base) || !COMMIT_SHA_RE.test(head)) {
      throw new ValidationError("base_sha oraz head_sha muszą być pełnymi 40-znakowymi skrótami SHA.");
    }
    const now = nowIso();
    const files = Array.from(new Set(input.changed_files.map((f) => f.trim()).filter(Boolean)));
    this.db
      .prepare(
        `INSERT INTO commit_diffs (
          base_sha, head_sha, status, ahead_by, behind_by, changed_files_json, source, synced_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(base_sha, head_sha) DO UPDATE SET
          status = excluded.status,
          ahead_by = excluded.ahead_by,
          behind_by = excluded.behind_by,
          changed_files_json = excluded.changed_files_json,
          source = excluded.source,
          synced_at = excluded.synced_at`,
      )
      .run(
        base,
        head,
        input.status,
        Math.max(0, Math.floor(input.ahead_by)),
        Math.max(0, Math.floor(input.behind_by)),
        encodeGitJson(JSON.stringify(files)),
        input.source,
        now,
      );
    return this.getCommitDiff(base, head)!;
  }

  upsertCommitDiffsBatch(
    inputs: ReadonlyArray<{
      readonly base_sha: string;
      readonly head_sha: string;
      readonly status: CommitDiffRecord["status"];
      readonly ahead_by: number;
      readonly behind_by: number;
      readonly changed_files: readonly string[];
      readonly source: "github_api" | "provisioner_git";
    }>,
  ): number {
    if (inputs.length === 0) return 0;
    const now = nowIso();
    return this.runInTransaction(() => {
      const stmt = this.db.prepare(
        `INSERT INTO commit_diffs (
          base_sha, head_sha, status, ahead_by, behind_by, changed_files_json, source, synced_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(base_sha, head_sha) DO UPDATE SET
          status = excluded.status,
          ahead_by = excluded.ahead_by,
          behind_by = excluded.behind_by,
          changed_files_json = excluded.changed_files_json,
          source = excluded.source,
          synced_at = excluded.synced_at`,
      );
      let count = 0;
      for (const input of inputs) {
        const base = input.base_sha.trim().toLowerCase();
        const head = input.head_sha.trim().toLowerCase();
        if (!COMMIT_SHA_RE.test(base) || !COMMIT_SHA_RE.test(head)) {
          throw new ValidationError("base_sha oraz head_sha muszą być pełnymi 40-znakowymi skrótami SHA.");
        }
        const files = Array.from(new Set(input.changed_files.map((f) => f.trim()).filter(Boolean)));
        stmt.run(
          base,
          head,
          input.status,
          Math.max(0, Math.floor(input.ahead_by)),
          Math.max(0, Math.floor(input.behind_by)),
          encodeGitJson(JSON.stringify(files)),
          input.source,
          now,
        );
        count += 1;
      }
      return count;
    });
  }

  /**
   * Prunes historical `commit_diffs` rows whose `head_sha` is no longer referenced by any
   * tracked `remote_refs` entry and whose `synced_at` is older than `maxAgeHours` (default 24 h).
   * Throttled to once per 30 minutes and bounded to 500 rows per batch unless `force: true`.
   */
  pruneObsoleteCommitDiffs(options?: {
    readonly maxAgeHours?: number;
    readonly force?: boolean;
    readonly nowMs?: number;
    readonly maxRows?: number;
  }): number {
    const nowMs = options?.nowMs ?? Date.now();
    const minIntervalMs = 30 * 60 * 1000;
    if (!options?.force && this.lastCommitDiffPruneAtMs > 0 && nowMs - this.lastCommitDiffPruneAtMs < minIntervalMs) {
      return 0;
    }
    this.lastCommitDiffPruneAtMs = nowMs;
    const maxAgeHours =
      typeof options?.maxAgeHours === "number" && Number.isFinite(options.maxAgeHours) && options.maxAgeHours >= 0
        ? options.maxAgeHours
        : 24;
    const cutoffIso = new Date(nowMs - maxAgeHours * 3600 * 1000).toISOString();
    const effectiveLimit =
      typeof options?.maxRows === "number" && Number.isFinite(options.maxRows) && options.maxRows > 0
        ? Math.trunc(options.maxRows)
        : options?.force
          ? null
          : 500;
    const res =
      effectiveLimit !== null
        ? this.db
            .prepare(
              `DELETE FROM commit_diffs
                WHERE rowid IN (
                  SELECT rowid
                    FROM commit_diffs
                   WHERE synced_at < ?
                     AND head_sha NOT IN (
                       SELECT lower(trim(commit_sha))
                         FROM remote_refs
                        WHERE commit_sha IS NOT NULL
                     )
                   LIMIT ?
                )`,
            )
            .run(cutoffIso, effectiveLimit)
        : this.db
            .prepare(
              `DELETE FROM commit_diffs
                WHERE synced_at < ?
                  AND head_sha NOT IN (
                    SELECT lower(trim(commit_sha))
                      FROM remote_refs
                     WHERE commit_sha IS NOT NULL
                  )`,
            )
            .run(cutoffIso);
    return Number(res.changes ?? 0);
  }

  /**
   * Periodic database housekeeping: prunes obsolete `commit_diffs`, old terminal `provision_jobs`,
   * excess `attempt_events`, old exploratory `attempt_logs` (preserving pinned, gate, and open-issue
   * logs), and old passed CI `attempt_test_cases` beyond the newest N runs per scenario (preserving
   * all failed/error cases and `attempt_numeric_metrics`).
   */
  pruneDatabaseBloat(options?: {
    readonly nowMs?: number;
    readonly commitDiffMaxAgeHours?: number;
    readonly provisionJobMaxAgeDays?: number;
    readonly keepRecentProvisionJobs?: number;
    readonly eventMaxAgeDays?: number;
    readonly keepRecentEvents?: number;
    readonly exploratoryLogMaxAgeDays?: number;
    readonly ciPassedCasesMaxAgeDays?: number;
    readonly keepRecentCiRunsPerScenario?: number;
  }): {
    readonly commit_diffs_deleted: number;
    readonly provision_jobs_deleted: number;
    readonly attempt_events_deleted: number;
    readonly attempt_logs_deleted: number;
    readonly ci_passed_cases_deleted: number;
  } {
    const nowMs = options?.nowMs ?? Date.now();
    const DAY_MS = 86_400_000;
    const commitDiffsDeleted = this.pruneObsoleteCommitDiffs({
      force: true,
      nowMs,
      maxAgeHours: options?.commitDiffMaxAgeHours ?? 24,
    });

    const jobCutoffIso = new Date(nowMs - (options?.provisionJobMaxAgeDays ?? 7) * DAY_MS).toISOString();
    const keepJobs = Math.max(0, Math.trunc(options?.keepRecentProvisionJobs ?? 200));
    const eventCutoffIso = new Date(nowMs - (options?.eventMaxAgeDays ?? 30) * DAY_MS).toISOString();
    const keepEvents = Math.max(0, Math.trunc(options?.keepRecentEvents ?? 5000));
    const logCutoffIso = new Date(nowMs - (options?.exploratoryLogMaxAgeDays ?? 14) * DAY_MS).toISOString();
    const ciCasesCutoffIso = new Date(nowMs - (options?.ciPassedCasesMaxAgeDays ?? 14) * DAY_MS).toISOString();
    const keepCiRuns = Math.max(1, Math.trunc(options?.keepRecentCiRunsPerScenario ?? 10));

    return this.runInTransaction(() => {
      const jobRes = this.db
        .prepare(
          `DELETE FROM provision_jobs
            WHERE status IN ('completed', 'failed', 'cancelled')
              AND COALESCE(finished_at, updated_at, created_at) < ?
              AND job_id NOT IN (
                SELECT job_id
                  FROM provision_jobs
                 WHERE status IN ('completed', 'failed', 'cancelled')
                 ORDER BY COALESCE(finished_at, updated_at, created_at) DESC
                 LIMIT ?
              )`,
        )
        .run(jobCutoffIso, keepJobs);

      const eventRes = this.db
        .prepare(
          `DELETE FROM attempt_events
            WHERE created_at < ?
              AND rowid NOT IN (
                SELECT rowid
                  FROM attempt_events
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT ?
              )`,
        )
        .run(eventCutoffIso, keepEvents);

      const hasAttemptPinned = this.hasTableColumn("run_attempts", "pinned");
      const hasRunPinned = this.hasTableColumn("lab_runs", "pinned");
      const notPinnedClause = [
        hasAttemptPinned ? "COALESCE(a.pinned, 0) = 0" : null,
        hasRunPinned ? "COALESCE(r.pinned, 0) = 0" : null,
      ]
        .filter((clause): clause is string => clause !== null)
        .join(" AND ");
      const pinnedSql = notPinnedClause ? `AND ${notPinnedClause}` : "";

      const logRes = this.db
        .prepare(
          `DELETE FROM attempt_logs
            WHERE attempt_id IN (
              SELECT a.attempt_id
                FROM run_attempts a
                JOIN lab_runs r ON r.lab_run_id = a.lab_run_id
                LEFT JOIN scenarios s ON s.scenario_id = a.scenario_id
               WHERE a.status IN ('completed', 'failed', 'cancelled')
                 AND COALESCE(a.finished_at, a.updated_at, a.created_at) < ?
                 ${pinnedSql}
                 AND COALESCE(s.catalog_tier, 'exploratory') = 'exploratory'
                 AND NOT EXISTS (
                   SELECT 1 FROM github_issue_links g
                    WHERE g.scenario_id = a.scenario_id
                      AND g.state = 'open'
                 )
            )`,
        )
        .run(logCutoffIso);

      const ciCaseRes = this.db
        .prepare(
          `DELETE FROM attempt_test_cases
            WHERE status = 'passed'
              AND attempt_id IN (
                SELECT a.attempt_id
                  FROM run_attempts a
                 WHERE a.external_source IS NOT NULL
                   AND COALESCE(a.finished_at, a.updated_at, a.created_at) < ?
                   AND a.attempt_id NOT IN (
                     SELECT ranked.attempt_id
                       FROM (
                         SELECT attempt_id,
                                ROW_NUMBER() OVER (PARTITION BY scenario_id ORDER BY created_at DESC) AS rn
                           FROM run_attempts
                          WHERE external_source IS NOT NULL
                       ) ranked
                      WHERE ranked.rn <= ?
                   )
              )`,
        )
        .run(ciCasesCutoffIso, keepCiRuns);

      return {
        commit_diffs_deleted: commitDiffsDeleted,
        provision_jobs_deleted: Number(jobRes.changes ?? 0),
        attempt_events_deleted: Number(eventRes.changes ?? 0),
        attempt_logs_deleted: Number(logRes.changes ?? 0),
        ci_passed_cases_deleted: Number(ciCaseRes.changes ?? 0),
      };
    });
  }

  /**
   * Resets all execution history, logs, events, test cases, cached commit diffs, provision jobs,
   * and attempt artifact files while preserving users, sessions, API tokens, security audit log,
   * scenarios, scenario versions, reference artifacts, environments, workers, runner nodes,
   * provision slots, build inventories, schedules, and remote refs.
   *
   * Fails closed with `ConflictError` if any run or UI recorder session is currently active.
   */
  resetExecutionHistory(): {
    readonly deleted_counts: Record<string, number>;
    readonly removed_artifact_entries: number;
    readonly db_size_before_bytes: number | null;
    readonly db_size_after_bytes: number | null;
  } {
    this.activityTouchBuffer.flushNow();

    const measureDbBytes = (): number | null => {
      if (this.dbPath === ":memory:" || !existsSync(this.dbPath)) return null;
      let bytes = statSync(this.dbPath).size;
      const walPath = `${this.dbPath}-wal`;
      if (existsSync(walPath)) {
        try {
          bytes += statSync(walPath).size;
        } catch {
          // Ignore transient WAL truncation race
        }
      }
      return bytes;
    };

    const dbSizeBefore = measureDbBytes();

    const tablesToClear = [
      "attempt_logs",
      "attempt_events",
      "attempt_stages",
      "attempt_evidence",
      "attempt_artifacts",
      "attempt_telemetry_summary",
      "attempt_test_cases",
      "attempt_numeric_metrics",
      "resource_reservations",
      "provision_jobs",
      "oracle_result_cache",
      "run_attempts",
      "lab_runs",
      "comparison_campaigns",
      "suite_runs",
      "pipeline_runs",
      "schedule_occurrences",
      "commit_diffs",
      "ui_recorder_sessions",
      "github_issue_links",
      "authoring_session_actions",
      "authoring_sessions",
    ] as const;

    const deletedCounts: Record<string, number> = {};
    this.runInTransaction(() => {
      const activeRunRow = this.db
        .prepare(
          `SELECT COUNT(*) AS cnt FROM lab_runs
            WHERE status IN ('queued', 'running', 'reconciling')`,
        )
        .get() as { cnt?: number } | undefined;
      if (Number(activeRunRow?.cnt ?? 0) > 0) {
        throw new ConflictError(
          "Nie można zresetować historii podczas trwających lub zakolejkowanych uruchomień. Anuluj je lub poczekaj na zakończenie.",
          "ACTIVE_RUNS_EXIST",
        );
      }
      const activeRecorderRow = this.db
        .prepare(
          `SELECT COUNT(*) AS cnt FROM ui_recorder_sessions
            WHERE status NOT IN ('closed', 'failed')`,
        )
        .get() as { cnt?: number } | undefined;
      if (Number(activeRecorderRow?.cnt ?? 0) > 0) {
        throw new ConflictError(
          "Nie można zresetować historii podczas aktywnej sesji nagrywania UI.",
          "ACTIVE_RECORDER_SESSIONS_EXIST",
        );
      }
      const activeSlotRow = this.db
        .prepare(
          `SELECT COUNT(*) AS cnt FROM provision_slots
            WHERE state IN ('leased', 'preparing', 'promoting_frontend', 'resetting', 'evicting')`,
        )
        .get() as { cnt?: number } | undefined;
      if (Number(activeSlotRow?.cnt ?? 0) > 0) {
        throw new ConflictError(
          "Nie można zresetować historii, gdy slot wykonawczy jest aktywnie budowany, zajęty lub zwalniany.",
          "ACTIVE_SLOTS_EXIST",
        );
      }
      const activeProvJobRow = this.db
        .prepare(
          `SELECT COUNT(*) AS cnt FROM provision_jobs
            WHERE status IN ('queued', 'claimed')`,
        )
        .get() as { cnt?: number } | undefined;
      if (Number(activeProvJobRow?.cnt ?? 0) > 0) {
        throw new ConflictError(
          "Nie można zresetować historii podczas aktywnych zadań provisionera.",
          "ACTIVE_PROVISION_JOBS_EXIST",
        );
      }
      const activeResRow = this.db
        .prepare(
          `SELECT COUNT(*) AS cnt FROM resource_reservations
            WHERE status IN ('active', 'held_reconciling')`,
        )
        .get() as { cnt?: number } | undefined;
      if (Number(activeResRow?.cnt ?? 0) > 0) {
        throw new ConflictError(
          "Nie można zresetować historii podczas aktywnych rezerwacji zasobów.",
          "ACTIVE_RESERVATIONS_EXIST",
        );
      }
      const activeAuthoringRow = this.db
        .prepare(
          `SELECT COUNT(*) AS cnt FROM authoring_sessions
            WHERE status = 'active'`,
        )
        .get() as { cnt?: number } | undefined;
      if (Number(activeAuthoringRow?.cnt ?? 0) > 0) {
        throw new ConflictError(
          "Nie można zresetować historii podczas aktywnej sesji edycji scenariusza.",
          "ACTIVE_AUTHORING_SESSIONS_EXIST",
        );
      }

      for (const table of tablesToClear) {
        const res = this.db.prepare(`DELETE FROM "${table}"`).run();
        deletedCounts[table] = Number(res.changes ?? 0);
      }
      this.db
        .prepare("UPDATE workers SET status = 'online' WHERE status = 'busy'")
        .run();
      this.db
        .prepare(
          `UPDATE provision_slots
              SET leased_attempt_id = NULL,
                  leased_recorder_session_id = NULL
            WHERE state NOT IN ('leased', 'preparing', 'promoting_frontend', 'resetting', 'evicting')`,
        )
        .run();
    });

    this.liveFrames.clear();
    this.evaluatedGpuHardwareFaultAttempts.clear();
    this.gpuHardwareFailureStreaks.clear();
    this.gpuStreakResetRowIdByKey.clear();
    this.gpuStreakResetAtByKey.clear();

    let removedArtifactEntries = 0;
    for (const sub of ["attempts", "oracle-cache", "recorder-sessions"] as const) {
      const targetRoot = path.resolve(this.artifactsDir, sub);
      if (!targetRoot.startsWith(`${path.resolve(this.artifactsDir)}${path.sep}`)) continue;
      if (!existsSync(targetRoot)) continue;
      for (const entry of readdirSync(targetRoot)) {
        const child = path.resolve(targetRoot, entry);
        if (!child.startsWith(`${targetRoot}${path.sep}`)) continue;
        try {
          rmSync(child, { recursive: true, force: true });
          removedArtifactEntries += 1;
        } catch {
          // Best-effort cleanup of stale attempt artifact directories
        }
      }
    }

    if (this.dbPath !== ":memory:") {
      try {
        this.db.exec("VACUUM;");
        this.db.exec("PRAGMA wal_checkpoint(TRUNCATE);");
      } catch {
        // Best-effort compaction; all rows are already committed cleanly.
      }
    }

    const dbSizeAfter = measureDbBytes();

    this.emitStream("remote.updated", {
      source: "admin_reset_history",
      refs_changed: 0,
      diffs_changed: 0,
    });

    return {
      deleted_counts: deletedCounts,
      removed_artifact_entries: removedArtifactEntries,
      db_size_before_bytes: dbSizeBefore,
      db_size_after_bytes: dbSizeAfter,
    };
  }

  getCommitDiff(baseSha: string, headSha: string): CommitDiffRecord | null {
    const base = baseSha.trim().toLowerCase();
    const head = headSha.trim().toLowerCase();
    if (base === head && COMMIT_SHA_RE.test(base)) {
      return {
        base_sha: base,
        head_sha: head,
        status: "identical",
        ahead_by: 0,
        behind_by: 0,
        changed_files: [],
        source: "github_api",
        synced_at: nowIso(),
      };
    }
    const row = this.db
      .prepare("SELECT * FROM commit_diffs WHERE base_sha = ? AND head_sha = ?")
      .get(base, head) as Record<string, unknown> | undefined;
    if (!row) return null;
    return {
      base_sha: String(row.base_sha),
      head_sha: String(row.head_sha),
      status: row.status as CommitDiffRecord["status"],
      ahead_by: Number(row.ahead_by ?? 0),
      behind_by: Number(row.behind_by ?? 0),
      changed_files: JSON.parse(decodeGitJson(String(row.changed_files_json ?? "[]"))) as string[],
      source: row.source === "github_api" ? "github_api" : "provisioner_git",
      synced_at: String(row.synced_at),
    };
  }

  /**
   * Lists (base_sha, head_sha) pairs needed to compute freshness/impact for active scenarios
   * against the given remote ref (default: 'master') that are not yet cached in commit_diffs.
   * Tracks only each scenario's latest verified commit (matching `computeScenarioFreshness`)
   * so `commit_diffs` stays O(scenarios) instead of O(all_historical_runs * master_commits).
   */
  getMissingDiffPairs(refName = "master"): Array<{ base_sha: string; head_sha: string }> {
    const remoteRef = this.getRemoteRef(refName);
    if (!remoteRef) return [];
    const headSha = remoteRef.commit_sha.toLowerCase();
    // Only the latest clean verified commit per scenario is needed for freshness evaluation
    // (mirrors computeScenarioFreshness: excludes MuMax3 oracle runs for non-oracle scenarios
    // and prefers runs matching requested_ref or target_checkout).
    const rows = this.db
      .prepare(
        `SELECT lower(trim(COALESCE(
           (SELECT r.executed_commit_sha
              FROM lab_runs r
             WHERE r.scenario_id = s.scenario_id
               AND (r.requested_ref = ? OR r.target_checkout = ?)
               AND r.status = 'completed'
               AND r.verdict IN ('passed', 'failed')
               AND (r.solver_engine IS NOT 'mumax3' OR s.execution_adapter = 'mumax3_oracle')
               AND r.target_dirty = 0
               AND r.commit_mismatch = 0
               AND r.executed_commit_sha IS NOT NULL
             ORDER BY r.created_at DESC
             LIMIT 1),
           (SELECT r.executed_commit_sha
              FROM lab_runs r
             WHERE r.scenario_id = s.scenario_id
               AND r.status = 'completed'
               AND r.verdict IN ('passed', 'failed')
               AND (r.solver_engine IS NOT 'mumax3' OR s.execution_adapter = 'mumax3_oracle')
               AND r.target_dirty = 0
               AND r.commit_mismatch = 0
               AND r.executed_commit_sha IS NOT NULL
             ORDER BY r.created_at DESC
             LIMIT 1)
         ))) AS base_sha
           FROM scenarios s`,
      )
      .all(refName, refName) as Array<{ base_sha: string | null }>;

    const uniqueBases = Array.from(
      new Set(
        rows
          .map((row) => (typeof row.base_sha === "string" ? row.base_sha : ""))
          .filter((sha) => sha !== headSha && COMMIT_SHA_RE.test(sha)),
      ),
    );
    if (uniqueBases.length === 0) return [];

    // Exact primary-key point lookups only; never loads or decompresses changed_files_json.
    const existsStmt = this.db.prepare(
      "SELECT 1 FROM commit_diffs WHERE base_sha = ? AND head_sha = ? LIMIT 1",
    );
    return uniqueBases
      .filter((base_sha) => !existsStmt.get(base_sha, headSha))
      .map((base_sha) => ({ base_sha, head_sha: headSha }));
  }

  private computeScenarioFreshness(
    scenario: Pick<
      ScenarioRecord,
      "scenario_id" | "product_area" | "watch_paths" | "active_version_id" | "latest_version_id"
    > & { readonly execution_adapter?: ExecutionAdapter },
    refName: string,
    remoteRef: RemoteRefRecord | null,
    diffCache?: Map<string, CommitDiffRecord | null>,
    nowMs?: number,
  ): ScenarioFreshnessRecord {
    // Find the newest clean, non-mismatched completed run for this scenario (preferring matching branch if set).
    const lastRunRow = this.db
      .prepare(
        `SELECT lab_run_id, verdict, executed_commit_sha, version_id, created_at
           FROM lab_runs
          WHERE scenario_id = ?
            AND status = 'completed'
            AND verdict IN ('passed', 'failed')
            AND (solver_engine IS NOT 'mumax3' OR ? = 'mumax3_oracle')
            AND target_dirty = 0
            AND commit_mismatch = 0
            AND executed_commit_sha IS NOT NULL
          ORDER BY
            CASE
              WHEN requested_ref = ? OR target_checkout = ? THEN 0
              ELSE 1
            END,
            created_at DESC
          LIMIT 1`,
      )
      .get(
        scenario.scenario_id,
        scenario.execution_adapter ?? "fullmag_solver",
        refName,
        refName,
      ) as
      | {
          lab_run_id: string;
          verdict: Verdict;
          executed_commit_sha: string;
          version_id: string;
          created_at: string;
        }
      | undefined;

    let commitDiff: CommitDiffRecord | null = null;
    if (lastRunRow && remoteRef) {
      const cacheKey = `${lastRunRow.executed_commit_sha.trim().toLowerCase()}..${remoteRef.commit_sha.trim().toLowerCase()}`;
      if (diffCache?.has(cacheKey)) {
        commitDiff = diffCache.get(cacheKey) ?? null;
      } else {
        commitDiff = this.getCommitDiff(lastRunRow.executed_commit_sha, remoteRef.commit_sha);
        diffCache?.set(cacheKey, commitDiff);
      }
    }

    return evaluateScenarioFreshness({
      scenario_id: scenario.scenario_id,
      product_area: scenario.product_area,
      watch_paths: scenario.watch_paths,
      active_version_id: scenario.active_version_id ?? scenario.latest_version_id,
      ref_name: refName,
      remote_head_sha: remoteRef?.commit_sha ?? null,
      remote_head_date: remoteRef?.commit_date ?? null,
      last_verified_run: lastRunRow ?? null,
      commit_diff: commitDiff,
      now_ms: nowMs,
    });
  }

  getScenarioFreshness(scenarioId: string, refName = "master"): ScenarioFreshnessRecord | null {
    const scenarioRow = this.db
      .prepare("SELECT * FROM scenarios WHERE scenario_id = ?")
      .get(scenarioId) as Record<string, unknown> | undefined;
    if (!scenarioRow) return null;
    const scenario = this.mapScenario(scenarioRow);
    const remoteRef = this.getRemoteRef(refName);
    return this.computeScenarioFreshness(scenario, refName, remoteRef);
  }

  enqueueImpactedScenarios(options: {
    readonly scenario_ids?: readonly string[];
    readonly expected_head_sha?: string | null;
    readonly ref_name?: string;
    readonly statuses?: readonly ("needs_rerun" | "never_run")[];
    readonly requested_by?: string;
    readonly force_rerun?: boolean;
  } = {}): {
    readonly ref_name: string;
    readonly target_commit: string | null;
    readonly enqueued: readonly LabRunRecord[];
    readonly skipped: readonly { readonly scenario_id: string; readonly reason: string }[];
  } {
    const refName = options.ref_name?.trim() || "master";
    const wantedStatuses = new Set(options.statuses ?? ["needs_rerun"]);
    const remoteRef = this.getRemoteRef(refName);
    const targetCommit = remoteRef?.commit_sha ?? null;

    if (options.expected_head_sha !== undefined && options.expected_head_sha !== targetCommit) {
      throw new ConflictError("Rewizja gałęzi zmieniła się. Odśwież macierz i sprawdź listę testów.", "MATRIX_HEAD_CHANGED");
    }
    const selection = options.scenario_ids ? new Set(options.scenario_ids) : null;
    const scenarios = this.listScenarios({ include_freshness: true, ref_name: refName })
      .filter(scenario => !selection || selection.has(scenario.scenario_id));
    if (selection && (!selection.size || scenarios.length !== selection.size)) {
      throw new ValidationError("Wybór scenariuszy jest nieaktualny. Odśwież macierz.");
    }
    const enqueued: LabRunRecord[] = [];
    const skipped: Array<{ scenario_id: string; reason: string }> = [];

    for (const sc of scenarios) {
      if (!sc.freshness || !wantedStatuses.has(sc.freshness.status as "needs_rerun" | "never_run")) {
        continue;
      }
      if (sc.execution_adapter === "external_ci") {
        skipped.push({
          scenario_id: sc.scenario_id,
          reason: "Scenariusz external_ci uruchamiany jest w GitHub Actions.",
        });
        continue;
      }
      try {
        const { run } = this.enqueueRun({
          scenario_id: sc.scenario_id,
          target_checkout: refName,
          target_commit: targetCommit,
          requested_target_kind: refName === "master" ? "latest_remote_master" : "branch",
          requested_ref: refName,
          requested_lane: sc.requested_lane,
          force_rerun: Boolean(options.force_rerun),
          trigger_source: "portal",
          requested_by: options.requested_by ?? "operator",
        });
        enqueued.push(run);
      } catch (err) {
        skipped.push({
          scenario_id: sc.scenario_id,
          reason: err instanceof Error ? err.message : String(err),
        });
      }
    }

    return {
      ref_name: refName,
      target_commit: targetCommit,
      enqueued,
      skipped,
    };
  }

  // ── Per-Scenario History, Regression Summary & Regression Matrix ──

  private regressionSeriesKey(row: Record<string, unknown>): string | null {
    const request = parseJsonObjectSafe<SolverExecutionSpec>(row.requested_solver_spec_json);
    const resolved = parseJsonObjectSafe<ResolvedSolverSpec>(row.resolved_solver_spec_json);
    if (row.solver_engine === "mumax3" || request?.engine === "mumax3" ||
        resolved?.engine === "mumax3" || /mumax3/i.test(String(row.requested_profile))) return null;
    const ref = String(row.requested_ref || row.target_checkout || "");
    // Keep an incomplete solver result visible but do not use it to establish a
    // regression. Repository and UI tests legitimately have no solver spec.
    const isolated = (request && !resolved) || (row.requested_solver_spec_json && !request) ||
      (row.resolved_solver_spec_json && !resolved);
    return JSON.stringify([
      COMMIT_SHA_RE.test(ref) ? null : ref, row.environment_id, row.requested_profile,
      request?.variant_id ?? null,
      row.resolved_lane ?? row.requested_lane, row.solver_engine, row.discretization, row.device, row.precision,
      canonicalSolverSpecHash(request), canonicalSolverSpecHash(resolved, resolved?.script_sha256),
      resolved?.fdm_precision_policy, isolated ? row.lab_run_id : null,
    ]);
  }

  // Batch the latest attempts and both counts for the selected page. In
  // particular, avoid scanning the evidence table once per visible run.
  private historyAttempts(rows: readonly Record<string, unknown>[]): Map<string, HistoryAttempt> {
    const ids = [...new Set(rows.map(row => String(row.lab_run_id)))];
    if (!ids.length) return new Map();
    const result = this.db.prepare(`
      WITH latest AS (
        SELECT lab_run_id, attempt_id, attempt_number, resolved_profile, started_at, finished_at,
               solver_duration_ms, resolved_solver_spec_json, confirmed_gpu_uuid, confirmed_gpu_model
          FROM run_attempts a WHERE a.lab_run_id IN (${ids.map(() => "?").join(",")})
           AND a.attempt_number = (SELECT MAX(n.attempt_number) FROM run_attempts n WHERE n.lab_run_id = a.lab_run_id)
      )
      SELECT a.*, e.assertions_total, e.assertions_failed, c.cases_total, c.cases_failed
        FROM latest a
        LEFT JOIN (
          SELECT attempt_id, COUNT(*) AS assertions_total, SUM(passed = 0) AS assertions_failed
            FROM attempt_evidence WHERE attempt_id IN (SELECT attempt_id FROM latest) GROUP BY attempt_id
        ) e ON a.attempt_id = e.attempt_id
        LEFT JOIN (
          SELECT attempt_id, COUNT(*) AS cases_total, SUM(status IN ('failed', 'error')) AS cases_failed
            FROM attempt_test_cases WHERE attempt_id IN (SELECT attempt_id FROM latest) GROUP BY attempt_id
        ) c ON a.attempt_id = c.attempt_id
    `).all(...ids) as unknown as HistoryAttempt[];
    return new Map(result.map(a => [a.lab_run_id, a]));
  }

  private buildHistoryItemFromRow(
    row: Record<string, unknown>, attempts: ReadonlyMap<string, HistoryAttempt>,
  ): ScenarioHistoryItem {
    const labRunId = String(row.lab_run_id);
    const attemptRow = attempts.get(labRunId);
    const attemptId = attemptRow?.attempt_id ?? null;
    const legacy = (attemptRow?.attempt_number ?? 0) <= 1 ? row : null;
    const resolved = parseJsonObjectSafe<ResolvedSolverSpec>(
      attemptRow?.resolved_solver_spec_json ?? legacy?.resolved_solver_spec_json,
    );
    const gpuUuid = attemptRow?.confirmed_gpu_uuid ?? legacy?.confirmed_gpu_uuid;
    let durationMs: number | null = attemptRow?.solver_duration_ms ?? null;
    if (durationMs === null && attemptRow?.started_at && attemptRow?.finished_at) {
      const start = Date.parse(attemptRow.started_at);
      const end = Date.parse(attemptRow.finished_at);
      if (Number.isFinite(start) && Number.isFinite(end)) {
        durationMs = Math.max(0, end - start);
      }
    }

    return {
      lab_run_id: labRunId,
      attempt_id: attemptId,
      scenario_id: String(row.scenario_id),
      version_id: String(row.version_id),
      status: row.status as ScenarioHistoryItem["status"],
      verdict: row.verdict === null ? null : (row.verdict as Verdict),
      trigger_source: row.trigger_source as RunTriggerSource,
      requested_target_kind: isTargetRefKind(row.requested_target_kind)
        ? row.requested_target_kind
        : null,
      requested_ref:
        row.requested_ref === null || row.requested_ref === undefined
          ? null
          : String(row.requested_ref),
      target_checkout:
        row.target_checkout === null || row.target_checkout === undefined
          ? null
          : String(row.target_checkout),
      requested_commit_sha:
        row.requested_commit_sha === null || row.requested_commit_sha === undefined
          ? null
          : String(row.requested_commit_sha),
      executed_commit_sha:
        row.executed_commit_sha === null || row.executed_commit_sha === undefined
          ? row.target_commit === null || row.target_commit === undefined
            ? null
            : String(row.target_commit)
          : String(row.executed_commit_sha),
      executed_commit_date:
        row.executed_commit_date === null || row.executed_commit_date === undefined
          ? null
          : String(row.executed_commit_date),
      commit_mismatch: Boolean(Number(row.commit_mismatch ?? 0)),
      target_dirty: Boolean(Number(row.target_dirty ?? 0)),
      executed_worktree_state:
        row.executed_worktree_state === "clean" ||
        row.executed_worktree_state === "dirty" ||
        row.executed_worktree_state === "unknown"
          ? row.executed_worktree_state
          : null,
      executed_source_snapshot_sha256:
        row.executed_source_snapshot_sha256 === null ||
        row.executed_source_snapshot_sha256 === undefined
          ? null
          : String(row.executed_source_snapshot_sha256),
      executed_built_at_utc:
        row.executed_built_at_utc === null || row.executed_built_at_utc === undefined
          ? null
          : String(row.executed_built_at_utc),
      executed_product_version:
        row.executed_product_version === null || row.executed_product_version === undefined
          ? null
          : String(row.executed_product_version),
      environment_id: String(row.environment_id),
      requested_profile: String(row.requested_profile),
      resolved_profile: attemptRow?.resolved_profile ?? null,
      requested_lane: isExecutionLane(row.requested_lane) ? row.requested_lane : null,
      resolved_lane: isExecutionLane(row.resolved_lane) ? row.resolved_lane : null,
      provenance_completeness:
        row.provenance_completeness === "verified" ||
        row.provenance_completeness === "incomplete_snapshot"
          ? row.provenance_completeness
          : "legacy",
      missing_provenance_fields:
        typeof row.missing_provenance_fields_json === "string" &&
        row.missing_provenance_fields_json.trim()
          ? (JSON.parse(row.missing_provenance_fields_json) as string[])
          : [],
      external_source:
        row.external_source === null || row.external_source === undefined
          ? null
          : String(row.external_source),
      external_run_id:
        row.external_run_id === null || row.external_run_id === undefined
          ? null
          : String(row.external_run_id),
      external_run_attempt:
        row.external_run_attempt === null || row.external_run_attempt === undefined
          ? null
          : Number(row.external_run_attempt),
      external_job_id:
        row.external_job_id === null || row.external_job_id === undefined
          ? null
          : String(row.external_job_id),
      external_job_url:
        row.external_job_url === null || row.external_job_url === undefined
          ? null
          : String(row.external_job_url),
      external_pr_number:
        row.external_pr_number === null || row.external_pr_number === undefined
          ? null
          : Number(row.external_pr_number),
      requested_by: String(row.requested_by),
      machine_id:
        row.machine_id === null || row.machine_id === undefined ? null : String(row.machine_id),
      host_node_id: resolved?.host_node_id ?? (
        row.allocated_node_id !== null && row.allocated_node_id !== undefined
          ? String(row.allocated_node_id)
          : row.requested_node_id !== null && row.requested_node_id !== undefined
            ? String(row.requested_node_id)
            : row.machine_id !== null && row.machine_id !== undefined
              ? String(row.machine_id)
              : null),
      gpu_model: reportedGpuModel(resolved, attemptRow?.confirmed_gpu_model ?? legacy?.confirmed_gpu_model),
      gpu_uuid: resolved?.device !== "cpu" && typeof gpuUuid === "string" ? gpuUuid : null,
      duration_ms: durationMs,
      assertions_total: attemptRow?.assertions_total ?? 0,
      assertions_failed: attemptRow?.assertions_failed ?? 0,
      cases_total: attemptRow?.cases_total ?? 0,
      cases_failed: attemptRow?.cases_failed ?? 0,
      created_at: String(row.created_at),
      finished_at: attemptRow?.finished_at ?? null,
    };
  }

  listScenarioHistory(
    scenarioId: string,
    filter: {
      readonly sort?: string | null;
      readonly direction?: string | null;
      readonly branch?: string | null;
      readonly commit?: string | null;
      readonly verdict?: string | null;
      readonly lane?: string | null;
      readonly environment_id?: string | null;
      readonly include_dirty?: boolean;
      readonly limit?: number;
      readonly offset?: number;
    } = {},
  ): ScenarioHistoryResponse {
    const sort = historySortExpressions.get(filter.sort ?? "created_at");
    const direction = filter.direction ?? "desc";
    if (!sort || (direction !== "asc" && direction !== "desc")) {
      throw new ValidationError("Nieprawidłowa kolumna lub kierunek sortowania historii.");
    }
    const limit = Math.min(200, filter.limit ?? 50);
    const offset = filter.offset ?? 0;
    if (!Number.isSafeInteger(filter.limit ?? 50) || limit < 1 || !Number.isSafeInteger(offset) || offset < 0) {
      throw new ValidationError("Nieprawidłowy rozmiar strony lub początek zakresu historii.");
    }
    if (!this.getScenario(scenarioId)) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }
    const clauses: string[] = ["scenario_id = ?"];
    const params: (string | number)[] = [scenarioId];

    if (filter.branch && filter.branch.trim()) {
      const b = filter.branch.trim();
      clauses.push("(requested_ref = ? OR target_checkout = ?)");
      params.push(b, b);
    }
    if (filter.commit && filter.commit.trim()) {
      const c = `${filter.commit.trim().toLowerCase()}%`;
      clauses.push("(LOWER(COALESCE(executed_commit_sha, target_commit, '')) LIKE ?)");
      params.push(c);
    }
    if (filter.verdict && filter.verdict.trim()) {
      clauses.push("verdict = ?");
      params.push(filter.verdict.trim());
    }
    if (filter.lane && filter.lane.trim()) {
      clauses.push("(resolved_lane = ? OR requested_lane = ?)");
      params.push(filter.lane.trim(), filter.lane.trim());
    }
    if (filter.environment_id && filter.environment_id.trim()) {
      clauses.push("environment_id = ?");
      params.push(filter.environment_id.trim());
    }
    if (filter.include_dirty === false) {
      clauses.push("target_dirty = 0");
    }

    const where = `WHERE ${clauses.join(" AND ")}`;
    const countRow = this.db
      .prepare(`SELECT COUNT(*) AS cnt FROM lab_runs ${where}`)
      .get(...params) as { cnt: number };
    const total = Number(countRow?.cnt ?? 0);
    const order = direction === "asc" ? "ASC" : "DESC";
    const secondary = sort === "created_at" ? "" : `, created_at ${order}`;
    const rows = this.db
      .prepare(`SELECT * FROM lab_runs ${where}
        ORDER BY ${sort} ${order}${secondary}, rowid ${order} LIMIT ? OFFSET ?`)
      .all(...params, limit, offset) as Record<string, unknown>[];
    const attempts = this.historyAttempts(rows);

    return {
      scenario_id: scenarioId,
      total,
      limit,
      offset,
      items: rows.map((r) => this.buildHistoryItemFromRow(r, attempts)),
    };
  }

  getScenarioRegressionSummary(
    scenarioId: string,
    options: {
      readonly branch?: string | null;
      readonly environment_id?: string | null;
      readonly lane?: string | null;
    } = {},
  ): ScenarioRegressionSummary {
    if (!this.getScenario(scenarioId)) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }
    const clauses: string[] = [
      "scenario_id = ?",
      "status = 'completed'",
      "verdict IN ('passed', 'failed')",
      "solver_engine IS NOT 'mumax3'",
      "target_dirty = 0",
      "commit_mismatch = 0",
    ];
    const params: (string | number)[] = [scenarioId];
    const branch = options.branch?.trim() || null;
    const environmentId = options.environment_id?.trim() || null;
    const lane = options.lane?.trim() || null;

    if (branch) {
      clauses.push("(requested_ref = ? OR target_checkout = ?)");
      params.push(branch, branch);
    }
    if (environmentId) {
      clauses.push("environment_id = ?");
      params.push(environmentId);
    }
    if (lane) {
      clauses.push("(resolved_lane = ? OR requested_lane = ?)");
      params.push(lane, lane);
    }

    // Read newest first, opening tracks strictly for the current head scope (newest version,
    // branch and commit) and backfilling only those head tracks across earlier commits.
    const rows = this.db.prepare(
      `SELECT * FROM lab_runs WHERE ${clauses.join(" AND ")} ORDER BY created_at DESC, rowid DESC`,
    ).iterate(...params);
    interface SeriesRegressionTrack {
      readonly seen: Set<string>;
      readonly newest: Record<string, unknown>;
      earliestFailure?: Record<string, unknown>;
      previousPass?: Record<string, unknown>;
      closed: boolean;
    }
    interface HeadRegressionScope {
      readonly versionId: string;
      readonly branchScope: string | null;
      readonly commit: string;
      readonly hasValidCommit: boolean;
      readonly campaignId: string | null;
    }
    const rowBranchScope = (r: Record<string, unknown>): string | null => {
      const ref = String(r.requested_ref || r.target_checkout || "");
      return COMMIT_SHA_RE.test(ref) ? null : ref;
    };
    const bySeries = new Map<string, SeriesRegressionTrack>();
    let headScope: HeadRegressionScope | null = null;
    for (const row of rows) {
      const key = this.regressionSeriesKey(row);
      if (!key) continue;
      const commit = String(row.executed_commit_sha || row.target_commit || "").toLowerCase();
      const bScope = rowBranchScope(row);
      const isFirstHeadRow = headScope === null;
      if (!headScope) {
        headScope = {
          versionId: String(row.version_id),
          branchScope: bScope,
          commit,
          hasValidCommit: COMMIT_SHA_RE.test(commit),
          campaignId: row.campaign_id ? String(row.campaign_id) : null,
        };
      }
      let track = bySeries.get(key);
      if (!track) {
        const inHeadScope =
          isFirstHeadRow ||
          (headScope.hasValidCommit &&
            commit === headScope.commit &&
            String(row.version_id) === headScope.versionId &&
            bScope === headScope.branchScope);
        if (!inHeadScope) {
          const leftHeadCampaign =
            !headScope.campaignId || String(row.campaign_id ?? "") !== headScope.campaignId;
          if (
            bScope === headScope.branchScope &&
            commit !== headScope.commit &&
            leftHeadCampaign &&
            [...bySeries.values()].every((t) => t.closed)
          ) {
            break;
          }
          continue;
        }
        const seen = new Set<string>([commit]);
        if (row.verdict === "passed") {
          track = { seen, newest: row, previousPass: row, closed: true };
        } else {
          track = {
            seen,
            newest: row,
            earliestFailure: row,
            closed: !COMMIT_SHA_RE.test(commit),
          };
        }
        bySeries.set(key, track);
        continue;
      }
      if (track.closed) {
        const leftHeadCampaign =
          !headScope.campaignId || String(row.campaign_id ?? "") !== headScope.campaignId;
        if (
          commit !== headScope.commit &&
          leftHeadCampaign &&
          [...bySeries.values()].every((t) => t.closed)
        ) {
          break;
        }
        continue;
      }
      if (!COMMIT_SHA_RE.test(commit) || track.seen.has(commit)) continue;
      track.seen.add(commit);
      if (row.verdict === "passed") {
        track.previousPass = row;
        track.closed = true;
        const leftHeadCampaign =
          !headScope.campaignId || String(row.campaign_id ?? "") !== headScope.campaignId;
        if (
          commit !== headScope.commit &&
          leftHeadCampaign &&
          [...bySeries.values()].every((t) => t.closed)
        ) {
          break;
        }
      } else {
        track.earliestFailure = row;
      }
    }

    const tracks = [...bySeries.values()];
    const chosen =
      tracks.find((t) => t.newest.verdict !== "passed" && t.previousPass !== undefined) ??
      tracks.find((t) => t.newest.verdict !== "passed") ??
      tracks[0];
    const newest = chosen?.newest;
    const earliestFailure = chosen?.earliestFailure;
    const previousPass = chosen?.previousPass;
    if (!newest) {
      return {
        scenario_id: scenarioId,
        branch,
        environment_id: environmentId,
        lane,
        state: "no_data",
        latest_run: null,
        last_comparable_pass: null,
        first_failure: null,
        scenario_version_changed: false,
        changed_assertions: [],
        changed_cases: [],
      };
    }

    const attempts = this.historyAttempts([newest, previousPass ?? newest, earliestFailure ?? newest]);
    const latest = this.buildHistoryItemFromRow(newest, attempts);
    if (latest.verdict === "passed") {
      return {
        scenario_id: scenarioId,
        branch,
        environment_id: environmentId,
        lane,
        state: "passing",
        latest_run: latest,
        last_comparable_pass: latest,
        first_failure: null,
        scenario_version_changed: false,
        changed_assertions: [],
        changed_cases: [],
      };
    }

    const lastPass = previousPass ? this.buildHistoryItemFromRow(previousPass, attempts) : null;
    const firstFailure = earliestFailure && earliestFailure !== newest
      ? this.buildHistoryItemFromRow(earliestFailure, attempts) : latest;
    const state = lastPass ? "regressed" : "initial_failure";
    const versionChanged = Boolean(lastPass && lastPass.version_id !== firstFailure.version_id);

    const changedAssertions: RegressionDiffAssertion[] = [];
    const changedCases: RegressionDiffCase[] = [];

    if (firstFailure.attempt_id) {
      const failEvRows = this.db
        .prepare("SELECT * FROM attempt_evidence WHERE attempt_id = ?")
        .all(firstFailure.attempt_id) as Record<string, unknown>[];
      const passEvMap = new Map<string, Record<string, unknown>>();
      if (lastPass?.attempt_id) {
        const passEvRows = this.db
          .prepare("SELECT * FROM attempt_evidence WHERE attempt_id = ?")
          .all(lastPass.attempt_id) as Record<string, unknown>[];
        for (const pe of passEvRows) {
          passEvMap.set(String(pe.assertion_id), pe);
        }
      }
      for (const fe of failEvRows) {
        if (Number(fe.passed) === 1) continue;
        const aid = String(fe.assertion_id);
        const pe = passEvMap.get(aid);
        changedAssertions.push({
          assertion_id: aid,
          kind: String(fe.kind),
          pass_observed: pe && pe.observed_json ? JSON.parse(String(pe.observed_json)) : null,
          fail_observed: fe.observed_json ? JSON.parse(String(fe.observed_json)) : null,
          expected: fe.expected_json ? JSON.parse(String(fe.expected_json)) : null,
          fail_deviation: fe.deviation_json
            ? (JSON.parse(String(fe.deviation_json)) as Record<string, unknown>)
            : null,
        });
      }

      const failCaseRows = this.db
        .prepare("SELECT * FROM attempt_test_cases WHERE attempt_id = ? AND status IN ('failed', 'error')")
        .all(firstFailure.attempt_id) as Record<string, unknown>[];
      const passCaseMap = new Map<string, string>();
      if (lastPass?.attempt_id) {
        const passCaseRows = this.db
          .prepare("SELECT suite_name, name, status FROM attempt_test_cases WHERE attempt_id = ?")
          .all(lastPass.attempt_id) as Array<{ suite_name: string | null; name: string; status: string }>;
        for (const pc of passCaseRows) {
          passCaseMap.set(JSON.stringify([pc.suite_name, pc.name]), pc.status);
        }
      }
      for (const fc of failCaseRows) {
        const name = String(fc.name);
        changedCases.push({
          name,
          suite_name: fc.suite_name === null || fc.suite_name === undefined ? null : String(fc.suite_name),
          pass_status: passCaseMap.get(JSON.stringify([fc.suite_name, name])) ?? null,
          fail_status: String(fc.status),
          message: fc.message === null || fc.message === undefined ? null : String(fc.message),
        });
      }
    }

    return {
      scenario_id: scenarioId,
      branch,
      environment_id: environmentId,
      lane,
      state,
      latest_run: latest,
      last_comparable_pass: lastPass,
      first_failure: firstFailure,
      scenario_version_changed: versionChanged,
      changed_assertions: changedAssertions,
      changed_cases: changedCases,
    };
  }

  getRegressionMatrix(
    filter: {
      readonly branch?: string | null;
      readonly test_level?: string | null;
      readonly product_area?: string | null;
      readonly purpose?: string | null;
      readonly lane?: string | null;
      readonly limit_commits?: number;
    } = {},
  ): RegressionMatrixResponse {
    const branch = filter.branch?.trim() || "master";
    const remoteRef = this.getRemoteRef(branch);
    const limitCommits = Math.max(1, Math.min(30, Math.floor(filter.limit_commits ?? 12)));

    const scenarios = this.listScenarios({
      test_level: filter.test_level ?? null,
      product_area: filter.product_area ?? null,
      purpose: filter.purpose ?? null,
      requested_lane: filter.lane ?? null,
      include_freshness: true,
      ref_name: branch,
    });

    // Collect newest distinct executed commits for these scenarios
    const runClauses: string[] = [
      "status IN ('completed', 'running', 'queued')",
      "COALESCE(executed_commit_sha, target_commit) IS NOT NULL",
    ];
    const runParams: (string | number)[] = [];
    if (filter.lane && filter.lane.trim()) {
      runClauses.push("(resolved_lane = ? OR requested_lane = ?)");
      runParams.push(filter.lane.trim(), filter.lane.trim());
    }
    const rawRuns = this.db
      .prepare(
        `SELECT * FROM lab_runs
          WHERE ${runClauses.join(" AND ")}
          ORDER BY created_at DESC, rowid DESC
          LIMIT 1000`,
      )
      .all(...runParams) as Record<string, unknown>[];

    const colMap = new Map<string, RegressionMatrixColumn>();
    if (remoteRef) {
      colMap.set(remoteRef.commit_sha, {
        commit_sha: remoteRef.commit_sha,
        short_sha: remoteRef.commit_sha.slice(0, 8),
        commit_date: remoteRef.commit_date,
        ref_label: `${branch} HEAD`,
        built_at_utc: null,
        latest_run_at: remoteRef.synced_at,
      });
    }

    const scenarioSet = new Set(scenarios.map((s) => s.scenario_id));
    const oracleOnlyScenarios = new Set(
      scenarios
        .filter((s) => s.execution_adapter === "mumax3_oracle")
        .map((s) => s.scenario_id),
    );
    const cellLookup = new Map<string, Map<string, RegressionMatrixCell>>();
    const seenVariantLanesByCell = new Map<string, Set<string>>();
    const isFailingMatrixVerdict = (v: Verdict | null) =>
      v === "failed" || v === "infra_error" || v === "timed_out";

    for (const r of rawRuns) {
      const sid = String(r.scenario_id);
      if (!scenarioSet.has(sid)) continue;
      const reqSpec = parseJsonObjectSafe<SolverExecutionSpec>(r.requested_solver_spec_json);
      const resSpec = parseJsonObjectSafe<ResolvedSolverSpec>(r.resolved_solver_spec_json);
      if (!oracleOnlyScenarios.has(sid)) {
        const isMumaxOracle =
          r.solver_engine === "mumax3" ||
          reqSpec?.engine === "mumax3" ||
          resSpec?.engine === "mumax3" ||
          /mumax3/i.test(String(r.requested_profile ?? ""));
        if (isMumaxOracle) continue;
      }
      const sha = String(r.executed_commit_sha ?? r.target_commit ?? "").trim().toLowerCase();
      if (!sha) continue;

      if (!colMap.has(sha) && colMap.size < limitCommits) {
        colMap.set(sha, {
          commit_sha: sha,
          short_sha: sha.slice(0, 8),
          commit_date:
            r.executed_commit_date === null || r.executed_commit_date === undefined
              ? null
              : String(r.executed_commit_date),
          ref_label:
            r.requested_ref === null || r.requested_ref === undefined
              ? r.target_checkout === null || r.target_checkout === undefined
                ? null
                : String(r.target_checkout)
              : String(r.requested_ref),
          built_at_utc:
            r.executed_built_at_utc === null || r.executed_built_at_utc === undefined
              ? null
              : String(r.executed_built_at_utc),
          latest_run_at: String(r.created_at),
        });
      }

      if (!colMap.has(sha)) continue;
      let scCells = cellLookup.get(sid);
      if (!scCells) {
        scCells = new Map();
        cellLookup.set(sid, scCells);
      }
      const cellId = `${sid}::${sha}`;
      let seenLanes = seenVariantLanesByCell.get(cellId);
      if (!seenLanes) {
        seenLanes = new Set();
        seenVariantLanesByCell.set(cellId, seenLanes);
      }
      const variantLaneKey = JSON.stringify([
        reqSpec?.variant_id ?? null,
        r.resolved_lane ?? r.requested_lane ?? null,
      ]);
      if (seenLanes.has(variantLaneKey)) continue;
      seenLanes.add(variantLaneKey);

      const candidateCell: RegressionMatrixCell = {
        lab_run_id: String(r.lab_run_id),
        verdict: r.verdict === null ? null : (r.verdict as Verdict),
        status: r.status as RegressionMatrixCell["status"],
        version_id: String(r.version_id),
        provenance_completeness:
          r.provenance_completeness === "verified" ||
          r.provenance_completeness === "incomplete_snapshot"
            ? r.provenance_completeness
            : "legacy",
        target_dirty: Boolean(Number(r.target_dirty ?? 0)),
        resolved_lane: isExecutionLane(r.resolved_lane) ? r.resolved_lane : null,
        external_job_url:
          r.external_job_url === null || r.external_job_url === undefined
            ? null
            : String(r.external_job_url),
        created_at: String(r.created_at),
      };

      const existingCell = scCells.get(sha);
      if (!existingCell) {
        scCells.set(sha, candidateCell);
      } else if (
        !isFailingMatrixVerdict(existingCell.verdict) &&
        isFailingMatrixVerdict(candidateCell.verdict)
      ) {
        scCells.set(sha, candidateCell);
      }
    }

    const columns = Array.from(colMap.values()).slice(0, limitCommits);
    const summary = {
      total_scenarios: scenarios.length,
      current_count: 0,
      stale_unrelated_count: 0,
      needs_rerun_count: 0,
      never_run_count: 0,
      unknown_count: 0,
    };

    const rows: RegressionMatrixRow[] = scenarios.map((sc) => {
      const fStatus = sc.freshness?.status ?? "unknown";
      if (fStatus === "current") summary.current_count += 1;
      else if (fStatus === "stale_unrelated") summary.stale_unrelated_count += 1;
      else if (fStatus === "needs_rerun") summary.needs_rerun_count += 1;
      else if (fStatus === "never_run") summary.never_run_count += 1;
      else summary.unknown_count += 1;

      const scCells = cellLookup.get(sc.scenario_id);
      const cellsObj: Record<string, RegressionMatrixCell> = {};
      if (scCells) {
        for (const [sha, cell] of scCells.entries()) {
          cellsObj[sha] = cell;
        }
      }
      return {
        scenario_id: sc.scenario_id,
        title: sc.title,
        test_level: sc.test_level,
        product_area: sc.product_area,
        purposes: sc.purposes,
        evidence_tier: sc.evidence_tier,
        requested_lane: sc.requested_lane,
        freshness: sc.freshness ?? null,
        cells: cellsObj,
      };
    });

    return {
      branch,
      remote_head_sha: remoteRef?.commit_sha ?? null,
      columns,
      rows,
      summary,
    };
  }

  // ── External / GitHub Actions CI Ingest (strict non-mutating, idempotent per run_attempt) ──

  ingestExternalReport(input: CiIngestRunRequest): CiIngestRunResponse {
    const scenarioId = typeof input.scenario_id === "string" ? input.scenario_id.trim() : "";
    const commitSha = typeof input.commit_sha === "string" ? input.commit_sha.trim().toLowerCase() : "";
    const externalRunId =
      typeof input.external_run_id === "string" ? input.external_run_id.trim() : "";
    const externalRunAttempt =
      typeof input.external_run_attempt === "number" &&
      Number.isInteger(input.external_run_attempt) &&
      input.external_run_attempt >= 1
        ? input.external_run_attempt
        : 1;

    if (!scenarioId) {
      throw new ValidationError("Pole scenario_id jest wymagane przy imporcie raportu CI.");
    }
    if (!COMMIT_SHA_RE.test(commitSha) || /^0{40}$/.test(commitSha)) {
      throw new ValidationError("Pole commit_sha musi być poprawnym 40-znakowym skrótem SHA.");
    }
    if (input.external_job_url !== undefined && input.external_job_url !== null && input.external_job_url !== "") {
      const rawUrl = String(input.external_job_url).trim();
      let validHttps = false;
      try {
        const parsed = new URL(rawUrl);
        validHttps = parsed.protocol === "https:";
      } catch {
        validHttps = false;
      }
      if (!validHttps) {
        throw new ValidationError("Pole external_job_url musi być poprawnym adresem https://.");
      }
    }
    if (!externalRunId) {
      throw new ValidationError("Pole external_run_id jest wymagane przy imporcie raportu CI.");
    }
    const allowedVerdicts = new Set(["passed", "failed", "cancelled", "timed_out", "infra_error"]);
    if (!allowedVerdicts.has(input.verdict)) {
      throw new ValidationError(`Nieprawidłowy werdykt CI: '${String(input.verdict)}'.`);
    }

    // Strict non-mutating catalog check: reject unknown scenario_id (no auto-creation from untrusted CI payloads!)
    const scenario = this.getScenario(scenarioId);
    if (!scenario) {
      throw new ValidationError(
        `Scenariusz '${scenarioId}' nie istnieje w katalogu FullMagValid. Import CI nie tworzy scenariuszy automatycznie.`,
        [
          {
            field: "scenario_id",
            code: "UNKNOWN_SCENARIO_ID",
            message: `Zarejestruj scenariusz '${scenarioId}' w katalogu przed importem wyników CI.`,
          },
        ],
      );
    }

    const versionId = scenario.active_version_id ?? scenario.latest_version_id;
    const version = this.getVersion(versionId);
    if (!version) {
      throw new NotFoundError(`Brak wersji '${versionId}' dla scenariusza '${scenarioId}'.`);
    }

    const provider = input.provider === "external" ? "external" : "github_actions";
    const repo = input.repo?.trim() || "MateuszZelent/fullmag";
    const jobName = input.job_name?.trim() || input.workflow?.trim() || "default";
    const ingestKey = sha256Json({
      provider,
      repo,
      external_run_id: externalRunId,
      external_run_attempt: externalRunAttempt,
      job_name: jobName,
      scenario_id: scenarioId,
    });

    const casesInput: readonly AttemptTestCaseInput[] = Array.isArray(input.cases) ? input.cases : [];
    const payloadHash = sha256Json({
      scenario_id: scenarioId,
      commit_sha: commitSha,
      verdict: input.verdict,
      external_run_id: externalRunId,
      external_run_attempt: externalRunAttempt,
      external_job_id: input.external_job_id ?? null,
      cases: casesInput,
    });

    const outcome = this.runInTransaction(() => {
      const existing = this.db
        .prepare("SELECT lab_run_id, request_payload_hash FROM lab_runs WHERE ingest_idempotency_key = ?")
        .get(ingestKey) as { lab_run_id: string; request_payload_hash: string | null } | undefined;

      if (existing) {
        if (existing.request_payload_hash !== payloadHash) {
          throw new ConflictError(
            "Raport CI o tym samym kluczu (run_id, run_attempt, job, scenario_id) został już zaimportowany z inną treścią.",
            "INGEST_IDEMPOTENCY_CONFLICT",
          );
        }
        return { labRunId: existing.lab_run_id, deduplicated: true };
      }

      const envIdCandidate = input.environment_id?.trim() || "env-github-ubuntu";
      const env =
        this.getEnvironment(envIdCandidate) ??
        this.getEnvironment("env-github-ubuntu") ??
        this.listEnvironments()[0];
      if (!env) {
        throw new ValidationError("Brak zarejestrowanego środowiska CI.");
      }

      const profile = input.profile?.trim() || env.default_profile;
      const worktreeState = input.worktree_state ?? "clean";
      const targetDirty = worktreeState === "dirty";
      const snapshotSha =
        input.source_snapshot_sha256?.trim() ||
        input.build_identity?.source_snapshot_sha256?.trim() ||
        null;
      const builtAt = input.build_identity?.built_at_utc?.trim() || null;
      const productVersion = input.build_identity?.product_version?.trim() || null;
      const resolvedLane: ExecutionLane | null = isExecutionLane(input.resolved_lane)
        ? input.resolved_lane
        : null;
      const refName = input.ref_name?.trim() || null;
      const requestedTargetKind: TargetRefKind = refName
        ? refName === "master"
          ? "latest_remote_master"
          : "branch"
        : "commit_sha";

      const missingProvenance: string[] = [];
      let provenanceCompleteness: ProvenanceCompleteness = "verified";
      if (targetDirty && (!snapshotSha || snapshotSha === "unknown")) {
        missingProvenance.push("source_snapshot_sha256");
        provenanceCompleteness = "incomplete_snapshot";
      } else if (
        (version.evidence_tier === "runtime_api" || version.evidence_tier === "runtime_solver") &&
        (!snapshotSha || snapshotSha === "unknown")
      ) {
        missingProvenance.push("build_identity.source_snapshot_sha256");
        provenanceCompleteness = "incomplete_snapshot";
      }

      // Enforce graduated evidence tier & verdict soundness on CI ingest (prevent cache poisoning!).
      const hasFailedCase = casesInput.some((c) => c.status === "failed" || c.status === "error");
      const ingestBuildCommit = input.build_identity?.git_commit?.trim().toLowerCase() ?? null;
      const ingestTargetExecId = input.target_execution_id?.trim() ?? null;
      const ingestBuildMismatch = Boolean(
        ingestBuildCommit &&
          ingestBuildCommit !== commitSha &&
          !(ingestBuildCommit.length >= 7 && commitSha.startsWith(ingestBuildCommit)),
      );
      let finalVerdict: Verdict = input.verdict;
      if (ingestBuildMismatch) {
        finalVerdict = "infra_error";
      } else if (finalVerdict === "passed" && hasFailedCase) {
        finalVerdict = "failed";
      } else if (
        finalVerdict === "passed" &&
        version.evidence_tier === "source_unit" &&
        casesInput.length === 0
      ) {
        finalVerdict = "incomplete";
      } else if (
        finalVerdict === "passed" &&
        (version.evidence_tier === "runtime_api" || version.evidence_tier === "runtime_solver")
      ) {
        if (!ingestBuildCommit || !builtAt) {
          missingProvenance.push("build_identity");
          provenanceCompleteness = "incomplete_snapshot";
          finalVerdict = "incomplete";
        }
        if (version.evidence_tier === "runtime_solver") {
          if (!ingestTargetExecId || ingestTargetExecId.startsWith("exec_")) {
            missingProvenance.push("target_execution_id");
            finalVerdict = "incomplete";
          }
          if (!resolvedLane) {
            missingProvenance.push("resolved_lane");
            finalVerdict = "incomplete";
          } else if (
            version.requested_lane &&
            version.requested_lane !== "auto" &&
            resolvedLane !== version.requested_lane
          ) {
            finalVerdict = "failed";
          }
        }
      }

      const now = nowIso();
      const startedAt = input.started_at?.trim() || now;
      const finishedAt = input.finished_at?.trim() || now;
      const labRunId = `run_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      const attemptId = `att_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      const canPopulateCache =
        !targetDirty &&
        !ingestBuildMismatch &&
        (finalVerdict === "passed" || finalVerdict === "failed") &&
        (version.execution_adapter === "external_ci" || version.evidence_tier === "source_unit");
      const validationKey = canPopulateCache
        ? computeValidationKey({
            commitSha,
            targetDirty: false,
            scenarioId: scenario.scenario_id,
            packageSha256: version.package_sha256,
            requestedProfile: profile,
            environmentId: env.environment_id,
            requestedLane: resolvedLane,
          })
        : null;

      this.db
        .prepare(
          `INSERT INTO lab_runs (
            lab_run_id, trigger_source, scenario_id, version_id, mode, ui_scope,
            environment_id, requested_profile, target_checkout, target_commit,
            requested_commit_sha, executed_commit_sha, commit_mismatch,
            requested_target_kind, requested_ref, requested_node_id, requested_lane,
            executed_commit_date, executed_worktree_state, executed_source_snapshot_sha256,
            executed_built_at_utc, executed_product_version, resolved_lane,
            provenance_completeness, missing_provenance_fields_json,
            external_source, external_run_id, external_run_attempt, external_job_id,
            external_job_url, external_pr_number, ingest_idempotency_key,
            target_dirty, validation_key, machine_id, triggered_by_user_id,
            provision_mode, status, verdict, idempotency_key,
            request_payload_hash, requested_by, cancel_requested_at, created_at, updated_at
          ) VALUES (?, 'ci', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, 'none', ?, ?, NULL, ?, ?, NULL, ?, ?)`,
        )
        .run(
          labRunId,
          scenario.scenario_id,
          version.version_id,
          version.mode,
          version.ui_scope,
          env.environment_id,
          profile,
          refName,
          commitSha,
          commitSha,
          commitSha,
          requestedTargetKind,
          refName,
          resolvedLane ?? version.requested_lane,
          input.commit_date ?? null,
          worktreeState,
          snapshotSha,
          builtAt,
          productVersion,
          resolvedLane,
          provenanceCompleteness,
          JSON.stringify(missingProvenance),
          provider,
          externalRunId,
          externalRunAttempt,
          input.external_job_id ?? null,
          input.external_job_url ?? null,
          input.external_pr_number ?? null,
          ingestKey,
          targetDirty ? 1 : 0,
          validationKey,
          input.machine_id?.trim() || env.environment_id,
          finalVerdict === "cancelled" ? "cancelled" : "completed",
          finalVerdict,
          payloadHash,
          input.requested_by?.trim() || "github-actions",
          finishedAt,
          now,
        );

      this.db
        .prepare(
          `INSERT INTO run_attempts (
            attempt_id, lab_run_id, attempt_number, scenario_id, version_id,
            mode, ui_scope, environment_id, requested_profile, resolved_profile,
            target_checkout, target_commit, requested_commit_sha, executed_commit_sha, commit_mismatch,
            requested_target_kind, requested_ref, requested_node_id, requested_lane,
            executed_commit_date, executed_worktree_state, executed_source_snapshot_sha256,
            executed_built_at_utc, executed_product_version, resolved_lane,
            provenance_completeness, missing_provenance_fields_json,
            external_source, external_run_id, external_run_attempt, external_job_id,
            external_job_url, external_pr_number,
            target_dirty, provision_mode, target_execution_id,
            status, verdict, wait_reason, lease_generation,
            queued_at, started_at, finished_at, solver_duration_ms, created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'none', ?, ?, ?, NULL, 0, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          attemptId,
          labRunId,
          externalRunAttempt,
          scenario.scenario_id,
          version.version_id,
          version.mode,
          version.ui_scope,
          env.environment_id,
          profile,
          profile,
          refName,
          commitSha,
          commitSha,
          commitSha,
          requestedTargetKind,
          refName,
          resolvedLane ?? version.requested_lane,
          input.commit_date ?? null,
          worktreeState,
          snapshotSha,
          builtAt,
          productVersion,
          resolvedLane,
          provenanceCompleteness,
          JSON.stringify(missingProvenance),
          provider,
          externalRunId,
          externalRunAttempt,
          input.external_job_id ?? null,
          input.external_job_url ?? null,
          input.external_pr_number ?? null,
          targetDirty ? 1 : 0,
          input.target_execution_id ?? null,
          finalVerdict === "cancelled"
            ? "cancelled"
            : finalVerdict === "passed"
              ? "completed"
              : "failed",
          finalVerdict,
          startedAt,
          startedAt,
          finishedAt,
          typeof input.duration_ms === "number" && Number.isFinite(input.duration_ms)
            ? Math.round(input.duration_ms)
            : null,
          finishedAt,
          now,
        );

      if (casesInput.length > 0) {
        const caseStmt = this.db.prepare(
          `INSERT INTO attempt_test_cases (
            case_id, attempt_id, name, suite_name, status, duration_ms, message, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
        );
        for (const item of casesInput) {
          caseStmt.run(
            `tc_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
            attemptId,
            (item.name || "unnamed_case").trim(),
            item.suite_name?.trim() || jobName,
            item.status === "passed" ||
            item.status === "failed" ||
            item.status === "skipped" ||
            item.status === "error"
              ? item.status
              : "error",
            typeof item.duration_ms === "number" && Number.isFinite(item.duration_ms)
              ? item.duration_ms
              : null,
            item.message?.trim() ? item.message.trim().slice(0, 4000) : null,
            finishedAt,
          );
        }
      }

      this.appendEventInternal({
        lab_run_id: labRunId,
        attempt_id: attemptId,
        level: finalVerdict === "passed" ? "info" : "warn",
        source: "portal",
        event_type: "ci.ingested",
        message:
          input.summary?.trim() ||
          `Zaimportowano wynik ${provider} (${jobName}, run #${externalRunId} próba #${externalRunAttempt}) dla ${commitSha.slice(0, 8)} → ${finalVerdict}.`,
        payload: {
          provider,
          repo,
          external_run_id: externalRunId,
          external_run_attempt: externalRunAttempt,
          external_job_url: input.external_job_url ?? null,
          cases_count: casesInput.length,
        },
      });

      return { labRunId, deduplicated: false };
    });

    const run = this.getRun(outcome.labRunId)!;
    if (!outcome.deduplicated) {
      this.emitStream("run.updated", { run }, { lab_run_id: run.lab_run_id });
    }
    return {
      run,
      deduplicated: outcome.deduplicated,
      ingest_idempotency_key: ingestKey,
    };
  }

  // ── FullMagValid v3: Numeric Metric Indexing, MuMax3 Oracle Cache, Campaigns, Convergence & Trends ──

  private indexAttemptNumericMetricsInternal(params: {
    attemptId: string;
    labRunId: string;
    scenarioId: string;
    versionId: string;
    campaignId: string | null;
    requestedSpec: SolverExecutionSpec | null;
    resolvedSpec: ResolvedSolverSpec | null;
    commitSha: string | null;
    commitDate: string | null;
    refName: string | null;
    isDirty: boolean;
    verdict: Verdict | null;
    durationMs: number | null;
    vramPeakBytes: number | null;
    ramPeakBytes: number | null;
    gpuLabel: string | null;
    nodeId?: string | null;
    gpuUuid?: string | null;
    gpuModel?: string | null;
    evidence: readonly AttemptEvidenceRecord[];
    uploadedArtifacts: readonly AttemptArtifactRecord[];
    now: string;
  }): void {
    const engine: SolverEngineKind =
      params.resolvedSpec?.engine ?? params.requestedSpec?.engine ?? "fullmag";
    const discretization: SolverDiscretization | null =
      params.resolvedSpec?.discretization ?? params.requestedSpec?.discretization ?? null;
    const device: SolverDevice =
      params.resolvedSpec?.device ??
      params.requestedSpec?.device ??
      ((params.vramPeakBytes ?? 0) > 0 || Boolean(params.gpuUuid || params.gpuModel || params.gpuLabel)
        ? "gpu"
        : "cpu");
    const precision: SolverPrecision =
      params.resolvedSpec?.precision ?? params.requestedSpec?.precision ?? "double";
    const variantLabel =
      params.requestedSpec?.label ??
      (engine === "mumax3"
        ? "MuMax3 Oracle (CUDA FP32)"
        : `${(discretization ?? "fdm").toUpperCase()} ${device.toUpperCase()} ${precision === "single" ? "FP32" : "FP64"}`);
    const sweepParamName = params.requestedSpec?.sweep_param_name ?? null;
    const sweepParamNumeric =
      typeof params.requestedSpec?.sweep_param_numeric === "number" &&
      Number.isFinite(params.requestedSpec.sweep_param_numeric)
        ? params.requestedSpec.sweep_param_numeric
        : null;

    const insertStmt = this.db.prepare(
      `INSERT OR REPLACE INTO attempt_numeric_metrics (
        metric_id, attempt_id, lab_run_id, scenario_id, version_id, campaign_id,
        metric_key, unit, actual_value, expected_value, abs_error, rel_error,
        tolerance_budget_pct, solver_engine, discretization, device, precision,
        variant_label, sweep_param_name, sweep_param_numeric, commit_sha,
        commit_date, ref_name, is_dirty, verdict, duration_ms, vram_peak_bytes,
        ram_peak_bytes, gpu_label, node_id, gpu_uuid, gpu_model, created_at
      ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    );

    const recordedKeys = new Set<string>();

    const recordMetric = (item: {
      metricKey: string;
      unit: string;
      actualValue: number;
      expectedValue: number | null;
      absError: number | null;
      relError: number | null;
      toleranceBudgetPct: number | null;
    }): void => {
      if (!Number.isFinite(item.actualValue)) return;
      recordedKeys.add(item.metricKey);
      insertStmt.run(
        `met_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
        params.attemptId,
        params.labRunId,
        params.scenarioId,
        params.versionId,
        params.campaignId,
        item.metricKey,
        item.unit || "1",
        item.actualValue,
        item.expectedValue,
        item.absError,
        item.relError,
        item.toleranceBudgetPct,
        engine,
        discretization,
        device,
        precision,
        variantLabel,
        sweepParamName,
        sweepParamNumeric,
        params.commitSha,
        params.commitDate,
        params.refName,
        params.isDirty ? 1 : 0,
        params.verdict,
        params.durationMs,
        params.vramPeakBytes,
        params.ramPeakBytes,
        params.gpuLabel,
        params.nodeId ?? null,
        params.gpuUuid ?? null,
        params.gpuModel ?? null,
        params.now,
      );
    };

    for (const ev of params.evidence) {
      if (ev.kind !== "numeric.close" && ev.kind !== "parity.close") continue;
      const obs = ev.observed as Record<string, unknown> | null;
      const exp = ev.expected as Record<string, unknown> | null;
      const dev = ev.deviation as Record<string, unknown> | null;
      // Keep the measured component and the reference at the same index as
      // the verifier's worst deviation. Never pair it with the last sample.
      const index = typeof dev?.worst_index === "number" ? dev.worst_index : null;
      const component = (value: unknown) => {
        const scalar = Array.isArray(value) && index !== null ? value[index] : value;
        return typeof scalar === "number" && Number.isFinite(scalar) ? scalar : null;
      };
      const actualVal = component(obs?.value);
      if (actualVal === null) continue;
      const expectedVal = component(exp?.value);
      const maxDev = typeof dev?.max_deviation === "number" && Number.isFinite(dev.max_deviation)
        ? dev.max_deviation : null;
      const allowedTol =
        typeof dev?.allowed_tolerance === "number" &&
        Number.isFinite(dev.allowed_tolerance) &&
        dev.allowed_tolerance > 0
          ? dev.allowed_tolerance
          : null;
      const relErr =
        maxDev !== null && expectedVal !== null && expectedVal !== 0
          ? maxDev / Math.abs(expectedVal)
          : null;
      const budgetPct =
        maxDev !== null && allowedTol !== null ? (maxDev / allowedTol) * 100 : null;
      const metricKey =
        typeof obs?.field === "string" && obs.field.trim().length > 0
          ? obs.field.trim()
          : ev.assertion_id;
      const unit =
        typeof obs?.unit === "string" && obs.unit.trim().length > 0
          ? obs.unit.trim()
          : typeof exp?.unit === "string" && exp.unit.trim().length > 0
            ? exp.unit.trim()
            : "1";
      recordMetric({
        metricKey,
        unit,
        actualValue: actualVal,
        expectedValue: expectedVal,
        absError: maxDev,
        relError: relErr,
        toleranceBudgetPct: budgetPct,
      });
    }

    // Also scan uploaded observables.json / result_summary.json for scalar numbers.
    const candidateArtifacts = params.uploadedArtifacts.filter((a) => {
      const lower = a.relative_path.toLowerCase();
      return (
        lower === "observables.json" ||
        lower === "output/observables.json" ||
        lower === "result_summary.json" ||
        lower === "output/result_summary.json"
      );
    });
    for (const art of candidateArtifacts) {
      const file = this.readAttemptArtifactFile(params.attemptId, art.relative_path);
      if (!file) continue;
      let parsed: unknown;
      try {
        parsed = JSON.parse(file.content.toString("utf8"));
      } catch {
        continue;
      }
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) continue;
      const rootObj = parsed as Record<string, unknown>;
      const nested =
        rootObj.observables && typeof rootObj.observables === "object" && !Array.isArray(rootObj.observables)
          ? (rootObj.observables as Record<string, unknown>)
          : rootObj;
      const payload = nested === rootObj ? rootObj : { ...rootObj, ...nested };
      for (const key of Object.keys(nested)) {
        if (recordedKeys.has(key)) continue;
        const field = extractNumericPayloadField(payload, key);
        if (typeof field?.value !== "number" || !Number.isFinite(field.value)) continue;
        const energy = /^(?:E[12]_[01]|dE[01]|e_(?:total|ani|anis|ex|ex_exact|demag|ext|drive|dmi)_final)$/.test(key);
        const defaultUnit = energy ? "J" : key === "dx_nm" || key === "h_nm" ? "nm" : "1";
        recordMetric({
          metricKey: key,
          unit: field.unit ?? defaultUnit,
          actualValue: field.value,
          expectedValue: null,
          absError: null,
          relError: null,
          toleranceBudgetPct: null,
        });
      }
    }
  }

  lookupOracleCache(params: LookupOracleCacheParams):
    | (OracleCacheRow & {
        readonly payload: Record<string, unknown>;
        readonly observables: Record<string, number>;
        readonly artifact: { readonly path: string; readonly sha256: string };
      })
    | null;
  lookupOracleCache(
    scriptSha: string,
    requiredFields?: readonly string[],
    excludeRunId?: string | null,
  ):
    | (OracleCacheRow & {
        readonly payload: Record<string, unknown>;
        readonly observables: Record<string, number>;
        readonly artifact: { readonly path: string; readonly sha256: string };
      })
    | null;
  lookupOracleCache(
    scriptShaOrParams: string | LookupOracleCacheParams,
    requiredFieldsArg: readonly string[] = [],
    excludeRunIdArg: string | null = null,
  ) {
    const isObjectArg =
      typeof scriptShaOrParams === "object" && scriptShaOrParams !== null;
    const scriptSha = isObjectArg ? scriptShaOrParams.scriptSha256 : scriptShaOrParams;
    const oracleVersion =
      isObjectArg && scriptShaOrParams.oracleVersion !== undefined
        ? scriptShaOrParams.oracleVersion
        : null;
    const gpuArch =
      isObjectArg && scriptShaOrParams.gpuArch !== undefined
        ? scriptShaOrParams.gpuArch
        : null;
    const rawEpilogueVersion = isObjectArg
      ? scriptShaOrParams.epilogueVersion === undefined
        ? CANONICAL_MUMAX3_EPILOGUE_VERSION
        : scriptShaOrParams.epilogueVersion
      : CANONICAL_MUMAX3_EPILOGUE_VERSION;
    const requiredFields = isObjectArg
      ? (scriptShaOrParams.requiredFields ?? [])
      : requiredFieldsArg;
    const excludeRunId = isObjectArg
      ? (scriptShaOrParams.excludeRunId ?? null)
      : excludeRunIdArg;

    if (typeof scriptSha !== "string" || !scriptSha.trim()) {
      return null;
    }
    if (oracleVersion !== null && !oracleVersion.trim()) {
      return null;
    }
    if (rawEpilogueVersion !== null && !rawEpilogueVersion.trim()) {
      return null;
    }
    const epilogueVersion =
      rawEpilogueVersion === null ? null : normalizeOracleEpilogueVersion(rawEpilogueVersion);
    const normalizedGpuArch =
      typeof gpuArch === "string" && gpuArch.trim().length > 0 ? gpuArch.trim() : null;

    const rows = this.db
      .prepare(
        `SELECT c.oracle_cache_key, c.lab_run_id, c.attempt_id, c.oracle_version, c.gpu_arch,
                c.epilogue_version, c.observables_json, c.series_json,
                c.observables_path, c.observables_sha256,
                c.series_path, c.series_sha256,
                c.ovf_path, c.ovf_sha256,
                c.created_at, a.status, a.verdict
           FROM oracle_result_cache c
           JOIN run_attempts a ON a.attempt_id = c.attempt_id AND a.lab_run_id = c.lab_run_id
          WHERE c.script_sha256 = ?
            AND (? IS NULL OR c.oracle_version = ?)
            AND (? IS NULL OR (CASE WHEN c.epilogue_version = 'ovf_epilogue_v2' THEN 'fmv-epilogue-v2' ELSE c.epilogue_version END) = ?)
            AND (? IS NULL OR c.gpu_arch = ?)
            AND (? IS NULL OR c.lab_run_id != ?)
            AND TRIM(c.observables_json) NOT IN ('{}', '')
            AND ${eligibleOracleAttemptSql}
          ORDER BY c.created_at DESC, c.attempt_id DESC`,
      )
      .all(
        scriptSha.trim(),
        oracleVersion,
        oracleVersion,
        epilogueVersion,
        epilogueVersion,
        normalizedGpuArch,
        normalizedGpuArch,
        excludeRunId,
        excludeRunId,
      ) as unknown as OracleCacheRow[];

    const artifactsRoot = path.resolve(this.artifactsDir);
    const readAndVerifyTrackedDiskFile = (
      relPath: string | null | undefined,
      expectedSha: string | null | undefined,
    ): { readonly content: Buffer; readonly sha256: string; readonly safeRel: string } | null => {
      if (!relPath || !expectedSha) {
        return null;
      }
      try {
        const safeRel = sanitizeRelativePath(relPath, "relative_path");
        const fullPath = path.resolve(artifactsRoot, safeRel);
        if (!fullPath.startsWith(`${artifactsRoot}${path.sep}`) || !existsSync(fullPath)) {
          return null;
        }
        const st = lstatSync(fullPath);
        if (st.isSymbolicLink() || !st.isFile()) {
          return null;
        }
        const content = readFileSync(fullPath);
        const sha256 = sha256Buffer(content);
        if (sha256 !== expectedSha) {
          return null;
        }
        return { content, sha256, safeRel };
      } catch {
        return null;
      }
    };

    const deleteStaleRow = (cacheKey: string) => {
      if (!cacheKey) return;
      this.db
        .prepare("DELETE FROM oracle_result_cache WHERE oracle_cache_key = ?")
        .run(cacheKey);
      if (/^[a-zA-Z0-9._-]+$/.test(cacheKey) && cacheKey !== "." && cacheKey !== "..") {
        try {
          const oracleCacheRoot = path.resolve(artifactsRoot, "oracle-cache");
          const cacheEntryDir = path.resolve(oracleCacheRoot, cacheKey);
          if (
            cacheEntryDir.startsWith(`${oracleCacheRoot}${path.sep}`) &&
            existsSync(cacheEntryDir)
          ) {
            rmSync(cacheEntryDir, { recursive: true, force: true });
          }
        } catch {
          // Best-effort cleanup of orphaned cache directory.
        }
      }
    };

    const workerArtifactMetaStmt = this.db.prepare(
      `SELECT 1 FROM attempt_artifacts
        WHERE attempt_id = ? AND relative_path = ? AND producer = 'worker' AND sha256 = ?`,
    );

    for (const row of rows) {
      const isPre013Row =
        (row.observables_path === null || row.observables_path === undefined) &&
        (row.observables_sha256 === null || row.observables_sha256 === undefined);

      let obsArtifactMeta: { readonly path: string; readonly sha256: string } | null = null;
      if (!isPre013Row) {
        const verifiedObs = readAndVerifyTrackedDiskFile(
          row.observables_path,
          row.observables_sha256,
        );
        if (verifiedObs && verifiedObs.content.toString("utf8") === row.observables_json) {
          const attemptPrefix = `attempts/${row.attempt_id}/`;
          const relInsideAttempt = verifiedObs.safeRel.startsWith(attemptPrefix)
            ? verifiedObs.safeRel.slice(attemptPrefix.length)
            : path.posix.basename(verifiedObs.safeRel);
          const metaOk = workerArtifactMetaStmt.get(
            row.attempt_id,
            relInsideAttempt,
            verifiedObs.sha256,
          );
          if (metaOk) {
            obsArtifactMeta = { path: relInsideAttempt, sha256: verifiedObs.sha256 };
          }
        }
      } else {
        const legacyObs = this.readOracleObservables(row.attempt_id, row.observables_json);
        if (legacyObs) {
          obsArtifactMeta = {
            path: legacyObs.record.relative_path,
            sha256: legacyObs.record.sha256,
          };
        }
      }

      if (!obsArtifactMeta) {
        deleteStaleRow(row.oracle_cache_key);
        continue;
      }

      const hasTrackedSeriesCols =
        (row.series_path !== null && row.series_path !== undefined) ||
        (row.series_sha256 !== null && row.series_sha256 !== undefined);
      let seriesOk = true;
      if (hasTrackedSeriesCols) {
        seriesOk =
          readAndVerifyTrackedDiskFile(row.series_path, row.series_sha256) !== null;
      } else if (
        typeof row.series_json === "string" &&
        row.series_json.trim().startsWith('{"__disk_ref_v1":')
      ) {
        seriesOk = this.resolveOracleSeriesColumn(row.series_json) !== null;
      }

      const hasTrackedOvfCols =
        (row.ovf_path !== null && row.ovf_path !== undefined) ||
        (row.ovf_sha256 !== null && row.ovf_sha256 !== undefined);
      let ovfOk = true;
      if (hasTrackedOvfCols) {
        ovfOk = readAndVerifyTrackedDiskFile(row.ovf_path, row.ovf_sha256) !== null;
      }

      // Legacy fallback strictly for pre-013 rows lacking explicit series_path / ovf_path columns
      if (isPre013Row && seriesOk && ovfOk) {
        const trackedAttemptArts = this.db
          .prepare(
            `SELECT relative_path, sha256
               FROM attempt_artifacts
              WHERE attempt_id = ?
                AND producer = 'worker'
                AND LOWER(relative_path) IN ('series.json', 'output/series.json', 'final_m.ovf', 'output/final_m.ovf')`,
          )
          .all(row.attempt_id) as Array<{ relative_path: string; sha256: string }>;
        for (const art of trackedAttemptArts) {
          const lower = art.relative_path.toLowerCase();
          if (lower.endsWith("series.json") && typeof row.series_json === "string" && row.series_json.trim().startsWith('{"__disk_ref_v1":')) {
            continue;
          }
          const diskArt = this.readAttemptArtifactFile(row.attempt_id, art.relative_path);
          const intact =
            diskArt !== null && sha256Buffer(diskArt.content) === art.sha256;
          if (lower.endsWith("series.json") && !intact) {
            seriesOk = false;
          }
          if (lower.endsWith("final_m.ovf") && !intact) {
            ovfOk = false;
          }
        }
      }

      if (!seriesOk || !ovfOk) {
        deleteStaleRow(row.oracle_cache_key);
        continue;
      }

      const payload = parseOraclePayload(row.observables_json);
      if (!payload) {
        deleteStaleRow(row.oracle_cache_key);
        continue;
      }
      const observables = scalarOracleObservations(payload);
      if (!Object.keys(observables).length) {
        deleteStaleRow(row.oracle_cache_key);
        continue;
      }
      if (!requiredFields.every((key) => Object.hasOwn(observables, key))) {
        continue;
      }
      return {
        ...row,
        payload,
        observables,
        artifact: obsArtifactMeta,
      };
    }
    return null;
  }

  private readOracleObservables(attemptId: string, cachedBytes?: string) {
    for (const relativePath of ["observables.json", "output/observables.json"]) {
      const file = this.readAttemptArtifactFile(attemptId, relativePath);
      if (file?.record.producer === "worker" && sha256Buffer(file.content) === file.record.sha256 &&
          (cachedBytes === undefined || file.content.toString("utf8") === cachedBytes)) return file;
    }
    return null;
  }

  private recordOracleCacheInternal(params: {
    attemptId: string;
    labRunId: string;
    versionId: string;
    requestedSpec: SolverExecutionSpec | null;
    resolvedSpec: ResolvedSolverSpec | null;
    uploadedArtifacts: readonly AttemptArtifactRecord[];
    now: string;
  }): void {
    let scriptSha =
      params.resolvedSpec?.script_sha256 ??
      params.requestedSpec?.effective_script_sha256 ??
      null;
    if (!scriptSha) {
      const scriptPath = params.requestedSpec?.script_path || "reference.mx3";
      try {
        const pkgFile = this.readVersionPackageFile(params.versionId, scriptPath);
        if (pkgFile) scriptSha = pkgFile.sha256;
      } catch {
        scriptSha = null;
      }
    }
    if (!scriptSha) return;

    const observablesFile = this.readOracleObservables(params.attemptId);
    if (!observablesFile) return;
    const observablesJson = observablesFile.content.toString("utf8");
    const observablesRelPath = path.posix.join(
      "attempts",
      params.attemptId,
      observablesFile.record.relative_path.replace(/\\/g, "/"),
    );
    const observablesSha256 = sha256Buffer(observablesFile.content);

    let seriesBuffer: Buffer | null = null;
    let ovfRelPath: string | null = null;
    let ovfSha256: string | null = null;
    let parsedExec: {
      oracle_capture_version?: string;
      epilogue_version?: string;
      gpu_arch?: string;
      oracle_version?: string;
    } | null = null;

    for (const art of params.uploadedArtifacts) {
      const lower = art.relative_path.toLowerCase();
      if (lower === "series.json" || lower === "output/series.json") {
        const file = this.readAttemptArtifactFile(params.attemptId, art.relative_path);
        if (file && file.record.producer === "worker" && sha256Buffer(file.content) === file.record.sha256) {
          seriesBuffer = file.content;
        }
      } else if (lower === "final_m.ovf" || lower === "output/final_m.ovf") {
        const file = this.readAttemptArtifactFile(params.attemptId, art.relative_path);
        if (file && file.record.producer === "worker" && sha256Buffer(file.content) === file.record.sha256) {
          ovfRelPath = path.posix.join(
            "attempts",
            params.attemptId,
            file.record.relative_path.replace(/\\/g, "/"),
          );
          ovfSha256 = sha256Buffer(file.content);
        }
      } else if (lower === "oracle_execution.json" || lower === "output/oracle_execution.json") {
        const file = this.readAttemptArtifactFile(params.attemptId, art.relative_path);
        if (file) {
          parsedExec = parseJsonObjectSafe<{
            oracle_capture_version?: string;
            epilogue_version?: string;
            gpu_arch?: string;
            oracle_version?: string;
          }>(file.content.toString("utf8"));
        }
      }
    }

    const oracleVersion =
      params.resolvedSpec?.oracle_version?.trim() ||
      parsedExec?.oracle_version?.trim() ||
      "mumax3-unknown";
    const gpuArch =
      params.resolvedSpec?.gpu_arch?.trim() ||
      parsedExec?.gpu_arch?.trim() ||
      params.resolvedSpec?.gpu_name?.trim() ||
      "cuda-unknown";
    const epilogueVersion =
      normalizeOracleEpilogueVersion(params.resolvedSpec?.epilogue_version) ??
      normalizeOracleEpilogueVersion(parsedExec?.epilogue_version) ??
      normalizeOracleEpilogueVersion(parsedExec?.oracle_capture_version) ??
      CANONICAL_MUMAX3_EPILOGUE_VERSION;

    // Never poison oracle_result_cache with an empty observables payload.
    const parsedObs = parseOraclePayload(observablesJson);
    if (!parsedObs || !Object.keys(scalarOracleObservations(parsedObs)).length) {
      return;
    }

    const cacheKey = sha256Json({
      script_sha256: scriptSha,
      oracle_version: oracleVersion,
      gpu_arch: gpuArch,
      epilogue_version: epilogueVersion,
    });

    let seriesColumnValue: string | null = null;
    let seriesRelPath: string | null = null;
    let seriesSha256: string | null = null;
    if (seriesBuffer !== null) {
      const oracleCacheRoot = path.resolve(this.artifactsDir, "oracle-cache");
      const relSeriesPath = `oracle-cache/${cacheKey}/series.json`;
      const targetSeriesPath = path.resolve(this.artifactsDir, relSeriesPath);
      if (!targetSeriesPath.startsWith(`${oracleCacheRoot}${path.sep}`)) {
        throw new ValidationError("Ścieżka cache'u wyroczni wychodzi poza katalog oracle-cache.");
      }
      mkdirSync(path.dirname(targetSeriesPath), { recursive: true });
      const tmpSeriesPath = `${targetSeriesPath}.tmp-${randomBytes(4).toString("hex")}`;
      writeFileSync(tmpSeriesPath, seriesBuffer);
      renameSync(tmpSeriesPath, targetSeriesPath);
      seriesRelPath = relSeriesPath;
      seriesSha256 = sha256Buffer(seriesBuffer);
      seriesColumnValue = JSON.stringify({
        __disk_ref_v1: true,
        relative_path: relSeriesPath,
        sha256: seriesSha256,
        size_bytes: seriesBuffer.length,
      });
    }

    this.db
      .prepare(
        `INSERT OR REPLACE INTO oracle_result_cache (
          oracle_cache_key, script_sha256, oracle_version, gpu_arch, epilogue_version,
          lab_run_id, attempt_id, observables_json, series_json,
          observables_path, observables_sha256, series_path, series_sha256,
          ovf_path, ovf_sha256, created_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        cacheKey,
        scriptSha,
        oracleVersion,
        gpuArch,
        epilogueVersion,
        params.labRunId,
        params.attemptId,
        observablesJson,
        seriesColumnValue,
        observablesRelPath,
        observablesSha256,
        seriesRelPath,
        seriesSha256,
        ovfRelPath,
        ovfSha256,
        params.now,
      );
  }

  private resolveOracleSeriesColumn(seriesJsonCol: string | null): string | null {
    if (typeof seriesJsonCol !== "string" || !seriesJsonCol.trim()) {
      return null;
    }
    const trimmed = seriesJsonCol.trim();
    if (trimmed.startsWith('{"__disk_ref_v1":')) {
      try {
        const parsed = parseJsonObjectSafe<{
          __disk_ref_v1?: boolean;
          relative_path?: string;
          sha256?: string;
        }>(trimmed);
        if (
          parsed?.__disk_ref_v1 !== true ||
          typeof parsed.relative_path !== "string" ||
          typeof parsed.sha256 !== "string"
        ) {
          return null;
        }
        const safeRel = sanitizeRelativePath(parsed.relative_path, "relative_path");
        const oracleCacheRoot = path.resolve(this.artifactsDir, "oracle-cache");
        const fullPath = path.resolve(this.artifactsDir, safeRel);
        if (!fullPath.startsWith(`${oracleCacheRoot}${path.sep}`) || !existsSync(fullPath)) {
          return null;
        }
        const bytes = readFileSync(fullPath);
        if (sha256Buffer(bytes) !== parsed.sha256) {
          return null;
        }
        return bytes.toString("utf8");
      } catch {
        return null;
      }
    }
    // Backward-compatible fallback for older inline series_json rows
    return seriesJsonCol;
  }

  readOracleCacheSeries(oracleCacheKey: string): string | null {
    const trimmedKey = typeof oracleCacheKey === "string" ? oracleCacheKey.trim() : "";
    if (!trimmedKey) return null;
    const row = this.db
      .prepare("SELECT series_json FROM oracle_result_cache WHERE oracle_cache_key = ?")
      .get(trimmedKey) as { series_json: string | null } | undefined;
    if (!row) return null;
    return this.resolveOracleSeriesColumn(row.series_json);
  }

  private getCampaignMembershipInternal(campaignId: string): {
    readonly runIds: readonly string[];
    readonly baselineRunId: string | null;
    readonly versionId: string | null;
  } {
    const campRow = this.db
      .prepare(
        "SELECT run_ids_json, baseline_run_id, version_id FROM comparison_campaigns WHERE campaign_id = ?",
      )
      .get(campaignId) as
      | { run_ids_json: string; baseline_run_id: string | null; version_id: string }
      | undefined;
    const idSet = new Set<string>();
    if (campRow) {
      try {
        const parsed = JSON.parse(campRow.run_ids_json) as unknown;
        if (Array.isArray(parsed)) {
          for (const id of parsed) {
            if (typeof id === "string" && id.trim()) idSet.add(id.trim());
          }
        }
      } catch {
        // Ignore malformed run_ids_json
      }
      if (campRow.baseline_run_id) {
        idSet.add(campRow.baseline_run_id);
      }
    }
    const directRows = this.db
      .prepare("SELECT lab_run_id FROM lab_runs WHERE campaign_id = ?")
      .all(campaignId) as Array<{ lab_run_id: string }>;
    for (const r of directRows) {
      idSet.add(r.lab_run_id);
    }
    return {
      runIds: Array.from(idSet),
      baselineRunId: campRow?.baseline_run_id ?? null,
      versionId: campRow?.version_id ?? null,
    };
  }

  private findCampaignIdsReferencingRunInternal(labRunId: string): string[] {
    const ids = new Set<string>();
    const direct = this.db
      .prepare("SELECT campaign_id FROM lab_runs WHERE lab_run_id = ?")
      .get(labRunId) as { campaign_id: string | null } | undefined;
    if (direct?.campaign_id) {
      ids.add(direct.campaign_id);
    }
    const candidateRows = this.db
      .prepare(
        "SELECT campaign_id, run_ids_json, baseline_run_id FROM comparison_campaigns WHERE run_ids_json LIKE ? OR baseline_run_id = ?",
      )
      .all(`%${labRunId}%`, labRunId) as Array<{
      campaign_id: string;
      run_ids_json: string;
      baseline_run_id: string | null;
    }>;
    for (const row of candidateRows) {
      if (row.baseline_run_id === labRunId) {
        ids.add(row.campaign_id);
        continue;
      }
      try {
        const parsed = JSON.parse(row.run_ids_json) as unknown;
        if (Array.isArray(parsed) && parsed.includes(labRunId)) {
          ids.add(row.campaign_id);
        }
      } catch {
        // Ignore malformed JSON
      }
    }
    return Array.from(ids);
  }

  private isNonFinestCampaignSweepPointInternal(params: {
    readonly campaignId: string | null;
    readonly requestedSpec: SolverExecutionSpec | null;
    readonly solverEngine: string | null;
  }): boolean {
    if (!params.campaignId || !params.requestedSpec) return false;
    const curVal = params.requestedSpec.sweep_param_numeric;
    if (typeof curVal !== "number" || !Number.isFinite(curVal) || curVal <= 0) {
      return false;
    }
    const campRow = this.db
      .prepare(
        "SELECT plan_nodes_json, sweep_param_name, sweep_param_unit FROM comparison_campaigns WHERE campaign_id = ?",
      )
      .get(params.campaignId) as
      | {
          plan_nodes_json: string;
          sweep_param_name: string | null;
          sweep_param_unit: string | null;
        }
      | undefined;
    if (!campRow || !campRow.plan_nodes_json.trim()) return false;
    let planNodes: CampaignDagNodeRecord[];
    try {
      const parsed = JSON.parse(campRow.plan_nodes_json) as unknown;
      if (!Array.isArray(parsed)) return false;
      planNodes = parsed as CampaignDagNodeRecord[];
    } catch {
      return false;
    }
    const sweepName =
      params.requestedSpec.sweep_param_name?.trim() || campRow.sweep_param_name?.trim() || "";
    const sweepUnit =
      params.requestedSpec.sweep_param_unit?.trim() || campRow.sweep_param_unit?.trim() || "";
    const inverse = isInverseGridSweepParam(sweepName, sweepUnit);
    const step = (v: number) => (inverse ? 1 / v : v);
    const curStep = step(curVal);
    const curVariantId = params.requestedSpec.variant_id?.trim() || null;
    const isMumax =
      params.solverEngine === "mumax3" || params.requestedSpec.engine === "mumax3";

    for (const node of planNodes) {
      if (node.kind === "root" || node.kind === "aggregation") continue;
      if (node.execution_status === "unsupported_combination") continue;
      const nodeVariantId = node.spec?.variant_id?.trim() || null;
      const sameVariant = curVariantId
        ? nodeVariantId === curVariantId
        : isMumax
          ? node.spec?.engine === "mumax3"
          : node.spec?.engine !== "mumax3";
      if (!sameVariant) continue;
      const plannedNum = node.spec?.sweep_param_numeric;
      if (
        typeof plannedNum === "number" &&
        Number.isFinite(plannedNum) &&
        plannedNum > 0 &&
        step(plannedNum) < curStep - 1e-18
      ) {
        return true;
      }
    }
    return false;
  }

  private isBaselineRunForSourceInternal(params: {
    readonly baselineSource: PhysicsBaselineSource;
    readonly baselineVariantId: string | null;
    readonly labRunId: string;
    readonly solverEngine: string | null;
    readonly requestedSpec: SolverExecutionSpec | null;
    readonly campaignBaselineRunId: string | null;
  }): boolean {
    if (params.baselineSource === "analytical") {
      return false;
    }
    if (params.baselineSource === "oracle_mumax3") {
      return params.solverEngine === "mumax3" || params.requestedSpec?.engine === "mumax3";
    }
    const targetVariantId = params.baselineVariantId?.trim() || null;
    const currentVariantId = params.requestedSpec?.variant_id?.trim() || null;
    if (params.baselineSource === "baseline_variant") {
      if (targetVariantId) {
        return currentVariantId === targetVariantId;
      }
      return (
        params.campaignBaselineRunId !== null && params.campaignBaselineRunId === params.labRunId
      );
    }
    return false;
  }

  private findEligibleCampaignBaselineAttemptInternal(params: {
    readonly campaignId: string;
    readonly currentLabRunId: string;
    readonly baselineSource: PhysicsBaselineSource;
    readonly baselineVariantId: string | null;
    readonly sweepParamValue: string | null;
    readonly sweepSpec: SolverExecutionSpec | null;
  }): {
    readonly attemptId: string;
    readonly labRunId: string;
    readonly solverEngine: string;
    readonly label: string;
  } | null {
    if (params.baselineSource === "analytical") return null;
    const membership = this.getCampaignMembershipInternal(params.campaignId);
    const candidateRunIds = membership.runIds.filter((id) => id !== params.currentLabRunId);
    if (candidateRunIds.length === 0) return null;

    const placeholders = candidateRunIds.map(() => "?").join(",");
    const rows = this.db
      .prepare(
        `SELECT a.attempt_id, a.lab_run_id, COALESCE(a.solver_engine, 'fullmag') AS solver_engine,
                a.requested_solver_spec_json, a.sweep_param_value
           FROM run_attempts a
           JOIN lab_runs r ON r.lab_run_id = a.lab_run_id
          WHERE a.lab_run_id IN (${placeholders})
            AND r.status = 'completed'
            AND a.attempt_number = (SELECT MAX(last.attempt_number) FROM run_attempts last WHERE last.lab_run_id = r.lab_run_id)
            AND ((a.solver_engine IS NOT 'mumax3' AND a.verdict = 'passed' AND ${eligibleMeasurementSql})
              OR (${eligibleOracleAttemptSql}))
          ORDER BY a.created_at ASC`,
      )
      .all(...candidateRunIds) as Array<{
      attempt_id: string;
      lab_run_id: string;
      solver_engine: string;
      requested_solver_spec_json: string | null;
      sweep_param_value: string | null;
    }>;

    const targetVariantId = params.baselineVariantId?.trim() || null;
    const matchingRows = rows.filter((row) => {
      const spec = parseJsonObjectSafe<SolverExecutionSpec>(row.requested_solver_spec_json);
      const rowVariantId = spec?.variant_id?.trim() || null;
      const isMumax = row.solver_engine === "mumax3" || spec?.engine === "mumax3";
      if (params.baselineSource === "oracle_mumax3") {
        return row.solver_engine === "mumax3" || isMumax;
      }
      if (targetVariantId) {
        return rowVariantId === targetVariantId;
      }
      if (membership.baselineRunId) {
        return row.lab_run_id === membership.baselineRunId;
      }
      return isMumax;
    });
    if (matchingRows.length === 0) return null;

    const curSweepStr = params.sweepParamValue?.trim() || null;
    const curSweepNum = params.sweepSpec?.sweep_param_numeric ?? null;
    const matchesSweepPoint = (row: (typeof matchingRows)[number]): boolean => {
      const spec = parseJsonObjectSafe<SolverExecutionSpec>(row.requested_solver_spec_json);
      if (
        (spec?.sweep_param_name?.trim() || null) !==
          (params.sweepSpec?.sweep_param_name?.trim() || null) ||
        (spec?.sweep_param_unit?.trim() || null) !==
          (params.sweepSpec?.sweep_param_unit?.trim() || null)
      ) {
        return false;
      }
      const rowSweepNum =
        typeof spec?.sweep_param_numeric === "number" && Number.isFinite(spec.sweep_param_numeric)
          ? spec.sweep_param_numeric
          : null;
      if (curSweepNum !== null || rowSweepNum !== null) {
        return curSweepNum !== null && Number.isFinite(curSweepNum) && rowSweepNum === curSweepNum;
      }
      return curSweepStr !== null && curSweepStr === row.sweep_param_value?.trim();
    };
    const isSweepAgnostic = (row: (typeof matchingRows)[number]): boolean => {
      const spec = parseJsonObjectSafe<SolverExecutionSpec>(row.requested_solver_spec_json);
      const rowSweepNum =
        typeof spec?.sweep_param_numeric === "number" && Number.isFinite(spec.sweep_param_numeric)
          ? spec.sweep_param_numeric
          : null;
      return !row.sweep_param_value?.trim() && rowSweepNum === null;
    };

    const chosen =
      matchingRows.find(matchesSweepPoint) ?? matchingRows.find(isSweepAgnostic) ?? null;
    if (!chosen) return null;
    const chosenSpec = parseJsonObjectSafe<SolverExecutionSpec>(chosen.requested_solver_spec_json);
    const label =
      chosenSpec?.label?.trim() ||
      chosenSpec?.variant_id?.trim() ||
      (chosen.solver_engine === "mumax3" ? "MuMax3 Oracle (CUDA FP32)" : params.baselineSource);
    return {
      attemptId: chosen.attempt_id,
      labRunId: chosen.lab_run_id,
      solverEngine: chosen.solver_engine,
      label,
    };
  }

  private readCachedAttemptJsonArtifactInternal(
    targetAttemptId: string,
    declaredArtifactPath: string,
    options?: {
      readonly jsonCache?: Map<string, CachedJsonArtifactLoadResult>;
      readonly uploadedArtifacts?: readonly AttemptArtifactRecord[];
    },
  ): CachedJsonArtifactLoadResult {
    const cleaned = declaredArtifactPath
      .trim()
      .replace(/\\/g, "/")
      .replace(/^\.\//, "");
    const cacheKey = `${targetAttemptId}\0${cleaned.toLowerCase()}`;
    const cached = options?.jsonCache?.get(cacheKey);
    if (cached) return cached;

    const targetArtifacts = options?.uploadedArtifacts ?? this.listAttemptArtifacts(targetAttemptId);
    const byLower = new Map(targetArtifacts.map((a) => [a.relative_path.toLowerCase(), a]));
    const lower = cleaned.toLowerCase();
    const art =
      byLower.get(lower) ??
      (lower.startsWith("output/")
        ? byLower.get(lower.slice("output/".length))
        : byLower.get(`output/${lower}`)) ??
      null;
    if (!art) {
      const miss: CachedJsonArtifactLoadResult = { status: "missing" };
      options?.jsonCache?.set(cacheKey, miss);
      return miss;
    }

    const realKey = `${targetAttemptId}\0${art.relative_path.toLowerCase()}`;
    const cachedReal = options?.jsonCache?.get(realKey);
    if (cachedReal) {
      options?.jsonCache?.set(cacheKey, cachedReal);
      return cachedReal;
    }

    const file = this.readAttemptArtifactFile(targetAttemptId, art.relative_path);
    if (!file) {
      const miss: CachedJsonArtifactLoadResult = { status: "missing" };
      options?.jsonCache?.set(realKey, miss);
      options?.jsonCache?.set(cacheKey, miss);
      return miss;
    }

    let parsed: unknown;
    try {
      parsed = JSON.parse(file.content.toString("utf8"));
    } catch {
      const invalid: CachedJsonArtifactLoadResult = { status: "invalid_json", record: art };
      options?.jsonCache?.set(realKey, invalid);
      options?.jsonCache?.set(cacheKey, invalid);
      return invalid;
    }

    const ok: CachedJsonArtifactLoadResult = { status: "ok", record: art, value: parsed };
    options?.jsonCache?.set(realKey, ok);
    options?.jsonCache?.set(cacheKey, ok);
    return ok;
  }

  private resolveAttemptEnergyScaleForUnitInternal(params: {
    readonly attemptId: string;
    readonly unit: string;
    readonly actualPayload?: unknown;
    readonly referencePayload?: unknown;
    readonly baselineAttemptId?: string | null;
    readonly uploadedArtifacts?: readonly AttemptArtifactRecord[];
    readonly jsonCache?: Map<string, CachedJsonArtifactLoadResult>;
  }): number | null {
    if (!isDimensionalEnergyUnit(params.unit)) {
      return null;
    }
    const candObs = this.readCachedAttemptJsonArtifactInternal(
      params.attemptId,
      "observables.json",
      {
        uploadedArtifacts: params.uploadedArtifacts,
        jsonCache: params.jsonCache,
      },
    );
    const candSeries = this.readCachedAttemptJsonArtifactInternal(params.attemptId, "series.json", {
      uploadedArtifacts: params.uploadedArtifacts,
      jsonCache: params.jsonCache,
    });

    const fromCandidate = extractMicromagneticEnergyScaleInUnit(params.unit, {
      observables:
        candObs.status === "ok"
          ? candObs.value
          : (params.actualPayload ?? undefined),
      series: candSeries.status === "ok" ? candSeries.value : undefined,
      referencePayload: params.actualPayload ?? params.referencePayload,
    });
    if (fromCandidate !== null) {
      return fromCandidate;
    }

    if (params.baselineAttemptId && params.baselineAttemptId !== params.attemptId) {
      const baseObs = this.readCachedAttemptJsonArtifactInternal(
        params.baselineAttemptId,
        "observables.json",
        { jsonCache: params.jsonCache },
      );
      const baseSeries = this.readCachedAttemptJsonArtifactInternal(
        params.baselineAttemptId,
        "series.json",
        { jsonCache: params.jsonCache },
      );
      const fromBaseline = extractMicromagneticEnergyScaleInUnit(params.unit, {
        observables: baseObs.status === "ok" ? baseObs.value : undefined,
        series: baseSeries.status === "ok" ? baseSeries.value : undefined,
        referencePayload: params.referencePayload,
      });
      if (fromBaseline !== null) {
        return fromBaseline;
      }
    }

    return params.referencePayload !== undefined
      ? extractMicromagneticEnergyScaleInUnit(params.unit, {
          referencePayload: params.referencePayload,
        })
      : null;
  }

  private readParsedAttemptSeriesInternal(
    targetAttemptId: string,
    preferredArtifact?: string,
    options?: {
      readonly seriesCache?: Map<
        string,
        { readonly parsed: ParsedSeriesTable; readonly record: AttemptArtifactRecord } | null
      >;
      readonly uploadedArtifacts?: readonly AttemptArtifactRecord[];
    },
  ): { readonly parsed: ParsedSeriesTable; readonly record: AttemptArtifactRecord } | null {
    const cacheKey = `${targetAttemptId}\0${(preferredArtifact ?? "").trim().toLowerCase()}`;
    if (options?.seriesCache?.has(cacheKey)) {
      return options.seriesCache.get(cacheKey) ?? null;
    }
    const candidates = [
      ...(preferredArtifact ? [preferredArtifact] : []),
      "series.json",
      "output/series.json",
      "table.txt",
      "output/table.txt",
      "scalars.csv",
      "output/scalars.csv",
      "table.csv",
      "output/table.csv",
    ];
    const targetArtifacts = options?.uploadedArtifacts ?? this.listAttemptArtifacts(targetAttemptId);
    const byRel = new Map(targetArtifacts.map((a) => [a.relative_path.toLowerCase(), a]));
    const seen = new Set<string>();
    for (const rawPath of candidates) {
      const cleaned = rawPath.trim().replace(/\\/g, "/").replace(/^\.\//, "").toLowerCase();
      if (!cleaned || seen.has(cleaned)) continue;
      seen.add(cleaned);
      const art =
        byRel.get(cleaned) ??
        (cleaned.startsWith("output/")
          ? byRel.get(cleaned.slice("output/".length))
          : byRel.get(`output/${cleaned}`));
      if (!art) continue;
      const realKey = `${targetAttemptId}\0${art.relative_path.toLowerCase()}`;
      if (options?.seriesCache?.has(realKey)) {
        const hit = options.seriesCache.get(realKey) ?? null;
        if (hit) {
          options.seriesCache.set(cacheKey, hit);
          return hit;
        }
        continue;
      }
      const file = this.readAttemptArtifactFile(targetAttemptId, art.relative_path);
      if (!file) continue;
      const parsed = parseSeriesArtifact(file.content.toString("utf8"), art.relative_path);
      if (parsed && parsed.xValues.length > 0) {
        const loaded = { parsed, record: art };
        options?.seriesCache?.set(realKey, loaded);
        options?.seriesCache?.set(cacheKey, loaded);
        return loaded;
      }
    }
    options?.seriesCache?.set(cacheKey, null);
    return null;
  }

  private findBaselineSeriesCurveInternal(params: {
    readonly campaignId: string | null;
    readonly versionId: string;
    readonly currentLabRunId: string;
    readonly assertion: SeriesCloseAssertion;
    readonly candidateSeries: ParsedSeriesTable;
    readonly sweepParamValue: string | null;
    readonly sweepSpec: SolverExecutionSpec | null;
    readonly seriesCache?: Map<
      string,
      { readonly parsed: ParsedSeriesTable; readonly record: AttemptArtifactRecord } | null
    >;
  }): {
    readonly curve: SeriesCurve;
    readonly label: string;
    readonly baselineRunId: string | null;
  } | null {
    const metric = params.assertion.metric;
    if (params.assertion.baseline_source === "analytical") {
      const analyticalKeys = [
        `${metric}_analytical`,
        `${metric}_exact`,
        `${metric}_ref`,
        `analytical_${metric}`,
        `reference_${metric}`,
      ];
      for (const key of analyticalKeys) {
        const col = params.candidateSeries.columns[key];
        if (col && col.length > 0) {
          return {
            curve: {
              x: params.candidateSeries.xValues,
              y: col,
              unit: params.candidateSeries.units[key] ?? params.assertion.unit,
              xUnit: params.candidateSeries.xUnit,
            },
            label: "analytical",
            baselineRunId: null,
          };
        }
      }
      for (const pkgPath of [
        `references/${metric}.json`,
        "references/series.json",
        "fixtures/reference_series.json",
        "reference_series.json",
      ]) {
        const pkgFile = this.readVersionPackageFile(params.versionId, pkgPath);
        if (!pkgFile) continue;
        const parsed = parseSeriesArtifact(pkgFile.content, pkgPath);
        const col = parsed?.columns[metric];
        if (parsed && col && col.length > 0) {
          return {
            curve: {
              x: parsed.xValues,
              y: col,
              unit: parsed.units[metric] ?? params.assertion.unit,
              xUnit: parsed.xUnit,
            },
            label: "analytical",
            baselineRunId: null,
          };
        }
      }
      return null;
    }

    if (!params.campaignId) {
      if (params.assertion.baseline_source !== "oracle_mumax3") return null;
      const refMx3 = this.readVersionPackageFile(params.versionId, "reference.mx3");
      if (!refMx3) return null;
      const cacheRow = this.lookupOracleCache({
        scriptSha256: refMx3.sha256,
        epilogueVersion: CANONICAL_MUMAX3_EPILOGUE_VERSION,
        requiredFields: [],
        excludeRunId: params.currentLabRunId,
      });
      if (!cacheRow) return null;
      const rawSeries = this.readOracleCacheSeries(cacheRow.oracle_cache_key);
      if (!rawSeries) return null;
      const parsed = parseSeriesArtifact(rawSeries, "series.json");
      const col = parsed?.columns[metric];
      if (!parsed || !col || col.length === 0) return null;
      return {
        curve: {
          x: parsed.xValues,
          y: col,
          unit: parsed.units[metric] ?? params.assertion.unit,
          xUnit: parsed.xUnit,
        },
        label: `MuMax3 Oracle (${cacheRow.oracle_version})`,
        baselineRunId: cacheRow.lab_run_id,
      };
    }

    const baseAttempt = this.findEligibleCampaignBaselineAttemptInternal({
      campaignId: params.campaignId,
      currentLabRunId: params.currentLabRunId,
      baselineSource: params.assertion.baseline_source,
      baselineVariantId: params.assertion.baseline_variant_id ?? null,
      sweepParamValue: params.sweepParamValue,
      sweepSpec: params.sweepSpec,
    });
    if (!baseAttempt) return null;
    const baseSeries = this.readParsedAttemptSeriesInternal(
      baseAttempt.attemptId,
      params.assertion.artifact,
      { seriesCache: params.seriesCache },
    );
    const col = baseSeries?.parsed.columns[metric];
    if (!baseSeries || !col || col.length === 0) return null;
    return {
      curve: {
        x: baseSeries.parsed.xValues,
        y: col,
        unit: baseSeries.parsed.units[metric] ?? params.assertion.unit,
        xUnit: baseSeries.parsed.xUnit,
      },
      label: baseAttempt.label,
      baselineRunId: baseAttempt.labRunId,
    };
  }

  private findBaselineJsonArtifactInternal<T>(params: {
    readonly campaignId: string | null;
    readonly versionId: string;
    readonly currentLabRunId: string;
    readonly baselineSource: PhysicsBaselineSource;
    readonly baselineVariantId: string | null;
    readonly artifactPath: string;
    readonly sweepParamValue: string | null;
    readonly sweepSpec: SolverExecutionSpec | null;
    readonly jsonCache?: Map<string, CachedJsonArtifactLoadResult>;
  }): T | null {
    if (params.baselineSource === "analytical") {
      const pkgFile =
        this.readVersionPackageFile(params.versionId, `references/${params.artifactPath}`) ??
        this.readVersionPackageFile(params.versionId, `fixtures/${params.artifactPath}`);
      return pkgFile ? parseJsonObjectSafe<T>(pkgFile.content) : null;
    }
    if (!params.campaignId) return null;
    const baseAttempt = this.findEligibleCampaignBaselineAttemptInternal({
      campaignId: params.campaignId,
      currentLabRunId: params.currentLabRunId,
      baselineSource: params.baselineSource,
      baselineVariantId: params.baselineVariantId,
      sweepParamValue: params.sweepParamValue,
      sweepSpec: params.sweepSpec,
    });
    if (!baseAttempt) return null;
    const loaded = this.readCachedAttemptJsonArtifactInternal(
      baseAttempt.attemptId,
      params.artifactPath,
      { jsonCache: params.jsonCache },
    );
    if (
      loaded.status === "ok" &&
      loaded.value &&
      typeof loaded.value === "object" &&
      !Array.isArray(loaded.value)
    ) {
      return loaded.value as T;
    }
    return null;
  }

  private extractAttemptConvergencePointErrorInternal(params: {
    readonly attemptId: string;
    readonly assertion: ConvergenceOrderAssertion;
    readonly uploadedArtifacts?: readonly AttemptArtifactRecord[];
    readonly jsonCache?: Map<string, CachedJsonArtifactLoadResult>;
    readonly pendingEvidence: ReadonlyArray<{
      readonly kind: AssertionKind;
      readonly observed: unknown;
      readonly deviation: unknown;
      readonly artifact_path: string | null;
      readonly artifact_sha256: string | null;
    }>;
  }): {
    readonly error: number | null;
    readonly baselinePending: boolean;
    readonly artifactPath: string | null;
    readonly artifactSha256: string | null;
  } {
    for (const ev of params.pendingEvidence) {
      if (ev.kind !== "numeric.close" && ev.kind !== "parity.close") continue;
      const obs = ev.observed as Record<string, unknown> | null;
      if (obs?.field !== params.assertion.metric) continue;
      const dev = ev.deviation as Record<string, unknown> | null;
      if (dev?.reason === "BASELINE_PENDING") {
        return {
          error: null,
          baselinePending: true,
          artifactPath: ev.artifact_path,
          artifactSha256: ev.artifact_sha256,
        };
      }
      if (
        typeof dev?.max_deviation === "number" &&
        Number.isFinite(dev.max_deviation) &&
        dev.max_deviation >= 0
      ) {
        return {
          error: dev.max_deviation,
          baselinePending: false,
          artifactPath: ev.artifact_path,
          artifactSha256: ev.artifact_sha256,
        };
      }
    }

    const loaded = this.readCachedAttemptJsonArtifactInternal(
      params.attemptId,
      params.assertion.artifact ?? "observables.json",
      {
        uploadedArtifacts: params.uploadedArtifacts,
        jsonCache: params.jsonCache,
      },
    );
    if (loaded.status === "missing") {
      return { error: null, baselinePending: false, artifactPath: null, artifactSha256: null };
    }
    const art = loaded.record;
    const payload =
      loaded.status === "ok" &&
      loaded.value &&
      typeof loaded.value === "object" &&
      !Array.isArray(loaded.value)
        ? (loaded.value as Record<string, unknown>)
        : null;
    const extracted = payload ? extractNumericPayloadField(payload, params.assertion.metric) : null;
    if (
      extracted &&
      typeof extracted.value === "number" &&
      Number.isFinite(extracted.value) &&
      extracted.value >= 0
    ) {
      return {
        error: extracted.value,
        baselinePending: false,
        artifactPath: art.relative_path,
        artifactSha256: art.sha256,
      };
    }
    return {
      error: null,
      baselinePending: false,
      artifactPath: art.relative_path,
      artifactSha256: art.sha256,
    };
  }

  private collectCampaignVariantSweepPointsInternal(params: {
    readonly campaignId: string;
    readonly assertion: ConvergenceOrderAssertion;
    readonly currentLabRunId: string;
    readonly requestedSpec: SolverExecutionSpec;
    readonly currentError: number;
    readonly currentFailureKind?: "failed" | "incomplete" | null;
    readonly jsonCache?: Map<string, CachedJsonArtifactLoadResult>;
  }):
    | {
        readonly state: "pending" | "ready";
        readonly points: readonly ConvergencePoint[];
        readonly plannedCount: number;
      }
    | {
        readonly state: "failed" | "incomplete";
        readonly points: readonly ConvergencePoint[];
        readonly plannedCount: number;
        readonly failedRunId: string | null;
        readonly detail: string;
      } {
    const campRow = this.db
      .prepare(
        "SELECT plan_nodes_json, sweep_param_name, sweep_param_unit FROM comparison_campaigns WHERE campaign_id = ?",
      )
      .get(params.campaignId) as
      | {
          plan_nodes_json: string;
          sweep_param_name: string | null;
          sweep_param_unit: string | null;
        }
      | undefined;
    if (!campRow) {
      return { state: "pending", points: [], plannedCount: 0 };
    }
    let planNodes: CampaignDagNodeRecord[] = [];
    try {
      const parsed = JSON.parse(campRow.plan_nodes_json) as unknown;
      if (Array.isArray(parsed)) planNodes = parsed as CampaignDagNodeRecord[];
    } catch {
      return { state: "pending", points: [], plannedCount: 0 };
    }

    const sweepName =
      params.requestedSpec.sweep_param_name?.trim() || campRow.sweep_param_name?.trim() || "";
    const sweepUnit =
      params.requestedSpec.sweep_param_unit?.trim() || campRow.sweep_param_unit?.trim() || "";
    const inverse = isInverseGridSweepParam(sweepName, sweepUnit);
    const step = (v: number) => (inverse ? 1 / v : v);
    const curVariantId = params.requestedSpec.variant_id?.trim() || null;

    const variantNodes = planNodes.filter((n) => {
      if (n.kind === "root" || n.kind === "aggregation") return false;
      if (n.execution_status === "unsupported_combination") return false;
      if (n.spec?.engine === "mumax3") return false;
      const nodeVariantId = n.spec?.variant_id?.trim() || null;
      return curVariantId ? nodeVariantId === curVariantId : true;
    });

    const plannedCount = variantNodes.length;
    const points: ConvergencePoint[] = [];
    let anyPending = false;
    let firstFailed: { readonly runId: string | null; readonly detail: string } | null = null;
    let firstIncomplete: { readonly runId: string | null; readonly detail: string } | null = null;

    for (const node of variantNodes) {
      const sweepNum = node.spec?.sweep_param_numeric;
      if (typeof sweepNum !== "number" || !Number.isFinite(sweepNum) || sweepNum <= 0) {
        firstIncomplete ??= {
          runId: node.lab_run_id ?? null,
          detail: "INVALID_SWEEP_COORDINATE",
        };
        continue;
      }
      const hVal = step(sweepNum);
      if (node.lab_run_id === params.currentLabRunId) {
        if (params.currentFailureKind === "failed") {
          firstFailed ??= {
            runId: params.currentLabRunId,
            detail: "CURRENT_SWEEP_POINT_FAILED_OR_DIVERGED",
          };
        } else if (params.currentFailureKind === "incomplete") {
          firstIncomplete ??= {
            runId: params.currentLabRunId,
            detail: "CURRENT_SWEEP_POINT_INCOMPLETE",
          };
        } else {
          points.push({ h: hVal, error: params.currentError });
        }
        continue;
      }
      if (!node.lab_run_id) {
        anyPending = true;
        continue;
      }
      const sibRow = this.db
        .prepare(
          `SELECT r.status AS run_status, a.attempt_id, a.status AS attempt_status,
                  a.execution_status, a.verdict, a.fidelity_status, a.commit_mismatch
             FROM lab_runs r
             LEFT JOIN run_attempts a ON a.lab_run_id = r.lab_run_id
               AND a.attempt_number = (SELECT MAX(last.attempt_number) FROM run_attempts last WHERE last.lab_run_id = r.lab_run_id)
            WHERE r.lab_run_id = ?`,
        )
        .get(node.lab_run_id) as
        | {
            run_status: string;
            attempt_id: string | null;
            attempt_status: string | null;
            execution_status: string | null;
            verdict: string | null;
            fidelity_status: string | null;
            commit_mismatch: number | null;
          }
        | undefined;
      if (
        !sibRow ||
        sibRow.run_status === "queued" ||
        sibRow.run_status === "running" ||
        sibRow.run_status === "reconciling" ||
        (!sibRow.attempt_id && sibRow.run_status !== "cancelled") ||
        sibRow.attempt_status === "queued" ||
        sibRow.attempt_status === "claimed" ||
        sibRow.attempt_status === "running" ||
        sibRow.attempt_status === "reconciling"
      ) {
        anyPending = true;
        continue;
      }
      if (
        sibRow.run_status === "cancelled" ||
        sibRow.attempt_status === "cancelled" ||
        sibRow.execution_status === "cancelled"
      ) {
        firstIncomplete ??= {
          runId: node.lab_run_id,
          detail: "SWEEP_POINT_CANCELLED",
        };
        continue;
      }
      if (
        sibRow.fidelity_status === "diverged" ||
        sibRow.attempt_status === "failed" ||
        sibRow.execution_status === "failed"
      ) {
        firstFailed ??= {
          runId: node.lab_run_id,
          detail:
            sibRow.fidelity_status === "diverged"
              ? "FIDELITY_DIVERGED"
              : "EXECUTION_FAILED",
        };
        continue;
      }
      if (
        !sibRow.attempt_id ||
        sibRow.fidelity_status === "blocked_by_fidelity" ||
        sibRow.verdict === "infra_error" ||
        sibRow.verdict === "timed_out" ||
        Number(sibRow.commit_mismatch ?? 0) === 1
      ) {
        firstIncomplete ??= {
          runId: node.lab_run_id,
          detail:
            sibRow.fidelity_status === "blocked_by_fidelity"
              ? "BLOCKED_BY_FIDELITY"
              : String(sibRow.verdict ?? "SWEEP_POINT_INCOMPLETE"),
        };
        continue;
      }

      const sibEvRows = this.db
        .prepare(
          `SELECT kind, observed_json, deviation_json, artifact_path, artifact_sha256
             FROM attempt_evidence
            WHERE attempt_id = ? AND kind IN ('numeric.close', 'parity.close')`,
        )
        .all(sibRow.attempt_id) as Array<{
        kind: AssertionKind;
        observed_json: string | null;
        deviation_json: string | null;
        artifact_path: string | null;
        artifact_sha256: string | null;
      }>;
      const sibExtracted = this.extractAttemptConvergencePointErrorInternal({
        attemptId: sibRow.attempt_id,
        assertion: params.assertion,
        jsonCache: params.jsonCache,
        pendingEvidence: sibEvRows.map((e) => ({
          kind: e.kind,
          observed: parseJsonObjectSafe(e.observed_json),
          deviation: parseJsonObjectSafe(e.deviation_json),
          artifact_path: e.artifact_path,
          artifact_sha256: e.artifact_sha256,
        })),
      });
      if (sibExtracted.baselinePending) {
        anyPending = true;
        continue;
      }
      if (sibExtracted.error === null) {
        firstIncomplete ??= {
          runId: node.lab_run_id,
          detail: "MISSING_CONVERGENCE_METRIC",
        };
        continue;
      }
      points.push({ h: hVal, error: sibExtracted.error });
    }

    if (anyPending) {
      return {
        state: "pending",
        points,
        plannedCount,
      };
    }
    if (firstFailed) {
      return {
        state: "failed",
        points,
        plannedCount,
        failedRunId: firstFailed.runId,
        detail: firstFailed.detail,
      };
    }
    if (firstIncomplete || points.length < plannedCount) {
      return {
        state: "incomplete",
        points,
        plannedCount,
        failedRunId: firstIncomplete?.runId ?? null,
        detail: firstIncomplete?.detail ?? "MISSING_SWEEP_POINTS",
      };
    }
    return {
      state: "ready",
      points,
      plannedCount,
    };
  }

  private extractAttemptMsPerStepInternal(params: {
    readonly attemptId: string;
    readonly solverDurationMs: number | null;
    readonly stagesProvenance?: readonly StageProvenanceRecord[] | null;
    readonly femGpuReceipt?: FemGpuExecutionReceiptV1 | null;
  }): { readonly msPerStep: number | null; readonly stepCount: number | null } {
    for (const relPath of ["observables.json", "output/observables.json"]) {
      const file = this.readAttemptArtifactFile(params.attemptId, relPath);
      if (!file) continue;
      const obs = parseJsonObjectSafe<Record<string, unknown>>(file.content.toString("utf8"));
      if (!obs) continue;
      const directMs = extractNumericPayloadField(obs, "ms_per_step");
      if (directMs && typeof directMs.value === "number" && Number.isFinite(directMs.value) && directMs.value > 0) {
        return { msPerStep: directMs.value, stepCount: null };
      }
      for (const stepKey of ["step_count", "accepted_step_count", "total_steps", "n_steps", "steps"]) {
        const stepsField = extractNumericPayloadField(obs, stepKey);
        if (
          stepsField &&
          typeof stepsField.value === "number" &&
          Number.isFinite(stepsField.value) &&
          stepsField.value > 0
        ) {
          const ms =
            params.solverDurationMs !== null &&
            Number.isFinite(params.solverDurationMs) &&
            params.solverDurationMs > 0
              ? params.solverDurationMs / stepsField.value
              : null;
          return { msPerStep: ms, stepCount: stepsField.value };
        }
      }
    }

    let stepCount: number | null = null;
    if (
      typeof params.femGpuReceipt?.accepted_step_count === "number" &&
      Number.isFinite(params.femGpuReceipt.accepted_step_count) &&
      params.femGpuReceipt.accepted_step_count > 0
    ) {
      stepCount = params.femGpuReceipt.accepted_step_count;
    } else if (Array.isArray(params.stagesProvenance)) {
      let totalAccepted = 0;
      for (const st of params.stagesProvenance) {
        const c = st.fem_gpu_receipt?.accepted_step_count;
        if (typeof c === "number" && Number.isFinite(c) && c > 0) {
          totalAccepted += c;
        }
      }
      if (totalAccepted > 0) stepCount = totalAccepted;
    } else {
      const series = this.readParsedAttemptSeriesInternal(params.attemptId);
      if (series && series.parsed.xValues.length > 1) {
        stepCount = series.parsed.xValues.length - 1;
      }
    }

    const msPerStep =
      stepCount !== null &&
      stepCount > 0 &&
      params.solverDurationMs !== null &&
      Number.isFinite(params.solverDurationMs) &&
      params.solverDurationMs > 0
        ? params.solverDurationMs / stepCount
        : null;
    return { msPerStep, stepCount };
  }

  private evaluatePerfRegressionForAttemptInternal(params: {
    readonly attemptId: string;
    readonly scenarioId: string;
    readonly versionId: string;
    readonly targetExecutionId: string | null;
    readonly requestedProfile: string;
    readonly telemetry: AttemptTelemetrySummary | null;
    readonly solverDurationMs: number | null;
    readonly stagesProvenance: readonly StageProvenanceRecord[] | null;
    readonly femGpuReceipt: FemGpuExecutionReceiptV1 | null;
    readonly hostNodeId: string | null;
    readonly gpuUuid: string | null;
    readonly solverEngine: string;
    readonly discretization: string;
    readonly device: string;
    readonly precision: string;
    readonly sweepParamName: string;
    readonly sweepParamValue: string;
    readonly assertion: PerfRegressionAssertion;
    readonly now: string;
  }): {
    readonly evidence: Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id"> | null;
    readonly incompleteReason: string | null;
  } {
    if (!params.telemetry) {
      return {
        evidence: null,
        incompleteReason: `MISSING_PERF_TELEMETRY:${params.assertion.assertion_id}`,
      };
    }

    const requireSameGpu = params.assertion.require_same_gpu_uuid ?? true;
    const isGpuRun =
      params.device === "gpu" || profileRequiresGpu(params.requestedProfile);
    const effectiveGpuUuid =
      params.gpuUuid ??
      (isRealGpuUuid(params.telemetry.gpu_device_id)
        ? params.telemetry.gpu_device_id.trim()
        : null);
    if (isGpuRun && requireSameGpu && !effectiveGpuUuid) {
      return {
        evidence: null,
        incompleteReason: `MISSING_CONFIRMED_GPU_UUID:${params.assertion.assertion_id}`,
      };
    }

    const needsBaselineComparison =
      params.assertion.ms_per_step_max_ratio !== undefined ||
      params.assertion.vram_max_ratio !== undefined;

    const normalizedHostNodeId =
      typeof params.hostNodeId === "string" && params.hostNodeId.trim().length > 0
        ? params.hostNodeId.trim()
        : null;
    if (needsBaselineComparison && !normalizedHostNodeId) {
      return {
        evidence: null,
        incompleteReason: `MISSING_HOST_NODE_ID:${params.assertion.assertion_id}`,
      };
    }

    const extractedCurrent = this.extractAttemptMsPerStepInternal({
      attemptId: params.attemptId,
      solverDurationMs: params.solverDurationMs,
      stagesProvenance: params.stagesProvenance,
      femGpuReceipt: params.femGpuReceipt,
    });

    const nodeKey = normalizedHostNodeId ?? "";
    const gpuKey = requireSameGpu ? (effectiveGpuUuid ?? "") : "";

    let baselineMsPerStep: number | null = null;
    let baselineVramBytes: number | null = null;
    let baselineAttemptId: string | null = null;
    let baselineHostNodeId: string | null = null;
    let baselineGpuUuid: string | null = null;

    if (needsBaselineComparison) {
      const priorRow = this.db
        .prepare(
          `SELECT a.attempt_id, a.solver_duration_ms,
                  a.stages_provenance_json, a.fem_gpu_receipt_json,
                  COALESCE(a.allocated_node_id, json_extract(a.resolved_solver_spec_json, '$.host_node_id'), '') AS eff_node_id,
                  COALESCE(a.confirmed_gpu_uuid, '') AS eff_gpu_uuid,
                  t.vram_peak_bytes
             FROM lab_runs r
             JOIN run_attempts a ON a.lab_run_id = r.lab_run_id
               AND a.attempt_number = (SELECT MAX(last.attempt_number) FROM run_attempts last WHERE last.lab_run_id = r.lab_run_id)
             LEFT JOIN attempt_telemetry_summary t ON t.attempt_id = a.attempt_id
            WHERE r.scenario_id = ?
              AND r.status = 'completed'
              AND r.verdict = 'passed'
              AND a.attempt_id <> ?
              AND a.status = 'completed'
              AND a.verdict = 'passed'
              AND COALESCE(a.fidelity_status, 'not_applicable') NOT IN ('diverged', 'blocked_by_fidelity')
              AND COALESCE(a.solver_engine, json_extract(a.resolved_solver_spec_json, '$.engine'), 'fullmag') = ?
              AND COALESCE(a.discretization, json_extract(a.resolved_solver_spec_json, '$.discretization'), '') = ?
              AND COALESCE(a.device, json_extract(a.resolved_solver_spec_json, '$.device'), '') = ?
              AND COALESCE(a.precision, json_extract(a.resolved_solver_spec_json, '$.precision'), '') = ?
              AND COALESCE(a.sweep_param_name, json_extract(a.requested_solver_spec_json, '$.sweep_param_name'), '') = ?
              AND COALESCE(a.sweep_param_value, json_extract(a.requested_solver_spec_json, '$.sweep_param_value'), '') = ?
              AND COALESCE(a.allocated_node_id, json_extract(a.resolved_solver_spec_json, '$.host_node_id'), '') = ?
              AND (? = 0 OR COALESCE(a.confirmed_gpu_uuid, '') = ? COLLATE NOCASE)
            ORDER BY COALESCE(a.finished_at, a.updated_at) ASC, a.created_at ASC
            LIMIT 1`,
        )
        .get(
          params.scenarioId,
          params.attemptId,
          params.solverEngine,
          params.discretization,
          params.device,
          params.precision,
          params.sweepParamName,
          params.sweepParamValue,
          nodeKey,
          requireSameGpu ? 1 : 0,
          gpuKey,
        ) as
        | {
            attempt_id: string;
            solver_duration_ms: number | null;
            stages_provenance_json: string | null;
            fem_gpu_receipt_json: string | null;
            eff_node_id: string;
            eff_gpu_uuid: string;
            vram_peak_bytes: number | null;
          }
        | undefined;

      if (priorRow) {
        baselineAttemptId = priorRow.attempt_id;
        baselineHostNodeId = priorRow.eff_node_id || null;
        baselineGpuUuid = priorRow.eff_gpu_uuid || null;
        baselineVramBytes =
          typeof priorRow.vram_peak_bytes === "number" && Number.isFinite(priorRow.vram_peak_bytes)
            ? priorRow.vram_peak_bytes
            : null;
        const priorStages =
          typeof priorRow.stages_provenance_json === "string" &&
          priorRow.stages_provenance_json.trim()
            ? parseJsonObjectSafe<StageProvenanceRecord[]>(priorRow.stages_provenance_json)
            : null;
        const priorReceipt =
          typeof priorRow.fem_gpu_receipt_json === "string" && priorRow.fem_gpu_receipt_json.trim()
            ? parseJsonObjectSafe<FemGpuExecutionReceiptV1>(priorRow.fem_gpu_receipt_json)
            : null;
        const priorExtracted = this.extractAttemptMsPerStepInternal({
          attemptId: priorRow.attempt_id,
          solverDurationMs:
            typeof priorRow.solver_duration_ms === "number" ? priorRow.solver_duration_ms : null,
          stagesProvenance: Array.isArray(priorStages) ? priorStages : null,
          femGpuReceipt: priorReceipt,
        });
        baselineMsPerStep = priorExtracted.msPerStep;
        if (baselineMsPerStep === null) {
          const priorPerfEv = this.db
            .prepare(
              "SELECT observed_json FROM attempt_evidence WHERE attempt_id = ? AND kind = 'perf.regression' LIMIT 1",
            )
            .get(priorRow.attempt_id) as { observed_json: string | null } | undefined;
          const priorObs = parseJsonObjectSafe<{ ms_per_step?: number }>(priorPerfEv?.observed_json);
          if (
            typeof priorObs?.ms_per_step === "number" &&
            Number.isFinite(priorObs.ms_per_step) &&
            priorObs.ms_per_step > 0
          ) {
            baselineMsPerStep = priorObs.ms_per_step;
          }
        }
      }
    }

    const outcome = evaluatePerfRegression(
      params.telemetry,
      baselineMsPerStep,
      baselineVramBytes,
      params.assertion,
      {
        observedMsPerStep: extractedCurrent.msPerStep,
        solverDurationMs: params.solverDurationMs,
        stepCount: extractedCurrent.stepCount,
        hostNodeId: params.hostNodeId,
        baselineHostNodeId,
        gpuUuid: effectiveGpuUuid,
        baselineGpuUuid,
      },
    );

    return {
      evidence: {
        assertion_id: params.assertion.assertion_id,
        producer_id: "portal-verifier",
        target_execution_id: params.targetExecutionId,
        kind: "perf.regression",
        artifact_path: null,
        artifact_sha256: null,
        reference_id: null,
        expected: {
          ...outcome.expected,
          baseline_attempt_id: baselineAttemptId,
        },
        observed: outcome.observed,
        deviation: outcome.deviation,
        passed: outcome.passed,
        observed_at: params.now,
      },
      incompleteReason: null,
    };
  }

  private isBaselineRunForParityAssertion(params: {
    readonly assertion: ParityCloseAssertion;
    readonly labRunId: string;
    readonly solverEngine: string | null;
    readonly requestedSpec: SolverExecutionSpec | null;
    readonly campaignBaselineRunId: string | null;
  }): boolean {
    const baselineSource = params.assertion.baseline.source;
    const targetVariantId = params.assertion.baseline.variant_id?.trim() || null;
    const currentVariantId = params.requestedSpec?.variant_id?.trim() || null;
    if (baselineSource === "oracle_mumax3") {
      return params.solverEngine === "mumax3";
    }
    if (baselineSource === "baseline_variant") {
      if (targetVariantId) {
        return currentVariantId === targetVariantId;
      }
      return (
        params.campaignBaselineRunId !== null && params.campaignBaselineRunId === params.labRunId
      );
    }
    if (targetVariantId) {
      return currentVariantId === targetVariantId;
    }
    return false;
  }

  private findParityBaselineMetricInternal(params: {
    readonly campaignId: string | null;
    readonly versionId?: string | null;
    readonly currentLabRunId: string;
    readonly assertion: ParityCloseAssertion;
    readonly sweepParamValue: string | null;
    readonly sweepSpec: SolverExecutionSpec | null;
  }): {
    readonly value: number | readonly number[];
    readonly unit: string;
    readonly label: string;
    readonly baselineRunId: string;
    readonly baselineAttemptId: string | null;
    readonly baselinePayload: unknown;
  } | null {
    if (!params.campaignId) {
      // Standalone runs (verifyVersion, schedules, suites, rerunImpactedScenarios):
      // resolve oracle_mumax3 parity cleanly against oracle_result_cache matching reference.mx3 SHA-256.
      if (params.assertion.baseline.source !== "oracle_mumax3" || !params.versionId) {
        return null;
      }
      const refMx3 = this.readVersionPackageFile(params.versionId, "reference.mx3");
      if (!refMx3) return null;
      const cacheRow =
        this.lookupOracleCache({
          scriptSha256: refMx3.sha256,
          epilogueVersion: CANONICAL_MUMAX3_EPILOGUE_VERSION,
          requiredFields: [params.assertion.baseline.field],
          excludeRunId: params.currentLabRunId,
        }) ??
        this.lookupOracleCache({
          scriptSha256: refMx3.sha256,
          epilogueVersion: CANONICAL_MUMAX3_EPILOGUE_VERSION,
          requiredFields: [],
          excludeRunId: params.currentLabRunId,
        });
      if (!cacheRow) return null;
      const extracted = extractNumericPayloadField(
        cacheRow.payload,
        params.assertion.baseline.field,
        params.assertion.unit,
      );
      if (!extracted || !isValidInlineExpectedNumericValue(extracted.value)) {
        return null;
      }
      return {
        value: extracted.value,
        unit: extracted.unit ?? params.assertion.unit,
        label: `MuMax3 Oracle (${cacheRow.oracle_version})`,
        baselineRunId: cacheRow.lab_run_id,
        baselineAttemptId: cacheRow.attempt_id ?? null,
        baselinePayload: cacheRow.payload,
      };
    }
    const membership = this.getCampaignMembershipInternal(params.campaignId);
    const candidateRunIds = membership.runIds.filter((id) => id !== params.currentLabRunId);
    if (candidateRunIds.length === 0) return null;

    const placeholders = candidateRunIds.map(() => "?").join(",");
    const rows = this.db
      .prepare(
        `SELECT m.lab_run_id, m.attempt_id, m.actual_value, m.unit, m.variant_label, m.solver_engine, m.sweep_param_numeric,
                a.requested_solver_spec_json, a.sweep_param_value, a.status, a.verdict, a.fidelity_status
           FROM attempt_numeric_metrics m
           JOIN lab_runs r ON r.lab_run_id = m.lab_run_id
           JOIN run_attempts a ON a.attempt_id = m.attempt_id AND a.lab_run_id = r.lab_run_id
          WHERE m.lab_run_id IN (${placeholders})
            AND m.metric_key = ?
            AND ${scalarMetricSql}
            AND r.status = 'completed'
            AND a.attempt_number = (SELECT MAX(last.attempt_number) FROM run_attempts last WHERE last.lab_run_id = r.lab_run_id)
            AND ((a.solver_engine IS NOT 'mumax3' AND a.verdict = 'passed' AND ${eligibleMeasurementSql})
              OR (${eligibleOracleAttemptSql}))
          ORDER BY m.created_at ASC`,
      )
      .all(...candidateRunIds, params.assertion.baseline.field) as Array<{
      lab_run_id: string;
      attempt_id: string;
      actual_value: number;
      unit: string;
      variant_label: string;
      solver_engine: string;
      sweep_param_numeric: number | null;
      requested_solver_spec_json: string | null;
      sweep_param_value: string | null;
      status: string;
      verdict: string | null;
      fidelity_status: string | null;
    }>;

    const baselineSource = params.assertion.baseline.source;
    const targetVariantId = params.assertion.baseline.variant_id?.trim() || null;

    const matchingBaselineRows = rows.filter((row) => {
      if (!Number.isFinite(Number(row.actual_value))) return false;
      const spec = parseJsonObjectSafe<SolverExecutionSpec>(row.requested_solver_spec_json);
      const rowVariantId = spec?.variant_id?.trim() || null;
      const isMumax = row.solver_engine === "mumax3" || spec?.engine === "mumax3";

      if (baselineSource === "oracle_mumax3") {
        return row.solver_engine === "mumax3";
      }
      if (targetVariantId) {
        return rowVariantId === targetVariantId;
      }
      if (membership.baselineRunId) {
        return row.lab_run_id === membership.baselineRunId;
      }
      return isMumax;
    });

    const curSweepStr = params.sweepParamValue?.trim() || null;
    const curSweepNum = params.sweepSpec?.sweep_param_numeric ?? null;
    const matchesSweepPoint = (row: (typeof matchingBaselineRows)[number]): boolean => {
      const spec = parseJsonObjectSafe<SolverExecutionSpec>(row.requested_solver_spec_json);
      if ((spec?.sweep_param_name?.trim() || null) !== (params.sweepSpec?.sweep_param_name?.trim() || null) ||
          (spec?.sweep_param_unit?.trim() || null) !== (params.sweepSpec?.sweep_param_unit?.trim() || null)) return false;
      // These are stored input coordinates, not computed results. A 1e-12
      // absolute tolerance conflates distinct femtosecond steps expressed in s.
      if (curSweepNum !== null || row.sweep_param_numeric !== null) {
        return curSweepNum !== null && Number.isFinite(curSweepNum) && row.sweep_param_numeric === curSweepNum;
      }
      return curSweepStr !== null && curSweepStr === row.sweep_param_value?.trim();
    };
    const isSweepAgnostic = (row: (typeof matchingBaselineRows)[number]) =>
      !row.sweep_param_value?.trim() && row.sweep_param_numeric === null;
    const chosen = matchingBaselineRows.find(matchesSweepPoint) ?? matchingBaselineRows.find(isSweepAgnostic);

    if (chosen) {
      let value: number | readonly number[] = Number(chosen.actual_value);
      let unit = chosen.unit || params.assertion.unit;
      let observationsPayload: unknown = null;
      if (baselineSource === "oracle_mumax3" && chosen.solver_engine === "mumax3") {
        // The trends index assigns "1" to bare scalars. Resolve the measurement
        // from its owning attempt using the same unit contract as standalone parity.
        const file = this.readOracleObservables(chosen.attempt_id);
        const observations = file && parseOraclePayload(file.content.toString("utf8"));
        observationsPayload = observations ?? null;
        const metric = observations && extractNumericPayloadField(observations, params.assertion.baseline.field, params.assertion.unit);
        if (!metric || !isValidInlineExpectedNumericValue(metric.value)) return null;
        value = metric.value;
        unit = metric.unit ?? params.assertion.unit;
      }
      return {
        value,
        unit,
        label: chosen.variant_label || targetVariantId || baselineSource,
        baselineRunId: chosen.lab_run_id,
        baselineAttemptId: chosen.attempt_id,
        baselinePayload: observationsPayload,
      };
    }

    // Vector observable fallback: scalarMetricSql intentionally omits array fields from attempt_numeric_metrics,
    // so resolve vector parity directly from the qualified baseline attempt's observables artifact.
    const baseAttempt = this.findEligibleCampaignBaselineAttemptInternal({
      campaignId: params.campaignId,
      currentLabRunId: params.currentLabRunId,
      baselineSource,
      baselineVariantId: targetVariantId,
      sweepParamValue: params.sweepParamValue,
      sweepSpec: params.sweepSpec,
    });
    if (!baseAttempt) return null;
    const targetArtifactPath = params.assertion.actual.artifact
      .trim()
      .replace(/\\/g, "/")
      .replace(/^\.\//, "");
    const baseObsFile =
      baselineSource === "oracle_mumax3" && baseAttempt.solverEngine === "mumax3"
        ? this.readOracleObservables(baseAttempt.attemptId)
        : (this.readAttemptArtifactFile(baseAttempt.attemptId, targetArtifactPath) ??
          this.readAttemptArtifactFile(baseAttempt.attemptId, `output/${targetArtifactPath}`));
    if (!baseObsFile) return null;
    const basePayload =
      baselineSource === "oracle_mumax3" && baseAttempt.solverEngine === "mumax3"
        ? parseOraclePayload(baseObsFile.content.toString("utf8"))
        : parseJsonObjectSafe<Record<string, unknown>>(baseObsFile.content.toString("utf8"));
    const extractedVec = basePayload
      ? extractNumericPayloadField(
          basePayload,
          params.assertion.baseline.field,
          params.assertion.unit,
        )
      : null;
    if (!extractedVec || !isValidInlineExpectedNumericValue(extractedVec.value)) {
      return null;
    }
    return {
      value: extractedVec.value,
      unit: extractedVec.unit ?? params.assertion.unit,
      label: baseAttempt.label,
      baselineRunId: baseAttempt.labRunId,
      baselineAttemptId: baseAttempt.attemptId,
      baselinePayload: basePayload ?? null,
    };
  }

  private reevaluatePendingParityForCampaignsInternal(
    completedLabRunId: string,
    now: string,
    canSupplyBaseline = true,
  ): string[] {
    const campaignIds = this.findCampaignIdsReferencingRunInternal(completedLabRunId);
    if (campaignIds.length === 0) return [];

    const reevalJsonCache = new Map<string, CachedJsonArtifactLoadResult>();
    const reevalSeriesCache = new Map<
      string,
      { readonly parsed: ParsedSeriesTable; readonly record: AttemptArtifactRecord } | null
    >();

    const reevaluatedRuns = new Set<string>();
    const recomputedReasonSet = new Set([
      "MISSING_ASSERTION_EVIDENCE",
      "ASSERTION_FAILED",
      "PRECISION_MISMATCH",
      "DEVICE_MISMATCH",
      "DISCRETIZATION_MISMATCH",
      "ENGINE_MISMATCH",
      "FEM_DEMAG_MISMATCH",
      "MISSING_RESOLVED_SOLVER_SPEC",
      "EXPERIMENT_FIDELITY_DIVERGED",
      "EXPERIMENT_BLOCKED_BY_FIDELITY",
      "WAIVED_EXPLORATORY",
      "COMMIT_MISMATCH",
      "UNSUPPORTED_COMBINATION",
    ]);

    const finalizeSiblingAttemptVerdict = (
      sibAttemptId: string,
      sibLabRunId: string,
      attempt: Record<string, unknown>,
      version: ScenarioVersionRecord,
      sibReqSpec: SolverExecutionSpec | null,
      sibResolvedSpec: ResolvedSolverSpec | null,
    ): void => {
      const allEvRows = this.db
        .prepare("SELECT * FROM attempt_evidence WHERE attempt_id = ? ORDER BY created_at ASC")
        .all(sibAttemptId) as Record<string, unknown>[];
      const persistedEvidence: AttemptEvidenceRecord[] = allEvRows.map((e) => ({
        evidence_id: String(e.evidence_id),
        attempt_id: sibAttemptId,
        assertion_id: String(e.assertion_id),
        producer_id: String(e.producer_id),
        target_execution_id:
          e.target_execution_id === null ? null : String(e.target_execution_id),
        kind: String(e.kind) as AttemptEvidenceRecord["kind"],
        artifact_path: e.artifact_path === null ? null : String(e.artifact_path),
        artifact_sha256: e.artifact_sha256 === null ? null : String(e.artifact_sha256),
        reference_id: e.reference_id === null ? null : String(e.reference_id),
        expected: e.expected_json === null ? null : JSON.parse(String(e.expected_json)),
        observed: e.observed_json === null ? null : JSON.parse(String(e.observed_json)),
        deviation: e.deviation_json === null ? null : JSON.parse(String(e.deviation_json)),
        passed: Number(e.passed) === 1,
        observed_at: String(e.observed_at),
      }));

      const stillPendingReasons: string[] = [];
      const verdictEvidence = persistedEvidence.filter((e) => {
        const pending = isDeferredPendingEvidence(e);
        if (pending) {
          const reason = (e.deviation as Record<string, unknown> | null)?.reason;
          stillPendingReasons.push(
            `${reason === "SWEEP_PENDING" ? "SWEEP_PENDING" : "BASELINE_PENDING"}:${e.assertion_id}`,
          );
          return false;
        }
        if (isSweepIncompleteEvidence(e)) {
          stillPendingReasons.push(`SWEEP_INCOMPLETE:${e.assertion_id}`);
          return false;
        }
        return true;
      });

      const telemetryRow = this.db
        .prepare("SELECT telemetry_complete FROM attempt_telemetry_summary WHERE attempt_id = ?")
        .get(sibAttemptId) as { telemetry_complete: number } | undefined;
      const telemetryComplete =
        telemetryRow !== undefined ? Number(telemetryRow.telemetry_complete) === 1 : null;
      const sibTargetExecId =
        attempt.target_execution_id === null || attempt.target_execution_id === undefined
          ? null
          : String(attempt.target_execution_id);

      const prevResult = parseJsonObjectSafe<CertifiedAttemptResult>(attempt.result_json);
      const preservedReasons = (prevResult?.verification_reasons ?? []).filter(
        (r) =>
          !r.startsWith("BASELINE_PENDING:") &&
          !r.startsWith("SWEEP_PENDING:") &&
          !r.startsWith("SWEEP_INCOMPLETE:") &&
          !r.startsWith("BLOCKED_BY_FIDELITY_DIAGNOSTIC:") &&
          !recomputedReasonSet.has(r),
      );

      const evaluation = evaluateAttemptVerdict({
        mode: version.mode,
        uiScope: version.ui_scope,
        requiredAssertionIds: version.manifest.assertions.map((a) => a.assertion_id),
        evidence: verdictEvidence.map((e) => ({
          assertion_id: e.assertion_id,
          passed: e.passed === true,
        })),
        targetExecutionId: sibTargetExecId,
        telemetryComplete,
      });

      const hasCommitMismatch = Boolean(Number(attempt.commit_mismatch ?? 0));
      const hasLaneMismatch = preservedReasons.some((r) => r.startsWith("LANE_MISMATCH:"));
      let baseVerdict: Verdict;
      if (hasCommitMismatch) {
        baseVerdict = "infra_error";
      } else if (hasLaneMismatch) {
        baseVerdict = "failed";
      } else if (
        (preservedReasons.length > 0 || stillPendingReasons.length > 0) &&
        evaluation.verdict === "passed"
      ) {
        baseVerdict = "incomplete";
      } else {
        baseVerdict = evaluation.verdict;
      }

      const fidelityChecks: readonly FidelityCheckRecord[] =
        typeof attempt.fidelity_checks_json === "string" && attempt.fidelity_checks_json.trim()
          ? (JSON.parse(attempt.fidelity_checks_json) as FidelityCheckRecord[])
          : [];
      const sibStagesProvenance: readonly StageProvenanceRecord[] | null =
        typeof attempt.stages_provenance_json === "string" &&
        attempt.stages_provenance_json.trim()
          ? (JSON.parse(attempt.stages_provenance_json) as StageProvenanceRecord[])
          : null;
      const storedFid: FidelityStatusKind | null =
        attempt.fidelity_status === "verified" ||
        attempt.fidelity_status === "warning" ||
        attempt.fidelity_status === "diverged" ||
        attempt.fidelity_status === "blocked_by_fidelity" ||
        attempt.fidelity_status === "not_applicable"
          ? (attempt.fidelity_status as FidelityStatusKind)
          : null;
      const isSibMumax =
        attempt.solver_engine === "mumax3" ||
        sibReqSpec?.engine === "mumax3" ||
        sibResolvedSpec?.engine === "mumax3";
      const fidelityDiagGate = this.evaluateVersionFidelityDiagnosticsGate(version, isSibMumax);
      let explicitFid: FidelityStatusKind | null = storedFid;
      const extraDiagReasons: string[] = [];
      if (fidelityDiagGate.state === "blocked") {
        explicitFid = "blocked_by_fidelity";
        extraDiagReasons.push(
          `BLOCKED_BY_FIDELITY_DIAGNOSTIC:${fidelityDiagGate.codes.join(",")}`,
        );
      } else if (fidelityDiagGate.state === "waived_exploratory") {
        explicitFid = storedFid === "diverged" ? "diverged" : "warning";
        extraDiagReasons.push("WAIVED_EXPLORATORY");
      }
      const baseExecStatus: ExecutionStatusKind =
        baseVerdict === "timed_out"
          ? "timed_out"
          : baseVerdict === "infra_error"
            ? "infra_error"
            : "completed";

      const threePart = evaluateThreePartVerdict({
        baseExecutionStatus: baseExecStatus,
        basePhysicsVerdict: baseVerdict,
        requestedSpec: sibReqSpec,
        resolvedSpec: sibResolvedSpec,
        fidelityChecks,
        stagesProvenance: sibStagesProvenance,
        explicitFidelityStatus: explicitFid,
        commitMismatch: hasCommitMismatch,
      });

      const finalVerdict = threePart.overallVerdict;
      const evaluationReasons = Array.from(
        new Set([
          ...preservedReasons,
          ...stillPendingReasons,
          ...evaluation.reasons,
          ...threePart.reasons,
          ...extraDiagReasons,
        ]),
      );

      const physicsEvidence = persistedEvidence.filter((e) => isPhysicsAssertionKind(e.kind));
      const physicalVerificationPassed =
        physicsEvidence.length > 0 ? physicsEvidence.every((e) => e.passed) : null;

      let finalResultText =
        typeof attempt.result_json === "string" ? attempt.result_json : null;
      if (prevResult) {
        const updatedResult: CertifiedAttemptResult = {
          ...prevResult,
          verdict: finalVerdict,
          verification_reasons: evaluationReasons,
          physical_verification_passed:
            threePart.fidelityStatus === "diverged" ||
            threePart.fidelityStatus === "blocked_by_fidelity"
              ? false
              : physicalVerificationPassed,
          assertions: persistedEvidence,
          certified_at: now,
        };
        finalResultText = JSON.stringify(updatedResult, null, 2);
        this.writeAttemptArtifactInternal({
          attemptId: sibAttemptId,
          relativePath: "result.json",
          contentType: "application/json; charset=utf-8",
          content: Buffer.from(finalResultText, "utf8"),
          producer: "portal",
        });
      }

      const effectiveTargetDirty =
        Boolean(Number(attempt.target_dirty ?? 0)) ||
        attempt.executed_worktree_state === "dirty";
      const effectiveExecutedSha =
        typeof attempt.executed_commit_sha === "string" && attempt.executed_commit_sha.trim()
          ? attempt.executed_commit_sha.trim()
          : null;
      const requestedLane: ExecutionLane | null = isExecutionLane(attempt.requested_lane)
        ? attempt.requested_lane
        : version.requested_lane ?? null;
      const solverSpecHashForCache = sibReqSpec ? canonicalSolverSpecHash(sibReqSpec) : null;
      const cacheEligible =
        attempt.solver_engine !== "mumax3" &&
        !hasCommitMismatch &&
        !effectiveTargetDirty &&
        Boolean(effectiveExecutedSha) &&
        (finalVerdict === "passed" || finalVerdict === "failed");
      const finalValidationKey = cacheEligible
        ? computeValidationKey({
            commitSha: effectiveExecutedSha,
            targetDirty: false,
            scenarioId: String(attempt.scenario_id),
            packageSha256: version.package_sha256,
            requestedProfile: String(attempt.requested_profile),
            environmentId: String(attempt.environment_id),
            requestedLane,
            solverSpecHash: solverSpecHashForCache,
          })
        : null;

      this.db
        .prepare(
          `UPDATE run_attempts
              SET verdict = ?, execution_status = ?, fidelity_status = ?, physics_verdict = ?,
                  result_json = COALESCE(?, result_json), updated_at = ?
            WHERE attempt_id = ?`,
        )
        .run(
          finalVerdict,
          threePart.executionStatus,
          threePart.fidelityStatus,
          threePart.physicsVerdict,
          finalResultText,
          now,
          sibAttemptId,
        );

      this.db
        .prepare(
          `UPDATE lab_runs
              SET verdict = ?, execution_status = ?, fidelity_status = ?, physics_verdict = ?,
                  validation_key = ?, updated_at = ?
            WHERE lab_run_id = ?`,
        )
        .run(
          finalVerdict,
          threePart.executionStatus,
          threePart.fidelityStatus,
          threePart.physicsVerdict,
          finalValidationKey,
          now,
          sibLabRunId,
        );

      this.db
        .prepare("UPDATE attempt_numeric_metrics SET verdict = ? WHERE attempt_id = ?")
        .run(finalVerdict, sibAttemptId);

      const verifyStageStatus: AttemptStageStatus =
        finalVerdict === "passed" ? "completed" : "failed";
      const verifySummary =
        evaluationReasons.length > 0
          ? `Werdykt (po przeliczeniu parytetu): ${finalVerdict} (${evaluationReasons.join(", ")})`
          : `Werdykt portalu (po przeliczeniu parytetu): ${finalVerdict} (${persistedEvidence.filter((e) => e.passed).length}/${persistedEvidence.length} asercji OK)`;
      this.db
        .prepare(
          `UPDATE attempt_stages
              SET status = ?, summary = ?, finished_at = ?, updated_at = ?
            WHERE attempt_id = ? AND stage_key = 'verification'`,
        )
        .run(verifyStageStatus, verifySummary, now, now, sibAttemptId);

      this.appendEventInternal({
        lab_run_id: sibLabRunId,
        attempt_id: sibAttemptId,
        level: finalVerdict === "passed" ? "info" : "warn",
        source: "verifier",
        event_type: "attempt.parity_reevaluated",
        message: `Przeliczono oczekujące asercje kampanii po ukończeniu przebiegu (${completedLabRunId}) → werdykt ${finalVerdict}.`,
        payload: {
          baseline_lab_run_id: completedLabRunId,
          verdict: finalVerdict,
          physics_verdict: threePart.physicsVerdict,
          verification_reasons: evaluationReasons,
        },
      });

      this.updateQualificationsForRunInternal(sibLabRunId, finalVerdict, now);
      reevaluatedRuns.add(sibLabRunId);
    };

    for (const campId of campaignIds) {
      const membership = this.getCampaignMembershipInternal(campId);
      const siblingRunIds = membership.runIds.filter((id) => id !== completedLabRunId);
      if (siblingRunIds.length === 0) continue;

      const placeholders = siblingRunIds.map(() => "?").join(",");
      const dirtySiblingAttempts = new Map<
        string,
        {
          readonly attemptId: string;
          readonly labRunId: string;
          readonly attempt: Record<string, unknown>;
          readonly version: ScenarioVersionRecord;
          readonly reqSpec: SolverExecutionSpec | null;
          readonly resolvedSpec: ResolvedSolverSpec | null;
        }
      >();

      // Pass 1: Resolve BASELINE_PENDING assertions across parity.close, series.close, spectrum.peaks, and hysteresis.metrics.
      if (canSupplyBaseline) {
        const pendingBaselineAttempts = this.db
          .prepare(
            `SELECT DISTINCT a.attempt_id, a.lab_run_id
               FROM run_attempts a
               JOIN attempt_evidence e ON e.attempt_id = a.attempt_id
              WHERE a.lab_run_id IN (${placeholders})
                AND a.status = 'completed'
                AND e.kind IN ('parity.close', 'series.close', 'spectrum.peaks', 'hysteresis.metrics')
                AND e.passed = 0
                AND e.deviation_json LIKE '%"BASELINE_PENDING"%'`,
          )
          .all(...siblingRunIds) as Array<{ attempt_id: string; lab_run_id: string }>;

        for (const { attempt_id: sibAttemptId, lab_run_id: sibLabRunId } of pendingBaselineAttempts) {
          const attempt = this.db
            .prepare("SELECT * FROM run_attempts WHERE attempt_id = ?")
            .get(sibAttemptId) as Record<string, unknown> | undefined;
          if (!attempt) continue;
          const version = this.getVersion(String(attempt.version_id));
          if (!version) continue;

          const sibReqSpec = parseJsonObjectSafe<SolverExecutionSpec>(
            attempt.requested_solver_spec_json,
          );
          const sibResolvedSpec = parseJsonObjectSafe<ResolvedSolverSpec>(
            attempt.resolved_solver_spec_json,
          );
          const sibDiscretization = sibResolvedSpec?.discretization ?? sibReqSpec?.discretization;
          const assertionsById = new Map<string, ScenarioAssertion>(
            version.manifest.assertions.map((a) => [
              a.assertion_id,
              resolveAssertionLimits(a, sibDiscretization),
            ]),
          );
          const sibSweepValue =
            typeof attempt.sweep_param_value === "string" && attempt.sweep_param_value.trim()
              ? attempt.sweep_param_value.trim()
              : (sibReqSpec?.sweep_param_value ?? null);

          const pendingEvRows = this.db
            .prepare(
              `SELECT * FROM attempt_evidence
                WHERE attempt_id = ?
                  AND kind IN ('parity.close', 'series.close', 'spectrum.peaks', 'hysteresis.metrics')
                  AND passed = 0
                  AND deviation_json LIKE '%"BASELINE_PENDING"%'`,
            )
            .all(sibAttemptId) as Record<string, unknown>[];

          let resolvedAny = false;
          for (const evRow of pendingEvRows) {
            const assertionId = String(evRow.assertion_id);
            const assertion = assertionsById.get(assertionId);
            if (!assertion) continue;

            if (assertion.kind === "parity.close") {
              const baselineMatch = this.findParityBaselineMetricInternal({
                campaignId: campId,
                versionId: version.version_id,
                currentLabRunId: sibLabRunId,
                assertion,
                sweepParamValue: sibSweepValue,
                sweepSpec: sibReqSpec,
              });
              if (!baselineMatch) continue;

              const observedObj = parseJsonObjectSafe<{
                value?: number | readonly number[];
                unit?: string;
                field?: string;
                scale_floor?: number;
              }>(evRow.observed_json);
              const actualVal = observedObj?.value;
              if (
                actualVal === undefined ||
                (typeof actualVal !== "number" && !Array.isArray(actualVal))
              ) {
                continue;
              }
              const actualUnit =
                typeof observedObj?.unit === "string" && observedObj.unit.trim()
                  ? observedObj.unit.trim()
                  : assertion.unit;
              const scaleFloor =
                typeof observedObj?.scale_floor === "number" &&
                Number.isFinite(observedObj.scale_floor) &&
                observedObj.scale_floor > 0
                  ? observedObj.scale_floor
                  : this.resolveAttemptEnergyScaleForUnitInternal({
                      attemptId: sibAttemptId,
                      unit: assertion.unit,
                      referencePayload: baselineMatch.baselinePayload,
                      baselineAttemptId: baselineMatch.baselineAttemptId,
                      jsonCache: reevalJsonCache,
                    });

              const cmp = evaluateNumericClose({
                actual: actualVal,
                reference: baselineMatch.value,
                atol: assertion.atol,
                rtol: assertion.rtol,
                norm: assertion.norm,
                toleranceProfile: assertion.tolerance_profile ?? null,
                scaleFloor,
                actualUnit,
                referenceUnit: baselineMatch.unit,
                expectedUnit: assertion.unit,
              });

              const nextExpected = {
                value: baselineMatch.value,
                baseline_variant: baselineMatch.label,
                baseline_run_id: baselineMatch.baselineRunId,
                field: assertion.baseline.field,
                unit: baselineMatch.unit,
              };
              const nextDeviation = {
                max_deviation: cmp.maxDeviation,
                allowed_tolerance: cmp.allowedTolerance,
                worst_index: cmp.worstIndex,
                reason: cmp.reason,
                norm: assertion.norm ?? "linf",
                tolerance_profile: assertion.tolerance_profile ?? null,
                atol: assertion.atol,
                rtol: assertion.rtol,
              };

              this.db
                .prepare(
                  `UPDATE attempt_evidence
                      SET expected_json = ?, deviation_json = ?, passed = ?, observed_at = ?
                    WHERE evidence_id = ?`,
                )
                .run(
                  JSON.stringify(nextExpected),
                  JSON.stringify(nextDeviation),
                  cmp.passed ? 1 : 0,
                  now,
                  String(evRow.evidence_id),
                );

              if (
                typeof actualVal === "number" &&
                Number.isFinite(actualVal) &&
                typeof baselineMatch.value === "number" &&
                Number.isFinite(baselineMatch.value)
              ) {
                const maxDev =
                  typeof cmp.maxDeviation === "number" && Number.isFinite(cmp.maxDeviation)
                    ? cmp.maxDeviation
                    : Math.abs(actualVal - baselineMatch.value);
                const relErr =
                  Math.abs(baselineMatch.value) > 1e-18
                    ? maxDev / Math.abs(baselineMatch.value)
                    : null;
                const budgetPct =
                  typeof cmp.allowedTolerance === "number" &&
                  Number.isFinite(cmp.allowedTolerance) &&
                  cmp.allowedTolerance > 0
                    ? (maxDev / cmp.allowedTolerance) * 100
                    : null;
                const keysToUpdate = Array.from(
                  new Set([assertion.actual.field, assertion.assertion_id]),
                );
                for (const mk of keysToUpdate) {
                  this.db
                    .prepare(
                      `UPDATE attempt_numeric_metrics
                          SET expected_value = ?, abs_error = ?, rel_error = ?, tolerance_budget_pct = ?
                        WHERE attempt_id = ? AND metric_key = ?`,
                    )
                    .run(baselineMatch.value, maxDev, relErr, budgetPct, sibAttemptId, mk);
                }
              }
              resolvedAny = true;
            } else if (assertion.kind === "series.close") {
              const sibSeries = this.readParsedAttemptSeriesInternal(
                sibAttemptId,
                assertion.artifact,
                { seriesCache: reevalSeriesCache },
              );
              const candCol = sibSeries?.parsed.columns[assertion.metric];
              if (!sibSeries || !candCol) continue;
              const baselineSeries = this.findBaselineSeriesCurveInternal({
                campaignId: campId,
                versionId: version.version_id,
                currentLabRunId: sibLabRunId,
                assertion,
                candidateSeries: sibSeries.parsed,
                sweepParamValue: sibSweepValue,
                sweepSpec: sibReqSpec,
                seriesCache: reevalSeriesCache,
              });
              if (!baselineSeries) continue;
              const candidateCurve: SeriesCurve = {
                x: sibSeries.parsed.xValues,
                y: candCol,
                unit: sibSeries.parsed.units[assertion.metric] ?? assertion.unit,
                xUnit: sibSeries.parsed.xUnit,
              };
              const outcome = evaluateSeriesClose(
                baselineSeries.curve,
                candidateCurve,
                assertion,
              );
              this.db
                .prepare(
                  `UPDATE attempt_evidence
                      SET expected_json = ?, observed_json = ?, deviation_json = ?, passed = ?, observed_at = ?
                    WHERE evidence_id = ?`,
                )
                .run(
                  JSON.stringify({
                    ...outcome.expected,
                    baseline_variant: baselineSeries.label,
                    baseline_run_id: baselineSeries.baselineRunId,
                  }),
                  JSON.stringify(outcome.observed),
                  JSON.stringify(outcome.deviation),
                  outcome.passed ? 1 : 0,
                  now,
                  String(evRow.evidence_id),
                );
              resolvedAny = true;
            } else if (assertion.kind === "spectrum.peaks") {
              const specPath = assertion.artifact || "spectrum.json";
              const baselineSpectrum = this.findBaselineJsonArtifactInternal<SpectrumArtifact>({
                campaignId: campId,
                versionId: version.version_id,
                currentLabRunId: sibLabRunId,
                baselineSource: assertion.baseline_source!,
                baselineVariantId: assertion.baseline_variant_id ?? null,
                artifactPath: specPath,
                sweepParamValue: sibSweepValue,
                sweepSpec: sibReqSpec,
                jsonCache: reevalJsonCache,
              });
              if (!baselineSpectrum) continue;
              const loadedSpec = this.readCachedAttemptJsonArtifactInternal(
                sibAttemptId,
                typeof evRow.artifact_path === "string" ? evRow.artifact_path : specPath,
                { jsonCache: reevalJsonCache },
              );
              const specJson =
                loadedSpec.status === "ok" &&
                loadedSpec.value &&
                typeof loadedSpec.value === "object" &&
                !Array.isArray(loadedSpec.value)
                  ? (loadedSpec.value as SpectrumArtifact)
                  : null;
              if (!specJson) continue;
              const outcome = evaluateSpectrumPeaks(specJson, assertion, baselineSpectrum);
              this.db
                .prepare(
                  `UPDATE attempt_evidence
                      SET expected_json = ?, observed_json = ?, deviation_json = ?, passed = ?, observed_at = ?
                    WHERE evidence_id = ?`,
                )
                .run(
                  JSON.stringify(outcome.expected),
                  JSON.stringify(outcome.observed),
                  JSON.stringify(outcome.deviation),
                  outcome.passed ? 1 : 0,
                  now,
                  String(evRow.evidence_id),
                );
              resolvedAny = true;
            } else if (assertion.kind === "hysteresis.metrics") {
              const hystPath = assertion.artifact || "hysteresis.json";
              const baselineHyst = this.findBaselineJsonArtifactInternal<HysteresisArtifact>({
                campaignId: campId,
                versionId: version.version_id,
                currentLabRunId: sibLabRunId,
                baselineSource: assertion.baseline_source!,
                baselineVariantId: null,
                artifactPath: hystPath,
                sweepParamValue: sibSweepValue,
                sweepSpec: sibReqSpec,
                jsonCache: reevalJsonCache,
              });
              if (!baselineHyst) continue;
              const loadedHyst = this.readCachedAttemptJsonArtifactInternal(
                sibAttemptId,
                typeof evRow.artifact_path === "string" ? evRow.artifact_path : hystPath,
                { jsonCache: reevalJsonCache },
              );
              const hystJson =
                loadedHyst.status === "ok" &&
                loadedHyst.value &&
                typeof loadedHyst.value === "object" &&
                !Array.isArray(loadedHyst.value)
                  ? (loadedHyst.value as HysteresisArtifact)
                  : null;
              if (!hystJson) continue;
              const outcome = evaluateHysteresisMetrics(hystJson, assertion, baselineHyst);
              this.db
                .prepare(
                  `UPDATE attempt_evidence
                      SET expected_json = ?, observed_json = ?, deviation_json = ?, passed = ?, observed_at = ?
                    WHERE evidence_id = ?`,
                )
                .run(
                  JSON.stringify(outcome.expected),
                  JSON.stringify(outcome.observed),
                  JSON.stringify(outcome.deviation),
                  outcome.passed ? 1 : 0,
                  now,
                  String(evRow.evidence_id),
                );
              resolvedAny = true;
            }
          }

          if (resolvedAny) {
            dirtySiblingAttempts.set(sibAttemptId, {
              attemptId: sibAttemptId,
              labRunId: sibLabRunId,
              attempt,
              version,
              reqSpec: sibReqSpec,
              resolvedSpec: sibResolvedSpec,
            });
          }
        }
      }

      // Pass 2: Resolve SWEEP_PENDING (or re-evaluate SWEEP_POINT_FAILED / SWEEP_POINT_INCOMPLETE after retry)
      // convergence.order assertions once all sweep points for a variant have reached a terminal state.
      const pendingSweepAttempts = this.db
        .prepare(
          `SELECT DISTINCT a.attempt_id, a.lab_run_id
             FROM run_attempts a
             JOIN attempt_evidence e ON e.attempt_id = a.attempt_id
            WHERE a.lab_run_id IN (${placeholders})
              AND a.status = 'completed'
              AND e.kind = 'convergence.order'
              AND e.passed = 0
              AND (
                e.deviation_json LIKE '%"SWEEP_PENDING"%'
                OR e.deviation_json LIKE '%"SWEEP_POINT_FAILED"%'
                OR e.deviation_json LIKE '%"SWEEP_POINT_INCOMPLETE"%'
              )`,
        )
        .all(...siblingRunIds) as Array<{ attempt_id: string; lab_run_id: string }>;

      for (const { attempt_id: sibAttemptId, lab_run_id: sibLabRunId } of pendingSweepAttempts) {
        const attempt = this.db
          .prepare("SELECT * FROM run_attempts WHERE attempt_id = ?")
          .get(sibAttemptId) as Record<string, unknown> | undefined;
        if (!attempt) continue;
        const version = this.getVersion(String(attempt.version_id));
        if (!version) continue;
        const sibReqSpec = parseJsonObjectSafe<SolverExecutionSpec>(
          attempt.requested_solver_spec_json,
        );
        if (
          !sibReqSpec ||
          typeof sibReqSpec.sweep_param_numeric !== "number" ||
          !Number.isFinite(sibReqSpec.sweep_param_numeric) ||
          sibReqSpec.sweep_param_numeric <= 0
        ) {
          continue;
        }
        const sibResolvedSpec = parseJsonObjectSafe<ResolvedSolverSpec>(
          attempt.resolved_solver_spec_json,
        );
        const convAssertionsById = new Map<string, ConvergenceOrderAssertion>();
        for (const a of version.manifest.assertions) {
          if (a.kind === "convergence.order") {
            convAssertionsById.set(
              a.assertion_id,
              resolveAssertionLimits(
                a,
                sibResolvedSpec?.discretization ??
                  parseJsonObjectSafe<SolverExecutionSpec>(attempt.requested_solver_spec_json)?.discretization,
              ),
            );
          }
        }
        if (convAssertionsById.size === 0) continue;

        const pendingConvRows = this.db
          .prepare(
            `SELECT * FROM attempt_evidence
              WHERE attempt_id = ?
                AND kind = 'convergence.order'
                AND passed = 0
                AND (
                  deviation_json LIKE '%"SWEEP_PENDING"%'
                  OR deviation_json LIKE '%"SWEEP_POINT_FAILED"%'
                  OR deviation_json LIKE '%"SWEEP_POINT_INCOMPLETE"%'
                )`,
          )
          .all(sibAttemptId) as Record<string, unknown>[];

        const existingNumEvRows = this.db
          .prepare(
            `SELECT kind, observed_json, deviation_json, artifact_path, artifact_sha256
               FROM attempt_evidence
              WHERE attempt_id = ? AND kind IN ('numeric.close', 'parity.close')`,
          )
          .all(sibAttemptId) as Array<{
          kind: AssertionKind;
          observed_json: string | null;
          deviation_json: string | null;
          artifact_path: string | null;
          artifact_sha256: string | null;
        }>;
        const parsedNumEv = existingNumEvRows.map((e) => ({
          kind: e.kind,
          observed: parseJsonObjectSafe(e.observed_json),
          deviation: parseJsonObjectSafe(e.deviation_json),
          artifact_path: e.artifact_path,
          artifact_sha256: e.artifact_sha256,
        }));

        const sibFidStatus = attempt.fidelity_status;
        const sibCurrentFailureKind: "failed" | "incomplete" | null =
          sibFidStatus === "diverged"
            ? "failed"
            : sibFidStatus === "blocked_by_fidelity" ||
                attempt.verdict === "infra_error" ||
                attempt.verdict === "timed_out" ||
                Boolean(Number(attempt.commit_mismatch ?? 0))
              ? "incomplete"
              : null;

        let resolvedAnyConv = false;
        for (const evRow of pendingConvRows) {
          const convAssertion = convAssertionsById.get(String(evRow.assertion_id));
          if (!convAssertion) continue;
          const prevDev = parseJsonObjectSafe<{ reason?: string }>(evRow.deviation_json);
          const prevReason = prevDev?.reason ?? null;
          const ptErr = this.extractAttemptConvergencePointErrorInternal({
            attemptId: sibAttemptId,
            assertion: convAssertion,
            pendingEvidence: parsedNumEv,
            jsonCache: reevalJsonCache,
          });
          if (ptErr.baselinePending || ptErr.error === null) continue;
          const sweepStatus = this.collectCampaignVariantSweepPointsInternal({
            campaignId: campId,
            assertion: convAssertion,
            currentLabRunId: sibLabRunId,
            requestedSpec: sibReqSpec,
            currentError: ptErr.error,
            currentFailureKind: sibCurrentFailureKind,
            jsonCache: reevalJsonCache,
          });
          if (sweepStatus.state === "pending") {
            if (prevReason !== "SWEEP_PENDING") {
              this.db
                .prepare(
                  `UPDATE attempt_evidence
                      SET observed_json = ?, deviation_json = ?, passed = 0, observed_at = ?
                    WHERE evidence_id = ?`,
                )
                .run(
                  JSON.stringify({ point_error: ptErr.error }),
                  JSON.stringify({
                    reason: "SWEEP_PENDING",
                    completed_points: sweepStatus.points.length,
                    planned_points: sweepStatus.plannedCount,
                  }),
                  now,
                  String(evRow.evidence_id),
                );
              resolvedAnyConv = true;
            }
            continue;
          }
          if (sweepStatus.state === "failed" || sweepStatus.state === "incomplete") {
            const targetReason =
              sweepStatus.state === "failed" ? "SWEEP_POINT_FAILED" : "SWEEP_POINT_INCOMPLETE";
            if (prevReason === targetReason) continue;
            this.db
              .prepare(
                `UPDATE attempt_evidence
                    SET expected_json = ?, observed_json = ?, deviation_json = ?, passed = 0, observed_at = ?
                  WHERE evidence_id = ?`,
              )
              .run(
                JSON.stringify({
                  metric: convAssertion.metric,
                  min_order_p: convAssertion.min_order_p,
                }),
                JSON.stringify({
                  point_error: ptErr.error,
                  completed_points: sweepStatus.points.length,
                  planned_points: sweepStatus.plannedCount,
                }),
                JSON.stringify({
                  reason: targetReason,
                  detail: sweepStatus.detail,
                  failed_run_id: sweepStatus.failedRunId,
                  planned_points: sweepStatus.plannedCount,
                }),
                now,
                String(evRow.evidence_id),
              );
            resolvedAnyConv = true;
            continue;
          }
          const outcome = evaluateConvergenceOrder(sweepStatus.points, convAssertion);
          this.db
            .prepare(
              `UPDATE attempt_evidence
                  SET expected_json = ?, observed_json = ?, deviation_json = ?, passed = ?, observed_at = ?
                WHERE evidence_id = ?`,
            )
            .run(
              JSON.stringify(outcome.expected),
              JSON.stringify(outcome.observed),
              JSON.stringify(outcome.deviation),
              outcome.passed ? 1 : 0,
              now,
              String(evRow.evidence_id),
            );
          resolvedAnyConv = true;
        }

        if (resolvedAnyConv) {
          dirtySiblingAttempts.set(sibAttemptId, {
            attemptId: sibAttemptId,
            labRunId: sibLabRunId,
            attempt,
            version,
            reqSpec: sibReqSpec,
            resolvedSpec: sibResolvedSpec,
          });
        }
      }

      for (const item of dirtySiblingAttempts.values()) {
        finalizeSiblingAttemptVerdict(
          item.attemptId,
          item.labRunId,
          item.attempt,
          item.version,
          item.reqSpec,
          item.resolvedSpec,
        );
      }
    }

    return Array.from(reevaluatedRuns);
  }

  private hydrateCampaignRow(
    row: Record<string, unknown>,
    preloadedRunsById?: ReadonlyMap<string, LabRunRecord>,
  ): ComparisonCampaignRecord {
    const campaignId = String(row.campaign_id);
    const planNodes = (
      typeof row.plan_nodes_json === "string" && row.plan_nodes_json.trim()
        ? JSON.parse(row.plan_nodes_json)
        : []
    ) as CampaignDagNodeRecord[];
    const planEdges = (
      typeof row.plan_edges_json === "string" && row.plan_edges_json.trim()
        ? JSON.parse(row.plan_edges_json)
        : []
    ) as CampaignDagEdgeRecord[];
    const runIds = (
      typeof row.run_ids_json === "string" && row.run_ids_json.trim()
        ? JSON.parse(row.run_ids_json)
        : []
    ) as string[];

    const runsById: ReadonlyMap<string, LabRunRecord> =
      preloadedRunsById ?? this.hydrateRunsByIdsBatch(runIds, "summary");

    const metricRows = this.db
      .prepare(
        `SELECT lab_run_id, metric_key, unit, actual_value, tolerance_budget_pct
           FROM attempt_numeric_metrics m
          WHERE lab_run_id IN (${runIds.length > 0 ? runIds.map(() => "?").join(",") : "''"})
            AND ${scalarMetricSql}
          ORDER BY created_at ASC`,
      )
      .all(...runIds) as Array<{
      lab_run_id: string;
      metric_key: string;
      unit: string;
      actual_value: number;
      tolerance_budget_pct: number | null;
    }>;
    const primaryMetricByRun = new Map<
      string,
      { label: string; value: number; unit: string; budgetPct: number | null }
    >();
    for (const mr of metricRows) {
      if (!primaryMetricByRun.has(mr.lab_run_id)) {
        primaryMetricByRun.set(mr.lab_run_id, {
          label: mr.metric_key,
          value: Number(mr.actual_value),
          unit: mr.unit,
          budgetPct: mr.tolerance_budget_pct === null ? null : Number(mr.tolerance_budget_pct),
        });
      }
    }

    let total = 0;
    let completed = 0;
    let running = 0;
    let queued = 0;
    let failed = 0;
    let cancelled = 0;
    let unsupported = 0;
    let physicsPassed = 0;
    let physicsWarn = 0;
    let physicsFailed = 0;
    let physicsBlocked = 0;
    let physicsIncomplete = 0;
    let anyDiverged = false;
    let anyWarning = false;
    let anyVerified = false;

    const hydratedNodes: CampaignDagNodeRecord[] = planNodes.map((node) => {
      if (node.kind === "root" || node.kind === "aggregation") {
        return node;
      }
      total += 1;
      if (node.execution_status === "unsupported_combination") {
        unsupported += 1;
        return node;
      }
      const run = node.lab_run_id ? runsById.get(node.lab_run_id) ?? null : null;
      if (!run) {
        queued += 1;
        return node;
      }
      const latestAttempt = run.attempts[run.attempts.length - 1] ?? null;
      const execution = this.resultExecution(run);
      const runStatus: CampaignDagNodeRecord["status"] =
        run.status === "completed"
          ? run.verdict === "passed"
            ? "completed"
            : "failed"
          : run.status === "running" || run.status === "reconciling"
            ? "running"
            : run.status === "cancelled"
              ? "cancelled"
              : "queued";

      const execStatus: ExecutionStatusKind | null =
        run.execution_status ??
        (run.status === "completed"
          ? run.verdict === "timed_out"
            ? "timed_out"
            : run.verdict === "infra_error"
              ? "infra_error"
              : "completed"
          : run.status === "cancelled"
            ? "cancelled"
            : null);

      const fidStatus: FidelityStatusKind | null = run.fidelity_status ?? null;
      const physVerdict: PhysicsVerdictKind | null =
        run.physics_verdict ??
        (run.status === "completed"
          ? run.verdict === "passed"
            ? "passed"
            : run.verdict === "failed"
              ? "failed"
              : "incomplete"
          : null);

      if (run.status === "completed") {
        if (execStatus === "completed") completed += 1;
        else failed += 1;
      } else if (run.status === "running" || run.status === "reconciling") {
        running += 1;
      } else if (run.status === "cancelled") {
        cancelled += 1;
        failed += 1;
      } else {
        queued += 1;
      }

      if (fidStatus === "diverged") anyDiverged = true;
      else if (fidStatus === "warning") anyWarning = true;
      else if (fidStatus === "verified") anyVerified = true;

      if (physVerdict === "blocked_by_fidelity") physicsBlocked += 1;
      else if (physVerdict === "failed") physicsFailed += 1;
      else if (physVerdict === "incomplete") physicsIncomplete += 1;
      else if (physVerdict === "passed") {
        const pm = primaryMetricByRun.get(run.lab_run_id);
        if (pm?.budgetPct !== null && pm?.budgetPct !== undefined && pm.budgetPct > 70) {
          physicsWarn += 1;
        } else {
          physicsPassed += 1;
        }
      }

      const pm = primaryMetricByRun.get(run.lab_run_id) ?? null;
      const progressPct =
        run.status === "completed" || run.status === "cancelled"
          ? 100
          : typeof run.progress_pct === "number"
            ? run.progress_pct
            : run.status === "running"
              ? 45
              : 0;

      return {
        ...node,
        attempt_id: latestAttempt?.attempt_id ?? node.attempt_id,
        resolved_spec: execution.resolved,
        status: runStatus,
        execution_status: execStatus,
        fidelity_status: fidStatus,
        physics_verdict: physVerdict,
        verdict: run.verdict,
        progress_pct: progressPct,
        worker_id: latestAttempt?.claimed_by_worker_id ?? node.worker_id,
        host_node_id: execution.host_node_id,
        gpu_model: execution.gpu_model,
        gpu_uuid: execution.gpu_uuid,
        commit_sha:
          run.executed_commit_sha ??
          run.target_commit ??
          run.requested_commit_sha ??
          node.commit_sha ??
          null,
        duration_ms: latestAttempt?.solver_duration_ms ?? node.duration_ms,
        vram_peak_bytes: latestAttempt?.telemetry?.vram_peak_bytes ?? node.vram_peak_bytes,
        ram_peak_bytes: latestAttempt?.telemetry?.ram_peak_bytes ?? node.ram_peak_bytes,
        primary_metric_label: pm?.label ?? node.primary_metric_label,
        primary_metric_value: pm?.value ?? node.primary_metric_value,
        primary_metric_unit: pm?.unit ?? node.primary_metric_unit,
        tolerance_budget_pct: pm?.budgetPct ?? node.tolerance_budget_pct,
      };
    });

    const overallStatus: ComparisonCampaignRecord["status"] =
      total > 0 && cancelled > 0 && cancelled + unsupported >= total
        ? "cancelled"
        : total === 0 || completed + failed + unsupported >= total
          ? "completed"
          : running > 0 || completed + failed > 0
            ? "running"
            : "queued";

    const overallFidelity: FidelityStatusKind = anyDiverged
      ? "diverged"
      : anyWarning
        ? "warning"
        : anyVerified
          ? "verified"
          : "not_applicable";

    const finalNodes = hydratedNodes.map((n) => {
      if (n.kind === "root") {
        return { ...n, status: "completed" as const, progress_pct: 100 };
      }
      if (n.kind === "aggregation") {
        const aggPct =
          total > 0 ? Math.round(((completed + failed + unsupported) / total) * 100) : 100;
        const aggStatus: CampaignDagNodeRecord["status"] =
          overallStatus === "cancelled"
            ? "cancelled"
            : overallStatus === "completed"
              ? anyDiverged || physicsFailed > 0 || physicsBlocked > 0 || failed > 0
                ? "failed"
                : "completed"
              : overallStatus === "running"
                ? "running"
                : "queued";
        const aggPhysicsVerdict: PhysicsVerdictKind | null =
          overallStatus === "cancelled"
            ? "not_evaluated"
            : overallStatus !== "completed"
              ? null
              : anyDiverged || physicsBlocked > 0
                ? "blocked_by_fidelity"
                : failed > 0 || physicsFailed > 0
                  ? "failed"
                  : !anyDiverged &&
                      failed === 0 &&
                      physicsFailed === 0 &&
                      physicsBlocked === 0 &&
                      physicsIncomplete === 0 &&
                      unsupported < total &&
                      physicsPassed + physicsWarn > 0
                    ? "passed"
                    : "not_evaluated";
        return {
          ...n,
          status: aggStatus,
          fidelity_status: overallFidelity,
          physics_verdict: aggPhysicsVerdict,
          progress_pct: aggPct,
          subtitle: `${completed}/${total} ukończonych · OK: ${physicsPassed + physicsWarn} · Błędy: ${physicsFailed + physicsBlocked}`,
        };
      }
      return n;
    });

    return {
      campaign_id: campaignId,
      scenario_id: String(row.scenario_id),
      version_id: String(row.version_id),
      title: String(row.title),
      target_ref_kind: isTargetRefKind(row.target_ref_kind) ? row.target_ref_kind : null,
      target_ref: row.target_ref === null ? null : String(row.target_ref),
      target_checkout: row.target_checkout === null ? null : String(row.target_checkout),
      target_commit_sha: row.target_commit_sha === null ? null : String(row.target_commit_sha),
      target_node_id: row.target_node_id === null ? null : String(row.target_node_id),
      target_dirty: Boolean(Number(row.target_dirty ?? 0)),
      baseline_mode: row.baseline_mode as ComparisonCampaignRecord["baseline_mode"],
      baseline_run_id: row.baseline_run_id === null ? null : String(row.baseline_run_id),
      sweep_param_name: row.sweep_param_name === null ? null : String(row.sweep_param_name),
      sweep_param_unit: row.sweep_param_unit === null ? null : String(row.sweep_param_unit),
      status: overallStatus,
      execution_summary: {
        total,
        completed,
        running,
        queued,
        failed,
        unsupported,
      },
      fidelity_status: overallFidelity,
      physics_summary: {
        passed: physicsPassed,
        warn: physicsWarn,
        failed: physicsFailed,
        blocked: physicsBlocked,
      },
      run_ids: runIds,
      nodes: finalNodes,
      edges: planEdges,
      requested_by: String(row.requested_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  private refreshCampaignForRun(labRunId: string): void {
    const campaignIds = this.findCampaignIdsReferencingRunInternal(labRunId);
    if (campaignIds.length === 0) return;
    const now = nowIso();
    for (const campId of campaignIds) {
      const campaign = this.getCampaignDetail(campId);
      if (!campaign) continue;
      this.db
        .prepare("UPDATE comparison_campaigns SET status = ?, updated_at = ? WHERE campaign_id = ?")
        .run(campaign.status, now, campaign.campaign_id);
      this.emitStream(
        "campaign.updated",
        { campaign },
        { lab_run_id: labRunId },
      );
    }
  }

  createComparisonCampaign(
    scenarioId: string,
    input: CreateCampaignInput & { readonly target_dirty?: boolean },
  ): ComparisonCampaignRecord {
    const scenario = this.getScenario(scenarioId);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }
    if (input.variants !== undefined && !Array.isArray(input.variants)) {
      throw new ValidationError("Pole variants musi być tablicą wariantów solvera.", [
        { field: "variants", code: "INVALID_VARIANTS", message: "Oczekiwano tablicy variants." },
      ]);
    }
    if (
      input.sweep_points !== undefined &&
      input.sweep_points !== null &&
      !Array.isArray(input.sweep_points)
    ) {
      throw new ValidationError("Pole sweep_points musi być tablicą punktów sweep.", [
        { field: "sweep_points", code: "INVALID_SWEEP_POINTS", message: "Oczekiwano tablicy sweep_points." },
      ]);
    }
    const pinnedVersionId =
      input.version_id?.trim() || scenario.active_version_id || scenario.latest_version_id;
    const version = this.getVersion(pinnedVersionId);
    if (!version || version.scenario_id !== scenario.scenario_id) {
      throw new NotFoundError(
        `Wersja '${pinnedVersionId}' nie należy do scenariusza '${scenario.scenario_id}'.`,
      );
    }

    const variants =
      Array.isArray(input.variants)
        ? input.variants
        : version.default_variants && version.default_variants.length > 0
          ? version.default_variants
          : [
              {
                variant_id: "fdm-cpu-fp64",
                label: "FDM CPU FP64",
                enabled: true,
                spec: {
                  engine: "fullmag" as const,
                  discretization: "fdm" as const,
                  device: "cpu" as const,
                  precision: "double" as const,
                  execution_mode: "strict" as const,
                },
              },
            ];

    const versionFiles = new Set(version.package_files);
    const studyPyFile = this.readVersionPackageFile(version.version_id, version.entrypoint);
    const refMx3File = versionFiles.has("reference.mx3")
      ? this.readVersionPackageFile(version.version_id, "reference.mx3")
      : null;

    const requiresMumaxOracle = hasOracleParityAssertions(version.manifest.assertions);
    if (requiresMumaxOracle) {
      if (!refMx3File) {
        throw new ValidationError(
          "Scenariusz zawiera kryteria parity.close (oracle_mumax3), ale pakiet nie zawiera pliku reference.mx3.",
        );
      }
      if (input.include_mumax3_oracle === false) {
        throw new ValidationError(
          "Scenariusz zawiera kryteria parity.close (oracle_mumax3) — wyłączenie MuMax3 Oracle zablokowałoby ocenę wariantów (BASELINE_PENDING).",
        );
      }
    }
    const effectiveIncludeMumaxOracle = requiresMumaxOracle
      ? (input.include_mumax3_oracle ?? true)
      : Boolean(input.include_mumax3_oracle);

    input = { ...input, ...resolveCampaignSweep(version.manifest, input) };
    const plan = renderVariantPlan(
      {
        study_py: studyPyFile?.content ?? "",
        reference_mx3: refMx3File?.content ?? null,
        variants,
        include_mumax3_oracle: effectiveIncludeMumaxOracle,
        mumax3_include_sweep: input.mumax3_include_sweep,
        mumax3_force_rerun: input.mumax3_force_rerun,
        sweep_param_name: input.sweep_param_name ?? null,
        sweep_param_unit: input.sweep_param_unit ?? null,
        sweep_points: input.sweep_points,
      },
      this.listRunnerNodes(),
    );

    if (plan.total_simulations === 0) {
      throw new ValidationError(
        "Kampania musi zawierać co najmniej jeden aktywny wariant solvera lub MuMax3 Oracle.",
      );
    }

    const targetDirty = Boolean(input.target_dirty);
    const idemKey =
      typeof input.idempotency_key === "string" && input.idempotency_key.trim().length > 0
        ? input.idempotency_key.trim()
        : null;
    const title =
      typeof input.title === "string" && input.title.trim().length > 0
        ? input.title.trim()
        : `${scenario.title} — kampania (${plan.runnable_simulations} symulacji)`;
    const requestedBy =
      typeof input.requested_by === "string" && input.requested_by.trim().length > 0
        ? input.requested_by.trim()
        : "operator";
    const baselineMode: ComparisonCampaignRecord["baseline_mode"] =
      input.baseline_mode ??
      (effectiveIncludeMumaxOracle ? "oracle_mumax3" : "baseline_variant");
    const requestPayloadHash = sha256Json({
      scenario_id: scenario.scenario_id,
      version_id: version.version_id,
      title,
      target_ref_kind: input.target_ref_kind ?? null,
      target_ref: input.target_ref ?? null,
      target_checkout: input.target_checkout ?? null,
      target_commit: input.target_commit ?? null,
      target_node_id: input.target_node_id ?? null,
      target_dirty: targetDirty,
      provision_mode: input.provision_mode ?? null,
      force_rerun: Boolean(input.force_rerun),
      include_mumax3_oracle: effectiveIncludeMumaxOracle,
      mumax3_include_sweep: Boolean(input.mumax3_include_sweep),
      mumax3_force_rerun: Boolean(input.mumax3_force_rerun),
      baseline_mode: baselineMode,
      sweep_param_name: input.sweep_param_name ?? null,
      sweep_param_unit: input.sweep_param_unit ?? null,
      sweep_points: input.sweep_points ?? [],
      variants,
    });

    const resolveExistingByIdempotencyKey = (): { campaignId: string; reused: true } | null => {
      if (!idemKey) return null;
      const existing = this.db
        .prepare(
          "SELECT campaign_id, scenario_id, request_payload_hash FROM comparison_campaigns WHERE idempotency_key = ?",
        )
        .get(idemKey) as
        | { campaign_id: string; scenario_id: string; request_payload_hash: string | null }
        | undefined;
      if (!existing) return null;
      if (
        existing.scenario_id !== scenario.scenario_id ||
        (existing.request_payload_hash !== null &&
          existing.request_payload_hash !== requestPayloadHash)
      ) {
        throw new ConflictError(
          "Powtórzony klucz idempotencji z inną treścią żądania kampanii.",
          "IDEMPOTENCY_CONFLICT",
        );
      }
      return { campaignId: existing.campaign_id, reused: true };
    };

    let outcome: { campaignId: string; reused: boolean };
    try {
      outcome = this.runInTransaction(() => {
        const existingHit = resolveExistingByIdempotencyKey();
        if (existingHit) {
          return existingHit;
        }

        const campaignId = `cmp_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
        const now = nowIso();
        mkdirSync(path.resolve(this.artifactsDir, "campaigns", campaignId, "variants"), {
          recursive: true,
        });

        const planNodes: CampaignDagNodeRecord[] = [
          {
            node_id: "root",
            kind: "root",
            branch_id: "root",
            branch_label: "Definicja badania",
            title: `${scenario.title} (${version.version_id})`,
            subtitle: input.target_ref
              ? `${input.target_ref}${input.target_commit ? ` @ ${input.target_commit.slice(0, 8)}` : ""}`
              : version.version_id,
            lab_run_id: null,
            attempt_id: null,
            spec: null,
            resolved_spec: null,
            status: "completed",
            execution_status: "completed",
            fidelity_status: null,
            physics_verdict: null,
            verdict: null,
            progress_pct: 100,
            worker_id: null,
            duration_ms: null,
            vram_peak_bytes: null,
            ram_peak_bytes: null,
            cache_hit: false,
            primary_metric_label: null,
            primary_metric_value: null,
            primary_metric_unit: null,
            tolerance_budget_pct: null,
          },
        ];

        const planEdges: CampaignDagEdgeRecord[] = [];
        const runIds: string[] = [];
        let baselineRunId: string | null = null;
        const prevNodeByBranch = new Map<string, string>();
        const branchLastNode = new Map<string, { nodeId: string; isOracle: boolean }>();

        for (const job of plan.jobs) {
          const isOracle = job.spec.engine === "mumax3";
          const branchId = job.variant_id;

          if (job.blocked) {
            const scriptSha = sha256Buffer(Buffer.from(job.effective_script, "utf8"));
            const enrichedSpec: SolverExecutionSpec = {
              ...job.spec,
              script_path: job.script_filename,
              effective_script_sha256: scriptSha,
            };
            planNodes.push({
              node_id: job.node_id,
              kind: isOracle ? "oracle" : "variant_run",
              branch_id: branchId,
              branch_label: job.label,
              title: job.label,
              subtitle: job.block_reason ?? "Zablokowane przez planner",
              lab_run_id: null,
              attempt_id: null,
              spec: enrichedSpec,
              resolved_spec: null,
              status: "failed",
              execution_status: "unsupported_combination",
              fidelity_status: "not_applicable",
              physics_verdict: "not_evaluated",
              verdict: null,
              progress_pct: 100,
              worker_id: null,
              duration_ms: null,
              vram_peak_bytes: null,
              ram_peak_bytes: null,
              cache_hit: false,
              primary_metric_label: null,
              primary_metric_value: null,
              primary_metric_unit: null,
              tolerance_budget_pct: null,
            });
          } else {
            const persistedScript =
              job.script_filename === "reference.mx3" &&
              refMx3File !== null &&
              refMx3File.content === job.effective_script
                ? { scriptPath: "reference.mx3", scriptSha: refMx3File.sha256 }
                : this.persistCampaignScriptInternal(
                    campaignId,
                    job.node_id,
                    job.script_filename,
                    job.effective_script,
                    job.job_index,
                  );
            const enrichedSpec: SolverExecutionSpec = {
              ...job.spec,
              script_path: persistedScript.scriptPath,
              effective_script_sha256: persistedScript.scriptSha,
            };
            const enqueued = this.enqueueRun({
              scenario_id: scenario.scenario_id,
              version_id: version.version_id,
              environment_id: job.target_environment_id,
              requested_profile: solverSpecToProfileKey(enrichedSpec),
              requested_lane: solverSpecToLane(enrichedSpec),
              requested_solver_spec: enrichedSpec,
              campaign_id: campaignId,
              campaign_node_id: job.node_id,
              sweep_param_name: enrichedSpec.sweep_param_name ?? null,
              sweep_param_value: enrichedSpec.sweep_param_value ?? null,
              target_checkout: input.target_checkout ?? null,
              target_commit: input.target_commit ?? null,
              requested_target_kind: input.target_ref_kind ?? null,
              requested_ref: input.target_ref ?? null,
              requested_node_id: input.target_node_id ?? null,
              target_dirty: targetDirty,
              provision_mode: input.provision_mode ?? null,
              force_rerun:
                isOracle ? Boolean(input.mumax3_force_rerun) : Boolean(input.force_rerun),
              requested_by: requestedBy,
            });
            runIds.push(enqueued.run.lab_run_id);
            if (baselineMode === "oracle_mumax3" && isOracle && !baselineRunId) {
              baselineRunId = enqueued.run.lab_run_id;
            } else if (!baselineRunId && !isOracle) {
              baselineRunId = enqueued.run.lab_run_id;
            }

            planNodes.push({
              node_id: job.node_id,
              kind: isOracle ? "oracle" : "variant_run",
              branch_id: branchId,
              branch_label: job.variant_id,
              title: job.label,
              subtitle: job.preferred_worker_hint,
              lab_run_id: enqueued.run.lab_run_id,
              attempt_id: enqueued.run.attempts[0]?.attempt_id ?? null,
              spec: enrichedSpec,
              resolved_spec: enqueued.run.resolved_solver_spec ?? null,
              status:
                enqueued.run.status === "completed"
                  ? enqueued.run.verdict === "passed"
                    ? "completed"
                    : "failed"
                  : enqueued.run.status === "running"
                    ? "running"
                    : "queued",
              execution_status: enqueued.run.execution_status ?? null,
              fidelity_status: enqueued.run.fidelity_status ?? null,
              physics_verdict: enqueued.run.physics_verdict ?? null,
              verdict: enqueued.run.verdict,
              progress_pct: enqueued.run.status === "completed" ? 100 : 0,
              worker_id: enqueued.run.attempts[0]?.claimed_by_worker_id ?? null,
              duration_ms: enqueued.run.attempts[0]?.solver_duration_ms ?? null,
              vram_peak_bytes: null,
              ram_peak_bytes: null,
              cache_hit: enqueued.reused && enqueued.dedup_status === "cache_hit",
              primary_metric_label: null,
              primary_metric_value: null,
              primary_metric_unit: null,
              tolerance_budget_pct: null,
            });
          }

          const prevNode = prevNodeByBranch.get(branchId);
          if (prevNode) {
            planEdges.push({
              from_node_id: prevNode,
              to_node_id: job.node_id,
              style: isOracle ? "reference_dashed" : "solid",
            });
          } else {
            planEdges.push({
              from_node_id: "root",
              to_node_id: job.node_id,
              style: isOracle ? "reference_dashed" : "solid",
            });
          }
          prevNodeByBranch.set(branchId, job.node_id);
          branchLastNode.set(branchId, { nodeId: job.node_id, isOracle });
        }

        planNodes.push({
          node_id: "aggregation",
          kind: "aggregation",
          branch_id: "aggregation",
          branch_label: "Agregacja i zbieżność",
          title: "Agregacja, parytet i krzywa zbieżności",
          subtitle: `Oczekuje na ${plan.runnable_simulations} uruchomień`,
          lab_run_id: null,
          attempt_id: null,
          spec: null,
          resolved_spec: null,
          status: "queued",
          execution_status: null,
          fidelity_status: null,
          physics_verdict: null,
          verdict: null,
          progress_pct: 0,
          worker_id: null,
          duration_ms: null,
          vram_peak_bytes: null,
          ram_peak_bytes: null,
          cache_hit: false,
          primary_metric_label: null,
          primary_metric_value: null,
          primary_metric_unit: null,
          tolerance_budget_pct: null,
        });

        for (const { nodeId, isOracle } of branchLastNode.values()) {
          planEdges.push({
            from_node_id: nodeId,
            to_node_id: "aggregation",
            style: isOracle ? "reference_dashed" : "solid",
          });
        }

        this.db
          .prepare(
            `INSERT INTO comparison_campaigns (
              campaign_id, scenario_id, version_id, title,
              target_ref_kind, target_ref, target_checkout, target_commit_sha, target_node_id,
              target_dirty, baseline_mode, baseline_run_id, sweep_param_name, sweep_param_unit,
              status, plan_nodes_json, plan_edges_json, run_ids_json,
              requested_by, idempotency_key, request_payload_hash, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'queued', ?, ?, ?, ?, ?, ?, ?, ?)`,
          )
          .run(
            campaignId,
            scenario.scenario_id,
            version.version_id,
            title,
            input.target_ref_kind ?? null,
            input.target_ref ?? null,
            input.target_checkout ?? null,
            input.target_commit ?? null,
            input.target_node_id ?? null,
            targetDirty ? 1 : 0,
            baselineMode,
            baselineRunId,
            input.sweep_param_name ?? null,
            input.sweep_param_unit ?? null,
            JSON.stringify(planNodes),
            JSON.stringify(planEdges),
            JSON.stringify(runIds),
            requestedBy,
            idemKey,
            requestPayloadHash,
            now,
            now,
          );

        return { campaignId, reused: false };
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (idemKey && /UNIQUE constraint failed/i.test(msg)) {
        const existingHit = resolveExistingByIdempotencyKey();
        if (existingHit) {
          outcome = existingHit;
        } else {
          throw err;
        }
      } else {
        throw err;
      }
    }

    const campaign = this.getCampaignDetail(outcome.campaignId)!;
    if (!outcome.reused) {
      this.emitStream("campaign.updated", { campaign });
    }
    return campaign;
  }

  createScenarioCampaign(
    input: CreateCampaignInput & { readonly scenario_id: string; readonly target_dirty?: boolean },
  ): ComparisonCampaignRecord {
    const scenarioId = typeof input?.scenario_id === "string" ? input.scenario_id.trim() : "";
    if (!scenarioId) {
      throw new ValidationError("Pole scenario_id jest wymagane do utworzenia kampanii.");
    }
    return this.createComparisonCampaign(scenarioId, input);
  }

  listScenarioCampaigns(scenarioId: string, limit = 20, versionId: string | null = null): ComparisonCampaignRecord[] {
    this.reconcileExpiredLeases();
    const safeLimit = Math.max(1, Math.min(100, Math.round(limit)));
    const rows = this.db
      .prepare(
        `SELECT * FROM comparison_campaigns
          WHERE scenario_id = ? AND (? IS NULL OR version_id = ?)
          ORDER BY created_at DESC, rowid DESC
          LIMIT ?`,
      )
      .all(scenarioId, versionId, versionId, safeLimit) as Record<string, unknown>[];
    if (rows.length === 0) return [];

    const allRunIds: string[] = [];
    for (const row of rows) {
      if (typeof row.run_ids_json === "string" && row.run_ids_json.trim()) {
        try {
          const parsed = JSON.parse(row.run_ids_json) as unknown;
          if (Array.isArray(parsed)) {
            for (const rid of parsed) {
              if (typeof rid === "string" && rid.trim()) {
                allRunIds.push(rid.trim());
              }
            }
          }
        } catch {
          // Ignore malformed run_ids_json
        }
      }
    }
    const preloadedRunsById = this.hydrateRunsByIdsBatch(allRunIds, "summary");
    return rows.map((row) => this.hydrateCampaignRow(row, preloadedRunsById));
  }

  getCampaignDetail(campaignId: string): ComparisonCampaignRecord | null {
    this.reconcileExpiredLeases();
    const row = this.db
      .prepare("SELECT * FROM comparison_campaigns WHERE campaign_id = ?")
      .get(campaignId) as Record<string, unknown> | undefined;
    return row ? this.hydrateCampaignRow(row) : null;
  }

  private readParsedSeriesForRun(run: LabRunRecord): ParsedSeriesTable | null {
    const latestAttempt = run.attempts[run.attempts.length - 1];
    if (!latestAttempt) return null;
    const priorityPaths = [
      "series.json",
      "output/series.json",
      "table.txt",
      "output/table.txt",
      "scalars.csv",
      "output/scalars.csv",
      "table.csv",
      "output/table.csv",
    ];
    for (const rel of priorityPaths) {
      const art = latestAttempt.artifacts.find(
        (a) => a.relative_path.toLowerCase() === rel,
      );
      if (!art) continue;
      const file = this.readAttemptArtifactFile(latestAttempt.attempt_id, art.relative_path);
      if (!file) continue;
      const parsed = parseSeriesArtifact(file.content.toString("utf8"), art.relative_path);
      if (parsed && parsed.xValues.length > 0) return parsed;
    }
    return null;
  }

  private resultExecution(run: LabRunRecord) {
    const attempt = run.attempts.at(-1);
    // Older workers only populated the run. Never carry that execution proof
    // forward to a different attempt after a retry.
    const legacy = run.attempts.length <= 1 ? run : null;
    const resolved = attempt?.resolved_solver_spec ?? legacy?.resolved_solver_spec ?? null;
    const request = attempt?.requested_solver_spec ?? run.requested_solver_spec;
    const gpuUuid =
      attempt?.confirmed_gpu_uuid ??
      legacy?.confirmed_gpu_uuid ??
      attempt?.allocated_gpu_uuid ??
      legacy?.allocated_gpu_uuid ??
      null;
    const gpuModel = reportedGpuModel(resolved, attempt?.confirmed_gpu_model ?? legacy?.confirmed_gpu_model);
    const device =
      resolved?.device ??
      attempt?.device ??
      legacy?.device ??
      (isRealGpuUuid(gpuUuid) || gpuModel ? "gpu" : null);
    return {
      request, resolved, device,
      precision: resolved?.precision ?? null,
      requested_device: request?.device ?? attempt?.device ?? run.device ?? null,
      requested_precision: request?.precision ?? attempt?.precision ?? run.precision ?? null,
      host_node_id: resolved?.host_node_id ?? attempt?.allocated_node_id ?? legacy?.allocated_node_id ?? run.machine_id ?? null,
      gpu_model: gpuModel,
      gpu_uuid: device === "cpu" ? null : gpuUuid,
    };
  }

  compareStudyResults(params: {
    scenarioId: string;
    campaignId?: string | null;
    runIds?: readonly string[];
    metricKey?: string | null;
    baselineRunId?: string | null;
  }): StudyResultsComparisonResponse {
    const scenario = this.getScenario(params.scenarioId);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${params.scenarioId}'.`);
    }

    const explicit = params.runIds?.length ? [...new Set(params.runIds)] : null;
    const resolvedCampaignId = params.campaignId?.trim() ||
      (explicit ? null : this.listScenarioCampaigns(params.scenarioId, 1)[0]?.campaign_id ?? null);
    const campaign = resolvedCampaignId ? this.getCampaignDetail(resolvedCampaignId) : null;
    if (resolvedCampaignId && (!campaign || campaign.scenario_id !== params.scenarioId)) {
      throw new NotFoundError(`Nie znaleziono kampanii '${resolvedCampaignId}' w tym badaniu.`);
    }
    const campaignBaselineId = campaign?.baseline_run_id ?? null;
    const campaignVersionId = campaign?.version_id ?? null;
    const targetRunIds = explicit ?? campaign?.run_ids ?? this.db.prepare(
      "SELECT lab_run_id FROM lab_runs WHERE scenario_id = ? ORDER BY created_at DESC LIMIT 12",
    ).all(params.scenarioId).map(r => String(r.lab_run_id));
    const runs = targetRunIds.map(id => {
      const run = this.getRun(id);
      // A pinned campaign can reference a cached oracle run from an earlier study.
      if (!run || (campaign ? !campaign.run_ids.includes(id) : run.scenario_id !== params.scenarioId)) {
        throw new NotFoundError(`Nie znaleziono uruchomienia '${id}' w wybranym badaniu lub kampanii.`);
      }
      return run;
    });

    const parsedByRunId = new Map<string, ParsedSeriesTable>();
    const allChannelKeys = new Set<string>();
    const unqualifiedRuns = new Set<string>();
    const checkEvidence = this.db.prepare(
      `SELECT 1 FROM run_attempts a WHERE a.attempt_id = ?
         AND ((a.solver_engine IS NOT 'mumax3' AND ${eligibleMeasurementSql}) OR (${eligibleOracleAttemptSql}))`,
    );
    for (const run of runs) {
      if (!checkEvidence.get(run.attempts.at(-1)?.attempt_id ?? null)) {
        unqualifiedRuns.add(run.lab_run_id);
      }
      const parsed = this.readParsedSeriesForRun(run);
      if (parsed) {
        parsedByRunId.set(run.lab_run_id, parsed);
        for (const ch of Object.keys(parsed.columns)) {
          allChannelKeys.add(ch);
        }
      }
    }

    // Series, scalar observations and GPU evidence must belong to the same attempt.
    const scalarMetricsRows =
      runs.length > 0
        ? (this.db
            .prepare(
              `SELECT * FROM attempt_numeric_metrics m
                WHERE attempt_id IN (${runs.map(() => "?").join(",")})
                  AND ${scalarMetricSql}
                ORDER BY created_at ASC`,
            )
            .all(...runs.map((r) => r.attempts.at(-1)?.attempt_id ?? null)) as Record<string, unknown>[])
        : [];
    const scalarMap = new Map<
      string,
      {
        metricKey: string;
        unit: string;
        expected: number | null;
        byRun: Record<
          string,
          {
            actual: number;
            abs_error: number | null;
            rel_error: number | null;
            tolerance_budget_pct: number | null;
          }
        >;
      }
    >();
    for (const row of scalarMetricsRows) {
      const mk = String(row.metric_key);
      allChannelKeys.add(mk);
      const unit = String(row.unit ?? "1");
      const key = JSON.stringify([mk, unit]);
      let entry = scalarMap.get(key);
      if (!entry) {
        entry = {
          metricKey: mk,
          unit,
          expected: row.expected_value === null ? null : Number(row.expected_value),
          byRun: {},
        };
        scalarMap.set(key, entry);
      } else if (entry.expected !== row.expected_value) {
        entry.expected = null;
      }
      entry.byRun[String(row.lab_run_id)] = {
        actual: Number(row.actual_value),
        abs_error: row.abs_error === null ? null : Number(row.abs_error),
        rel_error: row.rel_error === null ? null : Number(row.rel_error),
        tolerance_budget_pct:
          row.tolerance_budget_pct === null ? null : Number(row.tolerance_budget_pct),
      };
    }

    const availableMetrics = [...allChannelKeys];
    const selectedMetric = params.metricKey?.trim() ||
      [...parsedByRunId.values()].flatMap((p) => Object.keys(p.columns))[0] || availableMetrics[0] || "mz";
    const scalars = [...scalarMap.values()].filter((row) => row.metricKey === selectedMetric);
    const hasMetric = (run: LabRunRecord) =>
      Boolean(parsedByRunId.get(run.lab_run_id)?.columns[selectedMetric]) ||
      scalars.some((row) => row.byRun[run.lab_run_id] !== undefined);

    // Keep an explicit reference even when it cannot supply this metric. Silently
    // substituting a candidate would let it compare against itself.
    const preferredId = params.baselineRunId || campaignBaselineId;
    const selectedBaseline = preferredId
      ? runs.find((r) => r.lab_run_id === preferredId)
      : runs.find((r) => r.solver_engine === "mumax3" && !unqualifiedRuns.has(r.lab_run_id) && hasMetric(r)) ??
        runs.find((r) => r.solver_engine === "mumax3") ??
        runs.find((r) => {
          const { resolved, device } = this.resultExecution(r);
          return resolved?.discretization === "fdm" && device === "cpu" && hasMetric(r);
        }) ??
        runs.find(hasMetric);
    const baselineRun = selectedBaseline && hasMetric(selectedBaseline) && !unqualifiedRuns.has(selectedBaseline.lab_run_id)
      && (selectedBaseline.solver_engine === "mumax3" || selectedBaseline.verdict === "passed")
      ? selectedBaseline : null;
    const axisSeries = selectedBaseline ? parsedByRunId.get(selectedBaseline.lab_run_id) : undefined;
    const baselineChannel = axisSeries?.columns[selectedMetric];
    const scalarRow = selectedBaseline ? scalars.find((row) => row.byRun[selectedBaseline.lab_run_id]) : undefined;
    const baselineScalar = baselineRun ? scalarRow?.byRun[baselineRun.lab_run_id] : undefined;
    const unit = axisSeries?.units[selectedMetric] ?? scalarRow?.unit ?? "1";

    // A tolerance belongs to one field and unit of the pinned study.
    const versionId = campaignVersionId ?? selectedBaseline?.version_id;
    const pinnedVersion = (versionId ? this.getVersion(versionId) : null) ?? scenario.latest_version;
    const rules = pinnedVersion.manifest.assertions.filter((a): a is NumericCloseAssertion | ParityCloseAssertion =>
      (a.kind === "numeric.close" || a.kind === "parity.close") &&
      a.actual.field === selectedMetric && a.unit === unit);
    const rule = rules.length === 1 ? rules[0] : null;
    const atol = rule?.atol ?? null;
    const rtol = rule?.rtol ?? null;
    const baselineDuration =
      baselineRun?.attempts[baselineRun.attempts.length - 1]?.solver_duration_ms ?? null;

    // One chart has one reference. A fixed reference (e.g. an unswept oracle)
    // applies to every point. A swept reference only applies at its own input.
    const sweepPoint = (run: LabRunRecord) => {
      const attempt = run.attempts.at(-1);
      const spec = attempt?.requested_solver_spec ?? run.requested_solver_spec;
      const name = spec?.sweep_param_name?.trim() || attempt?.sweep_param_name?.trim() || run.sweep_param_name?.trim();
      const unit = spec?.sweep_param_unit?.trim() || null;
      const value = spec?.sweep_param_numeric ?? null;
      const label = spec?.sweep_param_value?.trim() || attempt?.sweep_param_value?.trim() || run.sweep_param_value?.trim();
      return name || unit || value !== null || label ? { name, unit, value, label } : null;
    };
    const referencePoint = baselineRun && sweepPoint(baselineRun);
    const matchesReferencePoint = (run: LabRunRecord) => {
      if (!referencePoint || run === baselineRun) return true;
      const point = sweepPoint(run);
      if (!point || !referencePoint.name || referencePoint.name !== point.name || referencePoint.unit !== point.unit) {
        return false;
      }
      // Input values are exact, even for femtosecond steps expressed in seconds.
      // Without a declared unit the text can be the only record of the unit.
      if (referencePoint.value !== null || point.value !== null) {
        return Number.isFinite(referencePoint.value) && referencePoint.value === point.value &&
          (referencePoint.unit !== null || referencePoint.label === point.label);
      }
      return Boolean(referencePoint.label && referencePoint.label === point.label);
    };

    const channels: AlignedSeriesChannel[] = [];
    let baselineXValues: readonly number[] = [];
    for (const run of runs) {
      const attempt = run.attempts[run.attempts.length - 1] ?? null;
      const runSeries = parsedByRunId.get(run.lab_run_id);
      const runChan = runSeries?.columns[selectedMetric];
      const execution = this.resultExecution(run);
      const { request, resolved, device, precision } = execution;
      const engine = resolved?.engine ?? run.solver_engine ?? request?.engine ?? "fullmag";
      const disc = resolved?.discretization ?? null;
      const label = request?.label?.trim() || request?.variant_id?.trim() || [
        engine === "mumax3" ? "MuMax3" : "Fullmag", disc?.toUpperCase(), device?.toUpperCase(),
        precision === "single" ? "FP32" : precision === "double" ? "FP64" : null,
      ].filter(Boolean).join(" ");
      const durationMs = attempt?.solver_duration_ms ?? null;
      const channelCommitSha =
        run.executed_commit_sha ?? run.target_commit ?? run.requested_commit_sha ?? null;

      const curve = axisSeries && runSeries && baselineChannel && runChan &&
        axisSeries.xKey === runSeries.xKey && axisSeries.xLabel === runSeries.xLabel &&
        axisSeries.xUnit === runSeries.xUnit && runSeries.units[selectedMetric] === unit
        ? {
            baseline: { x: axisSeries.xValues, y: baselineChannel },
            candidate: { x: runSeries.xValues, y: runChan },
          }
        : null;
      // Use the same norm and tolerance rules for a single scalar sample. Its
      // coordinate stays internal. Never mix a curve with a scalar of the same name.
      const scalar = !baselineChannel && !runChan ? scalarRow?.byRun[run.lab_run_id] : undefined;
      const samples = curve ?? (scalar && baselineScalar ? {
        baseline: { x: [0], y: [baselineScalar.actual] },
        candidate: { x: [0], y: [scalar.actual] },
      } : null);
      // Qualified tolerance failures can still have other fields in agreement.
      const runDisqualified = unqualifiedRuns.has(run.lab_run_id) || run.fidelity_status === "diverged";
      const sweepMismatch = samples !== null && !runDisqualified && !matchesReferencePoint(run);
      const canCompare = baselineRun !== null && !runDisqualified && !sweepMismatch;
      const comparison = canCompare && samples
        ? alignAndCompareSeries(samples.baseline, samples.candidate, { atol, rtol })
        : null;
      const rawSeries = !canCompare ? curve?.candidate : null;
      const xs = rawSeries?.x ?? (curve && comparison ? comparison.xValues : []);
      if (run.lab_run_id === baselineRun?.lab_run_id) baselineXValues = xs;
      channels.push({
        run_id: run.lab_run_id,
        label,
        solver_engine: engine,
        discretization: disc,
        device,
        precision,
        requested_device: execution.requested_device,
        requested_precision: execution.requested_precision,
        is_baseline: run.lab_run_id === baselineRun?.lab_run_id,
        comparison_issue: sweepMismatch ? "sweep_mismatch" : null,
        x_values: xs,
        commit_sha: channelCommitSha,
        host_node_id: execution.host_node_id,
        gpu_model: execution.gpu_model,
        gpu_uuid: execution.gpu_uuid,
        y_values: rawSeries?.y ?? comparison?.candidateY ?? (scalar ? [scalar.actual] : []),
        delta_values: comparison?.deltaValues ?? [],
        max_abs_error: comparison?.maxAbsError ?? null,
        l2_error: comparison?.l2Error ?? null,
        rel_l2_error: comparison?.relL2Error ?? null,
        rms_error: comparison?.rmsError ?? null,
        tolerance_budget_pct: comparison?.toleranceBudgetPct ?? null,
        passed: runDisqualified ? false : comparison?.passed ?? null,
        duration_ms: durationMs,
        speedup_vs_baseline: comparison && baselineDuration && durationMs && durationMs > 0
          ? baselineDuration / durationMs : null,
        vram_peak_bytes: attempt?.telemetry?.vram_peak_bytes ?? null,
        ram_peak_bytes: attempt?.telemetry?.ram_peak_bytes ?? null,
        execution_status: run.execution_status ?? null,
        fidelity_status: run.fidelity_status ?? null,
        physics_verdict: run.physics_verdict ?? null,
      });
    }

    return {
      scenario_id: params.scenarioId,
      campaign_id: resolvedCampaignId,
      metric_key: selectedMetric,
      x_label: axisSeries?.xLabel ?? "t",
      x_unit: axisSeries?.xUnit ?? "s",
      y_unit: unit,
      baseline_run_id: baselineRun?.lab_run_id ?? null,
      x_values: baselineXValues,
      atol,
      rtol,
      available_metrics: availableMetrics,
      channels,
      scalar_rows: [...scalarMap.values()].map((val) => ({
        metric_key: val.metricKey,
        unit: val.unit,
        expected_value: val.expected,
        values_by_run_id: val.byRun,
      })),
    };
  }

  private metricRevisions(scenarioId: string): Map<string, MetricRevision> {
    const versions = this.db.prepare(
      "SELECT version_id, version_number, study_family, assertions_json FROM scenario_versions WHERE scenario_id = ?",
    ).all(scenarioId);
    return new Map(versions.map((v) => [String(v.version_id), {
      version_number: Number(v.version_number),
      study_family: v.study_family === null ? null : String(v.study_family),
      assertions: JSON.parse(String(v.assertions_json)) as ScenarioManifestV1["assertions"],
    }]));
  }

  getStudyConvergence(params: {
    scenarioId: string;
    campaignId?: string | null;
    metricKey?: string | null;
  }): StudyConvergenceResponse {
    const revisions = this.metricRevisions(params.scenarioId);
    if (!revisions.size) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${params.scenarioId}'.`);
    }
    const campaignId = params.campaignId?.trim() || this.listScenarioCampaigns(params.scenarioId, 1)[0]?.campaign_id || null;
    const campaign = campaignId ? this.getCampaignDetail(campaignId) : null;
    if (campaignId && (!campaign || campaign.scenario_id !== params.scenarioId)) {
      throw new NotFoundError(`Nie znaleziono kampanii '${campaignId}' w tym badaniu.`);
    }

    // A campaign can reuse a previously qualified run. Membership comes from
    // the frozen run list, never from another campaign's mutable latest state.
    const rows = this.db.prepare(
      studyMetricSelect + `
        AND m.sweep_param_numeric IS NOT NULL
        AND (? IS NULL OR (m.version_id = ? AND m.lab_run_id IN (SELECT value FROM json_each(?))))
      ORDER BY m.sweep_param_numeric DESC, m.created_at ASC, m.attempt_id`,
    ).all(params.scenarioId, campaignId, campaign?.version_id ?? null, JSON.stringify(campaign?.run_ids ?? [])) as unknown as StudyMetricRow[];
    const availableMetrics = [...new Set(rows.filter((r) =>
      metricError(r, revisions.get(r.version_id)!) !== null).map((r) => r.metric_key))];
    const metric = params.metricKey?.trim() || availableMetrics[0] || "error";
    const selected = rows.filter((r) => r.metric_key === metric);
    const grouped = new Map<string, {
      identity: ReturnType<typeof metricIdentity>["identity"];
      commit: string | null;
      points: Array<ConvergenceOrderSeries["points"][number]>;
    }>();
    let name = campaign?.sweep_param_name?.trim() || "";
    let unit = campaign?.sweep_param_unit?.trim() || "";
    let metricUnit = "";
    let excluded = 0;
    for (const row of selected) {
      const revision = revisions.get(row.version_id)!;
      const { identity, comparable, sweep_param_numeric: value } = metricIdentity(row, revision, "convergence");
      const measurement = metricError(row, revision);
      if (!row.eligible || !comparable || !measurement || value === null || value <= 0 ||
          !identity.sweep_param_name || !identity.sweep_param_unit ||
          !isDiscretizationSweep(identity.sweep_param_name, identity.sweep_param_unit, value) ||
          (name && name !== identity.sweep_param_name) || (unit && unit !== identity.sweep_param_unit) ||
          (metricUnit && metricUnit !== row.unit)) {
        excluded++;
        continue;
      }
      name = identity.sweep_param_name;
      unit = identity.sweep_param_unit;
      metricUnit = row.unit;
      const { error, threshold } = measurement;
      let group = grouped.get(identity.series_key);
      if (!group) {
        group = { identity, commit: row.commit_sha, points: [] };
        grouped.set(identity.series_key, group);
      }
      group.points.push({
        run_id: row.lab_run_id, param_value: value, param_label: `${value} ${unit}`,
        error, threshold, passed: threshold === null ? null : error <= threshold,
      });
    }

    const inverse = isInverseGridSweepParam(name, unit);
    const step = (value: number) => inverse ? 1 / value : value;
    const series: ConvergenceOrderSeries[] = [...grouped.values()].map(({ identity, commit, points }) => {
      points.sort((a, b) => step(b.param_value) - step(a.param_value));
      const fit = computeObservedConvergenceOrder(
        points.map((p) => ({ paramValue: step(p.param_value), error: p.error })),
      );
      const finest = points[points.length - 1]!;
      const missingFiner = campaign?.nodes.some((n) => {
        const planned = n.spec?.sweep_param_numeric;
        return n.spec?.variant_id === identity.variant_id && typeof planned === "number" &&
          planned > 0 && step(planned) < step(finest.param_value);
      });
      const finestValues = points.filter((p) => p.param_value === finest.param_value);
      return {
        ...identity, commit_sha: commit, points,
        observed_order_p: fit.observedOrderP,
        segment_orders: fit.segmentOrders,
        plateau_detected: fit.plateauDetected,
        finest_passed: missingFiner || finestValues.some((p) => p.passed === null)
          ? null : finestValues.every((p) => p.passed),
      };
    });

    const targetVersions: readonly MetricRevision[] = campaign
      ? [revisions.get(campaign.version_id)].filter((v): v is MetricRevision => v !== undefined)
      : [...new Set(selected.map((r) => r.version_id))]
          .map((vid) => revisions.get(vid))
          .filter((v): v is MetricRevision => v !== undefined);
    const activeTargetRevs = targetVersions.length > 0 ? targetVersions : [...revisions.values()];
    const convOrderCandidates = activeTargetRevs.flatMap((rev) =>
      rev.assertions
        .filter(
          (a): a is ConvergenceOrderAssertion =>
            a.kind === "convergence.order" && a.metric === metric,
        )
        .map((a) => a.min_order_p),
    );
    const targetOrderP =
      convOrderCandidates.length > 0 ? sharedNumber(convOrderCandidates) : null;

    return {
      scenario_id: params.scenarioId,
      campaign_id: campaignId,
      metric_key: metric,
      available_metrics: availableMetrics,
      excluded_attempt_count: excluded,
      unit: metricUnit,
      sweep_param_name: name,
      sweep_param_unit: unit,
      inverse_param: inverse,
      threshold: sharedNumber(series.flatMap((s) => s.points.map((p) => p.threshold))),
      target_order_p: targetOrderP,
      series,
    };
  }

  getStudyCheckoutTrends(params: {
    scenarioId: string;
    metricKey?: string | null;
    gpuUuid?: string | null;
    limitCommits?: number;
  }): StudyCheckoutTrendsResponse {
    const revisions = this.metricRevisions(params.scenarioId);
    if (!revisions.size) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${params.scenarioId}'.`);
    }

    const availableMetrics = this.db.prepare(
      `SELECT metric_key FROM attempt_numeric_metrics WHERE scenario_id = ?
        GROUP BY metric_key ORDER BY MIN(created_at), metric_key`,
    ).all(params.scenarioId).map((r) => String(r.metric_key));
    const selectedMetric = params.metricKey?.trim() || availableMetrics[0] || "value";
    const metricRows = this.db.prepare(
      studyMetricSelect + `
        AND m.metric_key = ?
      ORDER BY COALESCE(m.commit_date, m.created_at) ASC, m.created_at ASC, m.attempt_id`,
    ).all(params.scenarioId, selectedMetric) as unknown as StudyMetricRow[];

    const resolveRowGpuUuid = (r: StudyMetricRow) => r.gpu_uuid?.trim() || r.confirmed_gpu_uuid?.trim() || null;
    const resolveRowGpuModel = (r: StudyMetricRow) => reportedGpuModel(
      parseJsonObjectSafe<ResolvedSolverSpec>(r.resolved_solver_spec_json), r.gpu_model?.trim() || r.confirmed_gpu_model,
    );
    const resolveRowHostNode = (r: StudyMetricRow) => r.node_id?.trim() || r.allocated_node_id?.trim() || null;

    const availableGpuMap = new Map<
      string,
      { readonly gpu_uuid: string; readonly gpu_model: string | null; readonly host_node_id: string | null }
    >();
    for (const r of metricRows) {
      const uuid = resolveRowGpuUuid(r);
      if (uuid && !availableGpuMap.has(uuid)) {
        availableGpuMap.set(uuid, {
          gpu_uuid: uuid,
          gpu_model: resolveRowGpuModel(r),
          host_node_id: resolveRowHostNode(r),
        });
      }
    }
    const selectedGpuUuid =
      typeof params.gpuUuid === "string" && params.gpuUuid.trim().length > 0
        ? params.gpuUuid.trim()
        : null;
    const matchingRows = selectedGpuUuid
      ? metricRows.filter((r) => resolveRowGpuUuid(r) === selectedGpuUuid)
      : metricRows;
    const median = (vals: number[]): number => {
      if (vals.length === 0) return 0;
      const sorted = [...vals].sort((a, b) => a - b);
      const mid = Math.floor(sorted.length / 2);
      return sorted.length % 2 === 1
        ? sorted[mid]!
        : (sorted[mid - 1]! + sorted[mid]!) / 2;
    };

    const bySeries = new Map<string, {
      protocol: ReturnType<typeof metricIdentity>;
      byCommit: Map<string, StudyMetricRow[]>;
    }>();
    let excluded = 0;
    for (const row of matchingRows) {
      if (!row.eligible || !Number.isFinite(row.actual_value)) {
        excluded++;
        continue;
      }
      const protocol = metricIdentity(row, revisions.get(row.version_id)!, "trend");
      const key = protocol.identity.series_key;
      let bucket = bySeries.get(key);
      if (!bucket) {
        bucket = { protocol, byCommit: new Map() };
        bySeries.set(key, bucket);
      }
      const commitKey = row.commit_sha?.trim() || `run:${row.lab_run_id}`;
      const commitList = bucket.byCommit.get(commitKey) ?? [];
      commitList.push(row);
      bucket.byCommit.set(commitKey, commitList);
    }

    const maxCommits = Math.max(1, Math.min(100, params.limitCommits ?? 30));
    const series = [...bySeries.values()].map((bucket) => {
      const points: CheckoutTrendPoint[] = [];
      for (const [commitKey, rows] of bucket.byCommit.entries()) {
        const vals = rows.map((r) => Number(r.actual_value)).filter(Number.isFinite);
        if (vals.length === 0) continue;
        const mean = vals.reduce((a, b) => a + b, 0) / vals.length;
        const variance =
          vals.reduce((acc, v) => acc + (v - mean) * (v - mean), 0) / vals.length;
        const absErrors = rows
          .map((r) => (r.abs_error === null ? null : Number(r.abs_error)))
          .filter((v): v is number => v !== null && Number.isFinite(v));
        const durations = rows
          .map((r) => (r.duration_ms === null ? null : Number(r.duration_ms)))
          .filter((v): v is number => v !== null && Number.isFinite(v));
        const vrams = rows
          .map((r) => (r.vram_peak_bytes === null ? null : Number(r.vram_peak_bytes)))
          .filter((v): v is number => v !== null && Number.isFinite(v));
        const first = rows[0]!;
        points.push({
          commit_sha: commitKey,
          short_sha: commitKey.startsWith("run:") ? commitKey.slice(4, 12) : commitKey.slice(0, 8),
          commit_date: first.commit_date ? String(first.commit_date) : String(first.created_at),
          ref_label: first.ref_name ? String(first.ref_name) : null,
          is_dirty: rows.some((r) => Boolean(Number(r.is_dirty ?? 0))),
          run_count: rows.length,
          median_value: median(vals),
          min_value: vals.reduce((min, v) => Math.min(min, v), Infinity),
          max_value: vals.reduce((max, v) => Math.max(max, v), -Infinity),
          stddev_value: Math.sqrt(variance),
          median_abs_error: absErrors.length > 0 ? median(absErrors) : null,
          median_duration_ms: durations.length > 0 ? median(durations) : null,
          median_vram_bytes: vrams.length > 0 ? median(vrams) : null,
          criteria_versions: Array.from(new Set(rows.map((r) => String(r.version_id)))),
          gpu_labels: Array.from(
            new Set(
              rows
                .map((r) => resolveRowGpuModel(r) ?? "")
                .filter(Boolean),
            ),
          ),
          gpu_uuids: Array.from(
            new Set(
              rows
                .map((r) => resolveRowGpuUuid(r) ?? "")
                .filter(Boolean),
            ),
          ),
          runs: rows.map((r) => ({
            attempt_id: r.attempt_id,
            lab_run_id: String(r.lab_run_id),
            version_id: String(r.version_id),
            actual_value: Number(r.actual_value),
            abs_error: r.abs_error === null ? null : Number(r.abs_error),
            verdict: r.verdict === null ? null : (String(r.verdict) as Verdict),
            duration_ms: r.duration_ms === null ? null : Number(r.duration_ms),
            vram_peak_bytes:
              r.vram_peak_bytes === null || r.vram_peak_bytes === undefined
                ? null
                : Number(r.vram_peak_bytes),
            host_node_id: resolveRowHostNode(r),
            gpu_model: resolveRowGpuModel(r),
            gpu_uuid: resolveRowGpuUuid(r),
            created_at: String(r.created_at),
          })),
        });
      }
      const { identity, ...protocol } = bucket.protocol;
      const revision = revisions.get(identity.version_id)!;
      const retained = points.slice(-maxCommits);
      const samples = retained.flatMap((p) => bucket.byCommit.get(p.commit_sha)!);
      return {
        ...identity, ...protocol,
        expected_value: sharedNumber(samples.map((r) => r.expected_value)),
        threshold: sharedNumber(samples.map((r) => metricError(r, revision)?.threshold ?? null)),
        points: retained,
      };
    });
    const units = new Set(series.map((s) => s.unit));
    return {
      scenario_id: params.scenarioId,
      metric_key: selectedMetric,
      unit: units.size === 1 ? series[0]!.unit : "",
      available_metrics: availableMetrics,
      available_gpus: Array.from(availableGpuMap.values()),
      selected_gpu_uuid: selectedGpuUuid,
      excluded_attempt_count: excluded,
      threshold: units.size === 1 ? sharedNumber(series.map((s) => s.threshold)) : null,
      series,
    };
  }

  evaluateDraftCriteria(
    scenarioId: string,
    req: DraftCriteriaEvalRequest,
  ): DraftCriteriaEvalResponse {
    if (!req || typeof req.lab_run_id !== "string" || !req.lab_run_id.trim()) {
      throw new ValidationError("Pole lab_run_id jest wymagane.", [
        { field: "lab_run_id", code: "INVALID_LAB_RUN_ID", message: "Podaj identyfikator uruchomienia lab_run_id." },
      ]);
    }
    if (!Array.isArray(req.assertions)) {
      throw new ValidationError("Pole assertions musi być tablicą asercji.", [
        { field: "assertions", code: "INVALID_ASSERTIONS", message: "Oczekiwano tablicy assertions." },
      ]);
    }
    const run = this.getRun(req.lab_run_id.trim());
    if (!run || run.scenario_id !== scenarioId) {
      throw new NotFoundError(
        `Nie znaleziono uruchomienia '${req.lab_run_id}' dla scenariusza '${scenarioId}'.`,
      );
    }
    const latestAttempt = run.attempts[run.attempts.length - 1];
    if (!latestAttempt) {
      throw new ValidationError("Wybrane uruchomienie nie posiada jeszcze żadnej próby.");
    }

    const observedMetrics: Record<string, { readonly value: number; readonly unit: string }> = {};

    // Load indexed numeric metrics first.
    const rows = this.db
      .prepare(`SELECT metric_key, actual_value, unit FROM attempt_numeric_metrics m
                 WHERE attempt_id = ? AND ${scalarMetricSql}`)
      .all(latestAttempt.attempt_id) as Array<{
      metric_key: string;
      actual_value: number;
      unit: string;
    }>;
    for (const r of rows) {
      observedMetrics[r.metric_key] = { value: Number(r.actual_value), unit: r.unit };
    }

    // Supplement from uploaded JSON artifacts referenced by proposed assertions.
    for (const assertion of req.assertions) {
      if (assertion.kind !== "numeric.close" && assertion.kind !== "parity.close") continue;
      if (observedMetrics[assertion.actual.field]) continue;
      const art = latestAttempt.artifacts.find(
        (a) =>
          a.relative_path === assertion.actual.artifact ||
          a.relative_path === `output/${assertion.actual.artifact}` ||
          `output/${a.relative_path}` === assertion.actual.artifact,
      );
      if (!art) continue;
      const file = this.readAttemptArtifactFile(latestAttempt.attempt_id, art.relative_path);
      if (!file) continue;
      try {
        const parsed = JSON.parse(file.content.toString("utf8"));
        const extracted = extractNumericPayloadField(parsed, assertion.actual.field, assertion.unit);
        if (extracted && typeof extracted.value === "number" && Number.isFinite(extracted.value)) {
          observedMetrics[assertion.actual.field] = {
            value: extracted.value,
            unit: extracted.unit ?? assertion.unit,
          };
        }
      } catch {
        // Ignore unparseable artifact in dry-run check.
      }
    }

    // Build flat reference field map from existing approved references + inline_references.
    if (run.solver_engine !== "mumax3" && hasEnergyRatioAssertion(req.assertions) &&
        !this.db.prepare(`SELECT 1 FROM run_attempts a WHERE a.attempt_id = ? AND ${energyProofSql}`)
          .get(latestAttempt.attempt_id)) {
      delete observedMetrics.energy_ratio_R;
    }
    const referenceValues: Record<string, { readonly value: number; readonly unit: string }> = {};
    for (const inlineRef of req.inline_references ?? []) {
      if (!inlineRef?.data || typeof inlineRef.data !== "object") continue;
      for (const [k, v] of Object.entries(inlineRef.data)) {
        if (typeof v === "number" && Number.isFinite(v)) {
          referenceValues[k] = { value: v, unit: inlineRef.unit || "1" };
        }
      }
    }
    const effectiveCampaignId =
      run.campaign_id ?? this.findCampaignIdsReferencingRunInternal(run.lab_run_id)[0] ?? null;
    const effectiveMembership = effectiveCampaignId
      ? this.getCampaignMembershipInternal(effectiveCampaignId)
      : null;
    const runSweepValue = run.sweep_param_value ?? run.requested_solver_spec?.sweep_param_value ?? null;

    for (const assertion of req.assertions) {
      if (assertion.kind === "numeric.close") {
        const sha = assertion.reference.sha256?.trim().toLowerCase();
        if (!sha) continue;
        const refRec = this.getReferenceArtifact(sha);
        if (!refRec) continue;
        const fullPath = path.resolve(this.artifactsDir, refRec.storage_path);
        if (!existsSync(fullPath)) continue;
        try {
          const refJson = JSON.parse(readFileSync(fullPath, "utf8")) as Record<string, unknown>;
          for (const k of Object.keys(refJson)) {
            if (k === "units" || k === "unit" || k === "source") continue;
            const extractedField = extractNumericPayloadField(
              refJson,
              k,
              refRec.unit || undefined,
            );
            if (
              extractedField &&
              typeof extractedField.value === "number" &&
              Number.isFinite(extractedField.value)
            ) {
              referenceValues[k] = {
                value: extractedField.value,
                unit: extractedField.unit ?? (refRec.unit || assertion.unit),
              };
            }
          }
          const directRef = extractNumericPayloadField(
            refJson,
            assertion.reference.field,
            refRec.unit || assertion.unit,
          );
          if (directRef && typeof directRef.value === "number" && Number.isFinite(directRef.value)) {
            referenceValues[assertion.reference.field] = {
              value: directRef.value,
              unit: directRef.unit ?? (refRec.unit || assertion.unit),
            };
          }
        } catch {
          // Ignore malformed ref.
        }
      } else if (assertion.kind === "parity.close") {
        const parityAssertion = assertion as ParityCloseAssertion;
        if (referenceValues[parityAssertion.baseline.field]) continue;
        const isBaseline = this.isBaselineRunForParityAssertion({
          assertion: parityAssertion,
          labRunId: run.lab_run_id,
          solverEngine: run.solver_engine ?? null,
          requestedSpec: run.requested_solver_spec ?? null,
          campaignBaselineRunId: effectiveMembership?.baselineRunId ?? null,
        });
        if (isBaseline) {
          // A preview can show the run's values without certifying it as its own oracle.
          if (run.solver_engine === "mumax3" && !this.db.prepare(
            `SELECT 1 FROM run_attempts a WHERE a.attempt_id = ? AND ${eligibleOracleAttemptSql}`,
          ).get(latestAttempt.attempt_id)) continue;
          const ownMetric = observedMetrics[parityAssertion.baseline.field];
          if (ownMetric) {
            referenceValues[parityAssertion.baseline.field] = ownMetric;
          }
          continue;
        }
        const baselineMatch = this.findParityBaselineMetricInternal({
          campaignId: effectiveCampaignId,
          versionId: run.version_id,
          currentLabRunId: run.lab_run_id,
          assertion: parityAssertion,
          sweepParamValue: runSweepValue,
          sweepSpec: run.requested_solver_spec ?? null,
        });
        if (baselineMatch && typeof baselineMatch.value === "number") {
          referenceValues[parityAssertion.baseline.field] = {
            value: baselineMatch.value,
            unit: baselineMatch.unit,
          };
        }
      }
    }

    let draftEnergySources:
      | { readonly observables?: unknown; readonly series?: unknown }
      | undefined;
    if (
      req.assertions.some(
        (a) =>
          (a.kind === "numeric.close" || a.kind === "parity.close") &&
          isDimensionalEnergyUnit(a.unit),
      )
    ) {
      const draftCache = new Map<string, CachedJsonArtifactLoadResult>();
      const obsLoaded = this.readCachedAttemptJsonArtifactInternal(
        latestAttempt.attempt_id,
        "observables.json",
        { uploadedArtifacts: latestAttempt.artifacts, jsonCache: draftCache },
      );
      const serLoaded = this.readCachedAttemptJsonArtifactInternal(
        latestAttempt.attempt_id,
        "series.json",
        { uploadedArtifacts: latestAttempt.artifacts, jsonCache: draftCache },
      );
      draftEnergySources = {
        observables: obsLoaded.status === "ok" ? obsLoaded.value : undefined,
        series: serLoaded.status === "ok" ? serLoaded.value : undefined,
      };
    }

    const evalResult = evaluateDraftCriteriaOnMetrics(
      req.assertions,
      observedMetrics,
      referenceValues,
      draftEnergySources ? { energyScaleSources: draftEnergySources } : undefined,
    );

    return {
      lab_run_id: run.lab_run_id,
      scenario_id: scenarioId,
      would_pass: evalResult.wouldPass,
      results: evalResult.results,
    };
  }

  getScenarioOracleReference(
    scenarioId: string,
    versionId?: string | null,
  ): OracleReferenceResponse {
    const scenario = this.getScenario(scenarioId);
    if (!scenario) {
      throw new NotFoundError(`Scenariusz '${scenarioId}' nie istnieje.`);
    }
    const targetVersionId = versionId?.trim() || scenario.latest_version_id;
    const version = this.getVersion(targetVersionId);
    if (!version || version.scenario_id !== scenario.scenario_id) {
      throw new NotFoundError(
        `Wersja '${targetVersionId}' nie należy do scenariusza '${scenarioId}'.`,
      );
    }

    const refMx3 = this.readVersionPackageFile(version.version_id, "reference.mx3");
    if (!refMx3) {
      return {
        scenario_id: scenario.scenario_id,
        version_id: version.version_id,
        script_sha256: null,
        found: false,
        lab_run_id: null,
        attempt_id: null,
        status: null,
        verdict: null,
        oracle_version: null,
        gpu_model: null,
        created_at: null,
        observables: {},
        observable_artifact: null,
        ovf_summary: null,
        inflight_run: null,
      };
    }

    const scriptSha = refMx3.sha256;
    const inflightRow = this.db
      .prepare(
        `SELECT r.lab_run_id, r.status,
                (SELECT a.attempt_id FROM run_attempts a WHERE a.lab_run_id = r.lab_run_id ORDER BY a.attempt_number DESC LIMIT 1) AS attempt_id
           FROM lab_runs r
          WHERE r.scenario_id = ?
            AND r.solver_engine = 'mumax3'
            AND r.status IN ('queued', 'running')
            AND (json_extract(r.requested_solver_spec_json, '$.effective_script_sha256') = ?
              OR (r.version_id = ? AND json_extract(r.requested_solver_spec_json, '$.effective_script_sha256') IS NULL
                  AND COALESCE(json_extract(r.requested_solver_spec_json, '$.script_path'), 'reference.mx3') = 'reference.mx3'))
          ORDER BY r.created_at DESC LIMIT 1`,
      )
      .get(scenario.scenario_id, scriptSha, version.version_id) as
      | { lab_run_id: string; status: string; attempt_id: string | null }
      | undefined;

    const inflightRun = inflightRow
      ? {
          lab_run_id: String(inflightRow.lab_run_id),
          attempt_id: inflightRow.attempt_id ? String(inflightRow.attempt_id) : null,
          status: String(inflightRow.status),
        }
      : null;

    const cacheRow = this.lookupOracleCache({
      scriptSha256: scriptSha,
      epilogueVersion: CANONICAL_MUMAX3_EPILOGUE_VERSION,
    });

    if (!cacheRow) {
      return {
        scenario_id: scenario.scenario_id,
        version_id: version.version_id,
        script_sha256: scriptSha,
        found: false,
        lab_run_id: null,
        attempt_id: null,
        status: null,
        verdict: null,
        oracle_version: null,
        gpu_model: null,
        created_at: null,
        observables: {},
        observable_artifact: null,
        ovf_summary: null,
        inflight_run: inflightRun,
      };
    }

    let ovfSummary: OvfSummaryRecord | null = null;
    const ovfFile = this.readAttemptArtifactFile(cacheRow.attempt_id, "ovf_summary.json");
    if (ovfFile) {
      const parsedOvf = parseJsonObjectSafe<OvfSummaryRecord>(ovfFile.content.toString("utf8"));
      if (parsedOvf && typeof parsedOvf.sha256 === "string" && Array.isArray(parsedOvf.grid_nodes)) {
        ovfSummary = parsedOvf;
      }
    }

    return {
      scenario_id: scenario.scenario_id,
      version_id: version.version_id,
      script_sha256: scriptSha,
      found: true,
      lab_run_id: String(cacheRow.lab_run_id),
      attempt_id: String(cacheRow.attempt_id),
      status: String(cacheRow.status),
      verdict: cacheRow.verdict === null ? null : String(cacheRow.verdict),
      oracle_version: cacheRow.oracle_version ? String(cacheRow.oracle_version) : null,
      gpu_model:
        cacheRow.gpu_arch && cacheRow.gpu_arch !== "cuda-unknown"
          ? String(cacheRow.gpu_arch)
          : null,
      created_at: String(cacheRow.created_at),
      observables: cacheRow.observables,
      observable_artifact: cacheRow.artifact,
      ovf_summary: ovfSummary,
      inflight_run: inflightRun,
    };
  }

  // ── Declarative Git Catalog Sync (testlab/catalog/repo-suites.json) ──

  private registerRawPackageReferenceFiles(
    scenarioId: string,
    packageFiles?: Record<string, string> | null,
  ): void {
    if (!packageFiles || typeof packageFiles !== "object") return;
    for (const [relPath, rawContent] of Object.entries(packageFiles)) {
      const normalized = relPath.replace(/\\/g, "/");
      if (
        !normalized.startsWith("references/") ||
        !normalized.endsWith(".json") ||
        typeof rawContent !== "string"
      ) {
        continue;
      }
      let parsed: unknown;
      try {
        parsed = JSON.parse(rawContent);
      } catch (err) {
        throw new CatalogIntegrityError(
          "CATALOG_REFERENCE_SHA_MISMATCH",
          scenarioId,
          `Plik referencyjny '${normalized}' zawiera niepoprawny JSON: ${
            err instanceof Error ? err.message : String(err)
          }`,
        );
      }
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        throw new CatalogIntegrityError(
          "CATALOG_REFERENCE_SHA_MISMATCH",
          scenarioId,
          `Plik referencyjny '${normalized}' musi zawierać obiekt JSON.`,
        );
      }
      const rawBuf = Buffer.from(rawContent, "utf8");
      const sha256 = sha256Buffer(rawBuf);
      const relativeStoragePath = `references/${sha256}.json`;
      const fullPath = path.join(this.artifactsDir, relativeStoragePath);
      mkdirSync(path.dirname(fullPath), { recursive: true });
      writeFileSync(fullPath, rawBuf);

      const recObj = parsed as Record<string, unknown>;
      const topUnit = typeof recObj.unit === "string" ? recObj.unit.trim() : "";
      const sourceDesc =
        typeof recObj.source === "string" && recObj.source.trim().length > 0
          ? recObj.source.trim()
          : `Git catalog reference ${scenarioId}/${normalized}`;

      this.runInTransaction(() => {
        const existingRef = this.db
          .prepare("SELECT reference_id FROM reference_artifacts WHERE sha256 = ?")
          .get(sha256) as { reference_id: string } | undefined;
        if (existingRef) return;
        const now = nowIso();
        const referenceId = `ref_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
        this.db
          .prepare(
            `INSERT INTO reference_artifacts (
              reference_id, sha256, name, unit, source_description,
              approved_by, approved_at, storage_path, metadata_json, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
          )
          .run(
            referenceId,
            sha256,
            `${scenarioId}:${path.posix.basename(normalized)}`,
            topUnit,
            sourceDesc,
            "catalog",
            now,
            relativeStoragePath,
            JSON.stringify({ scenario_id: scenarioId, package_path: normalized }),
            now,
          );
      });
    }
  }

  syncDeclarativeCatalog(entries: readonly DeclarativeCatalogEntry[]): {
    readonly created: number;
    readonly updated: number;
    readonly unchanged: number;
  } {
    // A Git export can promote an imported study, but a reused identifier
    // alone must not qualify a different reference. Check the entire catalog
    // before registering reference files or publishing even the first gate.
    const imported = this.db.prepare(
      "SELECT latest_version_id FROM scenarios WHERE scenario_id = ? AND catalog_managed = 0 AND source_kind = 'mx3'",
    );
    for (const entry of entries) {
      const row = imported.get(entry.scenario_id);
      if (!row) continue;
      const latest = this.getVersion(String(row.latest_version_id));
      const original = latest && this.verifiedSnapshotFiles(latest)?.["reference.mx3"];
      const incoming = entry.package_files?.["reference.mx3"];
      if (entry.source_kind !== "mx3" || !original?.trim() ||
          original.replaceAll("\r\n", "\n") !== incoming?.replaceAll("\r\n", "\n")) {
        throw new CatalogIntegrityError(
          "CATALOG_IMPORT_CONFLICT",
          entry.scenario_id,
          "Ten identyfikator należy do zaimportowanego badania. Użyj osobnego identyfikatora lub wyeksportuj jego aktualny plik reference.mx3.",
        );
      }
    }

    let created = 0;
    let updated = 0;
    let unchanged = 0;

    for (const entry of entries) {
      if (entry.catalog_tier !== undefined && !isCatalogTier(entry.catalog_tier)) {
        throw new ValidationError(
          `Nieprawidłowa wartość catalog_tier w katalogu deklaratywnym dla '${entry.scenario_id}'.`,
        );
      }
      const catalogTier: CatalogTier = entry.catalog_tier ?? "pr_gate";
      const expectedEntrypoint = expectedEntrypointForMode(entry.mode);
      const effectiveAdapter =
        entry.execution_adapter ??
        (entry.target === "fullmag-repo-unit"
          ? "repo_command"
          : entry.target === "github-actions"
            ? "external_ci"
            : undefined);
      const isSourceOrExternalSuite =
        effectiveAdapter === "repo_command" || effectiveAdapter === "external_ci";

      const candidateEntrypointSource =
        entry.entrypoint_source ?? entry.package_files?.[expectedEntrypoint];
      const hasRealEntrypoint =
        typeof candidateEntrypointSource === "string" &&
        candidateEntrypointSource.trim().length > 0 &&
        candidateEntrypointSource.trim() !== LEGACY_DECLARATIVE_STUB_HEADER;

      if (!isSourceOrExternalSuite && (catalogTier === "pr_gate" || catalogTier === "release_gate")) {
        if (!hasRealEntrypoint) {
          throw new CatalogIntegrityError(
            "CATALOG_MISSING_SCENARIO_PACKAGE",
            entry.scenario_id,
            `Scenariusz bramkujący '${entry.scenario_id}' (${catalogTier}) nie posiada rzeczywistego pliku wejściowego '${expectedEntrypoint}'.`,
          );
        }
        if (
          entry.source_kind === "mx3" &&
          (!entry.package_files?.["reference.mx3"] ||
            entry.package_files["reference.mx3"].trim().length === 0)
        ) {
          throw new CatalogIntegrityError(
            "CATALOG_MISSING_SCENARIO_PACKAGE",
            entry.scenario_id,
            `Scenariusz '${entry.scenario_id}' (source_kind='mx3') wymaga niepustego pliku 'reference.mx3'.`,
          );
        }
      }

      this.registerRawPackageReferenceFiles(entry.scenario_id, entry.package_files);

      const inlineRefNames = new Set(
        (entry.inline_references ?? [])
          .map((r) => (typeof r?.name === "string" ? r.name.trim() : ""))
          .filter((n) => n.length > 0),
      );

      if (!isSourceOrExternalSuite && (catalogTier === "pr_gate" || catalogTier === "release_gate")) {
        for (const assertion of entry.assertions ?? []) {
          if (!assertion || assertion.kind !== "numeric.close") continue;
          const numAssertion = assertion as NumericCloseAssertion;
          const rawSha =
            typeof numAssertion.reference?.sha256 === "string"
              ? numAssertion.reference.sha256.trim()
              : "";
          const lowerSha = rawSha.toLowerCase();
          if (rawSha.length > 0 && !inlineRefNames.has(rawSha)) {
            if (!SHA256_RE.test(lowerSha) || !this.getReferenceArtifact(lowerSha)) {
              throw new CatalogIntegrityError(
                "CATALOG_REFERENCE_SHA_MISMATCH",
                entry.scenario_id,
                `Asercja '${numAssertion.assertion_id}' w '${entry.scenario_id}' odwołuje się do brakującego lub niezweryfikowanego artefaktu referencyjnego sha256='${rawSha}'.`,
              );
            }
          } else if (
            !inlineRefNames.has(rawSha) &&
            !isValidInlineExpectedNumericValue(numAssertion.expected_value)
          ) {
            throw new CatalogIntegrityError(
              "CATALOG_REFERENCE_SHA_MISMATCH",
              entry.scenario_id,
              `Asercja numeric.close '${numAssertion.assertion_id}' w '${entry.scenario_id}' nie posiada zweryfikowanego reference.sha256 ani inline expected_value.`,
            );
          }
        }
      }

      const shouldQualify = isSourceOrExternalSuite || hasRealEntrypoint;
      const resolvedEntrypointSource = hasRealEntrypoint
        ? candidateEntrypointSource!
        : isSourceOrExternalSuite
          ? "# Command/CI suite managed by repo-suites.json\n"
          : entry.mode === "ui"
            ? "// Exploratory draft placeholder (unqualified)\n"
            : "# Exploratory draft placeholder (unqualified)\n";

      const draft: ScenarioDraftInput = {
        scenario_id: entry.scenario_id,
        title: entry.title,
        goal: entry.goal,
        author: "catalog",
        mode: entry.mode,
        ui_scope: entry.mode === "ui" ? (entry.ui_scope ?? "interface_only") : undefined,
        target: entry.target,
        profile: entry.profile,
        timeout_s: entry.timeout_s ?? 300,
        steps: entry.steps,
        default_sweep: entry.default_sweep,
        assertions: entry.assertions,
        entrypoint_source: resolvedEntrypointSource,
        package_files: entry.package_files,
        inline_references: entry.inline_references,
        source_kind: entry.source_kind ?? undefined,
        study_family: entry.study_family ?? null,
        default_variants: entry.default_variants,
        test_level: entry.test_level,
        purposes: entry.purposes,
        product_area: entry.product_area,
        evidence_tier: entry.evidence_tier,
        execution_adapter: entry.execution_adapter,
        requested_lane: entry.requested_lane ?? null,
        repo_suite_key: entry.repo_suite_key ?? null,
        watch_paths: entry.watch_paths ?? [],
        catalog_managed: true,
        catalog_tier: catalogTier,
        ...(entry.webgl_profile !== undefined ? { webgl_profile: entry.webgl_profile } : {}),
        ...(entry.ui_seed !== undefined ? { ui_seed: entry.ui_seed } : {}),
        ...(entry.ui_stages !== undefined ? { ui_stages: entry.ui_stages } : {}),
        ...(entry.ui_guardian_policy !== undefined
          ? { ui_guardian_policy: entry.ui_guardian_policy }
          : {}),
      };

      const targetStatus = shouldQualify ? "active" : "draft";
      const targetQualStatus = shouldQualify ? "qualified" : "draft";

      const existing = this.getScenario(entry.scenario_id);
      if (!existing) {
        const createdDetail = this.createScenarioDraft(draft);
        const now = nowIso();
        this.runInTransaction(() => {
          this.db
            .prepare("UPDATE scenario_versions SET qualification_status = ? WHERE version_id = ?")
            .run(targetQualStatus, createdDetail.latest_version_id);
          this.db
            .prepare(
              `UPDATE scenarios
                  SET status = ?, active_version_id = ?, catalog_managed = 1, catalog_tier = ?, updated_at = ?
                WHERE scenario_id = ?`,
            )
            .run(
              targetStatus,
              shouldQualify ? createdDetail.latest_version_id : null,
              catalogTier,
              now,
              createdDetail.scenario_id,
            );
        });
        created += 1;
        continue;
      }

      const resolvedDraft = this.prepareDraftWithInlineReferences(draft, "catalog");
      const validation = validateScenarioDraftInput(resolvedDraft);
      if (!validation.ok || !validation.manifest_yaml) continue;
      const extraFiles = buildExtraPackageFiles(
        validation.manifest!.entrypoint,
        resolvedDraft.entrypoint_source,
        null,
        resolvedDraft.package_files,
      );
      const nextPkgSha = computePackageSha256(validation.manifest_yaml, extraFiles);
      const nextTaxonomy = resolveScenarioTaxonomy(resolvedDraft, validation.manifest!);
      const metadataSame =
        existing.status === targetStatus &&
        existing.catalog_tier === catalogTier &&
        existing.test_level === nextTaxonomy.test_level &&
        existing.product_area === nextTaxonomy.product_area &&
        existing.evidence_tier === nextTaxonomy.evidence_tier &&
        existing.execution_adapter === nextTaxonomy.execution_adapter &&
        existing.requested_lane === nextTaxonomy.requested_lane &&
        existing.repo_suite_key === nextTaxonomy.repo_suite_key &&
        (existing.source_kind ?? null) === (entry.source_kind ?? null) &&
        (existing.study_family ?? null) === (entry.study_family ?? null) &&
        JSON.stringify(existing.latest_version.default_variants ?? []) ===
          JSON.stringify(entry.default_variants ?? []) &&
        JSON.stringify(existing.purposes) === JSON.stringify(nextTaxonomy.purposes) &&
        JSON.stringify(existing.watch_paths) === JSON.stringify(nextTaxonomy.watch_paths);

      if (existing.latest_version.package_sha256 === nextPkgSha && metadataSame) {
        unchanged += 1;
        continue;
      }

      const res = this.createScenarioVersion(entry.scenario_id, draft, undefined, {
        internalCatalogSync: true,
      });
      const now = nowIso();
      this.runInTransaction(() => {
        this.db
          .prepare("UPDATE scenario_versions SET qualification_status = ? WHERE version_id = ?")
          .run(targetQualStatus, res.version.version_id);
        this.db
          .prepare(
            `UPDATE scenarios
                SET status = ?, active_version_id = ?, catalog_managed = 1, catalog_tier = ?, updated_at = ?
              WHERE scenario_id = ?`,
          )
          .run(
            targetStatus,
            shouldQualify ? res.version.version_id : null,
            catalogTier,
            now,
            entry.scenario_id,
          );
      });
      updated += 1;
    }

    if (entries.some(e => e.scenario_id === "mx3-demagcube-flower-state") &&
        !entries.some(e => e.scenario_id === "mx3-demagcube")) {
      this.runInTransaction(() => this.restoreImportedDemagCube());
    }
    return { created, updated, unchanged };
  }

  // A published release gate once used the identifier of an imported 2³
  // draft. Only undo that specific catalog assignment after its replacement
  // has been published. Both digests identify public, immutable Git packages.
  private restoreImportedDemagCube(): void {
    const id = "mx3-demagcube";
    const original = this.getScenario(id);
    if (!original?.catalog_managed || original.versions.length < 2) return;
    const replacement = this.getScenario("mx3-demagcube-flower-state");
    if (!replacement) return;
    const isFlowerGate = (s: ScenarioDetailRecord, digest: string) => {
      const v = s.latest_version;
      return s.catalog_managed && s.catalog_tier === "release_gate" && s.status === "active" &&
        !s.archived_at && s.active_version_id === v.version_id && s.latest_version_id === v.version_id &&
        v.created_by === "catalog" && v.qualification_status === "qualified" &&
        v.source_kind === "mx3" && v.study_family === "magnetostatics_flower" &&
        v.package_sha256 === digest;
    };
    if (!isFlowerGate(original, "c5724cc588cb1e2a8692e1d614efd8e2a56306d0d34e08f729fce4435703b85b") ||
        !isFlowerGate(replacement, "66906b114de7447677180e527eed24aa57e5bd0602aa1a5c3dd397f9f0f72cf5")) return;

    const [gate, imported] = original.versions;
    if (!gate || !imported || imported.source_kind !== "mx3" ||
        original.versions.slice(1).some(v => v.created_by === "catalog" || v.qualification_status !== "draft")) return;
    // Never override a human decision or detach a scheduled or used gate.
    const inUse = this.db.prepare(`
      SELECT 1 FROM version_activations WHERE scenario_id = ?
      UNION ALL SELECT 1 FROM version_qualifications WHERE scenario_id = ?
      UNION ALL SELECT 1 FROM schedules WHERE target_kind = 'scenario' AND target_id = ?
      UNION ALL SELECT 1 FROM security_audit_log WHERE target_type = 'scenario' AND target_id = ?
      UNION ALL SELECT 1 FROM lab_runs WHERE version_id = ?
      LIMIT 1
    `).get(id, id, id, id, gate.version_id);
    if (inUse) return;
    const source = this.verifiedSnapshotFiles(imported)?.["reference.mx3"];
    if (!source) return;
    const analysis = analyzeMx3Source(source);
    if (analysis.detected_grid?.join() !== "2,2,2" || analysis.static_probes_detected !== 3 ||
        analysis.static_demag_bindings?.map(b => b.key).join() !== "kxx,kxy,kxz,kyx,kyy,kyz,kzx,kzy,kzz") return;
    const next = replacement.latest_version;
    const files = this.verifiedSnapshotFiles(next);
    if (!files || !this.verifiedSnapshotFiles(gate) ||
        gate.default_variants?.map((v) => v.variant_id).join() !==
          next.default_variants?.map((v) => v.variant_id).join()) return;
    const plan = renderVariantPlan({
      study_py: files[next.entrypoint] ?? "",
      reference_mx3: files["reference.mx3"],
      variants: next.default_variants ?? [],
      include_mumax3_oracle: true,
    });
    if (plan.blocked_simulations || plan.runnable_simulations !== 7) return;

    // Retain every version and its qualification. The next save appends a
    // new draft after the historical catalog snapshot.
    this.db.prepare(`
      UPDATE scenarios SET status = 'draft', active_version_id = NULL,
        catalog_managed = 0, catalog_tier = 'exploratory', updated_at = ?
      WHERE scenario_id = ? AND active_version_id = ? AND latest_version_id = ?
    `).run(nowIso(), id, gate.version_id, gate.version_id);
    this.appendSecurityAuditLog({
      actor_kind: "system", actor_id: "catalog", action: "scenario.catalog_import_restored",
      target_type: "scenario", target_id: id, ip_address: null,
      metadata: {
        imported_version_id: imported.version_id, imported_package_sha256: imported.package_sha256,
        previous_active_version_id: gate.version_id, previous_package_sha256: gate.package_sha256,
        replacement_version_id: next.version_id, replacement_package_sha256: next.package_sha256,
        previous_catalog_tier: original.catalog_tier, catalog_tier: "exploratory",
      },
    });
  }

  // ── FullMagValid v4: SQLite-persisted 4-lane provision_jobs queue & provision_slots registry ──

  enqueueProvisionJob(input: {
    attempt_id?: string | null;
    node_id: string;
    lane: ProvisionJobLane;
    priority?: number;
    slot_id?: string | null;
    requested_commit_sha?: string | null;
    payload: Record<string, unknown>;
  }): ProvisionJobRecord {
    const nodeId = typeof input.node_id === "string" ? input.node_id.trim() : "";
    if (!nodeId) {
      throw new ValidationError("Pole node_id zadania provisionera jest wymagane.");
    }
    if (!VALID_PROVISION_JOB_LANES.has(input.lane)) {
      throw new ValidationError(`Nieprawidłowy pas zadania provisionera: '${String(input.lane)}'.`);
    }
    if (typeof input.payload !== "object" || input.payload === null || Array.isArray(input.payload)) {
      throw new ValidationError("Pole payload zadania provisionera musi być obiektem JSON.");
    }
    let priority = defaultProvisionJobPriority(input.lane);
    if (input.priority !== undefined) {
      if (typeof input.priority !== "number" || !Number.isFinite(input.priority)) {
        throw new ValidationError("Pole priority musi być skończoną liczbą całkowitą.");
      }
      priority = Math.trunc(input.priority);
    }
    const attemptId =
      typeof input.attempt_id === "string" && input.attempt_id.trim().length > 0
        ? input.attempt_id.trim()
        : null;
    const slotId =
      typeof input.slot_id === "string" && input.slot_id.trim().length > 0 ? input.slot_id.trim() : null;
    const requestedCommitSha =
      typeof input.requested_commit_sha === "string" && input.requested_commit_sha.trim().length > 0
        ? input.requested_commit_sha.trim().toLowerCase()
        : null;
    const payloadJson = JSON.stringify(input.payload);
    const jobId = `prov_${Date.now().toString(36)}_${randomBytes(6).toString("hex")}`;
    const now = nowIso();

    return this.runInTransaction(() => {
      this.db
        .prepare(
          `INSERT INTO provision_jobs (
            job_id, attempt_id, node_id, lane, priority, status, slot_id,
            requested_commit_sha, payload_json, result_json, error_code, error_detail,
            claimed_by, lease_expires_at, attempt_count, created_at, updated_at, finished_at
          ) VALUES (?, ?, ?, ?, ?, 'queued', ?, ?, ?, NULL, NULL, NULL, NULL, NULL, 0, ?, ?, NULL)`,
        )
        .run(jobId, attemptId, nodeId, input.lane, priority, slotId, requestedCommitSha, payloadJson, now, now);

      const row = this.db
        .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
        .get(jobId) as Record<string, unknown>;
      const record = mapProvisionJobRow(row);
      this.emitStream(
        "worker.updated",
        { kind: "provision_job.updated", job: record },
        attemptId ? { attempt_id: attemptId } : undefined,
      );
      return record;
    });
  }

  createCompletedNoopProvisionJob(input: {
    attempt_id?: string | null;
    node_id: string;
    lane: ProvisionJobLane;
    priority?: number;
    payload: Record<string, unknown>;
    result: Record<string, unknown>;
  }): ProvisionJobRecord {
    const nodeId = typeof input.node_id === "string" ? input.node_id.trim() : "";
    if (!nodeId) {
      throw new ValidationError("Pole node_id zadania provisionera jest wymagane.");
    }
    if (!VALID_PROVISION_JOB_LANES.has(input.lane)) {
      throw new ValidationError(`Nieprawidłowy pas zadania provisionera: '${String(input.lane)}'.`);
    }
    const attemptId =
      typeof input.attempt_id === "string" && input.attempt_id.trim().length > 0
        ? input.attempt_id.trim()
        : null;
    const priority =
      typeof input.priority === "number" && Number.isFinite(input.priority)
        ? Math.trunc(input.priority)
        : defaultProvisionJobPriority(input.lane);
    const jobId = `prov_${Date.now().toString(36)}_${randomBytes(6).toString("hex")}`;
    const now = nowIso();
    const payloadJson = JSON.stringify(input.payload);
    const resultJson = encodeProvisionResult(input, input.result);

    return this.runInTransaction(() => {
      this.db
        .prepare(
          `INSERT INTO provision_jobs (
            job_id, attempt_id, node_id, lane, priority, status, slot_id,
            requested_commit_sha, payload_json, result_json, error_code, error_detail,
            claimed_by, lease_expires_at, attempt_count, created_at, updated_at, finished_at
          ) VALUES (?, ?, ?, ?, ?, 'completed', NULL, NULL, ?, ?, NULL, NULL, 'hub-noop', NULL, 0, ?, ?, ?)`,
        )
        .run(jobId, attemptId, nodeId, input.lane, priority, payloadJson, resultJson, now, now, now);

      const row = this.db
        .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
        .get(jobId) as Record<string, unknown>;
      return mapProvisionJobRow(row);
    });
  }

  getProvisionJob(jobId: string): ProvisionJobRecord | null {
    const trimmed = typeof jobId === "string" ? jobId.trim() : "";
    if (!trimmed) return null;
    const row = this.db
      .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
      .get(trimmed) as Record<string, unknown> | undefined;
    return row ? mapProvisionJobRow(row) : null;
  }

  claimNextProvisionJob(input: {
    node_id: string;
    lanes: readonly ProvisionJobLane[];
    claimed_by: string;
    lease_ttl_s?: number;
  }): ProvisionJobRecord | null {
    const nodeId = typeof input.node_id === "string" ? input.node_id.trim() : "";
    if (!nodeId) {
      throw new ValidationError("Pole node_id jest wymagane przy pobieraniu zadania provisionera.");
    }
    const claimedBy = typeof input.claimed_by === "string" ? input.claimed_by.trim() : "";
    if (!claimedBy) {
      throw new ValidationError("Pole claimed_by jest wymagane przy pobieraniu zadania provisionera.");
    }
    if (!Array.isArray(input.lanes)) {
      throw new ValidationError("Pole lanes musi być tablicą pasów provisionera.");
    }
    if (input.lanes.length === 0) {
      return null;
    }
    const uniqueLanes: ProvisionJobLane[] = [];
    for (const lane of input.lanes) {
      if (!VALID_PROVISION_JOB_LANES.has(lane)) {
        throw new ValidationError(`Nieprawidłowy pas zadania provisionera: '${String(lane)}'.`);
      }
      if (!uniqueLanes.includes(lane)) {
        uniqueLanes.push(lane);
      }
    }
    let explicitTtlS: number | undefined;
    if (input.lease_ttl_s !== undefined) {
      if (typeof input.lease_ttl_s !== "number" || !Number.isFinite(input.lease_ttl_s) || input.lease_ttl_s <= 0) {
        throw new ValidationError("Pole lease_ttl_s musi być dodatnią liczbą sekund.");
      }
      explicitTtlS = Math.max(1, Math.trunc(input.lease_ttl_s));
    }

    return this.runInTransaction(() => {
      const placeholders = uniqueLanes.map(() => "?").join(", ");
      const candidate = this.db
        .prepare(
          `SELECT *
             FROM provision_jobs
            WHERE node_id = ?
              AND status = 'queued'
              AND lane IN (${placeholders})
            ORDER BY priority DESC, created_at ASC, rowid ASC
            LIMIT 1`,
        )
        .get(nodeId, ...uniqueLanes) as Record<string, unknown> | undefined;
      if (!candidate) {
        return null;
      }

      const jobId = String(candidate.job_id);
      const lane = String(candidate.lane) as ProvisionJobLane;
      // Requests queued by a previous hub release may still be pending.
      // Refuse them atomically before an older worker can acquire a lease.
      if (lane === "cleanup" && String(mapProvisionJobRow(candidate).payload?.action ?? "").trim() === "cleanup_build_cache") {
        this.cancelProvisionJob(jobId, "CLEANUP_BLOCKED", "Retencją pakietów zarządza launcher Fullmaga.");
        return null;
      }
      const now = nowIso();
      const ttlS = explicitTtlS ?? defaultProvisionLeaseTtlSeconds(lane);
      const leaseExpiresAt = new Date(Date.parse(now) + ttlS * 1000).toISOString();

      this.db
        .prepare(
          `UPDATE provision_jobs
              SET status = 'claimed',
                  claimed_by = ?,
                  lease_expires_at = ?,
                  attempt_count = attempt_count + 1,
                  updated_at = ?
            WHERE job_id = ? AND status = 'queued'`,
        )
        .run(claimedBy, leaseExpiresAt, now, jobId);

      const updated = this.db
        .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
        .get(jobId) as Record<string, unknown>;
      const record = mapProvisionJobRow(updated);
      this.emitStream(
        "worker.updated",
        { kind: "provision_job.updated", job: record },
        record.attempt_id ? { attempt_id: record.attempt_id } : undefined,
      );
      return record;
    });
  }

  heartbeatProvisionJob(input: {
    job_id: string;
    claimed_by: string;
    lease_ttl_s?: number;
    log_lines?: readonly string[];
  }): ProvisionJobRecord {
    const jobId = typeof input.job_id === "string" ? input.job_id.trim() : "";
    if (!jobId) {
      throw new ValidationError("Pole job_id jest wymagane.");
    }
    const claimedBy = typeof input.claimed_by === "string" ? input.claimed_by.trim() : "";
    if (!claimedBy) {
      throw new ValidationError("Pole claimed_by jest wymagane.");
    }
    let explicitTtlS: number | undefined;
    if (input.lease_ttl_s !== undefined) {
      if (typeof input.lease_ttl_s !== "number" || !Number.isFinite(input.lease_ttl_s) || input.lease_ttl_s <= 0) {
        throw new ValidationError("Pole lease_ttl_s musi być dodatnią liczbą sekund.");
      }
      explicitTtlS = Math.max(1, Math.trunc(input.lease_ttl_s));
    }

    return this.runInTransaction(() => {
      const existingRow = this.db
        .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
        .get(jobId) as Record<string, unknown> | undefined;
      if (!existingRow) {
        throw new NotFoundError(`Nie znaleziono zadania provisionera '${jobId}'.`);
      }
      const current = mapProvisionJobRow(existingRow);
      if (current.status !== "claimed") {
        throw new ConflictError(
          `Zadanie provisionera '${jobId}' nie posiada aktywnej dzierżawy (stan: '${current.status}').`,
        );
      }
      if (current.claimed_by !== claimedBy) {
        throw new LeaseMismatchError(
          `Zadanie provisionera '${jobId}' jest dzierżawione przez '${current.claimed_by ?? ""}', nie '${claimedBy}'.`,
        );
      }

      const now = nowIso();
      const ttlS = explicitTtlS ?? defaultProvisionLeaseTtlSeconds(current.lane);
      const leaseExpiresAt = new Date(Date.parse(now) + ttlS * 1000).toISOString();

      this.db
        .prepare(
          `UPDATE provision_jobs
              SET lease_expires_at = ?,
                  updated_at = ?
            WHERE job_id = ?`,
        )
        .run(leaseExpiresAt, now, jobId);

      if (Array.isArray(input.log_lines) && input.log_lines.length > 0 && current.attempt_id) {
        this.appendProvisionerLogs(
          current.attempt_id,
          input.log_lines.map((line) => ({
            stream: "build" as const,
            line: String(line ?? ""),
          })),
        );
      }

      const updated = this.db
        .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
        .get(jobId) as Record<string, unknown>;
      const record = mapProvisionJobRow(updated);
      this.emitStream(
        "worker.updated",
        { kind: "provision_job.updated", job: record },
        record.attempt_id ? { attempt_id: record.attempt_id } : undefined,
      );
      return record;
    });
  }

  completeProvisionJob(input: {
    job_id: string;
    claimed_by: string;
    status: "completed" | "failed";
    result?: Record<string, unknown> | null;
    error_code?: string | null;
    error_detail?: string | null;
  }): ProvisionJobRecord {
    const jobId = typeof input.job_id === "string" ? input.job_id.trim() : "";
    if (!jobId) {
      throw new ValidationError("Pole job_id jest wymagane.");
    }
    const claimedBy = typeof input.claimed_by === "string" ? input.claimed_by.trim() : "";
    if (!claimedBy) {
      throw new ValidationError("Pole claimed_by jest wymagane.");
    }
    if (input.status !== "completed" && input.status !== "failed") {
      throw new ValidationError("Pole status musi mieć wartość 'completed' albo 'failed'.");
    }
    if (
      input.result !== undefined &&
      input.result !== null &&
      (typeof input.result !== "object" || Array.isArray(input.result))
    ) {
      throw new ValidationError("Pole result musi być obiektem JSON lub null.");
    }

    return this.runInTransaction(() => {
      const existingRow = this.db
        .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
        .get(jobId) as Record<string, unknown> | undefined;
      if (!existingRow) {
        throw new NotFoundError(`Nie znaleziono zadania provisionera '${jobId}'.`);
      }
      const current = mapProvisionJobRow(existingRow);
      if (current.status !== "claimed") {
        throw new ConflictError(
          `Zadanie provisionera '${jobId}' nie może zostać zakończone ze stanu '${current.status}'.`,
        );
      }
      if (current.claimed_by !== claimedBy) {
        throw new LeaseMismatchError(
          `Zadanie provisionera '${jobId}' jest dzierżawione przez '${current.claimed_by ?? ""}', nie '${claimedBy}'.`,
        );
      }

      const now = nowIso();
      const resultJson = input.result ? encodeProvisionResult(current, input.result) : null;
      const errorCode =
        input.status === "failed"
          ? typeof input.error_code === "string" && input.error_code.trim().length > 0
            ? input.error_code.trim()
            : "PROVISIONER_JOB_FAILED"
          : null;
      const errorDetail =
        input.status === "failed"
          ? typeof input.error_detail === "string" && input.error_detail.trim().length > 0
            ? input.error_detail.trim()
            : null
          : null;

      this.db
        .prepare(
          `UPDATE provision_jobs
              SET status = ?,
                  result_json = ?,
                  error_code = ?,
                  error_detail = ?,
                  lease_expires_at = NULL,
                  updated_at = ?,
                  finished_at = ?
            WHERE job_id = ?`,
        )
        .run(input.status, resultJson, errorCode, errorDetail, now, now, jobId);

      const recorderSessionId =
        typeof current.payload?.recorder_session_id === "string"
          ? current.payload.recorder_session_id.trim()
          : "";
      if (recorderSessionId && current.lane === "build_up") {
        if (input.status === "completed") {
          const resObj = input.result ?? {};
          const resolvedSlotId =
            typeof resObj.slot_id === "string" && resObj.slot_id.trim().length > 0
              ? resObj.slot_id.trim()
              : current.slot_id;
          const resolvedCommitSha =
            typeof resObj.commit_sha === "string" &&
            /^[0-9a-f]{40}$/i.test(resObj.commit_sha.trim())
              ? resObj.commit_sha.trim().toLowerCase()
              : null;
          const recorderRow = this.db
            .prepare(
              "SELECT status, node_id, slot_id FROM ui_recorder_sessions WHERE recorder_session_id = ?",
            )
            .get(recorderSessionId) as
            | {
                readonly status: string;
                readonly node_id: string;
                readonly slot_id: string | null;
              }
            | undefined;
          if (recorderRow) {
            this.db
              .prepare(
                `UPDATE ui_recorder_sessions
                    SET slot_id = COALESCE(?, slot_id),
                        target_commit_sha = CASE
                          WHEN ? IS NOT NULL AND (target_commit_sha = '' OR UPPER(target_commit_sha) = 'HEAD')
                          THEN ?
                          ELSE target_commit_sha
                        END,
                        updated_at = ?
                  WHERE recorder_session_id = ?`,
              )
              .run(resolvedSlotId, resolvedCommitSha, resolvedCommitSha, now, recorderSessionId);
            if (recorderRow.status === "closed" || recorderRow.status === "failed") {
              this.enqueueRecorderSessionCleanupIfNeeded(
                recorderSessionId,
                current.node_id || recorderRow.node_id,
                resolvedSlotId ?? recorderRow.slot_id,
              );
            }
          }
        } else {
          this.db
            .prepare(
              `UPDATE ui_recorder_sessions
                  SET status = 'failed',
                      updated_at = ?
                WHERE recorder_session_id = ?
                  AND status NOT IN ('closed', 'failed')`,
            )
            .run(now, recorderSessionId);
          this.db
            .prepare(
              `UPDATE resource_reservations
                  SET status = 'released',
                      released_at = ?
                WHERE recorder_session_id = ?
                  AND status IN ('active', 'held_reconciling')`,
            )
            .run(now, recorderSessionId);
        }
      }

      const updated = this.db
        .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
        .get(jobId) as Record<string, unknown>;
      const record = mapProvisionJobRow(updated);
      this.emitStream(
        "worker.updated",
        { kind: "provision_job.updated", job: record },
        record.attempt_id ? { attempt_id: record.attempt_id } : undefined,
      );
      return record;
    });
  }

  cancelProvisionJob(
    jobId: string,
    errorCode = "PROVISIONER_JOB_CANCELLED",
    errorDetail: string | null = null,
  ): ProvisionJobRecord | null {
    const trimmed = typeof jobId === "string" ? jobId.trim() : "";
    if (!trimmed) return null;
    return this.runInTransaction(() => {
      const existingRow = this.db
        .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
        .get(trimmed) as Record<string, unknown> | undefined;
      if (!existingRow) return null;
      const current = mapProvisionJobRow(existingRow);
      if (current.status !== "queued" && current.status !== "claimed") {
        return current;
      }
      const now = nowIso();
      this.db
        .prepare(
          `UPDATE provision_jobs
              SET status = 'cancelled',
                  error_code = ?,
                  error_detail = ?,
                  lease_expires_at = NULL,
                  updated_at = ?,
                  finished_at = ?
            WHERE job_id = ?`,
        )
        .run(errorCode, errorDetail, now, now, trimmed);
      const recorderSessionId =
        typeof current.payload?.recorder_session_id === "string"
          ? current.payload.recorder_session_id.trim()
          : "";
      if (recorderSessionId && current.lane === "build_up") {
        this.db
          .prepare(
            `UPDATE ui_recorder_sessions
                SET status = 'failed',
                    updated_at = ?
              WHERE recorder_session_id = ?
                AND status NOT IN ('closed', 'failed')`,
          )
          .run(now, recorderSessionId);
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'released',
                    released_at = ?
              WHERE recorder_session_id = ?
                AND status IN ('active', 'held_reconciling')`,
          )
          .run(now, recorderSessionId);
      }
      const updated = this.db
        .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
        .get(trimmed) as Record<string, unknown>;
      const record = mapProvisionJobRow(updated);
      this.emitStream(
        "worker.updated",
        { kind: "provision_job.updated", job: record },
        record.attempt_id ? { attempt_id: record.attempt_id } : undefined,
      );
      return record;
    });
  }

  getActiveAttemptProvisionTarget(attemptId: string): {
    readonly node_id: string;
    readonly slot_id: string | null;
    readonly backend_container: string | null;
    readonly ephemeral_dir: string | null;
    readonly attached_network: string | null;
    readonly attached_container: string | null;
  } | null {
    const trimmed = typeof attemptId === "string" ? attemptId.trim() : "";
    if (!trimmed) return null;
    const rows = this.db
      .prepare(
        `SELECT *
           FROM provision_jobs
          WHERE attempt_id = ?
            AND status = 'completed'
          ORDER BY rowid DESC`,
      )
      .all(trimmed) as Array<Record<string, unknown>>;
    for (const row of rows) {
      const rec = mapProvisionJobRow(row);
      const mode = typeof rec.payload.mode === "string" ? rec.payload.mode : "";
      if (rec.lane === "cleanup" || mode === "cleanup") {
        if (rec.result?.noop === true) {
          continue;
        }
        return null;
      }
      if ((mode === "reuse_or_build" || mode === "rebuild") && rec.result) {
        const r = rec.result;
        const resultSlotId =
          typeof r.slot_id === "string" && r.slot_id.trim() ? r.slot_id.trim() : null;
        return {
          node_id: rec.node_id,
          slot_id: rec.slot_id ?? resultSlotId,
          backend_container:
            typeof r.backend_container === "string" && r.backend_container.trim()
              ? r.backend_container.trim()
              : null,
          ephemeral_dir:
            typeof r.ephemeral_dir === "string" && r.ephemeral_dir.trim() ? r.ephemeral_dir.trim() : null,
          attached_network:
            typeof r.attached_network === "string" && r.attached_network.trim()
              ? r.attached_network.trim()
              : null,
          attached_container:
            typeof r.attached_container === "string" && r.attached_container.trim()
              ? r.attached_container.trim()
              : null,
        };
      }
    }
    return null;
  }

  getAttemptVerifiedBinaryTrust(attemptId: string): {
    readonly binary_commit_sha: string;
    readonly checkout_commit_sha: string;
  } | null {
    const trimmed = typeof attemptId === "string" ? attemptId.trim() : "";
    if (!trimmed) return null;
    const rows = this.db
      .prepare(
        `SELECT *
           FROM provision_jobs
          WHERE attempt_id = ?
            AND status = 'completed'
          ORDER BY rowid DESC`,
      )
      .all(trimmed) as Array<Record<string, unknown>>;
    const commitShaHexRe = /^[0-9a-f]{7,40}$/i;
    for (const row of rows) {
      const rec = mapProvisionJobRow(row);
      const mode = typeof rec.payload.mode === "string" ? rec.payload.mode : "";
      if (mode !== "reuse_or_build" && mode !== "rebuild") {
        continue;
      }
      const r = rec.result;
      if (!r) return null;
      const verifiedBinSha =
        typeof r.binary_commit_sha === "string" && commitShaHexRe.test(r.binary_commit_sha.trim())
          ? r.binary_commit_sha.trim().toLowerCase()
          : null;
      const verifiedEquivCheckoutSha =
        typeof r.solver_equivalent_checkout_sha === "string" &&
        commitShaHexRe.test(r.solver_equivalent_checkout_sha.trim())
          ? r.solver_equivalent_checkout_sha.trim().toLowerCase()
          : null;
      if (verifiedBinSha && verifiedEquivCheckoutSha && r.dirty !== true) {
        return {
          binary_commit_sha: verifiedBinSha,
          checkout_commit_sha: verifiedEquivCheckoutSha,
        };
      }
      return null;
    }
    return null;
  }

  enqueueLateSolverCheckoutCleanup(): void {
    this.runInTransaction(() => {
      // Start with the small slot registry, not the history of failed runs.
      // Checking all three durable records on each tick handles any arrival order
      // (including Hub restarts). Any other job fences execution or prior cleanup.
      const rows = this.db.prepare(
        `SELECT s.*, a.mode AS attempt_mode, a.claimed_by_worker_id, j.payload_json, j.result_json
           FROM provision_slots s
          CROSS JOIN run_attempts a ON a.attempt_id = s.leased_attempt_id
          CROSS JOIN provision_jobs j INDEXED BY idx_provision_jobs_attempt ON j.attempt_id = a.attempt_id
          WHERE s.state = 'leased' AND s.leased_recorder_session_id IS NULL
            AND a.mode IN ('solver_headless', 'ui') AND a.status IN ('failed', 'cancelled')
            AND a.allocated_node_id = s.node_id AND a.requested_commit_sha = s.current_commit_sha
            AND a.target_execution_id IS NULL AND a.lease_token IS NULL
            AND j.node_id = s.node_id AND j.requested_commit_sha = s.current_commit_sha
            AND j.lane = 'build_up' AND j.status = 'completed'
            AND (j.slot_id IS NULL OR j.slot_id = s.slot_id)
            AND EXISTS (SELECT 1 FROM attempt_stages b WHERE b.attempt_id = a.attempt_id
                         AND b.stage_key = 'checkout_build' AND b.status IN ('failed', 'cancelled'))
            AND (a.mode <> 'ui' OR EXISTS (SELECT 1 FROM attempt_stages rd WHERE rd.attempt_id = a.attempt_id
                         AND rd.stage_key = 'readiness' AND rd.status = 'skipped'))
            AND EXISTS (SELECT 1 FROM attempt_stages e WHERE e.attempt_id = a.attempt_id
                         AND e.stage_key = 'execution' AND e.status = 'skipped')
            AND NOT EXISTS (SELECT 1 FROM resource_reservations r
                             WHERE r.attempt_id = a.attempt_id AND r.status <> 'released')
            AND NOT EXISTS (SELECT 1 FROM provision_jobs p
                             WHERE p.attempt_id = a.attempt_id AND p.job_id <> j.job_id)
            AND NOT EXISTS (SELECT 1 FROM ui_recorder_sessions urs
                             WHERE urs.node_id = s.node_id AND urs.slot_id = s.slot_id
                               AND urs.status IN ('provisioning', 'dirty_prep', 'recording'))`,
      ).all() as Array<Record<string, unknown>>;
      for (const row of rows) {
        const payload = lateCheckoutCleanupPayload(row);
        if (!payload) continue;
        this.enqueueProvisionJob({
          attempt_id: String(row.leased_attempt_id),
          node_id: String(row.node_id),
          lane: "cleanup",
          priority: 100,
          slot_id: String(row.slot_id),
          requested_commit_sha: String(row.current_commit_sha),
          payload,
        });
      }
    });
  }

  expireStaleProvisionLeases(referenceNowIso?: string): {
    expired_jobs: ProvisionJobRecord[];
    spawned_reconcile_jobs: ProvisionJobRecord[];
  } {
    let effectiveNow: string;
    if (referenceNowIso !== undefined) {
      const parsed = Date.parse(referenceNowIso);
      if (Number.isNaN(parsed)) {
        throw new ValidationError("Parametr nowIso musi być prawidłowym znacznikiem czasu ISO-8601.");
      }
      effectiveNow = new Date(parsed).toISOString();
    } else {
      effectiveNow = nowIso();
    }

    return this.runInTransaction(() => {
      const staleRows = this.db
        .prepare(
          `SELECT *
             FROM provision_jobs
            WHERE status = 'claimed'
              AND lease_expires_at IS NOT NULL
              AND lease_expires_at <= ?
            ORDER BY created_at ASC, rowid ASC`,
        )
        .all(effectiveNow) as Array<Record<string, unknown>>;

      const expired_jobs: ProvisionJobRecord[] = [];
      const spawned_reconcile_jobs: ProvisionJobRecord[] = [];

      for (const row of staleRows) {
        const prev = mapProvisionJobRow(row);
        const detail = `Wygasła dzierżawa zadania provisionera '${prev.job_id}' (${prev.lease_expires_at ?? ""} <= ${effectiveNow}).`;
        this.db
          .prepare(
            `UPDATE provision_jobs
                SET status = 'failed',
                    error_code = 'PROVISIONER_LEASE_EXPIRED',
                    error_detail = ?,
                    lease_expires_at = NULL,
                    updated_at = ?,
                    finished_at = ?
              WHERE job_id = ? AND status = 'claimed'`,
          )
          .run(detail, effectiveNow, effectiveNow, prev.job_id);

        const updatedRow = this.db
          .prepare("SELECT * FROM provision_jobs WHERE job_id = ?")
          .get(prev.job_id) as Record<string, unknown>;
        const expiredRecord = mapProvisionJobRow(updatedRow);
        expired_jobs.push(expiredRecord);
        this.emitStream(
          "worker.updated",
          { kind: "provision_job.updated", job: expiredRecord },
          expiredRecord.attempt_id ? { attempt_id: expiredRecord.attempt_id } : undefined,
        );

        const prevAction =
          typeof prev.payload?.action === "string" ? prev.payload.action.trim() : "";
        const isAttemptlessAdminCleanup =
          prev.lane === "cleanup" &&
          prev.attempt_id === null &&
          (prevAction === "evict_slot" || prevAction === "cleanup_build_cache");

        if (
          !isAttemptlessAdminCleanup &&
          prev.lane !== "fast_rpc" &&
          prev.lane !== "reconcile" &&
          (prev.slot_id !== null || prev.attempt_id !== null || prev.lane === "build_up")
        ) {
          const reconcileJob = this.enqueueProvisionJob({
            attempt_id: prev.attempt_id,
            node_id: prev.node_id,
            lane: "reconcile",
            priority: 100,
            slot_id: prev.slot_id,
            requested_commit_sha: prev.requested_commit_sha,
            payload: {
              mode: "reconcile",
              reason: "PROVISIONER_LEASE_EXPIRED",
              expired_job_id: prev.job_id,
              expired_lane: prev.lane,
              slot_id: prev.slot_id,
              attempt_id: prev.attempt_id,
            },
          });
          spawned_reconcile_jobs.push(reconcileJob);
        }
      }

      return { expired_jobs, spawned_reconcile_jobs };
    });
  }

  upsertProvisionSlot(slot: ProvisionSlotRecord): ProvisionSlotRecord {
    const nodeId = typeof slot.node_id === "string" ? slot.node_id.trim() : "";
    if (!nodeId) {
      throw new ValidationError("Pole node_id slotu provisionera jest wymagane.");
    }
    const slotId = typeof slot.slot_id === "string" ? slot.slot_id.trim() : "";
    if (!slotId) {
      throw new ValidationError("Pole slot_id slotu provisionera jest wymagane.");
    }
    const composeProject = typeof slot.compose_project === "string" ? slot.compose_project.trim() : "";
    if (!composeProject) {
      throw new ValidationError("Pole compose_project slotu provisionera jest wymagane.");
    }
    if (!VALID_PROVISION_SLOT_STATES.has(slot.state)) {
      throw new ValidationError(`Nieprawidłowy stan slotu provisionera: '${String(slot.state)}'.`);
    }
    const currentCommitSha =
      typeof slot.current_commit_sha === "string" && slot.current_commit_sha.trim().length > 0
        ? slot.current_commit_sha.trim().toLowerCase()
        : null;
    const frontendReadyInt = slot.frontend_ready ? 1 : 0;
    const leasedAttemptId =
      typeof slot.leased_attempt_id === "string" && slot.leased_attempt_id.trim().length > 0
        ? slot.leased_attempt_id.trim()
        : null;
    const leasedRecorderSessionId =
      typeof slot.leased_recorder_session_id === "string" && slot.leased_recorder_session_id.trim().length > 0
        ? slot.leased_recorder_session_id.trim()
        : null;
    const freeDiskBytes =
      typeof slot.free_disk_bytes === "number" && Number.isFinite(slot.free_disk_bytes)
        ? Math.trunc(slot.free_disk_bytes)
        : null;
    const blockReason =
      typeof slot.block_reason === "string" && slot.block_reason.trim().length > 0
        ? slot.block_reason.trim()
        : null;
    let updatedAt = nowIso();
    if (typeof slot.updated_at === "string" && slot.updated_at.trim().length > 0) {
      const parsed = Date.parse(slot.updated_at);
      if (Number.isNaN(parsed)) {
        throw new ValidationError("Pole updated_at slotu musi być prawidłowym znacznikiem czasu ISO-8601.");
      }
      updatedAt = new Date(parsed).toISOString();
    }

    return this.runInTransaction(() => {
      this.db
        .prepare(
          `INSERT INTO provision_slots (
            node_id, slot_id, compose_project, state, current_commit_sha,
            frontend_ready, leased_attempt_id, leased_recorder_session_id,
            free_disk_bytes, block_reason, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
          ON CONFLICT(node_id, slot_id) DO UPDATE SET
            compose_project = excluded.compose_project,
            state = excluded.state,
            current_commit_sha = excluded.current_commit_sha,
            frontend_ready = excluded.frontend_ready,
            leased_attempt_id = excluded.leased_attempt_id,
            leased_recorder_session_id = excluded.leased_recorder_session_id,
            free_disk_bytes = excluded.free_disk_bytes,
            block_reason = excluded.block_reason,
            updated_at = excluded.updated_at`,
        )
        .run(
          nodeId,
          slotId,
          composeProject,
          slot.state,
          currentCommitSha,
          frontendReadyInt,
          leasedAttemptId,
          leasedRecorderSessionId,
          freeDiskBytes,
          blockReason,
          updatedAt,
        );

      const row = this.db
        .prepare("SELECT * FROM provision_slots WHERE node_id = ? AND slot_id = ?")
        .get(nodeId, slotId) as Record<string, unknown>;
      const record = mapProvisionSlotRow(row);
      this.emitStream("worker.updated", { kind: "provision_slot.updated", slot: record });
      return record;
    });
  }

  listProvisionSlots(nodeId?: string): ProvisionSlotRecord[] {
    if (typeof nodeId === "string" && nodeId.trim().length > 0) {
      const rows = this.db
        .prepare("SELECT * FROM provision_slots WHERE node_id = ? ORDER BY slot_id ASC")
        .all(nodeId.trim()) as Array<Record<string, unknown>>;
      return rows.map(mapProvisionSlotRow);
    }
    const rows = this.db
      .prepare("SELECT * FROM provision_slots ORDER BY node_id ASC, slot_id ASC")
      .all() as Array<Record<string, unknown>>;
    return rows.map(mapProvisionSlotRow);
  }

  notifyProvisionSlotsUpdated(nodeId: string, slots: readonly ProvisionSlotRecord[]): void {
    const cleanNodeId = typeof nodeId === "string" ? nodeId.trim() : "";
    this.emitStream("provisioner.slots_updated", {
      node_id: cleanNodeId || null,
      slots,
    });
  }

  upsertProvisionSlotsBatch(slots: readonly ProvisionSlotRecord[]): ProvisionSlotRecord[] {
    return this.runInTransaction(() => {
      const upserted: ProvisionSlotRecord[] = [];
      for (const slot of slots) {
        upserted.push(this.upsertProvisionSlot(slot));
      }
      if (upserted.length > 0) {
        const slotsByNode = new Map<string, ProvisionSlotRecord[]>();
        for (const slot of upserted) {
          const list = slotsByNode.get(slot.node_id) ?? [];
          list.push(slot);
          slotsByNode.set(slot.node_id, list);
        }
        for (const [nodeIdKey, nodeSlots] of slotsByNode.entries()) {
          this.notifyProvisionSlotsUpdated(nodeIdKey, nodeSlots);
        }
      }
      return upserted;
    });
  }

  nodeExistsForAdminAction(nodeId: string): boolean {
    const clean = typeof nodeId === "string" ? nodeId.trim() : "";
    if (!clean) return false;
    const nodeRow = this.db
      .prepare("SELECT 1 FROM runner_nodes WHERE node_id = ? LIMIT 1")
      .get(clean);
    if (nodeRow) return true;
    const slotRow = this.db
      .prepare("SELECT 1 FROM provision_slots WHERE node_id = ? LIMIT 1")
      .get(clean);
    if (slotRow) return true;
    const invRow = this.db
      .prepare("SELECT 1 FROM node_build_inventories WHERE node_id = ? LIMIT 1")
      .get(clean);
    return Boolean(invRow);
  }

  findActiveAdminCleanupProvisionJob(
    nodeId: string,
    action: "evict_slot" | "cleanup_build_cache",
    slotId?: string | null,
  ): ProvisionJobRecord | null {
    const cleanNodeId = typeof nodeId === "string" ? nodeId.trim() : "";
    if (!cleanNodeId) return null;
    const rows = this.db
      .prepare(
        `SELECT *
           FROM provision_jobs
          WHERE node_id = ?
            AND lane = 'cleanup'
            AND attempt_id IS NULL
            AND status IN ('queued', 'claimed')
          ORDER BY created_at DESC, rowid DESC`,
      )
      .all(cleanNodeId) as Array<Record<string, unknown>>;
    const cleanSlotId = typeof slotId === "string" && slotId.trim().length > 0 ? slotId.trim() : null;
    for (const row of rows) {
      const job = mapProvisionJobRow(row);
      const jobAction = typeof job.payload?.action === "string" ? job.payload.action.trim() : "";
      if (jobAction !== action) continue;
      if (action === "evict_slot") {
        const payloadSlotId =
          typeof job.payload?.slot_id === "string" && job.payload.slot_id.trim().length > 0
            ? job.payload.slot_id.trim()
            : null;
        if (job.slot_id === cleanSlotId || payloadSlotId === cleanSlotId) {
          return job;
        }
      } else {
        return job;
      }
    }
    return null;
  }

  upsertNodeBuildInventory(raw: NodeBuildInventorySnapshot): NodeBuildInventorySnapshot {
    const nodeId = typeof raw.node_id === "string" ? raw.node_id.trim() : "";
    if (!nodeId) {
      throw new ValidationError("Pole node_id inwentarza buildów jest wymagane.");
    }
    const activeCuda =
      typeof raw.active_cuda_architectures === "string" && raw.active_cuda_architectures.trim().length > 0
        ? raw.active_cuda_architectures.trim()
        : null;
    const maxBuiltVersions =
      typeof raw.max_built_versions === "number" && Number.isFinite(raw.max_built_versions)
        ? Math.max(1, Math.min(32, Math.trunc(raw.max_built_versions)))
        : DEFAULT_ARTIFACT_INDEX_ENTRIES;
    const maxBuiltBytes =
      typeof raw.max_built_bytes === "number" && Number.isFinite(raw.max_built_bytes) && raw.max_built_bytes >= 0
        ? Math.trunc(raw.max_built_bytes)
        : DEFAULT_ARTIFACT_INDEX_BYTES;
    const freeDiskBytes =
      typeof raw.free_disk_bytes === "number" && Number.isFinite(raw.free_disk_bytes) && raw.free_disk_bytes >= 0
        ? Math.trunc(raw.free_disk_bytes)
        : null;
    const diskUsedPct =
      typeof raw.disk_used_pct === "number" && Number.isFinite(raw.disk_used_pct)
        ? Math.max(0, Math.min(100, Number(raw.disk_used_pct)))
        : null;

    let updatedAt = nowIso();
    if (typeof raw.updated_at === "string" && raw.updated_at.trim().length > 0) {
      const parsed = Date.parse(raw.updated_at);
      if (Number.isNaN(parsed)) {
        throw new ValidationError("Pole updated_at inwentarza buildów musi być znacznikiem ISO-8601.");
      }
      updatedAt = new Date(parsed).toISOString();
    }

    const packages: BuiltPackageRecord[] = [];
    if (Array.isArray(raw.packages)) {
      for (const item of raw.packages) {
        if (!item || typeof item !== "object") continue;
        const pkgKey = typeof item.package_key === "string" ? item.package_key.trim().toLowerCase() : "";
        const commitSha = typeof item.commit_sha === "string" ? item.commit_sha.trim().toLowerCase() : "";
        if (!/^[0-9a-f]{64}$/.test(pkgKey) || !/^[0-9a-f]{40}$/.test(commitSha)) continue;
        const builtAtRaw = typeof item.built_at === "string" ? Date.parse(item.built_at) : Number.NaN;
        const builtAt = Number.isNaN(builtAtRaw) ? updatedAt : new Date(builtAtRaw).toISOString();
        const commitDateRaw = typeof item.commit_date === "string" ? Date.parse(item.commit_date) : Number.NaN;
        packages.push({
          node_id: nodeId,
          package_key: pkgKey,
          commit_sha: commitSha,
          commit_date: Number.isNaN(commitDateRaw) ? null : new Date(commitDateRaw).toISOString(),
          commit_title:
            typeof item.commit_title === "string" && item.commit_title.trim().length > 0
              ? item.commit_title.trim().slice(0, 240)
              : null,
          runtime_source_digest:
            typeof item.runtime_source_digest === "string" && item.runtime_source_digest.trim().length > 0
              ? item.runtime_source_digest.trim().toLowerCase()
              : null,
          source_dirty: Boolean(item.source_dirty),
          build_mode:
            typeof item.build_mode === "string" && item.build_mode.trim().length > 0
              ? item.build_mode.trim()
              : "cuda-fem-gpu",
          cuda_architectures:
            typeof item.cuda_architectures === "string" && item.cuda_architectures.trim().length > 0
              ? item.cuda_architectures.trim()
              : null,
          compatible_with_node: Boolean(item.compatible_with_node) && !item.source_dirty,
          size_bytes:
            typeof item.size_bytes === "number" && Number.isFinite(item.size_bytes) && item.size_bytes >= 0
              ? Math.trunc(item.size_bytes)
              : 0,
          built_at: builtAt,
        });
      }
    }
    packages.sort((a, b) => Date.parse(b.built_at) - Date.parse(a.built_at));
    if (packages.length > 64) {
      packages.length = 64;
    }

    const validRoles = new Set(["packages", "cargo", "pnpm"]);
    const sharedVolumes: SharedCacheVolumeStatus[] = [];
    if (Array.isArray(raw.shared_volumes)) {
      for (const vol of raw.shared_volumes) {
        if (!vol || typeof vol !== "object") continue;
        if (typeof vol.role !== "string" || !validRoles.has(vol.role)) continue;
        const volumeName = typeof vol.volume_name === "string" ? vol.volume_name.trim() : "";
        if (!volumeName) continue;
        sharedVolumes.push({
          role: vol.role as "packages" | "cargo" | "pnpm",
          volume_name: volumeName,
          present: Boolean(vol.present),
          ...(typeof vol.retained_entries === "number" && Number.isFinite(vol.retained_entries)
            ? { retained_entries: Math.max(0, Math.trunc(vol.retained_entries)) }
            : {}),
          ...(typeof vol.max_entries === "number" && Number.isFinite(vol.max_entries)
            ? { max_entries: Math.max(0, Math.trunc(vol.max_entries)) }
            : {}),
        });
      }
    }

    const validCleanupStatuses = new Set<PostBuildCleanupStatus>([
      "succeeded",
      "partial",
      "deferred_busy",
      "failed",
    ]);
    let lastCleanup: PostBuildCleanupReport | null = null;
    if (raw.last_cleanup && typeof raw.last_cleanup === "object") {
      const lc = raw.last_cleanup;
      const ranAtParsed = typeof lc.ran_at === "string" ? Date.parse(lc.ran_at) : Number.NaN;
      const status =
        typeof lc.status === "string" && validCleanupStatuses.has(lc.status as PostBuildCleanupStatus)
          ? (lc.status as PostBuildCleanupStatus)
          : "failed";
      const toStrArr = (value: unknown): string[] =>
        Array.isArray(value)
          ? value
              .filter((v): v is string => typeof v === "string" && v.trim().length > 0)
              .map((v) => v.trim())
              .slice(0, 64)
          : [];
      lastCleanup = {
        ran_at: Number.isNaN(ranAtParsed) ? updatedAt : new Date(ranAtParsed).toISOString(),
        trigger: lc.trigger === "manual" ? "manual" : "post_build",
        status,
        max_built_versions:
          typeof lc.max_built_versions === "number" && Number.isFinite(lc.max_built_versions)
            ? Math.max(1, Math.trunc(lc.max_built_versions))
            : maxBuiltVersions,
        kept_built_versions:
          typeof lc.kept_built_versions === "number" && Number.isFinite(lc.kept_built_versions)
            ? Math.max(0, Math.trunc(lc.kept_built_versions))
            : packages.length,
        evicted_package_keys: toStrArr(lc.evicted_package_keys),
        removed_dev_tags: toStrArr(lc.removed_dev_tags),
        removed_slot_images: toStrArr(lc.removed_slot_images),
        buildkit_summary:
          typeof lc.buildkit_summary === "string" && lc.buildkit_summary.trim().length > 0
            ? lc.buildkit_summary.trim().slice(0, 1000)
            : null,
        free_disk_bytes_before:
          typeof lc.free_disk_bytes_before === "number" && Number.isFinite(lc.free_disk_bytes_before)
            ? Math.trunc(lc.free_disk_bytes_before)
            : null,
        free_disk_bytes_after:
          typeof lc.free_disk_bytes_after === "number" && Number.isFinite(lc.free_disk_bytes_after)
            ? Math.trunc(lc.free_disk_bytes_after)
            : null,
        errors: toStrArr(lc.errors),
      };
    }

    const normalized: NodeBuildInventorySnapshot = {
      node_id: nodeId,
      active_cuda_architectures: activeCuda,
      max_built_versions: maxBuiltVersions,
      max_built_bytes: maxBuiltBytes,
      free_disk_bytes: freeDiskBytes,
      disk_used_pct: diskUsedPct,
      packages,
      shared_volumes: sharedVolumes,
      last_cleanup: lastCleanup,
      updated_at: updatedAt,
    };

    return this.runInTransaction(() => {
      this.db
        .prepare(
          `INSERT INTO node_build_inventories (node_id, snapshot_json, updated_at)
           VALUES (?, ?, ?)
           ON CONFLICT(node_id) DO UPDATE SET
             snapshot_json = excluded.snapshot_json,
             updated_at = excluded.updated_at`,
        )
        .run(nodeId, JSON.stringify(normalized), updatedAt);

      this.emitStream("provisioner.builds_updated", {
        node_id: nodeId,
        inventory: normalized,
      });
      return normalized;
    });
  }

  listNodeBuildInventories(nodeId?: string): NodeBuildInventorySnapshot[] {
    const rows =
      typeof nodeId === "string" && nodeId.trim().length > 0
        ? (this.db
            .prepare("SELECT snapshot_json FROM node_build_inventories WHERE node_id = ?")
            .all(nodeId.trim()) as Array<{ snapshot_json: string }>)
        : (this.db
            .prepare("SELECT snapshot_json FROM node_build_inventories ORDER BY node_id ASC")
            .all() as Array<{ snapshot_json: string }>);
    const out: NodeBuildInventorySnapshot[] = [];
    for (const row of rows) {
      try {
        const parsed = JSON.parse(row.snapshot_json) as NodeBuildInventorySnapshot;
        if (parsed && typeof parsed === "object" && typeof parsed.node_id === "string") {
          out.push(parsed);
        }
      } catch {
        // Ignore malformed legacy rows.
      }
    }
    return out;
  }

  findExistingBatchByIdempotencyKey(
    idempotencyKey: string | null | undefined,
    options: {
      scenario_ids: readonly string[];
      environment_id?: string | null;
      target_checkout?: string | null;
      target_commit?: string | null;
      target_ref_kind?: TargetRefKind | null;
      target_ref?: string | null;
      target_node_id?: string | null;
      requested_lane?: ExecutionLane | null;
      target_dirty?: boolean;
      force_rerun?: boolean;
      provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
      requested_by?: string;
    },
  ): { resolved_commit: string | null; runs: LabRunRecord[]; skipped: BatchRunSkippedItem[] } | null {
    const key = typeof idempotencyKey === "string" ? idempotencyKey.trim() : "";
    if (!key) return null;
    const prefixStart = `batch:${key}:`;
    const prefixEnd = `batch:${key};`;
    const rows = this.db
      .prepare(
        `SELECT *
           FROM lab_runs
          WHERE idempotency_key >= ?
            AND idempotency_key < ?
          ORDER BY created_at ASC, rowid ASC`,
      )
      .all(prefixStart, prefixEnd) as Array<Record<string, unknown>>;
    if (rows.length === 0) return null;

    const existingRuns = this.hydrateRunsBatch(rows, "full");
    const uniqueIds = Array.from(
      new Set(
        (options.scenario_ids ?? [])
          .filter((id): id is string => typeof id === "string" && id.trim().length > 0)
          .map((id) => id.trim()),
      ),
    );
    const frozenItems = this.freezeScenarioIds(uniqueIds);
    const expectedRunnableIds: string[] = [];
    const skipped: BatchRunSkippedItem[] = [];
    for (const pin of frozenItems) {
      if (pin.missing || !pin.version_id || !this.getScenario(pin.scenario_id)) {
        skipped.push({ scenario_id: pin.scenario_id, reason: "Scenariusz nie istnieje lub brak wersji." });
      } else {
        expectedRunnableIds.push(pin.scenario_id);
      }
    }

    const existingScenarioIds = existingRuns.map((r) => r.scenario_id).sort();
    const expectedSorted = [...expectedRunnableIds].sort();
    const sameScenarios =
      existingScenarioIds.length === expectedSorted.length &&
      existingScenarioIds.every((id, idx) => id === expectedSorted[idx]);

    const first = existingRuns[0]!;
    const reqKind = isTargetRefKind(options.target_ref_kind) ? options.target_ref_kind : null;
    const reqRef =
      typeof options.target_ref === "string" && options.target_ref.trim().length > 0
        ? options.target_ref.trim()
        : null;
    const reqCommit =
      typeof options.target_commit === "string" && options.target_commit.trim().length > 0
        ? options.target_commit.trim().toLowerCase()
        : null;
    const reqNodeId =
      typeof options.target_node_id === "string" && options.target_node_id.trim().length > 0
        ? options.target_node_id.trim()
        : null;
    const reqLane = isExecutionLane(options.requested_lane) ? options.requested_lane : null;
    const reqEnv =
      typeof options.environment_id === "string" && options.environment_id.trim().length > 0
        ? options.environment_id.trim()
        : null;
    const reqProvisionMode = options.provision_mode ?? "reuse_or_build";
    const reqBy =
      typeof options.requested_by === "string" && options.requested_by.trim().length > 0
        ? options.requested_by.trim()
        : "operator";

    const commitMatches = reqCommit === null || (first.target_commit ?? null) === reqCommit;
    const envMatches = reqEnv === null || existingRuns.every((r) => r.environment_id === reqEnv);
    const kindMatches = (first.requested_target_kind ?? null) === reqKind;
    const expectedRef =
      reqRef ??
      (reqKind === "latest_remote_master"
        ? "master"
        : reqKind === "commit_sha" && reqCommit
          ? reqCommit.slice(0, 8)
          : null);
    const refMatches =
      reqKind === "worktree"
        ? !options.target_checkout || first.target_checkout === options.target_checkout.trim()
        : (first.requested_ref ?? null) === expectedRef ||
          (reqKind === "latest_remote_master" && reqRef === null && first.requested_ref === null);
    const nodeMatches = reqNodeId === null || (first.requested_node_id ?? null) === reqNodeId;
    const laneMatches = reqLane === null || existingRuns.every((r) => (r.requested_lane ?? null) === reqLane);
    const dirtyMatches =
      reqKind === "worktree" ? true : Boolean(first.target_dirty) === Boolean(options.target_dirty);
    const provisionMatches = (first.provision_mode ?? "reuse_or_build") === reqProvisionMode;
    const actorMatches = first.requested_by === reqBy;

    if (
      !sameScenarios ||
      !commitMatches ||
      !envMatches ||
      !kindMatches ||
      !refMatches ||
      !nodeMatches ||
      !laneMatches ||
      !dirtyMatches ||
      !provisionMatches ||
      !actorMatches
    ) {
      throw new ConflictError(
        "Powtórzony klucz idempotencji z inną treścią żądania zbiorczego.",
        "IDEMPOTENCY_CONFLICT",
      );
    }

    return {
      resolved_commit: first.target_commit ?? null,
      runs: existingRuns,
      skipped,
    };
  }

  enqueueBatchRuns(options: {
    scenario_ids: readonly string[];
    environment_id?: string | null;
    target_checkout?: string | null;
    target_commit?: string | null;
    target_ref_kind?: TargetRefKind | null;
    target_ref?: string | null;
    target_node_id?: string | null;
    requested_lane?: ExecutionLane | null;
    target_dirty?: boolean;
    force_rerun?: boolean;
    machine_id?: string | null;
    provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
    trigger_source?: RunTriggerSource;
    requested_by?: string;
    triggered_by_user_id?: string | null;
    idempotency_key?: string | null;
  }): { resolved_commit: string | null; runs: LabRunRecord[]; skipped: BatchRunSkippedItem[] } {
    const uniqueIds = Array.from(
      new Set(
        (options.scenario_ids ?? [])
          .filter((id): id is string => typeof id === "string" && id.trim().length > 0)
          .map((id) => id.trim()),
      ),
    );
    if (uniqueIds.length === 0) {
      throw new ValidationError("Wybierz co najmniej jeden scenariusz do uruchomienia zbiorczego.");
    }
    if (uniqueIds.length > 200) {
      throw new ValidationError("Jedno zlecenie zbiorcze może obejmować maksymalnie 200 scenariuszy.");
    }

    const explicitEnvId =
      typeof options.environment_id === "string" && options.environment_id.trim().length > 0
        ? options.environment_id.trim()
        : null;
    if (explicitEnvId && !this.getEnvironment(explicitEnvId)) {
      throw new ValidationError(`Środowisko '${explicitEnvId}' nie istnieje.`, [
        {
          field: "environment_id",
          code: "ENVIRONMENT_NOT_FOUND",
          message: `Środowisko '${explicitEnvId}' nie istnieje.`,
        },
      ]);
    }

    const targetCommit =
      typeof options.target_commit === "string" && options.target_commit.trim().length > 0
        ? options.target_commit.trim().toLowerCase()
        : null;
    const targetRefKind: TargetRefKind | null = isTargetRefKind(options.target_ref_kind)
      ? options.target_ref_kind
      : null;
    const targetRef =
      typeof options.target_ref === "string" && options.target_ref.trim().length > 0
        ? options.target_ref.trim()
        : null;
    const targetNodeId =
      typeof options.target_node_id === "string" && options.target_node_id.trim().length > 0
        ? options.target_node_id.trim()
        : null;
    const targetDirty = Boolean(options.target_dirty);
    const forceRerun = Boolean(options.force_rerun);
    const firstProvisionMode = options.provision_mode ?? "reuse_or_build";
    const subsequentProvisionMode =
      firstProvisionMode === "none" ? "none" : "reuse_or_build";

    this.reconcileExpiredLeases();
    return this.runInTransaction(() => {
      const frozenItems = this.freezeScenarioIds(uniqueIds);
      const runs: LabRunRecord[] = [];
      const skipped: BatchRunSkippedItem[] = [];
      let enqueuedIndex = 0;

      for (const pin of frozenItems) {
        if (pin.missing || !pin.version_id) {
          skipped.push({ scenario_id: pin.scenario_id, reason: "Scenariusz nie istnieje lub brak wersji." });
          continue;
        }
        const scenario = this.getScenario(pin.scenario_id);
        if (!scenario) {
          skipped.push({ scenario_id: pin.scenario_id, reason: "Nie znaleziono scenariusza." });
          continue;
        }
        const { run } = this.enqueueRun({
          scenario_id: pin.scenario_id,
          version_id: pin.version_id,
          environment_id: explicitEnvId,
          target_checkout: options.target_checkout ?? null,
          target_commit: targetCommit,
          requested_target_kind: targetRefKind,
          requested_ref: targetRef,
          requested_node_id: targetNodeId,
          requested_lane: options.requested_lane ?? null,
          target_dirty: targetDirty,
          force_rerun: forceRerun,
          machine_id: options.machine_id ?? targetNodeId,
          provision_mode: enqueuedIndex === 0 ? firstProvisionMode : subsequentProvisionMode,
          trigger_source: options.trigger_source ?? "portal",
          requested_by: options.requested_by ?? "operator",
          triggered_by_user_id: options.triggered_by_user_id ?? null,
          idempotency_key: options.idempotency_key ? `batch:${options.idempotency_key}:${pin.scenario_id}` : null,
        });
        runs.push(run);
        enqueuedIndex += 1;
      }

      return { resolved_commit: targetCommit, runs, skipped };
    });
  }

  private hasTableColumn(tableName: "lab_runs" | "run_attempts", columnName: string): boolean {
    const cols = this.db.prepare(`PRAGMA table_info(${tableName})`).all() as Array<{ name: string }>;
    return cols.some((c) => c.name === columnName);
  }

  setRunPinned(labRunId: string, pinned = true): void {
    const existing = this.db
      .prepare("SELECT lab_run_id FROM lab_runs WHERE lab_run_id = ?")
      .get(labRunId) as { lab_run_id: string } | undefined;
    if (!existing) {
      throw new NotFoundError(`Nie znaleziono uruchomienia '${labRunId}'.`);
    }
    if (this.hasTableColumn("lab_runs", "pinned")) {
      this.db
        .prepare("UPDATE lab_runs SET pinned = ?, updated_at = ? WHERE lab_run_id = ?")
        .run(pinned ? 1 : 0, nowIso(), labRunId);
    }
  }

  setAttemptPinned(attemptId: string, pinned = true): void {
    const existing = this.db
      .prepare("SELECT attempt_id FROM run_attempts WHERE attempt_id = ?")
      .get(attemptId) as { attempt_id: string } | undefined;
    if (!existing) {
      throw new NotFoundError(`Nie znaleziono próby '${attemptId}'.`);
    }
    if (this.hasTableColumn("run_attempts", "pinned")) {
      this.db
        .prepare("UPDATE run_attempts SET pinned = ?, updated_at = ? WHERE attempt_id = ?")
        .run(pinned ? 1 : 0, nowIso(), attemptId);
    }
  }

  listTerminalAttemptsForRetentionGc(): RetentionGcAttemptCandidateRow[] {
    const hasAttemptPinned = this.hasTableColumn("run_attempts", "pinned");
    const hasRunPinned = this.hasTableColumn("lab_runs", "pinned");
    const attemptPinnedExpr = hasAttemptPinned ? "COALESCE(a.pinned, 0)" : "0";
    const runPinnedExpr = hasRunPinned ? "COALESCE(r.pinned, 0)" : "0";

    const rows = this.db
      .prepare(
        `SELECT
           a.attempt_id,
           a.lab_run_id,
           a.scenario_id,
           COALESCE(s.catalog_tier, 'exploratory') AS catalog_tier,
           (${attemptPinnedExpr} = 1 OR ${runPinnedExpr} = 1) AS is_pinned,
           EXISTS (
             SELECT 1 FROM github_issue_links ghl
              WHERE ghl.state = 'open'
                AND (
                  ghl.last_lab_run_id = r.lab_run_id
                  OR (r.github_issue_number IS NOT NULL AND ghl.scenario_id = r.scenario_id AND ghl.issue_number = r.github_issue_number)
                  OR (ghl.scenario_id = r.scenario_id AND ghl.profile = r.requested_profile)
                )
           ) AS has_open_github_issue,
           (
             EXISTS (SELECT 1 FROM attempt_artifacts art WHERE art.attempt_id = a.attempt_id)
             OR EXISTS (SELECT 1 FROM attempt_logs lg WHERE lg.attempt_id = a.attempt_id)
           ) AS has_artifacts_or_logs,
           EXISTS (
             SELECT 1 FROM attempt_events ev
              WHERE ev.attempt_id = a.attempt_id
                AND ev.event_type = 'attempt.retention_purged'
           ) AS already_purged,
           a.finished_at,
           a.updated_at,
           a.created_at
         FROM run_attempts a
         JOIN lab_runs r ON r.lab_run_id = a.lab_run_id
         JOIN scenarios s ON s.scenario_id = a.scenario_id
         WHERE a.status IN ('completed', 'failed', 'cancelled')
           AND r.status IN ('completed', 'cancelled')
         ORDER BY a.created_at ASC, a.attempt_id ASC`,
      )
      .all() as Array<Record<string, unknown>>;

    return rows.map((row) => ({
      attempt_id: String(row.attempt_id),
      lab_run_id: String(row.lab_run_id),
      scenario_id: String(row.scenario_id),
      catalog_tier: isCatalogTier(row.catalog_tier) ? row.catalog_tier : "exploratory",
      pinned: Number(row.is_pinned) === 1,
      has_open_github_issue: Number(row.has_open_github_issue) === 1,
      has_artifacts_or_logs: Number(row.has_artifacts_or_logs) === 1,
      already_purged: Number(row.already_purged) === 1,
      finished_at:
        row.finished_at === null || row.finished_at === undefined ? null : String(row.finished_at),
      updated_at: String(row.updated_at),
      created_at: String(row.created_at),
    }));
  }

  purgeAttemptArtifactsAndLogsForRetentionGc(attemptId: string, diskDeletedBytes: number): number {
    this.liveFrames.delete(attemptId);
    return this.runInTransaction(() => {
      const attemptRow = this.db
        .prepare("SELECT lab_run_id FROM run_attempts WHERE attempt_id = ?")
        .get(attemptId) as { lab_run_id: string } | undefined;
      if (!attemptRow) return 0;

      const logSizeRow = this.db
        .prepare("SELECT COALESCE(SUM(LENGTH(CAST(line AS BLOB))), 0) AS total_bytes FROM attempt_logs WHERE attempt_id = ?")
        .get(attemptId) as { total_bytes: number } | undefined;
      const logBytes = Number(logSizeRow?.total_bytes ?? 0);

      this.db.prepare("DELETE FROM attempt_artifacts WHERE attempt_id = ?").run(attemptId);
      this.db.prepare("DELETE FROM attempt_logs WHERE attempt_id = ?").run(attemptId);

      this.appendEventInternal({
        lab_run_id: attemptRow.lab_run_id,
        attempt_id: attemptId,
        level: "info",
        source: "portal",
        event_type: "attempt.retention_purged",
        message: `Zrotowano artefakty i logi próby ${attemptId} (zwolniono ${diskDeletedBytes + logBytes} B; zachowano metryki numeryczne).`,
        payload: {
          disk_deleted_bytes: diskDeletedBytes,
          log_deleted_bytes: logBytes,
        },
      });

      return logBytes;
    });
  }

  private getMaxRunAttemptRowIdInternal(): number {
    const row = this.db
      .prepare("SELECT COALESCE(MAX(rowid), 0) AS max_rowid FROM run_attempts")
      .get() as { max_rowid: number } | undefined;
    return Number(row?.max_rowid ?? 0);
  }

  private hydrateGpuQuarantineStateFromAuditLog(): void {
    this.gpuHardwareFailureStreaks.clear();
    this.quarantinedGpus.clear();
    this.evaluatedGpuHardwareFaultAttempts.clear();
    this.gpuStreakResetRowIdByKey.clear();
    this.gpuStreakResetAtByKey.clear();
    const rows = this.db
      .prepare(
        `SELECT action, target_id, metadata_json, created_at
           FROM security_audit_log
          WHERE target_type = 'gpu_device'
             OR action = 'admin.maintenance.reset_history'
          ORDER BY audit_id ASC`,
      )
      .all() as Array<{
      action: string;
      target_id: string | null;
      metadata_json: string;
      created_at: string;
    }>;

    for (const row of rows) {
      if (row.action === "admin.maintenance.reset_history") {
        // Execution history reset + VACUUM resets run_attempts rowids back to 1;
        // clear prior rowid reset markers so post-reset GPU faults are never blinded.
        this.gpuHardwareFailureStreaks.clear();
        this.evaluatedGpuHardwareFaultAttempts.clear();
        this.gpuStreakResetRowIdByKey.clear();
        this.gpuStreakResetAtByKey.clear();
        continue;
      }
      const meta = parsePlainJsonObject(row.metadata_json);
      const rawUuid =
        (typeof meta.gpu_uuid === "string" && meta.gpu_uuid.trim()) ||
        (typeof row.target_id === "string" && row.target_id.trim()) ||
        "";
      if (!rawUuid) continue;
      const key = rawUuid.toLowerCase();
      const nodeId = typeof meta.node_id === "string" && meta.node_id.trim() ? meta.node_id.trim() : null;
      const attemptId =
        typeof meta.attempt_id === "string" && meta.attempt_id.trim() ? meta.attempt_id.trim() : null;
      const hwError =
        typeof meta.hardware_error === "string" && meta.hardware_error.trim()
          ? meta.hardware_error.trim()
          : typeof meta.last_error === "string" && meta.last_error.trim()
            ? meta.last_error.trim()
            : "GPU hardware fault";

      if (row.action === "gpu.hardware_failure") {
        let streak = this.gpuHardwareFailureStreaks.get(key);
        if (!streak) {
          streak = {
            gpu_uuid: rawUuid,
            node_id: nodeId,
            count: 0,
            last_error: hwError,
            last_attempt_id: attemptId,
            counted_attempts: new Set<string>(),
          };
          this.gpuHardwareFailureStreaks.set(key, streak);
        }
        streak.gpu_uuid = rawUuid;
        if (nodeId) streak.node_id = nodeId;
        streak.count =
          typeof meta.consecutive_failures === "number" && Number.isFinite(meta.consecutive_failures)
            ? Math.max(1, Math.trunc(meta.consecutive_failures))
            : streak.count + 1;
        streak.last_error = hwError;
        if (attemptId) {
          streak.last_attempt_id = attemptId;
          streak.counted_attempts.add(attemptId);
          this.evaluatedGpuHardwareFaultAttempts.add(`${key}::${attemptId}`);
        }
      } else if (row.action === "gpu.hardware_healthy") {
        if (!this.quarantinedGpus.has(key)) {
          this.gpuHardwareFailureStreaks.delete(key);
        }
        this.gpuStreakResetAtByKey.set(key, row.created_at);
        if (
          typeof meta.reset_at_attempt_rowid === "number" &&
          Number.isFinite(meta.reset_at_attempt_rowid)
        ) {
          this.gpuStreakResetRowIdByKey.set(key, Math.trunc(meta.reset_at_attempt_rowid));
        }
      } else if (row.action === "gpu.quarantined") {
        const streak = this.gpuHardwareFailureStreaks.get(key);
        const count =
          typeof meta.consecutive_failures === "number" && Number.isFinite(meta.consecutive_failures)
            ? Math.max(1, Math.trunc(meta.consecutive_failures))
            : (streak?.count ?? 3);
        this.quarantinedGpus.set(key, {
          gpu_uuid: rawUuid,
          node_id: nodeId ?? streak?.node_id ?? null,
          consecutive_failures: count,
          last_error: hwError,
          quarantined_at:
            typeof meta.quarantined_at === "string" && meta.quarantined_at.trim()
              ? meta.quarantined_at.trim()
              : row.created_at,
          last_attempt_id: attemptId ?? streak?.last_attempt_id ?? null,
        });
      } else if (row.action === "gpu.unquarantined") {
        this.quarantinedGpus.delete(key);
        this.gpuHardwareFailureStreaks.delete(key);
        this.gpuStreakResetAtByKey.set(key, row.created_at);
        if (
          typeof meta.reset_at_attempt_rowid === "number" &&
          Number.isFinite(meta.reset_at_attempt_rowid)
        ) {
          this.gpuStreakResetRowIdByKey.set(key, Math.trunc(meta.reset_at_attempt_rowid));
        }
      }
    }
  }

  listQuarantinedGpus(): GpuQuarantineRecord[] {
    return Array.from(this.quarantinedGpus.values()).sort((a, b) =>
      a.gpu_uuid.localeCompare(b.gpu_uuid),
    );
  }

  isGpuQuarantined(gpuUuid: string): boolean {
    if (typeof gpuUuid !== "string" || !gpuUuid.trim()) return false;
    return this.quarantinedGpus.has(gpuUuid.trim().toLowerCase());
  }

  clearGpuQuarantine(gpuUuid: string, actor = "admin", audit?: SecurityAuditContext): boolean {
    const trimmed = typeof gpuUuid === "string" ? gpuUuid.trim() : "";
    if (!trimmed) return false;
    const key = trimmed.toLowerCase();
    const existing = this.quarantinedGpus.get(key);
    if (!existing) return false;
    this.runInTransaction(() => {
      const resetRowId = this.getMaxRunAttemptRowIdInternal();
      this.quarantinedGpus.delete(key);
      this.gpuHardwareFailureStreaks.delete(key);
      const entry = this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? actor,
        action: "gpu.unquarantined",
        target_type: "gpu_device",
        target_id: existing.gpu_uuid,
        ip_address: audit?.ip_address ?? null,
        metadata: {
          gpu_uuid: existing.gpu_uuid,
          node_id: existing.node_id,
          reset_at_attempt_rowid: resetRowId,
        },
      });
      this.gpuStreakResetRowIdByKey.set(key, resetRowId);
      this.gpuStreakResetAtByKey.set(key, entry.created_at);
    });
    return true;
  }

  private detectAttemptHardwareFaultInternal(attemptId: string): string | null {
    const events = this.db
      .prepare(
        `SELECT e.message
           FROM run_attempts a
           JOIN attempt_events e ON e.lab_run_id = a.lab_run_id AND e.attempt_id = a.attempt_id
          WHERE a.attempt_id = ?
          ORDER BY e.seq DESC
          LIMIT 20`,
      )
      .all(attemptId) as Array<{ message: string }>;
    for (const ev of events) {
      const m = ev.message.match(GPU_HARDWARE_FAULT_RE);
      if (m?.[0]) return m[0].trim().slice(0, 240);
    }

    const logs = this.db
      .prepare(
        `SELECT line FROM attempt_logs
          WHERE attempt_id = ?
          ORDER BY log_id DESC
          LIMIT 60`,
      )
      .all(attemptId) as Array<{ line: string }>;
    for (const lg of logs) {
      const m = lg.line.match(GPU_HARDWARE_FAULT_RE);
      if (m?.[0]) return m[0].trim().slice(0, 240);
    }

    const attemptRow = this.db
      .prepare("SELECT result_json FROM run_attempts WHERE attempt_id = ?")
      .get(attemptId) as { result_json: string | null } | undefined;
    if (attemptRow?.result_json) {
      const m = attemptRow.result_json.match(GPU_HARDWARE_FAULT_RE);
      if (m?.[0]) return m[0].trim().slice(0, 240);
    }

    return null;
  }

  recordGpuHardwareOutcome(input: {
    gpu_uuid: string;
    node_id?: string | null;
    attempt_id?: string | null;
    hardware_error?: string | null;
    threshold?: number;
    force_new_strike?: boolean;
  }): {
    gpu_uuid: string;
    consecutive_failures: number;
    quarantined: boolean;
    newly_quarantined: boolean;
    quarantine_record: GpuQuarantineRecord | null;
  } {
    const rawUuid = typeof input.gpu_uuid === "string" ? input.gpu_uuid.trim() : "";
    if (!rawUuid) {
      throw new ValidationError("Pole gpu_uuid jest wymagane do śledzenia stanu karty GPU.");
    }
    const key = rawUuid.toLowerCase();
    const nodeId =
      typeof input.node_id === "string" && input.node_id.trim().length > 0 ? input.node_id.trim() : null;
    const attemptId =
      typeof input.attempt_id === "string" && input.attempt_id.trim().length > 0
        ? input.attempt_id.trim()
        : null;
    const hwError =
      typeof input.hardware_error === "string" && input.hardware_error.trim().length > 0
        ? input.hardware_error.trim().slice(0, 500)
        : null;
    const threshold =
      typeof input.threshold === "number" && Number.isFinite(input.threshold) && input.threshold >= 1
        ? Math.trunc(input.threshold)
        : 3;

    return this.runInTransaction(() => {
      if (!hwError) {
        const existingQuarantine = this.quarantinedGpus.get(key) ?? null;
        if (existingQuarantine) {
          return {
            gpu_uuid: existingQuarantine.gpu_uuid,
            consecutive_failures: existingQuarantine.consecutive_failures,
            quarantined: true,
            newly_quarantined: false,
            quarantine_record: existingQuarantine,
          };
        }
        const prevStreak = this.gpuHardwareFailureStreaks.get(key);
        if (prevStreak && prevStreak.count > 0) {
          const resetRowId = this.getMaxRunAttemptRowIdInternal();
          this.gpuHardwareFailureStreaks.delete(key);
          const entry = this.appendSecurityAuditLog({
            actor_kind: "system",
            actor_id: "reconcile-supervisor",
            action: "gpu.hardware_healthy",
            target_type: "gpu_device",
            target_id: prevStreak.gpu_uuid,
            metadata: {
              gpu_uuid: prevStreak.gpu_uuid,
              node_id: nodeId ?? prevStreak.node_id,
              attempt_id: attemptId,
              reset_at_attempt_rowid: resetRowId,
            },
          });
          this.gpuStreakResetRowIdByKey.set(key, resetRowId);
          this.gpuStreakResetAtByKey.set(key, entry.created_at);
        }
        return {
          gpu_uuid: rawUuid,
          consecutive_failures: 0,
          quarantined: false,
          newly_quarantined: false,
          quarantine_record: null,
        };
      }

      let streak = this.gpuHardwareFailureStreaks.get(key);
      if (!streak) {
        streak = {
          gpu_uuid: rawUuid,
          node_id: nodeId,
          count: 0,
          last_error: hwError,
          last_attempt_id: attemptId,
          counted_attempts: new Set<string>(),
        };
        this.gpuHardwareFailureStreaks.set(key, streak);
      }
      if (nodeId) {
        streak.node_id = nodeId;
      }

      const alreadyCountedForAttempt =
        !input.force_new_strike &&
        attemptId !== null &&
        (streak.counted_attempts.has(attemptId) ||
          this.evaluatedGpuHardwareFaultAttempts.has(`${key}::${attemptId}`));

      if (!alreadyCountedForAttempt) {
        streak.count += 1;
        streak.last_error = hwError;
        if (attemptId) {
          streak.last_attempt_id = attemptId;
          streak.counted_attempts.add(attemptId);
          this.evaluatedGpuHardwareFaultAttempts.add(`${key}::${attemptId}`);
        }
        this.appendSecurityAuditLog({
          actor_kind: "system",
          actor_id: "reconcile-supervisor",
          action: "gpu.hardware_failure",
          target_type: "gpu_device",
          target_id: streak.gpu_uuid,
          metadata: {
            gpu_uuid: streak.gpu_uuid,
            node_id: streak.node_id,
            attempt_id: attemptId,
            consecutive_failures: streak.count,
            hardware_error: hwError,
          },
        });
      }

      let newlyQuarantined = false;
      let quarantineRecord = this.quarantinedGpus.get(key) ?? null;
      if (!quarantineRecord && streak.count >= threshold) {
        const quarantinedAt = nowIso();
        quarantineRecord = {
          gpu_uuid: streak.gpu_uuid,
          node_id: streak.node_id,
          consecutive_failures: streak.count,
          last_error: streak.last_error,
          quarantined_at: quarantinedAt,
          last_attempt_id: streak.last_attempt_id,
        };
        this.quarantinedGpus.set(key, quarantineRecord);
        newlyQuarantined = true;
        this.appendSecurityAuditLog({
          actor_kind: "system",
          actor_id: "reconcile-supervisor",
          action: "gpu.quarantined",
          target_type: "gpu_device",
          target_id: streak.gpu_uuid,
          metadata: {
            gpu_uuid: quarantineRecord.gpu_uuid,
            node_id: quarantineRecord.node_id,
            attempt_id: quarantineRecord.last_attempt_id,
            consecutive_failures: quarantineRecord.consecutive_failures,
            last_error: quarantineRecord.last_error,
            quarantined_at: quarantinedAt,
          },
        });
        this.emitStream("worker.updated", {
          kind: "gpu.quarantined",
          quarantine: quarantineRecord,
        });
      } else if (quarantineRecord && !alreadyCountedForAttempt) {
        quarantineRecord = {
          ...quarantineRecord,
          consecutive_failures: streak.count,
          last_error: streak.last_error,
          last_attempt_id: streak.last_attempt_id,
        };
        this.quarantinedGpus.set(key, quarantineRecord);
      }

      return {
        gpu_uuid: streak.gpu_uuid,
        consecutive_failures: streak.count,
        quarantined: Boolean(quarantineRecord),
        newly_quarantined: newlyQuarantined,
        quarantine_record: quarantineRecord,
      };
    });
  }

  confirmProvisionerReconcileClean(
    attemptId: string,
    input: ConfirmProvisionerReconcileCleanInput,
  ): ConfirmProvisionerReconcileCleanResult {
    const trimmedAttemptId = typeof attemptId === "string" ? attemptId.trim() : "";
    if (!trimmedAttemptId) {
      throw new ValidationError("Identyfikator attempt_id jest wymagany.");
    }

    const attempt = this.db
      .prepare("SELECT * FROM run_attempts WHERE attempt_id = ?")
      .get(trimmedAttemptId) as Record<string, unknown> | undefined;
    if (!attempt) {
      throw new NotFoundError(`Nie znaleziono próby '${trimmedAttemptId}'.`);
    }

    const reservations = this.db
      .prepare(
        `SELECT reservation_id, resource_kind, node_id, gpu_uuid, gpu_model, status
           FROM resource_reservations
          WHERE attempt_id = ?
          ORDER BY acquired_at ASC`,
      )
      .all(trimmedAttemptId) as Array<{
      reservation_id: string;
      resource_kind: ResourceReservationRecord["resource_kind"];
      node_id: string | null;
      gpu_uuid: string | null;
      gpu_model: string | null;
      status: string;
    }>;

    const heldGpuRes =
      reservations.find((r) => r.gpu_uuid !== null && r.status === "held_reconciling") ??
      reservations.find((r) => r.gpu_uuid !== null) ??
      null;

    const reservedGpuUuid =
      heldGpuRes?.gpu_uuid ??
      (typeof attempt.allocated_gpu_uuid === "string" && attempt.allocated_gpu_uuid.trim()
        ? attempt.allocated_gpu_uuid.trim()
        : null);
    const requestedGpuUuid =
      typeof input.gpu_uuid === "string" && input.gpu_uuid.trim().length > 0
        ? input.gpu_uuid.trim()
        : null;

    if (
      reservedGpuUuid &&
      requestedGpuUuid &&
      reservedGpuUuid.toLowerCase() !== requestedGpuUuid.toLowerCase()
    ) {
      throw new ConflictError(
        `Potwierdzenie dotyczy innej karty GPU ('${requestedGpuUuid}') niż zarezerwowana przez próbę ('${reservedGpuUuid}').`,
        "GPU_UUID_MISMATCH",
      );
    }

    const effectiveGpuUuid = reservedGpuUuid ?? requestedGpuUuid;
    const effectiveNodeId =
      (typeof input.node_id === "string" && input.node_id.trim().length > 0
        ? input.node_id.trim()
        : null) ??
      heldGpuRes?.node_id ??
      (typeof attempt.allocated_node_id === "string" && attempt.allocated_node_id.trim()
        ? attempt.allocated_node_id.trim()
        : null);

    const explicitHardwareError =
      typeof input.hardware_error === "string" && input.hardware_error.trim().length > 0
        ? input.hardware_error.trim()
        : null;
    const detectedHardwareError =
      explicitHardwareError ?? this.detectAttemptHardwareFaultInternal(trimmedAttemptId);

    if (input.zero_active_compute_pids !== true) {
      if (effectiveGpuUuid && detectedHardwareError) {
        this.recordGpuHardwareOutcome({
          gpu_uuid: effectiveGpuUuid,
          node_id: effectiveNodeId,
          attempt_id: trimmedAttemptId,
          hardware_error: detectedHardwareError,
          force_new_strike: true,
        });
      }
      const pidsList =
        Array.isArray(input.active_compute_pids) && input.active_compute_pids.length > 0
          ? ` (aktywne PID: ${input.active_compute_pids.join(", ")})`
          : "";
      throw new ConflictError(
        `Odmowa zwolnienia rezerwacji held_reconciling dla próby '${trimmedAttemptId}': wymagane zero_active_compute_pids === true${pidsList}.`,
        "GPU_COMPUTE_PIDS_ACTIVE",
      );
    }

    let hwOutcome = {
      gpu_uuid: effectiveGpuUuid ?? "",
      consecutive_failures: 0,
      quarantined: effectiveGpuUuid ? this.isGpuQuarantined(effectiveGpuUuid) : false,
      newly_quarantined: false,
      quarantine_record: effectiveGpuUuid
        ? (this.quarantinedGpus.get(effectiveGpuUuid.toLowerCase()) ?? null)
        : null,
    };

    if (effectiveGpuUuid) {
      hwOutcome = this.recordGpuHardwareOutcome({
        gpu_uuid: effectiveGpuUuid,
        node_id: effectiveNodeId,
        attempt_id: trimmedAttemptId,
        hardware_error: detectedHardwareError,
      });
    }

    const attemptStatus = String(attempt.status);
    const hasHeldReservation = reservations.some((r) => r.status === "held_reconciling");
    let run: LabRunRecord;
    let released = false;
    let alreadyReconciled = false;

    if (attemptStatus === "reconciling") {
      const actorId = `provisioner:${effectiveNodeId ?? "host"}`;
      run = this.reconcileAttempt(
        trimmedAttemptId,
        {
          confirmed_target_state: "stopped",
          actor: actorId,
          actor_role: "operator",
          target_execution_id: input.target_execution_id ?? undefined,
          note:
            input.note ??
            (detectedHardwareError
              ? `Auto-reconcile (nvidia-smi zero compute PIDs; hardware fault: ${detectedHardwareError})`
              : "Auto-reconcile: nvidia-smi potwierdziło zero aktywnych procesów obliczeniowych"),
        },
        { actor_kind: "system", actor_id: actorId },
      );
      released = true;
    } else if (hasHeldReservation) {
      const now = nowIso();
      this.runInTransaction(() => {
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'released', released_at = ?
              WHERE attempt_id = ? AND status = 'held_reconciling'`,
          )
          .run(now, trimmedAttemptId);
        this.appendSecurityAuditLog({
          actor_kind: "system",
          actor_id: `provisioner:${effectiveNodeId ?? "host"}`,
          action: "attempt.reconciled",
          target_type: "run_attempt",
          target_id: trimmedAttemptId,
          metadata: {
            lab_run_id: String(attempt.lab_run_id),
            gpu_uuid: effectiveGpuUuid,
            zero_active_compute_pids: true,
          },
        });
      });
      const loaded = this.getRun(String(attempt.lab_run_id));
      if (!loaded) {
        throw new NotFoundError(`Nie znaleziono uruchomienia '${String(attempt.lab_run_id)}'.`);
      }
      run = loaded;
      released = true;
    } else if (
      attemptStatus === "completed" ||
      attemptStatus === "failed" ||
      attemptStatus === "cancelled"
    ) {
      const loaded = this.getRun(String(attempt.lab_run_id));
      if (!loaded) {
        throw new NotFoundError(`Nie znaleziono uruchomienia '${String(attempt.lab_run_id)}'.`);
      }
      run = loaded;
      alreadyReconciled = true;
    } else {
      throw new ConflictError(
        `Próba '${trimmedAttemptId}' nie znajduje się w stanie uzgadniania (bieżący stan: '${attemptStatus}').`,
        "ATTEMPT_NOT_RECONCILING",
      );
    }

    return {
      attempt_id: trimmedAttemptId,
      lab_run_id: String(attempt.lab_run_id),
      released,
      already_reconciled: alreadyReconciled,
      gpu_uuid: effectiveGpuUuid,
      node_id: effectiveNodeId,
      consecutive_hardware_failures: hwOutcome.consecutive_failures,
      gpu_quarantined: hwOutcome.quarantined,
      newly_quarantined: hwOutcome.newly_quarantined,
      quarantine_record: hwOutcome.quarantine_record,
      run,
    };
  }

  listHeldReconcilingReservations(): HeldReconcilingReservationRow[] {
    const rows = this.db
      .prepare(
        `SELECT
           r.reservation_id,
           r.attempt_id,
           a.lab_run_id,
           r.environment_id,
           r.resource_kind,
           r.node_id,
           a.allocated_node_id,
           COALESCE(r.gpu_uuid, a.allocated_gpu_uuid) AS effective_gpu_uuid,
           COALESCE(r.gpu_model, a.allocated_gpu_model) AS effective_gpu_model,
           r.holder_worker_id,
           a.target_execution_id,
           COALESCE(a.requested_commit_sha, a.target_commit) AS effective_commit_sha
         FROM resource_reservations r
         JOIN run_attempts a ON a.attempt_id = r.attempt_id
         WHERE r.status = 'held_reconciling'
         ORDER BY r.acquired_at ASC, r.reservation_id ASC`,
      )
      .all() as Array<Record<string, unknown>>;

    return rows.map((row) => ({
      reservation_id: String(row.reservation_id),
      attempt_id: String(row.attempt_id),
      lab_run_id: String(row.lab_run_id),
      environment_id: String(row.environment_id),
      resource_kind: String(row.resource_kind) as ResourceReservationRecord["resource_kind"],
      node_id: row.node_id === null || row.node_id === undefined ? null : String(row.node_id),
      allocated_node_id:
        row.allocated_node_id === null || row.allocated_node_id === undefined
          ? null
          : String(row.allocated_node_id),
      gpu_uuid:
        row.effective_gpu_uuid === null || row.effective_gpu_uuid === undefined
          ? null
          : String(row.effective_gpu_uuid),
      gpu_model:
        row.effective_gpu_model === null || row.effective_gpu_model === undefined
          ? null
          : String(row.effective_gpu_model),
      holder_worker_id: String(row.holder_worker_id),
      target_execution_id:
        row.target_execution_id === null || row.target_execution_id === undefined
          ? null
          : String(row.target_execution_id),
      requested_commit_sha:
        row.effective_commit_sha === null || row.effective_commit_sha === undefined
          ? null
          : String(row.effective_commit_sha),
    }));
  }

  hasActiveReconcileProvisionJob(attemptId: string, gpuUuid?: string | null): boolean {
    const trimmedAttemptId = typeof attemptId === "string" ? attemptId.trim() : "";
    if (trimmedAttemptId) {
      const direct = this.db
        .prepare(
          `SELECT 1 FROM provision_jobs
            WHERE lane = 'reconcile'
              AND status IN ('queued', 'claimed')
              AND attempt_id = ?
            LIMIT 1`,
        )
        .get(trimmedAttemptId);
      if (direct) return true;
    }

    const normalizedGpu =
      typeof gpuUuid === "string" && gpuUuid.trim().length > 0 ? gpuUuid.trim().toLowerCase() : null;
    if (!normalizedGpu && !trimmedAttemptId) {
      return false;
    }

    const activeRows = this.db
      .prepare(
        `SELECT attempt_id, payload_json
           FROM provision_jobs
          WHERE lane = 'reconcile'
            AND status IN ('queued', 'claimed')`,
      )
      .all() as Array<{ attempt_id: string | null; payload_json: string }>;

    for (const row of activeRows) {
      const payload = parsePlainJsonObject(row.payload_json);
      if (
        trimmedAttemptId &&
        (row.attempt_id === trimmedAttemptId || payload.attempt_id === trimmedAttemptId)
      ) {
        return true;
      }
      if (
        normalizedGpu &&
        typeof payload.gpu_uuid === "string" &&
        payload.gpu_uuid.trim().toLowerCase() === normalizedGpu
      ) {
        return true;
      }
    }
    return false;
  }

  listRecentMasterRunOutcomes(limit = 5): Array<{
    readonly lab_run_id: string;
    readonly scenario_id: string;
    readonly status: string;
    readonly verdict: Verdict | null;
    readonly updated_at: string;
  }> {
    const safeLimit = Math.max(1, Math.min(50, Math.trunc(limit)));
    const rows = this.db
      .prepare(
        `SELECT lab_run_id, scenario_id, status, verdict, updated_at
           FROM lab_runs
          WHERE status IN ('completed', 'reconciling')
            AND verdict IS NOT NULL
            AND (
              target_checkout = 'master'
              OR requested_ref IN ('master', 'refs/heads/master', 'origin/master')
              OR requested_target_kind = 'latest_remote_master'
            )
          ORDER BY created_at DESC, rowid DESC
          LIMIT ?`,
      )
      .all(safeLimit) as Array<Record<string, unknown>>;

    return rows.map((row) => ({
      lab_run_id: String(row.lab_run_id),
      scenario_id: String(row.scenario_id),
      status: String(row.status),
      verdict: row.verdict === null || row.verdict === undefined ? null : (String(row.verdict) as Verdict),
      updated_at: String(row.updated_at),
    }));
  }

  listRecentGpuHardwareFaultAttempts(limit = 20): Array<{
    readonly attempt_id: string;
    readonly gpu_uuid: string;
    readonly node_id: string | null;
    readonly hardware_error: string;
  }> {
    const safeLimit = Math.max(1, Math.min(100, Math.trunc(limit)));
    const rows = this.db
      .prepare(
        `SELECT rowid AS attempt_rowid, attempt_id, allocated_gpu_uuid, allocated_node_id, updated_at
           FROM run_attempts
          WHERE allocated_gpu_uuid IS NOT NULL
            AND status IN ('reconciling', 'failed')
            AND verdict IN ('infra_error', 'timed_out', 'failed', 'incomplete')
          ORDER BY updated_at DESC, rowid DESC
          LIMIT ?`,
      )
      .all(safeLimit) as Array<{
      attempt_rowid: number;
      attempt_id: string;
      allocated_gpu_uuid: string;
      allocated_node_id: string | null;
      updated_at: string;
    }>;

    const out: Array<{
      readonly attempt_id: string;
      readonly gpu_uuid: string;
      readonly node_id: string | null;
      readonly hardware_error: string;
    }> = [];
    for (const row of rows) {
      const gpuKey = row.allocated_gpu_uuid.trim().toLowerCase();
      if (this.evaluatedGpuHardwareFaultAttempts.has(`${gpuKey}::${row.attempt_id}`)) {
        continue;
      }
      const resetRowId = this.gpuStreakResetRowIdByKey.get(gpuKey);
      if (resetRowId !== undefined && Number(row.attempt_rowid) <= resetRowId) {
        continue;
      }
      const resetAt = this.gpuStreakResetAtByKey.get(gpuKey);
      if (resetRowId === undefined && resetAt !== undefined && row.updated_at < resetAt) {
        continue;
      }
      const fault = this.detectAttemptHardwareFaultInternal(row.attempt_id);
      if (fault) {
        out.push({
          attempt_id: row.attempt_id,
          gpu_uuid: row.allocated_gpu_uuid,
          node_id: row.allocated_node_id,
          hardware_error: fault,
        });
      }
    }
    return out.reverse();
  }

  // ── FullMagValid v4: Mode A / Mode B Interactive UI Stage Recorder Sessions & Reservations ──

  private recorderSessionDraftDir(recorderSessionId: string): string {
    const safeId = recorderSessionId.replace(/[^A-Za-z0-9_-]/g, "_");
    return path.join(this.artifactsDir, "recorder-sessions", safeId);
  }

  private writeRecorderSessionDraftFixtures(
    recorderSessionId: string,
    fixtures: Readonly<Record<string, string>>,
  ): void {
    const root = path.resolve(this.recorderSessionDraftDir(recorderSessionId));
    mkdirSync(root, { recursive: true });
    for (const [relPath, content] of Object.entries(fixtures)) {
      if (!isSafeRelativePath(relPath)) {
        throw new ValidationError(`Nieprawidłowa ścieżka pliku roboczego rejestratora: '${relPath}'.`);
      }
      const safeRel = sanitizeRelativePath(relPath, "draft_fixture");
      const target = path.resolve(root, safeRel);
      if (!target.startsWith(`${root}${path.sep}`)) {
        throw new ValidationError(`Ścieżka pliku roboczego '${relPath}' wychodzi poza katalog sesji.`);
      }
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, content, "utf8");
    }
  }

  readRecorderSessionDraftFixtures(recorderSessionId: string): Record<string, string> {
    const root = path.resolve(this.recorderSessionDraftDir(recorderSessionId));
    if (!existsSync(root)) return {};
    const relPaths = this.walkFilesRelative(root);
    const out: Record<string, string> = {};
    for (const rel of relPaths) {
      if (!isSafeRelativePath(rel)) continue;
      const full = path.resolve(root, rel);
      if (!full.startsWith(`${root}${path.sep}`)) continue;
      try {
        out[rel] = readFileSync(full, "utf8");
      } catch {
        // Ignore unreadable draft files
      }
    }
    return out;
  }

  private getLatestRecorderBuildUpProvisionJob(recorderSessionId: string): ProvisionJobRecord | null {
    const trimmed = recorderSessionId.trim();
    if (!trimmed) return null;
    const row = this.db
      .prepare(
        `SELECT *
           FROM provision_jobs
          WHERE lane = 'build_up'
            AND json_extract(payload_json, '$.recorder_session_id') = ?
          ORDER BY rowid DESC
          LIMIT 1`,
      )
      .get(trimmed) as Record<string, unknown> | undefined;
    return row ? mapProvisionJobRow(row) : null;
  }

  private enqueueRecorderSessionCleanupIfNeeded(
    recorderSessionId: string,
    fallbackNodeId: string,
    fallbackSlotId: string | null,
  ): void {
    const existingCleanup = this.db
      .prepare(
        `SELECT job_id
           FROM provision_jobs
          WHERE lane = 'cleanup'
            AND json_extract(payload_json, '$.recorder_session_id') = ?
          LIMIT 1`,
      )
      .get(recorderSessionId) as { job_id: string } | undefined;
    if (existingCleanup) {
      return;
    }

    const buildUpJob = this.getLatestRecorderBuildUpProvisionJob(recorderSessionId);
    if (buildUpJob) {
      if (buildUpJob.status === "queued") {
        this.cancelProvisionJob(
          buildUpJob.job_id,
          "RECORDER_SESSION_CLOSED",
          "Sesja rejestratora została zamknięta przed rozpoczęciem provisioningu.",
        );
        return;
      }
      if (buildUpJob.status === "claimed") {
        // Defer cleanup until completeProvisionJob finishes the in-flight build_up
        // and supplies the leased slot_id / attached_network.
        return;
      }
      if (buildUpJob.status !== "completed") {
        return;
      }
      const resObj = buildUpJob.result ?? {};
      const resolvedSlotId =
        (typeof resObj.slot_id === "string" && resObj.slot_id.trim()) ||
        buildUpJob.slot_id ||
        fallbackSlotId ||
        null;
      const attachedNetwork =
        typeof resObj.attached_network === "string" && resObj.attached_network.trim()
          ? resObj.attached_network.trim()
          : null;
      const attachedContainer =
        typeof resObj.attached_container === "string" && resObj.attached_container.trim()
          ? resObj.attached_container.trim()
          : null;
      const backendContainer =
        typeof resObj.backend_container === "string" && resObj.backend_container.trim()
          ? resObj.backend_container.trim()
          : null;
      const ephemeralDir =
        typeof resObj.ephemeral_dir === "string" && resObj.ephemeral_dir.trim()
          ? resObj.ephemeral_dir.trim()
          : null;

      if (!resolvedSlotId && !attachedNetwork && !ephemeralDir) {
        return;
      }

      this.enqueueProvisionJob({
        node_id: buildUpJob.node_id || fallbackNodeId,
        lane: "cleanup",
        slot_id: resolvedSlotId,
        payload: {
          kind: "ui_recorder_session",
          mode: "cleanup",
          recorder_session_id: recorderSessionId,
          slot_id: resolvedSlotId,
          ...(attachedNetwork ? { attached_network: attachedNetwork } : {}),
          ...(attachedContainer ? { attached_container: attachedContainer } : {}),
          ...(backendContainer ? { backend_container: backendContainer } : {}),
          ...(ephemeralDir ? { ephemeral_dir: ephemeralDir } : {}),
        },
      });
      return;
    }

    if (fallbackSlotId && fallbackNodeId) {
      const nodeExists = this.db
        .prepare("SELECT node_id FROM runner_nodes WHERE node_id = ?")
        .get(fallbackNodeId) as { node_id: string } | undefined;
      if (nodeExists) {
        this.enqueueProvisionJob({
          node_id: fallbackNodeId,
          lane: "cleanup",
          slot_id: fallbackSlotId,
          payload: {
            kind: "ui_recorder_session",
            mode: "cleanup",
            recorder_session_id: recorderSessionId,
            slot_id: fallbackSlotId,
          },
        });
      }
    }
  }

  private expireIdleUiRecorderSessionsInternal(now: string): number {
    const expired = this.db
      .prepare(
        `SELECT recorder_session_id, node_id, slot_id
           FROM ui_recorder_sessions
          WHERE status IN ('provisioning', 'dirty_prep', 'recording')
            AND lease_expires_at <= ?`,
      )
      .all(now) as Array<{
      recorder_session_id: string;
      node_id: string;
      slot_id: string | null;
    }>;
    for (const row of expired) {
      this.db
        .prepare(
          `UPDATE ui_recorder_sessions
              SET status = 'closed', updated_at = ?
            WHERE recorder_session_id = ?`,
        )
        .run(now, row.recorder_session_id);
      this.db
        .prepare(
          `UPDATE resource_reservations
              SET status = 'released', released_at = ?
            WHERE recorder_session_id = ? AND status IN ('active', 'held_reconciling')`,
        )
        .run(now, row.recorder_session_id);
      this.enqueueRecorderSessionCleanupIfNeeded(
        row.recorder_session_id,
        row.node_id,
        row.slot_id,
      );
    }
    return expired.length;
  }

  expireIdleUiRecorderSessions(referenceNowIso?: string): number {
    const now = referenceNowIso ?? nowIso();
    return this.runInTransaction(() => this.expireIdleUiRecorderSessionsInternal(now));
  }

  private mapUiRecorderSessionRow(row: Record<string, unknown>): UiRecorderSessionRecord {
    const recId = String(row.recorder_session_id);
    const activeReservations = this.db
      .prepare(
        `SELECT environment_id, resource_kind, gpu_uuid
           FROM resource_reservations
          WHERE recorder_session_id = ?
          ORDER BY acquired_at ASC`,
      )
      .all(recId) as Array<{
      environment_id: string;
      resource_kind: string;
      gpu_uuid: string | null;
    }>;
    const browserRes = activeReservations.find((r) => r.resource_kind === "browser_session");
    const gpuRes = activeReservations.find((r) => r.gpu_uuid !== null);
    const draftDir = path.resolve(this.recorderSessionDraftDir(recId));
    const draftFixturePaths = existsSync(draftDir) ? this.walkFilesRelative(draftDir) : [];
    const buildUpJob = this.getLatestRecorderBuildUpProvisionJob(recId);
    const buildUpResult =
      buildUpJob?.status === "completed" && buildUpJob.result ? buildUpJob.result : null;
    const provisionedSlotId =
      typeof buildUpResult?.slot_id === "string" && buildUpResult.slot_id.trim().length > 0
        ? buildUpResult.slot_id.trim()
        : null;
    const provisionedTargetUrl =
      typeof buildUpResult?.target_url === "string" && buildUpResult.target_url.trim().length > 0
        ? buildUpResult.target_url.trim()
        : null;
    const provisionedBackendApiUrl =
      typeof buildUpResult?.backend_api_url === "string" &&
      buildUpResult.backend_api_url.trim().length > 0
        ? buildUpResult.backend_api_url.trim()
        : null;
    const rowSlotId =
      row.slot_id === null || row.slot_id === undefined || String(row.slot_id).trim() === ""
        ? null
        : String(row.slot_id);

    return {
      recorder_session_id: recId,
      scenario_id: String(row.scenario_id),
      base_version_id:
        row.base_version_id === null || row.base_version_id === undefined
          ? null
          : String(row.base_version_id),
      mode: String(row.mode) as UiRecorderSessionMode,
      node_id: String(row.node_id),
      slot_id: rowSlotId ?? provisionedSlotId,
      environment_id: browserRes?.environment_id ?? null,
      allocated_gpu_uuid: gpuRes?.gpu_uuid ?? null,
      target_commit_sha: String(row.target_commit_sha),
      ...(provisionedTargetUrl ? { target_url: provisionedTargetUrl } : {}),
      ...(provisionedBackendApiUrl ? { backend_api_url: provisionedBackendApiUrl } : {}),
      webgl_profile: (row.webgl_profile === "nvidia_egl" ? "nvidia_egl" : "swiftshader") as WebGlProfile,
      viewport_spec: String(row.viewport_spec),
      seal_modifier: (row.seal_modifier === "alt" ? "alt" : "ctrl") as UiRecorderSealModifier,
      background_tracking: (
        row.background_tracking === "ignore_explore" ? "ignore_explore" : "track"
      ) as UiRecorderBackgroundTracking,
      status: String(row.status) as UiRecorderSessionStatus,
      auto_seed_captured: Boolean(Number(row.auto_seed_captured ?? 0)),
      draft_ui_seed:
        typeof row.draft_ui_seed_json === "string" && row.draft_ui_seed_json.trim()
          ? (JSON.parse(row.draft_ui_seed_json) as UiSeedSpec)
          : null,
      draft_ui_stages:
        typeof row.draft_ui_stages_json === "string" && row.draft_ui_stages_json.trim()
          ? (JSON.parse(row.draft_ui_stages_json) as UiStageSpec[])
          : [],
      custom_blocks:
        typeof row.custom_blocks_json === "string" && row.custom_blocks_json.trim()
          ? (JSON.parse(row.custom_blocks_json) as Record<string, string>)
          : {},
      draft_fixture_paths: draftFixturePaths,
      owner_user_id: String(row.owner_user_id),
      lease_expires_at: String(row.lease_expires_at),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  getUiRecorderSession(recorderSessionId: string): UiRecorderSessionRecord | null {
    const trimmed = typeof recorderSessionId === "string" ? recorderSessionId.trim() : "";
    if (!trimmed) return null;
    const row = this.db
      .prepare("SELECT * FROM ui_recorder_sessions WHERE recorder_session_id = ?")
      .get(trimmed) as Record<string, unknown> | undefined;
    return row ? this.mapUiRecorderSessionRow(row) : null;
  }

  createUiRecorderSession(
    input: CreateUiRecorderSessionInput,
    audit?: SecurityAuditContext,
  ): UiRecorderSessionRecord {
    const scenarioId = typeof input.scenario_id === "string" ? input.scenario_id.trim() : "";
    const scenario = this.getScenario(scenarioId);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }
    if (scenario.mode !== "ui") {
      throw new ValidationError(
        `Sesje rejestratora etapów UI są dostępne wyłącznie dla scenariuszy w trybie 'ui' (bieżący tryb: '${scenario.mode}').`,
      );
    }

    const ownerUserId =
      typeof input.owner_user_id === "string" && input.owner_user_id.trim().length > 0
        ? input.owner_user_id.trim()
        : "";
    if (!ownerUserId) {
      throw new ValidationError("Pole owner_user_id jest wymagane przy uruchamianiu sesji rejestratora.");
    }

    const rawTargetCommit =
      typeof input.target_commit_sha === "string" ? input.target_commit_sha.trim() : "";
    const mode: UiRecorderSessionMode =
      input.mode === "local_headed" ? "local_headed" : "remote_stream";
    const baseVersion = input.base_version_id
      ? (scenario.versions.find((v) => v.version_id === input.base_version_id) ?? null)
      : scenario.latest_version;
    if (input.base_version_id && !baseVersion) {
      throw new ValidationError(
        `Nie znaleziono wersji bazowej '${input.base_version_id}' w scenariuszu '${scenarioId}'.`,
      );
    }

    const webglProfile: WebGlProfile =
      input.webgl_profile === "nvidia_egl" || input.webgl_profile === "swiftshader"
        ? input.webgl_profile
        : (baseVersion?.webgl_profile ?? "swiftshader");
    const viewportSpec =
      typeof input.viewport_spec === "string" && /^\d{3,5}x\d{3,5}$/.test(input.viewport_spec.trim())
        ? input.viewport_spec.trim()
        : "1440x900";
    const sealModifier: UiRecorderSealModifier = input.seal_modifier === "alt" ? "alt" : "ctrl";
    const backgroundTracking: UiRecorderBackgroundTracking =
      input.background_tracking === "ignore_explore" ? "ignore_explore" : "track";
    const requestedNodeId =
      typeof input.node_id === "string" && input.node_id.trim().length > 0
        ? input.node_id.trim()
        : null;
    const slotId =
      typeof input.slot_id === "string" && input.slot_id.trim().length > 0
        ? input.slot_id.trim()
        : null;
    const idleTimeoutS =
      typeof input.idle_timeout_s === "number" &&
      Number.isFinite(input.idle_timeout_s) &&
      input.idle_timeout_s >= 10
        ? Math.min(3600, Math.trunc(input.idle_timeout_s))
        : 900; // 15 minutes default per Spec §3.1

    const envs = this.listEnvironments();
    const resolvedEnv = input.environment_id
      ? envs.find((e) => e.environment_id === input.environment_id)
      : (envs.find((e) => e.environment_id === "env-fullmag-ui") ??
          envs.find((e) => e.supported_modes.includes("ui")));
    if (mode === "remote_stream" && (!resolvedEnv || !resolvedEnv.supported_modes.includes("ui"))) {
      throw new ValidationError("Wybrane środowisko nie obsługuje sesji UI Mode B.");
    }

    let matchedProvisionerNode:
      | { readonly node_id: string; readonly checkouts_json: string | null }
      | undefined;
    if (
      mode === "remote_stream" &&
      resolvedEnv &&
      resolvedEnv.capabilities.includes("fullmag-checkout-provision")
    ) {
      if (requestedNodeId && requestedNodeId !== "default") {
        matchedProvisionerNode = this.db
          .prepare("SELECT node_id, checkouts_json FROM runner_nodes WHERE node_id = ?")
          .get(requestedNodeId) as
          | { readonly node_id: string; readonly checkouts_json: string | null }
          | undefined;
      } else {
        matchedProvisionerNode = this.db
          .prepare(
            "SELECT node_id, checkouts_json FROM runner_nodes ORDER BY last_heartbeat_at DESC, created_at DESC LIMIT 1",
          )
          .get() as
          | { readonly node_id: string; readonly checkouts_json: string | null }
          | undefined;
      }
    }

    const nodeId =
      matchedProvisionerNode?.node_id ??
      requestedNodeId ??
      (mode === "local_headed" ? "local_workstation" : "default");

    const commitSha40Re = /^[0-9a-f]{40}$/i;
    let resolvedCommitSha: string | null = null;
    if (commitSha40Re.test(rawTargetCommit)) {
      resolvedCommitSha = rawTargetCommit.toLowerCase();
    } else {
      const refCandidates: string[] = [];
      if (
        rawTargetCommit &&
        rawTargetCommit.toUpperCase() !== "HEAD" &&
        rawTargetCommit !== "master" &&
        rawTargetCommit !== "origin/master"
      ) {
        refCandidates.push(rawTargetCommit);
        if (!rawTargetCommit.startsWith("origin/")) {
          refCandidates.push(`origin/${rawTargetCommit}`);
        }
      }
      refCandidates.push("master", "origin/master");

      for (const refName of refCandidates) {
        const refRow = this.db
          .prepare("SELECT commit_sha FROM remote_refs WHERE ref_name = ? LIMIT 1")
          .get(refName) as { commit_sha?: string | null } | undefined;
        if (refRow?.commit_sha && commitSha40Re.test(refRow.commit_sha.trim())) {
          resolvedCommitSha = refRow.commit_sha.trim().toLowerCase();
          break;
        }
      }

      if (!resolvedCommitSha && matchedProvisionerNode?.checkouts_json) {
        try {
          const parsedCheckouts = JSON.parse(matchedProvisionerNode.checkouts_json) as Array<{
            checkout_id?: unknown;
            commit_sha?: unknown;
            dirty?: unknown;
          }>;
          if (Array.isArray(parsedCheckouts)) {
            const masterCheckout = parsedCheckouts.find(
              (c) =>
                c?.checkout_id === "master" &&
                typeof c.commit_sha === "string" &&
                commitSha40Re.test(c.commit_sha.trim()) &&
                !c.dirty,
            );
            const fallbackCleanCheckout = parsedCheckouts.find(
              (c) =>
                typeof c?.commit_sha === "string" &&
                commitSha40Re.test(c.commit_sha.trim()) &&
                !c.dirty,
            );
            const chosen = masterCheckout ?? fallbackCleanCheckout;
            if (chosen && typeof chosen.commit_sha === "string") {
              resolvedCommitSha = chosen.commit_sha.trim().toLowerCase();
            }
          }
        } catch {
          // Ignore malformed checkouts_json snapshot
        }
      }

      if (
        !resolvedCommitSha &&
        baseVersion?.source_commit &&
        commitSha40Re.test(baseVersion.source_commit.trim())
      ) {
        resolvedCommitSha = baseVersion.source_commit.trim().toLowerCase();
      }
    }

    const storedTargetCommitSha = resolvedCommitSha ?? "";
    const shouldEnqueueProvisionBuildUp = Boolean(
      mode === "remote_stream" && resolvedEnv && matchedProvisionerNode,
    );

    const recId = `uirec_${Date.now().toString(36)}_${randomBytes(6).toString("hex")}`;
    const initialStatus: UiRecorderSessionStatus =
      mode === "local_headed" ? "dirty_prep" : "provisioning";
    const initialSeed = baseVersion?.ui_seed ?? null;
    const initialStages = baseVersion?.ui_stages ?? [];
    const customBlocks = input.custom_blocks ?? {};

    return this.runInTransaction(() => {
      const now = nowIso();
      const leaseExpiresAt = new Date(Date.parse(now) + idleTimeoutS * 1000).toISOString();
      this.transitionExpiredLeasesToReconciling(now);
      this.expireAuthoringSessionsInternal(now);
      this.expireIdleUiRecorderSessionsInternal(now);

      let allocatedGpu: { readonly uuid: string; readonly model: string | null } | null = null;
      if (mode === "remote_stream" && resolvedEnv) {
        const busyBrowser = this.db
          .prepare(
            `SELECT COALESCE(attempt_id, recorder_session_id, reservation_id) AS holder_id
               FROM resource_reservations
              WHERE environment_id = ?
                AND resource_kind = 'browser_session'
                AND gpu_uuid IS NULL
                AND status IN ('active', 'held_reconciling')
              LIMIT 1`,
          )
          .get(resolvedEnv.environment_id) as { holder_id: string } | undefined;
        if (busyBrowser) {
          throw new ConflictError(
            `Zasób browser_session w środowisku '${resolvedEnv.environment_id}' jest już zajęty przez '${busyBrowser.holder_id}'.`,
            "RESOURCE_BUSY",
          );
        }

        if (webglProfile === "nvidia_egl") {
          const busyGpuRows = this.db
            .prepare(
              `SELECT gpu_uuid, COALESCE(attempt_id, recorder_session_id, reservation_id) AS holder_id
                 FROM resource_reservations
                WHERE gpu_uuid IS NOT NULL
                  AND status IN ('active', 'held_reconciling')`,
            )
            .all() as Array<{ gpu_uuid: string; holder_id: string }>;
          const busyByUuid = new Map(busyGpuRows.map((r) => [r.gpu_uuid.toLowerCase(), r.holder_id]));

          // Collect candidate GPUs from explicit input, runner_nodes, or workers on this node
          const candidateGpus: Array<{ uuid: string; model: string | null }> = [];
          if (typeof input.gpu_uuid === "string" && input.gpu_uuid.trim().length > 0) {
            candidateGpus.push({ uuid: input.gpu_uuid.trim(), model: null });
          } else {
            const nodeRow = this.db
              .prepare("SELECT gpu_devices_json FROM runner_nodes WHERE node_id = ?")
              .get(nodeId) as { gpu_devices_json?: string | null } | undefined;
            for (const g of parseGpuDevicesJson(nodeRow?.gpu_devices_json) ?? []) {
              candidateGpus.push({ uuid: g.uuid, model: g.model });
            }
            const workerRows = this.db
              .prepare(
                "SELECT gpu_devices_json FROM workers WHERE (node_id = ? OR ? = 'default') AND gpu_devices_json IS NOT NULL",
              )
              .all(nodeId, nodeId) as Array<{ gpu_devices_json: string | null }>;
            for (const wr of workerRows) {
              for (const g of parseGpuDevicesJson(wr.gpu_devices_json) ?? []) {
                if (!candidateGpus.some((c) => c.uuid.toLowerCase() === g.uuid.toLowerCase())) {
                  candidateGpus.push({ uuid: g.uuid, model: g.model });
                }
              }
            }
          }

          if (candidateGpus.length > 0) {
            const eligible = candidateGpus.filter(
              (g) => !this.quarantinedGpus.has(g.uuid.toLowerCase()),
            );
            if (eligible.length === 0) {
              throw new ConflictError(
                `Wszystkie karty GPU na węźle '${nodeId}' znajdują się w kwarantannie sprzętowej.`,
                "GPU_QUARANTINED",
              );
            }
            const free = eligible.find((g) => !busyByUuid.has(g.uuid.toLowerCase()));
            if (!free) {
              throw new ConflictError(
                `Wszystkie karty GPU na węźle '${nodeId}' są aktualnie zajęte (profil webgl_profile='nvidia_egl').`,
                "RESOURCE_BUSY",
              );
            }
            allocatedGpu = free;
          } else {
            const syntheticUuid = `gpu-egl-${nodeId}`;
            if (busyByUuid.has(syntheticUuid.toLowerCase())) {
              throw new ConflictError(
                `Zasób GPU EGL na węźle '${nodeId}' jest już zajęty przez '${busyByUuid.get(syntheticUuid.toLowerCase())}'.`,
                "RESOURCE_BUSY",
              );
            }
            allocatedGpu = { uuid: syntheticUuid, model: "NVIDIA EGL Exclusive Slot" };
          }
        }
      }

      this.db
        .prepare(
          `INSERT INTO ui_recorder_sessions (
            recorder_session_id, scenario_id, base_version_id, mode, node_id, slot_id,
            target_commit_sha, webgl_profile, viewport_spec, seal_modifier, background_tracking,
            status, auto_seed_captured, draft_ui_seed_json, draft_ui_stages_json,
            custom_blocks_json, owner_user_id, lease_expires_at, created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          recId,
          scenarioId,
          baseVersion?.version_id ?? null,
          mode,
          nodeId,
          slotId,
          storedTargetCommitSha,
          webglProfile,
          viewportSpec,
          sealModifier,
          backgroundTracking,
          initialStatus,
          initialSeed ? 1 : 0,
          initialSeed ? JSON.stringify(initialSeed) : null,
          JSON.stringify(initialStages),
          JSON.stringify(customBlocks),
          ownerUserId,
          leaseExpiresAt,
          now,
          now,
        );

      if (mode === "remote_stream" && resolvedEnv) {
        this.db
          .prepare(
            `INSERT INTO resource_reservations (
              reservation_id, attempt_id, recorder_session_id, environment_id, resource_kind,
              node_id, gpu_uuid, gpu_model, lease_generation, holder_worker_id,
              status, acquired_at, expires_at, released_at
            ) VALUES (?, NULL, ?, ?, 'browser_session', ?, NULL, NULL, 1, ?, 'active', ?, ?, NULL)`,
          )
          .run(
            `res_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
            recId,
            resolvedEnv.environment_id,
            nodeId,
            `recorder:${ownerUserId}`,
            now,
            leaseExpiresAt,
          );

        if (allocatedGpu) {
          this.db
            .prepare(
              `INSERT INTO resource_reservations (
                reservation_id, attempt_id, recorder_session_id, environment_id, resource_kind,
                node_id, gpu_uuid, gpu_model, lease_generation, holder_worker_id,
                status, acquired_at, expires_at, released_at
              ) VALUES (?, NULL, ?, ?, 'solver_compute', ?, ?, ?, 1, ?, 'active', ?, ?, NULL)`,
            )
            .run(
              `res_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
              recId,
              resolvedEnv.environment_id,
              nodeId,
              allocatedGpu.uuid,
              allocatedGpu.model,
              `recorder:${ownerUserId}`,
              now,
              leaseExpiresAt,
            );
        }

        if (shouldEnqueueProvisionBuildUp) {
          this.enqueueProvisionJob({
            node_id: nodeId,
            lane: "build_up",
            slot_id: slotId,
            requested_commit_sha: resolvedCommitSha,
            payload: {
              kind: "ui_recorder_session",
              recorder_session_id: recId,
              scenario_id: scenarioId,
              target_commit: resolvedCommitSha,
              checkout_id: "master",
              needs_frontend: true,
              mode: "reuse_or_build",
              webgl_profile: webglProfile,
              gpu_access: webglProfile === "nvidia_egl" ? "required" : "auto",
            },
          });
        }
      }

      this.appendSecurityAuditLog({
        actor_kind: audit?.actor_kind ?? "user",
        actor_id: audit?.actor_id ?? ownerUserId,
        action: "ui_recorder.session_started",
        target_type: "ui_recorder_session",
        target_id: recId,
        ip_address: audit?.ip_address ?? null,
        metadata: {
          scenario_id: scenarioId,
          mode,
          node_id: nodeId,
          webgl_profile: webglProfile,
          allocated_gpu_uuid: allocatedGpu?.uuid ?? null,
          target_commit_sha: resolvedCommitSha,
        },
      });

      const created = this.getUiRecorderSession(recId);
      if (!created) {
        throw new Error("Failed to read newly created UI recorder session.");
      }
      return created;
    });
  }

  updateUiRecorderSessionDraft(
    recorderSessionId: string,
    patch: UpdateUiRecorderSessionDraftInput,
  ): UiRecorderSessionRecord {
    const existing = this.getUiRecorderSession(recorderSessionId);
    if (!existing) {
      throw new NotFoundError(`Nie znaleziono sesji rejestratora '${recorderSessionId}'.`);
    }

    if (patch.draft_fixtures && Object.keys(patch.draft_fixtures).length > 0) {
      this.writeRecorderSessionDraftFixtures(recorderSessionId, patch.draft_fixtures);
    }

    const idleTimeoutS =
      typeof patch.idle_timeout_s === "number" &&
      Number.isFinite(patch.idle_timeout_s) &&
      patch.idle_timeout_s >= 10
        ? Math.min(3600, Math.trunc(patch.idle_timeout_s))
        : 900;

    return this.runInTransaction(() => {
      const now = nowIso();
      const nextStatus: UiRecorderSessionStatus = patch.status ?? existing.status;
      const nextSlotId = patch.slot_id !== undefined ? patch.slot_id : existing.slot_id;
      const nextSealMod: UiRecorderSealModifier = patch.seal_modifier ?? existing.seal_modifier;
      const nextBg: UiRecorderBackgroundTracking =
        patch.background_tracking ?? existing.background_tracking;
      const nextAutoSeed =
        patch.auto_seed_captured !== undefined
          ? patch.auto_seed_captured
          : patch.draft_ui_seed !== undefined
            ? patch.draft_ui_seed !== null
            : existing.auto_seed_captured;
      const nextSeed =
        patch.draft_ui_seed !== undefined ? patch.draft_ui_seed : existing.draft_ui_seed;
      const nextStages =
        patch.draft_ui_stages !== undefined ? patch.draft_ui_stages : existing.draft_ui_stages;
      const nextCustomBlocks =
        patch.custom_blocks !== undefined ? patch.custom_blocks : existing.custom_blocks;
      const nextLeaseExpiresAt = new Date(Date.parse(now) + idleTimeoutS * 1000).toISOString();

      this.db
        .prepare(
          `UPDATE ui_recorder_sessions
              SET status = ?,
                  slot_id = ?,
                  seal_modifier = ?,
                  background_tracking = ?,
                  auto_seed_captured = ?,
                  draft_ui_seed_json = ?,
                  draft_ui_stages_json = ?,
                  custom_blocks_json = ?,
                  lease_expires_at = ?,
                  updated_at = ?
            WHERE recorder_session_id = ?`,
        )
        .run(
          nextStatus,
          nextSlotId,
          nextSealMod,
          nextBg,
          nextAutoSeed ? 1 : 0,
          nextSeed ? JSON.stringify(nextSeed) : null,
          JSON.stringify(nextStages),
          JSON.stringify(nextCustomBlocks),
          nextLeaseExpiresAt,
          now,
          recorderSessionId,
        );

      if (nextStatus === "closed" || nextStatus === "failed") {
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'released', released_at = ?
              WHERE recorder_session_id = ? AND status IN ('active', 'held_reconciling')`,
          )
          .run(now, recorderSessionId);
        this.enqueueRecorderSessionCleanupIfNeeded(
          recorderSessionId,
          existing.node_id,
          nextSlotId ?? existing.slot_id,
        );
      } else {
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET expires_at = ?
              WHERE recorder_session_id = ? AND status = 'active'`,
          )
          .run(nextLeaseExpiresAt, recorderSessionId);
      }

      const updated = this.getUiRecorderSession(recorderSessionId);
      if (!updated) {
        throw new NotFoundError(`Nie znaleziono sesji rejestratora '${recorderSessionId}'.`);
      }
      return updated;
    });
  }

  touchUiRecorderSessionLease(recorderSessionId: string, idleTimeoutS = 900): boolean {
    const safeTtl =
      typeof idleTimeoutS === "number" && Number.isFinite(idleTimeoutS) && idleTimeoutS >= 10
        ? Math.min(3600, Math.trunc(idleTimeoutS))
        : 900;
    return this.runInTransaction(() => {
      const now = nowIso();
      const nextLeaseExpiresAt = new Date(Date.parse(now) + safeTtl * 1000).toISOString();
      const updated = this.db
        .prepare(
          `UPDATE ui_recorder_sessions
              SET lease_expires_at = ?, updated_at = ?
            WHERE recorder_session_id = ?
              AND status NOT IN ('closed', 'failed')`,
        )
        .run(nextLeaseExpiresAt, now, recorderSessionId);
      if (updated.changes === 0) {
        return false;
      }
      this.db
        .prepare(
          `UPDATE resource_reservations
              SET expires_at = ?
            WHERE recorder_session_id = ?
              AND status = 'active'`,
        )
        .run(nextLeaseExpiresAt, recorderSessionId);
      return true;
    });
  }

  claimNextUiRecorderSession(input: {
    readonly worker_id: string;
    readonly node_id?: string | null;
    readonly allowed_environment_ids?: readonly string[];
  }): {
    readonly session: UiRecorderSessionRecord;
    readonly target_url: string | null;
    readonly backend_api_url: string | null;
  } | null {
    const workerId = typeof input.worker_id === "string" ? input.worker_id.trim() : "";
    if (!workerId) {
      throw new ValidationError("Pole worker_id jest wymagane przy pobieraniu sesji rejestratora UI.");
    }
    const requestedNodeId =
      typeof input.node_id === "string" && input.node_id.trim().length > 0
        ? input.node_id.trim()
        : null;

    return this.runInTransaction(() => {
      const now = nowIso();
      this.expireIdleUiRecorderSessionsInternal(now);

      const candidates = this.db
        .prepare(
          `SELECT *
             FROM ui_recorder_sessions
            WHERE mode = 'remote_stream'
              AND status = 'provisioning'
            ORDER BY created_at ASC, rowid ASC`,
        )
        .all() as Array<Record<string, unknown>>;

      for (const candidate of candidates) {
        const sessNodeId = String(candidate.node_id);
        if (
          requestedNodeId &&
          sessNodeId !== "default" &&
          sessNodeId !== requestedNodeId
        ) {
          continue;
        }
        const recId = String(candidate.recorder_session_id);
        const buildUpJob = this.getLatestRecorderBuildUpProvisionJob(recId);
        if (buildUpJob) {
          if (buildUpJob.status === "queued" || buildUpJob.status === "claimed") {
            continue;
          }
          if (buildUpJob.status === "failed" || buildUpJob.status === "cancelled") {
            this.db
              .prepare(
                `UPDATE ui_recorder_sessions
                    SET status = 'failed', updated_at = ?
                  WHERE recorder_session_id = ? AND status = 'provisioning'`,
              )
              .run(now, recId);
            this.db
              .prepare(
                `UPDATE resource_reservations
                    SET status = 'released', released_at = ?
                  WHERE recorder_session_id = ? AND status IN ('active', 'held_reconciling')`,
              )
              .run(now, recId);
            continue;
          }
        }

        const browserRes = this.db
          .prepare(
            `SELECT environment_id FROM resource_reservations
              WHERE recorder_session_id = ? AND resource_kind = 'browser_session'
              LIMIT 1`,
          )
          .get(recId) as { environment_id: string } | undefined;

        if (
          browserRes &&
          Array.isArray(input.allowed_environment_ids) &&
          input.allowed_environment_ids.length > 0 &&
          !input.allowed_environment_ids.includes(browserRes.environment_id)
        ) {
          continue;
        }

        const nextLeaseExpiresAt = new Date(Date.parse(now) + 900 * 1000).toISOString();
        this.db
          .prepare(
            `UPDATE ui_recorder_sessions
                SET status = 'dirty_prep',
                    node_id = ?,
                    lease_expires_at = ?,
                    updated_at = ?
              WHERE recorder_session_id = ? AND status = 'provisioning'`,
          )
          .run(requestedNodeId ?? sessNodeId, nextLeaseExpiresAt, now, recId);

        this.db
          .prepare(
            `UPDATE resource_reservations
                SET holder_worker_id = ?,
                    expires_at = ?
              WHERE recorder_session_id = ? AND status = 'active'`,
          )
          .run(workerId, nextLeaseExpiresAt, recId);

        const envRow = browserRes
          ? (this.db
              .prepare("SELECT target_url FROM environments WHERE environment_id = ?")
              .get(browserRes.environment_id) as { target_url: string | null } | undefined)
          : undefined;

        const session = this.getUiRecorderSession(recId);
        if (!session) continue;
        return {
          session,
          target_url: session.target_url ?? envRow?.target_url ?? null,
          backend_api_url: session.backend_api_url ?? null,
        };
      }
      return null;
    });
  }

  closeUiRecorderSession(
    recorderSessionId: string,
    terminalStatus: "closed" | "failed" = "closed",
    audit?: SecurityAuditContext,
  ): UiRecorderSessionRecord {
    const session = this.updateUiRecorderSessionDraft(recorderSessionId, {
      status: terminalStatus,
    });
    if (audit) {
      this.appendSecurityAuditLog({
        actor_kind: audit.actor_kind ?? "user",
        actor_id: audit.actor_id ?? session.owner_user_id,
        action: "ui_recorder.session_closed",
        target_type: "ui_recorder_session",
        target_id: recorderSessionId,
        ip_address: audit.ip_address ?? null,
        metadata: { terminal_status: terminalStatus },
      });
    }
    return session;
  }
}

export { expectedEntrypointForMode };
