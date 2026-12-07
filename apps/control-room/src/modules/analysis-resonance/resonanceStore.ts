"use client";

import { useCallback, useRef, useSyncExternalStore } from "react";

import type {
  AntennaCouplingModeInput,
  ResonanceFitModel,
  VirtualAntennaConfig,
  VirtualAntennaPreset,
} from "@/shared/domain/analysis/spectroscopyFitting";
import {
  DEFAULT_RESONANCE_MATERIAL,
  type FieldMapDisplayMode,
  type GilbertLinewidthAxisMode,
  type ResonanceMaterialConfig,
} from "./resonanceModel";

export interface ResonanceModuleState {
  readonly material: ResonanceMaterialConfig;
  readonly antennaPreset: VirtualAntennaPreset;
  readonly antennaConfig: VirtualAntennaConfig;
  readonly useAntennaReweighting: boolean;
  readonly showChiImag: boolean;
  readonly showChiReal: boolean;
  readonly showPowerAbs: boolean;
  readonly showPhase: boolean;
  readonly showFitOverlay: boolean;
  readonly showResiduals: boolean;
  readonly fitModel: ResonanceFitModel;
  readonly fitChannel: "chi_imag" | "power_abs";
  readonly cursorWindowGHz: readonly [number, number] | null;
  readonly fieldMapMode: FieldMapDisplayMode;
  readonly linewidthAxis: GilbertLinewidthAxisMode;
  readonly selectedFieldT: number | null;
  readonly selectedParamDisplay: number | null;
  readonly selectedFreqGHz: number | null;
  readonly nativeEigenModes: {
    readonly sourceId: string | null;
    readonly modes: readonly AntennaCouplingModeInput[];
  };
  readonly nativeResponseSweep: {
    readonly sourceId: string | null;
    readonly payload: unknown | null;
  };
}

export const DEFAULT_RESONANCE_MODULE_STATE: ResonanceModuleState = {
  material: { ...DEFAULT_RESONANCE_MATERIAL },
  antennaPreset: "uniform",
  antennaConfig: {
    polarization: "x",
    signalWidthUm: 2.0,
    gapUm: 1.0,
    standoffUm: 0.25,
    spotDiameterUm: 0.3,
  },
  useAntennaReweighting: false,
  showChiImag: true,
  showChiReal: true,
  showPowerAbs: false,
  showPhase: false,
  showFitOverlay: true,
  showResiduals: false,
  fitModel: "lorentzian",
  fitChannel: "chi_imag",
  cursorWindowGHz: null,
  fieldMapMode: "power",
  linewidthAxis: "freq_ghz",
  selectedFieldT: null,
  selectedParamDisplay: null,
  selectedFreqGHz: null,
  nativeEigenModes: { sourceId: null, modes: [] },
  nativeResponseSweep: { sourceId: null, payload: null },
};

type Listener = () => void;

export class ResonanceModuleStore {
  private state: ResonanceModuleState;
  private readonly initialState: ResonanceModuleState;
  private readonly listeners = new Set<Listener>();

  constructor(initialPatch?: Partial<ResonanceModuleState>) {
    this.initialState = {
      ...DEFAULT_RESONANCE_MODULE_STATE,
      ...initialPatch,
      material: {
        ...DEFAULT_RESONANCE_MATERIAL,
        ...(initialPatch?.material ?? {}),
      },
      antennaConfig: {
        ...DEFAULT_RESONANCE_MODULE_STATE.antennaConfig,
        ...(initialPatch?.antennaConfig ?? {}),
      },
    };
    this.state = this.initialState;
  }

  get(): ResonanceModuleState {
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
      antennaConfig: { ...this.initialState.antennaConfig },
    });
  }

  patchMaterial(patch: Partial<ResonanceMaterialConfig>): void {
    this.commit({
      ...this.state,
      material: { ...this.state.material, ...patch },
    });
  }

  patchAntennaConfig(patch: Partial<VirtualAntennaConfig>): void {
    this.commit({
      ...this.state,
      antennaConfig: { ...this.state.antennaConfig, ...patch },
    });
  }

  setAntennaPreset(antennaPreset: VirtualAntennaPreset): void {
    this.commit({
      ...this.state,
      antennaPreset,
      useAntennaReweighting: true,
    });
  }

  patchState(patch: Partial<ResonanceModuleState>): void {
    this.commit({ ...this.state, ...patch });
  }

  clearTransientSelection(): void {
    if (
      this.state.selectedFieldT === null &&
      this.state.selectedParamDisplay === null &&
      this.state.selectedFreqGHz === null &&
      this.state.cursorWindowGHz === null
    ) {
      return;
    }
    this.commit({
      ...this.state,
      selectedFieldT: null,
      selectedParamDisplay: null,
      selectedFreqGHz: null,
      cursorWindowGHz: null,
    });
  }

  private commit(next: ResonanceModuleState): void {
    this.state = next;
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export function createResonanceModuleStore(
  initialPatch?: Partial<ResonanceModuleState>,
): ResonanceModuleStore {
  return new ResonanceModuleStore(initialPatch);
}

export const resonanceModuleStore = new ResonanceModuleStore();

export function useResonanceSelector<T>(
  selector: (state: ResonanceModuleState) => T,
  store: ResonanceModuleStore = resonanceModuleStore,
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
