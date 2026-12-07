export interface MeshTopologyRenderedConfirmation {
  meshRevision: number | string;
  rendererId: string;
}

const DEFAULT_MESH_RENDERED_SESSION_KEY = "__default__";
const latestMeshTopologyRenderedBySession = new Map<
  string,
  MeshTopologyRenderedConfirmation
>();

export function recordMeshTopologyRenderedConfirmation(
  confirmation: MeshTopologyRenderedConfirmation,
  sessionId?: string | null,
): void {
  const key =
    typeof sessionId === "string" && sessionId.trim().length > 0
      ? sessionId.trim()
      : DEFAULT_MESH_RENDERED_SESSION_KEY;
  latestMeshTopologyRenderedBySession.set(key, confirmation);
}

export function getLatestMeshTopologyRenderedConfirmation(
  sessionId?: string | null,
): MeshTopologyRenderedConfirmation | null {
  const key =
    typeof sessionId === "string" && sessionId.trim().length > 0
      ? sessionId.trim()
      : null;
  if (key) {
    return (
      latestMeshTopologyRenderedBySession.get(key) ??
      latestMeshTopologyRenderedBySession.get(DEFAULT_MESH_RENDERED_SESSION_KEY) ??
      null
    );
  }
  return (
    latestMeshTopologyRenderedBySession.get(DEFAULT_MESH_RENDERED_SESSION_KEY) ??
    null
  );
}

export function resetMeshTopologyRenderedConfirmations(): void {
  latestMeshTopologyRenderedBySession.clear();
}
