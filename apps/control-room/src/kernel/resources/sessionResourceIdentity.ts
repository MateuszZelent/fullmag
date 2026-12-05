import type { LiveStatusResource, SessionListResource } from "../api/apiTypes";

export interface SessionResourceIdentity {
  readonly sessionId: string;
  readonly sessionEpoch: string;
  readonly requestScopeEpoch: string;
}

function parseNumericRequestScopeEpoch(requestScopeEpoch: string): number | null {
  const trimmed = requestScopeEpoch.trim();
  if (!trimmed) return null;
  const tail = trimmed.includes(":")
    ? trimmed.slice(trimmed.lastIndexOf(":") + 1).trim()
    : trimmed;
  const parsed = Number(tail);
  return Number.isSafeInteger(parsed) && parsed >= 0 ? parsed : null;
}

function sessionSummaryMatchesIdentity(
  session: SessionListResource["sessions"][number],
  identity: SessionResourceIdentity,
): boolean {
  if (session.session_id !== identity.sessionId) {
    return false;
  }
  const listScope =
    typeof session.session_scope === "string" ? session.session_scope.trim() : "";
  if (listScope.length > 0) {
    const statusScope = sessionRequestScopeKey(identity);
    if (statusScope !== listScope) {
      return false;
    }
  }
  if (
    typeof session.session_epoch === "number" &&
    Number.isSafeInteger(session.session_epoch) &&
    session.session_epoch >= 0
  ) {
    const statusNumericEpoch = parseNumericRequestScopeEpoch(identity.requestScopeEpoch);
    if (statusNumericEpoch !== null && statusNumericEpoch !== session.session_epoch) {
      return false;
    }
  }
  return true;
}

/**
 * Returns the latest `session_scope` advertised by `GET /v2/sessions` for the
 * active target (explicit session ID or unique `current` session), or `null` if unavailable.
 */
export function sessionCollectionTargetScope(
  collection: SessionListResource | null,
  expectedSessionId?: string | null,
): string | null {
  if (!collection) return null;
  const explicitId = expectedSessionId?.trim();
  if (explicitId && explicitId !== "current") {
    const matched = collection.sessions.find(
      (session) => session.session_id === explicitId && session.status !== "preview",
    );
    return matched?.session_scope?.trim() || null;
  }
  const current = collection.sessions.filter((session) => session.current);
  if (current.length !== 1) return null;
  return current[0]?.session_scope?.trim() || null;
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
        session.session_id === explicitId &&
        session.status !== "preview" &&
        sessionSummaryMatchesIdentity(session, identity),
    );
    return matched ? identity : null;
  }
  const current = collection.sessions.filter((session) => session.current);
  return current.length === 1 && sessionSummaryMatchesIdentity(current[0]!, identity)
    ? identity
    : null;
}

/** HTTP status can move to a new session (or generation) before the collection or status is invalidated. */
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
  const explicitId = expectedSessionId?.trim();
  const relevantSummaries =
    explicitId && explicitId !== "current"
      ? collection.sessions
          .filter((session) => session.session_id === explicitId && session.status !== "preview")
          .map((session) => [
            session.session_id,
            session.session_scope?.trim() || null,
            session.session_epoch ?? null,
          ])
      : collection.sessions
          .filter((session) => session.current)
          .map((session) => [
            session.session_id,
            session.session_scope?.trim() || null,
            session.session_epoch ?? null,
          ])
          .sort((a, b) => String(a[0]).localeCompare(String(b[0])));
  return `session-identity:${JSON.stringify([sessionRequestScopeKey(identity), expectedSessionId ?? null, relevantSummaries])}`;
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
