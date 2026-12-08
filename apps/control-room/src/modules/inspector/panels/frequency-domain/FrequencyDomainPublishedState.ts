import type { FrequencyDomainJsonArtifactResource } from "@/kernel/api/apiTypes";
import type { ResourceStatus } from "@/kernel/resources/resourceTypes";
import {
  fetchRunScopedEigenSolverDiagnosticsV1,
  fetchRunScopedEigenSpectrumV2,
  type AnalysisRunCatalogItem,
  type TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export type ModalPublicationUiState =
  | "solving"
  | "publication_failed"
  | "recovered"
  | "published_empty"
  | "published";

export interface ModalWindowCompletenessInfo {
  readonly isIncomplete: boolean;
  readonly acceptedModeCount: number | null;
  readonly certifiedModeCount: number | null;
  readonly requestedModeCount: number | null;
  readonly truncatedByRequestedCount: boolean;
  readonly spectrumCompleteness: string | null;
  readonly spectrumSampleCount: number | null;
  readonly incompleteSampleCount?: number | null;
  readonly totalDiagnosticSampleCount?: number | null;
  readonly warningLabel: string | null;
}

export type FrequencyDomainArtifactState =
  | "complete"
  | "partial"
  | "interrupted"
  | "missing"
  | "corrupt"
  | "unknown";

export type FrequencyDomainQualificationState =
  | "qualified"
  | "unqualified"
  | "unknown"
  | "unsupported";

export interface FrequencyDomainPublishedState {
  artifact: FrequencyDomainArtifactState;
  binding: "compatible" | "incompatible" | "unbound";
  fields: "available" | "unavailable" | "unknown";
  qualification: FrequencyDomainQualificationState;
  resource: ResourceStatus;
  retainedLastValid: boolean;
  solve: "succeeded" | "failed" | "unknown";
  spectrum: string;
  "window": "complete" | "incomplete" | "not_applicable" | "unknown";
  source: {
    artifactPath: string | null;
    backend: string | null;
    contentDigest: string | null;
    device: string | null;
    precision: string | null;
    provenance: string | null;
    resourceKey: string | null;
    runId: string | null;
    schemaVersion: string | null;
    stageId: string | null;
    meshGenerationId: string | null;
  };
}

export function frequencyDomainPublishedState({
  data,
  publishedRevision,
  resourceStatus,
  runId,
  selectedResourceKey,
  selectedRevision,
  stageId,
}: {
  data: FrequencyDomainJsonArtifactResource | null;
  publishedRevision: string | number | null;
  resourceStatus: ResourceStatus;
  runId?: string | null;
  selectedResourceKey?: string | null;
  selectedRevision?: string | null;
  stageId?: string | null;
}): FrequencyDomainPublishedState {
  const hasSelection = selectedResourceKey != null || selectedRevision != null;
  const resourceMismatch =
    selectedResourceKey != null &&
    data != null &&
    selectedResourceKey !== data.resource_key;
  const revisionMismatch =
    selectedRevision != null &&
    publishedRevision != null &&
    selectedRevision !== String(publishedRevision);
  const missingSelectedRevision =
    hasSelection && data != null && publishedRevision == null;
  const binding = !hasSelection || data == null
    ? "unbound"
    : resourceMismatch || revisionMismatch || missingSelectedRevision
      ? "incompatible"
      : "compatible";
  const payload = objectRecord(data?.payload);
  const candidateIdentity = objectRecord(payload?.candidate_identity);
  const solveSucceeded = booleanValue(payload?.solve_succeeded);
  const fieldsAvailable = booleanValue(payload?.fields_available);
  const spectrumCompleteness = stringValue(payload?.spectrum_completeness);
  const windowComplete = booleanValue(payload?.window_complete);
  const validationState = normalizedOptionalStatus(payload?.validation_state);
  const artifact = frequencyDomainArtifactState(
    data,
    solveSucceeded,
    spectrumCompleteness,
    windowComplete,
  );

  return {
    artifact,
    binding,
    fields:
      fieldsAvailable == null
        ? "unknown"
        : fieldsAvailable
          ? "available"
          : "unavailable",
    qualification: qualificationState(validationState),
    resource: resourceStatus,
    retainedLastValid:
      isVerifiedReadySnapshot(data, publishedRevision, binding) &&
      (resourceStatus === "stale" || resourceStatus === "error"),
    solve:
      solveSucceeded == null
        ? "unknown"
        : solveSucceeded
          ? "succeeded"
          : "failed",
    spectrum: spectrumCompleteness ?? "unknown",
    window:
      windowComplete == null
        ? spectrumCompleteness === "selected_only"
          ? "not_applicable"
          : "unknown"
        : windowComplete
          ? "complete"
          : "incomplete",
    source: {
      artifactPath: data?.artifact_path ?? null,
      backend:
        stringValue(payload?.engine_id) ??
        stringValue(candidateIdentity?.engine_id),
      contentDigest: data?.content_digest ?? null,
      device: stringValue(candidateIdentity?.device),
      precision: null,
      provenance: stringValue(
        objectRecord(candidateIdentity?.source_identity)?.source_snapshot_sha256,
      ),
      resourceKey: data?.resource_key ?? selectedResourceKey ?? null,
      runId: data?.run_id ?? runId ?? null,
      schemaVersion: data?.schema_version ?? null,
      stageId: data?.stage_id ?? stageId ?? null,
      meshGenerationId:
        data?.mesh_generation_id ??
        stringValue(candidateIdentity?.mesh_generation_id),
    },
  };
}

function isVerifiedReadySnapshot(
  data: FrequencyDomainJsonArtifactResource | null,
  publishedRevision: string | number | null,
  binding: FrequencyDomainPublishedState["binding"],
): boolean {
  return Boolean(
    data &&
    normalizedArtifactStatus(data.status) === "ready" &&
    data.artifact_path.trim() &&
    data.resource_key.trim() &&
    data.schema_version.trim() &&
    publishedRevision != null &&
    binding !== "incompatible",
  );
}

function frequencyDomainArtifactState(
  data: FrequencyDomainJsonArtifactResource | null,
  solveSucceeded: boolean | null,
  spectrumCompleteness: string | null,
  windowComplete: boolean | null,
): FrequencyDomainArtifactState {
  if (!data) return "missing";
  if (solveSucceeded === false) return "corrupt";
  const status = normalizedArtifactStatus(data.status);
  if (["ready", "complete", "completed", "success", "succeeded"].includes(status)) {
    if (
      windowComplete === false ||
      (spectrumCompleteness != null &&
        !["complete", "certified_window"].includes(
          normalizedArtifactStatus(spectrumCompleteness),
        ))
    ) {
      return "partial";
    }
    return "complete";
  }
  if (["corrupt", "error", "failed", "invalid", "malformed"].includes(status)) {
    return "corrupt";
  }
  if (["missing", "absent", "not_found", "unavailable"].includes(status)) {
    return "missing";
  }
  if (["interrupted", "cancelled", "canceled"].includes(status)) {
    return "interrupted";
  }
  if (["partial", "incomplete"].includes(status)) return "partial";
  return "unknown";
}

function qualificationState(
  validationState: string | null,
): FrequencyDomainQualificationState {
  if (validationState == null) return "unknown";
  if (["qualified", "validated", "certified"].includes(validationState)) {
    return "qualified";
  }
  if (["unsupported", "not_supported"].includes(validationState)) {
    return "unsupported";
  }
  return "unqualified";
}

function objectRecord(value: unknown): Record<string, unknown> | null {
  return value != null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function stringValue(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value : null;
}

function booleanValue(value: unknown): boolean | null {
  return typeof value === "boolean" ? value : null;
}

function normalizedOptionalStatus(value: unknown): string | null {
  const text = stringValue(value);
  return text == null ? null : normalizedArtifactStatus(text);
}

function normalizedArtifactStatus(status: string): string {
  return status.trim().toLowerCase().replace(/[-\s]+/g, "_");
}

function finiteNonNegInt(value: unknown): number | null {
  if (typeof value !== "number" || !Number.isFinite(value) || value < 0) {
    return null;
  }
  return Math.trunc(value);
}

const NON_TERMINAL_MODAL_LIFECYCLES = new Set([
  "running",
  "queued",
  "pending",
  "starting",
  "preparing",
  "stopping",
  "cancelling",
]);

const FAILED_MODAL_LIFECYCLES = new Set([
  "failed",
  "cancelled",
  "interrupted",
]);

const SUCCEEDED_MODAL_LIFECYCLES = new Set([
  "succeeded",
  "completed",
  "published",
]);

export interface DeriveModalPublicationUiStateOptions {
  readonly spectrumConfirmed?: boolean;
}

/**
 * Derives the 5-state modal publication honesty badge/banner state from a catalog run and loaded mode count.
 */
export function deriveModalPublicationUiState(
  run: AnalysisRunCatalogItem | null,
  modeCount: number,
  options?: DeriveModalPublicationUiStateOptions,
): ModalPublicationUiState {
  if (run?.recovery_status === "recovered") {
    return "recovered";
  }
  const lifecycle = run?.lifecycle?.trim().toLowerCase() ?? null;
  if (lifecycle !== null && NON_TERMINAL_MODAL_LIFECYCLES.has(lifecycle)) {
    return "solving";
  }
  if (lifecycle !== null && FAILED_MODAL_LIFECYCLES.has(lifecycle)) {
    return "publication_failed";
  }
  if (modeCount > 0) {
    return "published";
  }
  if (run !== null) {
    if (lifecycle === null || !SUCCEEDED_MODAL_LIFECYCLES.has(lifecycle)) {
      return "solving";
    }
    const hasConfirmedPublishedSpectrum =
      options?.spectrumConfirmed === true ||
      (options?.spectrumConfirmed !== false &&
        (run.capabilities.has_eigenmodes ||
          run.capabilities.has_fourier_spectrum ||
          run.mode_count === 0));
    if (!hasConfirmedPublishedSpectrum) {
      return "solving";
    }
  }
  return "published_empty";
}

/**
 * Formats an accessible tooltip explaining how a failed run was recovered with verified modal outputs.
 */
export function formatRecoveredRunTooltip(
  run: Pick<
    AnalysisRunCatalogItem,
    "lifecycle" | "recovery_status" | "recovered_generation_id" | "failure_reason"
  > | null,
): string {
  const originalStatus = run?.lifecycle?.trim() || "failed";
  const genSuffix = run?.recovered_generation_id
    ? ` (generation ${run.recovered_generation_id})`
    : "";
  const reasonSuffix = run?.failure_reason
    ? ` Original failure: ${run.failure_reason}`
    : "";
  return `Original execution status: ${originalStatus}; verified modal outputs recovered${genSuffix}.${reasonSuffix}`;
}

function isDiagnosticRecordIncomplete(record: Record<string, unknown> | null): boolean {
  if (!record) return false;
  return (
    booleanValue(record.window_complete) === false ||
    booleanValue(record.frequency_window_complete) === false ||
    booleanValue(record.truncated_by_requested_count) === true ||
    stringValue(record.spectrum_completeness)?.toLowerCase() === "incomplete_window"
  );
}

/**
 * Extracts completeness/certified-mode counts from `eigen/diagnostics/solver.v1.json` and `eigen/spectrum.v2.json`.
 * Evaluates multi-k `sample_solver_diagnostics[].diagnostics` per sample without conflating
 * per-k counters into a single-window total.
 */
export function deriveModalWindowCompleteness(input: {
  solverDiagnosticsPayload?: Record<string, unknown> | null;
  spectrumPayload?: Record<string, unknown> | null;
  fallbackModeCount?: number | null;
}): ModalWindowCompletenessInfo {
  const solver = objectRecord(input.solverDiagnosticsPayload);
  const spectrum = objectRecord(input.spectrumPayload);

  const sampleDiagnosticsList = Array.isArray(solver?.sample_solver_diagnostics)
    ? solver.sample_solver_diagnostics
        .map((entry) => objectRecord(objectRecord(entry)?.diagnostics))
        .filter((diag): diag is Record<string, unknown> => diag !== null)
    : [];

  const totalDiagnosticSampleCount =
    sampleDiagnosticsList.length > 0 ? sampleDiagnosticsList.length : null;
  const incompleteSampleCount =
    sampleDiagnosticsList.length > 0
      ? sampleDiagnosticsList.filter((diag) => isDiagnosticRecordIncomplete(diag)).length
      : null;
  const anySampleTruncated = sampleDiagnosticsList.some(
    (diag) => booleanValue(diag.truncated_by_requested_count) === true,
  );

  const singleSampleDiag =
    sampleDiagnosticsList.length === 1 ? sampleDiagnosticsList[0]! : null;
  const isMultiSampleDiagnostics = sampleDiagnosticsList.length > 1;

  const solverWindowComplete = booleanValue(solver?.window_complete);
  const spectrumWindowComplete = booleanValue(spectrum?.window_complete);
  const frequencyWindowComplete =
    booleanValue(solver?.frequency_window_complete) ??
    booleanValue(spectrum?.frequency_window_complete);
  const truncatedByRequestedCount =
    booleanValue(solver?.truncated_by_requested_count) === true ||
    booleanValue(spectrum?.truncated_by_requested_count) === true ||
    anySampleTruncated;

  const spectrumCompleteness =
    stringValue(solver?.spectrum_completeness) ??
    stringValue(spectrum?.spectrum_completeness) ??
    stringValue(singleSampleDiag?.spectrum_completeness);
  const spectrumSampleCount = Array.isArray(spectrum?.samples)
    ? spectrum.samples.length
    : totalDiagnosticSampleCount;

  const topLevelIncomplete =
    solverWindowComplete === false ||
    spectrumWindowComplete === false ||
    frequencyWindowComplete === false ||
    truncatedByRequestedCount ||
    spectrumCompleteness?.toLowerCase() === "incomplete_window";
  const isIncomplete =
    topLevelIncomplete || (incompleteSampleCount !== null && incompleteSampleCount > 0);

  const acceptedModeCount = isMultiSampleDiagnostics
    ? null
    : (finiteNonNegInt(solver?.accepted_mode_count) ??
      finiteNonNegInt(singleSampleDiag?.accepted_mode_count) ??
      finiteNonNegInt(solver?.mode_count) ??
      finiteNonNegInt(singleSampleDiag?.mode_count) ??
      finiteNonNegInt(spectrum?.accepted_mode_count) ??
      finiteNonNegInt(spectrum?.mode_count) ??
      finiteNonNegInt(input.fallbackModeCount));

  const certifiedModeCount = isMultiSampleDiagnostics
    ? null
    : (finiteNonNegInt(solver?.certified_mode_count) ??
      finiteNonNegInt(singleSampleDiag?.certified_mode_count) ??
      finiteNonNegInt(spectrum?.certified_mode_count));

  const requestedModeCount = isMultiSampleDiagnostics
    ? null
    : (finiteNonNegInt(solver?.requested_mode_count) ??
      finiteNonNegInt(singleSampleDiag?.requested_mode_count) ??
      finiteNonNegInt(spectrum?.requested_mode_count));

  let warningLabel: string | null = null;
  if (isIncomplete) {
    if (
      isMultiSampleDiagnostics &&
      incompleteSampleCount !== null &&
      totalDiagnosticSampleCount !== null
    ) {
      warningLabel =
        incompleteSampleCount > 0
          ? `Incomplete window: ${incompleteSampleCount} / ${totalDiagnosticSampleCount} k-samples incomplete`
          : "Incomplete window across k-path";
    } else if (acceptedModeCount !== null && certifiedModeCount !== null) {
      warningLabel = `Incomplete window: ${acceptedModeCount} / ${certifiedModeCount} certified modes`;
    } else if (acceptedModeCount !== null) {
      warningLabel = `Incomplete window: ${acceptedModeCount} modes`;
    } else {
      warningLabel = "Incomplete window";
    }
  }

  return {
    isIncomplete,
    acceptedModeCount,
    certifiedModeCount,
    requestedModeCount,
    truncatedByRequestedCount,
    spectrumCompleteness,
    spectrumSampleCount,
    ...(totalDiagnosticSampleCount !== null
      ? {
          incompleteSampleCount,
          totalDiagnosticSampleCount,
        }
      : {}),
    warningLabel,
  };
}

const MODAL_STAGE_KINDS = new Set([
  "eigenmodes",
  "flat_eigenmodes",
  "modal_eigen",
  "eigensolve",
  "dispersion",
]);

/**
 * Returns true when a catalog run carries explicit modal/eigen/fourier evidence
 * (published modal artifacts, modal recovery state, mode counts, or a declared
 * modal stage kind) rather than guessing from the absence of other artifacts.
 */
export function isModalCatalogRun(run: AnalysisRunCatalogItem | null): boolean {
  if (!run) return false;
  if (run.capabilities.has_eigenmodes || run.capabilities.has_fourier_spectrum) {
    return true;
  }
  if (
    run.recovery_status === "recovered" ||
    run.recovery_status === "recoverable" ||
    run.recovery_status === "failed_unrecoverable"
  ) {
    return true;
  }
  if ((run.mode_count ?? 0) > 0 || (run.saved_mode_count ?? 0) > 0) {
    return true;
  }
  if (Array.isArray(run.stage_kinds) && run.stage_kinds.length > 0) {
    return run.stage_kinds.some((kind) =>
      MODAL_STAGE_KINDS.has(kind.trim().toLowerCase()),
    );
  }
  return false;
}

export function extractArtifactJsonRecord(
  resource: unknown,
): Record<string, unknown> | null {
  const root = objectRecord(resource);
  if (!root) return null;
  const status = normalizedOptionalStatus(root.status);
  if (status === "missing" || status === "not_found" || status === "unavailable") {
    return null;
  }
  if ("payload" in root) {
    return objectRecord(root.payload);
  }
  return root;
}

export interface ModalWindowDiagnosticsApiLike {
  getBaseUrl?: () => string;
  getSessionScopeKey?: () => string | null;
  analysis?: {
    eigen?: {
      eigenSpectrumV2?: (options?: {
        sessionScopeKey?: string;
        signal?: AbortSignal;
      }) => Promise<FrequencyDomainJsonArtifactResource>;
      eigenSolverDiagnosticsV1?: (options?: {
        sessionScopeKey?: string;
        signal?: AbortSignal;
      }) => Promise<FrequencyDomainJsonArtifactResource>;
    };
  };
}

/**
 * Fetches `eigen/diagnostics/solver.v1` and `eigen/spectrum.v2` for a run,
 * falling back cleanly to current-session endpoints when appropriate.
 */
export async function fetchModalWindowCompletenessForSource(input: {
  api: ModalWindowDiagnosticsApiLike | null | undefined;
  runId: string | null;
  isActiveSessionStudy: boolean;
  query?: { folder_path?: string; project_id?: string };
  fallbackModeCount?: number | null;
  signal?: AbortSignal;
}): Promise<{
  solverDiagnosticsPayload: Record<string, unknown> | null;
  spectrumPayload: Record<string, unknown> | null;
  completeness: ModalWindowCompletenessInfo | null;
}> {
  const { api, runId, isActiveSessionStudy, query, fallbackModeCount, signal } = input;
  const hasBaseUrlApi = Boolean(api && typeof api.getBaseUrl === "function");
  const sessionScopeKey =
    (typeof api?.getSessionScopeKey === "function" ? api.getSessionScopeKey() : null) ??
    undefined;
  const isSpecificRunId = Boolean(runId && runId !== "current" && runId !== "run:current");

  let solverDiagnosticsPayload: Record<string, unknown> | null = null;
  let spectrumPayload: Record<string, unknown> | null = null;

  if (isSpecificRunId && runId && hasBaseUrlApi) {
    const clientOpts: TrajectoryPostprocessingClientOptions = {
      api: api as TrajectoryPostprocessingClientOptions["api"],
      sessionless: true,
    };
    const [solverRes, spectrumRes] = await Promise.allSettled([
      fetchRunScopedEigenSolverDiagnosticsV1(runId, query, clientOpts, { signal }),
      fetchRunScopedEigenSpectrumV2(runId, query, clientOpts, { signal }),
    ]);
    if (solverRes.status === "fulfilled") {
      solverDiagnosticsPayload = extractArtifactJsonRecord(solverRes.value);
    }
    if (spectrumRes.status === "fulfilled") {
      spectrumPayload = extractArtifactJsonRecord(spectrumRes.value);
    }
  }

  if (isActiveSessionStudy || !isSpecificRunId) {
    const eigenApi = api?.analysis?.eigen;
    const [currentSolverRes, currentSpectrumRes] = await Promise.allSettled([
      !solverDiagnosticsPayload && typeof eigenApi?.eigenSolverDiagnosticsV1 === "function"
        ? eigenApi.eigenSolverDiagnosticsV1({ sessionScopeKey, signal })
        : Promise.resolve(null),
      !spectrumPayload && typeof eigenApi?.eigenSpectrumV2 === "function"
        ? eigenApi.eigenSpectrumV2({ sessionScopeKey, signal })
        : Promise.resolve(null),
    ]);
    if (!solverDiagnosticsPayload && currentSolverRes.status === "fulfilled" && currentSolverRes.value) {
      solverDiagnosticsPayload = extractArtifactJsonRecord(currentSolverRes.value);
    }
    if (!spectrumPayload && currentSpectrumRes.status === "fulfilled" && currentSpectrumRes.value) {
      spectrumPayload = extractArtifactJsonRecord(currentSpectrumRes.value);
    }
  }

  if (!solverDiagnosticsPayload && !spectrumPayload) {
    return {
      solverDiagnosticsPayload: null,
      spectrumPayload: null,
      completeness: null,
    };
  }

  return {
    solverDiagnosticsPayload,
    spectrumPayload,
    completeness: deriveModalWindowCompleteness({
      solverDiagnosticsPayload,
      spectrumPayload,
      fallbackModeCount,
    }),
  };
}
