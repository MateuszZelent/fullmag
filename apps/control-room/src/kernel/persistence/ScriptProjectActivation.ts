import { applyControlRoomUiState } from "./controlRoomUiState";
import { restoreReport } from "./skyrmionWorkspace";
import { toast } from "@/shared/ui/toastStore";
import type { JsonObject, ServerProjectDocumentResource, OutputStorageSettings, ProjectFromScriptRequest, ProjectFromScriptResource } from "../api/apiTypes";
import { MODEL_READINESS_PATH, MODEL_SCENE_PATH, MODEL_SCRIPT_PATH, SESSIONS_PATH, SESSION_CURRENT_PATH } from "../api/apiPaths";
import { ControlRoomApiError } from "../api/ControlRoomApi";
import { newSimulationStorage, simulationTimestamp, suggestedProjectFolder, validateStorageParent, validateStorageSeparation } from "../layout/newProblemStorage";
import { confirmedSessionResourceIdentity, sessionRequestScopeKey, sessionResourceIdentityFromStatus } from "../resources/sessionResourceIdentity";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";
import type { CommandContext } from "../commands/commandTypes";
import type {
  ProjectArchiveSource,
  ProjectServerOpenSource,
} from "./ProjectDocumentController";
import type { ScriptImportLimitConfirmation } from "./ImportLimitConsent";
import type { KernelApi } from "../types";
import { createProjectAuthoringSessionBinding } from "./ProjectAuthoringSessionBinding";
import { cloneBoundedProjectJsonObject } from "./ProjectDocumentValidation";

export interface ScriptProjectActivationOptions {
  /** Explicit output/temp storage configured by the user (e.g. from template setup). */
  readonly outputStorage?: OutputStorageSettings | null;
  /** Open the activated project in a concurrent session slot instead of requiring no open session. */
  readonly createNewSlot?: boolean;
  /** Optional override for requested execution device intent (`auto` | `cpu` | `gpu`). */
  readonly requestedDevice?: "auto" | "cpu" | "gpu";
  /** Optional override for requested floating-point precision (`single` | `double`). */
  readonly requestedPrecision?: "single" | "double";
}

interface ActivatedSessionPublication {
  readonly sessionId: string;
  readonly committedSceneRevision: number;
}

/** Import never replaces another workspace, even after a stale Home render. */
export async function createAndActivateScriptProject(
  kernel: KernelApi,
  request: ProjectFromScriptRequest,
  confirmImportLimits?: ScriptImportLimitConfirmation,
  options?: ScriptProjectActivationOptions,
) {
  const controller = kernel.projectDocument;
  if (!controller) throw new Error("Project document lifecycle is unavailable.");
  if (controller.getSnapshot().resource?.dirty) throw new Error("Save or close the current project before importing a script.");
  const registry = kernel.pendingForms;
  if (!registry) throw new Error("Inspector draft validation is unavailable.");
  const guard = await registry.prepareTransition({ applyPendingChanges: false });
  const api = kernel.api;
  const apiScope = api.resourceCacheScope;
  const createNewSlot = options?.createNewSlot === true;
  const assertCurrent = () => {
    guard.assertCurrent();
    if (api.resourceCacheScope !== apiScope) throw new Error("The API connection changed; import was stopped.");
  };
  const ensureEmpty = async () => {
    assertCurrent();
    if (api.resourceCacheScope !== apiScope) throw new Error("The API connection changed; import was stopped.");
    if (createNewSlot) return;
    const collection = await api.sessions.list();
    assertCurrent();
    if (collection.sessions.some((session) => session.current)) throw new Error("Close the current workspace before importing a script.");
  };
  let publication: ActivatedSessionPublication | null = null;
  try {
    await ensureEmpty();
    const response = await controller.createFromScript(request, async (createdProject, beforeSessionCreate, sessionCreateKnown) => {
      const activated = await activateProjectScene(
        kernel,
        createdProject,
        { assertCurrent, ensureEmpty, beforeSessionCreate, sessionCreateKnown },
        options,
      );
      publication = activated.publication;
      return activated.binding;
    }, { assertCurrent, finalize: () => {
      assertCurrent();
      registry.clear();
      kernel.authoringHistory?.clear();
    } }, confirmImportLimits);
    if (publication) {
      publishActivatedSession(kernel, publication);
    }
    return response;
  } finally {
    guard.release();
  }
}

function publishActivatedSession(
  kernel: Pick<KernelApi, "api" | "resources">,
  publication: ActivatedSessionPublication,
): void {
  if (typeof kernel.api.setActiveSessionId === "function") {
    kernel.api.setActiveSessionId(publication.sessionId);
  }
  const sessionRevision = `session:${publication.sessionId}`;
  kernel.resources.invalidate(SESSIONS_PATH, sessionRevision);
  kernel.resources.invalidate(SESSION_STATUS_RESOURCE_KEY, sessionRevision);
  kernel.resources.invalidatePrefix(SESSION_CURRENT_PATH, sessionRevision);
  const sceneRev = String(publication.committedSceneRevision);
  kernel.resources.invalidate(MODEL_SCENE_PATH, sceneRev);
  kernel.resources.invalidate(MODEL_READINESS_PATH, sceneRev);
  kernel.resources.invalidate(MODEL_SCRIPT_PATH, sceneRev);
}

function looksLikeWindowsAbsolutePath(value: string): boolean {
  return /^(?:[a-zA-Z]:[\\/]|\\\\[^\\]+\\[^\\]+)/.test(value);
}

function isOutputStorageCompatibleWithTargetServer(
  outputDir: string,
  tempDir: string,
  platformOs: string | null | undefined,
  pathSeparator: "/" | "\\" | null | undefined,
): boolean {
  if (!platformOs && !pathSeparator) return true;
  const targetIsWindows =
    platformOs?.toLowerCase() === "windows" || pathSeparator === "\\";
  const outputIsWindows = looksLikeWindowsAbsolutePath(outputDir);
  const tempIsWindows = looksLikeWindowsAbsolutePath(tempDir);
  if (targetIsWindows) {
    return outputIsWindows && tempIsWindows;
  }
  return !outputIsWindows && !tempIsWindows;
}

async function resolveDefaultServerStorage(
  api: KernelApi["api"],
  projectName: string,
  assertCurrent: () => void,
): Promise<Record<string, unknown>> {
  const defaults = await api.platform.outputStorageDefaults();
  assertCurrent();
  if (
    validateStorageParent(defaults.output_parent) ||
    !defaults.supported_formats.includes(defaults.data_format)
  ) {
    throw new Error("Choose supported output storage in Settings first.");
  }
  return cloneBoundedProjectJsonObject(
    newSimulationStorage(
      defaults,
      suggestedProjectFolder(projectName, simulationTimestamp(new Date())),
    ),
  );
}

async function cleanupUncommittedScratchSession(
  api: KernelApi["api"],
  sessionId: string,
  sessionScopeKey?: string,
): Promise<void> {
  if (typeof api.sessions?.delete !== "function") return;
  try {
    await api.sessions.delete(
      sessionId,
      sessionScopeKey ? { sessionScopeKey } : undefined,
    );
  } catch {
    // Best-effort cleanup of an uncommitted rev-0 scratch slot; preserve the original error.
  }
}

async function activateProjectScene(
  kernel: Pick<KernelApi, "api" | "resources" | "runtimeContext">,
  response: Pick<ProjectFromScriptResource, "project_id" | "name" | "scene_document">,
  control: { assertCurrent(): void; ensureEmpty(): Promise<void>; beforeSessionCreate(): void; sessionCreateKnown(): void },
  activationOptions?: ScriptProjectActivationOptions,
) {
  const api = kernel.api;
  const apiScope = api.resourceCacheScope;
  const { assertCurrent, ensureEmpty, beforeSessionCreate, sessionCreateKnown } = control;
  assertCurrent();
  if (!response.scene_document) throw new Error("The runtime did not return the imported scene. The archive is retained; no workspace was created.");
  const scene = cloneBoundedProjectJsonObject(response.scene_document);
  const editor = scene.editor as JsonObject | undefined;
  if (editor) delete editor.workspace_ui;
  const study = cloneBoundedProjectJsonObject(scene.study);
  if (scene.version !== "scene.v2" ||
      typeof study.requested_backend !== "string" || !["auto", "fdm", "fem", "hybrid"].includes(study.requested_backend) ||
      typeof study.requested_device !== "string" || !["auto", "cpu", "gpu"].includes(study.requested_device) ||
      typeof study.requested_precision !== "string" || !["single", "double"].includes(study.requested_precision)) {
    throw new Error("The imported scene has invalid execution intent; no workspace was created.");
  }
  const requestedDevice = activationOptions?.requestedDevice ?? study.requested_device;
  const requestedPrecision = activationOptions?.requestedPrecision ?? study.requested_precision;
  const createNewSlot = activationOptions?.createNewSlot === true;
  const runtimeCtx = kernel.runtimeContext?.getSnapshot();
  let storage: unknown = activationOptions?.outputStorage ?? study.output_storage;
  let storageFromProject = !activationOptions?.outputStorage && study.output_storage != null;
  let storageFallbackReason: string | null = null;
  if (storageFromProject && storage != null) {
    const candidate = cloneBoundedProjectJsonObject(storage);
    if (
      typeof candidate.output_dir === "string" &&
      typeof candidate.temp_dir === "string" &&
      !isOutputStorageCompatibleWithTargetServer(
        candidate.output_dir,
        candidate.temp_dir,
        runtimeCtx?.platformOs,
        runtimeCtx?.pathSeparator,
      )
    ) {
      storage = null;
      storageFromProject = false;
      storageFallbackReason =
        "Saved output directories belong to a different OS and were reset to this server's defaults.";
    }
  }
  let selected: Record<string, unknown>;
  if (storage == null) {
    selected = await resolveDefaultServerStorage(api, response.name, assertCurrent);
  } else {
    selected = cloneBoundedProjectJsonObject(storage);
  }
  if (typeof selected.output_dir !== "string" || typeof selected.temp_dir !== "string" ||
      validateStorageParent(selected.output_dir) || validateStorageParent(selected.temp_dir) ||
      validateStorageSeparation(selected.output_dir, selected.temp_dir)) throw new Error("Choose separate absolute result and temporary directories.");
  // Backend validation remains authoritative for the complete storage schema.
  scene.study = {
    ...study,
    requested_device: requestedDevice,
    requested_precision: requestedPrecision,
    output_storage: selected,
  };
  await ensureEmpty();
  assertCurrent();
  beforeSessionCreate();
  const createPayload = {
    // This empty scratch establishes authoring state; it does not execute a solver.
    // replace_scene preserves authored intent; preparation resolves it from scene.study.
    name: response.name,
    backend: (study.requested_backend === "fem" ? "fem" : "fdm") as "fdm" | "fem",
    device: "cpu" as const,
    precision: "double" as const,
    ...(createNewSlot ? { create_new_slot: true } : {}),
    replace_current: false,
    output_storage: selected as OutputStorageSettings,
  };
  let created: Awaited<ReturnType<typeof api.sessions.create>>;
  try {
    created = await api.sessions.create(createPayload);
  } catch (error) {
    // If project-embedded storage paths are rejected by the target server's
    // data-root policy (400/403), fall back once to the server's default output storage.
    if (
      storageFromProject &&
      error instanceof ControlRoomApiError &&
      (error.status === 400 || error.status === 403)
    ) {
      sessionCreateKnown();
      selected = await resolveDefaultServerStorage(api, response.name, assertCurrent);
      scene.study = {
        ...study,
        requested_device: requestedDevice,
        requested_precision: requestedPrecision,
        output_storage: selected,
      };
      storageFallbackReason =
        "Saved output directories were outside this server's allowed storage root and were reset to server defaults.";
      beforeSessionCreate();
      try {
        created = await api.sessions.create({
          ...createPayload,
          output_storage: selected as OutputStorageSettings,
        });
      } catch (retryError) {
        if (retryError instanceof ControlRoomApiError && (retryError.status === 400 || retryError.status === 409)) sessionCreateKnown();
        throw retryError;
      }
    } else {
      // The create handler refuses 400/409 before publication. Network/5xx remain unknown.
      if (error instanceof ControlRoomApiError && (error.status === 400 || error.status === 409)) sessionCreateKnown();
      throw error;
    }
  }
  sessionCreateKnown();
  let commitDispatched = false;
  let createdScope: string | undefined;
  try {
    assertCurrent();
    const activeBeforeCreate =
      typeof api.getActiveSessionId === "function" ? api.getActiveSessionId() : null;
    const routeExplicitSessionId =
      createNewSlot ||
      (activeBeforeCreate !== null && activeBeforeCreate !== created.session_id);
    const statusOptions = routeExplicitSessionId
      ? { sessionId: created.session_id }
      : undefined;
    const [collection, status] = await Promise.all([
      api.sessions.list(),
      api.sessions.current.status(statusOptions),
    ]);
    assertCurrent();
    const identity = confirmedSessionResourceIdentity(
      sessionResourceIdentityFromStatus(status),
      collection,
      routeExplicitSessionId ? created.session_id : undefined,
    );
    if (api.resourceCacheScope !== apiScope || identity?.sessionId !== created.session_id) throw new Error("Created workspace identity is unconfirmed. Import will not be retried.");
    const scope = sessionRequestScopeKey(identity);
    if (!scope) throw new Error("The created workspace has no request scope.");
    createdScope = scope;
    const requestOptions = routeExplicitSessionId
      ? { sessionScopeKey: scope, sessionId: created.session_id }
      : { sessionScopeKey: scope };
    const current = await api.model.scene(requestOptions);
    assertCurrent();
    if (typeof current.revision !== "number" || !Number.isSafeInteger(current.revision)) throw new Error("The created scene revision is unavailable.");
    const binding = createProjectAuthoringSessionBinding(
      api,
      response.project_id,
      created.session_id,
      routeExplicitSessionId ? { routeExplicitSessionId: true } : undefined,
    );
    await binding.verifyCurrent();
    assertCurrent();
    // Scene and selected storage passed the bounded JSON validator above.
    commitDispatched = true;
    const committed = await api.model.commitTransaction(
      { kind: "replace_scene", base_revision: current.revision, scene: scene as JsonObject },
      requestOptions,
    );
    assertCurrent();
    await binding.verifyCurrent();
    assertCurrent();
    if (committed.transaction_kind !== "replace_scene" || committed.scene_revision !== current.revision + 1) throw new Error("Unexpected scene revision. Import will not be retried.");
    if (storageFallbackReason) {
      toast.warning("Output storage adjusted for server", storageFallbackReason);
    }
    return {
      binding,
      publication: {
        sessionId: created.session_id,
        committedSceneRevision: committed.scene_revision,
      },
    };
  } catch (error) {
    if (!commitDispatched) {
      await cleanupUncommittedScratchSession(api, created.session_id, createdScope);
    }
    throw error;
  }
}

type ProjectActivationContext = Pick<CommandContext,
  "api" | "pendingForms" | "resources" | "authoringHistory" | "projectDocument" | "runtimeContext" | "layout">;

/** Only the archive owner's explicit authoring projection can create a workspace. */
export async function openAndActivateAuthoringProject(
  context: ProjectActivationContext,
  source: ProjectArchiveSource,
) {
  const controller = context.projectDocument;
  if (!controller) throw new Error("Project document lifecycle is unavailable.");
  if (controller.getSnapshot().resource?.dirty) throw new Error("Save or close the current project before opening another.");
  const apiScope = context.api?.resourceCacheScope;
  let release: () => void = () => undefined;
  let assertTransition: () => void = () => undefined;
  let finalizeTransition: () => void = () => { throw new Error("No authoring transition was prepared."); };
  const assertCurrent = () => {
    assertTransition();
    if (!context.api || context.api.resourceCacheScope !== apiScope) throw new Error("The API connection changed; opening was stopped.");
  };
  let publication: ActivatedSessionPublication | null = null;
  try {
    const opened = await controller.open(source, async (response, beforeSessionCreate, sessionCreateKnown) => {
      const { api, resources, pendingForms: registry, runtimeContext } = context;
      if (!api || !resources || !registry) throw new Error("Authoring activation services are unavailable. The archive is retained.");
      const guard = await registry.prepareTransition({ applyPendingChanges: false });
      release = () => guard.release();
      assertTransition = () => guard.assertCurrent();
      finalizeTransition = () => {
        guard.assertCurrent();
        registry.clear();
        context.authoringHistory?.clear();
      };
      assertCurrent();
      const ensureEmpty = async () => {
        assertCurrent();
        const collection = await api.sessions.list();
        assertCurrent();
        if (collection.sessions.some((session) => session.current)) throw new Error("Close the current workspace before opening this authoring project.");
      };
      const activated = await activateProjectScene({ api, resources, runtimeContext }, {
        project_id: response.project_id, name: response.name, scene_document: response.authoring_scene_document,
      }, { assertCurrent, ensureEmpty, beforeSessionCreate, sessionCreateKnown });
      publication = activated.publication;
      return activated.binding;
    }, { assertCurrent, finalize: () => { assertCurrent(); finalizeTransition(); } });
    if (publication && context.api && context.resources) {
      publishActivatedSession({ api: context.api, resources: context.resources }, publication);
      const ui = (opened.authoring_scene_document?.editor as JsonObject | undefined)?.workspace_ui;
      if (ui) {
        restoreReport((publication as ActivatedSessionPublication).sessionId, ui);
        applyControlRoomUiState(context, ui, (publication as ActivatedSessionPublication).sessionId);
      }
    }
    return opened;
  } finally {
    release();
  }
}

/**
 * Opens a server-side `.fms` project (`POST /v2/persistence/projects/open-path`)
 * and activates its authoring scene when present.
 */
export async function openAndActivateServerProject(
  context: ProjectActivationContext,
  source: ProjectServerOpenSource | { uploaded: ServerProjectDocumentResource },
) {
  const controller = context.projectDocument;
  if (!controller) throw new Error("Project document lifecycle is unavailable.");
  if (controller.getSnapshot().resource?.dirty) throw new Error("Save or close the current project before opening another.");
  const apiScope = context.api?.resourceCacheScope;
  let release: () => void = () => undefined;
  let assertTransition: () => void = () => undefined;
  let finalizeTransition: () => void = () => { throw new Error("No authoring transition was prepared."); };
  const assertCurrent = () => {
    assertTransition();
    if (!context.api || context.api.resourceCacheScope !== apiScope) throw new Error("The API connection changed; opening was stopped.");
  };
  let publication: ActivatedSessionPublication | null = null;
  try {
    const open = "uploaded" in source
      ? controller.adoptServerProjectDocument.bind(controller, source.uploaded)
      : controller.openFromServerPath.bind(controller, source);
    const opened = await open(async (response, beforeSessionCreate, sessionCreateKnown) => {
      const { api, resources, pendingForms: registry, runtimeContext } = context;
      if (!api || !resources || !registry) throw new Error("Authoring activation services are unavailable. The archive is retained.");
      const guard = await registry.prepareTransition({ applyPendingChanges: false });
      release = () => guard.release();
      assertTransition = () => guard.assertCurrent();
      finalizeTransition = () => {
        guard.assertCurrent();
        registry.clear();
        context.authoringHistory?.clear();
      };
      assertCurrent();
      const ensureEmpty = async () => {
        assertCurrent();
        const collection = await api.sessions.list();
        assertCurrent();
        if (collection.sessions.some((session) => session.current)) throw new Error("Close the current workspace before opening this authoring project.");
      };
      const activated = await activateProjectScene({ api, resources, runtimeContext }, {
        project_id: response.project_id, name: response.name, scene_document: response.authoring_scene_document,
      }, { assertCurrent, ensureEmpty, beforeSessionCreate, sessionCreateKnown });
      publication = activated.publication;
      return activated.binding;
    }, { assertCurrent, finalize: () => { assertCurrent(); finalizeTransition(); } });
    if (publication && context.api && context.resources) {
      publishActivatedSession({ api: context.api, resources: context.resources }, publication);
      const ui = (opened.authoring_scene_document?.editor as JsonObject | undefined)?.workspace_ui;
      if (ui) {
        restoreReport((publication as ActivatedSessionPublication).sessionId, ui);
        applyControlRoomUiState(context, ui, (publication as ActivatedSessionPublication).sessionId);
      }
    }
    return opened;
  } finally {
    release();
  }
}
