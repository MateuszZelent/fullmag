import { beforeEach, describe, expect, it } from "vitest";

import {
  buildSessionErrorScopeKey,
  countScopedSessionErrors,
  createSessionErrorStore,
  formatSessionErrorsForAiReport,
  liveProblemsToSessionErrorEntries,
  mergeErrorLists,
  sessionErrorStore,
  splitBackendScopeKey,
  type SessionErrorStorage,
} from "./sessionErrorStore";
import type { SessionErrorHistoryResource } from "../api/apiTypes";

describe("sessionErrorStore", () => {
  beforeEach(() => {
    sessionErrorStore.resetForTests();
  });

  it("deduplicates repeated identical errors and preserves first/last timestamps", () => {
    sessionErrorStore.setSessionScope("session-py-fem", "scope-session-py-fem");
    sessionErrorStore.record({
      category: "api",
      code: "HTTP_503",
      message: "Backend unavailable",
      path: "/v2/sessions/current/status",
      source: "http",
      timestampMs: 1_000,
      title: "HTTP 503",
    });
    sessionErrorStore.record({
      category: "api",
      code: "HTTP_503",
      message: "Backend unavailable",
      path: "/v2/sessions/current/status",
      source: "http",
      timestampMs: 2_500,
      title: "HTTP 503",
    });

    const snapshot = sessionErrorStore.getSnapshot();
    expect(snapshot.entries).toHaveLength(1);
    expect(snapshot.entries[0]?.count).toBe(2);
    expect(snapshot.entries[0]?.firstSeenMs).toBe(1_000);
    expect(snapshot.entries[0]?.lastSeenMs).toBe(2_500);
  });

  it("merges frontend, backend, api, and model errors into a structured AI Markdown report", () => {
    const first = sessionErrorStore.record({
      category: "frontend",
      code: "UNHANDLED_REJECTION",
      detail: "TypeError: Cannot read properties of undefined\n    at MeshPanel.tsx:42",
      message: "Cannot read properties of undefined",
      source: "window.unhandledrejection",
      timestampMs: 1_700_000_000_000,
      title: "Unhandled promise rejection",
    });
    const second = sessionErrorStore.record({
      category: "backend",
      code: "COMMAND_FAILED",
      message: "The FEM mesh needs a surrounding air domain",
      path: "mesh.build-shared-domain",
      requestId: "fm-2bf4aa7b",
      source: "backend:command_queue",
      timestampMs: 1_700_000_005_000,
      title: "mesh_build failed",
    });

    const merged = mergeErrorLists([second], [first, second]);
    expect(merged).toHaveLength(2);

    const report = formatSessionErrorsForAiReport(merged, {
      discretization: "fem",
      generatedAtIso: "2026-11-24T11:00:00.000Z",
      meshRevision: 6,
      sceneRevision: 15,
      sessionId: "py-antidot-1000x500x10-fem",
      url: "http://127.0.0.1:3410/session/py-antidot-1000x500x10-fem",
    });

    expect(report).toContain("# Fullmag Session Error Report");
    expect(report).toContain("`py-antidot-1000x500x10-fem`");
    expect(report).toContain("Solver lane:** `FEM`");
    expect(report).toContain("Frontend 1 · Backend 1 · API/WS 0 · Model 0");
    expect(report).toContain("mesh_build failed (`COMMAND_FAILED`)");
    expect(report).toContain("TypeError: Cannot read properties of undefined");
  });

  it("clears recorded session errors cleanly", () => {
    sessionErrorStore.record({
      category: "frontend",
      message: "Boom",
      source: "console.error",
      title: "Console error",
    });
    expect(sessionErrorStore.getSnapshot().entries).toHaveLength(1);

    sessionErrorStore.clear();
    expect(sessionErrorStore.getSnapshot().entries).toHaveLength(0);
  });

  it("persists only unacknowledged occurrences and replays stable receipt IDs after reload", () => {
    const storage = createMemoryStorage();
    const firstTab = createSessionErrorStore({
      createEventId: () => "occurrence-1",
      storage,
    });
    firstTab.setSessionScope("session-a", "scope-a");
    firstTab.applyResource("scope-a", emptyHistory("session-a"));
    firstTab.record({
      category: "frontend",
      message: "Renderer failed",
      source: "window.error",
      timestampMs: 10,
      title: "Renderer error",
    });

    expect(firstTab.getAppendBatch()).toEqual({
      clearGeneration: 0,
      events: [
        expect.objectContaining({
          eventId: "occurrence-1",
          firstSeenMs: 10,
          lastSeenMs: 10,
          count: 1,
        }),
      ],
    });

    const reloadedTab = createSessionErrorStore({ storage });
    reloadedTab.setSessionScope("session-a", "scope-a");
    expect(reloadedTab.getSnapshot().entries[0]?.message).toBe("Renderer failed");
    expect(reloadedTab.getAppendBatch()?.events[0]?.eventId).toBe("occurrence-1");

    const entry: SessionErrorHistoryResource["entries"][number] = {
      category: "frontend",
      code: null,
      count: 1,
      detail: null,
      fingerprint: "frontend|window.error||renderer error||renderer failed",
      firstSeenMs: 10,
      id: "server-entry-1",
      lastSeenMs: 10,
      message: "Renderer failed",
      path: null,
      requestId: null,
      sessionId: "session-a",
      severity: "error",
      source: "window.error",
      title: "Renderer error",
    };
    expect(
      reloadedTab.acknowledgeAppend("scope-a", ["occurrence-1"], {
        clearGeneration: 0,
        entries: [entry],
        revision: 1,
        sessionId: "session-a",
      }),
    ).toBe(true);
    expect(storage.getItem("fullmag:session-errors:outbox:v1:session-a")).toBeNull();
    expect(storage.keys()).toEqual([]);
  });

  it("keeps pending diagnostics visible while offline", () => {
    const store = createSessionErrorStore({
      createEventId: () => "offline-event",
      storage: createMemoryStorage(),
    });
    store.setSessionScope("session-offline", "scope-offline");
    store.record({
      category: "api",
      message: "Request timed out",
      source: "http",
      title: "API timeout",
    });
    store.markSyncFailed("scope-offline");

    expect(store.getSnapshot()).toMatchObject({
      entries: [expect.objectContaining({ message: "Request timed out" })],
      pendingCount: 1,
      syncStatus: "offline",
    });
  });

  it("fences replies from an earlier session scope", () => {
    const store = createSessionErrorStore({ storage: createMemoryStorage() });
    store.setSessionScope("session-a", "scope-a");
    store.setSessionScope("session-b", "scope-b");

    expect(
      store.applyResource("scope-a", emptyHistory("session-a")),
    ).toBe(false);
    expect(store.getSnapshot()).toMatchObject({
      entries: [],
      sessionId: "session-b",
      syncStatus: "loading",
    });
  });

  it("does not restore pre-clear events after an authoritative clear generation arrives", () => {
    const store = createSessionErrorStore({
      createEventId: () => "before-clear",
      storage: createMemoryStorage(),
    });
    store.setSessionScope("session-clear", "scope-clear");
    store.applyResource("scope-clear", emptyHistory("session-clear"));
    store.record({
      category: "backend",
      message: "Old failure",
      source: "command",
      title: "Command failed",
    });

    expect(
      store.applyResource("scope-clear", {
        ...emptyHistory("session-clear"),
        clearGeneration: 1,
        revision: 2,
      }),
    ).toBe(true);
    expect(store.getSnapshot()).toMatchObject({
      clearGeneration: 1,
      entries: [],
      pendingCount: 0,
    });
    expect(store.getAppendBatch()).toBeNull();
  });

  it("clears the visible history immediately and queues later events for the new generation", () => {
    const store = createSessionErrorStore({
      createEventId: () => `event-${Date.now()}`,
      storage: createMemoryStorage(),
    });
    store.setSessionScope("session-clear", "scope-clear");
    store.applyResource("scope-clear", emptyHistory("session-clear"));
    store.record({
      category: "frontend",
      message: "Before clear",
      source: "console.error",
      title: "Console error",
    });

    store.clear();
    store.record({
      category: "frontend",
      message: "After clear",
      source: "console.error",
      title: "Console error",
    });

    expect(store.getSnapshot()).toMatchObject({
      clearGeneration: 1,
      entries: [expect.objectContaining({ message: "After clear" })],
      pendingClear: true,
      pendingCount: 1,
    });
    expect(store.getAppendBatch()).toBeNull();

    expect(
      store.acknowledgeClear("scope-clear", {
        clearGeneration: 1,
        entries: [],
        revision: 2,
        sessionId: "session-clear",
      }),
    ).toBe(true);
    expect(store.getSnapshot()).toMatchObject({
      pendingClear: false,
      entries: [expect.objectContaining({ message: "After clear" })],
    });
    expect(store.getAppendBatch()).toMatchObject({
      clearGeneration: 1,
      events: [expect.objectContaining({ message: "After clear" })],
    });
  });

  it("rebases fresh errors onto the server clear generation discovered during hydration", () => {
    const store = createSessionErrorStore({
      createEventId: () => "fresh-before-hydration",
      storage: createMemoryStorage(),
    });
    store.setSessionScope("session-reopened", "scope-reopened");
    store.record({
      category: "frontend",
      message: "New browser error",
      source: "window.error",
      title: "Browser error",
    });

    store.applyResource("scope-reopened", {
      ...emptyHistory("session-reopened"),
      clearGeneration: 4,
      revision: 8,
    });

    expect(store.getSnapshot()).toMatchObject({
      clearGeneration: 4,
      entries: [expect.objectContaining({ message: "New browser error" })],
      pendingCount: 1,
    });
    expect(store.getAppendBatch()).toMatchObject({ clearGeneration: 4 });
  });

  it("drops queued pre-clear events but keeps new events recorded during generation recovery", () => {
    let eventId = 0;
    const store = createSessionErrorStore({
      createEventId: () => `recovery-${++eventId}`,
      storage: createMemoryStorage(),
    });
    store.setSessionScope("session-recovery", "scope-recovery");
    store.applyResource("scope-recovery", emptyHistory("session-recovery"));
    store.record({
      category: "frontend",
      message: "Queued before clear",
      source: "window.error",
      title: "Browser error",
    });

    store.markGenerationUnknown("scope-recovery");
    store.record({
      category: "frontend",
      message: "Recorded while recovering",
      source: "window.error",
      title: "Browser error",
    });
    store.applyResource("scope-recovery", {
      ...emptyHistory("session-recovery"),
      clearGeneration: 1,
      revision: 2,
    });

    expect(store.getSnapshot().entries.map((entry) => entry.message)).toEqual([
      "Recorded while recovering",
    ]);
    expect(store.getAppendBatch()).toMatchObject({
      clearGeneration: 1,
      events: [expect.objectContaining({ message: "Recorded while recovering" })],
    });
  });

  it("keeps late command and transport failures from polluting the next session", () => {
    const store = createSessionErrorStore({ storage: createMemoryStorage() });
    store.setSessionScope("first", "first-scope");
    store.applyResource("first-scope", emptyHistory("first"));
    store.setSessionScope("next", "next-scope");
    store.applyResource("next-scope", emptyHistory("next"));
    const issue = { category: "api", source: "http", title: "Failed request" } as const;
    store.recordForScope("first-scope", { ...issue, message: "Late failure" });
    store.recordForScope("next-scope", { ...issue, message: "Current failure" });

    expect(store.getAppendBatch()?.events.map((event) => event.message)).toEqual(["Current failure"]);
  });

  it("rebinds events recorded after a clear from another browser tab", () => {
    const store = createSessionErrorStore({ storage: createMemoryStorage() });
    const key = "scope-remote-clear";
    const session = "session-remote-clear";
    store.setSessionScope(session, key);
    store.applyResource(key, emptyHistory(session));

    for (const [message, timestampMs] of [["before remote clear", 100], ["after remote clear", 200]] as const) {
      store.record({ category: "frontend", message, source: "window.error", timestampMs, title: "Browser error" });
    }
    const newHistory = { ...emptyHistory(session), clearGeneration: 1, clearedAtMs: 150, revision: 2 };
    store.applyResource(key, newHistory);

    expect(store.getAppendBatch()).toMatchObject({
      clearGeneration: 1,
      events: [expect.objectContaining({ message: "after remote clear" })],
    });
  });

  it("limits append batches to twenty events", () => {
    let eventId = 0;
    const store = createSessionErrorStore({
      createEventId: () => `batch-${++eventId}`,
      storage: createMemoryStorage(),
    });
    store.setSessionScope("session-batch", "scope-batch");
    store.applyResource("scope-batch", emptyHistory("session-batch"));
    for (let index = 0; index < 21; index += 1) {
      store.record({
        category: "frontend",
        message: `Failure ${index}`,
        source: "window.error",
        title: `Failure ${index}`,
      });
    }

    expect(store.getAppendBatch()?.events).toHaveLength(20);
    expect(store.getSnapshot().pendingCount).toBe(21);
  });

  it("migrates legacy sessionStorage entries once with stable event IDs", () => {
    const storage = createMemoryStorage();
    storage.setItem(
      "fullmag:session-errors:v1:session-legacy",
      JSON.stringify([
        {
          category: "model",
          code: null,
          count: 3,
          detail: null,
          fingerprint: "model|mesh||mesh error||mesh failed",
          firstSeenMs: 5,
          id: "err/5 0",
          lastSeenMs: 15,
          message: "Mesh failed",
          path: null,
          requestId: null,
          sessionId: "session-legacy",
          severity: "error",
          source: "mesh",
          title: "Mesh error",
        },
      ]),
    );

    const firstLoad = createSessionErrorStore({ storage });
    firstLoad.setSessionScope("session-legacy", "scope-legacy");
    firstLoad.applyResource("scope-legacy", emptyHistory("session-legacy"));
    const eventId = firstLoad.getAppendBatch()?.events[0]?.eventId;
    expect(eventId).toBeTruthy();
    expect(storage.getItem("fullmag:session-errors:v1:session-legacy")).toBeNull();

    const secondLoad = createSessionErrorStore({ storage });
    secondLoad.setSessionScope("session-legacy", "scope-legacy");
    expect(secondLoad.getAppendBatch()?.events[0]?.eventId).toBe(eventId);
    expect(secondLoad.getAppendBatch()?.events[0]?.count).toBe(3);
  });

  it("isolates pending clear and append batches by composite (backend, sessionId, epoch) scopeKey", () => {
    const storage = createMemoryStorage();
    const store = createSessionErrorStore({
      createEventId: (_t, seq) => `scoped-${seq}`,
      storage,
    });
    const localScope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=shared-id&epoch=e1&request_scope_epoch=r1",
    )!;
    const remoteScope = buildSessionErrorScopeKey(
      "https://hpc.example.org/backend_1",
      "session=shared-id&epoch=e1&request_scope_epoch=r1",
    )!;

    // Open local session and record an error.
    store.setSessionScope("shared-id", localScope);
    store.applyResource(localScope, emptyHistory("shared-id"));
    store.record({
      category: "frontend",
      message: "Local viewport error",
      source: "window.error",
      title: "Local error",
    });
    expect(store.getAppendBatch(localScope)?.events).toHaveLength(1);
    expect(store.getAppendBatch(remoteScope)).toBeNull();
    expect(store.hasPendingClear(localScope)).toBe(false);

    // Switch to remote backend (even with identical sessionId/epoch) and clear it.
    store.setSessionScope("shared-id", remoteScope);
    store.applyResource(remoteScope, emptyHistory("shared-id"));
    store.record({
      category: "api",
      message: "Remote backend error",
      source: "http",
      title: "Remote error",
    });
    store.clear();

    // Only remoteScope has a pending clear; localScope MUST NOT see it.
    expect(store.hasPendingClear(remoteScope)).toBe(true);
    expect(store.hasPendingClear(localScope)).toBe(false);
    expect(store.getAppendBatch(localScope)).toBeNull();

    // Switching back to local preserves local's state untouched and has NO pending clear.
    store.setSessionScope("shared-id", localScope);
    expect(store.hasPendingClear(localScope)).toBe(false);
    expect(store.hasPendingClear(remoteScope)).toBe(false);
    expect(store.getAppendBatch(localScope)?.events.map((event) => event.message)).toEqual([
      "Local viewport error",
    ]);
  });

  it("isolates persisted outbox events and pending clear across epochs on the same (backend, sessionId)", () => {
    const storage = createMemoryStorage();
    const firstStore = createSessionErrorStore({
      createEventId: (_t, seq) => `ep-event-${seq}`,
      storage,
    });
    const epoch1Scope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=shared-id&epoch=e1&request_scope_epoch=r1",
    )!;
    const epoch2Scope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=shared-id&epoch=e2&request_scope_epoch=r2",
    )!;
    const sameEpochNewRequestScope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=shared-id&epoch=e1&request_scope_epoch=r2",
    )!;

    // Record an error AND a pending clear (plus a post-clear error) in epoch 1.
    firstStore.setSessionScope("shared-id", epoch1Scope);
    firstStore.applyResource(epoch1Scope, emptyHistory("shared-id"));
    firstStore.record({
      category: "frontend",
      message: "Epoch 1 pre-clear failure",
      source: "window.error",
      title: "Epoch 1 error",
    });
    firstStore.clear();
    firstStore.record({
      category: "frontend",
      message: "Epoch 1 post-clear failure",
      source: "window.error",
      title: "Epoch 1 post-clear error",
    });
    expect(firstStore.hasPendingClear(epoch1Scope)).toBe(true);
    expect(firstStore.getSnapshot().pendingCount).toBe(1);
    expect(firstStore.getSnapshot().entries).toHaveLength(1);

    // Activating epoch 2 on the same (backend, sessionId) in the same store must inherit 0 events and no clear.
    firstStore.setSessionScope("shared-id", epoch2Scope);
    expect(firstStore.getSnapshot().entries).toEqual([]);
    expect(firstStore.getSnapshot().pendingCount).toBe(0);
    expect(firstStore.getSnapshot().pendingClear).toBe(false);
    expect(firstStore.hasPendingClear(epoch2Scope)).toBe(false);
    expect(firstStore.getAppendBatch(epoch2Scope)).toBeNull();

    // Changing only request_scope_epoch must also not inherit epoch 1's persisted outbox.
    firstStore.setSessionScope("shared-id", sameEpochNewRequestScope);
    expect(firstStore.getSnapshot().entries).toEqual([]);
    expect(firstStore.getSnapshot().pendingCount).toBe(0);
    expect(firstStore.hasPendingClear(sameEpochNewRequestScope)).toBe(false);

    // Re-hydrating epoch 2 into a fresh store instance must also inherit 0 events and no pending clear.
    const rehydrated = createSessionErrorStore({ storage });
    rehydrated.setSessionScope("shared-id", epoch2Scope);
    expect(rehydrated.getSnapshot().entries).toEqual([]);
    expect(rehydrated.getSnapshot().pendingCount).toBe(0);
    expect(rehydrated.getSnapshot().pendingClear).toBe(false);
    expect(rehydrated.hasPendingClear(epoch2Scope)).toBe(false);
    expect(rehydrated.getAppendBatch(epoch2Scope)).toBeNull();

    // Re-hydrating epoch 1 preserves epoch 1's own pending error and pending clear intact.
    rehydrated.setSessionScope("shared-id", epoch1Scope);
    expect(rehydrated.hasPendingClear(epoch1Scope)).toBe(true);
    expect(rehydrated.getSnapshot().pendingCount).toBe(1);
    expect(rehydrated.getSnapshot().entries.map((entry) => entry.message)).toEqual([
      "Epoch 1 post-clear failure",
    ]);
  });

  it("preserves legacy v1 entries for explicit local recovery without auto-uploading into an epoch-qualified scope or leaking across backends/epochs", () => {
    const storage = createMemoryStorage();
    storage.setItem(
      "fullmag:session-errors:v1:session-legacy",
      JSON.stringify([
        {
          category: "model",
          code: null,
          count: 2,
          detail: null,
          fingerprint: "model|mesh||mesh error||legacy mesh failed",
          firstSeenMs: 10,
          id: "legacy-entry-1",
          lastSeenMs: 20,
          message: "Legacy mesh failed",
          path: null,
          requestId: null,
          sessionId: "session-legacy",
          severity: "error",
          source: "mesh",
          title: "Mesh error",
        },
        {
          category: "model",
          code: null,
          count: 1,
          detail: null,
          fingerprint: "model|mesh||other error||other session failed",
          firstSeenMs: 30,
          id: "legacy-other-session",
          lastSeenMs: 30,
          message: "Other session failed",
          path: null,
          requestId: null,
          sessionId: "session-other",
          severity: "error",
          source: "mesh",
          title: "Other error",
        },
      ]),
    );

    const remoteScope = buildSessionErrorScopeKey(
      "https://hpc.example.org/backend_1",
      "session=session-legacy&epoch=e1&request_scope_epoch=r1",
    )!;
    const localEpoch1Scope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=session-legacy&epoch=e1&request_scope_epoch=r1",
    )!;
    const localEpoch2Scope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=session-legacy&epoch=e2&request_scope_epoch=r2",
    )!;

    const store = createSessionErrorStore({ storage });

    // Remote backend with the same sessionId must NOT see, steal, or delete the legacy local key.
    store.setSessionScope("session-legacy", remoteScope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.getSnapshot().entries).toEqual([]);
    expect(store.getRecoverableLegacyOutbox(remoteScope)).toEqual([]);
    expect(storage.getItem("fullmag:session-errors:v1:session-legacy")).not.toBeNull();

    // Opening an epoch-qualified local scope does NOT auto-upload unverified v1 entries; it preserves them for recovery.
    store.setSessionScope("session-legacy", localEpoch1Scope);
    store.applyResource(localEpoch1Scope, emptyHistory("session-legacy"));
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.getAppendBatch(localEpoch1Scope)).toBeNull();
    expect(storage.getItem("fullmag:session-errors:v1:session-legacy")).not.toBeNull();

    const recoverable = store.getRecoverableLegacyOutbox(localEpoch1Scope);
    expect(recoverable).toHaveLength(1);
    expect(recoverable[0]).toMatchObject({
      clearRequested: false,
      pendingCount: 1,
      sessionId: "session-legacy",
      sourceFormat: "legacy-v1-entries",
      storageId: "legacy-v1:session-legacy",
    });
    expect(recoverable[0]?.occurrences[0]?.eventId).toBe("legacy-legacy-entry-1");

    // Explicit opt-in recovery migrates ONLY the matching owner and leaves mismatched owner untouched.
    expect(store.applyRecoverableLegacyOutbox(localEpoch1Scope, recoverable[0]!.storageId)).toBe(true);
    expect(store.getSnapshot().pendingCount).toBe(1);
    expect(store.getSnapshot().entries.map((entry) => entry.message)).toEqual([
      "Legacy mesh failed",
    ]);
    expect(store.getAppendBatch(localEpoch1Scope)?.events).toEqual([
      expect.objectContaining({
        count: 2,
        eventId: "legacy-legacy-entry-1",
        message: "Legacy mesh failed",
      }),
    ]);
    const leftoverRaw = storage.getItem("fullmag:session-errors:v1:session-legacy");
    expect(leftoverRaw).not.toBeNull();
    expect(JSON.parse(leftoverRaw!)).toEqual([
      expect.objectContaining({ id: "legacy-other-session", sessionId: "session-other" }),
    ]);

    // A later epoch on the same local backend must NOT inherit epoch 1's recovered error.
    store.setSessionScope("session-legacy", localEpoch2Scope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.getSnapshot().entries).toEqual([]);
    expect(store.hasPendingClear(localEpoch2Scope)).toBe(false);
    expect(store.getRecoverableLegacyOutbox(localEpoch2Scope)).toEqual([]);

    const reloadedEpoch2 = createSessionErrorStore({ storage });
    reloadedEpoch2.setSessionScope("session-legacy", localEpoch2Scope);
    expect(reloadedEpoch2.getSnapshot().pendingCount).toBe(0);
    expect(reloadedEpoch2.getSnapshot().entries).toEqual([]);

    // Re-hydrating epoch 1 preserves pendingCount: 1 cleanly.
    reloadedEpoch2.setSessionScope("session-legacy", localEpoch1Scope);
    expect(reloadedEpoch2.getSnapshot().pendingCount).toBe(1);
    expect(reloadedEpoch2.getAppendBatch(localEpoch1Scope)?.events).toEqual([
      expect.objectContaining({ eventId: "legacy-legacy-entry-1" }),
    ]);
  });

  it("preserves legacy master (de7d8a94ca) outbox:v1 clearRequested and events for explicit recovery instead of auto-clearing a new epoch", () => {
    const storage = createMemoryStorage();
    // Exact key & JSON payload produced by base master (de7d8a94ca).
    const masterOutboxKey = "fullmag:session-errors:outbox:v1:session-a";
    storage.setItem(
      masterOutboxKey,
      JSON.stringify({
        version: 1,
        clearGeneration: 0,
        pendingClearGeneration: 1,
        clearRequested: true,
        occurrences: [
          {
            clearGeneration: 1,
            afterClearRequest: true,
            event: {
              category: "frontend",
              code: "UNHANDLED_REJECTION",
              count: 1,
              detail: null,
              eventId: "master-outbox-event-1",
              firstSeenMs: 120,
              lastSeenMs: 120,
              message: "Master outbox post-clear failure",
              path: null,
              requestId: null,
              severity: "error",
              source: "window.error",
              title: "Browser error",
            },
          },
        ],
      }),
    );

    const remoteScope = buildSessionErrorScopeKey(
      "https://hpc.example.org/backend_1",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;
    const localNewEpochScope = buildSessionErrorScopeKey(
      "http://127.0.0.1:8081",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;
    const localConfirmedEpochScope = buildSessionErrorScopeKey(
      "http://127.0.0.1:8081",
      "session=session-a&epoch=e1&request_scope_epoch=r1",
    )!;

    const store = createSessionErrorStore({ storage });

    // Remote backend with the same sessionId MUST NOT see, execute, or delete master's local outbox.
    store.setSessionScope("session-a", remoteScope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.getSnapshot().pendingClear).toBe(false);
    expect(store.hasPendingClear(remoteScope)).toBe(false);
    expect(store.getAppendBatch(remoteScope)).toBeNull();
    expect(store.getRecoverableLegacyOutbox(remoteScope)).toEqual([]);
    expect(storage.getItem(masterOutboxKey)).not.toBeNull();

    // Opening a new epoch of session-a MUST NOT auto-clear or auto-upload the legacy master outbox!
    store.setSessionScope("session-a", localNewEpochScope);
    store.applyResource(localNewEpochScope, emptyHistory("session-a"));
    expect(store.hasPendingClear(localNewEpochScope)).toBe(false);
    expect(store.getSnapshot().pendingClear).toBe(false);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.getAppendBatch(localNewEpochScope)).toBeNull();
    expect(storage.getItem(masterOutboxKey)).not.toBeNull();

    // The legacy outbox stays intact and inspectable for explicit recovery.
    const recoverable = store.getRecoverableLegacyOutbox(localNewEpochScope);
    expect(recoverable).toHaveLength(1);
    expect(recoverable[0]).toMatchObject({
      backend: null,
      clearGeneration: 0,
      clearRequested: true,
      pendingClearGeneration: 1,
      pendingCount: 1,
      sessionId: "session-a",
      sourceFormat: "legacy-session-only",
      storageId: "session-a",
      storageKey: masterOutboxKey,
    });
    expect(recoverable[0]?.occurrences).toEqual([
      expect.objectContaining({
        eventId: "master-outbox-event-1",
        message: "Master outbox post-clear failure",
      }),
    ]);

    // Explicit opt-in recovery into the confirmed scope with includeClear: true replays both clear and event.
    store.setSessionScope("session-a", localConfirmedEpochScope);
    expect(store.hasPendingClear(localConfirmedEpochScope)).toBe(false);
    expect(
      store.applyRecoverableLegacyOutbox(localConfirmedEpochScope, "session-a", {
        includeClear: true,
      }),
    ).toBe(true);
    expect(store.hasPendingClear(localConfirmedEpochScope)).toBe(true);
    expect(store.getSnapshot().pendingClear).toBe(true);
    expect(store.getSnapshot().pendingCount).toBe(1);
    expect(storage.getItem(masterOutboxKey)).toBeNull();
    expect(store.getRecoverableLegacyOutbox(localConfirmedEpochScope)).toEqual([]);

    expect(
      store.acknowledgeClear(localConfirmedEpochScope, {
        clearGeneration: 1,
        entries: [],
        revision: 2,
        sessionId: "session-a",
      }),
    ).toBe(true);
    expect(store.getAppendBatch(localConfirmedEpochScope)).toEqual({
      clearGeneration: 1,
      events: [
        expect.objectContaining({
          eventId: "master-outbox-event-1",
          message: "Master outbox post-clear failure",
        }),
      ],
    });

    // The new epoch remains completely uncontaminated.
    store.setSessionScope("session-a", localNewEpochScope);
    expect(store.hasPendingClear(localNewEpochScope)).toBe(false);
    expect(store.getAppendBatch(localNewEpochScope)).toBeNull();
    expect(store.getSnapshot().pendingCount).toBe(0);
  });

  it("recovers legacy events without auto-clearing when includeClear is omitted and supports dismissing preserved legacy outboxes", () => {
    const storage = createMemoryStorage();
    const masterOutboxKey = "fullmag:session-errors:outbox:v1:session-opt";
    storage.setItem(
      masterOutboxKey,
      JSON.stringify({
        version: 1,
        clearGeneration: 0,
        pendingClearGeneration: 1,
        clearRequested: true,
        occurrences: [
          {
            clearGeneration: 1,
            afterClearRequest: true,
            event: {
              category: "frontend",
              code: null,
              count: 1,
              detail: null,
              eventId: "opt-event-1",
              firstSeenMs: 200,
              lastSeenMs: 200,
              message: "Recoverable without destructive clear",
              path: null,
              requestId: null,
              severity: "error",
              source: "window.error",
              title: "Browser error",
            },
          },
        ],
      }),
    );

    const localScope = buildSessionErrorScopeKey(
      "http://127.0.0.1:8081",
      "session=session-opt&epoch=e1&request_scope_epoch=r1",
    )!;
    const store = createSessionErrorStore({ storage });
    store.setSessionScope("session-opt", localScope);
    store.applyResource(localScope, emptyHistory("session-opt"));

    // Default recovery (includeClear omitted) recovers events WITHOUT setting pendingClear.
    expect(store.applyRecoverableLegacyOutbox(localScope, "session-opt")).toBe(true);
    expect(store.hasPendingClear(localScope)).toBe(false);
    expect(store.getAppendBatch(localScope)).toEqual({
      clearGeneration: 0,
      events: [
        expect.objectContaining({
          eventId: "opt-event-1",
          message: "Recoverable without destructive clear",
        }),
      ],
    });
    expect(storage.getItem(masterOutboxKey)).toBeNull();

    // Dismiss removes an unwanted legacy outbox without applying it.
    storage.setItem(
      masterOutboxKey,
      JSON.stringify({
        version: 1,
        clearGeneration: 0,
        pendingClearGeneration: 1,
        clearRequested: true,
        occurrences: [],
      }),
    );
    expect(store.getRecoverableLegacyOutbox(localScope)).toHaveLength(1);
    store.dismissRecoverableLegacyOutbox("session-opt");
    expect(store.getRecoverableLegacyOutbox(localScope)).toEqual([]);
    expect(storage.getItem(masterOutboxKey)).toBeNull();
  });

  it("preserves legacy b7fdc641b backend-scoped outbox:v1 payloads per backend without auto-clearing a new epoch or leaking across backends", () => {
    const storage = createMemoryStorage();
    const localBackendOutboxKey =
      "fullmag:session-errors:outbox:v1:http://127.0.0.1:8081::session-a";
    storage.setItem(
      localBackendOutboxKey,
      JSON.stringify({
        version: 1,
        clearGeneration: 0,
        pendingClearGeneration: 1,
        clearRequested: true,
        occurrences: [
          {
            clearGeneration: 1,
            afterClearRequest: true,
            event: {
              category: "api",
              code: "HTTP_503",
              count: 1,
              detail: null,
              eventId: "b7-local-event-1",
              firstSeenMs: 250,
              lastSeenMs: 250,
              message: "Local b7fdc641b post-clear error",
              path: "/v2/sessions/session-a/status",
              requestId: "req-local-1",
              severity: "error",
              source: "http",
              title: "API HTTP 503",
            },
          },
        ],
      }),
    );

    const localNewEpochScope = buildSessionErrorScopeKey(
      "http://127.0.0.1:8081",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;
    const remoteScope = buildSessionErrorScopeKey(
      "https://remote.example",
      "session=session-a&epoch=e1&request_scope_epoch=r1",
    )!;

    const store = createSessionErrorStore({ storage });

    // A different backend MUST NOT see, steal, or apply http://127.0.0.1:8081's b7fdc641b legacy outbox.
    store.setSessionScope("session-a", remoteScope);
    store.applyResource(remoteScope, emptyHistory("session-a"));
    expect(store.hasPendingClear(remoteScope)).toBe(false);
    expect(store.getAppendBatch(remoteScope)).toBeNull();
    expect(store.getRecoverableLegacyOutbox(remoteScope)).toEqual([]);
    expect(
      store.applyRecoverableLegacyOutbox(remoteScope, "http://127.0.0.1:8081::session-a", {
        includeClear: true,
      }),
    ).toBe(false);
    expect(storage.getItem(localBackendOutboxKey)).not.toBeNull();

    // Opening a new epoch on the matching backend MUST NOT auto-clear or auto-upload either.
    store.setSessionScope("session-a", localNewEpochScope);
    store.applyResource(localNewEpochScope, emptyHistory("session-a"));
    expect(store.hasPendingClear(localNewEpochScope)).toBe(false);
    expect(store.getAppendBatch(localNewEpochScope)).toBeNull();
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(storage.getItem(localBackendOutboxKey)).not.toBeNull();

    // Matching backend exposes it for explicit recovery.
    const recoverable = store.getRecoverableLegacyOutbox(localNewEpochScope);
    expect(recoverable).toHaveLength(1);
    expect(recoverable[0]).toMatchObject({
      backend: "http://127.0.0.1:8081",
      clearRequested: true,
      pendingCount: 1,
      sessionId: "session-a",
      sourceFormat: "legacy-backend-session",
      storageId: "http://127.0.0.1:8081::session-a",
      storageKey: localBackendOutboxKey,
    });
    expect(recoverable[0]?.occurrences[0]?.eventId).toBe("b7-local-event-1");
  });

  it("isolates IPv6 backends on different ports for both active scoped outboxes and b7fdc641b legacy keys", () => {
    expect(
      splitBackendScopeKey("http://[::1]:3197::session=session-a&epoch=e1&request_scope_epoch=r1"),
    ).toEqual({
      backend: "http://[::1]:3197",
      requestScope: "session=session-a&epoch=e1&request_scope_epoch=r1",
    });
    expect(
      splitBackendScopeKey(
        "http://[2001:db8::1]:3197::session=session-a&epoch=e1&request_scope_epoch=r1",
      ),
    ).toEqual({
      backend: "http://[2001:db8::1]:3197",
      requestScope: "session=session-a&epoch=e1&request_scope_epoch=r1",
    });
    expect(splitBackendScopeKey("http://[::1]:3197")).toEqual({
      backend: null,
      requestScope: "http://[::1]:3197",
    });

    const storage = createMemoryStorage();
    const legacy3197Key = "fullmag:session-errors:outbox:v1:http://[::1]:3197::session-a";
    const legacy3198Key = "fullmag:session-errors:outbox:v1:http://[::1]:3198::session-a";
    storage.setItem(
      legacy3197Key,
      JSON.stringify({
        version: 1,
        clearGeneration: 0,
        pendingClearGeneration: 1,
        clearRequested: true,
        occurrences: [
          {
            clearGeneration: 1,
            afterClearRequest: true,
            event: {
              category: "api",
              code: "PORT_3197",
              count: 1,
              detail: null,
              eventId: "ipv6-3197-legacy",
              firstSeenMs: 100,
              lastSeenMs: 100,
              message: "Legacy error from [::1]:3197",
              path: null,
              requestId: null,
              severity: "error",
              source: "http",
              title: "IPv6 3197",
            },
          },
        ],
      }),
    );
    storage.setItem(
      legacy3198Key,
      JSON.stringify({
        version: 1,
        clearGeneration: 0,
        pendingClearGeneration: 1,
        clearRequested: true,
        occurrences: [
          {
            clearGeneration: 1,
            afterClearRequest: true,
            event: {
              category: "api",
              code: "PORT_3198",
              count: 1,
              detail: null,
              eventId: "ipv6-3198-legacy",
              firstSeenMs: 150,
              lastSeenMs: 150,
              message: "Legacy error from [::1]:3198",
              path: null,
              requestId: null,
              severity: "error",
              source: "http",
              title: "IPv6 3198",
            },
          },
        ],
      }),
    );

    const scope3197 = buildSessionErrorScopeKey(
      "http://[::1]:3197",
      "session=session-a&epoch=e1&request_scope_epoch=r1",
    )!;
    const scope3198 = buildSessionErrorScopeKey(
      "http://[::1]:3198",
      "session=session-a&epoch=e1&request_scope_epoch=r1",
    )!;

    const store = createSessionErrorStore({
      createEventId: (_t, seq) => `ipv6-live-${seq}`,
      localApiBaseUrl: "http://[::1]:3197",
      storage,
    });

    // Active scoped outboxes for [::1]:3197 and [::1]:3198 store separately and never collide.
    store.setSessionScope("session-a", scope3197);
    store.applyResource(scope3197, emptyHistory("session-a"));
    expect(store.hasPendingClear(scope3197)).toBe(false);
    expect(store.getAppendBatch(scope3197)).toBeNull();
    store.record({
      category: "frontend",
      message: "Live error on [::1]:3197",
      source: "window.error",
      title: "Live 3197",
    });

    store.setSessionScope("session-a", scope3198);
    store.applyResource(scope3198, emptyHistory("session-a"));
    expect(store.hasPendingClear(scope3198)).toBe(false);
    expect(store.getAppendBatch(scope3198)).toBeNull();
    store.record({
      category: "frontend",
      message: "Live error on [::1]:3198",
      source: "window.error",
      title: "Live 3198",
    });

    // Verify distinct persisted storage keys (no truncation at "::" inside "[::1]").
    expect(
      storage.getItem(
        "fullmag:session-errors:outbox:v1:http://[::1]:3197::session=session-a&epoch=e1&request_scope_epoch=r1",
      ),
    ).not.toBeNull();
    expect(
      storage.getItem(
        "fullmag:session-errors:outbox:v1:http://[::1]:3198::session=session-a&epoch=e1&request_scope_epoch=r1",
      ),
    ).not.toBeNull();

    // Legacy b7fdc641b keys NEVER collide or cross-leak across IPv6 ports.
    const recoverable3197 = store.getRecoverableLegacyOutbox(scope3197);
    expect(recoverable3197).toHaveLength(1);
    expect(recoverable3197[0]?.storageId).toBe("http://[::1]:3197::session-a");
    expect(recoverable3197[0]?.occurrences[0]?.eventId).toBe("ipv6-3197-legacy");

    const recoverable3198 = store.getRecoverableLegacyOutbox(scope3198);
    expect(recoverable3198).toHaveLength(1);
    expect(recoverable3198[0]?.storageId).toBe("http://[::1]:3198::session-a");
    expect(recoverable3198[0]?.occurrences[0]?.eventId).toBe("ipv6-3198-legacy");

    // Cross-port recovery attempt is rejected.
    expect(
      store.applyRecoverableLegacyOutbox(scope3198, "http://[::1]:3197::session-a", {
        includeClear: true,
      }),
    ).toBe(false);
    expect(storage.getItem(legacy3197Key)).not.toBeNull();

    // Reloading in a fresh store confirms active outboxes stayed completely isolated per IPv6 port.
    const reloaded = createSessionErrorStore({ localApiBaseUrl: "http://[::1]:3197", storage });
    reloaded.setSessionScope("session-a", scope3197);
    expect(reloaded.getAppendBatch(scope3197)?.events.map((e) => e.message)).toEqual([
      "Live error on [::1]:3197",
    ]);
    reloaded.setSessionScope("session-a", scope3198);
    expect(reloaded.getAppendBatch(scope3198)?.events.map((e) => e.message)).toEqual([
      "Live error on [::1]:3198",
    ]);
  });

  it("auto-migrates verified full-identity outboxes across backend trailing-slash normalization without touching other epochs", () => {
    const storage = createMemoryStorage();
    const trailingSlashKey =
      "fullmag:session-errors:outbox:v1:http://127.0.0.1:8081/::session=session-a&epoch=e1&request_scope_epoch=r1";
    const normalizedKey =
      "fullmag:session-errors:outbox:v1:http://127.0.0.1:8081::session=session-a&epoch=e1&request_scope_epoch=r1";
    storage.setItem(
      trailingSlashKey,
      JSON.stringify({
        version: 1,
        clearGeneration: 0,
        pendingClearGeneration: 1,
        clearRequested: true,
        occurrences: [
          {
            clearGeneration: 1,
            afterClearRequest: true,
            event: {
              category: "frontend",
              code: null,
              count: 1,
              detail: null,
              eventId: "verified-slash-event-1",
              firstSeenMs: 400,
              lastSeenMs: 400,
              message: "Verified full-identity event",
              path: null,
              requestId: null,
              severity: "error",
              source: "window.error",
              title: "Verified event",
            },
          },
        ],
      }),
    );

    const differentEpochScope = buildSessionErrorScopeKey(
      "http://127.0.0.1:8081",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;
    const matchingNormalizedScope = buildSessionErrorScopeKey(
      "http://127.0.0.1:8081",
      "session=session-a&epoch=e1&request_scope_epoch=r1",
    )!;

    const store = createSessionErrorStore({ storage });

    // A different epoch MUST NOT touch the e1 trailing-slash key.
    store.setSessionScope("session-a", differentEpochScope);
    expect(store.hasPendingClear(differentEpochScope)).toBe(false);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(storage.getItem(trailingSlashKey)).not.toBeNull();

    // Exact matching full identity (backend after trailing-slash normalization + session + epoch + request_scope_epoch) DOES auto-migrate.
    store.setSessionScope("session-a", matchingNormalizedScope);
    expect(store.hasPendingClear(matchingNormalizedScope)).toBe(true);
    expect(store.getSnapshot().pendingCount).toBe(1);
    expect(storage.getItem(trailingSlashKey)).toBeNull();
    expect(storage.getItem(normalizedKey)).not.toBeNull();

    expect(
      store.acknowledgeClear(matchingNormalizedScope, {
        clearGeneration: 1,
        entries: [],
        revision: 2,
        sessionId: "session-a",
      }),
    ).toBe(true);
    expect(store.getAppendBatch(matchingNormalizedScope)).toEqual({
      clearGeneration: 1,
      events: [
        expect.objectContaining({
          eventId: "verified-slash-event-1",
          message: "Verified full-identity event",
        }),
      ],
    });
  });

  it("preserves unowned global outbox entries when a remote backend opens before the first local scope", () => {
    const storage = createMemoryStorage();
    const globalOutboxKey = "fullmag:session-errors:outbox:v1:__global__";
    storage.setItem(
      globalOutboxKey,
      JSON.stringify({
        version: 1,
        clearGeneration: null,
        pendingClearGeneration: null,
        clearRequested: false,
        occurrences: [
          {
            clearGeneration: null,
            afterClearRequest: false,
            event: {
              category: "frontend",
              code: null,
              count: 1,
              detail: null,
              eventId: "unowned-global-event-1",
              firstSeenMs: 90,
              lastSeenMs: 90,
              message: "Unowned pre-session startup error",
              path: null,
              requestId: null,
              severity: "error",
              source: "window.error",
              title: "Startup error",
            },
          },
        ],
      }),
    );

    const remoteScope = buildSessionErrorScopeKey(
      "https://hpc.example.org/backend_1",
      "session=session-a&epoch=e1&request_scope_epoch=r1",
    )!;
    const localEpoch1Scope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=session-a&epoch=e1&request_scope_epoch=r1",
    )!;
    const localEpoch2Scope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;

    const store = createSessionErrorStore({ storage });

    // Opening a remote backend first MUST NOT steal or drop the unowned local global outbox.
    store.setSessionScope("session-a", remoteScope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(storage.getItem(globalOutboxKey)).not.toBeNull();

    // First local scope recovers the unowned entry cleanly.
    store.setSessionScope("session-a", localEpoch1Scope);
    expect(store.getSnapshot().pendingCount).toBe(1);
    expect(store.getSnapshot().entries.map((entry) => entry.message)).toEqual([
      "Unowned pre-session startup error",
    ]);
    expect(storage.getItem(globalOutboxKey)).toBeNull();

    // Subsequent local epoch does NOT inherit it.
    store.setSessionScope("session-a", localEpoch2Scope);
    expect(store.getSnapshot().pendingCount).toBe(0);
  });

  it("detaches active scope via clearSessionScopeIfActive only when the expected scope still matches", () => {
    const store = createSessionErrorStore({ storage: createMemoryStorage() });
    const scopeA = buildSessionErrorScopeKey(
      "https://hpc.example.org/backend_1",
      "session=s1&epoch=e1&request_scope_epoch=r1",
    )!;
    const scopeB = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=s2&epoch=e1&request_scope_epoch=r1",
    )!;

    store.setSessionScope("s1", scopeA);
    expect(store.getActiveScopeKey()).toBe(scopeA);

    // Mismatched scope does not clear active scope.
    store.clearSessionScopeIfActive(scopeB);
    expect(store.getActiveScopeKey()).toBe(scopeA);

    // Matching scope detaches cleanly.
    store.clearSessionScopeIfActive(scopeA);
    expect(store.getActiveScopeKey()).toBeNull();
    expect(store.getSnapshot().sessionId).toBeNull();
  });

  it("surfaces historical b7fdc641b truncated IPv6 outbox keys for explicit recovery or dismissal without auto-clearing", () => {
    // Replicate the exact key format b7fdc641b wrote when outboxStorageIdentity
    // called trimmedScope.indexOf("::") on an IPv6 backend scope key.
    const historicalB7OutboxKey = (
      apiBaseUrl: string,
      sessionId: string,
      requestScope: string,
    ): string => {
      const legacyScope = `${apiBaseUrl.trim() || "local"}::${requestScope.trim()}`;
      const separatorIndex = legacyScope.indexOf("::");
      const backendPrefix =
        separatorIndex > 0 ? legacyScope.slice(0, separatorIndex).trim() : "";
      const storageId = backendPrefix ? `${backendPrefix}::${sessionId}` : sessionId;
      return `fullmag:session-errors:outbox:v1:${storageId}`;
    };

    const storage = createMemoryStorage();
    const truncatedLoopbackKey = historicalB7OutboxKey(
      "http://[::1]:3197",
      "session-a",
      "session=session-a&epoch=e1&request_scope_epoch=r1",
    );
    expect(truncatedLoopbackKey).toBe(
      "fullmag:session-errors:outbox:v1:http://[::session-a",
    );

    const truncatedGuaKey = historicalB7OutboxKey(
      "http://[2001:db8::1]:3197",
      "session-a",
      "session=session-a&epoch=e1&request_scope_epoch=r1",
    );
    expect(truncatedGuaKey).toBe(
      "fullmag:session-errors:outbox:v1:http://[2001:db8::session-a",
    );

    const b7Payload = JSON.stringify({
      version: 1,
      clearGeneration: 0,
      pendingClearGeneration: 1,
      clearRequested: true,
      occurrences: [
        {
          clearGeneration: 1,
          afterClearRequest: true,
          event: {
            category: "api",
            code: "HTTP_503",
            count: 1,
            detail: null,
            eventId: "b7-ipv6-truncated-1",
            firstSeenMs: 320,
            lastSeenMs: 320,
            message: "Preserved error written by b7fdc641b on IPv6 loopback",
            path: "/v2/sessions/session-a/status",
            requestId: "req-ipv6-1",
            severity: "error",
            source: "http",
            title: "IPv6 historical error",
          },
        },
      ],
    });
    storage.setItem(truncatedLoopbackKey, b7Payload);
    storage.setItem(
      truncatedGuaKey,
      JSON.stringify({
        version: 1,
        clearGeneration: 0,
        pendingClearGeneration: null,
        clearRequested: false,
        occurrences: [
          {
            clearGeneration: 0,
            afterClearRequest: false,
            event: {
              category: "frontend",
              code: null,
              count: 1,
              detail: null,
              eventId: "b7-ipv6-gua-1",
              firstSeenMs: 330,
              lastSeenMs: 330,
              message: "Preserved error from 2001:db8::1",
              path: null,
              requestId: null,
              severity: "error",
              source: "window.error",
              title: "GUA historical error",
            },
          },
        ],
      }),
    );

    const loopbackScope3197 = buildSessionErrorScopeKey(
      "http://[::1]:3197",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;
    const guaScope = buildSessionErrorScopeKey(
      "http://[2001:db8::1]:3197",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;
    const unrelatedRemoteScope = buildSessionErrorScopeKey(
      "https://remote.example",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;

    const store = createSessionErrorStore({
      localApiBaseUrl: "http://[::1]:3197",
      storage,
    });
    let notifications = 0;
    const unsubscribe = store.subscribe(() => {
      notifications += 1;
    });

    // Unrelated non-IPv6 remote backend MUST NOT see or apply the truncated IPv6 key.
    store.setSessionScope("session-a", unrelatedRemoteScope);
    store.applyResource(unrelatedRemoteScope, emptyHistory("session-a"));
    expect(store.getRecoverableLegacyOutbox(unrelatedRemoteScope)).toEqual([]);
    expect(store.getSnapshot().recoverableLegacyOutboxes).toEqual([]);
    expect(
      store.applyRecoverableLegacyOutbox(unrelatedRemoteScope, "http://[::session-a", {
        includeClear: true,
      }),
    ).toBe(false);

    // Opening a new epoch on http://[::1]:3197 MUST NOT auto-clear or auto-upload.
    store.setSessionScope("session-a", loopbackScope3197);
    store.applyResource(loopbackScope3197, emptyHistory("session-a"));
    expect(store.hasPendingClear(loopbackScope3197)).toBe(false);
    expect(store.getAppendBatch(loopbackScope3197)).toBeNull();
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(storage.getItem(truncatedLoopbackKey)).not.toBeNull();

    // getRecoverableLegacyOutbox() AND snapshot expose ONLY the matching truncated prefix
    // (not 2001:db8's truncated key) with unverified owner metadata.
    const recoverable = store.getRecoverableLegacyOutbox(loopbackScope3197);
    expect(recoverable).toHaveLength(1);
    expect(recoverable[0]).toMatchObject({
      backend: null,
      clearRequested: true,
      pendingCount: 1,
      sessionId: "session-a",
      sourceFormat: "legacy-unverified-owner",
      storageId: "http://[::session-a",
      storageKey: truncatedLoopbackKey,
    });
    expect(recoverable[0]?.occurrences[0]?.eventId).toBe("b7-ipv6-truncated-1");
    expect(store.getSnapshot().recoverableLegacyOutboxes).toEqual(recoverable);

    // Explicit recovery without clear imports the event, preserves no pending clear,
    // removes the legacy key, and notifies subscribers immediately.
    const notificationsBeforeApply = notifications;
    expect(
      store.applyRecoverableLegacyOutbox(loopbackScope3197, "http://[::session-a", {
        includeClear: false,
      }),
    ).toBe(true);
    expect(notifications).toBeGreaterThan(notificationsBeforeApply);
    expect(store.hasPendingClear(loopbackScope3197)).toBe(false);
    expect(store.getAppendBatch(loopbackScope3197)).toEqual({
      clearGeneration: 0,
      events: [
        expect.objectContaining({
          eventId: "b7-ipv6-truncated-1",
          message: "Preserved error written by b7fdc641b on IPv6 loopback",
        }),
      ],
    });
    expect(storage.getItem(truncatedLoopbackKey)).toBeNull();
    expect(store.getRecoverableLegacyOutbox(loopbackScope3197)).toEqual([]);
    expect(store.getSnapshot().recoverableLegacyOutboxes).toEqual([]);

    // Re-seed and verify explicit recovery WITH includeClear: true replays the clear + event.
    storage.setItem(truncatedLoopbackKey, b7Payload);
    expect(store.getRecoverableLegacyOutbox(loopbackScope3197)).toHaveLength(1);
    expect(
      store.applyRecoverableLegacyOutbox(loopbackScope3197, "http://[::session-a", {
        includeClear: true,
      }),
    ).toBe(true);
    expect(store.hasPendingClear(loopbackScope3197)).toBe(true);
    expect(storage.getItem(truncatedLoopbackKey)).toBeNull();

    // Verify 2001:db8::1 sees its own truncated key and dismiss removes it without clearing.
    store.setSessionScope("session-a", guaScope);
    store.applyResource(guaScope, emptyHistory("session-a"));
    const guaRecoverable = store.getRecoverableLegacyOutbox(guaScope);
    expect(guaRecoverable).toHaveLength(1);
    expect(guaRecoverable[0]?.storageId).toBe("http://[2001:db8::session-a");
    expect(guaRecoverable[0]?.occurrences[0]?.eventId).toBe("b7-ipv6-gua-1");

    const notificationsBeforeDismiss = notifications;
    store.dismissRecoverableLegacyOutbox("http://[2001:db8::session-a", guaScope);
    expect(notifications).toBeGreaterThan(notificationsBeforeDismiss);
    expect(storage.getItem(truncatedGuaKey)).toBeNull();
    expect(store.hasPendingClear(guaScope)).toBe(false);
    expect(store.getAppendBatch(guaScope)).toBeNull();
    expect(store.getRecoverableLegacyOutbox(guaScope)).toEqual([]);
    expect(store.getSnapshot().recoverableLegacyOutboxes).toEqual([]);

    unsubscribe();
  });

  it("discovers b7fdc641b truncated IPv6 keys even on minimal storage without key enumeration", () => {
    const rawValues = new Map<string, string>();
    const minimalStorage: SessionErrorStorage = {
      getItem: (key) => rawValues.get(key) ?? null,
      removeItem: (key) => {
        rawValues.delete(key);
      },
      setItem: (key, value) => {
        rawValues.set(key, value);
      },
    };
    const truncatedKey = "fullmag:session-errors:outbox:v1:http://[::session-min";
    minimalStorage.setItem(
      truncatedKey,
      JSON.stringify({
        version: 1,
        clearGeneration: 0,
        pendingClearGeneration: 1,
        clearRequested: true,
        occurrences: [],
      }),
    );

    const scope = buildSessionErrorScopeKey(
      "http://[::1]:3197",
      "session=session-min&epoch=e2&request_scope_epoch=r2",
    )!;
    const store = createSessionErrorStore({ storage: minimalStorage });
    store.setSessionScope("session-min", scope);
    store.applyResource(scope, emptyHistory("session-min"));

    expect(store.hasPendingClear(scope)).toBe(false);
    expect(store.getRecoverableLegacyOutbox(scope)).toEqual([
      expect.objectContaining({
        backend: null,
        clearRequested: true,
        sourceFormat: "legacy-unverified-owner",
        storageId: "http://[::session-min",
        storageKey: truncatedKey,
      }),
    ]);
  });

  it("scopes error counts to activeSessionId and folds in deduplicated live problems", () => {
    const store = createSessionErrorStore({ storage: createMemoryStorage() });
    // Pre-session/startup error recorded while sessionId === null.
    store.record({
      category: "frontend",
      message: "Startup transient error",
      severity: "error",
      source: "console.error",
      title: "Console error",
    });

    // Without active session (null === null) or unscoped (undefined), error is counted.
    expect(countScopedSessionErrors(store.getSnapshot())).toBe(1);
    expect(countScopedSessionErrors(store.getSnapshot(), null)).toBe(1);
    // When an active session is open whose ID differs from snapshot.sessionId, stale errors are ignored.
    expect(countScopedSessionErrors(store.getSnapshot(), "session-b")).toBe(0);

    // Live problem errors are folded in for the active session even when recorded errors do not match.
    const liveProblems = [
      {
        code: "MESH_BUILD_FAILED",
        detail: "Last good unavailable",
        id: "mesh:1",
        message: "Airbox mesh failed",
        revision: "1",
        severity: "error" as const,
        source: "Mesh",
      },
      {
        code: "GEOM_WARN",
        detail: "Thin slab",
        id: "geometry:w1",
        message: "Thin slab warning",
        revision: "1",
        severity: "warning" as const,
        source: "Geometry",
      },
    ];
    expect(countScopedSessionErrors(store.getSnapshot(), "session-b", liveProblems)).toBe(1);

    // Deduplication: if the exact same live problem is already recorded on session-b, count remains 1.
    const scopeB = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=session-b&epoch=e1&request_scope_epoch=r1",
    )!;
    store.setSessionScope("session-b", scopeB);
    store.clear();
    const projected = liveProblemsToSessionErrorEntries(liveProblems, "session-b");
    const errEntry = projected.find((entry) => entry.severity === "error")!;
    store.record({
      category: errEntry.category,
      code: errEntry.code,
      message: errEntry.message,
      path: errEntry.path,
      severity: "error",
      source: errEntry.source,
      title: errEntry.title,
    });
    expect(countScopedSessionErrors(store.getSnapshot(), "session-b", liveProblems)).toBe(1);
  });
});

function createMemoryStorage(): SessionErrorStorage & { keys: () => string[] } {
  const values = new Map<string, string>();
  return {
    get length() {
      return values.size;
    },
    getItem: (key) => values.get(key) ?? null,
    key: (index) => Array.from(values.keys())[index] ?? null,
    keys: () => Array.from(values.keys()),
    removeItem: (key) => {
      values.delete(key);
    },
    setItem: (key, value) => {
      values.set(key, value);
    },
  };
}

function emptyHistory(sessionId: string): SessionErrorHistoryResource {
  return { clearGeneration: 0, entries: [], revision: 0, sessionId };
}
