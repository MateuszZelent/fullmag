import { resolveSyncedAppliedScriptSource } from "@/modules/script-editor/public";

import type {
  ProjectArchiveRequest,
  ProjectAuthoringUpdateRequest,
  ProjectCreateRequest,
  ProjectDocumentResource,
  ProjectFromScriptRequest,
  ProjectFromScriptResource,
  ProjectServerRecordOutcomeRequest,
  ProjectServerSaveRequest,
  ProjectServerSaveResource,
  ScriptFidelityResource,
  ServerProjectDocumentResource,
  ServerProjectOpenPathRequest,
  ServerProjectUploadOptions,
  ServerProjectUploadResponse,
  StreamingUploadHandle,
  WorkspaceLimitsPatch,
  WorkspaceLimitsResource,
} from "../api/apiTypes";
import type { ControlRoomApi } from "../api/ControlRoomApi";
import {
  cloneBoundedProjectJsonObject,
  validateProjectDocumentResource,
  validateServerProjectDocumentResource,
  type ManagedProjectDocumentResource,
} from "./ProjectDocumentValidation";
import type { RunOutcomePreview, RunOutcomeRecord } from "./runOutcome";
import {
  submitWithImportLimitConsent,
  type ScriptImportLimitConfirmation,
} from "./ImportLimitConsent";

const DEFAULT_PROJECT_NAME = "Untitled project";
const DEFAULT_PROJECT_FILE_NAME = "fullmag-project.fms";

export type { ManagedProjectDocumentResource } from "./ProjectDocumentValidation";

export type ProjectStorageLocation =
  | {
      readonly kind: "server";
      readonly path: string;
      readonly workspaceItemId?: string | null;
    }
  | {
      readonly kind: "local_host";
      readonly path: string;
    }
  | null;

export interface ProjectArchiveSource {
  readonly bytes: Uint8Array;
  readonly fileName: string;
  readonly hostPath?: string;
}

export interface ProjectServerOpenSource {
  readonly path?: string | null;
  readonly workspaceItemId?: string | null;
  readonly includeArchiveBase64?: boolean;
}

export interface ProjectSaveToServerOptions {
  readonly targetPath?: string;
  readonly name?: string;
  readonly saveAs?: boolean;
  readonly overwrite?: boolean;
  readonly forceReplaceDifferentProject?: boolean;
}

export interface ProjectDocumentControllerOptions {
  readonly captureWorkspace?: () => Record<string, unknown>;
  /**
   * Fail-closed desktop filesystem gate supplied by `KernelProvider` from
   * `canUseLocalDesktopFs(runtimeContext.getSnapshot())`. When omitted (e.g.
   * isolated unit tests), falls back to checking `tauriInvoke()`.
   */
  readonly canUseLocalDesktopFs?: () => boolean;
}

export type TauriInvoke = <T = unknown>(
  command: string,
  args?: Record<string, unknown>,
) => Promise<T>;

interface TauriProjectOpenArchive {
  readonly path: string;
  readonly file_name: string;
  readonly archive_base64: string;
}

interface PendingRunOutcome {
  readonly projectId: string;
  readonly preview?: RunOutcomePreview;
  readonly run: RunOutcomeRecord;
}

export type RecordRunOutcomeResult = "recorded" | "queued" | "skipped" | "failed";

type ProjectDocumentOperation =
  | "create"
  | "open"
  | "save"
  | "authoring"
  | "outcome";

interface TauriProjectSaveSummary {
  readonly path: string;
  readonly project_id?: string;
  readonly revision?: number;
  readonly source_hash?: string | null;
}

declare global {
  interface Window {
    __TAURI__?: {
      core?: {
        invoke?: TauriInvoke;
      };
    };
  }
}

export type ProjectDocumentSnapshot =
  | {
      readonly error: null;
      readonly resource: null;
      readonly state: "empty";
      readonly fileName: null;
      readonly hostPath: null;
      readonly storageLocation: null;
    }
  | {
      readonly error: null;
      readonly resource: ManagedProjectDocumentResource | null;
      readonly state: "loading";
      readonly fileName: string | null;
      readonly hostPath: string | null;
      readonly storageLocation: ProjectStorageLocation;
    }
  | {
      readonly error: string;
      readonly resource: ManagedProjectDocumentResource | null;
      readonly state: "error";
      readonly fileName: string | null;
      readonly hostPath: string | null;
      readonly storageLocation: ProjectStorageLocation;
    }
  | {
      readonly error: null;
      readonly resource: ManagedProjectDocumentResource;
      readonly state: "ready";
      readonly fileName: string;
      readonly hostPath: string | null;
      readonly storageLocation: ProjectStorageLocation;
    };

/**
 * What the last script import produced, kept beside (not inside) the document
 * snapshot so it survives later saves and authoring updates until dismissed or
 * until another project replaces it.
 */
export interface ScriptImportNotice {
  readonly projectId: string;
  readonly projectName: string;
  readonly scriptName: string;
  readonly sha256: string;
  readonly origin: string;
  readonly fidelity: ScriptFidelityResource;
}

export interface ProjectDocumentApi {
  readonly persistence: {
    readonly projects: {
      create(
        request: ProjectCreateRequest,
      ): Promise<ProjectDocumentResource>;
      fromScript(
        request: ProjectFromScriptRequest,
      ): Promise<ProjectFromScriptResource>;
      open(request: ProjectArchiveRequest): Promise<ProjectDocumentResource>;
      authoringUpdate(
        request: ProjectAuthoringUpdateRequest,
      ): Promise<ProjectDocumentResource>;
      openPath?(
        request: ServerProjectOpenPathRequest,
      ): Promise<ServerProjectDocumentResource>;
      saveToServer?(
        request: ProjectServerSaveRequest,
      ): Promise<ProjectServerSaveResource>;
      recordOutcomeOnServer?(
        request: ProjectServerRecordOutcomeRequest,
      ): Promise<ProjectServerSaveResource>;
      uploadArchive?(
        file: File,
        options?: ServerProjectUploadOptions,
      ): StreamingUploadHandle<ServerProjectUploadResponse>;
    };
  };
  readonly workspace?: {
    updateLimits(request: WorkspaceLimitsPatch): Promise<WorkspaceLimitsResource>;
  };
}

export const EMPTY_PROJECT_DOCUMENT_SNAPSHOT: ProjectDocumentSnapshot = {
  error: null,
  fileName: null,
  resource: null,
  state: "empty",
  hostPath: null,
  storageLocation: null,
};

export interface ProjectAuthoringSessionBinding {
  readonly projectId: string;
  readSceneDocument(): Promise<Record<string, unknown>>;
  verifyCurrent(): Promise<void>;
}

export type ProjectAppliedSourceProvider = (
  sceneDocument: Record<string, unknown>,
) => string | null;

export interface SynchronizeProjectAuthoringOptions {
  /** Optional explicit `S2_applied` script text synced to `sceneDocument`. */
  readonly appliedSource?: string | null;
}

export class ProjectDocumentController {
  private authoringSessionBinding: ProjectAuthoringSessionBinding | null = null;
  private appliedSourceProvider: ProjectAppliedSourceProvider | null = null;
  private snapshot: ProjectDocumentSnapshot = EMPTY_PROJECT_DOCUMENT_SNAPSHOT;
  private readonly listeners = new Set<() => void>();
  private activeOperation: ProjectDocumentOperation | null = null;
  private pendingOutcomes: PendingRunOutcome[] = [];
  private flushingOutcomes = false;
  private scheduledRunOutcomeCount = 0;
  private outcomeErrorSnapshot: ProjectDocumentSnapshot | null = null;
  private scriptImportNotice: ScriptImportNotice | null = null;
  private activationGeneration = 0;
  private unknownSessionCreateGeneration: number | null = null;
  private pendingServerSceneDocument: Record<string, unknown> | null = null;
  private pendingServerAppliedSource: string | null | undefined = undefined;
  private readonly captureWorkspace?: () => Record<string, unknown>;
  private readonly canUseLocalDesktopFsGate: () => boolean;

  constructor(
    private readonly api: ProjectDocumentApi | ControlRoomApi,
    options?: ProjectDocumentControllerOptions,
  ) {
    this.captureWorkspace = options?.captureWorkspace;
    this.canUseLocalDesktopFsGate =
      options?.canUseLocalDesktopFs ?? (() => Boolean(tauriInvoke()));
  }

  getSnapshot = (): ProjectDocumentSnapshot => this.snapshot;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getScriptImportNotice = (): ScriptImportNotice | null => this.scriptImportNotice;

  dismissScriptImportNotice(): void {
    if (this.scriptImportNotice === null) return;
    this.scriptImportNotice = null;
    this.notify();
  }

  /**
   * Registers an optional provider returning synced `S2_applied` Python text for
   * the `scene_document` being persisted into `.fms` `project/source.py`.
   */
  setAppliedSourceProvider(provider: ProjectAppliedSourceProvider | null): void {
    this.appliedSourceProvider = provider;
  }

  canSave(): boolean {
    const document = this.documentView();
    if (!document || document.resource.mode.kind !== "read_write") {
      return false;
    }
    const hasArchiveBytes =
      typeof document.resource.archive_base64 === "string" &&
      document.resource.archive_base64.length > 0;
    return hasArchiveBytes || document.storageLocation?.kind === "server";
  }

  /** Explicit association from a confirmed session create/restore operation. */
  bindAuthoringSession(binding: ProjectAuthoringSessionBinding): void {
    this.assertOperationAvailable();
    const document = this.documentView();
    if (!document || document.resource.project_id !== binding.projectId) {
      throw new Error("The workspace belongs to a different project document.");
    }
    this.authoringSessionBinding = Object.freeze({
      projectId: binding.projectId,
      readSceneDocument: binding.readSceneDocument.bind(binding),
      verifyCurrent: binding.verifyCurrent.bind(binding),
    });
  }

  /**
   * Detach the current project from the workspace without touching runtime
   * state. Dirty documents require an explicit discard decision from the
   * caller; the host-owned or server-owned file remains unchanged.
   */
  close(discardChanges = false): boolean {
    const snapshot = this.snapshot;
    if (this.activeOperation !== null || snapshot.state === "loading") return false;
    if (
      (snapshot.state === "ready" || snapshot.state === "error") &&
      snapshot.resource?.dirty &&
      !discardChanges
    ) {
      const confirm =
        typeof window !== "undefined" && typeof window.confirm === "function"
          ? window.confirm("Discard unsaved project changes?")
          : false;
      if (!confirm) return false;
    }
    this.pendingOutcomes = [];
    this.authoringSessionBinding = null;
    this.scriptImportNotice = null;
    this.clearPendingServerAuthoring();
    if (snapshot.state === "empty") return true;
    this.snapshot = EMPTY_PROJECT_DOCUMENT_SNAPSHOT;
    this.notify();
    return true;
  }

  async create(name = DEFAULT_PROJECT_NAME): Promise<ProjectDocumentResource> {
    this.assertOperationAvailable();
    const trimmedName = name.trim();
    if (!trimmedName) {
      throw new Error("Project name cannot be empty.");
    }
    this.beginOperation("create");
    try {
      this.setLoading();
      const resource = await this.api.persistence.projects.create({
        name: trimmedName,
      });
      this.pendingOutcomes = [];
      this.authoringSessionBinding = null;
      this.scriptImportNotice = null;
      this.clearPendingServerAuthoring();
      this.setReady(resource, projectFileName(resource.name), null);
      return resource;
    } catch (error) {
      this.setError(error);
      throw error;
    } finally {
      this.finishOperation("create");
    }
  }

  /**
   * Create the open project from a script. The API executes the script in the
   * Python helper, so the caller must already hold the person's consent
   * (`request.consent.executed_by_user`). A failure leaves the previous
   * document in place and is rethrown with the helper's message.
   */
  async createFromScript(
    request: ProjectFromScriptRequest,
    activate?: (response: ProjectFromScriptResource, beforeSessionCreate: () => void, sessionCreateKnown: () => void) => Promise<ProjectAuthoringSessionBinding>,
    activationGuard?: { assertCurrent(): void; finalize(): void },
    confirmImportLimits?: ScriptImportLimitConfirmation,
  ): Promise<ProjectFromScriptResource> {
    this.assertOperationAvailable();
    if (activate && this.unknownSessionCreateGeneration !== null) {
      throw new Error("A script workspace creation outcome is unknown. Reconcile that attempt before another import; it will not be retried.");
    }
    if (request.consent?.executed_by_user !== true) {
      throw new Error("Creating a project from a script needs the person's consent to run it.");
    }
    this.beginOperation("create");
    const generation = this.activationGeneration;
    const assertOwner = () => {
      if (this.activeOperation !== "create" || this.activationGeneration !== generation) throw new Error("The import operation changed.");
    };
    try {
      this.setLoading();
      const response = await submitWithImportLimitConsent({
        request,
        submit: (submittedRequest) => this.api.persistence.projects.fromScript(submittedRequest),
        withConsent: (baseRequest, limit_consent) => ({ ...baseRequest, limit_consent }),
        updateLimits: this.api.workspace?.updateLimits,
        confirm: confirmImportLimits,
        scopeLabel: "script import",
        assertCurrent: () => {
          assertOwner();
          activationGuard?.assertCurrent();
        },
      });
      const { script_import: scriptImport, scene_document: _sceneDocument, ...project } = response;
      const nextFileName = projectFileName(project.name);
      const nextNotice: ScriptImportNotice = {
        projectId: project.project_id,
        projectName: project.name,
        scriptName: scriptImport.name,
        sha256: scriptImport.sha256,
        origin: scriptImport.origin,
        fidelity: scriptImport.fidelity,
      };
      this.pendingOutcomes = [];
      this.authoringSessionBinding = null;
      this.clearPendingServerAuthoring();
      if (activate) {
        // Keep the document in "loading" (while retaining the exported archive
        // in snapshot.resource for error recovery) until scene activation and
        // pending-form finalization complete. Publishing "ready" before
        // activate() mounts UnifiedWorkspaceShell prematurely and trips the
        // PendingFormRegistry transition guard.
        this.scriptImportNotice = null;
        this.setLoading(nextFileName, null, project);
        activationGuard?.assertCurrent();
        const binding = await activate(response,
          () => { assertOwner(); activationGuard?.assertCurrent(); this.unknownSessionCreateGeneration = generation; },
          () => { assertOwner(); if (this.unknownSessionCreateGeneration === generation) this.unknownSessionCreateGeneration = null; });
        assertOwner(); activationGuard?.assertCurrent();
        await binding.verifyCurrent();
        assertOwner(); activationGuard?.assertCurrent();
        if (binding.projectId !== project.project_id) throw new Error("The activated workspace belongs to another project.");
        // Finalization is synchronous; no later await may clear newly registered drafts.
        activationGuard?.finalize();
        this.authoringSessionBinding = Object.freeze(binding);
        this.scriptImportNotice = nextNotice;
        this.setReady(project, nextFileName, null);
      } else {
        this.scriptImportNotice = nextNotice;
        this.setReady(project, nextFileName, null);
      }
      return response;
    } catch (error) {
      this.setError(error);
      throw error;
    } finally {
      this.finishOperation("create");
    }
  }

  async open(
    source: ProjectArchiveSource,
    activate?: (response: ManagedProjectDocumentResource, beforeSessionCreate: () => void, sessionCreateKnown: () => void) => Promise<ProjectAuthoringSessionBinding>,
    activationGuard?: { assertCurrent(): void; finalize(): void },
  ): Promise<ProjectDocumentResource> {
    this.assertOperationAvailable();
    if (source.bytes.byteLength === 0) {
      throw new Error("The selected project archive is empty.");
    }
    this.beginOperation("open");
    const generation = this.activationGeneration;
    const assertOwner = () => {
      if (this.activeOperation !== "open" || this.activationGeneration !== generation) throw new Error("The open operation changed.");
    };
    const localLocation: ProjectStorageLocation = source.hostPath
      ? { kind: "local_host", path: source.hostPath }
      : null;
    try {
      this.setLoading(source.fileName, localLocation);
      const request: ProjectArchiveRequest = {
        archive_base64: bytesToBase64(source.bytes),
        display_name: source.fileName,
      };
      const resource = validateProjectDocumentResource(await this.api.persistence.projects.open(request));
      const nextFileName = projectFileName(source.fileName || resource.name);
      this.pendingOutcomes = [];
      this.authoringSessionBinding = null;
      this.scriptImportNotice = null;
      this.clearPendingServerAuthoring();
      if (activate && resource.authoring_scene_document) {
        this.setLoading(nextFileName, localLocation, resource);
        if (this.unknownSessionCreateGeneration !== null) {
          throw new Error("A workspace creation outcome is unknown. Reconcile that attempt before another activation; it will not be retried.");
        }
        activationGuard?.assertCurrent();
        const binding = await activate(resource,
          () => { assertOwner(); activationGuard?.assertCurrent(); this.unknownSessionCreateGeneration = generation; },
          () => { assertOwner(); if (this.unknownSessionCreateGeneration === generation) this.unknownSessionCreateGeneration = null; });
        assertOwner(); activationGuard?.assertCurrent();
        await binding.verifyCurrent();
        assertOwner(); activationGuard?.assertCurrent();
        if (binding.projectId !== resource.project_id) throw new Error("The activated workspace belongs to another project.");
        activationGuard?.finalize();
        this.authoringSessionBinding = Object.freeze(binding);
        this.setReady(resource, nextFileName, localLocation);
      } else {
        this.setReady(resource, nextFileName, localLocation);
      }
      return resource;
    } catch (error) {
      this.setError(error, source.fileName);
      throw error;
    } finally {
      this.finishOperation("open");
    }
  }

  /**
   * Opens a `.fms` project stored on the server (`DataRootPolicy`) without
   * transferring base64 archive bytes into the browser.
   */
  async openFromServerPath(
    source: ProjectServerOpenSource,
    activate?: (
      response: ManagedProjectDocumentResource,
      beforeSessionCreate: () => void,
      sessionCreateKnown: () => void,
    ) => Promise<ProjectAuthoringSessionBinding>,
    activationGuard?: { assertCurrent(): void; finalize(): void },
  ): Promise<ManagedProjectDocumentResource> {
    this.assertOperationAvailable();
    const openPathFn = this.api.persistence.projects.openPath;
    if (typeof openPathFn !== "function") {
      throw new Error("Server-side project opening is unavailable on this API client.");
    }
    const trimmedPath = source.path?.trim() || null;
    const trimmedItemId = source.workspaceItemId?.trim() || null;
    if (!trimmedPath && !trimmedItemId) {
      throw new Error("Choose a server path or workspace item to open.");
    }
    const requestedFileName = trimmedPath ? fileNameFromPath(trimmedPath) : null;
    const loadingLocation: ProjectStorageLocation = trimmedPath
      ? {
          kind: "server",
          path: trimmedPath,
          workspaceItemId: trimmedItemId,
        }
      : null;

    this.beginOperation("open");
    const generation = this.activationGeneration;
    const assertOwner = () => {
      if (this.activeOperation !== "open" || this.activationGeneration !== generation) {
        throw new Error("The open operation changed.");
      }
    };
    try {
      this.setLoading(requestedFileName, loadingLocation);
      const rawResource = await openPathFn({
        ...(trimmedPath ? { path: trimmedPath } : {}),
        ...(trimmedItemId ? { workspace_item_id: trimmedItemId } : {}),
        include_archive_base64: source.includeArchiveBase64 ?? false,
      });
      return await this.finalizeServerOpen(
        rawResource,
        requestedFileName,
        generation,
        assertOwner,
        activate,
        activationGuard,
      );
    } catch (error) {
      this.setError(error, requestedFileName);
      throw error;
    } finally {
      this.finishOperation("open");
    }
  }

  /**
   * Adopts a `ServerProjectDocumentResource` already returned by
   * `POST /v2/persistence/projects/upload` (`open: true`) and optionally
   * activates its authoring scene.
   */
  async adoptServerProjectDocument(
    rawResource: ServerProjectDocumentResource,
    activate?: (
      response: ManagedProjectDocumentResource,
      beforeSessionCreate: () => void,
      sessionCreateKnown: () => void,
    ) => Promise<ProjectAuthoringSessionBinding>,
    activationGuard?: { assertCurrent(): void; finalize(): void },
  ): Promise<ManagedProjectDocumentResource> {
    this.assertOperationAvailable();
    const fileName = rawResource.server_path
      ? fileNameFromPath(rawResource.server_path)
      : projectFileName(rawResource.name);
    this.beginOperation("open");
    const generation = this.activationGeneration;
    const assertOwner = () => {
      if (this.activeOperation !== "open" || this.activationGeneration !== generation) {
        throw new Error("The open operation changed.");
      }
    };
    try {
      return await this.finalizeServerOpen(
        rawResource,
        fileName,
        generation,
        assertOwner,
        activate,
        activationGuard,
      );
    } catch (error) {
      this.setError(error, fileName);
      throw error;
    } finally {
      this.finishOperation("open");
    }
  }

  /**
   * Streams a local `.fms` archive to the server using multipart upload with
   * progress and abort support.
   */
  uploadArchiveToServer(
    file: File,
    options?: ServerProjectUploadOptions,
  ): StreamingUploadHandle<ServerProjectUploadResponse> {
    const uploadFn = this.api.persistence.projects.uploadArchive;
    if (typeof uploadFn !== "function") {
      return {
        abort: () => undefined,
        promise: Promise.reject(
          new Error("Server-side project archive upload is unavailable on this API client."),
        ),
      };
    }
    return uploadFn(file, options);
  }

  private async finalizeServerOpen(
    rawResource: ServerProjectDocumentResource,
    fallbackFileName: string | null,
    generation: number,
    assertOwner: () => void,
    activate?: (
      response: ManagedProjectDocumentResource,
      beforeSessionCreate: () => void,
      sessionCreateKnown: () => void,
    ) => Promise<ProjectAuthoringSessionBinding>,
    activationGuard?: { assertCurrent(): void; finalize(): void },
  ): Promise<ManagedProjectDocumentResource> {
    const resource = validateServerProjectDocumentResource(rawResource);
    const serverPath = resource.server_path ?? null;
    const location: ProjectStorageLocation = serverPath
      ? {
          kind: "server",
          path: serverPath,
          workspaceItemId: resource.workspace_item_id ?? null,
        }
      : null;
    const resolvedFileName = projectFileName(
      (serverPath ? fileNameFromPath(serverPath) : null) ||
        fallbackFileName ||
        resource.name,
    );

    this.pendingOutcomes = [];
    this.authoringSessionBinding = null;
    this.scriptImportNotice = null;
    this.clearPendingServerAuthoring();

    if (activate && resource.authoring_scene_document) {
      this.setLoading(resolvedFileName, location, resource);
      if (this.unknownSessionCreateGeneration !== null) {
        throw new Error(
          "A workspace creation outcome is unknown. Reconcile that attempt before another activation; it will not be retried.",
        );
      }
      activationGuard?.assertCurrent();
      const binding = await activate(
        resource,
        () => {
          assertOwner();
          activationGuard?.assertCurrent();
          this.unknownSessionCreateGeneration = generation;
        },
        () => {
          assertOwner();
          if (this.unknownSessionCreateGeneration === generation) {
            this.unknownSessionCreateGeneration = null;
          }
        },
      );
      assertOwner();
      activationGuard?.assertCurrent();
      await binding.verifyCurrent();
      assertOwner();
      activationGuard?.assertCurrent();
      if (binding.projectId !== resource.project_id) {
        throw new Error("The activated workspace belongs to another project.");
      }
      activationGuard?.finalize();
      this.authoringSessionBinding = Object.freeze(binding);
      this.setReady(resource, resolvedFileName, location);
    } else {
      this.setReady(resource, resolvedFileName, location);
    }
    return resource;
  }

  /** Reserve this outcome before asynchronous preview work can outlive capture. */
  tryReserveRunOutcome(): (() => void) | null {
    this.scheduledRunOutcomeCount += 1;
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this.scheduledRunOutcomeCount = Math.max(
        0,
        this.scheduledRunOutcomeCount - 1,
      );
    };
  }

  /**
   * Synchronize an explicit scene document into the current portable archive.
   * For server-backed projects opened without `archive_base64`, retains the
   * bounded scene document and optional applied source in memory until
   * `saveToServer()` commits them atomically on the server.
   */
  async synchronizeAuthoring(
    sceneDocument: Record<string, unknown>,
    verifyCurrent?: () => Promise<void>,
    options?: SynchronizeProjectAuthoringOptions,
  ): Promise<ManagedProjectDocumentResource> {
    this.assertOperationAvailable();
    const currentSnapshot = this.documentView();
    if (!currentSnapshot) {
      throw new Error("No project document is open.");
    }

    const isServerWithoutArchiveBytes =
      currentSnapshot.storageLocation?.kind === "server" &&
      !currentSnapshot.resource.archive_base64;

    if (isServerWithoutArchiveBytes) {
      const currentResource = currentSnapshot.resource;
      if (
        currentResource.mode.kind !== "read_write" ||
        !currentResource.migration.can_write
      ) {
        throw new Error(
          currentResource.mode.kind === "read_only"
            ? currentResource.mode.reason || "This project is read-only."
            : "This project cannot be authored under its migration policy.",
        );
      }
      if (!Number.isSafeInteger(currentResource.revision)) {
        throw new Error("The current project revision is invalid.");
      }

      this.beginOperation("authoring");
      try {
        const detachedSceneDocument =
          cloneBoundedProjectJsonObject(sceneDocument);
        const resolvedAppliedSource =
          options?.appliedSource !== undefined
            ? options.appliedSource
            : this.appliedSourceProvider
              ? this.appliedSourceProvider(detachedSceneDocument)
              : resolveSyncedAppliedScriptSource(detachedSceneDocument);
        if (verifyCurrent) await verifyCurrent();

        this.pendingServerSceneDocument = detachedSceneDocument;
        this.pendingServerAppliedSource =
          typeof resolvedAppliedSource === "string" &&
          resolvedAppliedSource.length > 0
            ? resolvedAppliedSource
            : undefined;

        const updatedResource: ManagedProjectDocumentResource = {
          ...currentResource,
          authoring_scene_document: detachedSceneDocument,
          dirty: true,
        };
        this.snapshot = {
          error: null,
          fileName: currentSnapshot.fileName,
          hostPath: currentSnapshot.hostPath,
          resource: updatedResource,
          state: "ready",
          storageLocation: currentSnapshot.storageLocation,
        };
        this.notify();
        return updatedResource;
      } finally {
        this.finishOperation("authoring");
      }
    }

    const currentResource = validateProjectDocumentResource(
      currentSnapshot.resource,
    );
    if (
      currentResource.mode.kind !== "read_write" ||
      !currentResource.migration.can_write
    ) {
      throw new Error(
        currentResource.mode.kind === "read_only"
          ? currentResource.mode.reason || "This project is read-only."
          : "This project cannot be authored under its migration policy.",
      );
    }
    if (!Number.isSafeInteger(currentResource.revision)) {
      throw new Error("The current project revision is invalid.");
    }

    this.beginOperation("authoring");
    try {
      const detachedSceneDocument =
        cloneBoundedProjectJsonObject(sceneDocument);
      const resolvedAppliedSource =
        options?.appliedSource !== undefined
          ? options.appliedSource
          : this.appliedSourceProvider
            ? this.appliedSourceProvider(detachedSceneDocument)
            : resolveSyncedAppliedScriptSource(detachedSceneDocument);
      const request: ProjectAuthoringUpdateRequest = {
        archive_base64: currentResource.archive_base64,
        display_name: currentSnapshot.fileName,
        expected_project_id: currentResource.project_id,
        expected_revision: currentResource.revision,
        scene_document: detachedSceneDocument,
        ...(typeof resolvedAppliedSource === "string" &&
        resolvedAppliedSource.length > 0
          ? { applied_source: resolvedAppliedSource }
          : {}),
      };
      if (verifyCurrent) await verifyCurrent();
      const response = validateProjectDocumentResource(
        await this.api.persistence.projects.authoringUpdate(request),
      );
      if (verifyCurrent) await verifyCurrent();
      assertAuthoringUpdateStableMetadata(currentResource, response);

      if (response.revision === currentResource.revision) {
        if (response.archive_base64 !== currentResource.archive_base64) {
          throw new Error(
            "Project authoring returned changed archive bytes without advancing the revision.",
          );
        }
        return currentSnapshot.resource;
      }

      const nextRevision = currentResource.revision + 1;
      if (
        !Number.isSafeInteger(nextRevision) ||
        response.revision !== nextRevision
      ) {
        throw new Error(
          "Project authoring must advance the project revision by exactly one.",
        );
      }
      if (response.dirty !== true) {
        throw new Error(
          "Project authoring returned a changed archive that is not marked dirty.",
        );
      }
      if (response.archive_base64 === currentResource.archive_base64) {
        throw new Error(
          "Project authoring advanced the revision without changing archive bytes.",
        );
      }

      const preservedResource: ProjectDocumentResource = {
        ...response,
        dirty: true,
      };
      if (Object.hasOwn(currentResource, "persisted_revision")) {
        preservedResource.persisted_revision =
          currentResource.persisted_revision;
      } else {
        delete preservedResource.persisted_revision;
      }
      if (Object.hasOwn(currentResource, "source_hash")) {
        preservedResource.source_hash = currentResource.source_hash;
      } else {
        delete preservedResource.source_hash;
      }

      const updatedResource =
        validateProjectDocumentResource(preservedResource);
      this.snapshot = {
        error: null,
        fileName: currentSnapshot.fileName,
        hostPath: currentSnapshot.hostPath,
        resource: updatedResource,
        state: "ready",
        storageLocation: currentSnapshot.storageLocation,
      };
      this.notify();
      return updatedResource;
    } finally {
      this.finishOperation("authoring");
    }
  }

  /**
   * Saves the current project atomically on the server (`POST /v2/persistence/projects/save`),
   * supporting both in-place Save and Save As (including conflict flags).
   */
  async saveToServer(
    options?: ProjectSaveToServerOptions,
  ): Promise<ProjectServerSaveResource> {
    this.assertOperationAvailable();
    const saveToServerFn = this.api.persistence.projects.saveToServer;
    if (typeof saveToServerFn !== "function") {
      throw new Error("Server-side project saving is unavailable on this API client.");
    }

    await this.syncBoundAuthoringSceneBeforeSave();

    const document = this.documentView();
    if (!document) {
      throw new Error("No project document is open.");
    }
    if (document.resource.mode.kind !== "read_write") {
      throw new Error(
        document.resource.mode.reason ||
          "This project is read-only and cannot be saved.",
      );
    }

    const currentServerPath =
      document.storageLocation?.kind === "server"
        ? document.storageLocation.path
        : null;
    const targetPath = options?.targetPath?.trim() || currentServerPath;
    if (!targetPath) {
      throw new Error("Choose a server path to save this project.");
    }

    const saveAs =
      options?.saveAs ??
      (currentServerPath === null || currentServerPath !== targetPath);
    const hasArchiveBytes =
      typeof document.resource.archive_base64 === "string" &&
      document.resource.archive_base64.length > 0;
    const includeOptimisticChecks = currentServerPath !== null || !saveAs;
    const expectedRevision =
      document.resource.persisted_revision ?? document.resource.revision;

    const sceneDocumentPayload =
      this.pendingServerSceneDocument ??
      (!hasArchiveBytes ? (document.resource.authoring_scene_document ?? null) : null);
    const appliedSourcePayload = this.pendingServerAppliedSource;

    const request: ProjectServerSaveRequest = {
      target_path: targetPath,
      ...(currentServerPath ? { source_path: currentServerPath } : {}),
      ...(!currentServerPath && hasArchiveBytes
        ? { archive_base64: document.resource.archive_base64 }
        : {}),
      ...(options?.name !== undefined
        ? { name: options.name }
        : { name: document.resource.name }),
      ...(includeOptimisticChecks
        ? {
            expected_project_id: document.resource.project_id,
            expected_revision: expectedRevision,
          }
        : {}),
      ...(sceneDocumentPayload
        ? { scene_document: sceneDocumentPayload }
        : {}),
      ...(typeof appliedSourcePayload === "string" &&
      appliedSourcePayload.length > 0
        ? { applied_source: appliedSourcePayload }
        : {}),
      save_as: saveAs,
      overwrite: options?.overwrite ?? false,
      force_replace_different_project:
        options?.forceReplaceDifferentProject ?? false,
      client_intent_id: `control-room-${Date.now()}`,
    };

    this.beginOperation("save");
    let savedToServer = false;
    try {
      const result = await saveToServerFn(request);
      this.clearPendingServerAuthoring();
      const nextLocation: ProjectStorageLocation = {
        kind: "server",
        path: result.server_path,
        workspaceItemId: result.workspace_item_id,
      };
      const nextFileName = projectFileName(
        fileNameFromPath(result.server_path) || document.fileName,
      );
      if (
        this.authoringSessionBinding &&
        result.project_id !== this.authoringSessionBinding.projectId
      ) {
        const previousBinding = this.authoringSessionBinding;
        this.authoringSessionBinding = Object.freeze({
          projectId: result.project_id,
          readSceneDocument: previousBinding.readSceneDocument,
          verifyCurrent: previousBinding.verifyCurrent,
        });
      }
      this.snapshot = {
        error: null,
        fileName: nextFileName,
        hostPath: null,
        resource: {
          ...document.resource,
          // Server is now authoritative; drop stale in-memory archive bytes.
          archive_base64: null,
          dirty: false,
          name: options?.name?.trim() || document.resource.name,
          persisted_revision: result.revision,
          project_id: result.project_id,
          revision: result.revision,
          server_path: result.server_path,
          size_bytes: result.size_bytes,
          source_hash: result.source_hash,
          workspace_item_id: result.workspace_item_id,
        },
        state: "ready",
        storageLocation: nextLocation,
      };
      this.notify();
      savedToServer = true;
      return result;
    } finally {
      this.finishOperation("save");
      if (savedToServer) await this.flushPendingOutcomes();
    }
  }

  async save(): Promise<void> {
    this.assertOperationAvailable();
    const initialDocument = this.documentView();
    if (initialDocument?.storageLocation?.kind === "server") {
      await this.saveToServer();
      return;
    }

    await this.syncBoundAuthoringSceneBeforeSave();

    const document = this.documentView();
    if (!document) {
      throw new Error("No project document is open.");
    }
    if (document.resource.mode.kind !== "read_write") {
      throw new Error(
        document.resource.mode.reason ||
          "This project is read-only and cannot be saved.",
      );
    }
    this.beginOperation("save");
    let savedToHost = false;
    try {
      const snapshot = this.documentView();
      if (!snapshot) {
        throw new Error("No project document is open.");
      }
      if (!snapshot.resource.archive_base64) {
        throw new Error(
          "Choose a server destination using Save Project As to save this project.",
        );
      }
      const bytes = base64ToBytes(snapshot.resource.archive_base64);
      const invoke = this.canUseLocalDesktopFsGate() ? tauriInvoke() : null;
      if (invoke) {
        const result = await invoke<TauriProjectSaveSummary>("save_project_archive", {
          request: {
            archive_base64: snapshot.resource.archive_base64,
            display_name: snapshot.fileName,
            target_path: snapshot.hostPath,
            expected_project_id: snapshot.resource.project_id,
            expected_revision: snapshot.resource.persisted_revision,
            client_intent_id: `control-room-${Date.now()}`,
          },
        });
        const revision =
          typeof result.revision === "number"
            ? result.revision
            : snapshot.resource.revision;
        const persistedRevision =
          typeof result.revision === "number"
            ? result.revision
            : snapshot.resource.persisted_revision ?? snapshot.resource.revision;
        this.snapshot = {
          ...snapshot,
          error: null,
          state: "ready",
          hostPath: result.path,
          storageLocation: { kind: "local_host", path: result.path },
          resource: {
            ...snapshot.resource,
            dirty: false,
            persisted_revision: persistedRevision,
            project_id: result.project_id ?? snapshot.resource.project_id,
            revision,
            source_hash:
              result.source_hash === undefined
                ? snapshot.resource.source_hash
                : result.source_hash,
          },
        };
        this.notify();
        savedToHost = true;
        return;
      }
      downloadProjectArchive(bytes, snapshot.fileName);
    } finally {
      this.finishOperation("save");
      if (savedToHost) await this.flushPendingOutcomes();
    }
  }

  private async syncBoundAuthoringSceneBeforeSave(): Promise<void> {
    const binding = this.authoringSessionBinding;
    if (!binding) return;
    const captured = this.documentView();
    if (!captured || captured.resource.project_id !== binding.projectId) {
      throw new Error("The bound project document is no longer current.");
    }
    const workspace = this.captureWorkspace?.();
    const sceneDocument = await binding.readSceneDocument();
    if (
      this.authoringSessionBinding !== binding ||
      this.documentView()?.resource !== captured.resource
    ) {
      throw new Error(
        "The project changed while reading its workspace. Save was stopped.",
      );
    }
    if (workspace) {
      const appliedSource = this.appliedSourceProvider
        ? this.appliedSourceProvider(sceneDocument)
        : resolveSyncedAppliedScriptSource(sceneDocument);
      const editor = { ...(sceneDocument.editor as Record<string, unknown>), workspace_ui: workspace };
      await this.synchronizeAuthoring({ ...sceneDocument, editor }, () => binding.verifyCurrent(), { appliedSource });
    } else {
      await this.synchronizeAuthoring(sceneDocument, () => binding.verifyCurrent());
    }
    await binding.verifyCurrent();
    if (
      this.authoringSessionBinding !== binding ||
      this.documentView()?.resource.project_id !== binding.projectId
    ) {
      throw new Error("The project changed while preparing Save.");
    }
  }

  /**
   * Record a finished run (and an optional thumbnail) in the open project file.
   * For server-backed projects, records via `POST /v2/persistence/projects/record-outcome`.
   * For local desktop projects (strictly when `canUseLocalDesktopFs` holds),
   * records through the Tauri desktop host. Edits not yet saved cannot be
   * merged into a rewrite, so while the document is dirty or another operation
   * is running the outcome is queued and flushed after the next successful save.
   */
  async recordRunOutcome(
    run: RunOutcomeRecord,
    preview?: RunOutcomePreview,
  ): Promise<RecordRunOutcomeResult> {
    const snapshot = this.documentView();
    if (
      !snapshot ||
      snapshot.resource.mode.kind !== "read_write" ||
      !snapshot.resource.migration.can_write ||
      !this.canRecordRunOutcomeForSnapshot(snapshot)
    ) {
      return "skipped";
    }

    const projectId = snapshot.resource.project_id;
    const entry: PendingRunOutcome = { projectId, preview, run };
    const existing = this.pendingOutcomes.findIndex(
      (item) => item.projectId === projectId && item.run.run_id === run.run_id,
    );
    if (existing >= 0) this.pendingOutcomes[existing] = entry;
    else this.pendingOutcomes.push(entry);

    if (
      snapshot.resource.dirty ||
      this.activeOperation !== null ||
      this.flushingOutcomes
    ) {
      return "queued";
    }
    await this.flushPendingOutcomes();
    if (!this.pendingOutcomes.includes(entry)) return "recorded";
    return this.snapshot === this.outcomeErrorSnapshot ? "failed" : "queued";
  }

  private canRecordRunOutcomeForSnapshot(
    snapshot: Extract<ProjectDocumentSnapshot, { state: "ready" }>,
  ): boolean {
    if (snapshot.storageLocation?.kind === "server") {
      return typeof this.api.persistence.projects.recordOutcomeOnServer === "function";
    }
    return (
      this.canUseLocalDesktopFsGate() &&
      Boolean(tauriInvoke()) &&
      Boolean(snapshot.hostPath)
    );
  }

  private async flushPendingOutcomes(): Promise<void> {
    if (this.flushingOutcomes) return;
    this.flushingOutcomes = true;
    try {
      while (this.pendingOutcomes.length > 0) {
        const snapshot = this.documentView();
        if (
          this.activeOperation !== null ||
          !snapshot ||
          snapshot.resource.dirty ||
          !this.canRecordRunOutcomeForSnapshot(snapshot)
        ) {
          return;
        }
        const next = this.pendingOutcomes[0];
        if (next.projectId !== snapshot.resource.project_id) {
          this.pendingOutcomes.shift();
          continue;
        }
        if (!(await this.applyRunOutcome(next))) return;
        this.pendingOutcomes.shift();
      }
    } finally {
      this.flushingOutcomes = false;
    }
  }

  private async applyRunOutcome(outcome: PendingRunOutcome): Promise<boolean> {
    const snapshot = this.documentView();
    if (!snapshot) return false;

    if (snapshot.storageLocation?.kind === "server") {
      const recordOutcomeFn = this.api.persistence.projects.recordOutcomeOnServer;
      if (typeof recordOutcomeFn !== "function") return false;
      this.beginOperation("outcome");
      try {
        const saved = await recordOutcomeFn({
          expected_project_id: snapshot.resource.project_id,
          expected_revision:
            snapshot.resource.persisted_revision ?? snapshot.resource.revision,
          path: snapshot.storageLocation.path,
          preview: outcome.preview ?? null,
          run_entry: outcome.run,
        });
        if (
          saved.project_id !== snapshot.resource.project_id ||
          saved.revision < snapshot.resource.revision
        ) {
          throw new Error(
            "Recording the run outcome returned a different project or an unexpected revision.",
          );
        }
        const nextLocation: ProjectStorageLocation = {
          kind: "server",
          path: saved.server_path,
          workspaceItemId: saved.workspace_item_id,
        };
        this.setReady(
          {
            ...snapshot.resource,
            archive_base64: null,
            dirty: false,
            persisted_revision: saved.revision,
            project_id: saved.project_id,
            revision: saved.revision,
            server_path: saved.server_path,
            size_bytes: saved.size_bytes,
            source_hash: saved.source_hash,
            workspace_item_id: saved.workspace_item_id,
          },
          projectFileName(
            fileNameFromPath(saved.server_path) || snapshot.fileName,
          ),
          nextLocation,
        );
        return true;
      } catch (error) {
        this.setError(error, snapshot.fileName);
        this.outcomeErrorSnapshot = this.snapshot;
        return false;
      } finally {
        this.finishOperation("outcome");
      }
    }

    const invoke = this.canUseLocalDesktopFsGate() ? tauriInvoke() : null;
    if (!invoke || !snapshot.hostPath) return false;
    this.beginOperation("outcome");
    try {
      const archive = await invoke<TauriProjectOpenArchive>("project_record_outcome", {
        request: {
          path: snapshot.hostPath,
          preview: outcome.preview,
          run: outcome.run,
        },
      });
      const reopened = validateProjectDocumentResource(
        await this.api.persistence.projects.open({
          archive_base64: archive.archive_base64,
          display_name: archive.file_name,
        }),
      );
      if (
        reopened.project_id !== snapshot.resource.project_id ||
        reopened.revision !== snapshot.resource.revision + 1
      ) {
        throw new Error(
          "Recording the run outcome returned a different project or an unexpected revision.",
        );
      }
      this.setReady(
        reopened,
        projectFileName(archive.file_name || reopened.name),
        { kind: "local_host", path: archive.path },
      );
      return true;
    } catch (error) {
      this.setError(error, snapshot.fileName);
      this.outcomeErrorSnapshot = this.snapshot;
      return false;
    } finally {
      this.finishOperation("outcome");
    }
  }

  /**
   * The document as a ready snapshot. A failed outcome recording publishes an
   * error but leaves the document itself intact, so that one error state stays
   * saveable; any other error state does not.
   */
  private documentView(): Extract<ProjectDocumentSnapshot, { state: "ready" }> | null {
    const snapshot = this.snapshot;
    if (snapshot.state === "ready") return snapshot;
    if (
      snapshot === this.outcomeErrorSnapshot &&
      snapshot.state === "error" &&
      snapshot.resource &&
      snapshot.fileName
    ) {
      return {
        error: null,
        fileName: snapshot.fileName,
        hostPath: snapshot.hostPath,
        resource: snapshot.resource,
        state: "ready",
        storageLocation: snapshot.storageLocation,
      };
    }
    return null;
  }

  private clearPendingServerAuthoring(): void {
    this.pendingServerSceneDocument = null;
    this.pendingServerAppliedSource = undefined;
  }

  private assertOperationAvailable(): void {
    if (this.activeOperation !== null || this.snapshot.state === "loading") {
      throw new Error("A project document operation is already in progress.");
    }
  }

  private beginOperation(operation: ProjectDocumentOperation): void {
    this.assertOperationAvailable();
    this.activationGeneration += 1;
    this.activeOperation = operation;
  }

  private finishOperation(operation: ProjectDocumentOperation): void {
    if (this.activeOperation === operation) this.activeOperation = null;
  }

  private setLoading(
    fileName: string | null = null,
    storageLocation: ProjectStorageLocation = null,
    resource: ManagedProjectDocumentResource | null = this.snapshot.resource,
  ): void {
    const previous = this.snapshot;
    const nextLocation = storageLocation ?? previous.storageLocation;
    this.snapshot = {
      error: null,
      fileName: fileName ?? previous.fileName,
      hostPath: localHostPathFromLocation(nextLocation),
      resource,
      state: "loading",
      storageLocation: nextLocation,
    };
    this.notify();
  }

  private setReady(
    resource: ManagedProjectDocumentResource,
    fileName: string,
    storageLocation: ProjectStorageLocation = null,
  ): void {
    this.snapshot = {
      error: null,
      fileName,
      hostPath: localHostPathFromLocation(storageLocation),
      resource,
      state: "ready",
      storageLocation,
    };
    this.notify();
  }

  private setError(error: unknown, fileName: string | null = null): void {
    this.snapshot = {
      error: errorMessage(error),
      fileName,
      hostPath: this.snapshot.hostPath,
      resource: this.snapshot.resource,
      state: "error",
      storageLocation: this.snapshot.storageLocation,
    };
    this.notify();
  }

  private notify(): void {
    for (const listener of this.listeners) listener();
  }
}

export interface PickProjectArchiveOptions {
  /**
   * When `false`, local Tauri host file dialogs are bypassed and an HTML
   * `<input type="file">` picker is used instead.
   */
  readonly canUseLocalDesktopFs?: boolean;
}

export async function pickProjectArchive(
  options?: PickProjectArchiveOptions,
): Promise<ProjectArchiveSource | null> {
  if (typeof document === "undefined") return null;

  const allowTauri = options?.canUseLocalDesktopFs ?? true;
  const invoke = allowTauri ? tauriInvoke() : null;
  if (invoke) {
    const selected = await invoke<TauriProjectOpenArchive | null>(
      "open_project_archive_dialog",
    );
    if (!selected) return null;
    return {
      bytes: base64ToBytes(selected.archive_base64),
      fileName: selected.file_name,
      hostPath: selected.path,
    };
  }

  const input = document.createElement("input");
  input.type = "file";
  input.accept = ".fms,application/zip,application/octet-stream";
  input.setAttribute("aria-hidden", "true");
  input.style.position = "fixed";
  input.style.left = "-10000px";
  document.body.appendChild(input);

  try {
    return await new Promise<ProjectArchiveSource | null>((resolve) => {
      input.addEventListener(
        "change",
        () => {
          const file = input.files?.[0];
          if (!file) {
            resolve(null);
            return;
          }
          void file.arrayBuffer().then((buffer) => {
            resolve({
              bytes: new Uint8Array(buffer),
              fileName: file.name || DEFAULT_PROJECT_FILE_NAME,
            });
          });
        },
        { once: true },
      );
      input.addEventListener("cancel", () => resolve(null), { once: true });
      input.click();
    });
  } finally {
    input.remove();
  }
}

export function tauriInvoke(): TauriInvoke | null {
  if (typeof window === "undefined") return null;
  return typeof window.__TAURI__?.core?.invoke === "function"
    ? window.__TAURI__.core.invoke
    : null;
}

export function projectFileName(name: string): string {
  const normalized = name.trim().replace(/[^a-zA-Z0-9._-]+/g, "-").toLowerCase();
  if (!normalized) return DEFAULT_PROJECT_FILE_NAME;
  return normalized.endsWith(".fms")
    ? normalized
    : `${normalized}.fms`;
}

function fileNameFromPath(path: string): string | null {
  const segment = path.split(/[\\/]/).pop()?.trim();
  return segment && segment.length > 0 ? segment : null;
}

function localHostPathFromLocation(location: ProjectStorageLocation): string | null {
  return location?.kind === "local_host" ? location.path : null;
}

export function bytesToBase64(bytes: Uint8Array): string {
  if (typeof btoa === "function") {
    let binary = "";
    const chunkSize = 0x8000;
    for (let offset = 0; offset < bytes.length; offset += chunkSize) {
      binary += String.fromCharCode(
        ...bytes.subarray(offset, Math.min(offset + chunkSize, bytes.length)),
      );
    }
    return btoa(binary);
  }
  return Buffer.from(bytes).toString("base64");
}

export function base64ToBytes(value: string): Uint8Array<ArrayBuffer> {
  if (typeof atob === "function") {
    const binary = atob(value);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) {
      bytes[index] = binary.charCodeAt(index);
    }
    return bytes;
  }
  return new Uint8Array(Buffer.from(value, "base64"));
}

function downloadProjectArchive(bytes: Uint8Array<ArrayBuffer>, fileName: string): void {
  if (typeof document === "undefined" || typeof URL === "undefined") {
    throw new Error("Project downloads are unavailable in this environment.");
  }
  const blob = new Blob([bytes], { type: "application/zip" });
  const href = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.download = fileName;
  anchor.href = href;
  document.body?.appendChild(anchor);
  anchor.click();
  setTimeout(() => {
    anchor.parentNode?.removeChild(anchor);
    URL.revokeObjectURL(href);
  }, 0);
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "Project document operation failed.";
}

function assertAuthoringUpdateStableMetadata(
  current: ProjectDocumentResource,
  updated: ProjectDocumentResource,
): void {
  if (
    updated.project_id !== current.project_id ||
    updated.name !== current.name ||
    updated.schema_version !== current.schema_version ||
    updated.mode.kind !== current.mode.kind ||
    updated.migration.can_write !== current.migration.can_write ||
    updated.migration.target_schema !== current.migration.target_schema
  ) {
    throw new Error(
      "Project authoring changed project identity or writable document metadata.",
    );
  }
}
