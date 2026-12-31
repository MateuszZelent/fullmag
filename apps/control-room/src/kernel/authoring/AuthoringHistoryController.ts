import type {
  AuthoringTransactionRequest,
  AuthoringTransactionResponse,
  JsonObject,
  RequestOptions,
  SceneResource,
} from "../api/apiTypes";
import { MODEL_SCENE_PATH } from "../api/apiPaths";
import { isScriptRestoreHistoryExpiredError } from "../api/ControlRoomApi";
import type { ResourceInvalidationController } from "../resources/ResourceInvalidationController";
import type { Selection } from "../selection/selectionTypes";
import {
  invalidateAuthoringMutationDependents,
} from "./authoringMutationInvalidation";
import { publishCommittedSceneResource } from "../resources/geometryLifecycleResources";
import { sceneDocumentPayload, scenePhysicsSignature, sceneWithCurrentAnalysis } from "./sceneDocumentPayload";
export { sceneDocumentPayload } from "./sceneDocumentPayload";

export const AUTHORING_HISTORY_MAX_ENTRIES = 50;

export interface AuthoringHistoryPairedRestoreRequest {
  readonly expected_scene_revision: number;
  readonly expected_script_revision: number | null;
  readonly scene_document: JsonObject;
  readonly applied_source: string;
  readonly applied_source_sha256: string;
  readonly target_scene_revision?: number | null;
  readonly direction: "undo" | "redo";
}

export interface AuthoringHistoryPairedRestoreResponse {
  readonly committed_scene: SceneResource;
  readonly scene_revision: number;
  readonly script_revision: number;
  readonly applied_source: string;
  readonly applied_source_sha256: string;
}

export type AuthoringHistoryPairedRestorer = (
  request: AuthoringHistoryPairedRestoreRequest,
  options?: RequestOptions,
) => Promise<AuthoringHistoryPairedRestoreResponse>;

export interface AuthoringHistoryRestoredScriptEvent {
  readonly appliedSource: string;
  readonly appliedSourceSha256: string;
  readonly sceneRevision: number;
  readonly scriptRevision: number;
  readonly direction: "undo" | "redo";
}

export type AuthoringHistoryScriptRestoredListener = (
  event: AuthoringHistoryRestoredScriptEvent,
) => void;

export interface AuthoringHistoryScriptSnapshot {
  readonly appliedSource: string;
  readonly appliedSourceSha256: string;
  readonly sceneRevision: number | null;
  readonly scriptRevision: number;
  readonly unpatchedSceneDrift: boolean;
}

export type AuthoringHistoryScriptSnapshotProvider = () =>
  | AuthoringHistoryScriptSnapshot
  | null;

export interface AuthoringHistoryCommittedScriptPatch {
  readonly sceneRevision: number;
  readonly scriptAfter: string;
  readonly scriptAfterSha256: string;
  readonly scriptRevision: number;
}

export interface AuthoringHistoryApi {
  /** Production clients scope cache writes; omitted by lightweight compatibility adapters. */
  resourceCacheScope?: string;
  model: {
    scene(options?: RequestOptions): Promise<SceneResource>;
    commitTransaction(
      transaction: AuthoringTransactionRequest,
      options?: RequestOptions,
    ): Promise<AuthoringTransactionResponse>;
    /** Optional paired SceneDocument + S2_applied restore adapter (ADR 0091). */
    restorePairedScript?: AuthoringHistoryPairedRestorer;
  };
}

export interface AuthoringHistoryRecord {
  before: SceneResource;
  after: SceneResource;
  beforeWorkspaceState?: AuthoringHistoryWorkspaceState | null;
  afterWorkspaceState?: AuthoringHistoryWorkspaceState | null;
  committedRevision?: number | null;
  label: string;
  /** Exact historical S2_applied script bytes before the mutation (comments/formatting preserved). */
  scriptBefore?: string | null;
  /** Exact S2_applied script bytes after the mutation. */
  scriptAfter?: string | null;
  scriptBeforeSha256?: string | null;
  scriptAfterSha256?: string | null;
  sceneRevisionBefore?: number | null;
  sceneRevisionAfter?: number | null;
  scriptRevisionBefore?: number | null;
  scriptRevisionAfter?: number | null;
}

export interface AuthoringHistoryWorkspaceState {
  selection: Selection | null;
}

export interface AuthoringHistoryWorkspaceTransition {
  expected: AuthoringHistoryWorkspaceState;
  restore: AuthoringHistoryWorkspaceState;
  scene: SceneResource;
}

export type AuthoringHistoryWorkspaceRestorer = (
  transition: AuthoringHistoryWorkspaceTransition,
) => void;

export interface AuthoringHistorySnapshot {
  canRedo: boolean;
  canUndo: boolean;
  redoLabel: string | null;
  undoLabel: string | null;
  pending: boolean;
}

export interface AuthoringHistoryCommandResult {
  message: string;
  status: "completed" | "failed" | "cancelled" | "pending";
}

interface HistoryEntry {
  after: JsonObject;
  afterWorkspaceState: AuthoringHistoryWorkspaceState | null;
  before: JsonObject;
  beforeWorkspaceState: AuthoringHistoryWorkspaceState | null;
  currentRevision: number;
  currentPhysicalSignature: string;
  currentScriptRevision: number | null;
  id: string;
  label: string;
  sceneRevisionBefore: number | null;
  sceneRevisionAfter: number | null;
  scriptBefore: string | null;
  scriptAfter: string | null;
  scriptBeforeSha256: string | null;
  scriptAfterSha256: string | null;
}

function cloneWorkspaceState(
  state: AuthoringHistoryWorkspaceState | null | undefined,
): AuthoringHistoryWorkspaceState | null {
  if (!state) return null;
  return {
    selection: state.selection ? structuredClone(state.selection) : null,
  };
}

function sceneRevision(scene: SceneResource): number | null {
  const revision = scene.scene_revision ?? scene.revision;
  return typeof revision === "number" && Number.isFinite(revision)
    ? revision
    : null;
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function formatRestoreError(
  operation: "Undo" | "Redo",
  error: unknown,
): string {
  if (isScriptRestoreHistoryExpiredError(error)) {
    return `${operation} unavailable: this historical script snapshot expired from server history or the bound script changed. Re-apply the script to continue.`;
  }
  return `${operation} failed: ${errorMessage(error)}`;
}

/**
 * Revision-fenced semantic history for canonical authoring transactions.
 *
 * History entries contain complete SceneDocument snapshots, while undo and
 * redo are committed through the API's replace_scene transaction. This keeps
 * the operation observable to the same resource/revision machinery as any
 * other authoring mutation and refuses to overwrite a newer external edit.
 */
export class AuthoringHistoryController {
  private readonly listeners = new Set<() => void>();
  private readonly undoStack: HistoryEntry[] = [];
  private readonly redoStack: HistoryEntry[] = [];
  private sequence = 0;
  private historyGeneration = 0;
  private pending = false;
  private pairedSnapshotRestorer: AuthoringHistoryPairedRestorer | null = null;
  private scriptRestoredListener: AuthoringHistoryScriptRestoredListener | null = null;
  private scriptSnapshotProvider: AuthoringHistoryScriptSnapshotProvider | null = null;
  private readonly committedScriptsBySceneRevision = new Map<
    number,
    AuthoringHistoryCommittedScriptPatch
  >();

  constructor(
    private readonly api: AuthoringHistoryApi,
    private readonly resources: ResourceInvalidationController,
  ) {}

  /**
   * Injects the atomic server-side paired SceneDocument + S2_applied restore
   * hook (`POST /v2/sessions/current/model/script/restore`, ADR 0091).
   */
  setPairedSnapshotRestorer(
    restorer: AuthoringHistoryPairedRestorer | null,
    onScriptRestored?: AuthoringHistoryScriptRestoredListener | null,
  ): void {
    this.pairedSnapshotRestorer = restorer;
    if (onScriptRestored !== undefined) {
      this.scriptRestoredListener = onScriptRestored;
    }
  }

  /**
   * Injects a lightweight read-only snapshot provider for the live synced
   * `S2_applied` script state so global UI Inspector mutations record paired
   * `{ scene, script }` snapshots and `Ctrl+Z` invokes `/model/script/restore`.
   */
  setScriptSnapshotProvider(
    provider: AuthoringHistoryScriptSnapshotProvider | null,
  ): void {
    this.scriptSnapshotProvider = provider;
  }

  captureCurrentScriptSnapshot(): AuthoringHistoryScriptSnapshot | null {
    return this.scriptSnapshotProvider?.() ?? null;
  }

  /**
   * Attaches the post-patch `S2_applied` snapshot for a UI Inspector mutation
   * whose surgical `/model/script/patch` completed asynchronously after
   * `history.record(...)` (or caches it briefly if `/patch` completed first).
   */
  attachCommittedScriptForSceneRevision(
    patch: AuthoringHistoryCommittedScriptPatch,
  ): boolean {
    if (!Number.isFinite(patch.sceneRevision)) return false;
    this.committedScriptsBySceneRevision.set(patch.sceneRevision, patch);
    if (this.committedScriptsBySceneRevision.size > 16) {
      const oldestKey = this.committedScriptsBySceneRevision.keys().next().value;
      if (oldestKey !== undefined) {
        this.committedScriptsBySceneRevision.delete(oldestKey);
      }
    }
    this.syncScriptRevision(patch.scriptRevision);

    let attached = false;
    for (let i = this.undoStack.length - 1; i >= 0; i -= 1) {
      const entry = this.undoStack[i]!;
      if (entry.sceneRevisionAfter === patch.sceneRevision) {
        entry.scriptAfter = patch.scriptAfter;
        entry.scriptAfterSha256 = patch.scriptAfterSha256;
        if (
          entry.currentScriptRevision === null ||
          patch.scriptRevision > entry.currentScriptRevision
        ) {
          entry.currentScriptRevision = patch.scriptRevision;
        }
        attached = true;
        break;
      }
    }
    return attached;
  }

  getStackDepth(): { readonly undo: number; readonly redo: number } {
    return { undo: this.undoStack.length, redo: this.redoStack.length };
  }

  getSnapshot = (): AuthoringHistorySnapshot => ({
    canRedo: this.redoStack.length > 0 && !this.pending,
    canUndo: this.undoStack.length > 0 && !this.pending,
    redoLabel: this.redoStack.at(-1)?.label ?? null,
    undoLabel: this.undoStack.at(-1)?.label ?? null,
    pending: this.pending,
  });

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  canUndo(): boolean {
    return this.undoStack.length > 0 && !this.pending;
  }

  canRedo(): boolean {
    return this.redoStack.length > 0 && !this.pending;
  }

  getGeneration(): number {
    return this.historyGeneration;
  }

  record(record: AuthoringHistoryRecord): void {
    const revision =
      record.committedRevision ??
      record.sceneRevisionAfter ??
      sceneRevision(record.after);
    if (revision === null || revision === undefined) return;

    if (this.undoStack.length >= AUTHORING_HISTORY_MAX_ENTRIES) {
      this.undoStack.splice(
        0,
        this.undoStack.length - AUTHORING_HISTORY_MAX_ENTRIES + 1,
      );
    }

    const committedPatch = this.committedScriptsBySceneRevision.get(revision);
    const resolvedScriptAfter =
      record.scriptAfter ?? committedPatch?.scriptAfter ?? null;
    const resolvedScriptAfterSha256 =
      record.scriptAfterSha256 ?? committedPatch?.scriptAfterSha256 ?? null;
    const resolvedScriptRevisionAfter =
      record.scriptRevisionAfter ?? committedPatch?.scriptRevision ?? null;

    this.undoStack.push({
      after: sceneDocumentPayload(record.after),
      afterWorkspaceState: cloneWorkspaceState(record.afterWorkspaceState),
      before: sceneDocumentPayload(record.before),
      beforeWorkspaceState: cloneWorkspaceState(record.beforeWorkspaceState),
      currentRevision: revision,
      currentPhysicalSignature: scenePhysicsSignature(record.after),
      currentScriptRevision: resolvedScriptRevisionAfter,
      id: `authoring-history-${++this.sequence}`,
      label: record.label,
      sceneRevisionBefore: record.sceneRevisionBefore ?? sceneRevision(record.before),
      sceneRevisionAfter: record.sceneRevisionAfter ?? revision,
      scriptBefore: record.scriptBefore ?? null,
      scriptAfter: resolvedScriptAfter,
      scriptBeforeSha256: record.scriptBeforeSha256 ?? null,
      scriptAfterSha256: resolvedScriptAfterSha256,
    });
    this.redoStack.length = 0;
    this.notify();
  }

  /**
   * Advances the tracked `currentScriptRevision` on active undo/redo fence
   * tips after a non-scene script mutation (e.g. `POST /model/script/save` or
   * surgical `/patch`) bumps `script_revision` without advancing `scene_revision`.
   */
  syncScriptRevision(nextScriptRevision: number): void {
    if (!Number.isFinite(nextScriptRevision)) return;
    const topUndo = this.undoStack.at(-1);
    if (
      topUndo &&
      (topUndo.currentScriptRevision === null ||
        nextScriptRevision > topUndo.currentScriptRevision)
    ) {
      topUndo.currentScriptRevision = nextScriptRevision;
    }
    const topRedo = this.redoStack.at(-1);
    if (
      topRedo &&
      (topRedo.currentScriptRevision === null ||
        nextScriptRevision > topRedo.currentScriptRevision)
    ) {
      topRedo.currentScriptRevision = nextScriptRevision;
    }
  }

  clear(): void {
    // Even an empty stack can have an immediate mutation awaiting its ACK.
    this.historyGeneration += 1;
    this.undoStack.length = 0;
    this.redoStack.length = 0;
    this.committedScriptsBySceneRevision.clear();
    this.notify();
  }

  async undo(
    sessionScopeKey?: string | null,
    restoreWorkspace?: AuthoringHistoryWorkspaceRestorer,
  ): Promise<AuthoringHistoryCommandResult> {
    const entry = this.undoStack.at(-1);
    if (!entry) {
      return { message: "Nothing to undo.", status: "cancelled" };
    }
    if (this.pending) {
      return {
        message: "Another authoring history operation is still pending.",
        status: "pending",
      };
    }

    this.pending = true;
    const operationGeneration = this.historyGeneration;
    this.notify();
    try {
      const current = await this.currentScene(sessionScopeKey);
      const currentRevision = current.revision;
      if (this.historyGeneration !== operationGeneration) {
        return this.cancelled("Undo");
      }
      if (currentRevision !== entry.currentRevision &&
          scenePhysicsSignature(current.scene) !== entry.currentPhysicalSignature) {
        return this.externalChange(
          `Undo stopped: the scene changed outside history at revision ${currentRevision}.`,
        );
      }

      const response = await this.restoreEntry(
        entry,
        "undo",
        currentRevision,
        operationGeneration,
        sessionScopeKey,
        current.scene,
      );
      if (!response || this.historyGeneration !== operationGeneration) {
        return this.cancelled("Undo");
      }
      this.undoStack.pop();
      entry.currentRevision = response.sceneRevision;
      entry.currentPhysicalSignature = scenePhysicsSignature(response.committedScene);
      if (response.scriptRevision !== null) {
        entry.currentScriptRevision = response.scriptRevision;
      }
      this.redoStack.push(entry);
      const nextUndo = this.undoStack.at(-1);
      if (nextUndo) {
        nextUndo.currentRevision = response.sceneRevision;
        nextUndo.currentPhysicalSignature = scenePhysicsSignature(response.committedScene);
        if (response.scriptRevision !== null) {
          nextUndo.currentScriptRevision = response.scriptRevision;
        }
      }
      this.notifyWorkspaceRestore(
        restoreWorkspace,
        response.committedScene,
        entry.afterWorkspaceState,
        entry.beforeWorkspaceState,
      );
      return {
        message: `Undid ${entry.label}.`,
        status: "completed",
      };
    } catch (error) {
      return { message: formatRestoreError("Undo", error), status: "failed" };
    } finally {
      this.pending = false;
      this.notify();
    }
  }

  async redo(
    sessionScopeKey?: string | null,
    restoreWorkspace?: AuthoringHistoryWorkspaceRestorer,
  ): Promise<AuthoringHistoryCommandResult> {
    const entry = this.redoStack.at(-1);
    if (!entry) {
      return { message: "Nothing to redo.", status: "cancelled" };
    }
    if (this.pending) {
      return {
        message: "Another authoring history operation is still pending.",
        status: "pending",
      };
    }

    this.pending = true;
    const operationGeneration = this.historyGeneration;
    this.notify();
    try {
      const current = await this.currentScene(sessionScopeKey);
      const currentRevision = current.revision;
      if (this.historyGeneration !== operationGeneration) {
        return this.cancelled("Redo");
      }
      if (currentRevision !== entry.currentRevision &&
          scenePhysicsSignature(current.scene) !== entry.currentPhysicalSignature) {
        return this.externalChange(
          `Redo stopped: the scene changed outside history at revision ${currentRevision}.`,
        );
      }

      const response = await this.restoreEntry(
        entry,
        "redo",
        currentRevision,
        operationGeneration,
        sessionScopeKey,
        current.scene,
      );
      if (!response || this.historyGeneration !== operationGeneration) {
        return this.cancelled("Redo");
      }
      this.redoStack.pop();
      entry.currentRevision = response.sceneRevision;
      entry.currentPhysicalSignature = scenePhysicsSignature(response.committedScene);
      if (response.scriptRevision !== null) {
        entry.currentScriptRevision = response.scriptRevision;
      }
      this.undoStack.push(entry);
      const nextRedo = this.redoStack.at(-1);
      if (nextRedo) {
        nextRedo.currentRevision = response.sceneRevision;
        nextRedo.currentPhysicalSignature = scenePhysicsSignature(response.committedScene);
        if (response.scriptRevision !== null) {
          nextRedo.currentScriptRevision = response.scriptRevision;
        }
      }
      this.notifyWorkspaceRestore(
        restoreWorkspace,
        response.committedScene,
        entry.beforeWorkspaceState,
        entry.afterWorkspaceState,
      );
      return {
        message: `Redid ${entry.label}.`,
        status: "completed",
      };
    } catch (error) {
      return { message: formatRestoreError("Redo", error), status: "failed" };
    } finally {
      this.pending = false;
      this.notify();
    }
  }

  private async currentScene(sessionScopeKey?: string | null): Promise<{ revision: number; scene: SceneResource }> {
    const options = sessionScopeKey ? { sessionScopeKey } : undefined;
    const scene = await this.api.model.scene(options);
    const revision = sceneRevision(scene);
    if (revision === null) {
      throw new Error("The canonical scene revision is unavailable.");
    }
    return { revision, scene };
  }

  private notifyWorkspaceRestore(
    restoreWorkspace: AuthoringHistoryWorkspaceRestorer | undefined,
    scene: SceneResource,
    expected: AuthoringHistoryWorkspaceState | null,
    restore: AuthoringHistoryWorkspaceState | null,
  ): void {
    if (!restoreWorkspace || !expected || !restore) return;
    try {
      restoreWorkspace({ expected, restore, scene });
    } catch {
      // Workspace restoration is best-effort and cannot undo a committed scene restore.
    }
  }

  private async restoreEntry(
    entry: HistoryEntry,
    direction: "undo" | "redo",
    baseRevision: number,
    operationGeneration: number,
    sessionScopeKey: string | null | undefined,
    currentScene: SceneResource,
  ): Promise<{
    readonly committedScene: SceneResource;
    readonly sceneRevision: number;
    readonly scriptRevision: number | null;
  } | null> {
    const targetScene = direction === "undo" ? entry.before : entry.after;
    const targetScript = direction === "undo" ? entry.scriptBefore : entry.scriptAfter;
    const targetScriptSha256 =
      direction === "undo" ? entry.scriptBeforeSha256 : entry.scriptAfterSha256;
    const targetSceneRevision =
      direction === "undo" ? entry.sceneRevisionBefore : entry.sceneRevisionAfter;
    const pairedRestorer =
      this.pairedSnapshotRestorer ?? this.api.model.restorePairedScript;
    const options = sessionScopeKey ? { sessionScopeKey } : undefined;

    if (
      pairedRestorer &&
      targetScript !== null &&
      targetScriptSha256 !== null
    ) {
      const response = await pairedRestorer(
        {
          expected_scene_revision: baseRevision,
          expected_script_revision: entry.currentScriptRevision,
          scene_document: targetScene,
          applied_source: targetScript,
          applied_source_sha256: targetScriptSha256,
          target_scene_revision: targetSceneRevision,
          direction,
        },
        options,
      );
      if (!Number.isFinite(response.scene_revision)) {
        throw new Error("The paired script restore ACK omitted a valid scene revision.");
      }
      if (this.historyGeneration !== operationGeneration) {
        return null;
      }
      publishCommittedSceneResource(
        this.resources,
        response.committed_scene,
        response.scene_revision,
        undefined,
        false,
        sessionScopeKey,
        this.api.resourceCacheScope,
      );
      for (const kind of ["geometry", "magnetization", "material", "interaction"] as const) {
        invalidateAuthoringMutationDependents(
          this.resources,
          kind,
          response.scene_revision,
        );
      }
      this.scriptRestoredListener?.({
        appliedSource: response.applied_source,
        appliedSourceSha256: response.applied_source_sha256,
        sceneRevision: response.scene_revision,
        scriptRevision: response.script_revision,
        direction,
      });
      return {
        committedScene: response.committed_scene,
        sceneRevision: response.scene_revision,
        scriptRevision: response.script_revision,
      };
    }

    const response = await this.restore(
      sceneWithCurrentAnalysis(targetScene, currentScene),
      baseRevision,
      operationGeneration,
      sessionScopeKey,
    );
    if (!response) return null;
    return {
      committedScene: response.committed_scene,
      sceneRevision: response.scene_revision,
      scriptRevision: null,
    };
  }

  private async restore(
    scene: JsonObject,
    baseRevision: number,
    operationGeneration: number,
    sessionScopeKey?: string | null,
  ): Promise<AuthoringTransactionResponse | null> {
    const options = sessionScopeKey ? { sessionScopeKey } : undefined;
    const response = await this.api.model.commitTransaction({
      base_revision: baseRevision,
      kind: "replace_scene",
      scene,
    }, options);
    if (!Number.isFinite(response.scene_revision)) {
      throw new Error("The replace_scene ACK omitted a valid scene revision.");
    }
    if (this.historyGeneration !== operationGeneration) {
      return null;
    }
    publishCommittedSceneResource(
      this.resources,
      response.committed_scene,
      response.scene_revision,
      undefined,
      false,
      sessionScopeKey,
      this.api.resourceCacheScope,
    );
    for (const kind of ["geometry", "magnetization", "material", "interaction"] as const) {
      invalidateAuthoringMutationDependents(
        this.resources,
        kind,
        response.scene_revision,
      );
    }
    return response;
  }

  private cancelled(
    operation: "Undo" | "Redo",
  ): AuthoringHistoryCommandResult {
    return {
      message: `${operation} cancelled because authoring history was cleared while the operation was pending.`,
      status: "cancelled",
    };
  }

  private externalChange(message: string): AuthoringHistoryCommandResult {
    return { message, status: "failed" };
  }

  private notify(): void {
    for (const listener of this.listeners) listener();
  }
}

export const AUTHORING_HISTORY_SCENE_RESOURCE_KEY = MODEL_SCENE_PATH;
