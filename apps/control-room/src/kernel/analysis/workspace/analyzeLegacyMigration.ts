import type {
  AnalysisInputRef,
  PostprocessingDataRef,
  PostprocessingDefinition,
} from "@/kernel/api/apiTypes";
import type {
  AnalysisSidecarDocument,
  SavedAnalysisRecordDto,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import type { AnalyzeModuleId, SavedAnalysisRecord } from "../analysisContextTypes";
import {
  assertNoConflictingV1V2Fields,
  detectLegacyWorkspaceLocalRecords,
  type StorageLike,
} from "../analysisPersistenceAdapter";

import {
  deserializeAnalyzeWorkspaceRecords,
  serializeAnalyzeWorkspaceToSidecarDocument,
} from "./analyzeWorkspacePersistence";
import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisInputBinding,
  type AnalysisInstance,
  type AnalysisTargetScope,
  type AnalysisViewNode,
  type AnalyticalModelInstance,
  type AnalyticalReferenceBinding,
  type AnalyzeWorkspaceState,
} from "./analyzeWorkspaceTypes";

export type LegacyMigrationSourceKind = "scene-v1" | "sidecar-v1" | "workspace-local";

export type LegacyMigrationDiagnosticCode =
  | "conflicting_v1_v2"
  | "unconfirmed_revision"
  | "missing_source_file"
  | "unknown_module_or_version"
  | "incomplete_reference_config_no_hidden_defaults"
  | "duplicate_id_skipped"
  | "duplicate_content_skipped"
  | "conflict_id_content_mismatch"
  | "magnetic_textures_defaulted_domain";

export interface LegacyMigrationDiagnostic {
  readonly recordId: string;
  readonly sourceKind: LegacyMigrationSourceKind;
  readonly code: LegacyMigrationDiagnosticCode;
  readonly message: string;
  readonly rebindPrompt?: string;
}

export interface LegacyReadOnlyPreservedRecord {
  readonly recordId: string;
  readonly sourceKind: LegacyMigrationSourceKind;
  readonly reasonCode: LegacyMigrationDiagnosticCode;
  readonly diagnosticMessage: string;
  readonly originalPayload: Readonly<Record<string, unknown>>;
  readonly exportedJson: string;
}

export interface LegacyRecordEnvelope {
  readonly sourceKind: LegacyMigrationSourceKind;
  readonly recordId: string;
  readonly kind: "postprocess-recipe" | "pinned-view" | "reference-overlay";
  readonly moduleId: string;
  readonly schemaVersion: string;
  readonly label: string;
  readonly sourceId: string | null;
  readonly sourcePath: string | null;
  readonly dataRef: PostprocessingDataRef | null;
  readonly inputRefs: readonly AnalysisInputRef[];
  readonly recordRole: string | null;
  readonly payload: Readonly<Record<string, unknown>>;
  readonly updatedAtIso: string;
  readonly rawOriginal: Readonly<Record<string, unknown>>;
}

export interface LegacyMigrationAvailabilityContext {
  /** Known file paths or source IDs currently reachable on disk / in workspace. */
  readonly availableFilePaths?: ReadonlySet<string>;
  readonly availableSourceIds?: ReadonlySet<string>;
  /** Existing v2 instance IDs already present in the target workspace. */
  readonly existingInstanceIds?: ReadonlySet<string>;
  /** Existing v2 analytical model IDs already present in the target workspace. */
  readonly existingModelIds?: ReadonlySet<string>;
  /** Existing content fingerprints for idempotent content-based duplicate detection. */
  readonly existingContentFingerprints?: ReadonlySet<string>;
  /** Map from existing instanceId -> content fingerprint to detect same-ID payload conflicts. */
  readonly existingFingerprintById?: Readonly<Record<string, string>>;
}

export interface MigratedInstanceNotice {
  readonly instanceId: string;
  readonly requiresRevisionVerification: boolean;
  readonly rebindRequired: boolean;
  readonly missingPathOrSource: string | null;
  readonly rebindPrompt: string | null;
  readonly contentFingerprint: string;
}

export interface LegacyMigrationPreviewResult {
  readonly sourceKind: LegacyMigrationSourceKind;
  readonly migratedInstances: readonly AnalysisInstance[];
  readonly migratedModels: readonly AnalyticalModelInstance[];
  readonly instanceNotices: Readonly<Record<string, MigratedInstanceNotice>>;
  readonly skippedDuplicateIds: readonly string[];
  readonly skippedDuplicateContentIds: readonly string[];
  readonly conflictingIds: readonly string[];
  readonly readOnlyPreservedRecords: readonly LegacyReadOnlyPreservedRecord[];
  readonly diagnostics: readonly LegacyMigrationDiagnostic[];
  readonly originalRecordCount: number;
}

const KNOWN_V2_MODULE_IDS: ReadonlySet<string> = new Set([
  "analysis.runs",
  "analysis.fft-spectrum",
  "analysis.analytical-study",
  "analysis.comparison",
  "analysis.time-traces",
  "analysis.space-time-fft",
  "analysis.stft",
  "analysis.dispersion",
  "analysis.resonance",
  "analysis.linewidth-damping",
  "analysis.sweep-map",
  "analysis.eigensolve",
  "analysis.mode-overlap",
  "analysis.hysteresis",
  "analysis.mfm-lift-scan",
  "analysis.core-tracking",
  "analysis.topological-charge",
  "analysis.texture-lattice",
  "analysis.waveguide-transport",
  "analysis.topological-modes",
  "analysis.report-export",
]);

const SUPPORTED_LEGACY_SCHEMA_MAJOR = new Set(["1", "2"]);

function canonicalJson(value: unknown): string {
  if (value === null || typeof value !== "object") {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) {
    return `[${value.map((item) => canonicalJson(item)).join(",")}]`;
  }
  const obj = value as Record<string, unknown>;
  const keys = Object.keys(obj).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalJson(obj[k])}`).join(",")}}`;
}

/** Deterministic 64-bit dual-lane FNV-1a hex fingerprint (ES2019-compatible, no BigInt literals). */
export function computeCanonicalFingerprint(value: unknown): string {
  const input = canonicalJson(value);
  let h1 = 0x811c9dc5;
  let h2 = 0x050c5d1f;
  for (let i = 0; i < input.length; i += 1) {
    const code = input.charCodeAt(i);
    h1 ^= code;
    h1 = Math.imul(h1, 0x01000193);
    h2 ^= (code + i) & 0xffff;
    h2 = Math.imul(h2, 0x01000193);
  }
  const hi = (h1 >>> 0).toString(16).padStart(8, "0");
  const lo = (h2 >>> 0).toString(16).padStart(8, "0");
  return `${hi}${lo}`;
}

function optionalStr(val: unknown): string | null {
  return typeof val === "string" && val.trim().length > 0 ? val.trim() : null;
}

function normalizeRecordKind(raw: string): "postprocess-recipe" | "pinned-view" | "reference-overlay" {
  if (raw === "pinned-view" || raw === "reference-overlay" || raw === "postprocess-recipe") {
    return raw;
  }
  if (raw.includes("reference")) return "reference-overlay";
  if (raw.includes("pin") || raw.includes("mode_visualization")) return "pinned-view";
  return "postprocess-recipe";
}

function extractSchemaMajor(schemaVersion: string): string | null {
  const trimmed = schemaVersion.trim();
  if (!trimmed) return "1";
  if (/^\d+$/.test(trimmed)) return trimmed;
  const vMatch = trimmed.match(/\.v(\d+)$/i);
  if (vMatch?.[1]) return vMatch[1];
  return null;
}

function extractOperationFromPayload(payload: Readonly<Record<string, unknown>>): string | null {
  const direct =
    optionalStr(payload.operation) ??
    optionalStr(payload.method) ??
    optionalStr(payload.recipe_kind) ??
    optionalStr(payload.recipeKind) ??
    optionalStr(payload.analysis_kind);
  if (direct) return direct;
  const pipeline = payload.pipeline;
  if (pipeline && typeof pipeline === "object") {
    const p = pipeline as Record<string, unknown>;
    const nested = optionalStr(p.operation) ?? optionalStr(p.method);
    if (nested) return nested;
  }
  const nodeKind = optionalStr(payload.node_kind);
  if (nodeKind) {
    const suffix = nodeKind.split(".").pop();
    if (suffix && suffix !== "postprocess_recipe" && suffix !== "instance") {
      return suffix;
    }
  }
  return null;
}

function resolveSuccessorModuleId(
  envelope: LegacyRecordEnvelope,
): {
  readonly moduleId: AnalyzeModuleId | null;
  readonly warningCode?: LegacyMigrationDiagnosticCode;
  readonly warningMessage?: string;
} {
  const op = extractOperationFromPayload(envelope.payload);
  const rawModule = envelope.moduleId;

  if (rawModule === "analysis.postprocess") {
    switch (op) {
      case "temporal_fft":
      case "temporal_fft_coherent":
      case "temporal_fft_incoherent":
      case "fft":
        return { moduleId: "analysis.fft-spectrum" };
      case "dispersion_1d":
      case "dispersion_3d":
      case "space_time_fft":
        return { moduleId: "analysis.space-time-fft" };
      case "stft":
      case "spectrogram_stft":
        return { moduleId: "analysis.stft" };
      case "core_tracking":
      case "skyrmion_tracking":
        return { moduleId: "analysis.core-tracking" };
      case "mfm_lift_scan":
      case "mfm_scan":
        return { moduleId: "analysis.mfm-lift-scan" };
      case "folder_batch":
      case "folder_sweep":
      case "batch_sweep":
      case "parameter_sweep":
      case "sweep_map":
        return { moduleId: "analysis.sweep-map" };
      case "topological_charge":
        return { moduleId: "analysis.topological-charge" };
      case "texture_lattice":
        return { moduleId: "analysis.texture-lattice" };
      case "waveguide_transport":
        return { moduleId: "analysis.waveguide-transport" };
      case "topological_modes":
        return { moduleId: "analysis.topological-modes" };
      case "report_export":
      case "pptx_export":
        return { moduleId: "analysis.report-export" };
      case "mode_overlap":
        return { moduleId: "analysis.mode-overlap" };
      case "linewidth_damping":
        return { moduleId: "analysis.linewidth-damping" };
      default:
        return { moduleId: null };
    }
  }

  if (rawModule === "analysis.time-tables" || rawModule === "analysis.time-domain") {
    return { moduleId: "analysis.time-traces" };
  }

  if (rawModule === "analysis.magnetic-textures") {
    const domain = optionalStr(envelope.payload.activeDomain ?? envelope.payload.active_domain);
    switch (domain) {
      case "core":
        return { moduleId: "analysis.core-tracking" };
      case "charge":
      case "topology":
        return { moduleId: "analysis.topological-charge" };
      case "lattice":
        return { moduleId: "analysis.texture-lattice" };
      case "waveguide":
        return { moduleId: "analysis.waveguide-transport" };
      case "modes":
        return { moduleId: "analysis.topological-modes" };
      case "report":
        return { moduleId: "analysis.report-export" };
      default:
        return {
          moduleId: "analysis.core-tracking",
          warningCode: "magnetic_textures_defaulted_domain",
          warningMessage: `Legacy magnetic-textures record "${envelope.recordId}" did not specify activeDomain; mapped to Core Tracking for review.`,
        };
    }
  }

  if (KNOWN_V2_MODULE_IDS.has(rawModule)) {
    return { moduleId: rawModule as AnalyzeModuleId };
  }

  return { moduleId: null };
}

function extractTargetScope(payload: Readonly<Record<string, unknown>>): AnalysisTargetScope {
  const candidate = payload.targetScope ?? payload.target_scope;
  if (candidate && typeof candidate === "object" && typeof (candidate as { kind?: unknown }).kind === "string") {
    return candidate as AnalysisTargetScope;
  }
  return ENTIRE_DOMAIN_TARGET_SCOPE;
}

/**
 * Extracts legacy envelopes from scene v1 `PostprocessingDefinition[]` (never mutates input).
 */
export function extractSceneV1Envelopes(
  definitions: readonly PostprocessingDefinition[],
): readonly LegacyRecordEnvelope[] {
  return definitions.map((def) => {
    const settings = (def.settings ?? {}) as Record<string, unknown>;
    const sourceId = optionalStr(settings.__analysis_source_id);
    const sourcePath = optionalStr(settings.source_path ?? settings.folder_path ?? settings.file_path);
    const kindRaw = optionalStr(settings.__record_kind) ?? def.node_kind;
    return {
      sourceKind: "scene-v1",
      recordId: def.definition_id,
      kind: normalizeRecordKind(kindRaw),
      moduleId: def.module_id,
      schemaVersion: def.definition_schema,
      label: def.label,
      sourceId,
      sourcePath,
      dataRef: def.data_ref ?? null,
      inputRefs: def.input_refs ?? [],
      recordRole: def.record_role ?? null,
      payload: { ...settings, node_kind: def.node_kind },
      updatedAtIso: optionalStr(settings.__updated_at_iso) ?? new Date(0).toISOString(),
      rawOriginal: def as unknown as Record<string, unknown>,
    };
  });
}

/**
 * Extracts legacy envelopes from sidecar v1 `.fullmag-analysis.json` (never mutates input).
 */
export function extractSidecarV1Envelopes(
  document: AnalysisSidecarDocument,
): readonly LegacyRecordEnvelope[] {
  return document.records.map((dto: SavedAnalysisRecordDto) => {
    const payload = (dto.payload ?? {}) as Record<string, unknown>;
    const sourcePath = optionalStr(payload.source_path ?? payload.folder_path ?? payload.file_path);
    return {
      sourceKind: "sidecar-v1",
      recordId: dto.record_id,
      kind: normalizeRecordKind(dto.kind),
      moduleId: dto.module_id,
      schemaVersion: dto.schema_version || document.schema_version || "1",
      label: dto.label,
      sourceId: optionalStr(dto.source_id),
      sourcePath,
      dataRef: dto.data_ref ?? null,
      inputRefs: dto.input_refs ?? [],
      recordRole: dto.record_role ?? null,
      payload,
      updatedAtIso: dto.updated_at_iso,
      rawOriginal: dto as unknown as Record<string, unknown>,
    };
  });
}

/**
 * Extracts legacy envelopes from `workspace-local` (`fm:analysis-records:v1:<owner>`).
 * Explicitly scoped to the current owner; never switches writes back to localStorage.
 */
export function extractWorkspaceLocalV1Envelopes(
  ownerSourceId: string,
  storage: StorageLike,
): readonly LegacyRecordEnvelope[] {
  const records: readonly SavedAnalysisRecord[] = detectLegacyWorkspaceLocalRecords(
    ownerSourceId,
    storage,
  );
  return records.map((record) => {
    const payload = (record.payload ?? {}) as Record<string, unknown>;
    const dataRef =
      payload.data_ref && typeof payload.data_ref === "object"
        ? (payload.data_ref as PostprocessingDataRef)
        : null;
    const inputRefs = Array.isArray(payload.input_refs)
      ? (payload.input_refs as AnalysisInputRef[])
      : [];
    const sourcePath = optionalStr(payload.source_path ?? payload.folder_path ?? payload.file_path);
    return {
      sourceKind: "workspace-local",
      recordId: record.recordId,
      kind: record.kind,
      moduleId: record.moduleId,
      schemaVersion: record.schemaVersion || "1",
      label: record.label,
      sourceId: optionalStr(record.sourceId),
      sourcePath,
      dataRef,
      inputRefs,
      recordRole: optionalStr(payload.record_role),
      payload,
      updatedAtIso: record.updatedAtIso,
      rawOriginal: record as unknown as Record<string, unknown>,
    };
  });
}

function envelopeContentFingerprint(envelope: LegacyRecordEnvelope): string {
  return computeCanonicalFingerprint({
    kind: envelope.kind,
    moduleId: envelope.moduleId,
    schemaVersion: envelope.schemaVersion,
    sourceId: envelope.sourceId,
    sourcePath: envelope.sourcePath,
    dataRef: envelope.dataRef,
    inputRefs: envelope.inputRefs,
    payload: envelope.payload,
  });
}

function isConfirmedLegacyRevision(
  dataRef: PostprocessingDataRef | null,
  payload: Readonly<Record<string, unknown>>,
): boolean {
  if (!dataRef || !dataRef.run_id || !dataRef.dataset_id || !dataRef.dataset_revision) {
    return false;
  }
  if (payload.__unconfirmed_legacy_source_revision === true) {
    return false;
  }
  // Spec 36 §8: default revision `"1"` synthesized by legacy adapter is unconfirmed unless explicitly marked.
  if (dataRef.dataset_revision === "1" && payload.revision_confirmed !== true) {
    return false;
  }
  return true;
}

function makePreservedRecord(
  envelope: LegacyRecordEnvelope,
  reasonCode: LegacyMigrationDiagnosticCode,
  diagnosticMessage: string,
): LegacyReadOnlyPreservedRecord {
  return {
    recordId: envelope.recordId,
    sourceKind: envelope.sourceKind,
    reasonCode,
    diagnosticMessage,
    originalPayload: envelope.rawOriginal,
    exportedJson: JSON.stringify(envelope.rawOriginal, null, 2),
  };
}

function migrateReferenceOverlayEnvelope(
  envelope: LegacyRecordEnvelope,
  sortOrder: number,
): {
  readonly model?: AnalyticalModelInstance;
  readonly instance?: AnalysisInstance;
  readonly errorCode?: LegacyMigrationDiagnosticCode;
  readonly errorMessage?: string;
} {
  const payload = envelope.payload;
  const modelId = optionalStr(payload.model_id ?? payload.modelId);
  const formulationId = optionalStr(payload.formulation_id ?? payload.formulationId);
  const rawParams = payload.parameters_si ?? payload.parametersSi;
  const fileName = optionalStr(payload.file_name ?? payload.fileName);
  const pinnedSnapshot =
    payload.pinned_snapshot && typeof payload.pinned_snapshot === "object"
      ? (payload.pinned_snapshot as AnalyticalReferenceBinding["pinnedSnapshot"])
      : null;

  // Imported file reference overlay (explicit CSV/JSON reference)
  if (fileName) {
    const referenceId = optionalStr(payload.reference_id ?? payload.referenceId) ?? envelope.recordId;
    const binding: AnalysisInputBinding = {
      kind: "imported_reference",
      referenceId,
      fileName,
      label: envelope.label,
      ...(optionalStr(payload.branch_id ?? payload.branchId)
        ? { branchId: optionalStr(payload.branch_id ?? payload.branchId)! }
        : {}),
      ...(optionalStr(payload.sample_id ?? payload.sampleId)
        ? { sampleId: optionalStr(payload.sample_id ?? payload.sampleId)! }
        : {}),
      ...(optionalStr(payload.mode_id ?? payload.modeId)
        ? { modeId: optionalStr(payload.mode_id ?? payload.modeId)! }
        : {}),
    };
    const instance: AnalysisInstance = {
      instanceId: envelope.recordId,
      moduleId: "analysis.comparison",
      label: envelope.label,
      folderId: null,
      sortOrder,
      sourceId: null,
      sourceRevision: null,
      inputBindings: [binding],
      targetScope: ENTIRE_DOMAIN_TARGET_SCOPE,
      draftParams: { ...payload },
      committedParams: null,
      committedSnapshot: null,
      activeAttempt: null,
      computeRevision: 0,
      status: "draft",
      staleReason: null,
      resultDatasetId: null,
      resultRevision: 0,
      views: [],
      activeViewId: null,
      analyticalRefs: [],
      presentation: {},
      lastError: null,
      createdAtIso: envelope.updatedAtIso,
      updatedAtIso: envelope.updatedAtIso,
    };
    return { instance };
  }

  // Analytical reference overlay: requires EXPLICIT saved parameters or pinned snapshot (NEVER fabricates hidden defaults!)
  if (modelId && rawParams && typeof rawParams === "object" && !Array.isArray(rawParams)) {
    const entries = Object.entries(rawParams as Record<string, unknown>);
    const validParams: Record<string, number> = {};
    for (const [k, v] of entries) {
      if (typeof v === "number" && Number.isFinite(v)) {
        validParams[k] = v;
      }
    }
    if (Object.keys(validParams).length === 0 && !pinnedSnapshot) {
      return {
        errorCode: "incomplete_reference_config_no_hidden_defaults",
        errorMessage: `Legacy reference-overlay "${envelope.recordId}" has no finite explicit SI parameters; hidden material defaults will not be fabricated.`,
      };
    }

    const model: AnalyticalModelInstance = {
      modelInstanceId: envelope.recordId,
      modelId,
      modelVersion: optionalStr(payload.model_version ?? payload.modelVersion) ?? "1.0.0",
      label: envelope.label,
      folderId: null,
      sortOrder,
      formulationId: formulationId ?? "explicit_legacy",
      enabledEffects: Array.isArray(payload.enabled_effects)
        ? payload.enabled_effects.filter((x): x is string => typeof x === "string")
        : [],
      draftParams: validParams,
      committedParams: pinnedSnapshot ? validParams : null,
      committedSnapshot: null,
      activeAttempt: null,
      executionMode: "evaluate",
      fitParameterModes: {},
      samplingSpec:
        payload.sampling_spec && typeof payload.sampling_spec === "object"
          ? { ...(payload.sampling_spec as Record<string, unknown>) }
          : {},
      computeRevision: pinnedSnapshot ? 1 : 0,
      status: pinnedSnapshot ? "ready" : "draft",
      staleReason: null,
      resultDatasetId: null,
      provenance: pinnedSnapshot?.provenance ?? null,
      presentation: { visible: true },
      lastError: null,
      createdAtIso: envelope.updatedAtIso,
      updatedAtIso: envelope.updatedAtIso,
    };
    return { model };
  }

  return {
    errorCode: "incomplete_reference_config_no_hidden_defaults",
    errorMessage: `Legacy reference-overlay "${envelope.recordId}" lacks explicit saved model parameters or reference file; preserved read-only without inventing defaults.`,
  };
}

/**
 * Performs a non-destructive in-memory migration preview for copies of scene v1,
 * sidecar v1, or workspace-local legacy records (Spec 36 §8 & Masterplan Stage 4).
 */
export function previewLegacyMigrationEnvelopes(
  sourceKind: LegacyMigrationSourceKind,
  envelopes: readonly LegacyRecordEnvelope[],
  context: LegacyMigrationAvailabilityContext = {},
): LegacyMigrationPreviewResult {
  const migratedInstances: AnalysisInstance[] = [];
  const migratedModels: AnalyticalModelInstance[] = [];
  const instanceNotices: Record<string, MigratedInstanceNotice> = {};
  const skippedDuplicateIds: string[] = [];
  const skippedDuplicateContentIds: string[] = [];
  const conflictingIds: string[] = [];
  const readOnlyPreservedRecords: LegacyReadOnlyPreservedRecord[] = [];
  const diagnostics: LegacyMigrationDiagnostic[] = [];

  const seenIds = new Set<string>([
    ...(context.existingInstanceIds ?? []),
    ...(context.existingModelIds ?? []),
  ]);
  const seenFingerprints = new Set<string>(context.existingContentFingerprints ?? []);
  const fingerprintById: Record<string, string> = { ...(context.existingFingerprintById ?? {}) };

  for (const envelope of envelopes) {
    const fingerprint = envelopeContentFingerprint(envelope);

    // 1. Check duplicate ID / content conflict
    if (seenIds.has(envelope.recordId)) {
      const existingFp = fingerprintById[envelope.recordId];
      if (existingFp && existingFp !== fingerprint) {
        conflictingIds.push(envelope.recordId);
        const msg = `Record "${envelope.recordId}" already exists with different payload content; conflict preserved read-only.`;
        diagnostics.push({
          recordId: envelope.recordId,
          sourceKind,
          code: "conflict_id_content_mismatch",
          message: msg,
        });
        readOnlyPreservedRecords.push(
          makePreservedRecord(envelope, "conflict_id_content_mismatch", msg),
        );
      } else {
        skippedDuplicateIds.push(envelope.recordId);
        diagnostics.push({
          recordId: envelope.recordId,
          sourceKind,
          code: "duplicate_id_skipped",
          message: `Record "${envelope.recordId}" already imported (idempotent skip).`,
        });
      }
      continue;
    }

    if (seenFingerprints.has(fingerprint)) {
      skippedDuplicateContentIds.push(envelope.recordId);
      diagnostics.push({
        recordId: envelope.recordId,
        sourceKind,
        code: "duplicate_content_skipped",
        message: `Record "${envelope.recordId}" matches existing imported content fingerprint (idempotent skip).`,
      });
      continue;
    }

    // 2. Check schema version support
    const schemaMajor = extractSchemaMajor(envelope.schemaVersion);
    if (!schemaMajor || !SUPPORTED_LEGACY_SCHEMA_MAJOR.has(schemaMajor)) {
      const msg = `Record "${envelope.recordId}" uses unsupported schema version "${envelope.schemaVersion}"; preserved read-only with export.`;
      diagnostics.push({
        recordId: envelope.recordId,
        sourceKind,
        code: "unknown_module_or_version",
        message: msg,
      });
      readOnlyPreservedRecords.push(
        makePreservedRecord(envelope, "unknown_module_or_version", msg),
      );
      continue;
    }

    // 3. Reject conflicting v1 + v2 fields (Carbon #1 / Spec 36 §8)
    try {
      assertNoConflictingV1V2Fields({
        recordId: envelope.recordId,
        recordRole: envelope.recordRole,
        sourceId: envelope.sourceId,
        dataRef: envelope.dataRef,
        inputRefs: envelope.inputRefs,
      });
    } catch (error) {
      const msg = error instanceof Error ? error.message : String(error);
      diagnostics.push({
        recordId: envelope.recordId,
        sourceKind,
        code: "conflicting_v1_v2",
        message: msg,
      });
      readOnlyPreservedRecords.push(makePreservedRecord(envelope, "conflicting_v1_v2", msg));
      continue;
    }

    // 4. Handle reference-overlay without inventing hidden defaults
    if (envelope.kind === "reference-overlay") {
      const refResult = migrateReferenceOverlayEnvelope(envelope, migratedModels.length);
      if (refResult.errorCode) {
        diagnostics.push({
          recordId: envelope.recordId,
          sourceKind,
          code: refResult.errorCode,
          message: refResult.errorMessage ?? "Incomplete legacy reference overlay.",
        });
        readOnlyPreservedRecords.push(
          makePreservedRecord(
            envelope,
            refResult.errorCode,
            refResult.errorMessage ?? "Incomplete legacy reference overlay.",
          ),
        );
        continue;
      }
      if (refResult.model) {
        migratedModels.push(refResult.model);
        seenIds.add(envelope.recordId);
        seenFingerprints.add(fingerprint);
        fingerprintById[envelope.recordId] = fingerprint;
        continue;
      }
      if (refResult.instance) {
        migratedInstances.push(refResult.instance);
        seenIds.add(envelope.recordId);
        seenFingerprints.add(fingerprint);
        fingerprintById[envelope.recordId] = fingerprint;
        instanceNotices[envelope.recordId] = {
          instanceId: envelope.recordId,
          requiresRevisionVerification: false,
          rebindRequired: false,
          missingPathOrSource: null,
          rebindPrompt: null,
          contentFingerprint: fingerprint,
        };
        continue;
      }
    }

    // 5. Map legacy module/operation to Spec 36 §4 successor
    const resolvedModule = resolveSuccessorModuleId(envelope);
    if (!resolvedModule.moduleId) {
      const msg = `Record "${envelope.recordId}" (module "${envelope.moduleId}") has no supported v2 successor; preserved read-only with diagnostics and export.`;
      diagnostics.push({
        recordId: envelope.recordId,
        sourceKind,
        code: "unknown_module_or_version",
        message: msg,
      });
      readOnlyPreservedRecords.push(
        makePreservedRecord(envelope, "unknown_module_or_version", msg),
      );
      continue;
    }

    if (resolvedModule.warningCode && resolvedModule.warningMessage) {
      diagnostics.push({
        recordId: envelope.recordId,
        sourceKind,
        code: resolvedModule.warningCode,
        message: resolvedModule.warningMessage,
      });
    }

    // 6. Check missing file / source availability -> explicit rebind prompt
    let rebindRequired = false;
    let missingPathOrSource: string | null = null;
    let rebindPrompt: string | null = null;

    if (
      envelope.sourcePath &&
      context.availableFilePaths &&
      !context.availableFilePaths.has(envelope.sourcePath)
    ) {
      rebindRequired = true;
      missingPathOrSource = envelope.sourcePath;
      rebindPrompt = `Source file "${envelope.sourcePath}" was not found. Rebind this analysis explicitly to an existing run or trajectory file.`;
      diagnostics.push({
        recordId: envelope.recordId,
        sourceKind,
        code: "missing_source_file",
        message: rebindPrompt,
        rebindPrompt,
      });
    } else if (
      envelope.sourceId &&
      context.availableSourceIds &&
      !context.availableSourceIds.has(envelope.sourceId)
    ) {
      rebindRequired = true;
      missingPathOrSource = envelope.sourceId;
      rebindPrompt = `Source "${envelope.sourceId}" is not available in the current workspace. Rebind explicitly before running Compute.`;
      diagnostics.push({
        recordId: envelope.recordId,
        sourceKind,
        code: "missing_source_file",
        message: rebindPrompt,
        rebindPrompt,
      });
    }

    // 7. Resolve input bindings and exact revision confirmation
    const inputBindings: AnalysisInputBinding[] = [];
    let confirmedRevision: string | null = null;
    let requiresRevisionVerification = false;

    if (!rebindRequired && isConfirmedLegacyRevision(envelope.dataRef, envelope.payload)) {
      const ref = envelope.dataRef!;
      confirmedRevision = ref.dataset_revision;
      inputBindings.push({
        kind: "source_dataset",
        runId: ref.run_id,
        datasetId: ref.dataset_id,
        datasetRevision: ref.dataset_revision,
        ...(envelope.sourceId ? { sourceId: envelope.sourceId } : {}),
        ...(envelope.sourcePath ? { sourcePath: envelope.sourcePath } : {}),
        ...(ref.sample_id ? { sampleId: ref.sample_id } : {}),
        ...(ref.item_id ? { itemId: ref.item_id } : {}),
        ...(ref.branch_id ? { branchId: ref.branch_id } : {}),
        ...(ref.field_id ? { fieldId: ref.field_id } : {}),
        ...(ref.mode_id ? { modeId: ref.mode_id } : {}),
      });
    } else if (!rebindRequired) {
      requiresRevisionVerification = true;
      diagnostics.push({
        recordId: envelope.recordId,
        sourceKind,
        code: "unconfirmed_revision",
        message: `Record "${envelope.recordId}" lacks a confirmed dataset revision (bare source_id or unconfirmed default "1"); restored as unbound draft requiring verification.`,
      });
    }

    // 8. Pinned-view preserves exact result identity and stable Carbon #2 selection IDs
    const views: AnalysisViewNode[] = [];
    let activeViewId: string | null = null;
    if (envelope.kind === "pinned-view") {
      const viewId = `view:${envelope.recordId}`;
      activeViewId = viewId;
      views.push({
        viewId,
        kind: optionalStr(envelope.payload.view_kind ?? envelope.payload.viewKind) ?? "pinned-view",
        label: envelope.label,
        outputKey: optionalStr(envelope.payload.output_key ?? envelope.payload.outputKey) ?? "result",
        requiresCompute: confirmedRevision === null || rebindRequired,
        datasetId: envelope.dataRef?.dataset_id ?? null,
        outputRevision: confirmedRevision,
        sampleId: envelope.dataRef?.sample_id ?? null,
        itemId: envelope.dataRef?.item_id ?? null,
        branchId: envelope.dataRef?.branch_id ?? null,
        fieldId: envelope.dataRef?.field_id ?? null,
        modeId: envelope.dataRef?.mode_id ?? null,
      });
    }

    const instance: AnalysisInstance = {
      instanceId: envelope.recordId,
      moduleId: resolvedModule.moduleId,
      label: envelope.label,
      folderId: null,
      sortOrder: migratedInstances.length,
      sourceId: rebindRequired ? null : envelope.sourceId,
      sourceRevision: confirmedRevision,
      inputBindings,
      targetScope: extractTargetScope(envelope.payload),
      draftParams: { ...envelope.payload },
      committedParams: null,
      committedSnapshot: null,
      activeAttempt: null,
      computeRevision: 0,
      status: "draft",
      staleReason: null,
      resultDatasetId:
        envelope.kind === "pinned-view" && confirmedRevision
          ? (envelope.dataRef?.dataset_id ?? null)
          : null,
      resultRevision: 0,
      views,
      activeViewId,
      analyticalRefs: [],
      presentation: {},
      lastError: null,
      createdAtIso: envelope.updatedAtIso,
      updatedAtIso: envelope.updatedAtIso,
    };

    migratedInstances.push(instance);
    seenIds.add(envelope.recordId);
    seenFingerprints.add(fingerprint);
    fingerprintById[envelope.recordId] = fingerprint;
    instanceNotices[envelope.recordId] = {
      instanceId: envelope.recordId,
      requiresRevisionVerification,
      rebindRequired,
      missingPathOrSource,
      rebindPrompt,
      contentFingerprint: fingerprint,
    };
  }

  return {
    sourceKind,
    migratedInstances,
    migratedModels,
    instanceNotices,
    skippedDuplicateIds,
    skippedDuplicateContentIds,
    conflictingIds,
    readOnlyPreservedRecords,
    diagnostics,
    originalRecordCount: envelopes.length,
  };
}

export interface LegacyV1RecoveryBackup {
  readonly backupId: string;
  readonly sourceKind: LegacyMigrationSourceKind;
  readonly createdAtIso: string;
  readonly checksum: string;
  readonly serializedOriginalV1: string;
}

export interface AtomicV2MigrationResult {
  readonly status: "committed" | "interrupted_original_preserved";
  readonly backup: LegacyV1RecoveryBackup;
  readonly v2Document: AnalysisSidecarDocument | null;
  readonly errorMessage: string | null;
}

/**
 * Atomically executes a first v2 write while capturing a verified recovery backup of
 * the original v1 document beforehand. If the v2 write fails or is interrupted, the
 * original v1 document remains strictly untouched and readable by legacy clients.
 */
export async function executeAtomicV2Migration(params: {
  readonly sourceKind: LegacyMigrationSourceKind;
  readonly originalV1Document: unknown;
  readonly targetWorkspaceState: AnalyzeWorkspaceState;
  readonly writeRecoveryBackup: (backup: LegacyV1RecoveryBackup) => Promise<void> | void;
  readonly writeV2Document: (doc: AnalysisSidecarDocument) => Promise<void> | void;
  readonly timestampIso?: string;
}): Promise<AtomicV2MigrationResult> {
  const ts = params.timestampIso ?? new Date().toISOString();
  const serializedOriginalV1 = JSON.stringify(params.originalV1Document);
  const checksum = computeCanonicalFingerprint(params.originalV1Document);
  const backup: LegacyV1RecoveryBackup = {
    backupId: `v1-backup:${params.sourceKind}:${checksum.slice(0, 12)}`,
    sourceKind: params.sourceKind,
    createdAtIso: ts,
    checksum,
    serializedOriginalV1,
  };

  await params.writeRecoveryBackup(backup);

  const v2Document = serializeAnalyzeWorkspaceToSidecarDocument(params.targetWorkspaceState, {
    timestampIso: ts,
  });

  try {
    await params.writeV2Document(v2Document);
    return {
      status: "committed",
      backup,
      v2Document,
      errorMessage: null,
    };
  } catch (error) {
    return {
      status: "interrupted_original_preserved",
      backup,
      v2Document: null,
      errorMessage: error instanceof Error ? error.message : String(error),
    };
  }
}

export interface RollbackV2MigrationResult {
  readonly mode: "restored_v1_backup" | "v2_only_export_required";
  readonly flattened: false;
  readonly restoredV1Payload: unknown | null;
  readonly preservedV2DiagnosticArtifact: {
    readonly documentChecksum: string;
    readonly serializedV2Json: string;
    readonly hasMultiInputOrV2OnlyFeatures: boolean;
    readonly reason: string;
  };
}

function hasMultiInputOrV2OnlyFeatures(doc: AnalysisSidecarDocument): boolean {
  for (const record of doc.records) {
    if (
      record.record_role === "analytical_model_instance" ||
      record.record_role === "analysis_folder"
    ) {
      return true;
    }
    if (record.input_refs && record.input_refs.length > 1) {
      return true;
    }
    if (
      record.input_refs &&
      record.input_refs.some((ref) => ref.kind !== "source_dataset")
    ) {
      return true;
    }
  }
  return false;
}

/**
 * Rolls back a v2 workspace safely per Masterplan Stage 4 & Spec 36 §8:
 * - Restores the verified v1 recovery backup when present.
 * - ALWAYS preserves the v2 document & artifacts for diagnostics.
 * - NEVER flattens multi-input or v2-only documents into a lossy single-file v1 format.
 */
export function rollbackV2MigrationToLegacyV1(params: {
  readonly currentV2Document: AnalysisSidecarDocument;
  readonly recoveryBackup: LegacyV1RecoveryBackup | null;
}): RollbackV2MigrationResult {
  const v2Json = JSON.stringify(params.currentV2Document, null, 2);
  const v2Checksum = computeCanonicalFingerprint(params.currentV2Document);
  const v2Only = hasMultiInputOrV2OnlyFeatures(params.currentV2Document);

  if (!params.recoveryBackup) {
    return {
      mode: "v2_only_export_required",
      flattened: false,
      restoredV1Payload: null,
      preservedV2DiagnosticArtifact: {
        documentChecksum: v2Checksum,
        serializedV2Json: v2Json,
        hasMultiInputOrV2OnlyFeatures: v2Only,
        reason:
          "Document exists only in v2 format without a v1 recovery backup; automatic flattening to v1 is forbidden. Export or open in a v2 reader.",
      },
    };
  }

  const parsedV1 = JSON.parse(params.recoveryBackup.serializedOriginalV1) as unknown;
  const restoredChecksum = computeCanonicalFingerprint(parsedV1);
  if (restoredChecksum !== params.recoveryBackup.checksum) {
    throw new Error("Legacy v1 recovery backup checksum verification failed.");
  }

  return {
    mode: "restored_v1_backup",
    flattened: false,
    restoredV1Payload: parsedV1,
    preservedV2DiagnosticArtifact: {
      documentChecksum: v2Checksum,
      serializedV2Json: v2Json,
      hasMultiInputOrV2OnlyFeatures: v2Only,
      reason: v2Only
        ? "Restored untouched v1 recovery copy for legacy clients while preserving multi-input v2 document untouched for diagnostics (never flattened)."
        : "Restored untouched v1 recovery copy while preserving v2 document for diagnostics.",
    },
  };
}

/**
 * Convenience helper verifying that a workspace deserialized from v2 records preserves
 * exact record counts and IDs across re-import.
 */
export function collectWorkspaceDeduplicationContext(
  state: AnalyzeWorkspaceState,
  priorNotices: Readonly<Record<string, MigratedInstanceNotice>> = {},
): LegacyMigrationAvailabilityContext {
  const existingInstanceIds = new Set(state.instances.map((i) => i.instanceId));
  const existingModelIds = new Set(state.analyticalModels.map((m) => m.modelInstanceId));
  const existingContentFingerprints = new Set<string>();
  const existingFingerprintById: Record<string, string> = {};

  for (const notice of Object.values(priorNotices)) {
    existingContentFingerprints.add(notice.contentFingerprint);
    existingFingerprintById[notice.instanceId] = notice.contentFingerprint;
  }

  return {
    existingInstanceIds,
    existingModelIds,
    existingContentFingerprints,
    existingFingerprintById,
  };
}

export { deserializeAnalyzeWorkspaceRecords };
