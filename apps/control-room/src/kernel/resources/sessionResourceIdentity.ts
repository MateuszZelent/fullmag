import type { LiveStatusResource, SessionListResource } from "../api/apiTypes";

export interface SessionResourceIdentity {
  readonly sessionId: string;
  readonly sessionEpoch: string;
  readonly requestScopeEpoch: string;
}

/** Status alone cannot authorize a cached session after collection changes. */
export function confirmedSessionResourceIdentity(
  identity: SessionResourceIdentity | null,
  collection: SessionListResource | null,
  expectedSessionId?: string | null,
): SessionResourceIdentity | null {
  if (!identity || !collection) return null;
  const explicitId = expectedSessionId?.trim();
  if (explicitId && explicitId !== "current") {
    if (identity.sessionId !== explicitId) return null;
    const matched = collection.sessions.some(
      (session) =>
        session.session_id === explicitId && session.status !== "preview",
    );
    return matched ? identity : null;
  }
  const current = collection.sessions.filter((session) => session.current);
  return current.length === 1 && current[0].session_id === identity.sessionId ? identity : null;
}

/** HTTP status can move to a new session before the collection is invalidated. */
export function sessionIdentityRecoveryRevision(
  identity: SessionResourceIdentity | null,
  collection: SessionListResource | null,
  expectedSessionId?: string | null,
): string | null {
  if (
    !identity ||
    !collection ||
    confirmedSessionResourceIdentity(identity, collection, expectedSessionId)
  ) {
    return null;
  }
  const currentIds = collection.sessions
    .flatMap((session) => session.current ? [session.session_id] : [])
    .sort();
  return `session-identity:${JSON.stringify([sessionRequestScopeKey(identity), expectedSessionId ?? null, currentIds])}`;
}

export function sessionResourceIdentityFromStatus(
  status: LiveStatusResource | null,
): SessionResourceIdentity | null {
  if (!status) return null;
  const sessionId = status.session.session_id?.trim();
  const sessionEpoch = status.session.session_epoch?.trim();
  const requestScopeEpoch = status.session.request_scope_epoch?.trim();
  if (!sessionId || !sessionEpoch || !requestScopeEpoch) return null;
  return { requestScopeEpoch, sessionEpoch, sessionId };
}

export function sessionResourceIdentitiesEqual(
  left: SessionResourceIdentity | null,
  right: SessionResourceIdentity | null,
): boolean {
  return (
    left === right ||
    (left !== null &&
      right !== null &&
      left.sessionId === right.sessionId &&
      left.sessionEpoch === right.sessionEpoch &&
      left.requestScopeEpoch === right.requestScopeEpoch)
  );
}

export function sessionScopedResourceKey(
  identity: SessionResourceIdentity,
  resourceKey: string,
): string {
  return `${sessionRequestScopeKey(identity)}|${resourceKey}`;
}

export function sessionResourceIdentityKey(
  identity: SessionResourceIdentity,
): string {
  return `${identity.sessionId}\u0000${identity.sessionEpoch}\u0000${identity.requestScopeEpoch}`;
}

export function sessionRequestScopeKey(
  identity: SessionResourceIdentity | null,
): string | null {
  if (!identity) return null;
  return `session=${encodeURIComponent(identity.sessionId)}&epoch=${encodeURIComponent(identity.sessionEpoch)}&request_scope_epoch=${encodeURIComponent(identity.requestScopeEpoch)}`;
}
