"use client";

import { useSyncExternalStore } from "react";

import {
  PLANAR_CONTOUR_LEVELS_DEFAULT,
  clampContourLevels,
  type PlanarAspectMode,
  type PlanarRasterSmoothingMode,
} from "@/kernel/visualization/planarSectionModel";

export interface PlanarMeshTruncationInfo {
  cap: number;
  segmentCount: number;
}

export interface PlanarDisplayOptionsSnapshot {
  activeLayerId: string | null;
  aspectMode: PlanarAspectMode;
  contourLevels: number;
  rasterSmoothing: PlanarRasterSmoothingMode;
}

interface FieldMapDisplayInternalState {
  options: PlanarDisplayOptionsSnapshot;
  profileCursorFraction: number | null;
  meshTruncated: PlanarMeshTruncationInfo | null;
}

const INITIAL_OPTIONS: PlanarDisplayOptionsSnapshot = Object.freeze({
  activeLayerId: null,
  aspectMode: "1:1",
  contourLevels: PLANAR_CONTOUR_LEVELS_DEFAULT,
  rasterSmoothing: "auto",
});

const INITIAL_STATE: FieldMapDisplayInternalState = {
  meshTruncated: null,
  options: INITIAL_OPTIONS,
  profileCursorFraction: null,
};

let state: FieldMapDisplayInternalState = INITIAL_STATE;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of listeners) listener();
}

function updateOptions(patch: Partial<PlanarDisplayOptionsSnapshot>): void {
  const next: PlanarDisplayOptionsSnapshot = {
    activeLayerId: patch.activeLayerId !== undefined ? patch.activeLayerId : state.options.activeLayerId,
    aspectMode: patch.aspectMode ?? state.options.aspectMode,
    contourLevels: patch.contourLevels !== undefined
      ? clampContourLevels(patch.contourLevels)
      : state.options.contourLevels,
    rasterSmoothing: patch.rasterSmoothing ?? state.options.rasterSmoothing,
  };
  if (
    next.activeLayerId === state.options.activeLayerId &&
    next.aspectMode === state.options.aspectMode &&
    next.contourLevels === state.options.contourLevels &&
    next.rasterSmoothing === state.options.rasterSmoothing
  ) {
    return;
  }
  state = { ...state, options: Object.freeze(next) };
  notify();
}

/**
 * Client-only 2D viewport presentation options (aspect exaggeration, raster
 * smoothing, multi-level iso-contour count, active overlay selection, profile
 * hover sync, and FEM mesh truncation alert). Shared cleanly between the 2D
 * Field Map HUD and the 2D Inspector via `modules/field-map/public.ts`.
 */
export const fieldMapDisplayStore = {
  getSnapshot: (): PlanarDisplayOptionsSnapshot => state.options,
  getServerSnapshot: (): PlanarDisplayOptionsSnapshot => INITIAL_OPTIONS,
  getProfileCursorFraction: (): number | null => state.profileCursorFraction,
  getMeshTruncated: (): PlanarMeshTruncationInfo | null => state.meshTruncated,
  subscribe: (listener: () => void): (() => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  setAspectMode: (aspectMode: PlanarAspectMode): void => {
    updateOptions({ aspectMode });
  },
  setRasterSmoothing: (rasterSmoothing: PlanarRasterSmoothingMode): void => {
    updateOptions({ rasterSmoothing });
  },
  setContourLevels: (contourLevels: number): void => {
    updateOptions({ contourLevels });
  },
  setActiveLayerId: (activeLayerId: string | null): void => {
    updateOptions({ activeLayerId });
  },
  setProfileCursorFraction: (fraction: number | null): void => {
    const normalized = fraction !== null && Number.isFinite(fraction)
      ? Math.min(1, Math.max(0, fraction))
      : null;
    if (normalized === state.profileCursorFraction) return;
    state = { ...state, profileCursorFraction: normalized };
    notify();
  },
  setMeshTruncated: (info: PlanarMeshTruncationInfo | null): void => {
    const prev = state.meshTruncated;
    if (
      prev === info ||
      (prev !== null && info !== null && prev.cap === info.cap && prev.segmentCount === info.segmentCount)
    ) {
      return;
    }
    state = { ...state, meshTruncated: info };
    notify();
  },
  reset: (): void => {
    if (state === INITIAL_STATE) return;
    state = INITIAL_STATE;
    notify();
  },
};

export function useFieldMapDisplayOptions(): PlanarDisplayOptionsSnapshot {
  return useSyncExternalStore(
    fieldMapDisplayStore.subscribe,
    fieldMapDisplayStore.getSnapshot,
    fieldMapDisplayStore.getServerSnapshot,
  );
}

const serverNull = () => null;

export function useFieldMapProfileCursorFraction(): number | null {
  return useSyncExternalStore(
    fieldMapDisplayStore.subscribe,
    fieldMapDisplayStore.getProfileCursorFraction,
    serverNull,
  );
}

export function useFieldMapMeshTruncated(): PlanarMeshTruncationInfo | null {
  return useSyncExternalStore(
    fieldMapDisplayStore.subscribe,
    fieldMapDisplayStore.getMeshTruncated,
    serverNull,
  );
}
