"use client";

import { useCallback, useRef, useSyncExternalStore } from "react";

import {
  DEFAULT_PERMALLOY_PARAMS,
  type MagnonicsMaterialParams,
} from "@/shared/domain/analysis/magnonicsPhysics";
import {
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
  readonly status: "idle" | "loading" | "ready" | "error";
  readonly modes: readonly EigenModeEntry[];
  readonly error: string | null;
}

export const INITIAL_NATIVE_EIGEN_MODES_STATE: NativeEigenModesLoadState = Object.freeze({
  sourceId: null,
  status: "idle",
  modes: [],
  error: null,
});

export interface EigensolveModuleState {
  readonly sortBy: EigenModeSortKey;
  readonly selectedModeId: string | null;
  readonly comparePairIds: readonly [string, string] | null;
  readonly stiffnessUnit: StiffnessDisplayUnit;
  /** Decision 2B: default FALSE so missing server stiffness strictly renders `unsupported`. */
  readonly allowClientStiffnessEstimate: boolean;
  readonly material: MagnonicsMaterialParams;
  readonly maxModesCap: number;
  readonly maxBytesCap: number;
  readonly bulkLoadProgress: BulkModeLoadProgress | null;
  readonly nativeModes: NativeEigenModesLoadState;
}

export const DEFAULT_EIGENSOLVE_MODULE_STATE: EigensolveModuleState = {
  sortBy: "frequency",
  selectedModeId: null,
  comparePairIds: null,
  stiffnessUnit: "GHz",
  allowClientStiffnessEstimate: false,
  material: { ...DEFAULT_PERMALLOY_PARAMS },
  maxModesCap: DEFAULT_BULK_MODE_MAX_MODES,
  maxBytesCap: DEFAULT_BULK_MODE_MAX_BYTES,
  bulkLoadProgress: null,
  nativeModes: INITIAL_NATIVE_EIGEN_MODES_STATE,
};

type Listener = () => void;

export class EigensolveModuleStore {
  private state: EigensolveModuleState;
  private readonly initialState: EigensolveModuleState;
  private readonly listeners = new Set<Listener>();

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
    this.commit({
      ...this.initialState,
      material: { ...this.initialState.material },
    });
  }

  patchState(patch: Partial<EigensolveModuleState>): void {
    this.commit({ ...this.state, ...patch });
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
