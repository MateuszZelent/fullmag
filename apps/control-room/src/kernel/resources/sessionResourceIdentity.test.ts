import { describe, expect, it } from "vitest";

import {
  confirmedSessionResourceIdentity,
  sessionCollectionTargetScope,
  sessionIdentityRecoveryRevision,
  sessionRequestScopeKey,
  sessionResourceIdentitiesEqual,
  sessionResourceIdentityFromStatus,
  sessionResourceIdentityKey,
  sessionScopedResourceKey,
} from "./sessionResourceIdentity";

describe("session resource identity", () => {
  it("requires exactly one current collection entry matching the status identity", () => {
    const identity = { sessionId: "session-a", sessionEpoch: "epoch-1", requestScopeEpoch: "api:1" };
    const collection = (sessions: { current: boolean; session_id: string }[]) => ({ sessions }) as import("../api/apiTypes").SessionListResource;
    expect(confirmedSessionResourceIdentity(identity, collection([]))).toBeNull();
    expect(confirmedSessionResourceIdentity(identity, collection([{ current: true, session_id: "session-b" }]))).toBeNull();
    expect(confirmedSessionResourceIdentity(identity, collection([{ current: false, session_id: "session-a" }]))).toBeNull();
    expect(confirmedSessionResourceIdentity(identity, collection([{ current: true, session_id: "session-a" }]))).toBe(identity);
  });
  it("keeps the header session scope stable when only runtime status advances", () => {
    const session = {
      session_id: "session-a",
      session_epoch: "epoch-1",
      request_scope_epoch: "api:1",
    };
    const status = (revision: number) => ({
      session: { ...session },
      resources: { command_completion_revision: revision, field_revision: revision },
    }) as unknown as import("../api/apiTypes").LiveStatusResource;
    const before = sessionResourceIdentityFromStatus(status(1));
    const after = sessionResourceIdentityFromStatus(status(2));
    expect(before).not.toBeNull();
    expect(before).not.toBe(after);
    expect(sessionResourceIdentitiesEqual(before, after)).toBe(true);
    expect(sessionRequestScopeKey(before)).toBe(sessionRequestScopeKey(after));
  });

  it("makes identical resource paths distinct across session epochs", () => {
    const first = { sessionId: "session-1", sessionEpoch: "epoch-1", requestScopeEpoch: "api:1" };
    const second = { sessionId: "session-1", sessionEpoch: "epoch-2", requestScopeEpoch: "api:2" };

    const resourceKey = ["", "v2", "sessions", "current", "data", "fields", "m", "vector"].join("/");
    expect(sessionScopedResourceKey(first, resourceKey))
      .not.toBe(sessionScopedResourceKey(second, resourceKey));
    expect(sessionResourceIdentitiesEqual(first, second)).toBe(false);
  });

  it("separates reopened sessions with the same scientific identity", () => {
    const first = { sessionId: "session-1", sessionEpoch: "epoch-1", requestScopeEpoch: "api:1" };
    const reopened = { ...first, requestScopeEpoch: "api:2" };
    expect(sessionResourceIdentitiesEqual(first, reopened)).toBe(false);
    expect(sessionScopedResourceKey(first, "model/scene"))
      .not.toBe(sessionScopedResourceKey(reopened, "model/scene"));
  });

  it("rejects a status without the complete authoritative identity", () => {
    expect(sessionResourceIdentityFromStatus(null)).toBeNull();
    expect(sessionResourceIdentityFromStatus({ session: {} } as never)).toBeNull();
    expect(sessionResourceIdentityFromStatus({
      session: { session_id: "session-1", session_epoch: " " },
    } as never)).toBeNull();
    expect(sessionResourceIdentityFromStatus({
      session: { session_id: "session-1", session_epoch: "epoch-1" },
    } as never)).toBeNull();
  });

  it("provides a stable opaque scope key for controller caches", () => {
    expect(
      sessionResourceIdentityKey({
        sessionId: "session-a",
        sessionEpoch: "session-a@7",
        requestScopeEpoch: "api:7",
      }),
    ).toBe("session-a\u0000session-a@7\u0000api:7");
  });

  it("rejects stale status identity when /v2/sessions already reports a newer session_scope or session_epoch", () => {
    const staleA1 = {
      sessionId: "session-a",
      sessionEpoch: "epoch-a1",
      requestScopeEpoch: "inst-1:1",
    };
    const freshA2 = {
      sessionId: "session-a",
      sessionEpoch: "epoch-a2",
      requestScopeEpoch: "inst-1:2",
    };
    const scopeA1 = sessionRequestScopeKey(staleA1)!;
    const scopeA2 = sessionRequestScopeKey(freshA2)!;

    const listAtA1 = {
      sessions: [
        {
          current: true,
          session_id: "session-a",
          status: "ready",
          session_epoch: 1,
          session_scope: scopeA1,
        },
      ],
    } as unknown as import("../api/apiTypes").SessionListResource;

    const listAtA2ByScope = {
      sessions: [
        {
          current: true,
          session_id: "session-a",
          status: "ready",
          session_epoch: 2,
          session_scope: scopeA2,
        },
      ],
    } as unknown as import("../api/apiTypes").SessionListResource;

    const listAtA2ByEpochOnly = {
      sessions: [
        {
          current: true,
          session_id: "session-a",
          status: "ready",
          session_epoch: 2,
        },
      ],
    } as unknown as import("../api/apiTypes").SessionListResource;

    // Matching A@1 confirms for both explicit session ID and current alias.
    expect(confirmedSessionResourceIdentity(staleA1, listAtA1, "session-a")).toBe(staleA1);
    expect(confirmedSessionResourceIdentity(staleA1, listAtA1)).toBe(staleA1);
    expect(sessionIdentityRecoveryRevision(staleA1, listAtA1, "session-a")).toBeNull();
    expect(sessionCollectionTargetScope(listAtA2ByScope, "session-a")).toBe(scopeA2);
    expect(sessionCollectionTargetScope(listAtA2ByScope)).toBe(scopeA2);

    // Newer /v2/sessions (A@2) MUST NOT confirm stale status A@1 for explicit OR current target.
    expect(confirmedSessionResourceIdentity(staleA1, listAtA2ByScope, "session-a")).toBeNull();
    expect(confirmedSessionResourceIdentity(staleA1, listAtA2ByScope)).toBeNull();
    expect(confirmedSessionResourceIdentity(staleA1, listAtA2ByEpochOnly, "session-a")).toBeNull();
    expect(confirmedSessionResourceIdentity(staleA1, listAtA2ByEpochOnly)).toBeNull();

    // Recovery revision is non-null when stale status conflicts with newer list metadata.
    const revExplicit = sessionIdentityRecoveryRevision(staleA1, listAtA2ByScope, "session-a");
    const revCurrent = sessionIdentityRecoveryRevision(staleA1, listAtA2ByScope);
    expect(revExplicit).not.toBeNull();
    expect(revCurrent).not.toBeNull();
    expect(confirmedSessionResourceIdentity(freshA2, listAtA2ByScope, "session-a")).toBe(freshA2);
    expect(confirmedSessionResourceIdentity(freshA2, listAtA2ByScope)).toBe(freshA2);
  });
});
