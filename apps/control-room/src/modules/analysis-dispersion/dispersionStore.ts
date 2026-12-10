"use client";

import { useCallback, useRef, useSyncExternalStore } from "react";

import type { ModalWindowCompletenessInfo } from "@/modules/inspector/public";
import type { PlotExportMode } from "@/shared/export-3d";
import type {
  BlochDispersionModePoint,
  NativeBlochDispersionPayload,
} from "@/shared/domain/analysis/blochDispersionLoader";
import type { WavevectorAxisLabel } from "@/shared/domain/analysis/eigenWavevector";
import type {
  DispersionModelId,
  DispersionPathKind,
  SafBilayerParams,
} from "@/shared/domain/analysis/magnonicsPhysics";
import {
  DEFAULT_DISPERSION_MATERIAL,
  DISPERSION_MATERIAL_PRESETS,
  type DispersionMaterialConfig,
  type DispersionMaterialPresetId,
  type DispersionSelectedPoint,
  type DispersionUiRegime,
  type NativeEigenFourierSpectrumPayload,
} from "./dispersionModel";

export type FourierColormapId =
  | "inferno"
  | "magma"
  | "viridis"
  | "plasma"
  | "cividis"
  | "turbo";

export interface DispersionWindowDiagnosticsState {
  readonly sourceKey: string | null;
  readonly completeness: ModalWindowCompletenessInfo | null;
}

export const INITIAL_DISPERSION_WINDOW_DIAGNOSTICS_STATE: DispersionWindowDiagnosticsState =
  Object.freeze({
    sourceKey: null,
    completeness: null,
  });

export interface SelectedFourierMode {
  readonly modeIndex: number;
  readonly modeId?: string;
  readonly frequencyGHz: number;
  readonly kCoordRadPerUm: number;
  readonly peakIntensity: number;
  readonly runId?: string;
  readonly generationId?: string;
  readonly stageId?: string;
  readonly fieldAvailable?: boolean;
  readonly phaseAlignmentRad?: number;
  readonly requestedKRadPerM?: readonly [number, number, number];
  readonly samplingMode?: "exact_grid_sample" | "nearest_grid_sample" | "exact_from_mode_fields";
  readonly axisLabel?: WavevectorAxisLabel;
  readonly kVectorRadPerM?: readonly [number, number, number];
  /** Opposite-sign twin peak `-k` (rad/μm) when this `k=0` standing mode has symmetric `±k` spectral weight. */
  readonly mirrorKCoordRadPerUm?: number | null;
  readonly mirrorKVectorRadPerM?: readonly [number, number, number] | null;
  /** True when the mode is a symmetric `k=0` standing wave with strong `±k` twin peaks. */
  readonly isSymmetricStandingWave?: boolean;
}

export interface DispersionExportDialogState {
  readonly target: "3d" | "ifc-2d";
  readonly mode: PlotExportMode;
}

export interface DispersionModuleState {
  readonly uiRegime: DispersionUiRegime;
  readonly material: DispersionMaterialConfig;
  readonly showPssw: boolean;
  readonly showKittelFmr: boolean;
  readonly showBvReference: boolean;
  readonly showTransverseSubbands: boolean;
  readonly ridgeSnrThresholdDb: number | null;
  readonly suppressRidgeCutoffArtifacts: boolean;
  readonly userEditedMaterial: boolean;
  readonly syncedStudySummary: string | null;
  readonly showBaseIfcs: boolean;
  readonly showSimulationPoints3D: boolean;
  readonly fitSimulationPoints3D: boolean;
  readonly showCutHeatmap: boolean;
  readonly showCutPoints: boolean;
  readonly showCutLines: boolean;
  readonly showIfcHeatmap: boolean;
  readonly showIfcContours: boolean;
  readonly showVgArrows: boolean;
  readonly showSignedVg: boolean;
  readonly showCaustics: boolean;
  readonly showDmiGhost: boolean;
  readonly f0GHz: number | null;
  readonly pathKind: DispersionPathKind;
  readonly angleDeg: number;
  readonly azimuthDeg: number;
  readonly elevationDeg: number;
  readonly zoom: number;
  readonly selectedPoint: DispersionSelectedPoint | null;
  readonly exportDialog: DispersionExportDialogState | null;
  readonly nativeFourierSpectrum: NativeEigenFourierSpectrumPayload | null;
  readonly nativeSourceKey: string | null;
  readonly nativeBlochDispersion: NativeBlochDispersionPayload | null;
  readonly selectedBlochMode: BlochDispersionModePoint | null;
  readonly windowDiagnostics: DispersionWindowDiagnosticsState;
  // Interactive Fourier I(k, f) plot & colorbar controls (shared by plot card + right inspector)
  readonly fourierScale: "log" | "linear";
  readonly fourierKernel: "gaussian" | "lorentzian";
  readonly fourierComponent: string;
  readonly fourierBroadeningGHz: number;
  readonly fourierFreqBins: 200 | 400 | 600 | 900;
  readonly fourierColormap: FourierColormapId;
  readonly fourierDbMin: number;
  readonly fourierDbMax: number;
  readonly fourierLinearMin: number;
  readonly fourierLinearMax: number;
  readonly fourierShowColorbar: boolean;
  readonly fourierKMinRadPerUm: number | null;
  readonly fourierKMaxRadPerUm: number | null;
  readonly fourierFMinGHz: number | null;
  readonly fourierFMaxGHz: number | null;
  readonly fourierShowHeatmap: boolean;
  readonly fourierShowPeaks: boolean;
  readonly fourierShowGrid: boolean;
  readonly fourierShowK0Line: boolean;
  readonly selectedFourierMode: SelectedFourierMode | null;
}

export const DEFAULT_DISPERSION_MODULE_STATE: DispersionModuleState = {
  uiRegime: "dipolar_de_bv",
  material: {
    ...DEFAULT_DISPERSION_MATERIAL,
    saf: { ...DEFAULT_DISPERSION_MATERIAL.saf },
  },
  showPssw: false,
  showKittelFmr: true,
  showBvReference: false,
  showTransverseSubbands: true,
  ridgeSnrThresholdDb: -30,
  suppressRidgeCutoffArtifacts: true,
  userEditedMaterial: false,
  syncedStudySummary: null,
  showBaseIfcs: true,
  showSimulationPoints3D: true,
  fitSimulationPoints3D: true,
  showCutHeatmap: true,
  showCutPoints: true,
  showCutLines: true,
  showIfcHeatmap: true,
  showIfcContours: true,
  showVgArrows: true,
  showSignedVg: true,
  showCaustics: true,
  showDmiGhost: true,
  f0GHz: null,
  pathKind: "de",
  angleDeg: 45,
  azimuthDeg: -38,
  elevationDeg: 28,
  zoom: 1.0,
  selectedPoint: null,
  exportDialog: null,
  nativeFourierSpectrum: null,
  nativeSourceKey: null,
  nativeBlochDispersion: null,
  selectedBlochMode: null,
  fourierScale: "log",
  fourierKernel: "gaussian",
  fourierComponent: "total",
  fourierBroadeningGHz: 0.015,
  fourierFreqBins: 600,
  fourierColormap: "inferno",
  fourierDbMin: -35,
  fourierDbMax: 0,
  fourierLinearMin: 0,
  fourierLinearMax: 1,
  fourierShowColorbar: true,
  fourierKMinRadPerUm: null,
  fourierKMaxRadPerUm: null,
  fourierFMinGHz: null,
  fourierFMaxGHz: null,
  fourierShowHeatmap: true,
  fourierShowPeaks: true,
  fourierShowGrid: true,
  fourierShowK0Line: true,
  selectedFourierMode: null,
  windowDiagnostics: INITIAL_DISPERSION_WINDOW_DIAGNOSTICS_STATE,
};

type Listener = () => void;

export class DispersionModuleStore {
  private state: DispersionModuleState;
  private readonly initialState: DispersionModuleState;
  private readonly listeners = new Set<Listener>();
  private activeSpectrumFetch: {
    readonly key: string;
    readonly requestId: number;
    readonly controller: AbortController;
  } | null = null;
  private syncedSpectrumKey: string | null = null;
  private nextSpectrumRequestId = 0;

  constructor(initialPatch?: Partial<DispersionModuleState>) {
    const mergedMaterial: DispersionMaterialConfig = {
      ...DEFAULT_DISPERSION_MATERIAL,
      ...(initialPatch?.material ?? {}),
      saf: {
        ...DEFAULT_DISPERSION_MATERIAL.saf,
        ...(initialPatch?.material?.saf ?? {}),
      },
    };
    this.initialState = {
      ...DEFAULT_DISPERSION_MODULE_STATE,
      ...initialPatch,
      material: mergedMaterial,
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
    if (
      this.activeSpectrumFetch &&
      !this.activeSpectrumFetch.controller.signal.aborted
    ) {
      this.activeSpectrumFetch.controller.abort("Dispersion store reset");
    }
    this.activeSpectrumFetch = null;
    this.syncedSpectrumKey = null;
    this.commit({
      ...this.initialState,
      material: {
        ...this.initialState.material,
        saf: { ...this.initialState.material.saf },
      },
    });
  }

  /**
   * Coordinates native Fourier spectrum loading across `DispersionLeftPanel` and
   * `DispersionCenterWorkspace` so sibling panel unmounts or React Strict Mode
   * double-effects never abort an active load and strand the workspace on the
   * analytic fallback model.
   */
  beginFourierSpectrumFetch(
    sourceKey: string,
  ): {
    readonly requestId: number;
    readonly controller: AbortController;
  } | null {
    if (
      this.syncedSpectrumKey === sourceKey &&
      (this.state.nativeFourierSpectrum !== null ||
        this.state.nativeBlochDispersion !== null)
    ) {
      return null;
    }
    if (
      this.activeSpectrumFetch &&
      this.activeSpectrumFetch.key === sourceKey &&
      !this.activeSpectrumFetch.controller.signal.aborted
    ) {
      return null;
    }
    if (
      this.activeSpectrumFetch &&
      !this.activeSpectrumFetch.controller.signal.aborted
    ) {
      this.activeSpectrumFetch.controller.abort(
        "Superseded by newer Dispersion Fourier spectrum request",
      );
    }
    const requestId = ++this.nextSpectrumRequestId;
    const controller = new AbortController();
    this.activeSpectrumFetch = { key: sourceKey, requestId, controller };
    return { requestId, controller };
  }

  finishFourierSpectrumFetch(
    requestId: number,
    sourceKey: string,
    payload: NativeEigenFourierSpectrumPayload | null,
    succeeded: boolean,
    blochPayload?: NativeBlochDispersionPayload | null,
  ): boolean {
    if (this.activeSpectrumFetch?.requestId !== requestId || this.activeSpectrumFetch.key !== sourceKey) {
      return false;
    }
    this.activeSpectrumFetch = null;
    this.syncedSpectrumKey = succeeded ? sourceKey : null;
    this.setNativeFourierSpectrum(payload);
    if (blochPayload !== undefined) {
      this.setNativeBlochDispersion(blochPayload);
    }
    return true;
  }

  discardFourierSpectrumFetch(requestId: number): void {
    if (this.activeSpectrumFetch?.requestId !== requestId) {
      return;
    }
    this.activeSpectrumFetch = null;
  }

  clearFourierSpectrumSync(): void {
    if (
      this.activeSpectrumFetch &&
      !this.activeSpectrumFetch.controller.signal.aborted
    ) {
      this.activeSpectrumFetch.controller.abort("Dispersion API cleared");
    }
    this.activeSpectrumFetch = null;
    this.syncedSpectrumKey = null;
    this.setNativeFourierSpectrum(null);
    this.setNativeBlochDispersion(null);
  }

  setNativeSourceKey(sourceKey: string | null): void {
    if (this.state.nativeSourceKey === sourceKey) return;
    this.commit({
      ...this.state,
      nativeSourceKey: sourceKey,
      nativeFourierSpectrum: null,
      nativeBlochDispersion: null,
      selectedPoint: null,
      f0GHz: null,
      selectedFourierMode: null,
      selectedBlochMode: null,
      fourierKMinRadPerUm: null,
      fourierKMaxRadPerUm: null,
      fourierFMinGHz: null,
      fourierFMaxGHz: null,
    });
  }

  setNativeFourierSpectrum(payload: NativeEigenFourierSpectrumPayload | null): void {
    const previous = this.state.nativeFourierSpectrum;
    if (previous === payload) return;
    if (payload?.artifactRevision && payload.artifactRevision === previous?.artifactRevision &&
        payload.generationId === previous?.generationId) return;
    const samePublication = payload !== null && previous !== null &&
      payload.runId === previous.runId && payload.generationId === previous.generationId;
    const selected = this.state.selectedFourierMode;
    const selectedStillPresent = samePublication && selected !== null && payload.modes.some(
      (mode) => mode.modeIndex === selected.modeIndex &&
        (selected.modeId === undefined || mode.modeId === selected.modeId) &&
        Math.abs(mode.frequencyGHz - selected.frequencyGHz) <= 1e-8,
    );
    this.commit({
      ...this.state,
      nativeFourierSpectrum: payload,
      selectedFourierMode: selectedStillPresent ? selected : null,
      ...(!samePublication ? {
        fourierKMinRadPerUm: null,
        fourierKMaxRadPerUm: null,
        fourierFMinGHz: null,
        fourierFMaxGHz: null,
      } : {}),
    });
  }

  setNativeBlochDispersion(payload: NativeBlochDispersionPayload | null): void {
    if (this.state.nativeBlochDispersion === payload) return;
    this.commit({
      ...this.state,
      nativeBlochDispersion: payload,
      selectedBlochMode: payload?.modes.find(
        (mode) => mode.id === this.state.selectedBlochMode?.id &&
          mode.runId === this.state.selectedBlochMode.runId &&
          mode.stageId === this.state.selectedBlochMode.stageId,
      ) ?? null,
    });
  }

  setSelectedBlochMode(mode: BlochDispersionModePoint | null): void {
    if (this.state.selectedBlochMode?.id === mode?.id) return;
    this.commit({
      ...this.state,
      selectedBlochMode: mode,
    });
  }

  setSelectedFourierMode(mode: SelectedFourierMode | null): void {
    const prev = this.state.selectedFourierMode;
    if (
      prev?.modeIndex === mode?.modeIndex &&
      prev?.frequencyGHz === mode?.frequencyGHz &&
      prev?.kCoordRadPerUm === mode?.kCoordRadPerUm
    ) {
      return;
    }
    this.commit({
      ...this.state,
      selectedFourierMode: mode,
    });
  }

  resetFourierPlotRanges(): void {
    this.commit({
      ...this.state,
      fourierKMinRadPerUm: null,
      fourierKMaxRadPerUm: null,
      fourierFMinGHz: null,
      fourierFMaxGHz: null,
    });
  }

  resetFourierColorRange(): void {
    this.commit({
      ...this.state,
      fourierDbMin: -35,
      fourierDbMax: 0,
      fourierLinearMin: 0,
      fourierLinearMax: 1,
    });
  }

  setModel(model: DispersionModelId): void {
    if (this.state.material.model === model) return;
    const nextShowPssw =
      model === "ks_matrix" || model === "saf_bilayer" ? true : this.state.showPssw;
    const nextRegime =
      model === "saf_bilayer" && this.state.uiRegime === "oop_fvmsw"
        ? "dipolar_de_bv"
        : this.state.uiRegime;
    this.commit({
      ...this.state,
      uiRegime: nextRegime,
      showPssw: nextShowPssw,
      userEditedMaterial: true,
      syncedStudySummary: null,
      f0GHz: null,
      selectedPoint: null,
      material: {
        ...this.state.material,
        model,
        theta_H_deg: model === "saf_bilayer" ? 0 : this.state.material.theta_H_deg,
      },
    });
  }

  applyPreset(presetId: DispersionMaterialPresetId): void {
    const preset = DISPERSION_MATERIAL_PRESETS.find((p) => p.id === presetId);
    if (!preset) return;
    const nextMaterial: DispersionMaterialConfig = {
      ...this.state.material,
      ...preset.patch,
      saf: {
        ...this.state.material.saf,
        ...(preset.patch.saf ?? {}),
      },
    };
    const nextRegime =
      nextMaterial.model === "saf_bilayer" && this.state.uiRegime === "oop_fvmsw"
        ? "dipolar_de_bv"
        : this.state.uiRegime;
    this.commit({
      ...this.state,
      uiRegime: nextRegime,
      showPssw: nextMaterial.model === "saf_bilayer" ? true : this.state.showPssw,
      userEditedMaterial: true,
      syncedStudySummary: null,
      f0GHz: null,
      selectedPoint: null,
      material: nextMaterial,
    });
  }

  setUiRegime(uiRegime: DispersionUiRegime): void {
    if (this.state.uiRegime === uiRegime) return;
    // SAF bilayer analytical dispersion is strictly in-plane antiparallel; do not enter OOP FVMSW.
    if (this.state.material.model === "saf_bilayer" && uiRegime === "oop_fvmsw") return;
    const theta =
      uiRegime === "oop_fvmsw"
        ? 90
        : this.state.material.theta_H_deg >= 89.5
          ? 0
          : this.state.material.theta_H_deg;
    this.commit({
      ...this.state,
      uiRegime,
      f0GHz: null,
      selectedPoint: null,
      material: { ...this.state.material, theta_H_deg: theta },
    });
  }

  patchMaterial(patch: Partial<DispersionMaterialConfig>): void {
    const nextModel = patch.model ?? this.state.material.model;
    const nextMaterial: DispersionMaterialConfig = {
      ...this.state.material,
      ...patch,
      theta_H_deg:
        nextModel === "saf_bilayer"
          ? 0
          : (patch.theta_H_deg ?? this.state.material.theta_H_deg),
      saf: {
        ...this.state.material.saf,
        ...(patch.saf ?? {}),
      },
    };
    const nextRegime =
      nextModel === "saf_bilayer"
        ? this.state.uiRegime === "oop_fvmsw"
          ? "dipolar_de_bv"
          : this.state.uiRegime
        : patch.theta_H_deg != null && patch.theta_H_deg >= 89.5
          ? "oop_fvmsw"
          : patch.theta_H_deg != null &&
              patch.theta_H_deg < 89.5 &&
              this.state.uiRegime === "oop_fvmsw"
            ? "dipolar_de_bv"
            : this.state.uiRegime;
    this.commit({
      ...this.state,
      uiRegime: nextRegime,
      userEditedMaterial: true,
      syncedStudySummary: null,
      material: nextMaterial,
    });
  }

  syncMaterialFromStudy(
    patch: Partial<DispersionMaterialConfig>,
    summary: string,
    force = false,
  ): boolean {
    if (!force && this.state.userEditedMaterial) {
      return false;
    }
    const nextModel = patch.model ?? this.state.material.model;
    const nextMaterial: DispersionMaterialConfig = {
      ...this.state.material,
      ...patch,
      theta_H_deg:
        nextModel === "saf_bilayer"
          ? 0
          : (patch.theta_H_deg ?? this.state.material.theta_H_deg),
      saf: {
        ...this.state.material.saf,
        ...(patch.saf ?? {}),
      },
    };
    const nextRegime =
      nextModel === "saf_bilayer"
        ? this.state.uiRegime === "oop_fvmsw"
          ? "dipolar_de_bv"
          : this.state.uiRegime
        : nextMaterial.theta_H_deg >= 89.5
          ? "oop_fvmsw"
          : this.state.uiRegime === "oop_fvmsw"
            ? "dipolar_de_bv"
            : this.state.uiRegime;
    this.commit({
      ...this.state,
      uiRegime: nextRegime,
      userEditedMaterial: false,
      syncedStudySummary: summary,
      f0GHz: null,
      material: nextMaterial,
    });
    return true;
  }

  resetSyncedMaterial(): void {
    if (this.state.syncedStudySummary === null || this.state.userEditedMaterial) return;
    this.commit({
      ...this.state,
      syncedStudySummary: null,
      material: DEFAULT_DISPERSION_MODULE_STATE.material,
      uiRegime: DEFAULT_DISPERSION_MODULE_STATE.uiRegime,
    });
  }

  patchSaf(patch: Partial<SafBilayerParams>): void {
    this.commit({
      ...this.state,
      f0GHz: null,
      userEditedMaterial: true,
      syncedStudySummary: null,
      material: {
        ...this.state.material,
        saf: {
          ...this.state.material.saf,
          ...patch,
        },
      },
    });
  }

  patchState(patch: Partial<DispersionModuleState>): void {
    this.commit({ ...this.state, ...patch });
  }

  setSelectedPoint(selectedPoint: DispersionSelectedPoint | null): void {
    this.commit({ ...this.state, selectedPoint });
  }

  openExportDialog(target: "3d" | "ifc-2d", mode: PlotExportMode): void {
    this.commit({ ...this.state, exportDialog: { target, mode } });
  }

  closeExportDialog(): void {
    if (this.state.exportDialog === null) return;
    this.commit({ ...this.state, exportDialog: null });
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
