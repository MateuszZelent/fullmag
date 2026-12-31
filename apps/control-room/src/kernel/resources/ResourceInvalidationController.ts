import type { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import type { ResourceRevision } from "../api/apiTypes";
import { canonicalizeSessionResourcePath } from "../api/apiRuntimeTarget";

import type { ResourceKey } from "./resourceTypes";

type ResourceListener = (revision: ResourceRevision) => void;

export class ResourceInvalidationController {
  private readonly revisions = new Map<ResourceKey, ResourceRevision>();
  private readonly revisionOrders = new Map<ResourceKey, number>();
  private readonly prefixRevisions = new Map<ResourceKey, ResourceRevision>();
  private readonly prefixRevisionOrders = new Map<ResourceKey, number>();
  private readonly sessionResourceRevisions = new Map<
    string,
    { revision: ResourceRevision; order: number }
  >();
  private readonly listeners = new Map<ResourceKey, Set<ResourceListener>>();
  // All revisions, including session replay and prefix updates, advance sequence
  // before notifying readers. Keep at most one snapshot per subscribed key.
  private readonly snapshots = new Map<
    ResourceKey,
    { sequence: number; revision: ResourceRevision | null }
  >();
  private sequence = 0;

  constructor(private readonly bus: EventBus<KernelEventMap>) {}

  getRevision(resourceKey: ResourceKey): ResourceRevision | null {
    const snapshot = this.snapshots.get(resourceKey);
    if (snapshot?.sequence === this.sequence) return snapshot.revision;

    let revision = this.revisions.get(resourceKey) ?? null;
    let revisionOrder = this.revisionOrders.get(resourceKey) ?? -1;
    const sessionKey = sessionResourceReplayKey(resourceKey);
    const sessionRevision = sessionKey
      ? this.sessionResourceRevisions.get(sessionKey)
      : undefined;
    if (sessionRevision) {
      const selected = selectRevision(
        revision,
        revisionOrder,
        sessionRevision.revision,
        sessionRevision.order,
      );
      revision = selected.revision;
      revisionOrder = selected.order;
    }
    for (const [prefix, prefixRevision] of this.prefixRevisions) {
      if (resourceKeyMatchesPrefix(resourceKey, prefix)) {
        const prefixRevisionOrder =
          this.prefixRevisionOrders.get(prefix) ?? -1;
        const selected = selectRevision(
          revision,
          revisionOrder,
          prefixRevision,
          prefixRevisionOrder,
        );
        revision = selected.revision;
        revisionOrder = selected.order;
      }
    }
    if (this.listeners.has(resourceKey)) {
      this.snapshots.set(resourceKey, { sequence: this.sequence, revision });
    }
    return revision;
  }

  invalidate(resourceKey: ResourceKey, revision: ResourceRevision): void {
    this.invalidateOne(resourceKey, revision);

    for (const scopedResourceKey of this.listeners.keys()) {
      if (isSessionScopedExactResourceKey(scopedResourceKey, resourceKey)) {
        this.invalidateOne(scopedResourceKey, revision);
      }
    }
  }

  /** Replay this notification for late subscriptions within its source session. */
  invalidateSessionResource(
    resourceKey: ResourceKey,
    sessionId: string,
    revision: ResourceRevision,
  ): void {
    const sessionKey = `session=${encodeURIComponent(sessionId)}|${resourceKey}`;
    const current = this.sessionResourceRevisions.get(sessionKey)?.revision;
    if (current === revision || isOlderNumericRevision(revision, current)) return;

    this.sessionResourceRevisions.set(sessionKey, { revision, order: ++this.sequence });
    this.invalidateOne(resourceKey, revision);
    for (const scopedResourceKey of this.listeners.keys()) {
      if (sessionResourceReplayKey(scopedResourceKey) === sessionKey) {
        this.invalidateOne(scopedResourceKey, revision);
      }
    }
  }

  private invalidateOne(
    resourceKey: ResourceKey,
    revision: ResourceRevision,
  ): void {
    const current = this.revisions.get(resourceKey);
    if (current === revision || isOlderNumericRevision(revision, current)) {
      return;
    }

    const revisionOrder = ++this.sequence;
    this.revisions.set(resourceKey, revision);
    this.revisionOrders.set(resourceKey, revisionOrder);
    this.bus.emit("resource:invalidated", { resourceKey, revision });

    const listeners = this.listeners.get(resourceKey);
    if (!listeners) return;

    for (const listener of listeners) {
      listener(revision);
    }
  }

  invalidatePrefix(
    resourcePrefix: ResourceKey,
    revision: ResourceRevision,
  ): number {
    const current = this.prefixRevisions.get(resourcePrefix);
    if (current !== revision && !isOlderNumericRevision(revision, current)) {
      const revisionOrder = ++this.sequence;
      this.prefixRevisions.set(resourcePrefix, revision);
      this.prefixRevisionOrders.set(resourcePrefix, revisionOrder);
    }

    let invalidated = 0;
    for (const resourceKey of this.listeners.keys()) {
      if (resourceKeyMatchesPrefix(resourceKey, resourcePrefix)) {
        const current = this.revisions.get(resourceKey);
        this.invalidateOne(resourceKey, revision);
        if (this.revisions.get(resourceKey) !== current) invalidated += 1;
      }
    }
    return invalidated;
  }

  invalidateMatching(
    predicate: (resourceKey: ResourceKey) => boolean,
    revision: ResourceRevision,
  ): number {
    let invalidated = 0;
    for (const resourceKey of this.listeners.keys()) {
      if (predicate(resourceKey)) {
        const current = this.revisions.get(resourceKey);
        this.invalidateOne(resourceKey, revision);
        if (this.revisions.get(resourceKey) !== current) invalidated += 1;
      }
    }
    return invalidated;
  }

  subscribe(resourceKey: ResourceKey, listener: ResourceListener): () => void {
    const listeners =
      this.listeners.get(resourceKey) ?? new Set<ResourceListener>();
    listeners.add(listener);
    this.listeners.set(resourceKey, listeners);

    return () => {
      listeners.delete(listener);
      if (listeners.size === 0) {
        this.listeners.delete(resourceKey);
        this.snapshots.delete(resourceKey);
      }
    };
  }

  resetForTests(): void {
    this.revisions.clear();
    this.revisionOrders.clear();
    this.prefixRevisions.clear();
    this.prefixRevisionOrders.clear();
    this.sessionResourceRevisions.clear();
    this.listeners.clear();
    this.snapshots.clear();
    this.sequence = 0;
  }
}

/**
 * Session-scoped resource keys keep the current session identity ahead of the
 * canonical v2 path (`session=...&epoch=...|/v2/sessions/current/...`).
 * Realtime invalidation is intentionally emitted against the canonical path,
 * so prefix invalidation must inspect the path suffix as well.
 */
function resourceKeyMatchesPrefix(
  resourceKey: ResourceKey,
  resourcePrefix: ResourceKey,
): boolean {
  const canonicalPrefix = canonicalizeSessionResourcePath(resourcePrefix);
  const canonicalKey = canonicalizeSessionResourcePath(resourceKey);
  if (canonicalKey === canonicalPrefix) return false;
  if (canonicalKey.startsWith(canonicalPrefix)) return true;

  const separator = resourceKey.indexOf("|");
  if (separator <= 0) return false;
  const identity = resourceKey.slice(0, separator);
  if (!identity.startsWith("session=") || !identity.includes("&epoch=")) {
    return false;
  }
  const canonicalSuffix = canonicalizeSessionResourcePath(
    resourceKey.slice(separator + 1),
  );
  return (
    canonicalSuffix !== canonicalPrefix &&
    canonicalSuffix.startsWith(canonicalPrefix)
  );
}

function isSessionScopedExactResourceKey(
  resourceKey: ResourceKey,
  canonicalResourceKey: ResourceKey,
): boolean {
  const separator = resourceKey.indexOf("|");
  if (separator <= 0) return false;
  const identity = resourceKey.slice(0, separator);
  if (!identity.startsWith("session=") || !identity.includes("&epoch=")) {
    return false;
  }
  return (
    canonicalizeSessionResourcePath(resourceKey.slice(separator + 1)) ===
    canonicalizeSessionResourcePath(canonicalResourceKey)
  );
}

function sessionResourceReplayKey(resourceKey: ResourceKey): string | null {
  const separator = resourceKey.indexOf("|");
  const epochStart = resourceKey.indexOf("&epoch=");
  if (
    !resourceKey.startsWith("session=") ||
    epochStart <= "session=".length ||
    separator <= epochStart
  ) {
    return null;
  }
  return resourceKey.slice(0, epochStart) + resourceKey.slice(separator);
}

function selectRevision(
  current: ResourceRevision | null,
  currentOrder: number,
  next: ResourceRevision,
  nextOrder: number,
): { order: number; revision: ResourceRevision } {
  if (current === null) {
    return { order: nextOrder, revision: next };
  }

  if (typeof current === "number" && typeof next === "number") {
    return next > current
      ? { order: nextOrder, revision: next }
      : { order: currentOrder, revision: current };
  }

  return nextOrder > currentOrder
    ? { order: nextOrder, revision: next }
    : { order: currentOrder, revision: current };
}

function isOlderNumericRevision(
  next: ResourceRevision,
  current: ResourceRevision | undefined,
): boolean {
  return (
    typeof next === "number" &&
    typeof current === "number" &&
    next < current
  );
}
