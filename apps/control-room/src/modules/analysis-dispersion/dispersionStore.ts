"use client";

import { useCallback, useRef, useSyncExternalStore } from "react";

import type { DispersionPathKind } from "@/shared/domain/analysis/magnonicsPhysics";
import {
  DEFAULT_DISPERSION_MATERIAL,
  type DispersionMaterialConfig,
  type DispersionSelectedPoint,
  type DispersionUiRegime,
} from "./dispersionModel";

export interface DispersionModuleState {
  readonly uiRegime: DispersionUiRegime;
  readonly material: DispersionMaterialConfig;
  readonly showPssw: boolean;
  readonly showBaseIfcs: boolean;
  readonly showVgArrows: boolean;
  readonly showCaustics: boolean;
  readonly showDmiGhost: boolean;
  readonly f0GHz: number | null;
  readonly pathKind: DispersionPathKind;
  readonly angleDeg: number;
  readonly azimuthDeg: number;
  readonly elevationDeg: number;
  readonly zoom: number;
  readonly selectedPoint: DispersionSelectedPoint | null;
}

export const DEFAULT_DISPERSION_MODULE_STATE: DispersionModuleState = {
  uiRegime: "dipolar_de_bv",
  material: { ...DEFAULT_DISPERSION_MATERIAL },
  showPssw: false,
  showBaseIfcs: true,
  showVgArrows: true,
  showCaustics: true,
  showDmiGhost: true,
  f0GHz: null,
  pathKind: "de",
  angleDeg: 45,
  azimuthDeg: -38,
  elevationDeg: 28,
  zoom: 1.0,
  selectedPoint: null,
};

type Listener = () => void;

export class DispersionModuleStore {
  private state: DispersionModuleState;
  private readonly initialState: DispersionModuleState;
  private readonly listeners = new Set<Listener>();

  constructor(initialPatch?: Partial<DispersionModuleState>) {
    this.initialState = {
      ...DEFAULT_DISPERSION_MODULE_STATE,
      ...initialPatch,
      material: {
        ...DEFAULT_DISPERSION_MATERIAL,
        ...(initialPatch?.material ?? {}),
      },
    };
    this.state = this.initialState;
  }

  get(): DispersionModuleState {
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

  setUiRegime(uiRegime: DispersionUiRegime): void {
    if (this.state.uiRegime === uiRegime) return;
    const theta = uiRegime === "oop_fvmsw" ? 90 : this.state.material.theta_H_deg >= 75 ? 0 : this.state.material.theta_H_deg;
    this.commit({
      ...this.state,
      uiRegime,
      f0GHz: null,
      selectedPoint: null,
      material: { ...this.state.material, theta_H_deg: theta },
    });
  }

  patchMaterial(patch: Partial<DispersionMaterialConfig>): void {
    const nextMaterial: DispersionMaterialConfig = {
      ...this.state.material,
      ...patch,
    };
    const nextRegime =
      patch.theta_H_deg != null && patch.theta_H_deg >= 75
        ? "oop_fvmsw"
        : patch.theta_H_deg != null && patch.theta_H_deg < 75 && this.state.uiRegime === "oop_fvmsw"
          ? "dipolar_de_bv"
          : this.state.uiRegime;
    this.commit({
      ...this.state,
      uiRegime: nextRegime,
      material: nextMaterial,
    });
  }

  patchState(patch: Partial<DispersionModuleState>): void {
    this.commit({ ...this.state, ...patch });
  }

  setSelectedPoint(selectedPoint: DispersionSelectedPoint | null): void {
    this.commit({ ...this.state, selectedPoint });
  }

  private commit(next: DispersionModuleState): void {
    this.state = next;
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export function createDispersionModuleStore(
  initialPatch?: Partial<DispersionModuleState>,
): DispersionModuleStore {
  return new DispersionModuleStore(initialPatch);
}

export const dispersionModuleStore = new DispersionModuleStore();

export function useDispersionSelector<T>(
  selector: (state: DispersionModuleState) => T,
  store: DispersionModuleStore = dispersionModuleStore,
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
