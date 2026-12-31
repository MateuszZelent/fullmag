"use client";

import { useCallback, useContext, useRef, useSyncExternalStore } from "react";

import { KernelContext } from "../../KernelContext";
import type {
  SimulationExecutionProvenanceWire,
  TrajectoryInspectWithTarget,
  TrajectoryTargetCatalogWire,
} from "@/shared/domain/analysis/targetScopeModel";
import type {
  AnalysisDatasetDescriptor,
  AnalysisSource,
  AnalysisSourceCapabilities,
  AnalyzeModuleId,
} from "../analysisContextTypes";
import {
  applyAnalyticalModelComputeEdit,
  applyAnalyticalModelPresentationEdit,
  applyInstanceComputeEdit,
  applyInstancePresentationEdit,
  applyReferencePresentationEdit,
  applySourceRevisionChange,
  beginAnalyticalModelCompute,
  beginInstanceCompute,
  cancelAnalyticalModelCompute,
  cancelInstanceCompute,
  listConsumersOfAnalyticalModel,
  listConsumersOfInstance,
  listConsumersOfSource,
  markAnalyticalModelComputed,
  markAnalyticalModelFailed,
  markInstanceComputed,
  markInstanceFailed,
  revertAnalyticalModelToCommitted,
  revertInstanceToCommitted,
  wouldCreateFolderCycle,
  wouldCreateInstanceCycle,
  type AnalyticalModelComputeEditPatch,
  type BeginAnalyticalModelComputeInput,
  type BeginInstanceComputeInput,
  type InstanceComputeEditPatch,
  type MarkAnalyticalModelComputedInput,
  type MarkComputeFailedInput,
  type MarkInstanceComputedInput,
  type ProducerConsumerDescriptor,
} from "./analyzeDependencyGraph";
import {
  planTemplateInstantiation,
  type AnalyzeStarterTemplate,
} from "./analyzeTemplates";
import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisFolderNode,
  type AnalysisInputBinding,
  type AnalysisInstance,
  type AnalysisPresentationSettings,
  type AnalysisTargetScope,
  type AnalysisViewNode,
  type AnalyticalExecutionMode,
  type AnalyticalModelInstance,
  type AnalyticalReferenceBinding,
  type AnalyticalReferencePresentation,
  type AnalyzeTreeSelection,
  type AnalyzeWorkspaceState,
  type SavedModelCompatibilityReport,
  type SolverResultStageNode,
} from "./analyzeWorkspaceTypes";

export interface SourceInspectionMetadata {
  readonly dtS?: number | null;
  readonly nyquistHz?: number | null;
  readonly kMaxRadPerM?: number | null;
  readonly uniformSampling?: boolean | null;
  readonly sampleCount?: number | null;
  readonly timeScaleAssumed?: string | null;
  readonly axes?: readonly string[];
  readonly domainCount?: number | null;
  readonly discretization?: "fdm" | "fdm_multilayer" | "fem_nodal" | "sample_only" | null;
}

export interface SourceInspectionRecord {
  readonly status: "idle" | "inspecting" | "ready" | "error";
  readonly capabilities: AnalysisSourceCapabilities | null;
  readonly datasets: readonly AnalysisDatasetDescriptor[] | null;
  readonly isFemNodalTrajectory: boolean;
  readonly spatialAxisCount: number | null;
  readonly isPartial: boolean;
  readonly isSynthetic: boolean;
  readonly inspectedRevision: string | null;
  readonly errorMessage: string | null;
  readonly metadata?: SourceInspectionMetadata;
  /** Resolved backing trajectory file path discovered during read-only inspection. */
  readonly trajectoryPath?: string | null;
  /** Read-only metadata for additional arrays on this source revision, never persisted. */
  readonly trajectoryVariants?: Readonly<Record<string, TrajectoryInspectWithTarget>>;
  /** Full read-only `inspectTrajectory` response for the primary array. */
  readonly trajectoryInspect?: TrajectoryInspectWithTarget | null;
  /** Authoritative Target Catalog (objects, regions, discretization, method support) for Inspector Target selector. */
  readonly targetCatalog?: TrajectoryTargetCatalogWire | null;
  /** Simulation execution provenance separate from analysis execution telemetry. */
  readonly simulationProvenance?: SimulationExecutionProvenanceWire | null;
}

export interface AnalyzeWorkspaceSidecarMeta {
  readonly folderPath: string | null;
  readonly revision: number | null;
  readonly lastSavedAtIso: string | null;
}

export interface AnalyzeWorkspaceOpenNotice {
  readonly code:
    | "missing_result_artifact"
    | "missing_input_source"
    | "incompatible_revision"
    | "access_denied"
    | "template_warning";
  readonly title: string;
  readonly message: string;
  readonly requestedId?: string;
  readonly requestedRevision?: string;
}

export interface AnalyzeWorkspaceRuntimeState extends AnalyzeWorkspaceState {
  readonly documentOwnerKey: string | null;
  readonly sourceInspections: Readonly<Record<string, SourceInspectionRecord>>;
  /** Automatic 1:1 Solver Results projected from active Study stages & inspected archives (0 compute). */
  readonly solverResults: readonly SolverResultStageNode[];
  /** Last selected product ID per `(sourceId, stageId)` so `Stage A -> Stage B -> Stage A` restores exact view. */
  readonly lastProductBySolverStageKey: Readonly<Record<string, string | null>>;
  readonly openNotice: AnalyzeWorkspaceOpenNotice | null;
  readonly sidecarMeta: AnalyzeWorkspaceSidecarMeta;
}

export const DEFAULT_ANALYZE_WORKSPACE_STATE: AnalyzeWorkspaceState = {
  sources: [],
  sourceRevisions: {},
  folders: [],
  analyticalModels: [],
  instances: [],
  selection: { kind: "none" },
  searchQuery: "",
};

export const DEFAULT_ANALYZE_WORKSPACE_RUNTIME_STATE: AnalyzeWorkspaceRuntimeState = {
  ...DEFAULT_ANALYZE_WORKSPACE_STATE,
  documentOwnerKey: null,
  sourceInspections: {},
  solverResults: [],
  lastProductBySolverStageKey: {},
  openNotice: null,
  sidecarMeta: {
    folderPath: null,
    revision: null,
    lastSavedAtIso: null,
  },
};

export interface CreateDraftInstanceInput {
  readonly instanceId?: string;
  readonly moduleId: AnalyzeModuleId;
  readonly label: string;
  readonly sourceId?: string | null;
  readonly sourceRevision?: string | null;
  readonly folderId?: string | null;
  readonly inputBindings?: readonly AnalysisInputBinding[];
  readonly targetScope?: AnalysisTargetScope;
  readonly draftParams?: Readonly<Record<string, unknown>>;
  readonly views?: readonly AnalysisViewNode[];
  readonly activeViewId?: string | null;
  readonly analyticalRefs?: readonly AnalyticalReferenceBinding[];
  readonly presentation?: AnalysisPresentationSettings;
  readonly select?: boolean;
  readonly timestampIso?: string;
}

export interface CreateAnalyticalModelInstanceInput {
  readonly modelInstanceId?: string;
  readonly modelId: string;
  readonly modelVersion?: string;
  readonly contractVersion?: string | null;
  readonly label: string;
  readonly folderId?: string | null;
  readonly formulationId?: string;
  readonly enabledEffects?: readonly string[];
  readonly draftParams?: Readonly<Record<string, number>>;
  readonly executionMode?: AnalyticalExecutionMode;
  readonly samplingSpec?: Readonly<Record<string, unknown>>;
  readonly recordCompatibility?: SavedModelCompatibilityReport | null;
  readonly preservedOriginalRecord?: Readonly<Record<string, unknown>> | null;
  readonly customLibraryId?: string | null;
  readonly presetId?: string | null;
  readonly presentation?: AnalyticalReferencePresentation;
  readonly select?: boolean;
  readonly timestampIso?: string;
}

export interface CreateFolderInput {
  readonly folderId?: string;
  readonly label: string;
  readonly section: "analyses" | "analytical-models";
  readonly parentFolderId?: string | null;
  readonly select?: boolean;
}

export type DeleteGuardResult =
  | { readonly ok: true }
  | {
      readonly ok: false;
      readonly reason: string;
      readonly consumers: readonly ProducerConsumerDescriptor[];
    };

export type MutationGuardResult =
  | { readonly ok: true }
  | { readonly ok: false; readonly reason: string };

type WorkspaceListener = () => void;

function deepClone<T>(value: T): T {
  if (value === null || value === undefined || typeof value !== "object") {
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((item) => deepClone(item)) as unknown as T;
  }
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
    out[k] = deepClone(v);
  }
  return out as T;
}

function cloneWorkspaceState(state: AnalyzeWorkspaceState): AnalyzeWorkspaceState {
  return {
    sources: state.sources.map((src) => ({ ...src })),
    sourceRevisions: { ...state.sourceRevisions },
    folders: state.folders.map((folder) => ({ ...folder })),
    analyticalModels: state.analyticalModels.map((model) => deepClone(model)),
    instances: state.instances.map((inst) => deepClone(inst)),
    selection: { ...state.selection },
    searchQuery: state.searchQuery,
  };
}

let globalIdCounter = 0;

function nextId(prefix: string): string {
  globalIdCounter += 1;
  return `${prefix}-${Date.now().toString(36)}-${globalIdCounter}`;
}

function nextSortOrder(items: readonly { readonly sortOrder: number }[]): number {
  let maxOrder = -1;
  for (const item of items) {
    if (item.sortOrder > maxOrder) maxOrder = item.sortOrder;
  }
  return maxOrder + 1;
}

/**
 * Per-document / per-tab canonical store for Modular Analyze Studio (Spec 36 §5).
 *
 * - Owns disjoint tree selection (`none | source | analytical-model | analysis-instance | analysis-reference | folder`),
 *   data source registry, folders, analytical model instances, and analysis instances.
 * - Delegates all computational vs. presentational staleness and Carbon #4 attempt-ID
 *   invariants directly to `analyzeDependencyGraph.ts`.
 * - Never stores heavy numeric arrays (those live in `DerivedPayloadCache`).
 */
export class AnalyzeWorkspaceStore {
  private state: AnalyzeWorkspaceRuntimeState;
  private readonly listeners = new Set<WorkspaceListener>();
  private resetGeneration = 0;
  // Keep navigation only. Never reuse result descriptors or inspections between live sessions.
  private readonly lastLiveSelection = new Map<string, Extract<AnalyzeTreeSelection, { kind: "solver-result" }>>();

  constructor(initialPatch?: Partial<AnalyzeWorkspaceState>) {
    this.state = {
      ...DEFAULT_ANALYZE_WORKSPACE_RUNTIME_STATE,
      ...(initialPatch ? cloneWorkspaceState({ ...DEFAULT_ANALYZE_WORKSPACE_STATE, ...initialPatch }) : {}),
    };
  }

  get(): AnalyzeWorkspaceRuntimeState {
    return this.state;
  }

  getSnapshot(): AnalyzeWorkspaceRuntimeState {
    return this.state;
  }

  getWorkspaceState(): AnalyzeWorkspaceState {
    return {
      sources: this.state.sources,
      sourceRevisions: this.state.sourceRevisions,
      folders: this.state.folders,
      analyticalModels: this.state.analyticalModels,
      instances: this.state.instances,
      selection: this.state.selection,
      searchQuery: this.state.searchQuery,
    };
  }

  getResetGeneration(): number {
    return this.resetGeneration;
  }

  bumpResetGeneration(): void {
    this.resetGeneration += 1;
  }

  subscribe(listener: WorkspaceListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private commit(next: AnalyzeWorkspaceRuntimeState): void {
    this.state = next;
    for (const listener of this.listeners) {
      listener();
    }
  }

  private commitWorkspace(nextWorkspace: AnalyzeWorkspaceState): void {
    if (
      nextWorkspace.sources === this.state.sources &&
      nextWorkspace.sourceRevisions === this.state.sourceRevisions &&
      nextWorkspace.folders === this.state.folders &&
      nextWorkspace.analyticalModels === this.state.analyticalModels &&
      nextWorkspace.instances === this.state.instances &&
      nextWorkspace.selection === this.state.selection &&
      nextWorkspace.searchQuery === this.state.searchQuery
    ) {
      return;
    }
    this.commit({
      ...this.state,
      ...nextWorkspace,
    });
  }

  reset(documentOwnerKey: string | null = null): void {
    this.lastLiveSelection.clear();
    this.clearDocument(documentOwnerKey);
  }

  private clearDocument(documentOwnerKey: string | null): void {
    this.resetGeneration += 1;
    this.commit({
      ...DEFAULT_ANALYZE_WORKSPACE_RUNTIME_STATE,
      documentOwnerKey,
    });
  }

  /**
   * Cuts off previous project/session/API context atomically when switching
   * document owner (Spec 36 §5).
   */
  switchDocumentOwner(nextOwnerKey: string | null): void {
    if (this.state.documentOwnerKey === nextOwnerKey) return;
    const { selection, sources, documentOwnerKey } = this.state;
    if (!documentOwnerKey?.startsWith("analyze-tab:") && selection.kind === "solver-result" &&
        selection.sourceId.includes(":scope=") &&
        sources.some((source) => source.kind === "active-study" && source.id === selection.sourceId)) {
      this.lastLiveSelection.delete(selection.sourceId);
      this.lastLiveSelection.set(selection.sourceId, selection);
      if (this.lastLiveSelection.size > 12) {
        this.lastLiveSelection.delete(this.lastLiveSelection.keys().next().value!);
      }
    }
    this.clearDocument(nextOwnerKey);
  }

  /**
   * Atomically replaces workspace state (used by `analyzeSessionTabs` when swapping tabs
   * and by sidecar/scene workspace hydration on Reopen — ZERO compute calls).
   */
  replaceWorkspaceState(
    nextWorkspace: AnalyzeWorkspaceState,
    options?: {
      readonly documentOwnerKey?: string | null;
      readonly sourceInspections?: Readonly<Record<string, SourceInspectionRecord>>;
      readonly sidecarMeta?: Partial<AnalyzeWorkspaceSidecarMeta>;
      readonly lastProductBySolverStageKey?: AnalyzeWorkspaceRuntimeState["lastProductBySolverStageKey"];
      readonly preserveResetGeneration?: boolean;
    },
  ): void {
    if (!options?.preserveResetGeneration) {
      this.resetGeneration += 1;
    }
    const cloned = cloneWorkspaceState(nextWorkspace);
    const documentOwnerKey = options?.documentOwnerKey === undefined
      ? this.state.documentOwnerKey
      : options.documentOwnerKey;
    const previous = documentOwnerKey === this.state.documentOwnerKey
      ? this.state
      : DEFAULT_ANALYZE_WORKSPACE_RUNTIME_STATE;
    const ids = new Set(cloned.sources.map((source) => source.id));
    const inspections = options?.sourceInspections ?? previous.sourceInspections;
    this.commit({
      ...cloned,
      documentOwnerKey,
      sourceInspections: Object.fromEntries(
        Object.entries(inspections).filter(([id, record]) =>
          ids.has(id) && (record.status !== "inspecting" || options?.preserveResetGeneration),
        ),
      ),
      // Project again from this document's resources, even when two tabs share a path.
      solverResults: [],
      lastProductBySolverStageKey:
        options?.lastProductBySolverStageKey ?? previous.lastProductBySolverStageKey,
      openNotice: null,
      sidecarMeta: { ...previous.sidecarMeta, ...options?.sidecarMeta },
    });
  }

  /**
   * Updates projected `Solver Results` nodes from Study stages & inspected archives.
   * Preserves active `(sourceId, stageId, productId)` selection across stage renames/reorders.
   */
  setSolverResults(solverResults: readonly SolverResultStageNode[]): void {
    const prev = this.state.solverResults;
    if (
      prev.length === solverResults.length &&
      JSON.stringify(prev) === JSON.stringify(solverResults)
    ) {
      return;
    }
    let selection = this.state.selection;
    if (!this.state.documentOwnerKey?.startsWith("analyze-tab:")) {
      for (const stage of solverResults) {
        if (stage.isArchiveBacked) continue;
        const prior = this.lastLiveSelection.get(stage.sourceId);
        if (!prior || stage.stageId !== prior.stageId) continue;
        this.lastLiveSelection.delete(stage.sourceId);
        if (selection.kind === "none" &&
            (!prior.productId || stage.products.some((p) => p.productId === prior.productId))) {
          selection = prior;
        }
      }
    }
    this.commit({
      ...this.state,
      selection,
      solverResults: solverResults.map((node) => deepClone(node)),
    });
  }

  setSidecarMeta(patch: Partial<AnalyzeWorkspaceSidecarMeta>): void {
    this.commit({
      ...this.state,
      sidecarMeta: {
        ...this.state.sidecarMeta,
        ...patch,
      },
    });
  }

  /**
   * Hydrates persisted folders, analytical models, and analysis instances into the
   * current workspace (e.g. from `.fullmag-analysis.json` v2 on folder open) without
   * duplicating already-registered sources or triggering any compute requests.
   */
  hydratePersistedWorkspace(
    persisted: {
      readonly sources?: readonly AnalysisSource[];
      readonly sourceRevisions?: Readonly<Record<string, string>>;
      readonly folders: readonly AnalysisFolderNode[];
      readonly analyticalModels: readonly AnalyticalModelInstance[];
      readonly instances: readonly AnalysisInstance[];
    },
    meta?: Partial<AnalyzeWorkspaceSidecarMeta>,
  ): void {
    const mergedSources = [...this.state.sources];
    const seenSourceIds = new Set(mergedSources.map((s) => s.id));
    for (const src of persisted.sources ?? []) {
      if (!seenSourceIds.has(src.id)) {
        seenSourceIds.add(src.id);
        mergedSources.push({ ...src });
      }
    }
    const mergedRevisions: Record<string, string> = {
      ...(persisted.sourceRevisions ?? {}),
      ...this.state.sourceRevisions,
    };

    const existingFolderIds = new Set(this.state.folders.map((f) => f.folderId));
    const mergedFolders = [
      ...this.state.folders,
      ...persisted.folders
        .filter((f) => !existingFolderIds.has(f.folderId))
        .map((f) => ({ ...f })),
    ];

    const existingModelIds = new Set(
      this.state.analyticalModels.map((m) => m.modelInstanceId),
    );
    const mergedModels = [
      ...this.state.analyticalModels,
      ...persisted.analyticalModels
        .filter((m) => !existingModelIds.has(m.modelInstanceId))
        .map((m) => deepClone(m)),
    ];

    const existingInstanceIds = new Set(this.state.instances.map((i) => i.instanceId));
    const mergedInstances = [
      ...this.state.instances,
      ...persisted.instances
        .filter((i) => !existingInstanceIds.has(i.instanceId))
        .map((i) => deepClone(i)),
    ];

    this.commit({
      ...this.state,
      sources: mergedSources,
      sourceRevisions: mergedRevisions,
      folders: mergedFolders,
      analyticalModels: mergedModels,
      instances: mergedInstances,
      sidecarMeta: meta ? { ...this.state.sidecarMeta, ...meta } : this.state.sidecarMeta,
    });
  }

  select(selection: AnalyzeTreeSelection): void {
    let resolvedSelection: AnalyzeTreeSelection = selection;
    let nextLastProductMap = this.state.lastProductBySolverStageKey;

    if (selection.kind === "solver-result") {
      const stageKey = `${selection.sourceId}::${selection.stageId}`;
      const matchedStage = this.state.solverResults.find(
        (node) =>
          node.sourceId === selection.sourceId && node.stageId === selection.stageId,
      );
      let resolvedProductId = selection.productId;
      if (resolvedProductId === undefined) {
        const remembered = this.state.lastProductBySolverStageKey[stageKey];
        const rememberedValid =
          remembered &&
          matchedStage?.products.some((p) => p.productId === remembered);
        resolvedProductId = rememberedValid
          ? remembered
          : (matchedStage?.products.find((p) => p.status !== "unavailable")
              ?.productId ??
            matchedStage?.products[0]?.productId ??
            null);
      }
      resolvedSelection = {
        kind: "solver-result",
        sourceId: selection.sourceId,
        stageId: selection.stageId,
        productId: resolvedProductId ?? null,
      };
      if (this.state.lastProductBySolverStageKey[stageKey] !== (resolvedProductId ?? null)) {
        nextLastProductMap = {
          ...this.state.lastProductBySolverStageKey,
          [stageKey]: resolvedProductId ?? null,
        };
      }
    }

    const prev = this.state.selection;
    if (
      prev.kind === resolvedSelection.kind &&
      JSON.stringify(prev) === JSON.stringify(resolvedSelection) &&
      nextLastProductMap === this.state.lastProductBySolverStageKey
    ) {
      return;
    }
    // Selecting an instance view also keeps `instance.activeViewId` aligned.
    if (
      resolvedSelection.kind === "analysis-instance" &&
      resolvedSelection.viewId !== undefined
    ) {
      const target = this.state.instances.find(
        (i) => i.instanceId === resolvedSelection.instanceId,
      );
      if (target && target.activeViewId !== resolvedSelection.viewId) {
        this.commit({
          ...this.state,
          selection: resolvedSelection,
          lastProductBySolverStageKey: nextLastProductMap,
          instances: this.state.instances.map((item) =>
            item.instanceId === resolvedSelection.instanceId
              ? { ...item, activeViewId: resolvedSelection.viewId ?? null }
              : item,
          ),
        });
        return;
      }
    }
    this.commit({
      ...this.state,
      selection: resolvedSelection,
      lastProductBySolverStageKey: nextLastProductMap,
    });
  }

  setSearchQuery(searchQuery: string): void {
    if (this.state.searchQuery === searchQuery) return;
    this.commit({ ...this.state, searchQuery });
  }

  setOpenNotice(openNotice: AnalyzeWorkspaceOpenNotice | null): void {
    this.commit({ ...this.state, openNotice });
  }

  clearOpenNotice(): void {
    if (this.state.openNotice === null) return;
    this.commit({ ...this.state, openNotice: null });
  }

  // ==========================================================================
  // Data Sources
  // ==========================================================================

  /**
   * Registers or updates a Data Source idempotently by canonical `source.id`
   * (or identical `(runId, stageId, revision)` tuple per Spec 36 §3).
   */
  registerSource(
    source: AnalysisSource,
    options?: { readonly revision?: string | null; readonly select?: boolean; readonly replacePending?: boolean },
  ): AnalysisSource {
    const existingIndex = this.state.sources.findIndex((item) => {
      if (item.id === source.id) return true;
      if (
        !options?.replacePending &&
        item.kind === "active-study" &&
        source.kind === "active-study" &&
        item.runId === source.runId &&
        !item.id.includes(":scope=") && !source.id.includes(":scope=") &&
        (item.stageId ?? null) === (source.stageId ?? null) &&
        item.sessionId === source.sessionId
      ) {
        return true;
      }
      if (
        item.kind === "saved-run" &&
        source.kind === "saved-run" &&
        item.runId === source.runId &&
        (item.projectId ?? null) === (source.projectId ?? null) &&
        (item.sessionId ?? null) === (source.sessionId ?? null) &&
        (item.apiBaseUrl ?? null) === (source.apiBaseUrl ?? null) &&
        (item.stageResultId ?? null) === (source.stageResultId ?? null) &&
        (item.folderPath ?? null) === (source.folderPath ?? null)
      ) {
        return true;
      }
      return false;
    });

    const canonicalSource =
      existingIndex >= 0
        ? { ...this.state.sources[existingIndex]!, ...source, id: this.state.sources[existingIndex]!.id }
        : source;

    const pending = options?.replacePending && source.kind === "active-study" && source.runId !== "pending-study"
      ? this.state.sources.find((item) =>
          item.kind === "active-study" && item.runId === "pending-study" &&
          item.sessionId === source.sessionId && !item.stageId &&
          !listConsumersOfSource(this.getWorkspaceState(), item.id).length,
        )
      : undefined;
    const nextSources = (existingIndex >= 0
      ? this.state.sources.map((item, idx) => (idx === existingIndex ? canonicalSource : item))
      : [...this.state.sources, canonicalSource]).filter((item) => item.id !== pending?.id);
    const nextRevisions =
      options?.revision !== undefined && options.revision !== null
        ? { ...this.state.sourceRevisions, [canonicalSource.id]: options.revision }
        : this.state.sourceRevisions;

    const selection = this.state.selection;
    const followRun = pending && (selection.kind === "source" || selection.kind === "solver-result")
      && selection.sourceId === pending.id;
    const nextSelection: AnalyzeTreeSelection = options?.select
      ? { kind: "source", sourceId: canonicalSource.id }
      : followRun ? { ...selection, sourceId: canonicalSource.id } : selection;

    this.commit({
      ...this.state,
      sources: nextSources,
      sourceRevisions: pending
        ? Object.fromEntries(Object.entries(nextRevisions).filter(([id]) => id !== pending.id))
        : nextRevisions,
      ...(pending ? {
        sourceInspections: Object.fromEntries(Object.entries(this.state.sourceInspections)
          .filter(([id]) => id !== pending.id)),
        lastProductBySolverStageKey: Object.fromEntries(Object.entries(this.state.lastProductBySolverStageKey)
          .map(([key, product]) => [key.startsWith(`${pending.id}::`)
            ? canonicalSource.id + key.slice(pending.id.length) : key, product])),
        solverResults: this.state.solverResults.filter((node) => node.sourceId !== pending.id),
      } : {}),
      selection: nextSelection,
      openNotice: null,
    });
    return canonicalSource;
  }

  setSourceInspection(sourceId: string, record: SourceInspectionRecord): void {
    const nextRevisions =
      record.inspectedRevision && this.state.sourceRevisions[sourceId] !== record.inspectedRevision
        ? { ...this.state.sourceRevisions, [sourceId]: record.inspectedRevision }
        : this.state.sourceRevisions;
    this.commit({
      ...this.state,
      sourceRevisions: nextRevisions,
      sourceInspections: {
        ...this.state.sourceInspections,
        [sourceId]: record,
      },
    });
  }

  updateSourceRevision(
    sourceId: string,
    nextRevision: string,
    timestampIso?: string,
  ): void {
    const nextWorkspace = applySourceRevisionChange(
      this.getWorkspaceState(),
      sourceId,
      nextRevision,
      timestampIso,
    );
    this.commitWorkspace(nextWorkspace);
  }

  /**
   * Removes a Data Source entry from the tree (NEVER deletes host files).
   * Blocks deletion with explicit consumer list while any analysis references it (Spec 36 §5).
   */
  removeSource(sourceId: string): DeleteGuardResult {
    const consumers = listConsumersOfSource(this.getWorkspaceState(), sourceId);
    if (consumers.length > 0) {
      return {
        ok: false,
        reason: `Cannot remove source while referenced by ${consumers.length} ${consumers.length === 1 ? "analysis" : "analyses"}.`,
        consumers,
      };
    }

    const nextSources = this.state.sources.filter((s) => s.id !== sourceId);
    if (nextSources.length === this.state.sources.length) {
      return { ok: true };
    }
    const nextRevisions = { ...this.state.sourceRevisions };
    delete nextRevisions[sourceId];
    const nextInspections = { ...this.state.sourceInspections };
    delete nextInspections[sourceId];
    const nextSelection: AnalyzeTreeSelection =
      (this.state.selection.kind === "source" || this.state.selection.kind === "solver-result") &&
      this.state.selection.sourceId === sourceId
        ? { kind: "none" }
        : this.state.selection;

    this.commit({
      ...this.state,
      sources: nextSources,
      sourceRevisions: nextRevisions,
      sourceInspections: nextInspections,
      solverResults: this.state.solverResults.filter((stage) => stage.sourceId !== sourceId),
      selection: nextSelection,
    });
    return { ok: true };
  }

  // ==========================================================================
  // Analysis Instances
  // ==========================================================================

  createDraftInstance(input: CreateDraftInstanceInput): AnalysisInstance {
    const ts = input.timestampIso ?? new Date().toISOString();
    const instanceId = input.instanceId?.trim() || nextId("inst");
    const siblings = this.state.instances.filter(
      (item) => item.folderId === (input.folderId ?? null),
    );
    const views = input.views ? input.views.map((v) => ({ ...v })) : [];
    const activeViewId =
      input.activeViewId !== undefined
        ? input.activeViewId
        : (views[0]?.viewId ?? null);

    const instance: AnalysisInstance = {
      instanceId,
      moduleId: input.moduleId,
      label: input.label.trim() || input.moduleId,
      folderId: input.folderId ?? null,
      sortOrder: nextSortOrder(siblings),
      sourceId: input.sourceId ?? null,
      sourceRevision:
        input.sourceRevision !== undefined
          ? input.sourceRevision
          : input.sourceId
            ? (this.state.sourceRevisions[input.sourceId] ?? null)
            : null,
      inputBindings: input.inputBindings ? deepClone(input.inputBindings) : [],
      targetScope: input.targetScope
        ? deepClone(input.targetScope)
        : ENTIRE_DOMAIN_TARGET_SCOPE,
      draftParams: input.draftParams ? deepClone(input.draftParams) : {},
      committedParams: null,
      committedSnapshot: null,
      activeAttempt: null,
      computeRevision: 0,
      status: "draft",
      staleReason: null,
      resultDatasetId: null,
      resultRevision: 0,
      views,
      activeViewId,
      analyticalRefs: input.analyticalRefs ? deepClone(input.analyticalRefs) : [],
      presentation: input.presentation ? deepClone(input.presentation) : {},
      lastError: null,
      createdAtIso: ts,
      updatedAtIso: ts,
    };

    const nextSelection: AnalyzeTreeSelection =
      input.select !== false
        ? { kind: "analysis-instance", instanceId, viewId: activeViewId }
        : this.state.selection;

    this.commit({
      ...this.state,
      instances: [...this.state.instances, instance],
      selection: nextSelection,
      openNotice: null,
    });
    return instance;
  }

  /**
   * Restores a saved `AnalysisInstance` idempotently by `instanceId` (Spec 36 §3):
   * - If an instance with the same `instanceId` is already loaded, selects it
   *   without overwriting its unsaved local `draftParams`.
   * - Otherwise inserts it cleanly without triggering Compute.
   */
  restoreSavedInstance(
    instance: AnalysisInstance,
    options?: { readonly viewId?: string | null; readonly select?: boolean },
  ): AnalysisInstance {
    const existing = this.state.instances.find((item) => item.instanceId === instance.instanceId);
    if (existing) {
      if (options?.select !== false) {
        this.select({
          kind: "analysis-instance",
          instanceId: existing.instanceId,
          viewId: options?.viewId !== undefined ? options.viewId : existing.activeViewId,
        });
      }
      return existing;
    }

    const sanitized: AnalysisInstance = {
      ...deepClone(instance),
      activeAttempt: null,
      status:
        instance.status === "running"
          ? instance.committedSnapshot || instance.committedParams
            ? "stale"
            : "draft"
          : instance.status,
    };

    const nextSelection: AnalyzeTreeSelection =
      options?.select !== false
        ? {
            kind: "analysis-instance",
            instanceId: sanitized.instanceId,
            viewId: options?.viewId !== undefined ? options.viewId : sanitized.activeViewId,
          }
        : this.state.selection;

    this.commit({
      ...this.state,
      instances: [...this.state.instances, sanitized],
      selection: nextSelection,
    });
    return sanitized;
  }

  /**
   * Duplicates an analysis instance into a fresh independent draft with its own
   * `instanceId`, deep-cloned params/targetScope/bindings/refs, zero active task,
   * and zero copied result ownership (Spec 36 §2).
   */
  duplicateInstance(
    instanceId: string,
    options?: { readonly label?: string; readonly timestampIso?: string },
  ): AnalysisInstance | null {
    const original = this.state.instances.find((item) => item.instanceId === instanceId);
    if (!original) return null;

    const ts = options?.timestampIso ?? new Date().toISOString();
    const copyId = nextId("inst");
    const siblings = this.state.instances.filter((item) => item.folderId === original.folderId);
    const copiedViews: AnalysisViewNode[] = original.views.map((view) => ({
      ...view,
      viewId: nextId("view"),
      requiresCompute: true,
      datasetId: null,
      outputRevision: null,
      fieldRefId: null,
    }));
    const copiedRefs: AnalyticalReferenceBinding[] = original.analyticalRefs.map((ref) => ({
      ...deepClone(ref),
      referenceId: nextId("ref"),
    }));

    const duplicate: AnalysisInstance = {
      ...deepClone(original),
      instanceId: copyId,
      label: options?.label?.trim() || `${original.label} (Copy)`,
      sortOrder: nextSortOrder(siblings),
      committedParams: null,
      committedSnapshot: null,
      activeAttempt: null,
      computeRevision: 0,
      status: "draft",
      staleReason: null,
      resultDatasetId: null,
      resultRevision: 0,
      views: copiedViews,
      activeViewId: copiedViews[0]?.viewId ?? null,
      analyticalRefs: copiedRefs,
      lastError: null,
      createdAtIso: ts,
      updatedAtIso: ts,
    };

    this.commit({
      ...this.state,
      instances: [...this.state.instances, duplicate],
      selection: {
        kind: "analysis-instance",
        instanceId: duplicate.instanceId,
        viewId: duplicate.activeViewId,
      },
    });
    return duplicate;
  }

  renameInstance(instanceId: string, nextLabel: string, timestampIso?: string): void {
    const trimmed = nextLabel.trim();
    if (!trimmed) return;
    const ts = timestampIso ?? new Date().toISOString();
    let changed = false;
    const nextInstances = this.state.instances.map((item) => {
      if (item.instanceId !== instanceId || item.label === trimmed) return item;
      changed = true;
      return { ...item, label: trimmed, updatedAtIso: ts };
    });
    if (changed) {
      this.commit({ ...this.state, instances: nextInstances });
    }
  }

  updateInstanceDraft(
    instanceId: string,
    patch: InstanceComputeEditPatch,
    timestampIso?: string,
  ): MutationGuardResult {
    if (
      patch.inputBindings &&
      wouldCreateInstanceCycle(this.state.instances, instanceId, patch.inputBindings)
    ) {
      return {
        ok: false,
        reason: "Cannot add input binding because it would create a dependency cycle.",
      };
    }
    const nextWorkspace = applyInstanceComputeEdit(
      this.getWorkspaceState(),
      instanceId,
      patch,
      timestampIso,
    );
    this.commitWorkspace(nextWorkspace);
    return { ok: true };
  }

  /**
   * Patches a subset of `draftParams` on one specific instance without affecting
   * any sibling instance of the same module (instance isolation guarantee).
   */
  patchInstanceDraftParams(
    instanceId: string,
    paramsPatch: Readonly<Record<string, unknown>>,
    timestampIso?: string,
  ): MutationGuardResult {
    const target = this.state.instances.find((item) => item.instanceId === instanceId);
    if (!target) {
      return { ok: false, reason: `Instance "${instanceId}" not found.` };
    }
    return this.updateInstanceDraft(
      instanceId,
      { draftParams: { ...target.draftParams, ...paramsPatch } },
      timestampIso,
    );
  }

  changeInstanceSource(
    instanceId: string,
    sourceId: string | null,
    sourceRevision?: string | null,
    timestampIso?: string,
  ): MutationGuardResult {
    const resolvedRevision =
      sourceRevision !== undefined
        ? sourceRevision
        : sourceId
          ? (this.state.sourceRevisions[sourceId] ?? null)
          : null;
    return this.updateInstanceDraft(
      instanceId,
      {
        sourceId,
        sourceRevision: resolvedRevision,
        staleReason: "Data source changed since last Compute.",
      },
      timestampIso,
    );
  }

  updateInstancePresentation(
    instanceId: string,
    patch: Partial<AnalysisPresentationSettings>,
    timestampIso?: string,
  ): void {
    const nextWorkspace = applyInstancePresentationEdit(
      this.getWorkspaceState(),
      instanceId,
      patch,
      timestampIso,
    );
    this.commitWorkspace(nextWorkspace);
  }

  selectInstanceView(instanceId: string, viewId: string | null): void {
    this.select({ kind: "analysis-instance", instanceId, viewId });
  }

  /** Attach a read-only view to an existing output without incrementing its revision. */
  publishInstanceResultView(
    instanceId: string,
    resultDatasetId: string,
    view: AnalysisViewNode,
    select: boolean,
  ): boolean {
    const target = this.state.instances.find((instance) => instance.instanceId === instanceId);
    if (!target || target.activeAttempt || target.resultDatasetId !== resultDatasetId ||
        view.outputRevision !== String(target.resultRevision) || !view.datasetId || view.requiresCompute) {
      return false;
    }
    const selection = this.state.selection;
    const activate = select && selection.kind === "analysis-instance" && selection.instanceId === instanceId;
    const views = target.views.filter((item) => item.viewId !== view.viewId);
    const updated = {
      ...target, views: [...views, view],
      activeViewId: activate ? view.viewId : target.activeViewId,
      updatedAtIso: new Date().toISOString(),
    };
    this.commit({
      ...this.state,
      instances: this.state.instances.map((item) => item === target ? updated : item),
      selection: activate ? { ...selection, viewId: view.viewId } : selection,
    });
    return true;
  }

  beginInstanceCompute(
    instanceId: string,
    input: BeginInstanceComputeInput,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      beginInstanceCompute(this.getWorkspaceState(), instanceId, input, timestampIso),
    );
  }

  markInstanceComputed(
    instanceId: string,
    input: MarkInstanceComputedInput,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      markInstanceComputed(this.getWorkspaceState(), instanceId, input, timestampIso),
    );
  }

  markInstanceFailed(
    instanceId: string,
    input: MarkComputeFailedInput,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      markInstanceFailed(this.getWorkspaceState(), instanceId, input, timestampIso),
    );
  }

  cancelInstanceCompute(
    instanceId: string,
    attemptId?: string,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      cancelInstanceCompute(this.getWorkspaceState(), instanceId, attemptId, timestampIso),
    );
  }

  revertInstance(instanceId: string, timestampIso?: string): void {
    this.commitWorkspace(
      revertInstanceToCommitted(this.getWorkspaceState(), instanceId, timestampIso),
    );
  }

  deleteInstance(instanceId: string): DeleteGuardResult {
    const consumers = listConsumersOfInstance(this.getWorkspaceState(), instanceId);
    if (consumers.length > 0) {
      return {
        ok: false,
        reason: `Cannot delete analysis while used as input by ${consumers.length} downstream ${consumers.length === 1 ? "analysis" : "analyses"}.`,
        consumers,
      };
    }

    const nextInstances = this.state.instances.filter((item) => item.instanceId !== instanceId);
    if (nextInstances.length === this.state.instances.length) {
      return { ok: true };
    }
    const sel = this.state.selection;
    const selectionRemoved =
      (sel.kind === "analysis-instance" && sel.instanceId === instanceId) ||
      (sel.kind === "analysis-reference" && sel.instanceId === instanceId);
    this.commit({
      ...this.state,
      instances: nextInstances,
      selection: selectionRemoved ? { kind: "none" } : sel,
    });
    return { ok: true };
  }

  // ==========================================================================
  // Analytical Model Instances
  // ==========================================================================

  createAnalyticalModelInstance(
    input: CreateAnalyticalModelInstanceInput,
  ): AnalyticalModelInstance {
    const ts = input.timestampIso ?? new Date().toISOString();
    const modelInstanceId = input.modelInstanceId?.trim() || nextId("amodel");
    const siblings = this.state.analyticalModels.filter(
      (item) => item.folderId === (input.folderId ?? null),
    );

    const model: AnalyticalModelInstance = {
      modelInstanceId,
      modelId: input.modelId,
      modelVersion: input.modelVersion ?? "1.0.0",
      contractVersion: input.contractVersion ?? null,
      label: input.label.trim() || input.modelId,
      folderId: input.folderId ?? null,
      sortOrder: nextSortOrder(siblings),
      formulationId: input.formulationId ?? "default",
      enabledEffects: input.enabledEffects ? [...input.enabledEffects] : [],
      draftParams: input.draftParams ? { ...input.draftParams } : {},
      committedParams: null,
      committedSnapshot: null,
      activeAttempt: null,
      executionMode: input.executionMode ?? "evaluate",
      fitParameterModes: {},
      samplingSpec: input.samplingSpec ? deepClone(input.samplingSpec) : {},
      computeRevision: 0,
      status: "draft",
      staleReason: null,
      resultDatasetId: null,
      provenance: null,
      ...(input.recordCompatibility !== undefined
        ? { recordCompatibility: input.recordCompatibility }
        : {}),
      ...(input.preservedOriginalRecord !== undefined
        ? { preservedOriginalRecord: input.preservedOriginalRecord }
        : {}),
      customLibraryId: input.customLibraryId ?? null,
      presetId: input.presetId ?? null,
      presentation: input.presentation ? { ...input.presentation } : { visible: true },
      lastError: null,
      createdAtIso: ts,
      updatedAtIso: ts,
    };

    this.commit({
      ...this.state,
      analyticalModels: [...this.state.analyticalModels, model],
      selection:
        input.select !== false
          ? { kind: "analytical-model", modelInstanceId }
          : this.state.selection,
      openNotice: null,
    });
    return model;
  }

  duplicateAnalyticalModelInstance(
    modelInstanceId: string,
    options?: { readonly label?: string; readonly timestampIso?: string },
  ): AnalyticalModelInstance | null {
    const original = this.state.analyticalModels.find(
      (item) => item.modelInstanceId === modelInstanceId,
    );
    if (!original) return null;

    const ts = options?.timestampIso ?? new Date().toISOString();
    const copyId = nextId("amodel");
    const siblings = this.state.analyticalModels.filter(
      (item) => item.folderId === original.folderId,
    );
    const copy: AnalyticalModelInstance = {
      ...deepClone(original),
      modelInstanceId: copyId,
      label: options?.label?.trim() || `${original.label} (Copy)`,
      sortOrder: nextSortOrder(siblings),
      committedParams: null,
      committedSnapshot: null,
      activeAttempt: null,
      computeRevision: 0,
      status: "draft",
      staleReason: null,
      resultDatasetId: null,
      provenance: null,
      lastError: null,
      createdAtIso: ts,
      updatedAtIso: ts,
    };

    this.commit({
      ...this.state,
      analyticalModels: [...this.state.analyticalModels, copy],
      selection: { kind: "analytical-model", modelInstanceId: copy.modelInstanceId },
    });
    return copy;
  }

  renameAnalyticalModelInstance(
    modelInstanceId: string,
    nextLabel: string,
    timestampIso?: string,
  ): void {
    const trimmed = nextLabel.trim();
    if (!trimmed) return;
    const ts = timestampIso ?? new Date().toISOString();
    let changed = false;
    const nextModels = this.state.analyticalModels.map((item) => {
      if (item.modelInstanceId !== modelInstanceId || item.label === trimmed) return item;
      changed = true;
      return { ...item, label: trimmed, updatedAtIso: ts };
    });
    if (changed) {
      this.commit({ ...this.state, analyticalModels: nextModels });
    }
  }

  updateAnalyticalModelDraft(
    modelInstanceId: string,
    patch: AnalyticalModelComputeEditPatch,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      applyAnalyticalModelComputeEdit(
        this.getWorkspaceState(),
        modelInstanceId,
        patch,
        timestampIso,
      ),
    );
  }

  updateAnalyticalModelPresentation(
    modelInstanceId: string,
    patch: Partial<AnalyticalReferencePresentation>,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      applyAnalyticalModelPresentationEdit(
        this.getWorkspaceState(),
        modelInstanceId,
        patch,
        timestampIso,
      ),
    );
  }

  beginAnalyticalModelCompute(
    modelInstanceId: string,
    input: BeginAnalyticalModelComputeInput,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      beginAnalyticalModelCompute(this.getWorkspaceState(), modelInstanceId, input, timestampIso),
    );
  }

  markAnalyticalModelComputed(
    modelInstanceId: string,
    input: MarkAnalyticalModelComputedInput,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      markAnalyticalModelComputed(this.getWorkspaceState(), modelInstanceId, input, timestampIso),
    );
  }

  markAnalyticalModelFailed(
    modelInstanceId: string,
    input: MarkComputeFailedInput,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      markAnalyticalModelFailed(this.getWorkspaceState(), modelInstanceId, input, timestampIso),
    );
  }

  cancelAnalyticalModelCompute(
    modelInstanceId: string,
    attemptId?: string,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      cancelAnalyticalModelCompute(
        this.getWorkspaceState(),
        modelInstanceId,
        attemptId,
        timestampIso,
      ),
    );
  }

  revertAnalyticalModel(modelInstanceId: string, timestampIso?: string): void {
    this.commitWorkspace(
      revertAnalyticalModelToCommitted(this.getWorkspaceState(), modelInstanceId, timestampIso),
    );
  }

  deleteAnalyticalModelInstance(modelInstanceId: string): DeleteGuardResult {
    const consumers = listConsumersOfAnalyticalModel(
      this.getWorkspaceState(),
      modelInstanceId,
    );
    if (consumers.length > 0) {
      return {
        ok: false,
        reason: `Cannot delete analytical model while linked or consumed by ${consumers.length} ${consumers.length === 1 ? "analysis" : "analyses"}.`,
        consumers,
      };
    }

    const nextModels = this.state.analyticalModels.filter(
      (item) => item.modelInstanceId !== modelInstanceId,
    );
    if (nextModels.length === this.state.analyticalModels.length) {
      return { ok: true };
    }
    const sel = this.state.selection;
    this.commit({
      ...this.state,
      analyticalModels: nextModels,
      selection:
        sel.kind === "analytical-model" && sel.modelInstanceId === modelInstanceId
          ? { kind: "none" }
          : sel,
    });
    return { ok: true };
  }

  // ==========================================================================
  // Analytical References (`Link` / `Copy` / `Pin`)
  // ==========================================================================

  attachAnalyticalReference(
    instanceId: string,
    reference: AnalyticalReferenceBinding,
    timestampIso?: string,
  ): MutationGuardResult {
    const host = this.state.instances.find((item) => item.instanceId === instanceId);
    if (!host) {
      return { ok: false, reason: `Analysis instance "${instanceId}" not found.` };
    }
    if (reference.bindingMode === "link") {
      if (
        !reference.targetModelInstanceId ||
        !this.state.analyticalModels.some(
          (m) => m.modelInstanceId === reference.targetModelInstanceId,
        )
      ) {
        return {
          ok: false,
          reason: "Link reference requires an existing Analytical Model in this document.",
        };
      }
    } else if (reference.bindingMode === "copy") {
      if (!reference.copiedConfig?.modelId?.trim()) {
        return {
          ok: false,
          reason: "Independent copy reference requires a complete model configuration.",
        };
      }
    } else if (reference.bindingMode === "pin") {
      const snap = reference.pinnedSnapshot;
      const hasValues =
        Boolean(snap?.evaluatedData && Object.keys(snap.evaluatedData).length > 0) ||
        Boolean(snap?.artifactPath?.trim() && snap?.artifactSha256?.trim());
      if (!snap?.provenance?.modelId?.trim() || !hasValues) {
        return {
          ok: false,
          reason:
            "Pinning requires materialized evaluated values or a verified persisted artifact with provenance.",
        };
      }
    }

    const ts = timestampIso ?? new Date().toISOString();
    const clonedRef = deepClone(reference);
    this.commit({
      ...this.state,
      instances: this.state.instances.map((item) =>
        item.instanceId === instanceId
          ? {
              ...item,
              analyticalRefs: [...item.analyticalRefs, clonedRef],
              updatedAtIso: ts,
            }
          : item,
      ),
    });
    return { ok: true };
  }

  updateReferencePresentation(
    instanceId: string,
    referenceId: string,
    patch: Partial<AnalyticalReferencePresentation>,
    timestampIso?: string,
  ): void {
    this.commitWorkspace(
      applyReferencePresentationEdit(
        this.getWorkspaceState(),
        instanceId,
        referenceId,
        patch,
        timestampIso,
      ),
    );
  }

  detachAnalyticalReference(
    instanceId: string,
    referenceId: string,
    timestampIso?: string,
  ): void {
    const ts = timestampIso ?? new Date().toISOString();
    let changed = false;
    const nextInstances = this.state.instances.map((item) => {
      if (item.instanceId !== instanceId) return item;
      const filtered = item.analyticalRefs.filter((ref) => ref.referenceId !== referenceId);
      if (filtered.length === item.analyticalRefs.length) return item;
      changed = true;
      return { ...item, analyticalRefs: filtered, updatedAtIso: ts };
    });
    if (!changed) return;
    const sel = this.state.selection;
    const nextSelection: AnalyzeTreeSelection =
      sel.kind === "analysis-reference" &&
      sel.instanceId === instanceId &&
      sel.referenceId === referenceId
        ? { kind: "analysis-instance", instanceId }
        : sel;
    this.commit({
      ...this.state,
      instances: nextInstances,
      selection: nextSelection,
    });
  }

  // ==========================================================================
  // Folders, Organization & Reordering (never triggers `stale`)
  // ==========================================================================

  createFolder(input: CreateFolderInput): AnalysisFolderNode {
    const folderId = input.folderId?.trim() || nextId("folder");
    const siblings = this.state.folders.filter(
      (f) => f.section === input.section && f.parentFolderId === (input.parentFolderId ?? null),
    );
    const folder: AnalysisFolderNode = {
      folderId,
      label: input.label.trim() || "New Folder",
      section: input.section,
      parentFolderId: input.parentFolderId ?? null,
      sortOrder: nextSortOrder(siblings),
      collapsed: false,
    };

    this.commit({
      ...this.state,
      folders: [...this.state.folders, folder],
      selection: input.select ? { kind: "folder", folderId } : this.state.selection,
    });
    return folder;
  }

  renameFolder(folderId: string, nextLabel: string): void {
    const trimmed = nextLabel.trim();
    if (!trimmed) return;
    let changed = false;
    const nextFolders = this.state.folders.map((folder) => {
      if (folder.folderId !== folderId || folder.label === trimmed) return folder;
      changed = true;
      return { ...folder, label: trimmed };
    });
    if (changed) {
      this.commit({ ...this.state, folders: nextFolders });
    }
  }

  toggleFolderCollapsed(folderId: string, collapsed?: boolean): void {
    let changed = false;
    const nextFolders = this.state.folders.map((folder) => {
      if (folder.folderId !== folderId) return folder;
      const nextValue = collapsed !== undefined ? collapsed : !folder.collapsed;
      if (nextValue === folder.collapsed) return folder;
      changed = true;
      return { ...folder, collapsed: nextValue };
    });
    if (changed) {
      this.commit({ ...this.state, folders: nextFolders });
    }
  }

  /**
   * Deletes a folder and promotes its child folders, instances, and models
   * one level up to `folder.parentFolderId` (Spec 36 §5).
   */
  deleteFolder(folderId: string): void {
    const target = this.state.folders.find((f) => f.folderId === folderId);
    if (!target) return;

    const promotedParentId = target.parentFolderId;
    const nextFolders = this.state.folders
      .filter((f) => f.folderId !== folderId)
      .map((f) =>
        f.parentFolderId === folderId ? { ...f, parentFolderId: promotedParentId } : f,
      );
    const nextInstances = this.state.instances.map((inst) =>
      inst.folderId === folderId ? { ...inst, folderId: promotedParentId } : inst,
    );
    const nextModels = this.state.analyticalModels.map((model) =>
      model.folderId === folderId ? { ...model, folderId: promotedParentId } : model,
    );

    this.commit({
      ...this.state,
      folders: nextFolders,
      instances: nextInstances,
      analyticalModels: nextModels,
      selection:
        this.state.selection.kind === "folder" && this.state.selection.folderId === folderId
          ? { kind: "none" }
          : this.state.selection,
    });
  }

  moveNodeToFolder(
    nodeKind: "analysis-instance" | "analytical-model" | "folder",
    nodeId: string,
    targetFolderId: string | null,
  ): MutationGuardResult {
    if (targetFolderId !== null) {
      const targetFolder = this.state.folders.find((f) => f.folderId === targetFolderId);
      if (!targetFolder) {
        return { ok: false, reason: `Target folder "${targetFolderId}" does not exist.` };
      }
      const requiredSection =
        nodeKind === "analytical-model"
          ? "analytical-models"
          : nodeKind === "analysis-instance"
            ? "analyses"
            : this.state.folders.find((f) => f.folderId === nodeId)?.section;
      if (requiredSection && targetFolder.section !== requiredSection) {
        return {
          ok: false,
          reason: "Cannot move a node into a folder belonging to a different tree section.",
        };
      }
    }

    if (nodeKind === "folder") {
      if (wouldCreateFolderCycle(this.state.folders, nodeId, targetFolderId)) {
        return {
          ok: false,
          reason: "Cannot move a folder inside itself or one of its descendants.",
        };
      }
      const target = this.state.folders.find((f) => f.folderId === nodeId);
      if (!target || target.parentFolderId === targetFolderId) return { ok: true };
      const siblings = this.state.folders.filter(
        (f) => f.section === target.section && f.parentFolderId === targetFolderId,
      );
      this.commit({
        ...this.state,
        folders: this.state.folders.map((f) =>
          f.folderId === nodeId
            ? { ...f, parentFolderId: targetFolderId, sortOrder: nextSortOrder(siblings) }
            : f,
        ),
      });
      return { ok: true };
    }

    if (nodeKind === "analysis-instance") {
      const siblings = this.state.instances.filter((i) => i.folderId === targetFolderId);
      this.commit({
        ...this.state,
        instances: this.state.instances.map((inst) =>
          inst.instanceId === nodeId
            ? { ...inst, folderId: targetFolderId, sortOrder: nextSortOrder(siblings) }
            : inst,
        ),
      });
      return { ok: true };
    }

    const siblings = this.state.analyticalModels.filter((m) => m.folderId === targetFolderId);
    this.commit({
      ...this.state,
      analyticalModels: this.state.analyticalModels.map((model) =>
        model.modelInstanceId === nodeId
          ? { ...model, folderId: targetFolderId, sortOrder: nextSortOrder(siblings) }
          : model,
      ),
    });
    return { ok: true };
  }

  /**
   * Reorders an item within its sibling group (either by `direction: "up" | "down"`
   * or explicit `targetIndex`). Organization never marks any compute status `stale`.
   */
  reorderNode(
    nodeKind: "analysis-instance" | "analytical-model" | "folder",
    nodeId: string,
    move: { readonly direction: "up" | "down" } | { readonly targetIndex: number },
  ): boolean {
    if (nodeKind === "analysis-instance") {
      const target = this.state.instances.find((i) => i.instanceId === nodeId);
      if (!target) return false;
      const siblings = this.state.instances
        .filter((i) => i.folderId === target.folderId)
        .sort((a, b) => a.sortOrder - b.sortOrder || a.instanceId.localeCompare(b.instanceId));
      const reordered = applySiblingReorder(siblings, (i) => i.instanceId === nodeId, move);
      if (!reordered) return false;
      const orderById = new Map(reordered.map((item, idx) => [item.instanceId, idx] as const));
      this.commit({
        ...this.state,
        instances: this.state.instances.map((item) => {
          const nextOrder = orderById.get(item.instanceId);
          return nextOrder !== undefined ? { ...item, sortOrder: nextOrder } : item;
        }),
      });
      return true;
    }

    if (nodeKind === "analytical-model") {
      const target = this.state.analyticalModels.find((m) => m.modelInstanceId === nodeId);
      if (!target) return false;
      const siblings = this.state.analyticalModels
        .filter((m) => m.folderId === target.folderId)
        .sort(
          (a, b) =>
            a.sortOrder - b.sortOrder || a.modelInstanceId.localeCompare(b.modelInstanceId),
        );
      const reordered = applySiblingReorder(
        siblings,
        (m) => m.modelInstanceId === nodeId,
        move,
      );
      if (!reordered) return false;
      const orderById = new Map(
        reordered.map((item, idx) => [item.modelInstanceId, idx] as const),
      );
      this.commit({
        ...this.state,
        analyticalModels: this.state.analyticalModels.map((item) => {
          const nextOrder = orderById.get(item.modelInstanceId);
          return nextOrder !== undefined ? { ...item, sortOrder: nextOrder } : item;
        }),
      });
      return true;
    }

    const target = this.state.folders.find((f) => f.folderId === nodeId);
    if (!target) return false;
    const siblings = this.state.folders
      .filter((f) => f.section === target.section && f.parentFolderId === target.parentFolderId)
      .sort((a, b) => a.sortOrder - b.sortOrder || a.folderId.localeCompare(b.folderId));
    const reordered = applySiblingReorder(siblings, (f) => f.folderId === nodeId, move);
    if (!reordered) return false;
    const orderById = new Map(reordered.map((item, idx) => [item.folderId, idx] as const));
    this.commit({
      ...this.state,
      folders: this.state.folders.map((item) => {
        const nextOrder = orderById.get(item.folderId);
        return nextOrder !== undefined ? { ...item, sortOrder: nextOrder } : item;
      }),
    });
    return true;
  }

  /**
   * Atomically instantiates a starter/custom template into a new folder and N draft
   * instances in ONE store update. Structural errors roll back with zero state changes.
   */
  instantiateTemplate(
    template: AnalyzeStarterTemplate,
    options?: {
      readonly source?: AnalysisSource | null;
      readonly sourceRevision?: string | null;
      readonly folderLabel?: string;
      readonly parentFolderId?: string | null;
      readonly targetScope?: AnalysisTargetScope;
      readonly isModuleRegistered?: (moduleId: AnalyzeModuleId) => boolean;
      readonly timestampIso?: string;
    },
  ):
    | {
        readonly ok: true;
        readonly folder: AnalysisFolderNode;
        readonly instances: readonly AnalysisInstance[];
        readonly warnings: readonly string[];
      }
    | { readonly ok: false; readonly error: string } {
    const existingRootFolders = this.state.folders.filter(
      (f) => f.section === "analyses" && f.parentFolderId === (options?.parentFolderId ?? null),
    ).length;

    const planned = planTemplateInstantiation({
      template,
      source: options?.source ?? null,
      sourceRevision:
        options?.sourceRevision !== undefined
          ? options.sourceRevision
          : options?.source
            ? (this.state.sourceRevisions[options.source.id] ?? null)
            : null,
      folderLabel: options?.folderLabel,
      parentFolderId: options?.parentFolderId ?? null,
      targetScope: options?.targetScope,
      existingFolderCount: existingRootFolders,
      idFactory: nextId,
      timestampIso: options?.timestampIso,
      isModuleRegistered: options?.isModuleRegistered,
    });

    if (!planned.ok) {
      return planned;
    }

    const firstInstance = planned.instances[0];
    this.commit({
      ...this.state,
      folders: [...this.state.folders, planned.folder],
      instances: [...this.state.instances, ...planned.instances],
      selection: firstInstance
        ? {
            kind: "analysis-instance",
            instanceId: firstInstance.instanceId,
            viewId: firstInstance.activeViewId,
          }
        : { kind: "folder", folderId: planned.folder.folderId },
      openNotice:
        planned.warnings.length > 0
          ? {
              code: "template_warning",
              title: `${planned.folder.label} created as drafts`,
              message: planned.warnings.join(" "),
            }
          : null,
    });

    return planned;
  }
}

function applySiblingReorder<T>(
  siblings: readonly T[],
  matches: (item: T) => boolean,
  move: { readonly direction: "up" | "down" } | { readonly targetIndex: number },
): T[] | null {
  const fromIndex = siblings.findIndex(matches);
  if (fromIndex < 0) return null;
  const rawTarget =
    "direction" in move
      ? move.direction === "up"
        ? fromIndex - 1
        : fromIndex + 1
      : move.targetIndex;
  const toIndex = Math.max(0, Math.min(siblings.length - 1, rawTarget));
  if (toIndex === fromIndex) return null;
  const next = [...siblings];
  const [moved] = next.splice(fromIndex, 1);
  next.splice(toIndex, 0, moved!);
  return next;
}

export function createAnalyzeWorkspaceStore(
  initialPatch?: Partial<AnalyzeWorkspaceState>,
): AnalyzeWorkspaceStore {
  return new AnalyzeWorkspaceStore(initialPatch);
}

export const analyzeWorkspaceStore = new AnalyzeWorkspaceStore();

// ============================================================================
// Pure Derived Selectors (Spec 36 §5)
// ============================================================================

export function selectActiveInstanceId(state: AnalyzeWorkspaceState): string | null {
  if (state.selection.kind === "analysis-instance") return state.selection.instanceId;
  if (state.selection.kind === "analysis-reference") return state.selection.instanceId;
  return null;
}

export function selectActiveInstance(state: AnalyzeWorkspaceState): AnalysisInstance | null {
  const id = selectActiveInstanceId(state);
  if (!id) return null;
  return state.instances.find((item) => item.instanceId === id) ?? null;
}

export function selectActiveModuleId(state: AnalyzeWorkspaceState): AnalyzeModuleId | null {
  return selectActiveInstance(state)?.moduleId ?? null;
}

export function selectActiveSource(state: AnalyzeWorkspaceState): AnalysisSource | null {
  const sel = state.selection;
  if (sel.kind === "source") {
    return state.sources.find((s) => s.id === sel.sourceId) ?? null;
  }
  if (sel.kind === "solver-result") {
    return state.sources.find((s) => s.id === sel.sourceId) ?? null;
  }
  const inst = selectActiveInstance(state);
  if (inst?.sourceId) {
    return state.sources.find((s) => s.id === inst.sourceId) ?? null;
  }
  return null;
}

export function selectActiveSolverResult(
  state: AnalyzeWorkspaceRuntimeState,
): {
  readonly stage: SolverResultStageNode;
  readonly productId: string | null;
} | null {
  const sel = state.selection;
  if (sel.kind !== "solver-result") return null;
  const stage =
    state.solverResults.find(
      (node) => node.sourceId === sel.sourceId && node.stageId === sel.stageId,
    ) ?? null;
  if (!stage) return null;
  return {
    stage,
    productId:
      sel.productId ??
      state.lastProductBySolverStageKey[`${sel.sourceId}::${sel.stageId}`] ??
      stage.products.find((p) => p.status !== "unavailable")?.productId ??
      stage.products[0]?.productId ??
      null,
  };
}

export function selectActiveAnalyticalModel(
  state: AnalyzeWorkspaceState,
): AnalyticalModelInstance | null {
  const sel = state.selection;
  if (sel.kind === "analytical-model") {
    return (
      state.analyticalModels.find(
        (m) => m.modelInstanceId === sel.modelInstanceId,
      ) ?? null
    );
  }
  return null;
}

export function selectActiveFolder(state: AnalyzeWorkspaceState): AnalysisFolderNode | null {
  const sel = state.selection;
  if (sel.kind === "folder") {
    return state.folders.find((f) => f.folderId === sel.folderId) ?? null;
  }
  return null;
}

export function selectActiveReference(
  state: AnalyzeWorkspaceState,
): { readonly instance: AnalysisInstance; readonly reference: AnalyticalReferenceBinding } | null {
  const sel = state.selection;
  if (sel.kind !== "analysis-reference") return null;
  const instance = state.instances.find(
    (item) => item.instanceId === sel.instanceId,
  );
  if (!instance) return null;
  const reference = instance.analyticalRefs.find(
    (ref) => ref.referenceId === sel.referenceId,
  );
  if (!reference) return null;
  return { instance, reference };
}

// ============================================================================
// SSR-safe React Hooks
// ============================================================================

export interface UseAnalyzeWorkspaceSelectorOptions<T> {
  readonly store?: AnalyzeWorkspaceStore;
  readonly isEqual?: (previous: T, next: T) => boolean;
}

export function useAnalyzeWorkspaceStore(
  explicitStore?: AnalyzeWorkspaceStore,
): AnalyzeWorkspaceStore {
  const kernel = useContext(KernelContext);
  return explicitStore ?? kernel?.analyzeWorkspace ?? analyzeWorkspaceStore;
}

export function useAnalyzeWorkspaceSelector<T>(
  selector: (state: AnalyzeWorkspaceRuntimeState) => T,
  options: UseAnalyzeWorkspaceSelectorOptions<T> = {},
): T {
  const store = useAnalyzeWorkspaceStore(options.store);
  const isEqual = options.isEqual ?? Object.is;
  const selectedRef = useRef<{ selected: T } | null>(null);

  const subscribe = useCallback(
    (onStoreChange: () => void) => store.subscribe(onStoreChange),
    [store],
  );

  const getSelectedSnapshot = useCallback(() => {
    const selected = selector(store.get());
    const previous = selectedRef.current;
    if (previous && isEqual(previous.selected, selected)) {
      return previous.selected;
    }
    selectedRef.current = { selected };
    return selected;
  }, [isEqual, selector, store]);

  return useSyncExternalStore(subscribe, getSelectedSnapshot, getSelectedSnapshot);
}
