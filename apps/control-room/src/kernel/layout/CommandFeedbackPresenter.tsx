"use client";

import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";

import {
  toastStore,
  type ToastActionSpec,
  type ToastOptions,
  type ToastStore,
  type ToastVariant,
} from "@/shared/ui/toastStore";

import type {
  CommandFeedbackController,
  CommandFeedbackNotice,
  CommandFeedbackTone,
} from "../commands/CommandFeedbackController";
import { useKernel } from "../KernelContext";
import {
  useStageRecoveryResourceContext,
  type StageRecoveryResourceState,
} from "../resources/stageRecoveryResources";
import { useCommandQueueResource } from "../resources/studyRuntimeResources";
import { isManagedRecoveryCommandFeedback } from "./stageRecoveryDialogModel";
import { requestStageRecoveryDialogOpen } from "./stageRecoveryDialogRequest";

const EMPTY_NOTICES: readonly CommandFeedbackNotice[] = Object.freeze([]);
const noopSubscribe = () => () => {};

const TONE_VARIANT: Record<CommandFeedbackTone, ToastVariant> = {
  error: "error",
  info: "info",
  success: "success",
  warning: "warning",
};

export type CommandToastActionKind = "diagnostics" | "none" | "recovery";

export interface SyncedCommandNoticeRecord {
  readonly actionKind: CommandToastActionKind;
  readonly revision: number;
  readonly updatedAtMs: number;
}

export interface CommandFeedbackToastSyncState {
  sessionScopeKey: string | null;
  readonly synced: Map<string, SyncedCommandNoticeRecord>;
}

export function createCommandFeedbackToastSyncState(
  sessionScopeKey: string | null = null,
): CommandFeedbackToastSyncState {
  return {
    sessionScopeKey,
    synced: new Map(),
  };
}

export function resolveCommandToastActionKind(
  notice: CommandFeedbackNotice,
  stageRecovery: Pick<StageRecoveryResourceState, "data" | "sessionIdentity"> | null,
): CommandToastActionKind {
  if (
    isManagedRecoveryCommandFeedback(
      notice,
      stageRecovery?.sessionIdentity ?? null,
      stageRecovery?.data ?? null,
    )
  ) {
    return "recovery";
  }
  if (notice.tone === "error" || notice.tone === "warning") {
    return "diagnostics";
  }
  return "none";
}

function buildCommandToastAction(
  actionKind: CommandToastActionKind,
  openDiagnostics: () => void,
): ToastActionSpec | undefined {
  if (actionKind === "recovery") {
    return {
      label: "Review failure",
      altText: "Open the failed simulation stage recovery dialog",
      onClick: requestStageRecoveryDialogOpen,
    };
  }
  if (actionKind === "diagnostics") {
    return {
      label: "Diagnostics",
      altText: "Open command diagnostics in the bottom panel",
      onClick: openDiagnostics,
    };
  }
  return undefined;
}

export function mapCommandFeedbackNoticeToToast(
  notice: CommandFeedbackNotice,
  action: ToastActionSpec | undefined,
): ToastOptions {
  return {
    id: notice.id,
    source: "command",
    variant: TONE_VARIANT[notice.tone],
    title: notice.title,
    description: notice.message,
    commandId: notice.commandId,
    commandStatus: notice.status,
    action,
  };
}

/**
 * Synchronizes `CommandFeedbackController` notices into the unified `ToastStore`
 * without ever calling `controller.dismiss(id)` when a user closes a toast.
 * Dismissed `(notice.id, revision, updatedAtMs)` snapshots stay hidden in the
 * toast UI until the controller writes a newer revision (status transition or
 * repeat), while `RibbonModule` keeps reading the intact controller snapshot.
 */
export function syncCommandFeedbackToToastStore({
  notices,
  openDiagnostics,
  sessionScopeKey,
  stageRecovery,
  state,
  store,
}: {
  readonly notices: readonly CommandFeedbackNotice[];
  readonly openDiagnostics: () => void;
  readonly sessionScopeKey: string | null;
  readonly stageRecovery: Pick<StageRecoveryResourceState, "data" | "sessionIdentity"> | null;
  readonly state: CommandFeedbackToastSyncState;
  readonly store: ToastStore;
}): void {
  const scopeChanged = state.sessionScopeKey !== sessionScopeKey;
  if (scopeChanged) {
    state.sessionScopeKey = sessionScopeKey;
    if (
      state.synced.size > 0 ||
      store.getSnapshot().items.some((item) => item.source === "command")
    ) {
      store.dismissBySource("command");
    }
    state.synced.clear();
  }

  if (notices.length === 0) {
    if (
      state.synced.size > 0 ||
      store.getSnapshot().items.some((item) => item.source === "command")
    ) {
      store.dismissBySource("command");
    }
    state.synced.clear();
    return;
  }

  const activeIds = new Set(notices.map((notice) => notice.id));
  for (const syncedId of [...state.synced.keys()]) {
    if (!activeIds.has(syncedId)) {
      store.dismiss(syncedId);
      state.synced.delete(syncedId);
    }
  }

  const openCommandToastIds = new Set(
    store
      .getSnapshot()
      .items.filter((item) => item.source === "command" && !item.closing)
      .map((item) => item.id),
  );

  for (const notice of notices) {
    const actionKind = resolveCommandToastActionKind(notice, stageRecovery);
    const previous = state.synced.get(notice.id);
    const noticeUpdated =
      !previous ||
      previous.revision !== notice.revision ||
      previous.updatedAtMs !== notice.updatedAtMs;
    const actionUpgradedWhileVisible =
      !noticeUpdated &&
      previous.actionKind !== actionKind &&
      openCommandToastIds.has(notice.id);

    if (!noticeUpdated && !actionUpgradedWhileVisible) {
      continue;
    }

    const action = buildCommandToastAction(actionKind, openDiagnostics);
    if (actionUpgradedWhileVisible) {
      store.updateAction(notice.id, action);
    } else {
      store.notify(mapCommandFeedbackNoticeToToast(notice, action));
    }
    state.synced.set(notice.id, {
      actionKind,
      revision: notice.revision,
      updatedAtMs: notice.updatedAtMs,
    });
  }
}

function useCommandFeedbackNotices(
  controller: CommandFeedbackController | undefined,
): readonly CommandFeedbackNotice[] {
  const subscribe = useCallback(
    (listener: () => void) => controller?.subscribe(listener) ?? noopSubscribe(),
    [controller],
  );
  const getSnapshot = useCallback(
    () => controller?.getSnapshot() ?? EMPTY_NOTICES,
    [controller],
  );
  // Server snapshot is empty so the first client render matches SSR.
  return useSyncExternalStore(subscribe, getSnapshot, () => EMPTY_NOTICES);
}

export interface CommandFeedbackPresenterProps {
  readonly store?: ToastStore;
}

/**
 * Headless shell-level bridge for kernel command feedback. It reconciles
 * pending backend commands from the session command ledger and mirrors
 * `CommandFeedbackController` notices into the canonical `toastStore` without
 * coupling toast dismissal to Ribbon status indicators.
 */
export function CommandFeedbackPresenter({
  store = toastStore,
}: CommandFeedbackPresenterProps = {}): null {
  const kernel = useKernel();
  const controller = kernel.commandFeedback;
  const notices = useCommandFeedbackNotices(controller);
  const stageRecovery = useStageRecoveryResourceContext();
  const hasPendingBackendCommands = controller?.hasPendingBackendCommands() ?? false;
  const commandQueue = useCommandQueueResource({
    enabled: hasPendingBackendCommands,
  });
  const sessionScopeKey = kernel.commands.getSessionScopeKey() ?? null;
  const syncStateRef = useRef<
    | {
        readonly controller: CommandFeedbackController;
        readonly state: CommandFeedbackToastSyncState;
        readonly store: ToastStore;
      }
    | null
  >(null);

  useEffect(() => {
    if (commandQueue.status === "ready" && commandQueue.data) {
      controller?.observeCommandQueue(commandQueue.data, sessionScopeKey);
    }
  }, [commandQueue.data, commandQueue.status, controller, notices, sessionScopeKey]);

  const openDiagnostics = useCallback(() => {
    kernel.layout.setPanelVisible("bottom", true);
    kernel.layout.setFocusedSlot("panel-bottom");
    // Set the tab directly too: the footer may not be mounted yet to hear the event.
    kernel.layout.setBottomPanelTab("diagnostics");
    kernel.bus.emit("footer:tab-requested", {
      reason: "command-feedback",
      tab: "diagnostics",
    });
  }, [kernel]);

  useEffect(() => {
    if (!controller) return;
    if (
      syncStateRef.current === null ||
      syncStateRef.current.controller !== controller ||
      syncStateRef.current.store !== store
    ) {
      syncStateRef.current = {
        controller,
        state: createCommandFeedbackToastSyncState(sessionScopeKey),
        store,
      };
    }
    syncCommandFeedbackToToastStore({
      notices,
      openDiagnostics,
      sessionScopeKey,
      stageRecovery,
      state: syncStateRef.current.state,
      store,
    });
  }, [controller, notices, openDiagnostics, sessionScopeKey, stageRecovery, store]);

  useEffect(() => {
    if (!controller) return;
    return () => {
      store.dismissBySource("command");
    };
  }, [controller, store]);

  return null;
}
