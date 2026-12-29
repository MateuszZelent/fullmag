import type { AnalyzeModuleId, SavedAnalysisRecord } from "../analysisContextTypes";

import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisFolderNode,
  type AnalysisInstance,
  type AnalyticalModelInstance,
  type AnalyzeWorkspaceState,
} from "./analyzeWorkspaceTypes";

export const ANALYZE_WORKSPACE_INSTANCE_SCHEMA_V2 = "analysis.workspace.instance.v2";
export const ANALYZE_WORKSPACE_MODEL_SCHEMA_V2 = "analysis.workspace.analytical_model.v2";
export const ANALYZE_WORKSPACE_FOLDER_SCHEMA_V2 = "analysis.workspace.folder.v2";

export interface SerializedWorkspaceRecords {
  readonly records: readonly SavedAnalysisRecord[];
}

export function serializeAnalyzeWorkspaceToRecords(
  state: AnalyzeWorkspaceState,
  defaultSourceId = "workspace:analyze",
): SerializedWorkspaceRecords {
  const records: SavedAnalysisRecord[] = [];
  const fallbackSourceId = state.sources[0]?.id ?? defaultSourceId;

  for (const folder of state.folders) {
    records.push({
      recordId: `folder:${folder.folderId}`,
      kind: "postprocess-recipe",
      sourceId: fallbackSourceId,
      moduleId: "analysis.workspace",
      label: folder.label,
      schemaVersion: ANALYZE_WORKSPACE_FOLDER_SCHEMA_V2,
      updatedAtIso: new Date().toISOString(),
      payload: {
        record_role: "analysis_folder",
        node_kind: "analysis.workspace.folder",
        folder,
      },
    });
  }

  for (const model of state.analyticalModels) {
    records.push({
      recordId: `amodel:${model.modelInstanceId}`,
      kind: "reference-overlay",
      sourceId: fallbackSourceId,
      moduleId: "analysis.analytical-model",
      label: model.label,
      schemaVersion: ANALYZE_WORKSPACE_MODEL_SCHEMA_V2,
      updatedAtIso: model.updatedAtIso,
      payload: {
        record_role: "analytical_model_instance",
        node_kind: "analysis.analytical-model.instance",
        folder_id: model.folderId,
        sort_order: model.sortOrder,
        analyticalModel: model,
      },
    });
  }

  for (const instance of state.instances) {
    records.push({
      recordId: `instance:${instance.instanceId}`,
      kind: "postprocess-recipe",
      sourceId: instance.sourceId ?? fallbackSourceId,
      moduleId: instance.moduleId,
      label: instance.label,
      schemaVersion: ANALYZE_WORKSPACE_INSTANCE_SCHEMA_V2,
      updatedAtIso: instance.updatedAtIso,
      payload: {
        record_role: "analysis_instance",
        node_kind: `${instance.moduleId}.instance`,
        folder_id: instance.folderId,
        sort_order: instance.sortOrder,
        ...(instance.sourceId === null ? { sourceless: true } : {}),
        input_refs: instance.inputBindings,
        analytical_refs: instance.analyticalRefs,
        instance,
      },
    });
  }

  return { records };
}

export interface DeserializedWorkspaceRecords {
  readonly folders: readonly AnalysisFolderNode[];
  readonly analyticalModels: readonly AnalyticalModelInstance[];
  readonly instances: readonly AnalysisInstance[];
  readonly legacyRecords: readonly SavedAnalysisRecord[];
}

export function deserializeAnalyzeWorkspaceRecords(
  records: readonly SavedAnalysisRecord[],
): DeserializedWorkspaceRecords {
  const folders: AnalysisFolderNode[] = [];
  const analyticalModels: AnalyticalModelInstance[] = [];
  const instances: AnalysisInstance[] = [];
  const legacyRecords: SavedAnalysisRecord[] = [];

  for (const record of records) {
    const payload = record.payload as Record<string, unknown> | undefined;
    if (!payload) {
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
      const m = payload.analyticalModel as Partial<AnalyticalModelInstance>;
      if (typeof m.modelInstanceId === "string" && typeof m.modelId === "string") {
        analyticalModels.push({
          modelInstanceId: m.modelInstanceId,
          modelId: m.modelId,
          modelVersion: typeof m.modelVersion === "string" ? m.modelVersion : "1.0.0",
          label: typeof m.label === "string" ? m.label : record.label,
          folderId: typeof m.folderId === "string" ? m.folderId : null,
          sortOrder: typeof m.sortOrder === "number" ? m.sortOrder : analyticalModels.length,
          formulationId: typeof m.formulationId === "string" ? m.formulationId : "default",
          enabledEffects: Array.isArray(m.enabledEffects) ? [...m.enabledEffects] : [],
          draftParams:
            m.draftParams && typeof m.draftParams === "object"
              ? { ...(m.draftParams as Record<string, number>) }
              : {},
          committedParams:
            m.committedParams && typeof m.committedParams === "object"
              ? { ...(m.committedParams as Record<string, number>) }
              : null,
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
          status: m.status === "ready" ? "draft" : (m.status ?? "draft"),
          staleReason: null,
          resultDatasetId: null,
          provenance: m.provenance ?? null,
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
        instances.push({
          instanceId: inst.instanceId,
          moduleId: inst.moduleId as AnalyzeModuleId,
          label: typeof inst.label === "string" ? inst.label : record.label,
          folderId: typeof inst.folderId === "string" ? inst.folderId : null,
          sortOrder: typeof inst.sortOrder === "number" ? inst.sortOrder : instances.length,
          sourceId: typeof inst.sourceId === "string" ? inst.sourceId : null,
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
          computeRevision: typeof inst.computeRevision === "number" ? inst.computeRevision : 0,
          // Saved analysis instances restore without auto-running Compute.
          status: inst.status === "ready" ? "draft" : (inst.status ?? "draft"),
          staleReason: null,
          resultDatasetId: null,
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

  return { folders, analyticalModels, instances, legacyRecords };
}
