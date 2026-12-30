import type {
  AnalysisInputRef,
  AnalyticalReferenceBindingDto,
  PostprocessingDataRef,
  PostprocessingDefinition,
  PostprocessingDefinitionCollectionResource,
  PostprocessingDefinitionCreateRequest,
  PostprocessingDefinitionDeleteRequest,
  PostprocessingDefinitionPatchRequest,
  PostprocessingDefinitionResource,
} from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import {
  getAnalysisSidecar,
  putAnalysisSidecar,
  type AnalysisSidecarDocument,
  type SavedAnalysisRecordDto,
  type TrajectoryPostprocessingClient,
  type TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import type {
  AnalysisPersistenceAdapter,
  AnalysisPersistenceScope,
  AnalysisSource,
  AnalyzeModuleId,
  SavedAnalysisRecord,
  SavedAnalysisRecordKind,
} from "./analysisContextTypes";

export const ANALYSIS_SIDECAR_SCHEMA_VERSION = "2";
export const LEGACY_ANALYSIS_SIDECAR_SCHEMA_VERSION = "1";
export const WORKSPACE_LOCAL_RECORDS_STORAGE_PREFIX = "fm:analysis-records:v1:";

export class AnalysisPersistenceConflictError extends Error {
  readonly code: "conflicting_v1_v2_fields" | "revision_conflict" | "unconfirmed_legacy_revision";

  constructor(
    code: "conflicting_v1_v2_fields" | "revision_conflict" | "unconfirmed_legacy_revision",
    message: string,
  ) {
    super(message);
    this.name = "AnalysisPersistenceConflictError";
    this.code = code;
  }
}

export interface PostprocessingDefinitionsCrudLike {
  list(options?: { signal?: AbortSignal }): Promise<PostprocessingDefinitionCollectionResource>;
  create(
    request: PostprocessingDefinitionCreateRequest,
    options?: { signal?: AbortSignal },
  ): Promise<PostprocessingDefinitionResource>;
  patch(
    definitionId: string,
    request: PostprocessingDefinitionPatchRequest,
    options?: { signal?: AbortSignal },
  ): Promise<PostprocessingDefinitionResource>;
  remove(
    definitionId: string,
    request: PostprocessingDefinitionDeleteRequest,
    options?: { signal?: AbortSignal },
  ): Promise<PostprocessingDefinitionCollectionResource>;
}

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface AnalysisPersistenceAdapterDeps {
  /** Live-scene CRUD client (`api.analysis.postprocessing.definitions`). */
  readonly postprocessingDefinitions?: PostprocessingDefinitionsCrudLike;
  /** Optional trajectory client / options for sidecar GET/PUT. */
  readonly client?: TrajectoryPostprocessingClient;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  /** Optional explicit sidecar overrides (useful for unit tests). */
  readonly getSidecar?: (
    folderPath: string,
    signal?: AbortSignal,
  ) => Promise<AnalysisSidecarDocument>;
  readonly putSidecar?: (
    folderPath: string,
    document: AnalysisSidecarDocument,
    signal?: AbortSignal,
  ) => Promise<AnalysisSidecarDocument>;
  /** Explicit folder path override when source does not carry one. */
  readonly folderPath?: string;
  /** Storage backing `workspace-local` and explicit fallback (defaults to `localStorage` or in-memory). */
  readonly storage?: StorageLike;
  /**
   * Controls fallback to `workspace-local` on 403/404/405/501 sidecar errors.
   * Spec 36 §8: v2 records NEVER silently switch to `localStorage` unless explicitly opted in;
   * 409 revision conflicts NEVER fall back to `localStorage`.
   */
  readonly allowWorkspaceLocalFallback?: boolean;
}

const memoryFallbackMap = new Map<string, string>();
const inMemoryStorage: StorageLike = {
  getItem(key: string): string | null {
    return memoryFallbackMap.get(key) ?? null;
  },
  setItem(key: string, value: string): void {
    memoryFallbackMap.set(key, value);
  },
  removeItem(key: string): void {
    memoryFallbackMap.delete(key);
  },
};

function resolveDefaultStorage(explicit?: StorageLike): StorageLike {
  if (explicit) return explicit;
  try {
    if (typeof globalThis !== "undefined" && "localStorage" in globalThis && globalThis.localStorage) {
      return globalThis.localStorage;
    }
  } catch {
    // Restricted storage contexts fall back to in-memory map cleanly.
  }
  return inMemoryStorage;
}

function parentDirectory(filePath: string): string | null {
  const normalized = filePath.replace(/[\\/]+$/, "");
  const lastSlash = Math.max(normalized.lastIndexOf("/"), normalized.lastIndexOf("\\"));
  if (lastSlash <= 0) return null;
  return normalized.slice(0, lastSlash);
}

export function resolveFolderPathForSource(
  source: AnalysisSource,
  overrideFolderPath?: string,
): string | null {
  if (overrideFolderPath && overrideFolderPath.trim().length > 0) {
    return overrideFolderPath;
  }
  switch (source.kind) {
    case "saved-run":
      return source.folderPath ?? null;
    case "folder-batch":
      return source.rootPath;
    case "standalone-file":
      return parentDirectory(source.path);
    case "active-study":
      return null;
  }
}

export function resolvePersistenceScopeForSource(
  source: AnalysisSource | null,
  hasLiveSession: boolean,
): AnalysisPersistenceScope {
  if (hasLiveSession && source?.kind === "active-study") {
    return "live-scene";
  }
  if (source && resolveFolderPathForSource(source) !== null) {
    return "folder-sidecar";
  }
  return "workspace-local";
}

function normalizeRecordKind(kind: string): SavedAnalysisRecordKind {
  if (kind === "pinned-view" || kind === "reference-overlay" || kind === "postprocess-recipe") {
    return kind;
  }
  if (kind.includes("reference")) return "reference-overlay";
  if (kind.includes("mode_visualization") || kind.includes("pin")) return "pinned-view";
  return "postprocess-recipe";
}

function isV2Record(record: SavedAnalysisRecord): boolean {
  const payload = record.payload as Record<string, unknown>;
  return (
    typeof payload.record_role === "string" ||
    Array.isArray(payload.input_refs) ||
    Array.isArray(payload.analytical_refs) ||
    record.schemaVersion.endsWith(".v2") ||
    record.schemaVersion === "2"
  );
}

function optionalStr(val: unknown): string | undefined {
  return typeof val === "string" && val.trim().length > 0 ? val : undefined;
}

function toWireInputRef(item: unknown): AnalysisInputRef | null {
  if (!item || typeof item !== "object") return null;
  const obj = item as Record<string, unknown>;
  const kind = obj.kind;
  const role = optionalStr(obj.role);
  const sampleId = optionalStr(obj.sample_id ?? obj.sampleId);
  const itemId = optionalStr(obj.item_id ?? obj.itemId);
  const branchId = optionalStr(obj.branch_id ?? obj.branchId);
  const fieldId = optionalStr(obj.field_id ?? obj.fieldId);
  const modeId = optionalStr(obj.mode_id ?? obj.modeId);
  const label = optionalStr(obj.label);

  if (kind === "source_dataset") {
    const runId = optionalStr(obj.run_id ?? obj.runId);
    const datasetId = optionalStr(obj.dataset_id ?? obj.datasetId);
    const datasetRevision = optionalStr(obj.dataset_revision ?? obj.datasetRevision);
    if (!runId || !datasetId || !datasetRevision) return null;
    const stageId = optionalStr(obj.stage_id ?? obj.stageId);
    const sourceId = optionalStr(obj.source_id ?? obj.sourceId);
    const sourcePath = optionalStr(obj.source_path ?? obj.sourcePath);
    return {
      kind: "source_dataset",
      run_id: runId,
      dataset_id: datasetId,
      dataset_revision: datasetRevision,
      ...(role ? { role } : {}),
      ...(stageId ? { stage_id: stageId } : {}),
      ...(sourceId ? { source_id: sourceId } : {}),
      ...(sourcePath ? { source_path: sourcePath } : {}),
      ...(sampleId ? { sample_id: sampleId } : {}),
      ...(itemId ? { item_id: itemId } : {}),
      ...(branchId ? { branch_id: branchId } : {}),
      ...(fieldId ? { field_id: fieldId } : {}),
      ...(modeId ? { mode_id: modeId } : {}),
      ...(label ? { label } : {}),
    };
  }
  if (kind === "instance_output") {
    const instanceId = optionalStr(obj.instance_id ?? obj.instanceId);
    const outputId = optionalStr(obj.output_id ?? obj.outputId);
    const outputRevision = optionalStr(obj.output_revision ?? obj.outputRevision);
    if (!instanceId || !outputId || !outputRevision) return null;
    return {
      kind: "instance_output",
      instance_id: instanceId,
      output_id: outputId,
      output_revision: outputRevision,
      ...(role ? { role } : {}),
      ...(sampleId ? { sample_id: sampleId } : {}),
      ...(itemId ? { item_id: itemId } : {}),
      ...(branchId ? { branch_id: branchId } : {}),
      ...(fieldId ? { field_id: fieldId } : {}),
      ...(modeId ? { mode_id: modeId } : {}),
      ...(label ? { label } : {}),
    };
  }
  if (kind === "analytical_model") {
    const modelInstanceId = optionalStr(obj.model_instance_id ?? obj.modelInstanceId);
    const modelRevision = optionalStr(obj.model_revision ?? obj.modelRevision);
    if (!modelInstanceId || !modelRevision) return null;
    const quantityId = optionalStr(obj.quantity_id ?? obj.quantityId);
    return {
      kind: "analytical_model",
      model_instance_id: modelInstanceId,
      model_revision: modelRevision,
      ...(role ? { role } : {}),
      ...(quantityId ? { quantity_id: quantityId } : {}),
      ...(branchId ? { branch_id: branchId } : {}),
      ...(modeId ? { mode_id: modeId } : {}),
      ...(sampleId ? { sample_id: sampleId } : {}),
      ...(itemId ? { item_id: itemId } : {}),
      ...(label ? { label } : {}),
    };
  }
  if (kind === "imported_reference") {
    const referenceId = optionalStr(obj.reference_id ?? obj.referenceId);
    const fileName = optionalStr(obj.file_name ?? obj.fileName);
    if (!referenceId || !fileName) return null;
    return {
      kind: "imported_reference",
      reference_id: referenceId,
      file_name: fileName,
      ...(role ? { role } : {}),
      ...(sampleId ? { sample_id: sampleId } : {}),
      ...(itemId ? { item_id: itemId } : {}),
      ...(branchId ? { branch_id: branchId } : {}),
      ...(modeId ? { mode_id: modeId } : {}),
      ...(label ? { label } : {}),
    };
  }
  return null;
}

function toWireAnalyticalRef(item: unknown): AnalyticalReferenceBindingDto | null {
  if (!item || typeof item !== "object") return null;
  const obj = item as Record<string, unknown>;
  const referenceId = optionalStr(obj.reference_id ?? obj.referenceId);
  const bindingMode = optionalStr(obj.binding_mode ?? obj.bindingMode);
  if (!referenceId || !bindingMode) return null;
  const role = optionalStr(obj.role);
  const quantityId = optionalStr(obj.quantity_id ?? obj.quantityId ?? obj.quantityKind);
  const targetModelInstanceId = optionalStr(
    obj.target_model_instance_id ?? obj.targetModelInstanceId,
  );
  const branchId = optionalStr(obj.branch_id ?? obj.branchId);
  const modeId = optionalStr(obj.mode_id ?? obj.modeId);
  const sampleId = optionalStr(obj.sample_id ?? obj.sampleId);
  const itemId = optionalStr(obj.item_id ?? obj.itemId);
  const copiedConfig = obj.copied_config ?? obj.copiedConfig;
  const pinnedSnapshot = obj.pinned_snapshot ?? obj.pinnedSnapshot;
  const rawPresentation = (obj.presentation ?? {}) as Record<string, unknown>;
  const colorToken = optionalStr(rawPresentation.color_token ?? rawPresentation.colorToken);
  const lineStyle = optionalStr(rawPresentation.line_style ?? rawPresentation.lineStyle);

  return {
    reference_id: referenceId,
    binding_mode: bindingMode,
    ...(role ? { role } : {}),
    ...(quantityId ? { quantity_id: quantityId } : {}),
    ...(targetModelInstanceId ? { target_model_instance_id: targetModelInstanceId } : {}),
    ...(branchId ? { branch_id: branchId } : {}),
    ...(modeId ? { mode_id: modeId } : {}),
    ...(sampleId ? { sample_id: sampleId } : {}),
    ...(itemId ? { item_id: itemId } : {}),
    ...(copiedConfig !== undefined ? { copied_config: copiedConfig } : {}),
    ...(pinnedSnapshot !== undefined ? { pinned_snapshot: pinnedSnapshot } : {}),
    presentation: {
      visible: rawPresentation.visible !== false,
      ...(colorToken ? { color_token: colorToken } : {}),
      ...(lineStyle ? { line_style: lineStyle } : {}),
    },
  };
}

/**
 * Spec 36 §8: rejects conflicting v1 (`data_ref` / `source_id`) and v2 (`input_refs` / `record_role`)
 * fields rather than silently overwriting or flattening one into the other.
 */
export function assertNoConflictingV1V2Fields(params: {
  readonly recordId: string;
  readonly recordRole?: string | null;
  readonly sourceId?: string | null;
  readonly dataRef?: PostprocessingDataRef | null;
  readonly inputRefs?: readonly AnalysisInputRef[];
}): void {
  const { recordId, recordRole, sourceId, dataRef, inputRefs = [] } = params;
  if (recordRole === "analysis_folder" || recordRole === "analytical_model_instance") {
    if (dataRef) {
      throw new AnalysisPersistenceConflictError(
        "conflicting_v1_v2_fields",
        `Record "${recordId}" (${recordRole}) cannot carry legacy data_ref.`,
      );
    }
    if (sourceId && sourceId.trim().length > 0) {
      throw new AnalysisPersistenceConflictError(
        "conflicting_v1_v2_fields",
        `Record "${recordId}" (${recordRole}) cannot carry legacy source_id.`,
      );
    }
    if (inputRefs.length > 0) {
      throw new AnalysisPersistenceConflictError(
        "conflicting_v1_v2_fields",
        `Record "${recordId}" (${recordRole}) cannot declare input_refs.`,
      );
    }
  }

  if (dataRef && inputRefs.length > 0) {
    const sourceInputs = inputRefs.filter(
      (item): item is Extract<AnalysisInputRef, { kind: "source_dataset" }> =>
        item.kind === "source_dataset",
    );
    if (sourceInputs.length !== 1 || sourceInputs.length !== inputRefs.length) {
      throw new AnalysisPersistenceConflictError(
        "conflicting_v1_v2_fields",
        `Record "${recordId}" has conflicting legacy data_ref and non-single-source v2 input_refs.`,
      );
    }
    const primary = sourceInputs[0]!;
    if (
      primary.run_id !== dataRef.run_id ||
      primary.dataset_id !== dataRef.dataset_id ||
      primary.dataset_revision !== dataRef.dataset_revision
    ) {
      throw new AnalysisPersistenceConflictError(
        "conflicting_v1_v2_fields",
        `Record "${recordId}" has conflicting data_ref (${dataRef.run_id}/${dataRef.dataset_id}/${dataRef.dataset_revision}) vs input_refs[0] (${primary.run_id}/${primary.dataset_id}/${primary.dataset_revision}).`,
      );
    }
    for (const field of ["sample_id", "item_id", "branch_id", "field_id", "mode_id"] as const) {
      const left = dataRef[field];
      const right = primary[field];
      if (left && right && left !== right) {
        throw new AnalysisPersistenceConflictError(
          "conflicting_v1_v2_fields",
          `Record "${recordId}" has conflicting data_ref.${field} vs input_refs[0].${field}.`,
        );
      }
    }
  }

  if (sourceId && sourceId.trim().length > 0 && inputRefs.length > 0) {
    const sourceInputs = inputRefs.filter(
      (item): item is Extract<AnalysisInputRef, { kind: "source_dataset" }> =>
        item.kind === "source_dataset",
    );
    if (sourceInputs.length !== 1 || sourceInputs.length !== inputRefs.length) {
      throw new AnalysisPersistenceConflictError(
        "conflicting_v1_v2_fields",
        `Record "${recordId}" has conflicting legacy source_id "${sourceId}" and non-single-source v2 input_refs.`,
      );
    }
    const primary = sourceInputs[0]!;
    const agrees = primary.source_id
      ? primary.source_id === sourceId
      : sourceId === primary.run_id ||
        sourceId.endsWith(`:${primary.run_id}`) ||
        Boolean(primary.source_path && (sourceId === primary.source_path || sourceId.endsWith(primary.source_path)));
    if (!agrees) {
      throw new AnalysisPersistenceConflictError(
        "conflicting_v1_v2_fields",
        `Record "${recordId}" has conflicting source_id "${sourceId}" vs input_refs[0] (run_id="${primary.run_id}").`,
      );
    }
  }
}

export function dtoToSavedRecord(dto: SavedAnalysisRecordDto): SavedAnalysisRecord {
  assertNoConflictingV1V2Fields({
    recordId: dto.record_id,
    recordRole: dto.record_role,
    sourceId: dto.source_id,
    dataRef: dto.data_ref,
    inputRefs: dto.input_refs,
  });

  return {
    recordId: dto.record_id,
    kind: normalizeRecordKind(dto.kind),
    sourceId: dto.source_id ?? "",
    moduleId: dto.module_id as AnalyzeModuleId,
    label: dto.label,
    schemaVersion: dto.schema_version,
    payload: {
      ...dto.payload,
      ...(dto.record_role ? { record_role: dto.record_role } : {}),
      ...(dto.folder_id !== undefined && dto.folder_id !== null
        ? { folder_id: dto.folder_id }
        : {}),
      ...(dto.sort_order !== undefined && dto.sort_order !== null
        ? { sort_order: dto.sort_order }
        : {}),
      ...(dto.data_ref ? { data_ref: dto.data_ref } : {}),
      ...(dto.input_refs && dto.input_refs.length > 0 ? { input_refs: dto.input_refs } : {}),
      ...(dto.analytical_refs && dto.analytical_refs.length > 0
        ? { analytical_refs: dto.analytical_refs }
        : {}),
    },
    updatedAtIso: dto.updated_at_iso,
  };
}

function savedRecordToDto(record: SavedAnalysisRecord): SavedAnalysisRecordDto {
  const payload = record.payload as Record<string, unknown>;
  const recordRole = optionalStr(payload.record_role);
  const folderId = optionalStr(payload.folder_id);
  const sortOrder = typeof payload.sort_order === "number" ? payload.sort_order : undefined;
  const dataRef =
    payload.data_ref && typeof payload.data_ref === "object"
      ? (payload.data_ref as PostprocessingDataRef)
      : undefined;
  const inputRefs = Array.isArray(payload.input_refs)
    ? payload.input_refs.map(toWireInputRef).filter((item): item is AnalysisInputRef => item !== null)
    : [];
  const analyticalRefs = Array.isArray(payload.analytical_refs)
    ? payload.analytical_refs
        .map(toWireAnalyticalRef)
        .filter((item): item is AnalyticalReferenceBindingDto => item !== null)
    : [];

  const isSourcelessV2 =
    recordRole === "analytical_model_instance" ||
    recordRole === "analysis_folder" ||
    (recordRole === "analysis_instance" &&
      (payload.sourceless === true ||
        inputRefs.length > 1 ||
        inputRefs.some((item) => item.kind !== "source_dataset") ||
        record.sourceId.trim().length === 0));

  const effectiveSourceId = isSourcelessV2
    ? undefined
    : optionalStr(record.sourceId);

  assertNoConflictingV1V2Fields({
    recordId: record.recordId,
    recordRole,
    sourceId: effectiveSourceId,
    dataRef,
    inputRefs,
  });

  return {
    record_id: record.recordId,
    kind: record.kind,
    ...(effectiveSourceId ? { source_id: effectiveSourceId } : {}),
    module_id: record.moduleId,
    label: record.label,
    schema_version: record.schemaVersion,
    ...(recordRole ? { record_role: recordRole } : {}),
    ...(folderId ? { folder_id: folderId } : {}),
    ...(sortOrder !== undefined ? { sort_order: sortOrder } : {}),
    ...(dataRef ? { data_ref: dataRef } : {}),
    ...(inputRefs.length > 0 ? { input_refs: inputRefs } : {}),
    ...(analyticalRefs.length > 0 ? { analytical_refs: analyticalRefs } : {}),
    payload: { ...payload },
    updated_at_iso: record.updatedAtIso,
  };
}

export function definitionToSavedRecord(
  def: PostprocessingDefinition,
  fallbackSourceId: string,
): SavedAnalysisRecord {
  assertNoConflictingV1V2Fields({
    recordId: def.definition_id,
    recordRole: def.record_role,
    dataRef: def.data_ref,
    inputRefs: def.input_refs,
  });

  const settings = (def.settings ?? {}) as Record<string, unknown>;
  const isSourcelessRole =
    def.record_role === "analytical_model_instance" || def.record_role === "analysis_folder";
  const sourceId = isSourcelessRole
    ? ""
    : typeof settings.__analysis_source_id === "string"
      ? settings.__analysis_source_id
      : def.data_ref
        ? fallbackSourceId
        : "";
  const updatedAtIso =
    typeof settings.__updated_at_iso === "string"
      ? settings.__updated_at_iso
      : new Date(0).toISOString();
  const recordKind = normalizeRecordKind(
    typeof settings.__record_kind === "string" ? settings.__record_kind : def.node_kind,
  );

  return {
    recordId: def.definition_id,
    kind: recordKind,
    sourceId,
    moduleId: def.module_id as AnalyzeModuleId,
    label: def.label,
    schemaVersion: def.definition_schema,
    payload: {
      ...settings,
      ...(def.data_ref !== undefined && def.data_ref !== null ? { data_ref: def.data_ref } : {}),
      ...(def.record_role ? { record_role: def.record_role } : {}),
      ...(def.folder_id !== undefined && def.folder_id !== null
        ? { folder_id: def.folder_id }
        : {}),
      ...(def.sort_order !== undefined && def.sort_order !== null
        ? { sort_order: def.sort_order }
        : {}),
      ...(def.input_refs && def.input_refs.length > 0 ? { input_refs: def.input_refs } : {}),
      ...(def.analytical_refs && def.analytical_refs.length > 0
        ? { analytical_refs: def.analytical_refs }
        : {}),
      node_kind: def.node_kind,
    },
    updatedAtIso,
  };
}

export function savedRecordToDefinition(
  source: AnalysisSource,
  record: SavedAnalysisRecord,
): PostprocessingDefinition {
  const nodeSuffix =
    record.kind === "reference-overlay"
      ? "reference"
      : record.kind === "pinned-view"
        ? "mode_visualization"
        : "postprocess_recipe";
  const payload = record.payload as Record<string, unknown>;
  const explicitDataRef =
    payload.data_ref && typeof payload.data_ref === "object"
      ? (payload.data_ref as PostprocessingDataRef)
      : undefined;
  const recordRole = optionalStr(payload.record_role);
  const folderId = optionalStr(payload.folder_id);
  const sortOrder = typeof payload.sort_order === "number" ? payload.sort_order : undefined;
  const inputRefs = Array.isArray(payload.input_refs)
    ? payload.input_refs.map(toWireInputRef).filter((item): item is AnalysisInputRef => item !== null)
    : [];
  const analyticalRefs = Array.isArray(payload.analytical_refs)
    ? payload.analytical_refs
        .map(toWireAnalyticalRef)
        .filter((item): item is AnalyticalReferenceBindingDto => item !== null)
    : [];

  assertNoConflictingV1V2Fields({
    recordId: record.recordId,
    recordRole,
    dataRef: explicitDataRef,
    inputRefs,
  });

  const runId =
    source.kind === "active-study" || source.kind === "saved-run"
      ? source.runId
      : source.id;
  const confirmedDatasetRevision = optionalStr(payload.dataset_revision);
  const confirmedDatasetId = optionalStr(payload.dataset_id);
  const isSourcelessV2 =
    recordRole === "analytical_model_instance" ||
    recordRole === "analysis_folder" ||
    recordRole === "analysis_instance" ||
    inputRefs.length > 0 ||
    payload.sourceless === true;

  // Spec 36 §8: NEVER fabricate an unconfirmed default `dataset_revision: "1"`.
  // If a legacy record lacks a confirmed revision, persist it as an unbound v2 `analysis_instance`
  // draft requiring verification rather than inventing fake revision `"1"`.
  const resolvedRole =
    recordRole ??
    (!explicitDataRef && inputRefs.length === 0 && !confirmedDatasetRevision
      ? "analysis_instance"
      : undefined);

  const fallbackLegacyDataRef: PostprocessingDataRef | undefined =
    !explicitDataRef && !isSourcelessV2 && confirmedDatasetRevision
      ? {
          run_id: runId,
          dataset_id: confirmedDatasetId ?? record.sourceId,
          dataset_revision: confirmedDatasetRevision,
        }
      : undefined;

  const finalDataRef = explicitDataRef ?? fallbackLegacyDataRef;

  return {
    definition_id: record.recordId,
    revision: 0,
    module_id: record.moduleId,
    module_version: "1.0.0",
    definition_schema: record.schemaVersion || `${record.moduleId}.${nodeSuffix}.v1`,
    node_kind:
      typeof payload.node_kind === "string" && payload.node_kind.startsWith(`${record.moduleId}.`)
        ? payload.node_kind
        : `${record.moduleId}.${nodeSuffix}`,
    label: record.label,
    ...(finalDataRef ? { data_ref: finalDataRef } : {}),
    ...(resolvedRole ? { record_role: resolvedRole } : {}),
    ...(folderId ? { folder_id: folderId } : {}),
    ...(sortOrder !== undefined ? { sort_order: sortOrder } : {}),
    ...(inputRefs.length > 0 ? { input_refs: inputRefs } : {}),
    ...(analyticalRefs.length > 0 ? { analytical_refs: analyticalRefs } : {}),
    settings: {
      ...payload,
      ...(record.sourceId &&
      resolvedRole !== "analytical_model_instance" &&
      resolvedRole !== "analysis_folder"
        ? { __analysis_source_id: record.sourceId }
        : {}),
      __record_kind: record.kind,
      __updated_at_iso: record.updatedAtIso,
      ...(!finalDataRef &&
      inputRefs.length === 0 &&
      resolvedRole === "analysis_instance" &&
      !recordRole
        ? { __unconfirmed_legacy_source_revision: true }
        : {}),
    },
  };
}

function getHttpStatus(error: unknown): number {
  if (error instanceof ControlRoomApiError) {
    return error.status;
  }
  if (error && typeof error === "object" && "status" in error) {
    return Number((error as { status?: unknown }).status);
  }
  return NaN;
}

function isSidecarFallbackError(error: unknown): boolean {
  const status = getHttpStatus(error);
  // Spec 36 §8: 409 revision conflicts NEVER fall back silently to localStorage.
  if (status === 409) return false;
  return status === 0 || status === 403 || status === 404 || status === 405 || status === 501;
}

/**
 * Explicitly detects legacy `workspace-local` (`fm:analysis-records:v1:*`) records for
 * the current owner so UI can offer preview/import/export without silently merging or
 * switching writes to `localStorage` (spec 36 §8).
 */
export function detectLegacyWorkspaceLocalRecords(
  sourceId: string,
  storage?: StorageLike,
): readonly SavedAnalysisRecord[] {
  const store = resolveDefaultStorage(storage);
  const raw = store.getItem(`${WORKSPACE_LOCAL_RECORDS_STORAGE_PREFIX}${encodeURIComponent(sourceId)}`);
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is SavedAnalysisRecord =>
        Boolean(item) &&
        typeof item === "object" &&
        typeof (item as SavedAnalysisRecord).recordId === "string",
    );
  } catch {
    return [];
  }
}

function createWorkspaceLocalAdapter(storage: StorageLike): AnalysisPersistenceAdapter {
  const keyFor = (sourceId: string) =>
    `${WORKSPACE_LOCAL_RECORDS_STORAGE_PREFIX}${encodeURIComponent(sourceId)}`;

  function readAll(sourceId: string): SavedAnalysisRecord[] {
    return [...detectLegacyWorkspaceLocalRecords(sourceId, storage)];
  }

  function writeAll(sourceId: string, records: readonly SavedAnalysisRecord[]): void {
    storage.setItem(keyFor(sourceId), JSON.stringify(records));
  }

  return {
    scope: "workspace-local",

    async listRecords(source: AnalysisSource): Promise<readonly SavedAnalysisRecord[]> {
      return readAll(source.id);
    },

    async saveRecord(
      source: AnalysisSource,
      record: SavedAnalysisRecord,
    ): Promise<SavedAnalysisRecord> {
      const normalized: SavedAnalysisRecord = {
        ...record,
        sourceId: isV2Record(record) ? record.sourceId : record.sourceId || source.id,
        updatedAtIso: record.updatedAtIso || new Date().toISOString(),
      };
      const existing = readAll(source.id);
      const next = existing.filter((item) => item.recordId !== normalized.recordId);
      next.push(normalized);
      writeAll(source.id, next);
      return normalized;
    },

    async deleteRecord(source: AnalysisSource, recordId: string): Promise<void> {
      const existing = readAll(source.id);
      const next = existing.filter((item) => item.recordId !== recordId);
      writeAll(source.id, next);
    },
  };
}

function createLiveSceneAdapter(
  deps: AnalysisPersistenceAdapterDeps,
  localFallback: AnalysisPersistenceAdapter,
): AnalysisPersistenceAdapter {
  const crud = deps.postprocessingDefinitions;
  const explicitFallbackOptIn = deps.allowWorkspaceLocalFallback === true;
  const legacyFallbackAllowed = deps.allowWorkspaceLocalFallback !== false;

  return {
    scope: "live-scene",

    async listRecords(
      source: AnalysisSource,
      signal?: AbortSignal,
    ): Promise<readonly SavedAnalysisRecord[]> {
      if (!crud) {
        return localFallback.listRecords(source, signal);
      }
      try {
        const collection = await crud.list({ signal });
        return (collection.definitions ?? []).map((def) =>
          definitionToSavedRecord(def, source.id),
        );
      } catch (error) {
        if (legacyFallbackAllowed && isSidecarFallbackError(error)) {
          return localFallback.listRecords(source, signal);
        }
        throw error;
      }
    },

    async saveRecord(
      source: AnalysisSource,
      record: SavedAnalysisRecord,
    ): Promise<SavedAnalysisRecord> {
      const v2 = isV2Record(record);
      const normalized: SavedAnalysisRecord = {
        ...record,
        sourceId: v2 ? record.sourceId : record.sourceId || source.id,
        updatedAtIso: record.updatedAtIso || new Date().toISOString(),
      };
      if (!crud) {
        if (v2 && !explicitFallbackOptIn) {
          throw new ControlRoomApiError("Live-scene CRUD client unavailable for v2 save", 503);
        }
        return localFallback.saveRecord(source, normalized);
      }
      const definition = savedRecordToDefinition(source, normalized);
      try {
        const current = await crud.list();
        const exists = (current.definitions ?? []).some(
          (item) => item.definition_id === definition.definition_id,
        );
        const saved = exists
          ? await crud.patch(definition.definition_id, {
              definition,
              expected_scene_revision: current.scene_revision,
            })
          : await crud.create({
              definition,
              expected_scene_revision: current.scene_revision,
            });
        return definitionToSavedRecord(saved.definition, source.id);
      } catch (error) {
        // Spec 36 §8: v2 saves NEVER silently switch to localStorage on permission/conflict/write error.
        if (!v2 && legacyFallbackAllowed && isSidecarFallbackError(error)) {
          return localFallback.saveRecord(source, normalized);
        }
        throw error;
      }
    },

    async deleteRecord(source: AnalysisSource, recordId: string): Promise<void> {
      if (!crud) {
        return localFallback.deleteRecord(source, recordId);
      }
      try {
        const current = await crud.list();
        await crud.remove(recordId, {
          expected_scene_revision: current.scene_revision,
        });
      } catch (error) {
        if (explicitFallbackOptIn && isSidecarFallbackError(error)) {
          return localFallback.deleteRecord(source, recordId);
        }
        throw error;
      }
    },
  };
}

function createFolderSidecarAdapter(
  deps: AnalysisPersistenceAdapterDeps,
  localFallback: AnalysisPersistenceAdapter,
): AnalysisPersistenceAdapter {
  const explicitFallbackOptIn = deps.allowWorkspaceLocalFallback === true;
  const legacyFallbackAllowed = deps.allowWorkspaceLocalFallback !== false;
  const clientTarget = deps.client ?? { sessionless: true, ...deps.clientOptions };

  const readSidecar =
    deps.getSidecar ??
    ((folderPath: string, signal?: AbortSignal) =>
      getAnalysisSidecar(folderPath, clientTarget, { signal }));

  const writeSidecar =
    deps.putSidecar ??
    ((folderPath: string, doc: AnalysisSidecarDocument, signal?: AbortSignal) =>
      putAnalysisSidecar(folderPath, doc, clientTarget, { signal }));

  return {
    scope: "folder-sidecar",

    async listRecords(
      source: AnalysisSource,
      signal?: AbortSignal,
    ): Promise<readonly SavedAnalysisRecord[]> {
      const folderPath = resolveFolderPathForSource(source, deps.folderPath);
      if (!folderPath) {
        return localFallback.listRecords(source, signal);
      }
      try {
        const doc = await readSidecar(folderPath, signal);
        const sidecarRecords = (doc.records ?? []).map(dtoToSavedRecord);
        if (!explicitFallbackOptIn) {
          return sidecarRecords;
        }
        const localRecords = await localFallback.listRecords(source, signal);
        if (localRecords.length === 0) return sidecarRecords;
        const merged = new Map<string, SavedAnalysisRecord>();
        for (const r of sidecarRecords) merged.set(r.recordId, r);
        for (const r of localRecords) merged.set(r.recordId, r);
        return Array.from(merged.values());
      } catch (error) {
        if (legacyFallbackAllowed && isSidecarFallbackError(error)) {
          return localFallback.listRecords(source, signal);
        }
        throw error;
      }
    },

    async saveRecord(
      source: AnalysisSource,
      record: SavedAnalysisRecord,
    ): Promise<SavedAnalysisRecord> {
      const v2 = isV2Record(record);
      const normalized: SavedAnalysisRecord = {
        ...record,
        sourceId: v2 ? record.sourceId : record.sourceId || source.id,
        updatedAtIso: record.updatedAtIso || new Date().toISOString(),
      };
      const folderPath = resolveFolderPathForSource(source, deps.folderPath);
      if (!folderPath) {
        if (v2 && !explicitFallbackOptIn) {
          throw new ControlRoomApiError("Folder path required for sidecar persistence", 400);
        }
        return localFallback.saveRecord(source, normalized);
      }

      const nextDto = savedRecordToDto(normalized);
      let existingDoc: AnalysisSidecarDocument | null = null;
      let currentRecords: SavedAnalysisRecordDto[] = [];
      try {
        existingDoc = await readSidecar(folderPath);
        currentRecords = [...(existingDoc.records ?? [])];
      } catch (error) {
        if (!isSidecarFallbackError(error)) {
          throw error;
        }
        // Missing sidecar (404) starts a new `.fullmag-analysis.json`; 403/501 handled on PUT below.
      }

      const nextRecords = currentRecords.filter(
        (item) => item.record_id !== normalized.recordId,
      );
      nextRecords.push(nextDto);

      const hasAnyV2Record =
        v2 ||
        existingDoc?.schema_version === "2" ||
        nextRecords.some(
          (item) =>
            Boolean(item.record_role) ||
            (item.input_refs && item.input_refs.length > 0) ||
            (item.analytical_refs && item.analytical_refs.length > 0),
        );

      const nextDoc: AnalysisSidecarDocument = {
        schema_version: hasAnyV2Record
          ? ANALYSIS_SIDECAR_SCHEMA_VERSION
          : LEGACY_ANALYSIS_SIDECAR_SCHEMA_VERSION,
        ...(existingDoc?.document_id ? { document_id: existingDoc.document_id } : {}),
        ...(existingDoc?.revision !== undefined
          ? { expected_revision: existingDoc.revision }
          : {}),
        ...(existingDoc?.sources && existingDoc.sources.length > 0
          ? { sources: existingDoc.sources }
          : {}),
        ...(existingDoc?.persisted_results && existingDoc.persisted_results.length > 0
          ? { persisted_results: existingDoc.persisted_results }
          : {}),
        records: nextRecords,
      };

      try {
        const written = await writeSidecar(folderPath, nextDoc);
        const match = (written.records ?? []).find(
          (item) => item.record_id === normalized.recordId,
        );
        return match ? dtoToSavedRecord(match) : normalized;
      } catch (error) {
        // Spec 36 §8: v2 writes & 409 conflicts NEVER silently fall back to localStorage.
        if (!v2 && legacyFallbackAllowed && isSidecarFallbackError(error)) {
          return localFallback.saveRecord(source, normalized);
        }
        throw error;
      }
    },

    async deleteRecord(source: AnalysisSource, recordId: string): Promise<void> {
      const folderPath = resolveFolderPathForSource(source, deps.folderPath);
      if (!folderPath) {
        return localFallback.deleteRecord(source, recordId);
      }
      try {
        const existing = await readSidecar(folderPath);
        const nextRecords = (existing.records ?? []).filter(
          (item) => item.record_id !== recordId,
        );
        await writeSidecar(folderPath, {
          schema_version: existing.schema_version || LEGACY_ANALYSIS_SIDECAR_SCHEMA_VERSION,
          ...(existing.document_id ? { document_id: existing.document_id } : {}),
          ...(existing.revision !== undefined ? { expected_revision: existing.revision } : {}),
          ...(existing.sources && existing.sources.length > 0
            ? { sources: existing.sources }
            : {}),
          ...(existing.persisted_results && existing.persisted_results.length > 0
            ? { persisted_results: existing.persisted_results }
            : {}),
          records: nextRecords,
        });
        if (explicitFallbackOptIn) {
          await localFallback.deleteRecord(source, recordId);
        }
      } catch (error) {
        if (explicitFallbackOptIn && isSidecarFallbackError(error)) {
          return localFallback.deleteRecord(source, recordId);
        }
        throw error;
      }
    },
  };
}

/**
 * Factory for session-aware & sessionless analysis persistence:
 * - `"live-scene"`: delegates to `PostprocessingDefinition` CRUD on the open scene document
 * - `"folder-sidecar"`: reads/writes `.fullmag-analysis.json` with optimistic revision checks
 *   and v1 recovery preservation; v2 writes and 409 conflicts fail explicitly instead of
 *   silently switching to `localStorage` (spec 36 §8)
 * - `"workspace-local"`: persists locally via injected storage / `localStorage` / in-memory store
 */
export function createAnalysisPersistenceAdapter(
  scope: AnalysisPersistenceScope,
  deps: AnalysisPersistenceAdapterDeps = {},
): AnalysisPersistenceAdapter {
  const localFallback = createWorkspaceLocalAdapter(resolveDefaultStorage(deps.storage));
  if (scope === "live-scene") {
    return createLiveSceneAdapter(deps, localFallback);
  }
  if (scope === "folder-sidecar") {
    return createFolderSidecarAdapter(deps, localFallback);
  }
  return localFallback;
}
