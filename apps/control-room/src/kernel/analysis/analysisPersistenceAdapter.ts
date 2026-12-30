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

export const ANALYSIS_SIDECAR_SCHEMA_VERSION = "1";
export const WORKSPACE_LOCAL_RECORDS_STORAGE_PREFIX = "fm:analysis-records:v1:";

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
  /** Storage backing `workspace-local` and automatic fallback (defaults to `localStorage` or in-memory). */
  readonly storage?: StorageLike;
  /** Automatically fall back to `workspace-local` on 403/404/405/501 sidecar errors (default `true`). */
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

function dtoToSavedRecord(dto: SavedAnalysisRecordDto): SavedAnalysisRecord {
  return {
    recordId: dto.record_id,
    kind: normalizeRecordKind(dto.kind),
    sourceId: dto.source_id,
    moduleId: dto.module_id as AnalyzeModuleId,
    label: dto.label,
    schemaVersion: dto.schema_version,
    payload: { ...dto.payload },
    updatedAtIso: dto.updated_at_iso,
  };
}

function savedRecordToDto(record: SavedAnalysisRecord): SavedAnalysisRecordDto {
  return {
    record_id: record.recordId,
    kind: record.kind,
    source_id: record.sourceId,
    module_id: record.moduleId,
    label: record.label,
    schema_version: record.schemaVersion,
    payload: { ...record.payload },
    updated_at_iso: record.updatedAtIso,
  };
}

function toWireInputRef(item: unknown): AnalysisInputRef | null {
  if (!item || typeof item !== "object") return null;
  const obj = item as Record<string, unknown>;
  const kind = obj.kind;
  if (kind === "source_dataset") {
    const runId = (obj.run_id ?? obj.runId) as string | undefined;
    const datasetId = (obj.dataset_id ?? obj.datasetId) as string | undefined;
    const datasetRevision = (obj.dataset_revision ?? obj.datasetRevision) as string | undefined;
    if (!runId || !datasetId || !datasetRevision) return null;
    const sourcePath = (obj.source_path ?? obj.sourcePath) as string | undefined;
    const label = obj.label as string | undefined;
    return {
      kind: "source_dataset",
      run_id: runId,
      dataset_id: datasetId,
      dataset_revision: datasetRevision,
      ...(sourcePath ? { source_path: sourcePath } : {}),
      ...(label ? { label } : {}),
    };
  }
  if (kind === "instance_output") {
    const instanceId = (obj.instance_id ?? obj.instanceId) as string | undefined;
    const outputId = (obj.output_id ?? obj.outputId) as string | undefined;
    const outputRevision = (obj.output_revision ?? obj.outputRevision) as string | undefined;
    if (!instanceId || !outputId || !outputRevision) return null;
    const label = obj.label as string | undefined;
    return {
      kind: "instance_output",
      instance_id: instanceId,
      output_id: outputId,
      output_revision: outputRevision,
      ...(label ? { label } : {}),
    };
  }
  if (kind === "analytical_model") {
    const modelInstanceId = (obj.model_instance_id ?? obj.modelInstanceId) as string | undefined;
    const modelRevision = (obj.model_revision ?? obj.modelRevision) as string | undefined;
    if (!modelInstanceId || !modelRevision) return null;
    const quantityId = (obj.quantity_id ?? obj.quantityId) as string | undefined;
    const label = obj.label as string | undefined;
    return {
      kind: "analytical_model",
      model_instance_id: modelInstanceId,
      model_revision: modelRevision,
      ...(quantityId ? { quantity_id: quantityId } : {}),
      ...(label ? { label } : {}),
    };
  }
  if (kind === "imported_reference") {
    const referenceId = (obj.reference_id ?? obj.referenceId) as string | undefined;
    const fileName = (obj.file_name ?? obj.fileName) as string | undefined;
    if (!referenceId || !fileName) return null;
    const label = obj.label as string | undefined;
    return {
      kind: "imported_reference",
      reference_id: referenceId,
      file_name: fileName,
      ...(label ? { label } : {}),
    };
  }
  return null;
}

function toWireAnalyticalRef(item: unknown): AnalyticalReferenceBindingDto | null {
  if (!item || typeof item !== "object") return null;
  const obj = item as Record<string, unknown>;
  const referenceId = (obj.reference_id ?? obj.referenceId) as string | undefined;
  const bindingMode = (obj.binding_mode ?? obj.bindingMode) as string | undefined;
  if (!referenceId || !bindingMode) return null;
  const targetModelInstanceId = (obj.target_model_instance_id ??
    obj.targetModelInstanceId) as string | undefined;
  const copiedConfig = obj.copied_config ?? obj.copiedConfig;
  const pinnedSnapshot = obj.pinned_snapshot ?? obj.pinnedSnapshot;
  const rawPresentation = (obj.presentation ?? {}) as Record<string, unknown>;
  const colorToken = (rawPresentation.color_token ?? rawPresentation.colorToken) as
    | string
    | undefined;
  const lineStyle = (rawPresentation.line_style ?? rawPresentation.lineStyle) as
    | string
    | undefined;
  return {
    reference_id: referenceId,
    binding_mode: bindingMode,
    ...(targetModelInstanceId ? { target_model_instance_id: targetModelInstanceId } : {}),
    ...(copiedConfig !== undefined ? { copied_config: copiedConfig } : {}),
    ...(pinnedSnapshot !== undefined ? { pinned_snapshot: pinnedSnapshot } : {}),
    presentation: {
      visible: rawPresentation.visible !== false,
      ...(colorToken ? { color_token: colorToken } : {}),
      ...(lineStyle ? { line_style: lineStyle } : {}),
    },
  };
}

function definitionToSavedRecord(
  def: PostprocessingDefinition,
  fallbackSourceId: string,
): SavedAnalysisRecord {
  const settings = (def.settings ?? {}) as Record<string, unknown>;
  const sourceId =
    typeof settings.__analysis_source_id === "string"
      ? settings.__analysis_source_id
      : fallbackSourceId;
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
      ...(def.data_ref !== undefined ? { data_ref: def.data_ref } : {}),
      ...(def.record_role ? { record_role: def.record_role } : {}),
      ...(def.folder_id !== undefined ? { folder_id: def.folder_id } : {}),
      ...(def.sort_order !== undefined ? { sort_order: def.sort_order } : {}),
      ...(def.input_refs && def.input_refs.length > 0 ? { input_refs: def.input_refs } : {}),
      ...(def.analytical_refs && def.analytical_refs.length > 0
        ? { analytical_refs: def.analytical_refs }
        : {}),
      node_kind: def.node_kind,
    },
    updatedAtIso,
  };
}

function savedRecordToDefinition(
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
  const recordRole = typeof payload.record_role === "string" ? payload.record_role : undefined;
  const folderId = typeof payload.folder_id === "string" ? payload.folder_id : undefined;
  const sortOrder = typeof payload.sort_order === "number" ? payload.sort_order : undefined;
  const inputRefs = Array.isArray(payload.input_refs)
    ? payload.input_refs.map(toWireInputRef).filter((item): item is AnalysisInputRef => item !== null)
    : [];
  const analyticalRefs = Array.isArray(payload.analytical_refs)
    ? payload.analytical_refs
        .map(toWireAnalyticalRef)
        .filter((item): item is AnalyticalReferenceBindingDto => item !== null)
    : [];
  const runId =
    source.kind === "active-study" || source.kind === "saved-run"
      ? source.runId
      : source.id;
  const isSourcelessV2 =
    recordRole === "analytical_model_instance" ||
    recordRole === "analysis_folder" ||
    (recordRole === "analysis_instance" &&
      (inputRefs.length > 0 || payload.sourceless === true));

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
    ...(explicitDataRef
      ? { data_ref: explicitDataRef }
      : isSourcelessV2
        ? {}
        : {
            data_ref: {
              run_id: runId,
              dataset_id:
                typeof payload.dataset_id === "string" ? payload.dataset_id : record.sourceId,
              dataset_revision:
                typeof payload.dataset_revision === "string" ? payload.dataset_revision : "1",
            },
          }),
    ...(recordRole ? { record_role: recordRole } : {}),
    ...(folderId ? { folder_id: folderId } : {}),
    ...(sortOrder !== undefined ? { sort_order: sortOrder } : {}),
    ...(inputRefs.length > 0 ? { input_refs: inputRefs } : {}),
    ...(analyticalRefs.length > 0 ? { analytical_refs: analyticalRefs } : {}),
    settings: {
      ...payload,
      __analysis_source_id: record.sourceId,
      __record_kind: record.kind,
      __updated_at_iso: record.updatedAtIso,
    },
  };
}

function isSidecarFallbackError(error: unknown): boolean {
  if (error instanceof ControlRoomApiError) {
    return (
      error.status === 0 ||
      error.status === 403 ||
      error.status === 404 ||
      error.status === 405 ||
      error.status === 501
    );
  }
  const status =
    error && typeof error === "object" && "status" in error
      ? Number((error as { status?: unknown }).status)
      : NaN;
  if (status === 403 || status === 404 || status === 405 || status === 501) {
    return true;
  }
  return false;
}

function createWorkspaceLocalAdapter(storage: StorageLike): AnalysisPersistenceAdapter {
  const keyFor = (sourceId: string) =>
    `${WORKSPACE_LOCAL_RECORDS_STORAGE_PREFIX}${encodeURIComponent(sourceId)}`;

  function readAll(sourceId: string): SavedAnalysisRecord[] {
    const raw = storage.getItem(keyFor(sourceId));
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
        sourceId: record.sourceId || source.id,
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
  const allowFallback = deps.allowWorkspaceLocalFallback !== false;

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
        if (allowFallback && isSidecarFallbackError(error)) {
          return localFallback.listRecords(source, signal);
        }
        throw error;
      }
    },

    async saveRecord(
      source: AnalysisSource,
      record: SavedAnalysisRecord,
    ): Promise<SavedAnalysisRecord> {
      const normalized: SavedAnalysisRecord = {
        ...record,
        sourceId: record.sourceId || source.id,
        updatedAtIso: record.updatedAtIso || new Date().toISOString(),
      };
      if (!crud) {
        return localFallback.saveRecord(source, normalized);
      }
      try {
        const current = await crud.list();
        const definition = savedRecordToDefinition(source, normalized);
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
        if (allowFallback && isSidecarFallbackError(error)) {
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
        if (allowFallback && isSidecarFallbackError(error)) {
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
  const allowFallback = deps.allowWorkspaceLocalFallback !== false;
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
        const localRecords = await localFallback.listRecords(source, signal);
        if (localRecords.length === 0) return sidecarRecords;
        // Merge local fallback records (if sidecar was read-only on an earlier save)
        const merged = new Map<string, SavedAnalysisRecord>();
        for (const r of sidecarRecords) merged.set(r.recordId, r);
        for (const r of localRecords) merged.set(r.recordId, r);
        return Array.from(merged.values());
      } catch (error) {
        if (allowFallback && isSidecarFallbackError(error)) {
          return localFallback.listRecords(source, signal);
        }
        throw error;
      }
    },

    async saveRecord(
      source: AnalysisSource,
      record: SavedAnalysisRecord,
    ): Promise<SavedAnalysisRecord> {
      const normalized: SavedAnalysisRecord = {
        ...record,
        sourceId: record.sourceId || source.id,
        updatedAtIso: record.updatedAtIso || new Date().toISOString(),
      };
      const folderPath = resolveFolderPathForSource(source, deps.folderPath);
      if (!folderPath) {
        return localFallback.saveRecord(source, normalized);
      }

      let currentRecords: SavedAnalysisRecordDto[] = [];
      try {
        const existing = await readSidecar(folderPath);
        currentRecords = [...(existing.records ?? [])];
      } catch (error) {
        if (!isSidecarFallbackError(error)) {
          throw error;
        }
        // Missing sidecar (404) starts a new `.fullmag-analysis.json` document; 403/501 falls back on PUT.
      }

      const nextRecords = currentRecords.filter(
        (item) => item.record_id !== normalized.recordId,
      );
      nextRecords.push(savedRecordToDto(normalized));

      const nextDoc: AnalysisSidecarDocument = {
        schema_version: ANALYSIS_SIDECAR_SCHEMA_VERSION,
        records: nextRecords,
      };

      try {
        const written = await writeSidecar(folderPath, nextDoc);
        const match = (written.records ?? []).find(
          (item) => item.record_id === normalized.recordId,
        );
        return match ? dtoToSavedRecord(match) : normalized;
      } catch (error) {
        if (allowFallback && isSidecarFallbackError(error)) {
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
          schema_version: existing.schema_version || ANALYSIS_SIDECAR_SCHEMA_VERSION,
          records: nextRecords,
        });
        await localFallback.deleteRecord(source, recordId);
      } catch (error) {
        if (allowFallback && isSidecarFallbackError(error)) {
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
 * - `"folder-sidecar"`: reads/writes `.fullmag-analysis.json` via `getAnalysisSidecar`/`putAnalysisSidecar`
 *   with automatic `"workspace-local"` fallback on 403/404/405/501 read-only or unavailable directories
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
