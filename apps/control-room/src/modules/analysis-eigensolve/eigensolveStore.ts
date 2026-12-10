"use client";

import { useCallback, useRef, useSyncExternalStore } from "react";

import type { ModalWindowCompletenessInfo } from "@/modules/inspector/public";
import {
  DEFAULT_PERMALLOY_PARAMS,
  type MagnonicsMaterialParams,
} from "@/shared/domain/analysis/magnonicsPhysics";
import type { ControlRoomApiTargetLike } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  buildModeVectorCacheKey,
  DEFAULT_BULK_MODE_MAX_BYTES,
  DEFAULT_BULK_MODE_MAX_MODES,
  type BulkModeLoadProgress,
} from "./bulkModeLoader";
import type {
  EigenModeEntry,
  EigenModeSortKey,
  StiffnessDisplayUnit,
} from "./eigensolveModel";

export interface NativeEigenModesLoadState {
  readonly sourceId: string | null;
  readonly publicationKey?: string | null;
  readonly status: "idle" | "loading" | "ready" | "error";
  readonly modes: readonly EigenModeEntry[];
  readonly error: string | null;
}

export const INITIAL_NATIVE_EIGEN_MODES_STATE: NativeEigenModesLoadState = Object.freeze({
  sourceId: null,
  publicationKey: null,
  status: "idle",
  modes: [],
  error: null,
});

export interface OwnedBulkModeLoadProgress extends BulkModeLoadProgress {
  readonly ownerScopeKey: string | null;
  readonly transferId: number;
}

export interface EigensolveWindowDiagnosticsState {
  readonly sourceKey: string | null;
  readonly completeness: ModalWindowCompletenessInfo | null;
}

export const INITIAL_WINDOW_DIAGNOSTICS_STATE: EigensolveWindowDiagnosticsState = Object.freeze({
  sourceKey: null,
  completeness: null,
});

export interface EigensolveModuleState {
  readonly sortBy: EigenModeSortKey;
  /** Optional wavevector sample filter (`sampleId` / `sample-${index}`) for multi-`k` Bloch spectra; null = all. */
  readonly kSampleFilter: string | null;
  readonly selectionOwnerKey: string | null;
  readonly selectedModeId: string | null;
  readonly comparePairIds: readonly [string, string] | null;
  readonly stiffnessUnit: StiffnessDisplayUnit;
  /** Decision 2B: default FALSE so missing server stiffness strictly renders `unsupported`. */
  readonly allowClientStiffnessEstimate: boolean;
  readonly material: MagnonicsMaterialParams;
  readonly maxModesCap: number;
  readonly maxBytesCap: number;
  readonly bulkLoadProgress: OwnedBulkModeLoadProgress | null;
  readonly nativeModes: NativeEigenModesLoadState;
  readonly windowDiagnostics: EigensolveWindowDiagnosticsState;
}

export const DEFAULT_EIGENSOLVE_MODULE_STATE: EigensolveModuleState = {
  sortBy: "frequency",
  kSampleFilter: null,
  selectionOwnerKey: null,
  selectedModeId: null,
  comparePairIds: null,
  stiffnessUnit: "GHz",
  allowClientStiffnessEstimate: false,
  material: { ...DEFAULT_PERMALLOY_PARAMS },
  maxModesCap: DEFAULT_BULK_MODE_MAX_MODES,
  maxBytesCap: DEFAULT_BULK_MODE_MAX_BYTES,
  bulkLoadProgress: null,
  nativeModes: INITIAL_NATIVE_EIGEN_MODES_STATE,
  windowDiagnostics: INITIAL_WINDOW_DIAGNOSTICS_STATE,
};

type Listener = () => void;

export class EigensolveModuleStore {
  private state: EigensolveModuleState;
  private readonly initialState: EigensolveModuleState;
  private readonly listeners = new Set<Listener>();
  private activeBulkTransfer: {
    readonly ownerScopeKey: string | null;
    readonly transferId: number;
    readonly controller: AbortController;
  } | null = null;
  private nextBulkTransferId = 0;
  private activeNativeModesFetch: {
    readonly key: string;
    readonly requestId: number;
    readonly controller: AbortController;
  } | null = null;
  private nextNativeModesRequestId = 0;

  constructor(initialPatch?: Partial<EigensolveModuleState>) {
    this.initialState = {
      ...DEFAULT_EIGENSOLVE_MODULE_STATE,
      ...initialPatch,
      material: {
        ...DEFAULT_PERMALLOY_PARAMS,
        ...(initialPatch?.material ?? {}),
      },
    };
    this.state = this.initialState;
  }

  get(): EigensolveModuleState {
    return this.state;
  }

  subscribe(listener: Listener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  reset(): void {
    if (this.activeBulkTransfer && !this.activeBulkTransfer.controller.signal.aborted) {
      this.activeBulkTransfer.controller.abort("Eigensolve store reset");
    }
    this.activeBulkTransfer = null;
    if (
      this.activeNativeModesFetch &&
      !this.activeNativeModesFetch.controller.signal.aborted
    ) {
      this.activeNativeModesFetch.controller.abort("Eigensolve store reset");
    }
    this.activeNativeModesFetch = null;
    this.commit({
      ...this.initialState,
      material: { ...this.initialState.material },
    });
  }

  /**
   * Coordinates native eigenmode spectrum loading across all mounted Eigensolve panels
   * (`LeftPanel`, `CenterWorkspace`, `RightToolPanels`) without React Strict Mode or
   * sibling panel unmount aborts deadlocking `nativeModes.status === "loading"`.
   */
  beginNativeModesFetch(
    fetchKey: string,
    pinnedSourceId: string,
    publicationKey: string | null,
  ): {
    readonly requestId: number;
    readonly controller: AbortController;
  } | null {
    const current = this.state.nativeModes;
    if (
      current.sourceId === pinnedSourceId &&
      (current.publicationKey ?? null) === publicationKey &&
      current.status === "ready"
    ) {
      return null;
    }
    if (
      this.activeNativeModesFetch &&
      this.activeNativeModesFetch.key === fetchKey &&
      !this.activeNativeModesFetch.controller.signal.aborted
    ) {
      return null;
    }
    if (
      this.activeNativeModesFetch &&
      !this.activeNativeModesFetch.controller.signal.aborted
    ) {
      this.activeNativeModesFetch.controller.abort(
        "Superseded by newer Eigensolve spectrum request",
      );
    }
    const requestId = ++this.nextNativeModesRequestId;
    const controller = new AbortController();
    this.activeNativeModesFetch = { key: fetchKey, requestId, controller };
    this.commit({
      ...this.state,
      nativeModes: {
        sourceId: pinnedSourceId,
        publicationKey,
        status: "loading",
        modes: [],
        error: null,
      },
    });
    return { requestId, controller };
  }

  finishNativeModesFetch(
    requestId: number,
    nextState: NativeEigenModesLoadState,
  ): boolean {
    if (this.activeNativeModesFetch?.requestId !== requestId) {
      return false;
    }
    this.activeNativeModesFetch = null;
    this.commit({
      ...this.state,
      nativeModes: nextState,
    });
    return true;
  }

  discardNativeModesFetch(requestId: number): void {
    if (this.activeNativeModesFetch?.requestId !== requestId) {
      return;
    }
    this.activeNativeModesFetch = null;
    if (this.state.nativeModes.status === "loading") {
      this.commit({
        ...this.state,
        nativeModes: INITIAL_NATIVE_EIGEN_MODES_STATE,
      });
    }
  }

  clearNativeModes(): void {
    if (
      this.activeNativeModesFetch &&
      !this.activeNativeModesFetch.controller.signal.aborted
    ) {
      this.activeNativeModesFetch.controller.abort("Eigensolve source cleared");
    }
    this.activeNativeModesFetch = null;
    if (this.state.nativeModes !== INITIAL_NATIVE_EIGEN_MODES_STATE) {
      this.commit({
        ...this.state,
        nativeModes: INITIAL_NATIVE_EIGEN_MODES_STATE,
      });
    }
  }

  patchState(patch: Partial<EigensolveModuleState>): void {
    this.commit({ ...this.state, ...patch });
  }

  startNativeModesLoad(sourceId: string, publicationKey: string | null): void {
    const previous = this.state.nativeModes;
    this.commit({
      ...this.state,
      nativeModes: {
        sourceId,
        publicationKey,
        status: "loading",
        modes: previous.sourceId === sourceId ? previous.modes : [],
        error: null,
      },
    });
  }

  failNativeModesLoad(sourceId: string, publicationKey: string | null, error: string): void {
    const previous = this.state.nativeModes;
    this.commit({
      ...this.state,
      nativeModes: {
        sourceId,
        publicationKey,
        status: "error",
        modes: previous.sourceId === sourceId ? previous.modes : [],
        error,
      },
    });
  }

  startBulkLoadTransfer(ownerScopeKey: string | null): {
    readonly transferId: number;
    readonly controller: AbortController;
  } {
    if (this.activeBulkTransfer && !this.activeBulkTransfer.controller.signal.aborted) {
      this.activeBulkTransfer.controller.abort("Superseded by newer bulk mode transfer");
    }
    const transferId = ++this.nextBulkTransferId;
    const controller = new AbortController();
    this.activeBulkTransfer = { ownerScopeKey, transferId, controller };
    return { transferId, controller };
  }

  reportBulkLoadProgress(
    ownerScopeKey: string | null,
    transferId: number,
    progress: BulkModeLoadProgress,
  ): void {
    const isActiveTransfer = this.activeBulkTransfer?.transferId === transferId;
    const matchesExisting = this.state.bulkLoadProgress?.transferId === transferId;
    if (!isActiveTransfer && !matchesExisting) {
      return;
    }
    this.commit({
      ...this.state,
      bulkLoadProgress: {
        ...progress,
        ownerScopeKey,
        transferId,
      },
    });
  }

  cancelBulkLoadTransfer(ownerScopeKey?: string | null, transferId?: number): boolean {
    const active = this.activeBulkTransfer;
    const activeMatches =
      active !== null &&
      (ownerScopeKey === undefined || active.ownerScopeKey === ownerScopeKey) &&
      (transferId === undefined || active.transferId === transferId);
    if (activeMatches && active) {
      this.activeBulkTransfer = null;
      if (!active.controller.signal.aborted) {
        active.controller.abort("Bulk mode load cancelled");
      }
    }
    const currentProgress = this.state.bulkLoadProgress;
    const progressMatches =
      currentProgress !== null &&
      (ownerScopeKey === undefined || currentProgress.ownerScopeKey === ownerScopeKey) &&
      (transferId === undefined || currentProgress.transferId === transferId);
    if (progressMatches && currentProgress) {
      this.commit({
        ...this.state,
        bulkLoadProgress: {
          ...currentProgress,
          running: false,
          cancelled: true,
        },
      });
    }
    return activeMatches || progressMatches;
  }

  finishBulkLoadTransfer(transferId: number): void {
    if (this.activeBulkTransfer?.transferId === transferId) {
      this.activeBulkTransfer = null;
    }
  }

  bindSelectionOwner(ownerKey: string | null): void {
    const staleTransfer =
      this.activeBulkTransfer !== null && this.activeBulkTransfer.ownerScopeKey !== ownerKey;
    if (staleTransfer && this.activeBulkTransfer) {
      const prior = this.activeBulkTransfer;
      this.activeBulkTransfer = null;
      if (!prior.controller.signal.aborted) {
        prior.controller.abort("Eigensolve workspace switched");
      }
    }
    const staleProgress =
      this.state.bulkLoadProgress !== null &&
      this.state.bulkLoadProgress.ownerScopeKey !== ownerKey;
    if (this.state.selectionOwnerKey === ownerKey && !staleProgress) {
      return;
    }
    this.commit({
      ...this.state,
      selectionOwnerKey: ownerKey,
      ...(this.state.selectionOwnerKey !== ownerKey
        ? { selectedModeId: null, comparePairIds: null, kSampleFilter: null }
        : {}),
      ...(staleProgress ? { bulkLoadProgress: null } : {}),
    });
  }

  setSelectedModeForOwner(ownerKey: string | null, selectedModeId: string | null): void {
    const ownerChanged = this.state.selectionOwnerKey !== ownerKey;
    this.commit({
      ...this.state,
      selectionOwnerKey: ownerKey,
      selectedModeId,
      ...(ownerChanged ? { comparePairIds: null } : {}),
    });
  }

  setComparePairForOwner(
    ownerKey: string | null,
    comparePairIds: readonly [string, string] | null,
  ): void {
    const ownerChanged = this.state.selectionOwnerKey !== ownerKey;
    this.commit({
      ...this.state,
      selectionOwnerKey: ownerKey,
      comparePairIds,
      ...(ownerChanged ? { selectedModeId: null } : {}),
    });
  }

  patchMaterial(patch: Partial<MagnonicsMaterialParams>): void {
    this.commit({
      ...this.state,
      material: { ...this.state.material, ...patch },
    });
  }

  private commit(next: EigensolveModuleState): void {
    this.state = next;
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export function createEigensolveModuleStore(
  initialPatch?: Partial<EigensolveModuleState>,
): EigensolveModuleStore {
  return new EigensolveModuleStore(initialPatch);
}

export const eigensolveModuleStore = new EigensolveModuleStore();

export function useEigensolveSelector<T>(
  selector: (state: EigensolveModuleState) => T,
  store: EigensolveModuleStore = eigensolveModuleStore,
): T {
  const cachedRef = useRef<{ value: T } | null>(null);
  const subscribe = useCallback(
    (onStoreChange: () => void) => store.subscribe(onStoreChange),
    [store],
  );
  const getSnapshot = useCallback(() => {
    const next = selector(store.get());
    if (cachedRef.current && Object.is(cachedRef.current.value, next)) {
      return cachedRef.current.value;
    }
    cachedRef.current = { value: next };
    return next;
  }, [selector, store]);

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

export function resolveBulkLoadProgressForOwner(
  progress: OwnedBulkModeLoadProgress | null,
  ownerKey: string | null,
): OwnedBulkModeLoadProgress | null {
  if (!progress || progress.ownerScopeKey !== ownerKey) {
    return null;
  }
  return progress;
}

export function resolveEigensolveSelectionForOwner(
  state: Pick<EigensolveModuleState, "selectionOwnerKey" | "selectedModeId" | "comparePairIds">,
  ownerKey: string | null,
): {
  readonly selectedModeId: string | null;
  readonly comparePairIds: readonly [string, string] | null;
} {
  if (state.selectionOwnerKey !== ownerKey) {
    return { selectedModeId: null, comparePairIds: null };
  }
  return {
    selectedModeId: state.selectedModeId,
    comparePairIds: state.comparePairIds,
  };
}

/**
 * Resolves the canonical Eigensolve cache/selection key including optional dataset & stage focus,
 * guarding `api.getBaseUrl` safely when test/smoke mocks omit it.
 */
export function resolveEigensolveSourceKeys(input: {
  readonly activeSourceId: string | null;
  readonly api?: Pick<ControlRoomApiTargetLike, "getBaseUrl"> | null;
  readonly activeSessionId: string | null;
  readonly activeSessionScopeKey: string | null;
  readonly focusDatasetId?: string | null;
  readonly focusStageId?: string | null;
  readonly catalogRevision?: number;
}): {
  readonly apiBaseUrl: string | null;
  readonly baseSourceKey: string | null;
  readonly pinnedSourceId: string | null;
  readonly diagSourceKey: string;
} {
  const apiBaseUrl =
    input.api && typeof input.api.getBaseUrl === "function"
      ? input.api.getBaseUrl()
      : null;
  const baseSourceKey = input.activeSourceId
    ? buildModeVectorCacheKey(input.activeSourceId, {
        apiBaseUrl,
        sessionId: input.activeSessionId,
        sessionScopeKey: input.activeSessionScopeKey,
      })
    : null;
  const pinnedSourceId =
    baseSourceKey && (input.focusDatasetId || input.focusStageId)
      ? `${baseSourceKey}::ds=${input.focusDatasetId ?? ""}::st=${input.focusStageId ?? ""}`
      : baseSourceKey;
  const diagSourceKey = `${baseSourceKey ?? "__current_session__"}::r${input.catalogRevision ?? 0}`;
  return { apiBaseUrl, baseSourceKey, pinnedSourceId, diagSourceKey };
}

export function useEigensolveApiScope(api?: ControlRoomApiTargetLike | null): {
  readonly activeSessionId: string | null;
  readonly activeSessionScopeKey: string | null;
} {
  const activeSessionId = useSyncExternalStore(
    useCallback(
      (cb) =>
        api?.subscribeActiveSessionId
          ? api.subscribeActiveSessionId(() => cb())
          : () => {},
      [api],
    ),
    useCallback(() => api?.getActiveSessionId?.() ?? null, [api]),
    useCallback(() => null, []),
  );
  const activeSessionScopeKey = useSyncExternalStore(
    useCallback(
      (cb) =>
        api?.subscribeSessionScope
          ? api.subscribeSessionScope(() => cb())
          : () => {},
      [api],
    ),
    useCallback(() => api?.getSessionScopeKey?.() ?? null, [api]),
    useCallback(() => null, []),
  );
  return { activeSessionId, activeSessionScopeKey };
}
