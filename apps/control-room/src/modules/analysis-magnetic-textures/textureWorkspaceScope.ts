import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { sessionCollectionTargetScope } from "@/kernel/resources/sessionResourceIdentity";

const EMPTY_PREFIX = "empty-texture=";

export function emptyTextureWorkspaceScope(token?: string | null): string | null {
  return token ? EMPTY_PREFIX + token : null;
}

// A missing client identity is unknown until the server confirms an empty workspace.
export async function resolveTextureWorkspaceScope(api: ControlRoomApi): Promise<string> {
  const sessionScope = api.getSessionScopeKey?.();
  if (sessionScope) return sessionScope;
  if (!api.sessions?.list) throw new Error("A confirmed texture workspace scope is required.");
  const collection = await api.sessions.list();
  if (api.getSessionScopeKey?.()) {
    throw new Error("A confirmed texture workspace scope is required.");
  }
  const current = collection.sessions.filter(session => session.current);
  const scope = current.length
    ? sessionCollectionTargetScope(collection)
    : emptyTextureWorkspaceScope(collection.empty_texture_workspace_scope);
  if (!scope) throw new Error("A confirmed texture workspace scope is required.");
  return scope;
}
