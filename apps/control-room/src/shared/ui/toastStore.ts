"use client";

import { useCallback, useSyncExternalStore } from "react";

export type ToastVariant = "info" | "success" | "warning" | "error";
export type ToastSource =
  | "command"
  | "resource"
  | "mesh"
  | "inspector"
  | "system";
export type ToastPauseReason =
  | "hover"
  | "focus"
  | "details"
  | "visibility"
  | "modal";

export interface ToastActionSpec {
  readonly label: string;
  readonly altText?: string;
  readonly onClick: () => void;
  readonly dismissOnClick?: boolean;
}

export interface ToastOptions {
  readonly id?: string;
  readonly dedupeKey?: string;
  readonly variant?: ToastVariant;
  readonly source?: ToastSource;
  readonly title: string;
  readonly description?: string;
  readonly technical?: string;
  readonly action?: ToastActionSpec;
  readonly durationMs?: number | null;
  readonly commandId?: string;
  readonly commandStatus?: string;
}

export interface ToastRecord {
  readonly id: string;
  readonly dedupeKey: string;
  readonly variant: ToastVariant;
  readonly source: ToastSource;
  readonly title: string;
  readonly description?: string;
  readonly technical?: string;
  readonly action?: ToastActionSpec;
  readonly durationMs: number | null;
  readonly repeatCount: number;
  readonly createdAtMs: number;
  readonly updatedAtMs: number;
  readonly commandId?: string;
  readonly commandStatus?: string;
  readonly closing: boolean;
  readonly expanded: boolean;
}

export interface ToastAnnouncement {
  readonly seq: number;
  readonly priority: "polite" | "assertive";
  readonly text: string;
}

export interface ToastStoreSnapshot {
  readonly items: readonly ToastRecord[];
  readonly modalSuppressed: boolean;
  readonly announcement: ToastAnnouncement | null;
}

export interface ToastStore {
  notify(options: ToastOptions): string;
  info(
    title: string,
    description?: string,
    opts?: Omit<ToastOptions, "title" | "description" | "variant">,
  ): string;
  success(
    title: string,
    description?: string,
    opts?: Omit<ToastOptions, "title" | "description" | "variant">,
  ): string;
  warning(
    title: string,
    description?: string,
    opts?: Omit<ToastOptions, "title" | "description" | "variant">,
  ): string;
  error(
    title: string,
    description?: string,
    opts?: Omit<ToastOptions, "title" | "description" | "variant">,
  ): string;
  updateAction(id: string, action: ToastActionSpec | undefined): void;
  beginDismiss(id: string): void;
  completeDismiss(id: string): void;
  dismiss(id: string): void;
  dismissBySource(source: ToastSource): void;
  dismissAll(): void;
  pauseTimer(id: string, reason: ToastPauseReason): void;
  resumeTimer(id: string, reason: ToastPauseReason): void;
  setExpanded(id: string, expanded: boolean): void;
  setModalSuppressed(suppressed: boolean): void;
  getSnapshot(): ToastStoreSnapshot;
  subscribe(listener: () => void): () => void;
  dispose(): void;
}

export interface CreateToastStoreOptions {
  readonly maxItems?: number;
  readonly now?: () => number;
}

const DEFAULT_MAX_ITEMS = 20;
const CLOSING_FAILSAFE_MS = 600;

const DEFAULT_DURATION_MS: Record<ToastVariant, number | null> = {
  success: 4_000,
  info: 5_500,
  warning: 8_000,
  error: null,
};

export const EMPTY_TOAST_SNAPSHOT: ToastStoreSnapshot = Object.freeze({
  items: Object.freeze([]),
  modalSuppressed: false,
  announcement: null,
});

const getEmptyToastSnapshot = (): ToastStoreSnapshot => EMPTY_TOAST_SNAPSHOT;

interface InternalToastEntry {
  record: ToastRecord;
  closingSeq: number;
  remainingMs: number | null;
  startedAtMs: number | null;
  timerId: ReturnType<typeof setTimeout> | null;
  closingFailsafeId: ReturnType<typeof setTimeout> | null;
  pauseReasons: Set<ToastPauseReason>;
}

interface SuppressedAnnouncementEntry {
  readonly id: string;
  readonly priority: "polite" | "assertive";
  readonly text: string;
}

interface InternalStoreClosingControls {
  getClosingSeq(id: string): number | null;
  completeDismissIfSeq(id: string, expectedClosingSeq: number): void;
}

/**
 * Tracks mounted `<ToastHost />` instances per store so timed dismissals trigger
 * animated `[data-closing]` exits when a host is mounted while resolving
 * synchronously at timeout in headless/unit-test store usage.
 */
const mountedHostsByStore = new WeakMap<ToastStore, number>();

/**
 * Internal closing-sequence bridge so `<ToastHost />` exit-transition callbacks
 * cannot delete a revived or re-closed toast on a stale animation microtask.
 */
const closingControlsByStore = new WeakMap<
  ToastStore,
  InternalStoreClosingControls
>();

export function registerToastHost(store: ToastStore): () => void {
  const nextCount = (mountedHostsByStore.get(store) ?? 0) + 1;
  mountedHostsByStore.set(store, nextCount);
  return () => {
    const remaining = (mountedHostsByStore.get(store) ?? 1) - 1;
    if (remaining <= 0) {
      mountedHostsByStore.delete(store);
    } else {
      mountedHostsByStore.set(store, remaining);
    }
  };
}

export function getToastClosingSeq(
  store: ToastStore,
  id: string,
): number | null {
  return closingControlsByStore.get(store)?.getClosingSeq(id) ?? null;
}

export function completeToastDismissWithSeq(
  store: ToastStore,
  id: string,
  expectedClosingSeq: number,
): void {
  const controls = closingControlsByStore.get(store);
  if (controls) {
    controls.completeDismissIfSeq(id, expectedClosingSeq);
    return;
  }
  store.completeDismiss(id);
}

function hasMountedHost(store: ToastStore): boolean {
  return (mountedHostsByStore.get(store) ?? 0) > 0;
}

function resolveDurationMs(
  variant: ToastVariant,
  options: ToastOptions,
): number | null {
  if (options.durationMs !== undefined) {
    if (options.durationMs === null) return null;
    if (
      typeof options.durationMs === "number" &&
      Number.isFinite(options.durationMs)
    ) {
      return Math.max(0, options.durationMs);
    }
    return null;
  }

  if (options.action) {
    return null;
  }

  if (variant === "warning" && options.technical) {
    return null;
  }

  return DEFAULT_DURATION_MS[variant];
}

function buildDedupeKey(
  source: ToastSource,
  variant: ToastVariant,
  title: string,
  description?: string,
  explicitKey?: string,
): string {
  if (explicitKey !== undefined && explicitKey.length > 0) {
    return explicitKey;
  }
  return `${source}:${variant}:${title}:${description ?? ""}`;
}

export function formatToastAnnouncementText(
  record: Pick<ToastRecord, "title" | "description" | "action">,
): string {
  const descriptionSuffix = record.description ? `. ${record.description}` : "";
  const actionSuffix = record.action ? " Actions available." : "";
  return `${record.title}${descriptionSuffix}${actionSuffix}`;
}

function announcementPriorityFor(
  variant: ToastVariant,
): "polite" | "assertive" {
  return variant === "error" ? "assertive" : "polite";
}

export function createToastStore(
  storeOptions?: CreateToastStoreOptions,
): ToastStore {
  const maxItems = Math.max(1, storeOptions?.maxItems ?? DEFAULT_MAX_ITEMS);
  const now = storeOptions?.now ?? (() => Date.now());

  const entries: InternalToastEntry[] = [];
  const entriesById = new Map<string, InternalToastEntry>();
  const listeners = new Set<() => void>();
  let suppressedQueue: SuppressedAnnouncementEntry[] = [];

  let nextIdSeq = 0;
  let nextAnnouncementSeq = 0;
  let nextClosingSeq = 0;
  let modalSuppressed = false;
  let announcement: ToastAnnouncement | null = null;
  let snapshot: ToastStoreSnapshot = EMPTY_TOAST_SNAPSHOT;

  const publish = () => {
    if (entries.length === 0 && !modalSuppressed && announcement === null) {
      snapshot = EMPTY_TOAST_SNAPSHOT;
    } else {
      snapshot = Object.freeze({
        items: Object.freeze(entries.map((entry) => entry.record)),
        modalSuppressed,
        announcement,
      });
    }
    for (const listener of [...listeners]) {
      listener();
    }
  };

  const clearEntryTimer = (entry: InternalToastEntry) => {
    if (entry.timerId !== null) {
      clearTimeout(entry.timerId);
      entry.timerId = null;
    }
    entry.startedAtMs = null;
  };

  const clearClosingFailsafe = (entry: InternalToastEntry) => {
    if (entry.closingFailsafeId !== null) {
      clearTimeout(entry.closingFailsafeId);
      entry.closingFailsafeId = null;
    }
  };

  const pauseRunningTimer = (entry: InternalToastEntry) => {
    if (entry.timerId === null) return;
    if (entry.remainingMs !== null && entry.startedAtMs !== null) {
      const elapsed = Math.max(0, now() - entry.startedAtMs);
      entry.remainingMs = Math.max(0, entry.remainingMs - elapsed);
    }
    clearEntryTimer(entry);
  };

  const removeEntryInternal = (id: string): boolean => {
    const entry = entriesById.get(id);
    if (!entry) return false;
    clearEntryTimer(entry);
    clearClosingFailsafe(entry);
    entriesById.delete(id);
    const index = entries.indexOf(entry);
    if (index >= 0) {
      entries.splice(index, 1);
    }
    if (suppressedQueue.length > 0) {
      suppressedQueue = suppressedQueue.filter((item) => item.id !== id);
    }
    if (entries.length === 0) {
      announcement = null;
    }
    return true;
  };

  const evictIfFull = () => {
    while (entries.length >= maxItems) {
      let evictIndex = entries.findIndex(
        (entry) => entry.record.variant !== "error",
      );
      if (evictIndex < 0) {
        evictIndex = 0;
      }
      const victim = entries[evictIndex];
      if (!victim) break;
      removeEntryInternal(victim.record.id);
    }
  };

  const armTimer = (entry: InternalToastEntry) => {
    if (
      entry.record.closing ||
      entry.record.durationMs === null ||
      entry.remainingMs === null
    ) {
      clearEntryTimer(entry);
      return;
    }
    if (entry.pauseReasons.size > 0) {
      pauseRunningTimer(entry);
      return;
    }
    if (entry.timerId !== null) {
      return;
    }
    const delay = Math.max(0, entry.remainingMs);
    entry.startedAtMs = now();
    entry.timerId = setTimeout(() => {
      entry.timerId = null;
      entry.startedAtMs = null;
      entry.remainingMs = 0;
      handleTimerExpired(entry.record.id);
    }, delay);
  };

  const recordAnnouncement = (record: ToastRecord) => {
    const priority = announcementPriorityFor(record.variant);
    const text = formatToastAnnouncementText(record);
    if (modalSuppressed) {
      const existingIdx = suppressedQueue.findIndex(
        (queued) => queued.id === record.id,
      );
      if (existingIdx >= 0) {
        suppressedQueue.splice(existingIdx, 1);
      }
      suppressedQueue.push({ id: record.id, priority, text });
      return;
    }
    nextAnnouncementSeq += 1;
    announcement = Object.freeze({
      seq: nextAnnouncementSeq,
      priority,
      text,
    });
  };

  const completeDismissIfMatching = (
    id: string,
    expectedClosingSeq?: number,
  ) => {
    const entry = entriesById.get(id);
    if (!entry || !entry.record.closing) return;
    if (
      expectedClosingSeq !== undefined &&
      entry.closingSeq !== expectedClosingSeq
    ) {
      return;
    }
    if (removeEntryInternal(id)) {
      publish();
    }
  };

  const beginDismissInternal = (id: string, armFailsafe: boolean) => {
    const entry = entriesById.get(id);
    if (!entry || entry.record.closing) return;
    clearEntryTimer(entry);
    nextClosingSeq += 1;
    const closingSeq = nextClosingSeq;
    entry.closingSeq = closingSeq;
    entry.record = Object.freeze({
      ...entry.record,
      closing: true,
    });
    if (suppressedQueue.length > 0) {
      suppressedQueue = suppressedQueue.filter((item) => item.id !== id);
    }
    if (armFailsafe) {
      clearClosingFailsafe(entry);
      entry.closingFailsafeId = setTimeout(() => {
        entry.closingFailsafeId = null;
        completeDismissIfMatching(id, closingSeq);
      }, CLOSING_FAILSAFE_MS);
    }
    publish();
  };

  const handleTimerExpired = (id: string) => {
    const entry = entriesById.get(id);
    if (!entry || entry.record.closing) return;
    if (hasMountedHost(store)) {
      beginDismissInternal(id, true);
    } else if (removeEntryInternal(id)) {
      publish();
    }
  };

  const notify = (options: ToastOptions): string => {
    const variant: ToastVariant = options.variant ?? "info";
    const source: ToastSource = options.source ?? "system";
    const title = options.title;
    const description = options.description;
    const technical = options.technical;
    const action = options.action;
    const commandId = options.commandId;
    const commandStatus = options.commandStatus;
    const durationMs = resolveDurationMs(variant, options);
    const dedupeKey = buildDedupeKey(
      source,
      variant,
      title,
      description,
      options.dedupeKey,
    );
    const timestamp = now();

    // 1. Match by explicit id first: update in place (preserving stack slot & identity).
    if (options.id !== undefined) {
      const existingById = entriesById.get(options.id);
      if (existingById) {
        clearEntryTimer(existingById);
        clearClosingFailsafe(existingById);
        if (existingById.record.closing) {
          nextClosingSeq += 1;
          existingById.closingSeq = nextClosingSeq;
        }
        const sameContent =
          existingById.record.title === title &&
          existingById.record.description === description &&
          existingById.record.variant === variant &&
          existingById.record.commandStatus === commandStatus;
        const expanded = technical ? existingById.record.expanded : false;
        if (!expanded) {
          existingById.pauseReasons.delete("details");
        }
        if (modalSuppressed) {
          existingById.pauseReasons.add("modal");
        }
        const updatedRecord: ToastRecord = Object.freeze({
          id: existingById.record.id,
          dedupeKey,
          variant,
          source,
          title,
          description,
          technical,
          action,
          durationMs,
          repeatCount: sameContent ? existingById.record.repeatCount + 1 : 1,
          createdAtMs: existingById.record.createdAtMs,
          updatedAtMs: timestamp,
          commandId,
          commandStatus,
          closing: false,
          expanded,
        });
        existingById.record = updatedRecord;
        existingById.remainingMs = durationMs;
        recordAnnouncement(updatedRecord);
        armTimer(existingById);
        publish();
        return updatedRecord.id;
      }
    }

    // 2. Otherwise match by dedupeKey: move to newest slot, increment repeatCount, reset timer.
    const existingByDedupeIndex = entries.findIndex(
      (entry) => entry.record.dedupeKey === dedupeKey,
    );
    if (existingByDedupeIndex >= 0) {
      const existingByDedupe = entries[existingByDedupeIndex]!;
      clearEntryTimer(existingByDedupe);
      clearClosingFailsafe(existingByDedupe);
      if (existingByDedupe.record.closing) {
        nextClosingSeq += 1;
        existingByDedupe.closingSeq = nextClosingSeq;
      }
      const expanded = technical ? existingByDedupe.record.expanded : false;
      if (!expanded) {
        existingByDedupe.pauseReasons.delete("details");
      }
      if (modalSuppressed) {
        existingByDedupe.pauseReasons.add("modal");
      }
      const updatedRecord: ToastRecord = Object.freeze({
        id: existingByDedupe.record.id,
        dedupeKey,
        variant,
        source,
        title,
        description,
        technical,
        action,
        durationMs,
        repeatCount: existingByDedupe.record.repeatCount + 1,
        createdAtMs: existingByDedupe.record.createdAtMs,
        updatedAtMs: timestamp,
        commandId,
        commandStatus,
        closing: false,
        expanded,
      });
      existingByDedupe.record = updatedRecord;
      existingByDedupe.remainingMs = durationMs;
      // Move to newest slot (end of array).
      entries.splice(existingByDedupeIndex, 1);
      entries.push(existingByDedupe);
      recordAnnouncement(updatedRecord);
      armTimer(existingByDedupe);
      publish();
      return updatedRecord.id;
    }

    // 3. New toast record: enforce bounded buffer before inserting at newest slot.
    evictIfFull();

    const id = options.id ?? `toast-${++nextIdSeq}`;
    const record: ToastRecord = Object.freeze({
      id,
      dedupeKey,
      variant,
      source,
      title,
      description,
      technical,
      action,
      durationMs,
      repeatCount: 1,
      createdAtMs: timestamp,
      updatedAtMs: timestamp,
      commandId,
      commandStatus,
      closing: false,
      expanded: false,
    });
    const pauseReasons = new Set<ToastPauseReason>();
    if (modalSuppressed) {
      pauseReasons.add("modal");
    }
    const entry: InternalToastEntry = {
      record,
      closingSeq: 0,
      remainingMs: durationMs,
      startedAtMs: null,
      timerId: null,
      closingFailsafeId: null,
      pauseReasons,
    };
    entries.push(entry);
    entriesById.set(id, entry);
    recordAnnouncement(record);
    armTimer(entry);
    publish();
    return id;
  };

  const store: ToastStore = {
    notify,

    info(title, description, opts) {
      return notify({ ...opts, title, description, variant: "info" });
    },

    success(title, description, opts) {
      return notify({ ...opts, title, description, variant: "success" });
    },

    warning(title, description, opts) {
      return notify({ ...opts, title, description, variant: "warning" });
    },

    error(title, description, opts) {
      return notify({ ...opts, title, description, variant: "error" });
    },

    updateAction(id, action) {
      const entry = entriesById.get(id);
      if (!entry || entry.record.closing) return;

      const becomesPersistent =
        action !== undefined && entry.record.durationMs !== null;
      const nextDurationMs = becomesPersistent ? null : entry.record.durationMs;
      if (becomesPersistent) {
        clearEntryTimer(entry);
        entry.remainingMs = null;
      }

      entry.record = Object.freeze({
        ...entry.record,
        action,
        durationMs: nextDurationMs,
      });
      publish();
    },

    beginDismiss(id) {
      beginDismissInternal(id, false);
    },

    completeDismiss(id) {
      completeDismissIfMatching(id);
    },

    dismiss(id) {
      if (removeEntryInternal(id)) {
        publish();
      }
    },

    dismissBySource(source) {
      const matchingIds = entries
        .filter((entry) => entry.record.source === source)
        .map((entry) => entry.record.id);
      if (matchingIds.length === 0) return;
      for (const id of matchingIds) {
        removeEntryInternal(id);
      }
      publish();
    },

    dismissAll() {
      if (
        entries.length === 0 &&
        suppressedQueue.length === 0 &&
        announcement === null
      ) {
        return;
      }
      for (const entry of entries) {
        clearEntryTimer(entry);
        clearClosingFailsafe(entry);
      }
      entries.length = 0;
      entriesById.clear();
      suppressedQueue = [];
      announcement = null;
      publish();
    },

    pauseTimer(id, reason) {
      const entry = entriesById.get(id);
      if (!entry || entry.pauseReasons.has(reason)) return;
      entry.pauseReasons.add(reason);
      pauseRunningTimer(entry);
    },

    resumeTimer(id, reason) {
      const entry = entriesById.get(id);
      if (!entry || !entry.pauseReasons.has(reason)) return;
      entry.pauseReasons.delete(reason);
      armTimer(entry);
    },

    setExpanded(id, expanded) {
      const entry = entriesById.get(id);
      if (!entry) return;
      if (expanded) {
        entry.pauseReasons.add("details");
        pauseRunningTimer(entry);
      } else {
        entry.pauseReasons.delete("details");
        armTimer(entry);
      }
      if (entry.record.expanded === expanded) return;
      entry.record = Object.freeze({
        ...entry.record,
        expanded,
      });
      publish();
    },

    setModalSuppressed(suppressed) {
      if (modalSuppressed === suppressed) return;
      modalSuppressed = suppressed;

      if (suppressed) {
        for (const entry of entries) {
          entry.pauseReasons.add("modal");
          pauseRunningTimer(entry);
        }
        publish();
        return;
      }

      for (const entry of entries) {
        entry.pauseReasons.delete("modal");
        armTimer(entry);
      }

      const pending = suppressedQueue.filter((queued) => {
        const entry = entriesById.get(queued.id);
        return entry !== undefined && !entry.record.closing;
      });
      suppressedQueue = [];

      if (pending.length === 1) {
        const single = pending[0]!;
        nextAnnouncementSeq += 1;
        announcement = Object.freeze({
          seq: nextAnnouncementSeq,
          priority: single.priority,
          text: single.text,
        });
      } else if (pending.length > 1) {
        const latest = pending[pending.length - 1]!;
        const priority = pending.some((item) => item.priority === "assertive")
          ? "assertive"
          : "polite";
        nextAnnouncementSeq += 1;
        announcement = Object.freeze({
          seq: nextAnnouncementSeq,
          priority,
          text: `${latest.text} (${pending.length} new notifications)`,
        });
      }

      publish();
    },

    getSnapshot() {
      return snapshot;
    },

    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },

    dispose() {
      for (const entry of entries) {
        clearEntryTimer(entry);
        clearClosingFailsafe(entry);
      }
      entries.length = 0;
      entriesById.clear();
      listeners.clear();
      suppressedQueue = [];
      modalSuppressed = false;
      announcement = null;
      snapshot = EMPTY_TOAST_SNAPSHOT;
      mountedHostsByStore.delete(store);
    },
  };

  closingControlsByStore.set(store, {
    getClosingSeq(id) {
      const entry = entriesById.get(id);
      if (!entry || !entry.record.closing) return null;
      return entry.closingSeq;
    },
    completeDismissIfSeq(id, expectedClosingSeq) {
      completeDismissIfMatching(id, expectedClosingSeq);
    },
  });

  return store;
}

export const toastStore: ToastStore = createToastStore();

export const toast = {
  notify: (options: ToastOptions): string => toastStore.notify(options),
  info: (
    title: string,
    description?: string,
    opts?: Omit<ToastOptions, "title" | "description" | "variant">,
  ): string => toastStore.info(title, description, opts),
  success: (
    title: string,
    description?: string,
    opts?: Omit<ToastOptions, "title" | "description" | "variant">,
  ): string => toastStore.success(title, description, opts),
  warning: (
    title: string,
    description?: string,
    opts?: Omit<ToastOptions, "title" | "description" | "variant">,
  ): string => toastStore.warning(title, description, opts),
  error: (
    title: string,
    description?: string,
    opts?: Omit<ToastOptions, "title" | "description" | "variant">,
  ): string => toastStore.error(title, description, opts),
  updateAction: (id: string, action: ToastActionSpec | undefined): void =>
    toastStore.updateAction(id, action),
  dismiss: (id: string): void => toastStore.dismiss(id),
  dismissBySource: (source: ToastSource): void =>
    toastStore.dismissBySource(source),
  dismissAll: (): void => toastStore.dismissAll(),
} as const;

export function useToastSnapshot(
  store: ToastStore = toastStore,
): ToastStoreSnapshot {
  const subscribe = useCallback(
    (listener: () => void) => store.subscribe(listener),
    [store],
  );
  const getSnapshot = useCallback(() => store.getSnapshot(), [store]);

  return useSyncExternalStore(subscribe, getSnapshot, getEmptyToastSnapshot);
}
