import type { ControlRoomApi } from "../api/ControlRoomApi";
import { sceneDocumentPayload } from "../authoring/sceneDocumentPayload";
import {
  confirmedSessionResourceIdentity,
  sessionResourceIdentitiesEqual,
  sessionResourceIdentityFromStatus,
  sessionRequestScopeKey,
  type SessionResourceIdentity,
} from "../resources/sessionResourceIdentity";
import type {
  ProjectAuthoringSessionBinding,
  ProjectDocumentController,
} from "./ProjectDocumentController";

/** Bind only the session acknowledged by an explicit create/restore operation.
 * A status/collection failure can be retried read-only; a captured epoch can
 * never be silently replaced by the new current session or API client.
 */
export function createProjectAuthoringSessionBinding(
  api: Pick<ControlRoomApi, "sessions" | "model" | "resourceCacheScope">,
  projectId: string,
  acceptedSessionId: string,
  options?: { readonly routeExplicitSessionId?: boolean },
): ProjectAuthoringSessionBinding {
  if (!projectId || !acceptedSessionId) throw new Error("A confirmed project and workspace are required.");
  const apiScope = api.resourceCacheScope;
  const routeExplicitSessionId = options?.routeExplicitSessionId === true;
  let pinned: SessionResourceIdentity | null = null;
  const verifyCurrent = async () => {
    if (api.resourceCacheScope !== apiScope) throw new Error("The API connection changed. Save was stopped.");
    const scope = sessionRequestScopeKey(pinned);
    const statusOptions =
      scope || routeExplicitSessionId
        ? {
            ...(scope ? { sessionScopeKey: scope } : {}),
            ...(routeExplicitSessionId ? { sessionId: acceptedSessionId } : {}),
          }
        : undefined;
    const [collection, status] = await Promise.all([
      api.sessions.list(),
      api.sessions.current.status(statusOptions),
    ]);
    const current = confirmedSessionResourceIdentity(
      sessionResourceIdentityFromStatus(status),
      collection,
      acceptedSessionId,
    );
    if (api.resourceCacheScope !== apiScope || !current || current.sessionId !== acceptedSessionId ||
        (pinned !== null && !sessionResourceIdentitiesEqual(pinned, current))) {
      throw new Error("The project's workspace changed. Save was stopped before writing a file.");
    }
    pinned ??= Object.freeze({ ...current });
  };
  return {
    projectId,
    verifyCurrent,
    async readSceneDocument() {
      await verifyCurrent();
      const scope = sessionRequestScopeKey(pinned);
      if (!scope) throw new Error("The project's workspace scope is unavailable.");
      const scene = await api.model.scene({
        sessionScopeKey: scope,
        ...(routeExplicitSessionId ? { sessionId: acceptedSessionId } : {}),
      });
      await verifyCurrent();
      return sceneDocumentPayload(scene);
    },
  };
}

/** Give a session that was just created its own project document, so it can be saved. */
export async function createProjectForSession(
  projectDocument: Pick<
    ProjectDocumentController,
    "create" | "bindAuthoringSession" | "synchronizeAuthoring"
  >,
  api: Parameters<typeof createProjectAuthoringSessionBinding>[0],
  name: string,
  acceptedSessionId: string,
  options?: { readonly routeExplicitSessionId?: boolean },
): Promise<void> {
  const project = await projectDocument.create(name);
  const binding = createProjectAuthoringSessionBinding(
    api,
    project.project_id,
    acceptedSessionId,
    options,
  );
  projectDocument.bindAuthoringSession(binding);
  await projectDocument.synchronizeAuthoring(
    await binding.readSceneDocument(),
    binding.verifyCurrent,
  );
}
