import { describe, expect, it, vi } from "vitest";

import { createToastStore } from "@/shared/ui/toastStore";

import type {
  CommandQueueStatusResource,
  StageRecoveryResource,
} from "../api/apiTypes";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import {
  createCommandFeedbackToastSyncState,
  syncCommandFeedbackToToastStore,
} from "../layout/CommandFeedbackPresenter";
import { sessionRequestScopeKey } from "../resources/sessionResourceIdentity";
import { CommandFeedbackController } from "./CommandFeedbackController";
import { createStudyComputeObservationStore } from "./studyComputeObservations";

const first = sessionRequestScopeKey({ sessionId: "A", sessionEpoch: "A@1", requestScopeEpoch: "api:1" })!;
const reopened = sessionRequestScopeKey({ sessionId: "A", sessionEpoch: "A@1", requestScopeEpoch: "api:2" })!;
const replaced = sessionRequestScopeKey({ sessionId: "A", sessionEpoch: "A@2", requestScopeEpoch: "api:2" })!;
const otherSession = sessionRequestScopeKey({ sessionId: "B", sessionEpoch: "B@1", requestScopeEpoch: "api:2" })!;

function feedbackFixture(
  scopeKey: string | null,
  studyComputeObservations: ReturnType<typeof createStudyComputeObservationStore>,
) {
  const bus = new EventBus<KernelEventMap>();
  const listeners = new Set<() => void>();
  const controller = new CommandFeedbackController(bus, {
    getSessionScopeKey: () => scopeKey,
    studyComputeObservations,
    subscribeSessionScope: (listener) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  });
  return {
    bus,
    controller,
    setScope: (scope: string | null) => {
      scopeKey = scope;
      for (const listener of listeners) listener();
    },
  };
}

function storageFixture() {
  const values = new Map<string, string>();
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value); },
  };
}

const submission = { clientIntentId: "intent-a", kind: "relax", sessionScopeKey: first } as const;
const backend = { command_id: "command-a", client_intent_id: "intent-a", kind: "relax", status: "completed" };
function queue(...commands: object[]): CommandQueueStatusResource {
  return { commands } as CommandQueueStatusResource;
}

describe("Study Compute observation recovery", () => {
  it("reads the exact pending Compute after reopening the same logical session", () => {
    const storage = storageFixture();
    const initial = feedbackFixture(first, createStudyComputeObservationStore("http://api:81", () => storage));
    initial.bus.emit("study:compute-observation", { ...submission, state: "started" });
    expect(initial.controller.getSnapshot()).toEqual([]);
    initial.controller.dispose();

    const store = createStudyComputeObservationStore("http://api:81", () => storage);
    const successor = feedbackFixture(reopened, store);
    expect(successor.controller.hasPendingBackendCommands()).toBe(true);
    expect(successor.controller.getSnapshot()[0]).toMatchObject({
      backendCommandId: null, clientIntentId: "intent-a", sessionScopeKey: reopened, status: "pending",
    });

    successor.controller.observeCommandQueue(queue(backend), first);
    successor.controller.observeCommandQueue(queue({ ...backend, kind: "run" }), reopened);
    successor.controller.observeCommandQueue(queue(backend, { ...backend, command_id: "another" }), reopened);
    expect(successor.controller.hasPendingBackendCommands()).toBe(true);
    expect(successor.controller.getSnapshot()[0].backendCommandId).toBeNull();

    successor.controller.observeCommandQueue(queue(backend), reopened);
    expect(successor.controller.hasPendingBackendCommands()).toBe(false);
    expect(successor.controller.getSnapshot()[0]).toMatchObject({
      backendCommandId: "command-a", clientIntentId: "intent-a", status: "completed",
    });
    expect(store.list(reopened)).toEqual([]);
  });

  it("only shows a stored observation under the original API and logical session", () => {
    const storage = storageFixture();
    const store = createStudyComputeObservationStore("http://api:81", () => storage);
    const otherAuthority = createStudyComputeObservationStore("http://api:82", () => storage);
    const initial = feedbackFixture(first, store);
    initial.bus.emit("study:compute-observation", { ...submission, state: "started" });
    expect(feedbackFixture(reopened, otherAuthority).controller.hasPendingBackendCommands()).toBe(false);

    initial.setScope(null);
    initial.setScope(otherSession);
    expect(initial.controller.getSnapshot()).toEqual([]);
    initial.setScope(replaced);
    expect(initial.controller.getSnapshot()).toEqual([]);
    initial.setScope(reopened);
    expect(initial.controller.getSnapshot()[0]).toMatchObject({ status: "pending", sessionScopeKey: reopened });

    initial.bus.emit("study:compute-observation", { ...submission, sessionScopeKey: replaced, state: "rejected" });
    expect(initial.controller.hasPendingBackendCommands()).toBe(true);
    initial.bus.emit("study:compute-observation", { ...submission, state: "rejected" });
    expect(initial.controller.hasPendingBackendCommands()).toBe(false);
    expect(initial.controller.getSnapshot()).toEqual([]);
  });

  it("bounds observation hints and tolerates disabled or malformed storage", () => {
    const storage = storageFixture();
    const store = createStudyComputeObservationStore("http://api:81", () => storage);
    for (let index = 0; index < 20; index += 1) {
      store.remember({ ...submission, clientIntentId: `intent-${index}` });
    }
    expect(store.list(reopened).length).toBe(16);
    expect(store.list(reopened)[0].clientIntentId).toBe("intent-4");

    for (const key of storage.values.keys()) storage.values.set(key, "invalid JSON");
    expect(store.list(reopened)).toEqual([]);
    const disabled = createStudyComputeObservationStore("http://api:81", () => { throw new Error("storage blocked"); });
    disabled.remember(submission);
    expect(disabled.list(reopened)).toEqual([]);
  });
});

describe("CommandFeedbackController ribbon-to-toast decoupling", () => {
  it("retains ribbon command status when a user dismisses the command toast and updates on status transition", () => {
    const storage = storageFixture();
    const store = createToastStore();
    const { bus, controller, setScope } = feedbackFixture(
      first,
      createStudyComputeObservationStore("http://api:81", () => storage),
    );
    const syncState = createCommandFeedbackToastSyncState(first);
    const openDiagnostics = vi.fn();
    const sync = (scopeKey: string | null = first) => {
      syncCommandFeedbackToToastStore({
        notices: controller.getSnapshot(),
        openDiagnostics,
        sessionScopeKey: scopeKey,
        stageRecovery: null,
        state: syncState,
        store,
      });
    };

    try {
      bus.emit("command:outcome", {
        backendCommandId: "cmd-run-1",
        clientIntentId: "intent-run-1",
        clientIntentKind: "solve",
        commandId: "study.run",
        feedback: "foreground",
        invocationId: "inv-run-1",
        message: "Accepted; waiting for backend.",
        observation: "waiting",
        phase: "run",
        sessionScopeKey: first,
        source: "ribbon",
        sourceDetail: null,
        status: "pending",
        title: "Compute Study",
      });
      sync();

      const pendingNotice = controller.getSnapshot()[0];
      expect(pendingNotice).toMatchObject({
        commandId: "study.run",
        status: "pending",
      });
      expect(store.getSnapshot().items).toHaveLength(1);
      expect(store.getSnapshot().items[0]).toMatchObject({
        commandId: "study.run",
        commandStatus: "pending",
        id: pendingNotice.id,
        source: "command",
        variant: "info",
      });

      // User dismisses the toast from the UI (toastStore only, never controller.dismiss).
      store.dismiss(pendingNotice.id);
      expect(store.getSnapshot().items).toEqual([]);

      // Ribbon status continues reading the intact pending notice from controller.getSnapshot().
      expect(controller.getSnapshot()).toHaveLength(1);
      expect(controller.getSnapshot()[0]).toMatchObject({
        commandId: "study.run",
        message: "Accepted; waiting for backend.",
        status: "pending",
      });

      // Re-syncing the unchanged notice must NOT re-pop the dismissed toast.
      sync();
      expect(store.getSnapshot().items).toEqual([]);

      // Backend transitions the pending command to failed: revision increments and toast reappears.
      controller.observeCommandQueue(
        queue({
          client_intent_id: "intent-run-1",
          command_id: "cmd-run-1",
          error: "Solver diverged.",
          kind: "solve",
          status: "failed",
        }),
        first,
      );
      sync();

      const failedNotice = controller.getSnapshot()[0];
      expect(failedNotice.revision).toBeGreaterThan(pendingNotice.revision);
      expect(failedNotice).toMatchObject({
        commandId: "study.run",
        message: "Solver diverged.",
        status: "failed",
      });
      expect(store.getSnapshot().items).toHaveLength(1);
      expect(store.getSnapshot().items[0]).toMatchObject({
        commandId: "study.run",
        commandStatus: "failed",
        id: failedNotice.id,
        source: "command",
        variant: "error",
      });
      expect(store.getSnapshot().items[0]?.action?.label).toBe("Diagnostics");

      // Dismissing the failed toast still preserves the failed notice for Ribbon tooltips/dots.
      store.dismiss(failedNotice.id);
      expect(store.getSnapshot().items).toEqual([]);
      expect(controller.getSnapshot()[0]).toMatchObject({
        commandId: "study.run",
        status: "failed",
      });

      // Re-delivering the same failure bumps repeatCount & revision, surfacing the toast again.
      bus.emit("command:outcome", {
        backendCommandId: "cmd-run-1",
        clientIntentId: "intent-run-1",
        clientIntentKind: "solve",
        commandId: "study.run",
        feedback: "foreground",
        invocationId: "inv-run-1",
        message: "Solver diverged.",
        observation: null,
        phase: "run",
        sessionScopeKey: first,
        source: "ribbon",
        sourceDetail: null,
        status: "failed",
        title: "Compute Study",
      });
      sync();
      expect(controller.getSnapshot()[0]?.repeatCount).toBe(2);
      expect(store.getSnapshot().items).toHaveLength(1);

      // Non-command toasts survive session switch / controller.reset(), while command toasts clear.
      store.notify({
        source: "inspector",
        title: "Copied ID",
        variant: "success",
      });
      setScope(otherSession);
      sync(otherSession);
      expect(store.getSnapshot().items.map((item) => item.source)).toEqual(["inspector"]);

      // Explicit controller.reset() clears both pending tracking and command toasts.
      bus.emit("command:outcome", {
        backendCommandId: "cmd-other-1",
        clientIntentId: null,
        clientIntentKind: null,
        commandId: "study.run",
        feedback: "foreground",
        invocationId: "inv-other-1",
        message: "Waiting.",
        observation: "waiting",
        phase: "run",
        sessionScopeKey: otherSession,
        source: "ribbon",
        sourceDetail: null,
        status: "pending",
        title: "Compute Study",
      });
      sync(otherSession);
      expect(store.getSnapshot().items.filter((item) => item.source === "command")).toHaveLength(1);

      controller.reset();
      sync(otherSession);
      expect(controller.getSnapshot()).toEqual([]);
      expect(controller.hasPendingBackendCommands()).toBe(false);
      expect(store.getSnapshot().items.map((item) => item.source)).toEqual(["inspector"]);
    } finally {
      store.dispose();
      controller.dispose();
    }
  });

  it("quietly upgrades Diagnostics to Review failure via updateAction without bumping repeatCount or announcement seq", () => {
    const storage = storageFixture();
    const store = createToastStore();
    const { bus, controller } = feedbackFixture(
      first,
      createStudyComputeObservationStore("http://api:81", () => storage),
    );
    const syncState = createCommandFeedbackToastSyncState(first);
    const openDiagnostics = vi.fn();
    const sessionIdentity = {
      requestScopeEpoch: "api:1",
      sessionEpoch: "A@1",
      sessionId: "A",
    } as const;
    const stageRecoveryReady = {
      data: {
        notice: {
          can_retry: true,
          catalog_revision: 5,
          failure_id: "fail-1",
          message: "Stage failed.",
          phase: "execution",
          stage_id: "stage-1",
        },
        request_scope_epoch: sessionIdentity.requestScopeEpoch,
        run_id: "run-1",
        session_epoch: sessionIdentity.sessionEpoch,
        session_id: sessionIdentity.sessionId,
      } as StageRecoveryResource,
      sessionIdentity,
    };

    try {
      const outcome = {
        backendCommandId: "cmd-stage-1",
        clientIntentId: null,
        clientIntentKind: null,
        commandId: "study.execute-stage",
        feedback: "foreground" as const,
        invocationId: "inv-stage-1",
        message: "Stage execution failed.",
        observation: null,
        phase: "run" as const,
        sessionScopeKey: first,
        source: "ribbon" as const,
        sourceDetail: null,
        status: "failed" as const,
        title: "Run stage",
      };

      // Case 1: repeatCount === 1 upgrades Diagnostics -> Review failure quietly.
      bus.emit("command:outcome", outcome);
      syncCommandFeedbackToToastStore({
        notices: controller.getSnapshot(),
        openDiagnostics,
        sessionScopeKey: first,
        stageRecovery: null,
        state: syncState,
        store,
      });

      const beforeSingle = store.getSnapshot();
      expect(beforeSingle.items).toHaveLength(1);
      expect(beforeSingle.items[0]?.action?.label).toBe("Diagnostics");
      expect(beforeSingle.items[0]?.repeatCount).toBe(1);
      const seqAfterFirst = beforeSingle.announcement?.seq;
      const createdAtFirst = beforeSingle.items[0]?.createdAtMs;

      syncCommandFeedbackToToastStore({
        notices: controller.getSnapshot(),
        openDiagnostics,
        sessionScopeKey: first,
        stageRecovery: stageRecoveryReady,
        state: syncState,
        store,
      });

      const afterSingleUpgrade = store.getSnapshot();
      expect(afterSingleUpgrade.items).toHaveLength(1);
      expect(afterSingleUpgrade.items[0]?.action?.label).toBe("Review failure");
      expect(afterSingleUpgrade.items[0]?.repeatCount).toBe(1);
      expect(afterSingleUpgrade.items[0]?.createdAtMs).toBe(createdAtFirst);
      expect(afterSingleUpgrade.announcement?.seq).toBe(seqAfterFirst);

      // Case 2: repeatCount > 1 (duplicate delivery) preserves repeatCount and announcement seq on action change.
      bus.emit("command:outcome", outcome);
      syncCommandFeedbackToToastStore({
        notices: controller.getSnapshot(),
        openDiagnostics,
        sessionScopeKey: first,
        stageRecovery: null,
        state: syncState,
        store,
      });

      const beforeRepeatUpgrade = store.getSnapshot();
      expect(beforeRepeatUpgrade.items[0]?.action?.label).toBe("Diagnostics");
      expect(beforeRepeatUpgrade.items[0]?.repeatCount).toBe(2);
      const seqAfterRepeat = beforeRepeatUpgrade.announcement?.seq;

      syncCommandFeedbackToToastStore({
        notices: controller.getSnapshot(),
        openDiagnostics,
        sessionScopeKey: first,
        stageRecovery: stageRecoveryReady,
        state: syncState,
        store,
      });

      const afterRepeatUpgrade = store.getSnapshot();
      expect(afterRepeatUpgrade.items).toHaveLength(1);
      expect(afterRepeatUpgrade.items[0]?.action?.label).toBe("Review failure");
      expect(afterRepeatUpgrade.items[0]?.repeatCount).toBe(2);
      expect(afterRepeatUpgrade.announcement?.seq).toBe(seqAfterRepeat);

      // Case 3: Dismissed toast must not re-pop when async stageRecovery changes.
      const noticeId = controller.getSnapshot()[0]!.id;
      store.dismiss(noticeId);
      syncCommandFeedbackToToastStore({
        notices: controller.getSnapshot(),
        openDiagnostics,
        sessionScopeKey: first,
        stageRecovery: null,
        state: syncState,
        store,
      });
      expect(store.getSnapshot().items).toEqual([]);
    } finally {
      store.dispose();
      controller.dispose();
    }
  });
});
