import { beforeEach, describe, expect, it } from "vitest";

import {
  buildSessionErrorScopeKey,
  createSessionErrorStore,
  formatSessionErrorsForAiReport,
  mergeErrorLists,
  sessionErrorStore,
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

  it("migrates legacy entries only for matching local owner, preserves pendingCount: 1, and does not leak across backends or epochs", () => {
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

    // Remote backend with the same sessionId must NOT steal or delete the legacy local key.
    store.setSessionScope("session-legacy", remoteScope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.getSnapshot().entries).toEqual([]);
    expect(storage.getItem("fullmag:session-errors:v1:session-legacy")).not.toBeNull();

    // Matching local owner migrates its own entry, preserves pendingCount: 1, and leaves mismatched owner untouched.
    store.setSessionScope("session-legacy", localEpoch1Scope);
    expect(store.getSnapshot().pendingCount).toBe(1);
    expect(store.getSnapshot().entries.map((entry) => entry.message)).toEqual([
      "Legacy mesh failed",
    ]);
    const leftoverRaw = storage.getItem("fullmag:session-errors:v1:session-legacy");
    expect(leftoverRaw).not.toBeNull();
    expect(JSON.parse(leftoverRaw!)).toEqual([
      expect.objectContaining({ id: "legacy-other-session", sessionId: "session-other" }),
    ]);

    store.applyResource(localEpoch1Scope, emptyHistory("session-legacy"));
    expect(store.getSnapshot().pendingCount).toBe(1);
    expect(store.getAppendBatch(localEpoch1Scope)?.events).toEqual([
      expect.objectContaining({
        count: 2,
        eventId: "legacy-legacy-entry-1",
        message: "Legacy mesh failed",
      }),
    ]);

    // A later epoch on the same local backend must NOT inherit epoch 1's migrated legacy error.
    store.setSessionScope("session-legacy", localEpoch2Scope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.getSnapshot().entries).toEqual([]);
    expect(store.hasPendingClear(localEpoch2Scope)).toBe(false);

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

  it("migrates base master outbox:v1 payloads preserving pendingCount, eventId, and clearRequested without leaking to remote backends or other epochs", () => {
    const storage = createMemoryStorage();
    // Exact key & JSON payload produced by base master (de7d8a94ca).
    const masterOutboxKey = "fullmag:session-errors:outbox:v1:session-legacy";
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

    // Remote backend with the same sessionId MUST NOT steal or delete base master's local outbox.
    store.setSessionScope("session-legacy", remoteScope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.getSnapshot().pendingClear).toBe(false);
    expect(store.hasPendingClear(remoteScope)).toBe(false);
    expect(storage.getItem(masterOutboxKey)).not.toBeNull();

    // Matching local owner migrates the base master outbox, preserving pendingCount === 1 AND clearRequested === true.
    store.setSessionScope("session-legacy", localEpoch1Scope);
    expect(store.getSnapshot().pendingCount).toBe(1);
    expect(store.getSnapshot().pendingClear).toBe(true);
    expect(store.hasPendingClear(localEpoch1Scope)).toBe(true);
    expect(store.getSnapshot().entries.map((entry) => entry.message)).toEqual([
      "Master outbox post-clear failure",
    ]);
    expect(storage.getItem(masterOutboxKey)).toBeNull();

    // A different epoch on the same local backend MUST NOT inherit epoch 1's migrated outbox or clear.
    store.setSessionScope("session-legacy", localEpoch2Scope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.getSnapshot().pendingClear).toBe(false);
    expect(store.hasPendingClear(localEpoch2Scope)).toBe(false);

    // Fresh store hydrating epoch 2 stays clean, while hydrating epoch 1 preserves pendingCount, clearRequested, and eventId.
    const reloaded = createSessionErrorStore({ storage });
    reloaded.setSessionScope("session-legacy", localEpoch2Scope);
    expect(reloaded.getSnapshot().pendingCount).toBe(0);
    expect(reloaded.hasPendingClear(localEpoch2Scope)).toBe(false);

    reloaded.setSessionScope("session-legacy", localEpoch1Scope);
    expect(reloaded.getSnapshot().pendingCount).toBe(1);
    expect(reloaded.getSnapshot().pendingClear).toBe(true);
    expect(reloaded.hasPendingClear(localEpoch1Scope)).toBe(true);
    expect(
      reloaded.acknowledgeClear(localEpoch1Scope, {
        clearGeneration: 1,
        entries: [],
        revision: 2,
        sessionId: "session-legacy",
      }),
    ).toBe(true);
    expect(reloaded.hasPendingClear(localEpoch1Scope)).toBe(false);
    expect(reloaded.getAppendBatch(localEpoch1Scope)).toEqual({
      clearGeneration: 1,
      events: [
        expect.objectContaining({
          eventId: "master-outbox-event-1",
          message: "Master outbox post-clear failure",
        }),
      ],
    });
  });

  it("migrates b7fdc641b backend-scoped outbox:v1 payloads preserving pendingCount, eventId, and clearRequested per backend without epoch leakage", () => {
    const storage = createMemoryStorage();
    // Exact keys & JSON payloads produced by b7fdc641b (backend-scoped, without epoch).
    const localBackendOutboxKey =
      "fullmag:session-errors:outbox:v1:http://localhost:8081::session-legacy";
    const remoteBackendOutboxKey =
      "fullmag:session-errors:outbox:v1:https://hpc.example.org/backend_1::session-legacy";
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
              path: "/v2/sessions/session-legacy/status",
              requestId: "req-local-1",
              severity: "error",
              source: "http",
              title: "API HTTP 503",
            },
          },
        ],
      }),
    );
    storage.setItem(
      remoteBackendOutboxKey,
      JSON.stringify({
        version: 1,
        clearGeneration: null,
        pendingClearGeneration: null,
        clearRequested: true,
        occurrences: [
          {
            clearGeneration: null,
            afterClearRequest: true,
            event: {
              category: "frontend",
              code: null,
              count: 1,
              detail: null,
              eventId: "b7-remote-unconfirmed-1",
              firstSeenMs: 300,
              lastSeenMs: 300,
              message: "Remote b7fdc641b unconfirmed-generation error",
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

    const localEpoch1Scope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=session-legacy&epoch=e1&request_scope_epoch=r1",
    )!;
    const localEpoch2Scope = buildSessionErrorScopeKey(
      "http://localhost:8081",
      "session=session-legacy&epoch=e2&request_scope_epoch=r2",
    )!;
    const remoteEpoch1Scope = buildSessionErrorScopeKey(
      "https://hpc.example.org/backend_1",
      "session=session-legacy&epoch=e1&request_scope_epoch=r1",
    )!;
    const remoteEpoch2Scope = buildSessionErrorScopeKey(
      "https://hpc.example.org/backend_1",
      "session=session-legacy&epoch=e2&request_scope_epoch=r2",
    )!;
    const otherRemoteScope = buildSessionErrorScopeKey(
      "https://other.example.org/backend_2",
      "session=session-legacy&epoch=e1&request_scope_epoch=r1",
    )!;

    const store = createSessionErrorStore({ storage });

    // Unrelated remote backend steals NEITHER key.
    store.setSessionScope("session-legacy", otherRemoteScope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.hasPendingClear(otherRemoteScope)).toBe(false);
    expect(storage.getItem(localBackendOutboxKey)).not.toBeNull();
    expect(storage.getItem(remoteBackendOutboxKey)).not.toBeNull();

    // Remote backend migrates ONLY its own b7fdc641b key (including unconfirmed clearGeneration) and leaves local untouched.
    store.setSessionScope("session-legacy", remoteEpoch1Scope);
    expect(store.getSnapshot().pendingCount).toBe(1);
    expect(store.getSnapshot().pendingClear).toBe(true);
    expect(store.hasPendingClear(remoteEpoch1Scope)).toBe(true);
    expect(store.getSnapshot().entries.map((entry) => entry.message)).toEqual([
      "Remote b7fdc641b unconfirmed-generation error",
    ]);
    expect(storage.getItem(remoteBackendOutboxKey)).toBeNull();
    expect(storage.getItem(localBackendOutboxKey)).not.toBeNull();

    // Different epoch on remote backend does NOT inherit remote epoch 1's migrated outbox.
    store.setSessionScope("session-legacy", remoteEpoch2Scope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.hasPendingClear(remoteEpoch2Scope)).toBe(false);

    // Local backend epoch 1 migrates ONLY its own local b7fdc641b key.
    store.setSessionScope("session-legacy", localEpoch1Scope);
    expect(store.getSnapshot().pendingCount).toBe(1);
    expect(store.getSnapshot().pendingClear).toBe(true);
    expect(store.hasPendingClear(localEpoch1Scope)).toBe(true);
    expect(store.getSnapshot().entries.map((entry) => entry.message)).toEqual([
      "Local b7fdc641b post-clear error",
    ]);
    expect(storage.getItem(localBackendOutboxKey)).toBeNull();

    // Different epoch on local backend does NOT inherit local epoch 1's migrated outbox.
    store.setSessionScope("session-legacy", localEpoch2Scope);
    expect(store.getSnapshot().pendingCount).toBe(0);
    expect(store.hasPendingClear(localEpoch2Scope)).toBe(false);

    // Fresh store verifies persistence and full clear/append recovery for BOTH local and remote epoch 1 scopes.
    const reloaded = createSessionErrorStore({ storage });
    reloaded.setSessionScope("session-legacy", localEpoch2Scope);
    expect(reloaded.getSnapshot().pendingCount).toBe(0);
    expect(reloaded.hasPendingClear(localEpoch2Scope)).toBe(false);

    reloaded.setSessionScope("session-legacy", localEpoch1Scope);
    expect(reloaded.getSnapshot().pendingCount).toBe(1);
    expect(reloaded.hasPendingClear(localEpoch1Scope)).toBe(true);
    expect(
      reloaded.acknowledgeClear(localEpoch1Scope, {
        clearGeneration: 1,
        entries: [],
        revision: 2,
        sessionId: "session-legacy",
      }),
    ).toBe(true);
    expect(reloaded.getAppendBatch(localEpoch1Scope)).toEqual({
      clearGeneration: 1,
      events: [
        expect.objectContaining({
          eventId: "b7-local-event-1",
          message: "Local b7fdc641b post-clear error",
        }),
      ],
    });

    reloaded.setSessionScope("session-legacy", remoteEpoch1Scope);
    expect(reloaded.getSnapshot().pendingCount).toBe(1);
    expect(reloaded.hasPendingClear(remoteEpoch1Scope)).toBe(true);
    reloaded.applyResource(remoteEpoch1Scope, {
      clearGeneration: 2,
      entries: [],
      revision: 3,
      sessionId: "session-legacy",
    });
    expect(reloaded.getSnapshot().pendingCount).toBe(1);
    expect(reloaded.hasPendingClear(remoteEpoch1Scope)).toBe(true);
    expect(
      reloaded.acknowledgeClear(remoteEpoch1Scope, {
        clearGeneration: 3,
        entries: [],
        revision: 4,
        sessionId: "session-legacy",
      }),
    ).toBe(true);
    expect(reloaded.getAppendBatch(remoteEpoch1Scope)).toEqual({
      clearGeneration: 3,
      events: [
        expect.objectContaining({
          eventId: "b7-remote-unconfirmed-1",
          message: "Remote b7fdc641b unconfirmed-generation error",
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
});

function createMemoryStorage(): SessionErrorStorage & { keys: () => string[] } {
  const values = new Map<string, string>();
  return {
    getItem: (key) => values.get(key) ?? null,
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
