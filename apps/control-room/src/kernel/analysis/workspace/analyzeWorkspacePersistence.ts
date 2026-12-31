import type {
  AnalysisInputRef,
  AnalyticalReferenceBindingDto,
  PostprocessingDataRef,
} from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import {
  getAnalysisSidecar,
  putAnalysisSidecar,
  type AnalysisSidecarDocument,
  type AnalysisSidecarSourceEntry,
  type ControlRoomApiTargetLike,
  type SavedAnalysisRecordDto,
  type TrajectoryFormat,
  type TrajectoryPostprocessingClient,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import type {
  AnalysisSource,
  AnalyzeModuleId,
  SavedAnalysisRecord,
} from "../analysisContextTypes";
import {
  definitionToSavedRecord,
  dtoToSavedRecord,
  savedRecordToDefinition,
  type PostprocessingDefinitionsCrudLike,
} from "../analysisPersistenceAdapter";

import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisFolderNode,
  type AnalysisInputBinding,
  type AnalysisInstance,
  type AnalyticalModelInstance,
  type AnalyticalReferenceBinding,
  type AnalyzeWorkspaceState,
} from "./analyzeWorkspaceTypes";

export const ANALYZE_WORKSPACE_INSTANCE_SCHEMA_V2 = "analysis.workspace.instance.v2";
export const ANALYZE_WORKSPACE_MODEL_SCHEMA_V2 = "analysis.workspace.analytical_model.v2";
export const ANALYZE_WORKSPACE_FOLDER_SCHEMA_V2 = "analysis.workspace.folder.v2";

export interface SerializedWorkspaceRecords {
  readonly records: readonly SavedAnalysisRecord[];
}

export interface WorkspaceDeserializationDiagnostic {
  readonly recordId: string;
  readonly code:
    | "conflicting_v1_v2"
    | "unconfirmed_legacy_revision"
    | "unknown_module_readonly";
  readonly message: string;
}

function bindingToWireInputRef(binding: AnalysisInputBinding): AnalysisInputRef {
  switch (binding.kind) {
    case "source_dataset":
      return {
        kind: "source_dataset",
        run_id: binding.runId,
        dataset_id: binding.datasetId,
        dataset_revision: binding.datasetRevision,
        ...(binding.role ? { role: binding.role } : {}),
        ...(binding.stageId ? { stage_id: binding.stageId } : {}),
        ...(binding.sourceId ? { source_id: binding.sourceId } : {}),
        ...(binding.sourcePath ? { source_path: binding.sourcePath } : {}),
        ...(binding.sampleId ? { sample_id: binding.sampleId } : {}),
        ...(binding.itemId ? { item_id: binding.itemId } : {}),
        ...(binding.branchId ? { branch_id: binding.branchId } : {}),
        ...(binding.fieldId ? { field_id: binding.fieldId } : {}),
        ...(binding.modeId ? { mode_id: binding.modeId } : {}),
        ...(binding.label ? { label: binding.label } : {}),
      };
    case "instance_output":
      return {
        kind: "instance_output",
        instance_id: binding.instanceId,
        output_id: binding.outputId,
        output_revision: binding.outputRevision,
        ...(binding.role ? { role: binding.role } : {}),
        ...(binding.sampleId ? { sample_id: binding.sampleId } : {}),
        ...(binding.itemId ? { item_id: binding.itemId } : {}),
        ...(binding.branchId ? { branch_id: binding.branchId } : {}),
        ...(binding.fieldId ? { field_id: binding.fieldId } : {}),
        ...(binding.modeId ? { mode_id: binding.modeId } : {}),
        ...(binding.label ? { label: binding.label } : {}),
      };
    case "analytical_model":
      return {
        kind: "analytical_model",
        model_instance_id: binding.modelInstanceId,
        model_revision: binding.modelRevision,
        ...(binding.role ? { role: binding.role } : {}),
        ...(binding.quantityId ? { quantity_id: binding.quantityId } : {}),
        ...(binding.branchId ? { branch_id: binding.branchId } : {}),
        ...(binding.modeId ? { mode_id: binding.modeId } : {}),
        ...(binding.sampleId ? { sample_id: binding.sampleId } : {}),
        ...(binding.itemId ? { item_id: binding.itemId } : {}),
        ...(binding.label ? { label: binding.label } : {}),
      };
    case "imported_reference":
      return {
        kind: "imported_reference",
        reference_id: binding.referenceId,
        file_name: binding.fileName,
        ...(binding.role ? { role: binding.role } : {}),
        ...(binding.sampleId ? { sample_id: binding.sampleId } : {}),
        ...(binding.itemId ? { item_id: binding.itemId } : {}),
        ...(binding.branchId ? { branch_id: binding.branchId } : {}),
        ...(binding.modeId ? { mode_id: binding.modeId } : {}),
        ...(binding.label ? { label: binding.label } : {}),
      };
  }
}

function wireAnalyticalRefFromBinding(ref: AnalyticalReferenceBinding): AnalyticalReferenceBindingDto {
  return {
    reference_id: ref.referenceId,
    binding_mode: ref.bindingMode,
    ...(ref.role ? { role: ref.role } : {}),
    ...(ref.quantityKind ? { quantity_id: ref.quantityKind } : {}),
    ...(ref.bindingMode === "link" && ref.targetModelInstanceId
      ? { target_model_instance_id: ref.targetModelInstanceId }
      : {}),
    ...(ref.branchId ? { branch_id: ref.branchId } : {}),
    ...(ref.modeId ? { mode_id: ref.modeId } : {}),
    ...(ref.sampleId ? { sample_id: ref.sampleId } : {}),
    ...(ref.itemId ? { item_id: ref.itemId } : {}),
    ...(ref.bindingMode === "copy" && ref.copiedConfig ? { copied_config: ref.copiedConfig } : {}),
    ...(ref.bindingMode === "pin" && ref.pinnedSnapshot
      ? { pinned_snapshot: ref.pinnedSnapshot }
      : {}),
    presentation: {
      visible: ref.presentation.visible,
      ...(ref.presentation.colorToken ? { color_token: ref.presentation.colorToken } : {}),
      ...(ref.presentation.lineStyle ? { line_style: ref.presentation.lineStyle } : {}),
    },
  };
}

/**
 * Serializes `AnalyzeWorkspaceState` into `SavedAnalysisRecord[]` without fabricating
 * fake `sourceId` values for sourceless folders, analytical models, or multi-input instances
 * (spec 36 §8).
 */
export function serializeAnalyzeWorkspaceToRecords(
  state: AnalyzeWorkspaceState,
  timestampIso = new Date().toISOString(),
): SerializedWorkspaceRecords {
  const records: SavedAnalysisRecord[] = [];

  for (const folder of state.folders) {
    records.push({
      recordId: `folder:${folder.folderId}`,
      kind: "postprocess-recipe",
      sourceId: "",
      moduleId: "analysis.workspace",
      label: folder.label,
      schemaVersion: ANALYZE_WORKSPACE_FOLDER_SCHEMA_V2,
      updatedAtIso: timestampIso,
      payload: {
        record_role: "analysis_folder",
        node_kind: "analysis.workspace.folder",
        ...(folder.parentFolderId ? { folder_id: folder.parentFolderId } : {}),
        sort_order: folder.sortOrder,
        folder,
      },
    });
  }

  for (const model of state.analyticalModels) {
    const persistedModelPayload =
      model.recordCompatibility?.status === "blocked_read_only" &&
      model.preservedOriginalRecord
        ? { ...model.preservedOriginalRecord }
        : {
            ...model,
            // Active in-flight attempt is transient runtime state, never persisted.
            activeAttempt: null,
          };
    records.push({
      recordId: `amodel:${model.modelInstanceId}`,
      kind: "reference-overlay",
      sourceId: "",
      moduleId: "analysis.analytical-model",
      label: model.label,
      schemaVersion: ANALYZE_WORKSPACE_MODEL_SCHEMA_V2,
      updatedAtIso: model.updatedAtIso,
      payload: {
        record_role: "analytical_model_instance",
        node_kind: "analysis.analytical-model.instance",
        ...(model.folderId ? { folder_id: model.folderId } : {}),
        sort_order: model.sortOrder,
        analyticalModel: persistedModelPayload,
      },
    });
  }

  for (const instance of state.instances) {
    const persistedInstance: AnalysisInstance = {
      ...instance,
      // Active in-flight attempt is transient runtime state, never persisted.
      activeAttempt: null,
    };
    const isSingleSource =
      instance.sourceId !== null &&
      instance.inputBindings.length <= 1 &&
      instance.inputBindings.every((b) => b.kind === "source_dataset");

    records.push({
      recordId: `instance:${instance.instanceId}`,
      kind: "postprocess-recipe",
      sourceId: isSingleSource ? instance.sourceId ?? "" : "",
      moduleId: instance.moduleId,
      label: instance.label,
      schemaVersion: ANALYZE_WORKSPACE_INSTANCE_SCHEMA_V2,
      updatedAtIso: instance.updatedAtIso,
      payload: {
        record_role: "analysis_instance",
        node_kind: `${instance.moduleId}.instance`,
        ...(instance.folderId ? { folder_id: instance.folderId } : {}),
        sort_order: instance.sortOrder,
        ...(instance.sourceId === null ? { sourceless: true } : {}),
        input_refs: instance.inputBindings.map(bindingToWireInputRef),
        analytical_refs: instance.analyticalRefs.map(wireAnalyticalRefFromBinding),
        instance: persistedInstance,
      },
    });
  }

  return { records };
}

/**
 * Serializes `AnalyzeWorkspaceState` directly to a v2 `.fullmag-analysis.json` sidecar document,
 * preserving IDs, roles, source registry, and Carbon #2 selection identities without fabricating
 * `source_id` on sourceless entities.
 */
export function serializeAnalyzeWorkspaceToSidecarDocument(
  state: AnalyzeWorkspaceState,
  options: {
    readonly documentId?: string;
    readonly expectedRevision?: number;
    readonly timestampIso?: string;
  } = {},
): AnalysisSidecarDocument {
  const ts = options.timestampIso ?? new Date().toISOString();
  const sources: AnalysisSidecarSourceEntry[] = state.sources.map((src) => ({
    source_id: src.id,
    kind: src.kind,
    label: src.label,
    ...(src.kind === "active-study" || src.kind === "saved-run" ? { run_id: src.runId } : {}),
    ...(src.kind === "active-study" && src.stageId ? { stage_id: src.stageId } : {}),
    ...(src.kind === "saved-run" && src.folderPath
      ? { path: src.folderPath }
      : src.kind === "folder-batch"
        ? { path: src.rootPath }
        : src.kind === "standalone-file"
          ? { path: src.path }
          : {}),
    ...(state.sourceRevisions[src.id] ? { dataset_revision: state.sourceRevisions[src.id] } : {}),
  }));

  const dtoRecords: SavedAnalysisRecordDto[] = [];

  const validFolderIds = new Set(state.folders.map((f) => f.folderId));
  const validModelIds = new Set(state.analyticalModels.map((m) => m.modelInstanceId));
  const validInstanceIds = new Set(state.instances.map((i) => i.instanceId));

  for (const folder of state.folders) {
    dtoRecords.push({
      record_id: folder.folderId,
      kind: "postprocess-recipe",
      module_id: "analysis.workspace",
      label: folder.label.trim() || folder.folderId,
      schema_version: ANALYZE_WORKSPACE_FOLDER_SCHEMA_V2,
      record_role: "analysis_folder",
      ...(folder.parentFolderId && validFolderIds.has(folder.parentFolderId)
        ? { folder_id: folder.parentFolderId }
        : {}),
      sort_order: folder.sortOrder,
      payload: { folder },
      updated_at_iso: ts,
    });
  }

  for (const model of state.analyticalModels) {
    const persistedModelPayload =
      model.recordCompatibility?.status === "blocked_read_only" &&
      model.preservedOriginalRecord
        ? { ...model.preservedOriginalRecord }
        : { ...model, activeAttempt: null };
    dtoRecords.push({
      record_id: model.modelInstanceId,
      kind: "reference-overlay",
      module_id: "analysis.analytical-model",
      label: model.label.trim() || model.modelInstanceId,
      schema_version: ANALYZE_WORKSPACE_MODEL_SCHEMA_V2,
      record_role: "analytical_model_instance",
      ...(model.folderId && validFolderIds.has(model.folderId)
        ? { folder_id: model.folderId }
        : {}),
      sort_order: model.sortOrder,
      payload: { analyticalModel: persistedModelPayload },
      updated_at_iso: model.updatedAtIso || ts,
    });
  }

  for (const instance of state.instances) {
    // Spec 36 §8: top-level wire `input_refs` carries confirmed, valid references;
    // draft references to uncomputed parents remain preserved in `payload.instance.inputBindings`.
    const confirmedWireInputRefs = instance.inputBindings
      .filter((binding) => {
        switch (binding.kind) {
          case "source_dataset":
            return (
              binding.runId.trim().length > 0 &&
              binding.datasetId.trim().length > 0 &&
              binding.datasetRevision.trim().length > 0
            );
          case "instance_output":
            return (
              binding.instanceId.trim().length > 0 &&
              binding.instanceId !== instance.instanceId &&
              validInstanceIds.has(binding.instanceId) &&
              binding.outputId.trim().length > 0 &&
              binding.outputRevision.trim().length > 0
            );
          case "analytical_model":
            return (
              binding.modelInstanceId.trim().length > 0 &&
              validModelIds.has(binding.modelInstanceId) &&
              binding.modelRevision.trim().length > 0
            );
          case "imported_reference":
            return binding.referenceId.trim().length > 0 && binding.fileName.trim().length > 0;
        }
      })
      .map(bindingToWireInputRef);

    const confirmedWireAnalyticalRefs = instance.analyticalRefs
      .filter((ref) => {
        if (!ref.referenceId.trim()) return false;
        if (ref.bindingMode === "link") {
          return Boolean(ref.targetModelInstanceId && validModelIds.has(ref.targetModelInstanceId));
        }
        if (ref.bindingMode === "copy") {
          return Boolean(ref.copiedConfig);
        }
        if (ref.bindingMode === "pin") {
          return Boolean(ref.pinnedSnapshot);
        }
        return false;
      })
      .map(wireAnalyticalRefFromBinding);

    dtoRecords.push({
      record_id: instance.instanceId,
      kind: "postprocess-recipe",
      module_id: instance.moduleId,
      label: instance.label.trim() || instance.instanceId,
      schema_version: ANALYZE_WORKSPACE_INSTANCE_SCHEMA_V2,
      record_role: "analysis_instance",
      ...(instance.folderId && validFolderIds.has(instance.folderId)
        ? { folder_id: instance.folderId }
        : {}),
      sort_order: instance.sortOrder,
      ...(confirmedWireInputRefs.length > 0 ? { input_refs: confirmedWireInputRefs } : {}),
      ...(confirmedWireAnalyticalRefs.length > 0
        ? { analytical_refs: confirmedWireAnalyticalRefs }
        : {}),
      payload: { instance: { ...instance, activeAttempt: null } },
      updated_at_iso: instance.updatedAtIso || ts,
    });
  }

  return {
    schema_version: "2",
    ...(options.documentId ? { document_id: options.documentId } : {}),
    ...(options.expectedRevision !== undefined
      ? { expected_revision: options.expectedRevision }
      : {}),
    sources,
    records: dtoRecords,
  };
}

export interface DeserializedWorkspaceRecords {
  readonly folders: readonly AnalysisFolderNode[];
  readonly analyticalModels: readonly AnalyticalModelInstance[];
  readonly instances: readonly AnalysisInstance[];
  readonly legacyRecords: readonly SavedAnalysisRecord[];
  readonly diagnostics: readonly WorkspaceDeserializationDiagnostic[];
}

function hasConflictingV1V2DataRef(
  dataRef: PostprocessingDataRef | null | undefined,
  inputRefs: readonly AnalysisInputRef[] | undefined,
): string | null {
  if (!dataRef || !inputRefs || inputRefs.length === 0) return null;
  const sourceInputs = inputRefs.filter(
    (item): item is Extract<AnalysisInputRef, { kind: "source_dataset" }> =>
      item.kind === "source_dataset",
  );
  if (sourceInputs.length !== 1 || sourceInputs.length !== inputRefs.length) {
    return "Legacy data_ref cannot coexist with non-single-source v2 input_refs.";
  }
  const primary = sourceInputs[0]!;
  if (
    primary.run_id !== dataRef.run_id ||
    primary.dataset_id !== dataRef.dataset_id ||
    primary.dataset_revision !== dataRef.dataset_revision
  ) {
    return `Legacy data_ref (${dataRef.run_id}/${dataRef.dataset_id}/${dataRef.dataset_revision}) conflicts with input_refs[0] (${primary.run_id}/${primary.dataset_id}/${primary.dataset_revision}).`;
  }
  for (const field of ["sample_id", "item_id", "branch_id", "field_id", "mode_id"] as const) {
    const left = dataRef[field];
    const right = primary[field];
    if (left && right && left !== right) {
      return `Legacy data_ref.${field} ("${left}") conflicts with input_refs[0].${field} ("${right}").`;
    }
  }
  return null;
}

export function deserializeAnalyzeWorkspaceRecords(
  records: readonly SavedAnalysisRecord[],
): DeserializedWorkspaceRecords {
  const folders: AnalysisFolderNode[] = [];
  const analyticalModels: AnalyticalModelInstance[] = [];
  const instances: AnalysisInstance[] = [];
  const legacyRecords: SavedAnalysisRecord[] = [];
  const diagnostics: WorkspaceDeserializationDiagnostic[] = [];

  for (const record of records) {
    const payload = record.payload as Record<string, unknown> | undefined;
    if (!payload) {
      legacyRecords.push(record);
      continue;
    }

    const rawDataRef =
      payload.data_ref && typeof payload.data_ref === "object"
        ? (payload.data_ref as PostprocessingDataRef)
        : null;
    const rawInputRefs = Array.isArray(payload.input_refs)
      ? (payload.input_refs as AnalysisInputRef[])
      : undefined;
    const conflict = hasConflictingV1V2DataRef(rawDataRef, rawInputRefs);
    if (conflict) {
      diagnostics.push({
        recordId: record.recordId,
        code: "conflicting_v1_v2",
        message: conflict,
      });
      legacyRecords.push(record);
      continue;
    }

    if (
      record.schemaVersion === ANALYZE_WORKSPACE_FOLDER_SCHEMA_V2 &&
      payload.folder &&
      typeof payload.folder === "object"
    ) {
      const f = payload.folder as Partial<AnalysisFolderNode>;
      if (typeof f.folderId === "string" && typeof f.label === "string") {
        folders.push({
          folderId: f.folderId,
          label: f.label,
          section: f.section === "analytical-models" ? "analytical-models" : "analyses",
          parentFolderId: typeof f.parentFolderId === "string" ? f.parentFolderId : null,
          sortOrder: typeof f.sortOrder === "number" ? f.sortOrder : folders.length,
          collapsed: Boolean(f.collapsed),
        });
        continue;
      }
    }

    if (
      record.schemaVersion === ANALYZE_WORKSPACE_MODEL_SCHEMA_V2 &&
      payload.analyticalModel &&
      typeof payload.analyticalModel === "object"
    ) {
      const rawModelObj = payload.analyticalModel as Record<string, unknown>;
      const m = payload.analyticalModel as Partial<AnalyticalModelInstance>;
      if (typeof m.modelInstanceId === "string" && typeof m.modelId === "string") {
        const restoredStatus =
          m.status === "running"
            ? m.committedSnapshot || m.committedParams
              ? "stale"
              : "draft"
            : (m.status ?? "draft");
        const contractVersion =
          typeof m.contractVersion === "string"
            ? m.contractVersion
            : typeof (rawModelObj as { contract_version?: unknown }).contract_version === "string"
              ? ((rawModelObj as { contract_version: string }).contract_version)
              : (m.provenance?.contractVersion ?? null);
        const preservedOriginalRecord =
          m.preservedOriginalRecord && typeof m.preservedOriginalRecord === "object"
            ? { ...m.preservedOriginalRecord }
            : (JSON.parse(JSON.stringify(rawModelObj)) as Record<string, unknown>);
        analyticalModels.push({
          modelInstanceId: m.modelInstanceId,
          modelId: m.modelId,
          modelVersion: typeof m.modelVersion === "string" ? m.modelVersion : "1.0.0",
          contractVersion,
          label: typeof m.label === "string" ? m.label : record.label,
          folderId: typeof m.folderId === "string" ? m.folderId : null,
          sortOrder: typeof m.sortOrder === "number" ? m.sortOrder : analyticalModels.length,
          formulationId: typeof m.formulationId === "string" ? m.formulationId : "",
          enabledEffects: Array.isArray(m.enabledEffects) ? [...m.enabledEffects] : [],
          draftParams:
            m.draftParams && typeof m.draftParams === "object"
              ? { ...(m.draftParams as Record<string, number>) }
              : {},
          committedParams:
            m.committedParams && typeof m.committedParams === "object"
              ? { ...(m.committedParams as Record<string, number>) }
              : null,
          committedSnapshot: m.committedSnapshot ?? null,
          activeAttempt: null,
          executionMode:
            m.executionMode === "fit" || m.executionMode === "validate"
              ? m.executionMode
              : "evaluate",
          fitParameterModes:
            m.fitParameterModes && typeof m.fitParameterModes === "object"
              ? { ...m.fitParameterModes }
              : {},
          samplingSpec:
            m.samplingSpec && typeof m.samplingSpec === "object"
              ? { ...m.samplingSpec }
              : {},
          computeRevision: typeof m.computeRevision === "number" ? m.computeRevision : 0,
          // Restored records preserve their persisted resultDatasetId & status without auto-computing.
          status: restoredStatus,
          staleReason: typeof m.staleReason === "string" ? m.staleReason : null,
          resultDatasetId:
            typeof m.resultDatasetId === "string" ? m.resultDatasetId : null,
          provenance: m.provenance ?? null,
          recordCompatibility: m.recordCompatibility ?? null,
          preservedOriginalRecord,
          customLibraryId: m.customLibraryId ?? null,
          presetId: m.presetId ?? null,
          presentation: m.presentation ?? { visible: true },
          lastError: null,
          createdAtIso: typeof m.createdAtIso === "string" ? m.createdAtIso : record.updatedAtIso,
          updatedAtIso: typeof m.updatedAtIso === "string" ? m.updatedAtIso : record.updatedAtIso,
        });
        continue;
      }
    }

    if (
      record.schemaVersion === ANALYZE_WORKSPACE_INSTANCE_SCHEMA_V2 &&
      payload.instance &&
      typeof payload.instance === "object"
    ) {
      const inst = payload.instance as Partial<AnalysisInstance>;
      if (typeof inst.instanceId === "string" && typeof inst.moduleId === "string") {
        const restoredStatus =
          inst.status === "running"
            ? inst.committedSnapshot || inst.committedParams
              ? "stale"
              : "draft"
            : (inst.status ?? "draft");
        instances.push({
          instanceId: inst.instanceId,
          moduleId: inst.moduleId as AnalyzeModuleId,
          label: typeof inst.label === "string" ? inst.label : record.label,
          folderId: typeof inst.folderId === "string" ? inst.folderId : null,
          sortOrder: typeof inst.sortOrder === "number" ? inst.sortOrder : instances.length,
          sourceId: typeof inst.sourceId === "string" && inst.sourceId.trim().length > 0 ? inst.sourceId : null,
          sourceRevision: typeof inst.sourceRevision === "string" ? inst.sourceRevision : null,
          inputBindings: Array.isArray(inst.inputBindings) ? [...inst.inputBindings] : [],
          targetScope: inst.targetScope ?? ENTIRE_DOMAIN_TARGET_SCOPE,
          draftParams:
            inst.draftParams && typeof inst.draftParams === "object"
              ? { ...inst.draftParams }
              : {},
          committedParams:
            inst.committedParams && typeof inst.committedParams === "object"
              ? { ...inst.committedParams }
              : null,
          committedSnapshot: inst.committedSnapshot ?? null,
          activeAttempt: null,
          computeRevision: typeof inst.computeRevision === "number" ? inst.computeRevision : 0,
          // Preserves persisted resultDatasetId & views without triggering any automatic Compute.
          status: restoredStatus,
          staleReason: typeof inst.staleReason === "string" ? inst.staleReason : null,
          resultDatasetId:
            typeof inst.resultDatasetId === "string" ? inst.resultDatasetId : null,
          resultRevision: typeof inst.resultRevision === "number" ? inst.resultRevision : 0,
          views: Array.isArray(inst.views) ? [...inst.views] : [],
          activeViewId: typeof inst.activeViewId === "string" ? inst.activeViewId : null,
          analyticalRefs: Array.isArray(inst.analyticalRefs) ? [...inst.analyticalRefs] : [],
          presentation: inst.presentation ?? {},
          lastError: null,
          createdAtIso:
            typeof inst.createdAtIso === "string" ? inst.createdAtIso : record.updatedAtIso,
          updatedAtIso:
            typeof inst.updatedAtIso === "string" ? inst.updatedAtIso : record.updatedAtIso,
        });
        continue;
      }
    }

    legacyRecords.push(record);
  }

  return { folders, analyticalModels, instances, legacyRecords, diagnostics };
}

export interface LegacyV1MigrationPreview {
  readonly migratedInstances: readonly AnalysisInstance[];
  readonly skippedDuplicates: readonly string[];
  readonly readOnlyOriginals: readonly SavedAnalysisRecord[];
  readonly diagnostics: readonly WorkspaceDeserializationDiagnostic[];
}

function mapLegacyPostprocessOperationToModuleId(
  record: SavedAnalysisRecord,
): AnalyzeModuleId | null {
  if (record.moduleId !== "analysis.postprocess") {
    return record.moduleId;
  }
  const op = record.payload.operation;
  if (op === "temporal_fft") return "analysis.fft-spectrum";
  if (op === "dispersion_1d" || op === "dispersion_3d") return "analysis.space-time-fft";
  if (op === "stft") return "analysis.stft";
  if (op === "core_tracking") return "analysis.core-tracking";
  return null;
}

/**
 * Non-destructive in-memory preview converting legacy v1 records into v2 `AnalysisInstance`
 * drafts without mutating originals or fabricating unconfirmed revisions (spec 36 §8).
 * Re-importing the same legacy records is idempotent (existing IDs are skipped cleanly).
 */
export function previewLegacyV1Migration(
  legacyRecords: readonly SavedAnalysisRecord[],
  existingInstanceIds: ReadonlySet<string> = new Set(),
): LegacyV1MigrationPreview {
  const migratedInstances: AnalysisInstance[] = [];
  const skippedDuplicates: string[] = [];
  const readOnlyOriginals: SavedAnalysisRecord[] = [];
  const diagnostics: WorkspaceDeserializationDiagnostic[] = [];
  const seen = new Set<string>(existingInstanceIds);

  for (const record of legacyRecords) {
    if (seen.has(record.recordId)) {
      skippedDuplicates.push(record.recordId);
      continue;
    }

    const rawDataRef =
      record.payload.data_ref && typeof record.payload.data_ref === "object"
        ? (record.payload.data_ref as PostprocessingDataRef)
        : null;
    const rawInputRefs = Array.isArray(record.payload.input_refs)
      ? (record.payload.input_refs as AnalysisInputRef[])
      : undefined;
    const conflict = hasConflictingV1V2DataRef(rawDataRef, rawInputRefs);
    if (conflict) {
      readOnlyOriginals.push(record);
      diagnostics.push({
        recordId: record.recordId,
        code: "conflicting_v1_v2",
        message: conflict,
      });
      continue;
    }

    const mappedModuleId = mapLegacyPostprocessOperationToModuleId(record);
    if (!mappedModuleId) {
      readOnlyOriginals.push(record);
      diagnostics.push({
        recordId: record.recordId,
        code: "unknown_module_readonly",
        message: `Legacy record "${record.recordId}" uses an unrecognized operation/module and is kept read-only.`,
      });
      continue;
    }

    const inputBindings: AnalysisInputBinding[] = [];
    let confirmedRevision: string | null = null;
    if (
      rawDataRef &&
      rawDataRef.run_id &&
      rawDataRef.dataset_id &&
      rawDataRef.dataset_revision &&
      rawDataRef.dataset_revision !== "1"
    ) {
      confirmedRevision = rawDataRef.dataset_revision;
      inputBindings.push({
        kind: "source_dataset",
        runId: rawDataRef.run_id,
        datasetId: rawDataRef.dataset_id,
        datasetRevision: rawDataRef.dataset_revision,
        ...(record.sourceId ? { sourceId: record.sourceId } : {}),
        ...(rawDataRef.sample_id ? { sampleId: rawDataRef.sample_id } : {}),
        ...(rawDataRef.item_id ? { itemId: rawDataRef.item_id } : {}),
        ...(rawDataRef.branch_id ? { branchId: rawDataRef.branch_id } : {}),
        ...(rawDataRef.field_id ? { fieldId: rawDataRef.field_id } : {}),
        ...(rawDataRef.mode_id ? { modeId: rawDataRef.mode_id } : {}),
      });
    } else {
      // Spec 36 §8: bare `source_id` or unconfirmed default revision `"1"` remains an unbound draft for verification.
      diagnostics.push({
        recordId: record.recordId,
        code: "unconfirmed_legacy_revision",
        message: `Legacy record "${record.recordId}" lacks a confirmed dataset revision; restored as an unbound draft requiring verification.`,
      });
    }

    seen.add(record.recordId);
    migratedInstances.push({
      instanceId: record.recordId,
      moduleId: mappedModuleId,
      label: record.label,
      folderId: null,
      sortOrder: migratedInstances.length,
      sourceId: record.sourceId && record.sourceId.trim().length > 0 ? record.sourceId : null,
      sourceRevision: confirmedRevision,
      inputBindings,
      targetScope: ENTIRE_DOMAIN_TARGET_SCOPE,
      draftParams: { ...record.payload },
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
      createdAtIso: record.updatedAtIso,
      updatedAtIso: record.updatedAtIso,
    });
  }

  return {
    migratedInstances,
    skippedDuplicates,
    readOnlyOriginals,
    diagnostics,
  };
}

function inferTrajectoryFormatFromPath(path: string): TrajectoryFormat {
  const lower = path.toLowerCase();
  if (lower.endsWith(".h5") || lower.endsWith(".hdf5")) return "hdf5";
  if (lower.endsWith(".zarr.zip")) return "zarr_zip";
  return "zarr_v3";
}

function sidecarEntryToAnalysisSource(entry: AnalysisSidecarSourceEntry): AnalysisSource {
  switch (entry.kind) {
    case "active-study":
      return {
        kind: "active-study",
        id: entry.source_id,
        sessionId: "restored",
        runId: entry.run_id ?? entry.source_id,
        ...(entry.stage_id ? { stageId: entry.stage_id } : {}),
        status: "completed",
        label: entry.label,
      };
    case "folder-batch":
      return {
        kind: "folder-batch",
        id: entry.source_id,
        rootPath: entry.path ?? "",
        label: entry.label,
        memberPaths: [],
        discoveryRevision: 0,
      };
    case "standalone-file":
      return {
        kind: "standalone-file",
        id: entry.source_id,
        path: entry.path ?? "",
        format: inferTrajectoryFormatFromPath(entry.path ?? ""),
        label: entry.label,
      };
    case "saved-run":
    default:
      return {
        kind: "saved-run",
        id: entry.source_id,
        runId: entry.run_id ?? entry.source_id,
        ...(entry.path ? { folderPath: entry.path } : {}),
        label: entry.label,
      };
  }
}

export interface DeserializedSidecarWorkspaceDocument extends DeserializedWorkspaceRecords {
  readonly documentId: string | null;
  readonly revision: number;
  readonly schemaVersion: string;
  readonly sources: readonly AnalysisSource[];
  readonly sourceRevisions: Readonly<Record<string, string>>;
}

/**
 * Losslessly deserializes a v2 (or v1) `.fullmag-analysis.json` sidecar document
 * into workspace sources, source revisions, folders, analytical models, and instances
 * without issuing any Compute or Evaluate requests.
 */
export function deserializeAnalyzeWorkspaceSidecarDocument(
  document: AnalysisSidecarDocument,
): DeserializedSidecarWorkspaceDocument {
  const sources: AnalysisSource[] = [];
  const sourceRevisions: Record<string, string> = {};
  for (const entry of document.sources ?? []) {
    sources.push(sidecarEntryToAnalysisSource(entry));
    if (entry.dataset_revision) {
      sourceRevisions[entry.source_id] = entry.dataset_revision;
    }
  }

  const convertedRecords: SavedAnalysisRecord[] = [];
  const conversionDiagnostics: WorkspaceDeserializationDiagnostic[] = [];
  for (const dto of document.records ?? []) {
    try {
      convertedRecords.push(dtoToSavedRecord(dto));
    } catch (error) {
      conversionDiagnostics.push({
        recordId: dto.record_id,
        code: "conflicting_v1_v2",
        message: error instanceof Error ? error.message : String(error),
      });
    }
  }

  const deserialized = deserializeAnalyzeWorkspaceRecords(convertedRecords);
  return {
    documentId: document.document_id ?? null,
    revision: document.revision ?? 0,
    schemaVersion: document.schema_version,
    sources,
    sourceRevisions,
    folders: deserialized.folders,
    analyticalModels: deserialized.analyticalModels,
    instances: deserialized.instances,
    legacyRecords: deserialized.legacyRecords,
    diagnostics: [...conversionDiagnostics, ...deserialized.diagnostics],
  };
}

export interface DirectSidecarClientLike {
  readonly getAnalysisSidecar: (
    folderPath: string,
    options?: { readonly signal?: AbortSignal },
  ) => Promise<AnalysisSidecarDocument>;
  readonly putAnalysisSidecar: (
    folderPath: string,
    document: AnalysisSidecarDocument,
    options?: { readonly signal?: AbortSignal },
  ) => Promise<AnalysisSidecarDocument>;
}

export type AnalyzeSidecarApiLike =
  | ControlRoomApiTargetLike
  | TrajectoryPostprocessingClient
  | DirectSidecarClientLike;

function isDirectSidecarClient(
  api: AnalyzeSidecarApiLike,
): api is DirectSidecarClientLike | TrajectoryPostprocessingClient {
  return (
    typeof (api as Partial<DirectSidecarClientLike>).getAnalysisSidecar === "function" &&
    typeof (api as Partial<DirectSidecarClientLike>).putAnalysisSidecar === "function"
  );
}

function isHttpStatus(error: unknown, expectedStatus: number): boolean {
  if (error instanceof ControlRoomApiError) {
    return error.status === expectedStatus;
  }
  if (error && typeof error === "object" && "status" in error) {
    return Number((error as { status?: unknown }).status) === expectedStatus;
  }
  return false;
}

export interface SaveAnalyzeWorkspaceSidecarOptions {
  readonly documentId?: string;
  readonly expectedRevision?: number;
  readonly timestampIso?: string;
  readonly signal?: AbortSignal;
}

export interface SaveAnalyzeWorkspaceSidecarResult {
  readonly document: AnalysisSidecarDocument;
  readonly documentId: string | null;
  readonly revision: number;
}

/**
 * Persists `AnalyzeWorkspaceState` to `<folderPath>/.fullmag-analysis.json` (schema v2)
 * via `PUT /v2/analysis/persistence/sidecar`, preserving optimistic `expectedRevision`,
 * stable IDs, roles, `input_refs`, `analytical_refs`, and SI parameters.
 */
export async function saveAnalyzeWorkspaceToSidecar(
  api: AnalyzeSidecarApiLike,
  folderPath: string,
  state: AnalyzeWorkspaceState,
  expectedRevisionOrOptions?: number | SaveAnalyzeWorkspaceSidecarOptions,
): Promise<SaveAnalyzeWorkspaceSidecarResult> {
  const options: SaveAnalyzeWorkspaceSidecarOptions =
    typeof expectedRevisionOrOptions === "number"
      ? { expectedRevision: expectedRevisionOrOptions }
      : (expectedRevisionOrOptions ?? {});

  const document = serializeAnalyzeWorkspaceToSidecarDocument(state, {
    documentId: options.documentId,
    expectedRevision: options.expectedRevision,
    timestampIso: options.timestampIso,
  });

  const saved = isDirectSidecarClient(api)
    ? await api.putAnalysisSidecar(folderPath, document, { signal: options.signal })
    : await putAnalysisSidecar(
        folderPath,
        document,
        { api, sessionless: true },
        { signal: options.signal },
      );

  return {
    document: saved,
    documentId: saved.document_id ?? document.document_id ?? null,
    revision: saved.revision ?? (options.expectedRevision ?? 0) + 1,
  };
}

export interface LoadAnalyzeWorkspaceSidecarResult extends DeserializedSidecarWorkspaceDocument {
  readonly found: boolean;
}

/**
 * Loads `<folderPath>/.fullmag-analysis.json` via `GET /v2/analysis/persistence/sidecar`
 * with **zero Compute/Evaluate calls**. Returns `found: false` cleanly when no sidecar
 * exists yet (`404`), while surfacing real permission/conflict/corruption errors.
 */
export async function loadAnalyzeWorkspaceFromSidecar(
  api: AnalyzeSidecarApiLike,
  folderPath: string,
  options: { readonly signal?: AbortSignal } = {},
): Promise<LoadAnalyzeWorkspaceSidecarResult> {
  try {
    const doc = isDirectSidecarClient(api)
      ? await api.getAnalysisSidecar(folderPath, { signal: options.signal })
      : await getAnalysisSidecar(
          folderPath,
          { api, sessionless: true },
          { signal: options.signal },
        );

    return {
      found: true,
      ...deserializeAnalyzeWorkspaceSidecarDocument(doc),
    };
  } catch (error) {
    if (isHttpStatus(error, 404)) {
      return {
        found: false,
        documentId: null,
        revision: 0,
        schemaVersion: "2",
        sources: [],
        sourceRevisions: {},
        folders: [],
        analyticalModels: [],
        instances: [],
        legacyRecords: [],
        diagnostics: [],
      };
    }
    throw error;
  }
}

export type AnalyzeSceneDefinitionsApiLike =
  | PostprocessingDefinitionsCrudLike
  | {
      readonly analysis?: {
        readonly postprocessing?: {
          readonly definitions?: PostprocessingDefinitionsCrudLike;
        };
      };
    };

function resolveSceneDefinitionsCrud(
  apiOrCrud: AnalyzeSceneDefinitionsApiLike,
): PostprocessingDefinitionsCrudLike {
  if (typeof (apiOrCrud as Partial<PostprocessingDefinitionsCrudLike>).list === "function") {
    return apiOrCrud as PostprocessingDefinitionsCrudLike;
  }
  const nested = (
    apiOrCrud as {
      readonly analysis?: {
        readonly postprocessing?: {
          readonly definitions?: PostprocessingDefinitionsCrudLike;
        };
      };
    }
  ).analysis?.postprocessing?.definitions;
  if (!nested) {
    throw new Error("Scene postprocessing definitions CRUD client is not available.");
  }
  return nested;
}

export interface LoadAnalyzeWorkspaceSceneResult extends DeserializedWorkspaceRecords {
  readonly found: boolean;
  readonly sceneRevision: number;
}

/**
 * Loads v2 `AnalyzeWorkspaceState` records from the live scene's postprocessing definitions
 * (`GET /v2/sessions/current/analysis/postprocessing/definitions`) with **zero Compute calls**.
 */
export async function loadAnalyzeWorkspaceFromScene(
  apiOrCrud: AnalyzeSceneDefinitionsApiLike,
  options: { readonly fallbackSourceId?: string; readonly signal?: AbortSignal } = {},
): Promise<LoadAnalyzeWorkspaceSceneResult> {
  const crud = resolveSceneDefinitionsCrud(apiOrCrud);
  const collection = await crud.list({ signal: options.signal });
  const definitions = collection.definitions ?? [];
  const fallbackSourceId = options.fallbackSourceId ?? "";

  const records: SavedAnalysisRecord[] = [];
  const diagnostics: WorkspaceDeserializationDiagnostic[] = [];
  for (const def of definitions) {
    try {
      records.push(definitionToSavedRecord(def, fallbackSourceId));
    } catch (error) {
      diagnostics.push({
        recordId: def.definition_id,
        code: "conflicting_v1_v2",
        message: error instanceof Error ? error.message : String(error),
      });
    }
  }

  const deserialized = deserializeAnalyzeWorkspaceRecords(records);
  return {
    found:
      deserialized.folders.length > 0 ||
      deserialized.analyticalModels.length > 0 ||
      deserialized.instances.length > 0,
    sceneRevision: collection.scene_revision,
    folders: deserialized.folders,
    analyticalModels: deserialized.analyticalModels,
    instances: deserialized.instances,
    legacyRecords: deserialized.legacyRecords,
    diagnostics: [...diagnostics, ...deserialized.diagnostics],
  };
}

export interface SaveAnalyzeWorkspaceSceneResult {
  readonly sceneRevision: number;
  readonly savedCount: number;
  readonly deletedCount: number;
}

const DEFAULT_SCENE_FALLBACK_SOURCE: AnalysisSource = {
  kind: "active-study",
  id: "active-study:current",
  sessionId: "current",
  runId: "current",
  status: "completed",
  label: "Active Study",
};

/**
 * Persists `AnalyzeWorkspaceState` into the active scene's postprocessing definitions
 * (`POST`/`PATCH`/`DELETE /v2/sessions/current/analysis/postprocessing/definitions`),
 * preserving exact entity IDs (`folderId`, `modelInstanceId`, `instanceId`), ordering
 * parents before dependents, and advancing `expected_scene_revision` atomically per step.
 */
export async function saveAnalyzeWorkspaceToScene(
  apiOrCrud: AnalyzeSceneDefinitionsApiLike,
  state: AnalyzeWorkspaceState,
  options: {
    readonly fallbackSource?: AnalysisSource;
    readonly deleteRemovedWorkspaceRecords?: boolean;
    readonly timestampIso?: string;
    readonly signal?: AbortSignal;
  } = {},
): Promise<SaveAnalyzeWorkspaceSceneResult> {
  const crud = resolveSceneDefinitionsCrud(apiOrCrud);
  const current = await crud.list({ signal: options.signal });
  let sceneRevision = current.scene_revision;

  const existingById = new Map(
    (current.definitions ?? []).map((def) => [def.definition_id, def]),
  );

  // Serialize using exact entity IDs (folderId, modelInstanceId, instanceId) and order
  // parent folders before child folders and producer instances before consumers so
  // server-side scene referential-integrity checks always succeed on create.
  const orderedFolders = [...state.folders].sort((a, b) => {
    const depthOf = (id: string | null): number => {
      let depth = 0;
      let cur = id;
      const seen = new Set<string>();
      while (cur && !seen.has(cur)) {
        seen.add(cur);
        const parent = state.folders.find((f) => f.folderId === cur)?.parentFolderId ?? null;
        if (!parent) break;
        depth += 1;
        cur = parent;
      }
      return depth;
    };
    return depthOf(a.folderId) - depthOf(b.folderId) || a.sortOrder - b.sortOrder;
  });
  const orderedInstances: AnalysisInstance[] = [];
  const emittedInstanceIds = new Set<string>();
  const pendingInstances = [...state.instances];
  for (let pass = 0; pass <= state.instances.length && pendingInstances.length > 0; pass += 1) {
    let progressed = false;
    for (let i = 0; i < pendingInstances.length; ) {
      const candidate = pendingInstances[i]!;
      const upstreamReady = candidate.inputBindings.every(
        (b) =>
          b.kind !== "instance_output" ||
          b.instanceId === candidate.instanceId ||
          emittedInstanceIds.has(b.instanceId) ||
          !state.instances.some((inst) => inst.instanceId === b.instanceId),
      );
      if (upstreamReady) {
        orderedInstances.push(candidate);
        emittedInstanceIds.add(candidate.instanceId);
        pendingInstances.splice(i, 1);
        progressed = true;
      } else {
        i += 1;
      }
    }
    if (!progressed) break;
  }
  for (const remaining of pendingInstances) {
    orderedInstances.push(remaining);
  }

  const sidecarDoc = serializeAnalyzeWorkspaceToSidecarDocument(
    {
      ...state,
      folders: orderedFolders,
      instances: orderedInstances,
    },
    {
      timestampIso: options.timestampIso,
    },
  );
  const targetRecords: SavedAnalysisRecord[] = sidecarDoc.records.map(dtoToSavedRecord);
  const targetIds = new Set(targetRecords.map((r) => r.recordId));
  const fallbackSource = options.fallbackSource ?? state.sources[0] ?? DEFAULT_SCENE_FALLBACK_SOURCE;

  let savedCount = 0;
  for (const record of targetRecords) {
    const definition = savedRecordToDefinition(fallbackSource, record);
    if (existingById.has(definition.definition_id)) {
      const res = await crud.patch(
        definition.definition_id,
        { definition, expected_scene_revision: sceneRevision },
        { signal: options.signal },
      );
      sceneRevision = res.scene_revision;
    } else {
      const res = await crud.create(
        { definition, expected_scene_revision: sceneRevision },
        { signal: options.signal },
      );
      sceneRevision = res.scene_revision;
    }
    savedCount += 1;
  }

  let deletedCount = 0;
  if (options.deleteRemovedWorkspaceRecords !== false) {
    // Delete removed v2 workspace definitions in reverse role order (instances -> models -> folders)
    // so server-side referential integrity never blocks cleanup of removed folders/models.
    const removable = (current.definitions ?? [])
      .filter(
        (def) =>
          !targetIds.has(def.definition_id) &&
          (def.definition_schema === ANALYZE_WORKSPACE_INSTANCE_SCHEMA_V2 ||
            def.definition_schema === ANALYZE_WORKSPACE_MODEL_SCHEMA_V2 ||
            def.definition_schema === ANALYZE_WORKSPACE_FOLDER_SCHEMA_V2),
      )
      .sort((a, b) => {
        const rank = (role: string | null | undefined) =>
          role === "analysis_instance" ? 0 : role === "analytical_model_instance" ? 1 : 2;
        return rank(a.record_role) - rank(b.record_role);
      });

    for (const def of removable) {
      const res = await crud.remove(
        def.definition_id,
        { expected_scene_revision: sceneRevision },
        { signal: options.signal },
      );
      sceneRevision = res.scene_revision;
      deletedCount += 1;
    }
  }

  return {
    sceneRevision,
    savedCount,
    deletedCount,
  };
}
