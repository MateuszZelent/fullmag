"use client";

import type {
  ActiveResultFieldRef,
  AnalysisContextStore,
  AnalysisSource,
} from "@/kernel/analysis";
import {
  analysisRunCatalogStore,
  extractRunIdFromAnalysisSource,
  filterRunsForSession,
} from "@/kernel/analysis";
import type { FourierColormapId, SelectedFourierMode } from "./dispersionStore";

export interface FourierColormapSpec {
  readonly id: FourierColormapId;
  readonly label: string;
  readonly stops: readonly (readonly [number, number, number])[];
}

// Perceptually uniform & scientific numeric LUTs (zero hex/rgb literals)
export const FOURIER_COLORMAP_SPECS: readonly FourierColormapSpec[] = [
  {
    id: "inferno",
    label: "Inferno",
    stops: [
      [10, 10, 22],
      [44, 17, 95],
      [114, 31, 129],
      [182, 54, 121],
      [230, 93, 72],
      [251, 159, 58],
      [252, 248, 176],
    ],
  },
  {
    id: "magma",
    label: "Magma",
    stops: [
      [8, 7, 18],
      [45, 17, 95],
      [114, 31, 129],
      [183, 55, 121],
      [241, 96, 93],
      [254, 176, 120],
      [252, 253, 191],
    ],
  },
  {
    id: "viridis",
    label: "Viridis",
    stops: [
      [68, 1, 84],
      [72, 40, 120],
      [62, 73, 137],
      [49, 104, 142],
      [38, 130, 142],
      [53, 183, 121],
      [253, 231, 37],
    ],
  },
  {
    id: "plasma",
    label: "Plasma",
    stops: [
      [13, 8, 135],
      [84, 2, 163],
      [139, 10, 165],
      [185, 50, 137],
      [219, 92, 104],
      [244, 136, 73],
      [240, 249, 33],
    ],
  },
  {
    id: "cividis",
    label: "Cividis",
    stops: [
      [0, 32, 77],
      [33, 62, 108],
      [87, 92, 110],
      [124, 123, 120],
      [165, 156, 116],
      [211, 193, 100],
      [253, 234, 69],
    ],
  },
  {
    id: "turbo",
    label: "Turbo",
    stops: [
      [48, 18, 59],
      [69, 91, 205],
      [34, 168, 224],
      [42, 222, 135],
      [164, 252, 60],
      [251, 185, 56],
      [180, 4, 38],
    ],
  },
];

const COLORMAP_BY_ID = new Map<FourierColormapId, FourierColormapSpec>(
  FOURIER_COLORMAP_SPECS.map((spec) => [spec.id, spec]),
);

export function sampleFourierLut(
  colormap: FourierColormapId,
  t: number,
): readonly [number, number, number] {
  const spec = COLORMAP_BY_ID.get(colormap) ?? FOURIER_COLORMAP_SPECS[0]!;
  const stops = spec.stops;
  const clamped = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
  const scaled = clamped * (stops.length - 1);
  const idx = Math.min(stops.length - 2, Math.floor(scaled));
  const frac = scaled - idx;
  const a = stops[idx]!;
  const b = stops[idx + 1]!;
  return [
    Math.round(a[0] + (b[0] - a[0]) * frac),
    Math.round(a[1] + (b[1] - a[1]) * frac),
    Math.round(a[2] + (b[2] - a[2]) * frac),
  ];
}

export function buildFourierColormapGradient(colormap: FourierColormapId): string {
  const spec = COLORMAP_BY_ID.get(colormap) ?? FOURIER_COLORMAP_SPECS[0]!;
  const stops = spec.stops.map(([r, g, b], i) => {
    const pct = Math.round((i / Math.max(1, spec.stops.length - 1)) * 100);
    return `color(srgb ${(r / 255).toFixed(4)} ${(g / 255).toFixed(4)} ${(b / 255).toFixed(4)}) ${pct}%`;
  });
  return `linear-gradient(to right, ${stops.join(", ")})`;
}

export function buildCanonicalEigenModeFieldRef(
  mode: SelectedFourierMode,
  activeSource: AnalysisSource | null,
): ActiveResultFieldRef {
  const catalog = analysisRunCatalogStore.get();
  const sessionRuns = catalog.activeSessionId
    ? filterRunsForSession(catalog.runs, catalog.activeSessionId)
    : catalog.runs;
  const runId =
    extractRunIdFromAnalysisSource(activeSource) ??
    catalog.activeSessionRunId ??
    sessionRuns[0]?.run_id ??
    "current";
  const folderPath = activeSource?.kind === "saved-run" ? activeSource.folderPath : undefined;
  const projectId = activeSource?.kind === "saved-run" ? activeSource.projectId : undefined;
  const discretization: "fdm" | "fem" =
    activeSource &&
    (activeSource.kind === "active-study" || activeSource.kind === "saved-run") &&
    activeSource.discretization
      ? activeSource.discretization
      : "fem";
  const padded = String(Math.max(0, Math.round(mode.modeIndex))).padStart(4, "0");
  const availability = getSavedModeAvailabilityForActiveRun(activeSource);
  const modeFieldSaved = availability.isModeSaved(mode.modeIndex);
  const quantityId = modeFieldSaved
    ? `analysis:eigen:sample-0000:mode-${padded}`
    : undefined;
  const modeId = `mode-${mode.modeIndex}`;
  const displayNumber = mode.modeIndex + 1;

  return {
    id: `eigen-mode:${runId}:${modeId}`,
    sourceId: activeSource?.id ?? `run:${runId}`,
    sourceKind: "eigen-mode",
    discretization,
    label: `Mode ${displayNumber} (${mode.frequencyGHz.toFixed(2)} GHz)`,
    runId,
    ...(folderPath ? { folderPath } : {}),
    ...(projectId ? { projectId } : {}),
    ...(quantityId ? { quantityId } : {}),
    modeIndex: mode.modeIndex,
    modeId,
    frequencyHz: mode.frequencyGHz * 1e9,
    representation: "amplitude",
    showNodes: true,
    showArrows: false,
    plane: "xy",
    sliceFraction: 0.5,
  };
}

export type FourierModeJumpTarget = "split-2d" | "split-3d" | "eigensolve" | "pin-b";

export function jumpToFourierModeVisualization(
  mode: SelectedFourierMode,
  target: FourierModeJumpTarget,
  analysisContext: AnalysisContextStore,
): ActiveResultFieldRef {
  const state = analysisContext.get();
  const ref = buildCanonicalEigenModeFieldRef(mode, state.activeSource);

  analysisContext.patchFocus({
    modeId: ref.modeId,
    frequencyHz: mode.frequencyGHz * 1e9,
  });

  if (target === "pin-b") {
    if (!state.activeResultFieldRef) {
      analysisContext.setActiveResultFieldRef(ref);
    } else {
      analysisContext.setSecondaryResultFieldRef(ref);
    }
    analysisContext.setViewSurface("charts");
    analysisContext.setSplitMode("compare-ab");
    return ref;
  }

  analysisContext.setActiveResultFieldRef(ref);
  if (target === "eigensolve") {
    analysisContext.setActiveModuleId("analysis.eigensolve");
    analysisContext.setViewSurface("charts");
    analysisContext.setSplitMode("split-3d");
    return ref;
  }

  analysisContext.setViewSurface("charts");
  analysisContext.setSplitMode(target);
  return ref;
}

export interface SavedModeAvailability {
  readonly savedModeCount: number | null;
  readonly savedModeIndices: readonly number[] | null;
  readonly isModeSaved: (modeIndex: number) => boolean;
  readonly summaryLabel: string | null;
}

export function formatSavedModeRangeSummary(
  savedModeCount: number | null,
  savedModeIndices: readonly number[] | null,
): string | null {
  if (savedModeIndices !== null) {
    if (savedModeIndices.length === 0) return "none";
    const sorted = [...new Set(savedModeIndices)].sort((a, b) => a - b);
    const isContiguousFromZero =
      sorted[0] === 0 && sorted[sorted.length - 1] === sorted.length - 1;
    if (isContiguousFromZero) {
      return sorted.length === 1 ? "#1" : `#1–#${sorted.length}`;
    }
    const preview = sorted.slice(0, 6).map((idx) => `#${idx + 1}`).join(", ");
    return sorted.length > 6 ? `${preview}, …` : preview;
  }
  if (savedModeCount !== null) {
    if (savedModeCount <= 0) return "none";
    return savedModeCount === 1 ? "#1" : `#1–#${savedModeCount}`;
  }
  return null;
}

export function getSavedModeAvailabilityForActiveRun(
  activeSource: AnalysisSource | null,
): SavedModeAvailability {
  // Never infer 3D field readiness from the global SessionStore catalog when the
  // user explicitly opened an external host folder, standalone file, or batch —
  // those sources can reuse a `run_id` with a completely different saved-mode set.
  if (
    activeSource &&
    (activeSource.kind === "folder-batch" ||
      activeSource.kind === "standalone-file" ||
      (activeSource.kind === "saved-run" &&
        Boolean(activeSource.folderPath?.trim())))
  ) {
    return {
      savedModeCount: null,
      savedModeIndices: null,
      isModeSaved: () => true,
      summaryLabel: null,
    };
  }
  const catalog = analysisRunCatalogStore.get();
  const runId =
    extractRunIdFromAnalysisSource(activeSource) ?? catalog.activeSessionRunId ?? null;
  const requestedProjectId =
    activeSource?.kind === "saved-run" && activeSource.projectId?.trim()
      ? activeSource.projectId.trim()
      : null;
  const match = runId
    ? catalog.runs.find((r) => {
        if (r.run_id !== runId) return false;
        // A project-local saved run must only inherit availability from a catalog
        // record that belongs to the exact same project (prevents global CAS
        // metadata from falsely disabling saved modes in a project-local copy).
        if (requestedProjectId !== null) {
          return (r.project_id?.trim() ?? null) === requestedProjectId;
        }
        return true;
      })
    : undefined;
  const savedModeCount = match?.saved_mode_count ?? null;
  const savedModeIndices = Array.isArray(match?.saved_mode_indices)
    ? match.saved_mode_indices
    : null;
  const savedIndexSet = savedModeIndices ? new Set(savedModeIndices) : null;
  const isModeSaved = (modeIndex: number): boolean => {
    if (savedIndexSet !== null) {
      return savedIndexSet.has(modeIndex);
    }
    if (savedModeCount !== null) {
      return modeIndex >= 0 && modeIndex < savedModeCount;
    }
    return true;
  };
  return {
    savedModeCount,
    savedModeIndices,
    isModeSaved,
    summaryLabel: formatSavedModeRangeSummary(savedModeCount, savedModeIndices),
  };
}

export function getSavedModeCountForActiveRun(activeSource: AnalysisSource | null): number | null {
  return getSavedModeAvailabilityForActiveRun(activeSource).savedModeCount;
}
