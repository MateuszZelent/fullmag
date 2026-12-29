"use client";

import { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";

import type { DecodedParametricCube } from "../../shared/codecs/parametricCubeCodec";
import {
  ANALYSIS_PARAMETRIC_CUBE_MANIFEST_PATH,
  ANALYSIS_RUN_PARAMETRIC_CUBE_MANIFEST_PATH,
} from "../api/apiPaths";
import type {
  BinaryResourceResult,
  ModeFieldOmittedByRetentionErrorPayload,
  ParametricCubeManifestResource,
  ParametricCubeModeFieldMetadata,
  ParametricCubeRunScope,
  ParametricModeFieldQuery,
  StaleEigenModeMeshErrorPayload,
} from "../api/apiTypes";
import type { DecodedFieldVector } from "../api/codecs";
import {
  ControlRoomApiError,
  isModeFieldOmittedByRetentionError,
  isStaleEigenModeMeshError,
} from "../api/ControlRoomApi";
import { useKernel } from "../KernelContext";
import { sessionRequestScopeKey } from "./sessionResourceIdentity";
import { useResource } from "./useResource";
import { useSessionScopedResourceKey } from "./useSessionScopedResourceKey";
import { useSessionResourceIdentity } from "./useSessionStatus";

export interface ParametricCubeResourceOptions {
  readonly enabled?: boolean;
  /** Optional saved-run scope for sessionless Analyze Studio loading. */
  readonly runScope?: ParametricCubeRunScope | null;
}

function normalizeRunScope(
  runScope: ParametricCubeRunScope | null | undefined,
): ParametricCubeRunScope | null {
  if (!runScope) return null;
  const runId = runScope.runId.trim();
  if (!runId) return null;
  const folderPath = runScope.folderPath?.trim() || undefined;
  const projectId = runScope.projectId?.trim() || undefined;
  return {
    runId,
    ...(folderPath ? { folderPath } : {}),
    ...(projectId ? { projectId } : {}),
  };
}

function savedRunScopeKey(runScope: ParametricCubeRunScope): string {
  return `saved-run:${encodeURIComponent(runScope.runId)}:${encodeURIComponent(
    runScope.projectId ?? "",
  )}:${encodeURIComponent(runScope.folderPath ?? "")}`;
}

function savedRunManifestResourceKey(
  runScope: ParametricCubeRunScope,
  datasetId: string | null,
): string {
  const base = datasetId
    ? ANALYSIS_RUN_PARAMETRIC_CUBE_MANIFEST_PATH.replace(
        "{run_id}",
        encodeURIComponent(runScope.runId),
      ).replace("{dataset_id}", encodeURIComponent(datasetId))
    : `${ANALYSIS_RUN_PARAMETRIC_CUBE_MANIFEST_PATH}:none`;
  const params = new URLSearchParams();
  if (runScope.projectId) params.set("project_id", runScope.projectId);
  if (runScope.folderPath) params.set("folder_path", runScope.folderPath);
  const qs = params.toString();
  return qs ? `${base}?${qs}` : base;
}

export type ParametricCubeTensorStatus = "idle" | "loading" | "ready" | "error";

export interface ParametricCubeTensorSnapshot {
  readonly status: ParametricCubeTensorStatus;
  readonly data: DecodedParametricCube | null;
  readonly etag: string | null;
  readonly byteLength: number | null;
  readonly revision: number | null;
  readonly error: Error | null;
}

export interface ParametricCubeTensorResourceResult
  extends ParametricCubeTensorSnapshot {
  readonly refetch: () => void;
}

export type ParametricModeFieldConflict =
  | {
      readonly kind: "mode_field_omitted_by_retention";
      readonly payload: ModeFieldOmittedByRetentionErrorPayload;
    }
  | {
      readonly kind: "stale_eigen_mode_mesh";
      readonly payload: StaleEigenModeMeshErrorPayload;
    };

export type ParametricModeFieldStatus =
  | "idle"
  | "loading"
  | "ready"
  | "conflict"
  | "error";

export interface ParametricModeFieldSlice {
  readonly field: DecodedFieldVector;
  readonly etag: string | null;
  readonly byteLength: number;
  readonly topologyHash: string | null;
}

export interface ParametricModeFieldSnapshot {
  readonly status: ParametricModeFieldStatus;
  readonly slice: ParametricModeFieldSlice | null;
  readonly conflict: ParametricModeFieldConflict | null;
  readonly error: Error | null;
}

export interface ParametricModeFieldResourceResult
  extends ParametricModeFieldSnapshot {
  readonly refetch: () => void;
}

type StoreListener = () => void;

const IDLE_TENSOR_SNAPSHOT: ParametricCubeTensorSnapshot = Object.freeze({
  status: "idle",
  data: null,
  etag: null,
  byteLength: null,
  revision: null,
  error: null,
});

const IDLE_MODE_FIELD_SNAPSHOT: ParametricModeFieldSnapshot = Object.freeze({
  status: "idle",
  slice: null,
  conflict: null,
  error: null,
});

const NOOP_SUBSCRIBE = () => undefined;

function toError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}

function isAbortError(error: unknown): boolean {
  return error instanceof DOMException && error.name === "AbortError";
}

function normalizeDatasetId(datasetId: string | null | undefined): string | null {
  const trimmed = datasetId?.trim() ?? "";
  return trimmed.length > 0 ? trimmed : null;
}

function tensorEntryKey(
  clientScope: string,
  sessionScopeKey: string,
  datasetId: string,
  revision: number,
): string {
  return `${clientScope}\0${sessionScopeKey}\0${datasetId}\0r${revision}`;
}

function tensorDatasetPrefix(
  clientScope: string,
  sessionScopeKey: string,
  datasetId: string,
): string {
  return `${clientScope}\0${sessionScopeKey}\0${datasetId}\0`;
}

function clientScopePrefix(clientScope: string): string {
  return `${clientScope}\0`;
}

interface TensorStoreEntry {
  readonly key: string;
  readonly clientScope: string;
  readonly sessionScopeKey: string;
  readonly datasetId: string;
  readonly revision: number;
  controller: AbortController | null;
  inflight: Promise<void> | null;
  snapshot: ParametricCubeTensorSnapshot;
}

/**
 * Revision-keyed external store for decoded `FMPC01` `DecodedParametricCube`
 * `TypedArray` buffers. Keeps all numerical typed arrays outside React
 * `useState` and subscribes React consumers via `useSyncExternalStore`.
 */
export class ParametricCubeTensorStore {
  private readonly entries = new Map<string, TensorStoreEntry>();
  private readonly listeners = new Map<string, Set<StoreListener>>();
  private readonly activeSessionByClient = new Map<string, string>();
  private readonly activeRevisionByDataset = new Map<string, number>();

  constructor(private readonly maxEntries = 4) {}

  get size(): number {
    return this.entries.size;
  }

  hasKey(key: string): boolean {
    return this.entries.has(key);
  }

  resetForTests(): void {
    for (const entry of this.entries.values()) {
      entry.controller?.abort();
    }
    this.entries.clear();
    this.listeners.clear();
    this.activeSessionByClient.clear();
    this.activeRevisionByDataset.clear();
  }

  subscribe(key: string, listener: StoreListener): () => void {
    let set = this.listeners.get(key);
    if (!set) {
      set = new Set<StoreListener>();
      this.listeners.set(key, set);
    }
    set.add(listener);
    return () => {
      const current = this.listeners.get(key);
      if (!current) return;
      current.delete(listener);
      if (current.size === 0) {
        this.listeners.delete(key);
      }
    };
  }

  getSnapshot(key: string | null): ParametricCubeTensorSnapshot {
    if (!key) return IDLE_TENSOR_SNAPSHOT;
    return this.entries.get(key)?.snapshot ?? IDLE_TENSOR_SNAPSHOT;
  }

  /**
   * Synchronize active `sessionScopeKey` and `revision` boundaries, evicting
   * stale prior-session or superseded-revision cubes automatically.
   */
  syncScopeAndRevision(
    clientScope: string,
    sessionScopeKey: string,
    datasetId: string,
    revision: number,
  ): void {
    const previousSession = this.activeSessionByClient.get(clientScope);
    if (previousSession !== undefined && previousSession !== sessionScopeKey) {
      this.invalidateClientSession(clientScope, previousSession);
    }
    this.activeSessionByClient.set(clientScope, sessionScopeKey);

    const datasetKey = tensorDatasetPrefix(clientScope, sessionScopeKey, datasetId);
    const previousRevision = this.activeRevisionByDataset.get(datasetKey);
    if (previousRevision === undefined) {
      this.activeRevisionByDataset.set(datasetKey, revision);
    } else if (revision > previousRevision) {
      this.invalidateDatasetOtherRevisions(clientScope, sessionScopeKey, datasetId, revision);
      this.activeRevisionByDataset.set(datasetKey, revision);
    }
  }

  invalidateClientSession(clientScope: string, staleSessionScopeKey?: string): void {
    const prefix = clientScopePrefix(clientScope);
    const removedKeys: string[] = [];
    for (const [key, entry] of this.entries) {
      if (!key.startsWith(prefix)) continue;
      if (
        staleSessionScopeKey !== undefined &&
        entry.sessionScopeKey !== staleSessionScopeKey
      ) {
        continue;
      }
      entry.controller?.abort();
      this.entries.delete(key);
      removedKeys.push(key);
    }
    for (const key of this.activeRevisionByDataset.keys()) {
      if (!key.startsWith(prefix)) continue;
      if (
        staleSessionScopeKey !== undefined &&
        !key.startsWith(`${clientScope}\0${staleSessionScopeKey}\0`)
      ) {
        continue;
      }
      this.activeRevisionByDataset.delete(key);
    }
    if (
      staleSessionScopeKey === undefined ||
      this.activeSessionByClient.get(clientScope) === staleSessionScopeKey
    ) {
      this.activeSessionByClient.delete(clientScope);
    }
    for (const key of removedKeys) {
      this.notify(key);
    }
  }

  invalidateDatasetOtherRevisions(
    clientScope: string,
    sessionScopeKey: string,
    datasetId: string,
    keepRevision: number,
  ): void {
    const prefix = tensorDatasetPrefix(clientScope, sessionScopeKey, datasetId);
    const removedKeys: string[] = [];
    for (const [key, entry] of this.entries) {
      if (!key.startsWith(prefix) || entry.revision === keepRevision) continue;
      entry.controller?.abort();
      this.entries.delete(key);
      removedKeys.push(key);
    }
    for (const key of removedKeys) {
      this.notify(key);
    }
  }

  ensureLoaded(params: {
    readonly clientScope: string;
    readonly sessionScopeKey: string;
    readonly datasetId: string;
    readonly revision: number;
    readonly force?: boolean;
    readonly load: (context: {
      readonly etag: string | null;
      readonly sessionScopeKey: string;
      readonly signal: AbortSignal;
    }) => Promise<BinaryResourceResult<DecodedParametricCube>>;
  }): string {
    const { clientScope, sessionScopeKey, datasetId, revision, force = false, load } =
      params;
    this.syncScopeAndRevision(clientScope, sessionScopeKey, datasetId, revision);
    const key = tensorEntryKey(clientScope, sessionScopeKey, datasetId, revision);
    let entry = this.entries.get(key);

    if (entry) {
      // Promote to MRU
      this.entries.delete(key);
      this.entries.set(key, entry);
      if (!force && (entry.snapshot.status === "ready" || entry.inflight !== null)) {
        return key;
      }
      if (force) {
        entry.controller?.abort();
        entry.controller = null;
        entry.inflight = null;
      }
    } else {
      entry = {
        key,
        clientScope,
        sessionScopeKey,
        datasetId,
        revision,
        controller: null,
        inflight: null,
        snapshot: {
          status: "loading",
          data: null,
          etag: null,
          byteLength: null,
          revision,
          error: null,
        },
      };
      this.entries.set(key, entry);
      this.evictOverCapacity(key);
    }

    const controller = new AbortController();
    entry.controller = controller;
    if (entry.snapshot.status !== "ready") {
      entry.snapshot = {
        status: "loading",
        data: entry.snapshot.data,
        etag: entry.snapshot.etag,
        byteLength: entry.snapshot.byteLength,
        revision,
        error: null,
      };
      this.notify(key);
    }

    const previousEtag = entry.snapshot.etag;
    const currentEntry = entry;
    const run = load({
      etag: previousEtag,
      sessionScopeKey,
      signal: controller.signal,
    })
      .then((result) => {
        if (controller.signal.aborted || this.entries.get(key) !== currentEntry) {
          return;
        }
        currentEntry.controller = null;
        currentEntry.inflight = null;
        if (result.status === "not-modified" && currentEntry.snapshot.data !== null) {
          currentEntry.snapshot = {
            ...currentEntry.snapshot,
            status: "ready",
            etag: result.etag ?? currentEntry.snapshot.etag,
            error: null,
          };
        } else if (result.status === "ready") {
          currentEntry.snapshot = {
            status: "ready",
            data: result.data,
            etag: result.etag,
            byteLength: result.byteLength,
            revision,
            error: null,
          };
        } else {
          currentEntry.snapshot = {
            status: "error",
            data: currentEntry.snapshot.data,
            etag: result.etag,
            byteLength: currentEntry.snapshot.byteLength,
            revision,
            error: new Error(
              `Unexpected binary tensor response status: ${result.status}`,
            ),
          };
        }
        this.notify(key);
      })
      .catch((error: unknown) => {
        if (
          controller.signal.aborted ||
          isAbortError(error) ||
          this.entries.get(key) !== currentEntry
        ) {
          return;
        }
        currentEntry.controller = null;
        currentEntry.inflight = null;
        currentEntry.snapshot = {
          status: "error",
          data: currentEntry.snapshot.data,
          etag: currentEntry.snapshot.etag,
          byteLength: currentEntry.snapshot.byteLength,
          revision,
          error: toError(error),
        };
        this.notify(key);
      });

    currentEntry.inflight = run;
    return key;
  }

  private evictOverCapacity(protectedKey: string): void {
    while (this.entries.size > this.maxEntries) {
      let oldestKey: string | null = null;
      for (const candidate of this.entries.keys()) {
        if (candidate !== protectedKey) {
          oldestKey = candidate;
          break;
        }
      }
      if (!oldestKey) break;
      const evicted = this.entries.get(oldestKey);
      evicted?.controller?.abort();
      this.entries.delete(oldestKey);
      this.notify(oldestKey);
    }
  }

  private notify(key: string): void {
    const set = this.listeners.get(key);
    if (!set) return;
    for (const listener of set) {
      listener();
    }
  }
}

export const DEFAULT_MODE_FIELD_LRU_CAPACITY = 16;

function modeFieldCacheKey(
  clientScope: string,
  sessionScopeKey: string,
  datasetId: string,
  revision: number,
  query: ParametricModeFieldQuery,
): string {
  const fieldKind = query.field_kind ?? "eigenmode_dm";
  const view = fieldKind === "eigenmode_dm" ? (query.view ?? "real") : "none";
  const phase = fieldKind === "eigenmode_dm" ? (query.phase_rad ?? 0) : 0;
  const kIdx = fieldKind === "eigenmode_dm" ? (query.k_index ?? -1) : -1;
  const mIdx = fieldKind === "eigenmode_dm" ? (query.mode_index ?? -1) : -1;
  const fp = query.expected_topology_fingerprint ?? "";
  return `${clientScope}\0${sessionScopeKey}\0${datasetId}\0r${revision}\0${fieldKind}:${query.case_index}:${kIdx}:${mIdx}:${view}:${phase}:${fp}`;
}

interface ModeFieldEntry {
  readonly key: string;
  readonly clientScope: string;
  readonly sessionScopeKey: string;
  readonly datasetId: string;
  readonly revision: number;
  controller: AbortController | null;
  inflight: Promise<void> | null;
  snapshot: ParametricModeFieldSnapshot;
}

/**
 * Bounded LRU external cache for on-demand `FMVP` 3D mode-field slices
 * (`eigenmode_dm` and `equilibrium_m`), automatically invalidated on `revision`
 * or `sessionScopeKey` transitions. Zero TypedArrays are stored in React state.
 */
export class ParametricModeFieldLruCache {
  private readonly entries = new Map<string, ModeFieldEntry>();
  private readonly listeners = new Map<string, Set<StoreListener>>();
  private readonly activeSessionByClient = new Map<string, string>();
  private readonly activeRevisionByDataset = new Map<string, number>();

  constructor(readonly maxEntries = DEFAULT_MODE_FIELD_LRU_CAPACITY) {}

  get size(): number {
    return this.entries.size;
  }

  keys(): string[] {
    return Array.from(this.entries.keys());
  }

  hasKey(key: string): boolean {
    return this.entries.has(key);
  }

  resetForTests(): void {
    for (const entry of this.entries.values()) {
      entry.controller?.abort();
    }
    this.entries.clear();
    this.listeners.clear();
    this.activeSessionByClient.clear();
    this.activeRevisionByDataset.clear();
  }

  subscribe(key: string, listener: StoreListener): () => void {
    let set = this.listeners.get(key);
    if (!set) {
      set = new Set<StoreListener>();
      this.listeners.set(key, set);
    }
    set.add(listener);
    return () => {
      const current = this.listeners.get(key);
      if (!current) return;
      current.delete(listener);
      if (current.size === 0) {
        this.listeners.delete(key);
      }
    };
  }

  getSnapshot(key: string | null): ParametricModeFieldSnapshot {
    if (!key) return IDLE_MODE_FIELD_SNAPSHOT;
    return this.entries.get(key)?.snapshot ?? IDLE_MODE_FIELD_SNAPSHOT;
  }

  syncScopeAndRevision(
    clientScope: string,
    sessionScopeKey: string,
    datasetId: string,
    revision: number,
  ): void {
    const previousSession = this.activeSessionByClient.get(clientScope);
    if (previousSession !== undefined && previousSession !== sessionScopeKey) {
      this.invalidateClientSession(clientScope, previousSession);
    }
    this.activeSessionByClient.set(clientScope, sessionScopeKey);

    const datasetKey = tensorDatasetPrefix(clientScope, sessionScopeKey, datasetId);
    const previousRevision = this.activeRevisionByDataset.get(datasetKey);
    if (previousRevision === undefined) {
      this.activeRevisionByDataset.set(datasetKey, revision);
    } else if (revision > previousRevision) {
      this.invalidateDatasetOtherRevisions(
        clientScope,
        sessionScopeKey,
        datasetId,
        revision,
      );
      this.activeRevisionByDataset.set(datasetKey, revision);
    }
  }

  invalidateClientSession(clientScope: string, staleSessionScopeKey?: string): void {
    const prefix = clientScopePrefix(clientScope);
    const removedKeys: string[] = [];
    for (const [key, entry] of this.entries) {
      if (!key.startsWith(prefix)) continue;
      if (
        staleSessionScopeKey !== undefined &&
        entry.sessionScopeKey !== staleSessionScopeKey
      ) {
        continue;
      }
      entry.controller?.abort();
      this.entries.delete(key);
      removedKeys.push(key);
    }
    for (const key of this.activeRevisionByDataset.keys()) {
      if (!key.startsWith(prefix)) continue;
      if (
        staleSessionScopeKey !== undefined &&
        !key.startsWith(`${clientScope}\0${staleSessionScopeKey}\0`)
      ) {
        continue;
      }
      this.activeRevisionByDataset.delete(key);
    }
    if (
      staleSessionScopeKey === undefined ||
      this.activeSessionByClient.get(clientScope) === staleSessionScopeKey
    ) {
      this.activeSessionByClient.delete(clientScope);
    }
    for (const key of removedKeys) {
      this.notify(key);
    }
  }

  /**
   * Abort an in-flight mode-field request without evicting an already-completed
   * slice from the LRU cache. Incomplete loading placeholders are removed so a
   * later mount starts cleanly.
   */
  cancelInflight(key: string): void {
    const activeListeners = this.listeners.get(key);
    if (activeListeners && activeListeners.size > 0) {
      return;
    }
    const entry = this.entries.get(key);
    if (!entry || entry.controller === null) {
      return;
    }
    entry.controller.abort();
    entry.controller = null;
    entry.inflight = null;
    if (entry.snapshot.status === "loading" && entry.snapshot.slice === null) {
      this.entries.delete(key);
      this.notify(key);
    }
  }

  invalidateDatasetOtherRevisions(
    clientScope: string,
    sessionScopeKey: string,
    datasetId: string,
    keepRevision: number,
  ): void {
    const prefix = tensorDatasetPrefix(clientScope, sessionScopeKey, datasetId);
    const removedKeys: string[] = [];
    for (const [key, entry] of this.entries) {
      if (!key.startsWith(prefix) || entry.revision === keepRevision) continue;
      entry.controller?.abort();
      this.entries.delete(key);
      removedKeys.push(key);
    }
    for (const key of removedKeys) {
      this.notify(key);
    }
  }

  ensureLoaded(params: {
    readonly clientScope: string;
    readonly sessionScopeKey: string;
    readonly datasetId: string;
    readonly revision: number;
    readonly query: ParametricModeFieldQuery;
    readonly force?: boolean;
    readonly load: (context: {
      readonly etag: string | null;
      readonly sessionScopeKey: string;
      readonly signal: AbortSignal;
    }) => Promise<
      BinaryResourceResult<DecodedFieldVector, ParametricCubeModeFieldMetadata>
    >;
  }): string {
    const {
      clientScope,
      sessionScopeKey,
      datasetId,
      revision,
      query,
      force = false,
      load,
    } = params;
    this.syncScopeAndRevision(clientScope, sessionScopeKey, datasetId, revision);
    const key = modeFieldCacheKey(
      clientScope,
      sessionScopeKey,
      datasetId,
      revision,
      query,
    );
    let entry = this.entries.get(key);

    if (entry) {
      // LRU hit -> promote to MRU
      this.entries.delete(key);
      this.entries.set(key, entry);
      const isPermanentRetentionConflict =
        entry.snapshot.status === "conflict" &&
        entry.snapshot.conflict?.kind === "mode_field_omitted_by_retention";
      if (
        !force &&
        (entry.snapshot.status === "ready" ||
          isPermanentRetentionConflict ||
          entry.inflight !== null)
      ) {
        return key;
      }
      if (force) {
        entry.controller?.abort();
        entry.controller = null;
        entry.inflight = null;
      }
    } else {
      entry = {
        key,
        clientScope,
        sessionScopeKey,
        datasetId,
        revision,
        controller: null,
        inflight: null,
        snapshot: {
          status: "loading",
          slice: null,
          conflict: null,
          error: null,
        },
      };
      this.entries.set(key, entry);
      this.evictOverCapacity(key);
    }

    const controller = new AbortController();
    entry.controller = controller;
    if (entry.snapshot.status !== "ready") {
      entry.snapshot = {
        status: "loading",
        slice: entry.snapshot.slice,
        conflict: null,
        error: null,
      };
      this.notify(key);
    }

    const previousEtag = entry.snapshot.slice?.etag ?? null;
    const currentEntry = entry;
    const run = load({
      etag: previousEtag,
      sessionScopeKey,
      signal: controller.signal,
    })
      .then((result) => {
        if (controller.signal.aborted || this.entries.get(key) !== currentEntry) {
          return;
        }
        currentEntry.controller = null;
        currentEntry.inflight = null;
        if (result.status === "not-modified" && currentEntry.snapshot.slice !== null) {
          currentEntry.snapshot = {
            status: "ready",
            slice: {
              ...currentEntry.snapshot.slice,
              etag: result.etag ?? currentEntry.snapshot.slice.etag,
            },
            conflict: null,
            error: null,
          };
        } else if (result.status === "ready") {
          currentEntry.snapshot = {
            status: "ready",
            slice: {
              field: result.data,
              etag: result.etag,
              byteLength: result.byteLength,
              topologyHash: result.responseMetadata?.topologyHash ?? null,
            },
            conflict: null,
            error: null,
          };
        } else {
          currentEntry.snapshot = {
            status: "error",
            slice: null,
            conflict: null,
            error: new Error(
              `Unexpected binary mode-field response status: ${result.status}`,
            ),
          };
        }
        this.notify(key);
      })
      .catch((error: unknown) => {
        if (
          controller.signal.aborted ||
          isAbortError(error) ||
          this.entries.get(key) !== currentEntry
        ) {
          return;
        }
        currentEntry.controller = null;
        currentEntry.inflight = null;
        if (isModeFieldOmittedByRetentionError(error)) {
          currentEntry.snapshot = {
            status: "conflict",
            slice: null,
            conflict: {
              kind: "mode_field_omitted_by_retention",
              payload: error.details,
            },
            error,
          };
        } else if (isStaleEigenModeMeshError(error)) {
          currentEntry.snapshot = {
            status: "conflict",
            slice: null,
            conflict: {
              kind: "stale_eigen_mode_mesh",
              payload: error.details,
            },
            error,
          };
        } else {
          currentEntry.snapshot = {
            status: "error",
            slice: null,
            conflict: null,
            error: toError(error),
          };
        }
        this.notify(key);
      });

    currentEntry.inflight = run;
    return key;
  }

  private evictOverCapacity(protectedKey: string): void {
    while (this.entries.size > this.maxEntries) {
      let oldestKey: string | null = null;
      for (const candidate of this.entries.keys()) {
        if (candidate !== protectedKey) {
          oldestKey = candidate;
          break;
        }
      }
      if (!oldestKey) break;
      const evicted = this.entries.get(oldestKey);
      evicted?.controller?.abort();
      this.entries.delete(oldestKey);
      this.notify(oldestKey);
    }
  }

  private notify(key: string): void {
    const set = this.listeners.get(key);
    if (!set) return;
    for (const listener of set) {
      listener();
    }
  }
}

export const sharedParametricCubeTensorStore = new ParametricCubeTensorStore();
export const sharedParametricModeFieldLruCache = new ParametricModeFieldLruCache(
  DEFAULT_MODE_FIELD_LRU_CAPACITY,
);

function ignoreMissingManifest(
  error: unknown,
): ParametricCubeManifestResource | null {
  if (error instanceof ControlRoomApiError && error.status === 404) {
    return null;
  }
  throw error;
}

/**
 * Revision-keyed thin JSON manifest resource for a `ParametricCube` dataset.
 */
export function useParametricCubeManifestResource(
  datasetId: string | null | undefined,
  options: ParametricCubeResourceOptions = {},
) {
  const { api } = useKernel();
  const normalizedId = normalizeDatasetId(datasetId);
  const runIdRaw = options.runScope?.runId;
  const folderPathRaw = options.runScope?.folderPath;
  const projectIdRaw = options.runScope?.projectId;
  const normalizedRunScope = useMemo(
    () =>
      runIdRaw !== undefined
        ? normalizeRunScope({
            runId: runIdRaw,
            folderPath: folderPathRaw,
            projectId: projectIdRaw,
          })
        : null,
    [folderPathRaw, projectIdRaw, runIdRaw],
  );
  const unscopedKey = normalizedId
    ? ANALYSIS_PARAMETRIC_CUBE_MANIFEST_PATH.replace(
        "{dataset_id}",
        encodeURIComponent(normalizedId),
      )
    : `${ANALYSIS_PARAMETRIC_CUBE_MANIFEST_PATH}:none`;
  const { resourceKey: sessionResourceKey, sessionIdentity } =
    useSessionScopedResourceKey(unscopedKey);
  const resourceKey = normalizedRunScope
    ? savedRunManifestResourceKey(normalizedRunScope, normalizedId)
    : sessionResourceKey;

  const load = useCallback(
    ({
      sessionScopeKey,
      signal,
    }: {
      sessionScopeKey?: string;
      signal: AbortSignal;
    }) => {
      if (!normalizedId) return Promise.resolve(null);
      if (normalizedRunScope) {
        return api.analysis.parametricCubes
          .runManifest(normalizedRunScope, normalizedId, { signal })
          .catch(ignoreMissingManifest);
      }
      return api.analysis.parametricCubes
        .manifest(normalizedId, { sessionScopeKey, signal })
        .catch(ignoreMissingManifest);
    },
    [api, normalizedId, normalizedRunScope],
  );

  return useResource<ParametricCubeManifestResource | null>({
    enabled:
      options.enabled !== false &&
      normalizedId !== null &&
      (normalizedRunScope !== null || sessionIdentity !== null),
    load,
    resolveRevision: (data) =>
      data ? `${data.dataset_id}:r${data.revision}:${data.status}` : null,
    resourceKey,
  });
}

/**
 * Revision-keyed external `FMPC01` binary tensor resource. Decoded `TypedArray`
 * buffers live strictly in `ParametricCubeTensorStore` (subscribed via
 * `useSyncExternalStore`, zero React `useState` storage).
 */
export function useParametricCubeTensorResource(
  datasetId: string | null | undefined,
  revision: number | null | undefined,
  options: ParametricCubeResourceOptions & {
    readonly store?: ParametricCubeTensorStore;
  } = {},
): ParametricCubeTensorResourceResult {
  const { api } = useKernel();
  const sessionIdentity = useSessionResourceIdentity();
  const store = options.store ?? sharedParametricCubeTensorStore;
  const normalizedId = normalizeDatasetId(datasetId);
  const runIdRaw = options.runScope?.runId;
  const folderPathRaw = options.runScope?.folderPath;
  const projectIdRaw = options.runScope?.projectId;
  const normalizedRunScope = useMemo(
    () =>
      runIdRaw !== undefined
        ? normalizeRunScope({
            runId: runIdRaw,
            folderPath: folderPathRaw,
            projectId: projectIdRaw,
          })
        : null,
    [folderPathRaw, projectIdRaw, runIdRaw],
  );
  const validRevision =
    typeof revision === "number" && Number.isSafeInteger(revision) && revision >= 0
      ? revision
      : null;
  const sessionScopeKey = sessionIdentity
    ? sessionRequestScopeKey(sessionIdentity)
    : null;
  const effectiveScopeKey = normalizedRunScope
    ? savedRunScopeKey(normalizedRunScope)
    : sessionScopeKey;
  const enabled =
    options.enabled !== false &&
    normalizedId !== null &&
    validRevision !== null &&
    effectiveScopeKey !== null;

  const entryKey =
    enabled && normalizedId !== null && validRevision !== null && effectiveScopeKey !== null
      ? tensorEntryKey(
          api.resourceCacheScope,
          effectiveScopeKey,
          normalizedId,
          validRevision,
        )
      : null;

  const subscribe = useCallback(
    (onStoreChange: () => void) =>
      entryKey ? store.subscribe(entryKey, onStoreChange) : NOOP_SUBSCRIBE,
    [entryKey, store],
  );
  const getSnapshot = useCallback(
    () => store.getSnapshot(entryKey),
    [entryKey, store],
  );
  const snapshot = useSyncExternalStore(
    subscribe,
    getSnapshot,
    () => IDLE_TENSOR_SNAPSHOT,
  );

  useEffect(() => {
    if (normalizedRunScope === null && sessionScopeKey === null) {
      store.invalidateClientSession(api.resourceCacheScope);
    }
  }, [api.resourceCacheScope, normalizedRunScope, sessionScopeKey, store]);

  useEffect(() => {
    if (
      !enabled ||
      normalizedId === null ||
      validRevision === null ||
      effectiveScopeKey === null
    ) {
      return;
    }
    store.ensureLoaded({
      clientScope: api.resourceCacheScope,
      sessionScopeKey: effectiveScopeKey,
      datasetId: normalizedId,
      revision: validRevision,
      load: ({ etag, sessionScopeKey: scope, signal }) =>
        normalizedRunScope
          ? api.analysis.parametricCubes.runTensor(normalizedRunScope, normalizedId, {
              etag,
              signal,
            })
          : api.analysis.parametricCubes.tensor(normalizedId, {
              etag,
              sessionScopeKey: scope,
              signal,
            }),
    });
  }, [api, effectiveScopeKey, enabled, normalizedId, normalizedRunScope, store, validRevision]);

  const refetch = useCallback(() => {
    if (
      !enabled ||
      normalizedId === null ||
      validRevision === null ||
      effectiveScopeKey === null
    ) {
      return;
    }
    store.ensureLoaded({
      clientScope: api.resourceCacheScope,
      sessionScopeKey: effectiveScopeKey,
      datasetId: normalizedId,
      revision: validRevision,
      force: true,
      load: ({ etag, sessionScopeKey: scope, signal }) =>
        normalizedRunScope
          ? api.analysis.parametricCubes.runTensor(normalizedRunScope, normalizedId, {
              etag,
              signal,
            })
          : api.analysis.parametricCubes.tensor(normalizedId, {
              etag,
              sessionScopeKey: scope,
              signal,
            }),
    });
  }, [api, effectiveScopeKey, enabled, normalizedId, normalizedRunScope, store, validRevision]);

  return useMemo(() => ({ ...snapshot, refetch }), [refetch, snapshot]);
}

/**
 * Bounded LRU resource hook (max 16 slices by default) for on-demand 3D `FMVP`
 * mode-field slices (`eigenmode_dm` or `equilibrium_m`), automatically
 * invalidated on `revision` or `sessionScopeKey` changes.
 */
export function useParametricCubeModeFieldResource(
  datasetId: string | null | undefined,
  revision: number | null | undefined,
  query: ParametricModeFieldQuery | null | undefined,
  options: ParametricCubeResourceOptions & {
    readonly cache?: ParametricModeFieldLruCache;
  } = {},
): ParametricModeFieldResourceResult {
  const { api } = useKernel();
  const sessionIdentity = useSessionResourceIdentity();
  const cache = options.cache ?? sharedParametricModeFieldLruCache;
  const normalizedId = normalizeDatasetId(datasetId);
  const runIdRaw = options.runScope?.runId;
  const folderPathRaw = options.runScope?.folderPath;
  const projectIdRaw = options.runScope?.projectId;
  const normalizedRunScope = useMemo(
    () =>
      runIdRaw !== undefined
        ? normalizeRunScope({
            runId: runIdRaw,
            folderPath: folderPathRaw,
            projectId: projectIdRaw,
          })
        : null,
    [folderPathRaw, projectIdRaw, runIdRaw],
  );
  const validRevision =
    typeof revision === "number" && Number.isSafeInteger(revision) && revision >= 0
      ? revision
      : null;
  const sessionScopeKey = sessionIdentity
    ? sessionRequestScopeKey(sessionIdentity)
    : null;
  const effectiveScopeKey = normalizedRunScope
    ? savedRunScopeKey(normalizedRunScope)
    : sessionScopeKey;

  const caseIndex = query?.case_index;
  const fieldKind = query?.field_kind;
  const kIndex = query?.k_index;
  const modeIndex = query?.mode_index;
  const view = query?.view;
  const phaseRad = query?.phase_rad;
  const expectedTopologyFingerprint = query?.expected_topology_fingerprint;

  const stableQuery = useMemo<ParametricModeFieldQuery | null>(
    () =>
      caseIndex !== undefined
        ? {
            case_index: caseIndex,
            field_kind: fieldKind,
            k_index: kIndex,
            mode_index: modeIndex,
            view,
            phase_rad: phaseRad,
            expected_topology_fingerprint: expectedTopologyFingerprint,
          }
        : null,
    [
      caseIndex,
      expectedTopologyFingerprint,
      fieldKind,
      kIndex,
      modeIndex,
      phaseRad,
      view,
    ],
  );

  const enabled =
    options.enabled !== false &&
    normalizedId !== null &&
    validRevision !== null &&
    effectiveScopeKey !== null &&
    stableQuery !== null;

  const entryKey =
    enabled &&
    normalizedId !== null &&
    validRevision !== null &&
    effectiveScopeKey !== null &&
    stableQuery !== null
      ? modeFieldCacheKey(
          api.resourceCacheScope,
          effectiveScopeKey,
          normalizedId,
          validRevision,
          stableQuery,
        )
      : null;

  const subscribe = useCallback(
    (onStoreChange: () => void) =>
      entryKey ? cache.subscribe(entryKey, onStoreChange) : NOOP_SUBSCRIBE,
    [cache, entryKey],
  );
  const getSnapshot = useCallback(
    () => cache.getSnapshot(entryKey),
    [cache, entryKey],
  );
  const snapshot = useSyncExternalStore(
    subscribe,
    getSnapshot,
    () => IDLE_MODE_FIELD_SNAPSHOT,
  );

  useEffect(() => {
    if (normalizedRunScope === null && sessionScopeKey === null) {
      cache.invalidateClientSession(api.resourceCacheScope);
    }
  }, [api.resourceCacheScope, cache, normalizedRunScope, sessionScopeKey]);

  useEffect(() => {
    if (
      !enabled ||
      normalizedId === null ||
      validRevision === null ||
      effectiveScopeKey === null ||
      stableQuery === null
    ) {
      return;
    }
    const key = cache.ensureLoaded({
      clientScope: api.resourceCacheScope,
      sessionScopeKey: effectiveScopeKey,
      datasetId: normalizedId,
      revision: validRevision,
      query: stableQuery,
      load: ({ etag, sessionScopeKey: scope, signal }) =>
        normalizedRunScope
          ? api.analysis.parametricCubes.runModeField(
              normalizedRunScope,
              normalizedId,
              stableQuery,
              { etag, signal },
            )
          : api.analysis.parametricCubes.modeField(normalizedId, stableQuery, {
              etag,
              sessionScopeKey: scope,
              signal,
            }),
    });
    return () => {
      cache.cancelInflight(key);
    };
  }, [
    api,
    cache,
    effectiveScopeKey,
    enabled,
    normalizedId,
    normalizedRunScope,
    stableQuery,
    validRevision,
  ]);

  const refetch = useCallback(() => {
    if (
      !enabled ||
      normalizedId === null ||
      validRevision === null ||
      effectiveScopeKey === null ||
      stableQuery === null
    ) {
      return;
    }
    cache.ensureLoaded({
      clientScope: api.resourceCacheScope,
      sessionScopeKey: effectiveScopeKey,
      datasetId: normalizedId,
      revision: validRevision,
      query: stableQuery,
      force: true,
      load: ({ etag, sessionScopeKey: scope, signal }) =>
        normalizedRunScope
          ? api.analysis.parametricCubes.runModeField(
              normalizedRunScope,
              normalizedId,
              stableQuery,
              { etag, signal },
            )
          : api.analysis.parametricCubes.modeField(normalizedId, stableQuery, {
              etag,
              sessionScopeKey: scope,
              signal,
            }),
    });
  }, [
    api,
    cache,
    effectiveScopeKey,
    enabled,
    normalizedId,
    normalizedRunScope,
    stableQuery,
    validRevision,
  ]);

  return useMemo(() => ({ ...snapshot, refetch }), [refetch, snapshot]);
}
