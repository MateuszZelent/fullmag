"use client";

import type {
  ActiveResultFieldRef,
  AnalysisContextStore,
  AnalysisSource,
} from "@/kernel/analysis";
import {
  analysisRunCatalogStore,
  analysisRunMatchesSource,
  extractRunIdFromAnalysisSource,
  filterRunsForSession,
  getSavedModeAvailabilityForActiveRun,
} from "@/kernel/analysis";
import type { BlochDispersionModePoint } from "@/shared/domain/analysis/blochDispersionLoader";
import {
  formatBlochWavevector,
  formatSignedWavevectorScalar,
} from "@/shared/domain/analysis/eigenWavevector";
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

export function resolveFourierModeFieldAvailability(
  mode: SelectedFourierMode,
  availability: ReturnType<typeof getSavedModeAvailabilityForActiveRun>,
): boolean | null {
  const saved = availability.isModeSaved(mode.modeIndex, 0);
  if (mode.fieldAvailable === false || saved === false) return false;
  return mode.fieldAvailable ?? saved;
}

export function buildCanonicalEigenModeFieldRef(
  mode: SelectedFourierMode,
  activeSource: AnalysisSource | null,
  existingRef?: ActiveResultFieldRef | null,
  allowSpectrumOnly = false,
): ActiveResultFieldRef | null {
  if (!mode.kVectorRadPerM?.every(Number.isFinite)) return null;
  const availability = getSavedModeAvailabilityForActiveRun(activeSource);
  const fieldAvailable = resolveFourierModeFieldAvailability(mode, availability);
  if (!allowSpectrumOnly && fieldAvailable !== true) return null;
  const catalog = analysisRunCatalogStore.get();
  const sessionRuns = catalog.activeSessionId
    ? filterRunsForSession(catalog.runs, catalog.activeSessionId)
    : catalog.runs;
  const runId =
    mode.runId ??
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
  const quantityId =
    fieldAvailable === true
      ? `analysis:eigen:sample-0000:mode-${padded}`
      : undefined;
  const modeId = mode.modeId ?? `mode-${mode.modeIndex}`;
  const displayNumber = mode.modeIndex + 1;
  const kVectorRadPerM = mode.kVectorRadPerM;
  const axisLabel = mode.axisLabel ?? "k_x";
  const isSymmetricStanding =
    Boolean(mode.isSymmetricStandingWave) && Math.abs(mode.kCoordRadPerUm) > 0.25;
  const wavevectorLabel = isSymmetricStanding
    ? `FT ${axisLabel}* = ±${Math.abs(mode.kCoordRadPerUm).toFixed(2)}\u2009rad/μm (standing k=0)`
    : `FT ${axisLabel}* = ${formatSignedWavevectorScalar(mode.kCoordRadPerUm, 2)}\u2009rad/μm`;
  const preserveEigenView = existingRef?.sourceKind === "eigen-mode";

  return {
    id: mode.generationId
      ? `eigen-mode:${runId}:${mode.generationId}:${modeId}`
      : `eigen-mode:${runId}:${modeId}`,
    sourceId: activeSource?.id ?? `run:${runId}`,
    sourceKind: "eigen-mode",
    discretization,
    label: `Mode ${displayNumber} (${mode.frequencyGHz.toFixed(2)} GHz)`,
    runId,
    ...(mode.generationId ? { generationId: mode.generationId } : {}),
    ...(mode.stageId ? { stageId: mode.stageId } : {}),
    ...(folderPath ? { folderPath } : {}),
    ...(projectId ? { projectId } : {}),
    ...(quantityId ? { quantityId } : {}),
    sampleIndex: 0,
    modeIndex: mode.modeIndex,
    modeId,
    frequencyHz: mode.frequencyGHz * 1e9,
    kVectorRadPerM,
    wavevectorLabel,
    kProvenance: "fourier-peak",
    phaseAlignmentRad: mode.phaseAlignmentRad,
    representation: preserveEigenView ? existingRef.representation : "amplitude",
    showNodes: preserveEigenView ? existingRef.showNodes : true,
    showArrows: preserveEigenView ? existingRef.showArrows : false,
    plane: preserveEigenView ? existingRef.plane : "xy",
    sliceFraction: preserveEigenView ? existingRef.sliceFraction : 0.5,
  };
}

/**
 * Syncs a clicked Fourier dispersion mode into `analysisContextStore` (`activeResultFieldRef` +
 * `focus`) without altering the current split layout, so an already-open 2D/3D spatial pane
 * immediately reloads the clicked mode.
 *
 * Enforces run/generation pinning (Audit §8.4): if `mode.runId` or `expectedGenerationId`
 * conflicts with the active source/generation, the stale selection is rejected instead of
 * overwriting the active mode view.
 */
export function syncFourierModeFieldSelection(
  mode: SelectedFourierMode,
  analysisContext: AnalysisContextStore,
  options: { readonly expectedGenerationId?: string } = {},
): ActiveResultFieldRef | null {
  const state = analysisContext.get();
  if (!analysisRunMatchesSource(mode.runId, state.activeSource)) {
    return null;
  }
  if (
    options.expectedGenerationId &&
    mode.generationId &&
    mode.generationId !== options.expectedGenerationId
  ) {
    return null;
  }
  if (resolveFourierModeFieldAvailability(mode, getSavedModeAvailabilityForActiveRun(state.activeSource)) !== true ||
      !mode.kVectorRadPerM) {
    analysisContext.setAnalyticOnlyNotice(
      true,
      "No saved spatial field for this Fourier mode.",
    );
    return null;
  }
  const ref = buildCanonicalEigenModeFieldRef(
    mode,
    state.activeSource,
    state.activeResultFieldRef,
  );
  if (!ref) return null;
  const kVec = ref.kVectorRadPerM;

  analysisContext.setAnalyticOnlyNotice(false);
  analysisContext.setActiveResultFieldRef(ref);
  analysisContext.patchFocus({
    modeId: ref.modeId,
    sampleIndex: 0,
    frequencyHz: mode.frequencyGHz * 1e9,
    ...(kVec ? { kRadPerM: [kVec[0], kVec[1]] as readonly [number, number] } : {}),
  });
  return ref;
}

export type FourierModeJumpTarget = "split-2d" | "split-3d" | "eigensolve" | "pin-b";

export function jumpToFourierModeVisualization(
  mode: SelectedFourierMode,
  target: FourierModeJumpTarget,
  analysisContext: AnalysisContextStore,
): ActiveResultFieldRef | null {
  const state = analysisContext.get();
  if (!analysisRunMatchesSource(mode.runId, state.activeSource)) return null;
  const ref = buildCanonicalEigenModeFieldRef(
    mode,
    state.activeSource,
    state.activeResultFieldRef,
    target === "eigensolve",
  );
  if (!ref || mode.fieldAvailable !== true) {
    analysisContext.setAnalyticOnlyNotice(
      true,
      "No saved spatial field for this Fourier mode.",
    );
    if (target === "eigensolve") {
      if (ref) analysisContext.setActiveResultFieldRef(ref);
      const kVec = mode.kVectorRadPerM;
      analysisContext.patchFocus({
        modeId: mode.modeId ?? `mode-${mode.modeIndex}`,
        sampleIndex: 0,
        frequencyHz: mode.frequencyGHz * 1e9,
        ...(kVec ? { kRadPerM: [kVec[0], kVec[1]] as readonly [number, number] } : {}),
      });
      analysisContext.setActiveModuleId("analysis.eigensolve");
      analysisContext.setViewSurface("charts");
    }
    return null;
  }
  const kVec = ref.kVectorRadPerM;

  analysisContext.setAnalyticOnlyNotice(false);
  analysisContext.patchFocus({
    modeId: ref.modeId,
    sampleIndex: 0,
    frequencyHz: mode.frequencyGHz * 1e9,
    ...(kVec ? { kRadPerM: [kVec[0], kVec[1]] as readonly [number, number] } : {}),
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

export {
  formatSavedModeRangeSummary,
  getSavedModeAvailabilityForActiveRun,
  getSavedModeCountForActiveRun,
} from "@/kernel/analysis";

export function buildCanonicalBlochModeFieldRef(
  mode: BlochDispersionModePoint,
  activeSource: AnalysisSource | null,
  existingRef?: ActiveResultFieldRef | null,
): ActiveResultFieldRef | null {
  if (!analysisRunMatchesSource(mode.runId, activeSource)) return null;
  if (activeSource?.kind === "saved-run" &&
      ((mode.folderPath && mode.folderPath !== activeSource.folderPath) ||
       (mode.projectId && mode.projectId !== activeSource.projectId))) return null;
  const catalog = analysisRunCatalogStore.get();
  const sessionRuns = catalog.activeSessionId
    ? filterRunsForSession(catalog.runs, catalog.activeSessionId)
    : catalog.runs;
  const runId =
    mode.runId ??
    extractRunIdFromAnalysisSource(activeSource) ??
    catalog.activeSessionRunId ??
    sessionRuns[0]?.run_id ??
    "current";
  const folderPath =
    mode.folderPath ?? (activeSource?.kind === "saved-run" ? activeSource.folderPath : undefined);
  const projectId =
    mode.projectId ?? (activeSource?.kind === "saved-run" ? activeSource.projectId : undefined);
  const paddedSample = String(Math.max(0, Math.round(mode.sampleIndex))).padStart(4, "0");
  const paddedMode = String(Math.max(0, Math.round(mode.modeIndex))).padStart(4, "0");
  const quantityId = mode.hasSpatialVector
    ? mode.quantityId ?? `analysis:eigen:sample-${paddedSample}:mode-${paddedMode}`
    : undefined;
  const wavevectorLabel = formatBlochWavevector(mode.kVectorRadPerM, {
    sampleLabel: mode.sampleLabel,
    compact: false,
  });
  const preserveEigenView = existingRef?.sourceKind === "eigen-mode";

  return {
    id: `eigen-mode:${runId}:${mode.id}`,
    sourceId: activeSource?.id ?? `run:${runId}`,
    sourceKind: "eigen-mode",
    discretization: mode.discretization,
    label: `${mode.label} (${mode.frequencyGHz.toFixed(2)} GHz)`,
    runId,
    ...(folderPath ? { folderPath } : {}),
    ...(projectId ? { projectId } : {}),
    ...(mode.stageId ? { stageId: mode.stageId } : {}),
    ...(mode.datasetId ? { datasetId: mode.datasetId } : {}),
    ...(mode.datasetRevision ? { datasetRevision: mode.datasetRevision } : {}),
    ...(quantityId ? { quantityId } : {}),
    ...(mode.hasSpatialVector && mode.snapshotId ? { snapshotId: mode.snapshotId } : {}),
    ...(mode.hasSpatialVector && mode.fieldResourceKey ? { fieldResourceKey: mode.fieldResourceKey } : {}),
    ...(mode.hasSpatialVector && mode.fieldRevision ? { fieldRevision: mode.fieldRevision } : {}),
    sampleIndex: mode.sampleIndex,
    modeIndex: mode.modeIndex,
    modeId: mode.id,
    frequencyHz: mode.frequencyGHz * 1e9,
    kVectorRadPerM: mode.kVectorRadPerM,
    wavevectorLabel,
    kProvenance: "bloch",
    representation: preserveEigenView ? existingRef.representation : "amplitude",
    showNodes: preserveEigenView ? existingRef.showNodes : true,
    showArrows: preserveEigenView ? existingRef.showArrows : false,
    plane: preserveEigenView ? existingRef.plane : "xy",
    sliceFraction: preserveEigenView ? existingRef.sliceFraction : 0.5,
  };
}

/**
 * Syncs a clicked Bloch/Floquet eigenmode into `analysisContextStore` without altering split layout
 * so an already-open 2D/3D spatial pane immediately updates to the clicked `(k, f)` band state.
 */
export function syncBlochModeFieldSelection(
  mode: BlochDispersionModePoint,
  analysisContext: AnalysisContextStore,
): ActiveResultFieldRef | null {
  const state = analysisContext.get();
  const ref = buildCanonicalBlochModeFieldRef(
    mode,
    state.activeSource,
    state.activeResultFieldRef,
  );
  if (!ref || !mode.hasSpatialVector) return null;
  analysisContext.setAnalyticOnlyNotice(false);
  analysisContext.setActiveResultFieldRef(ref);
  analysisContext.patchFocus({
    modeId: mode.id,
    sampleIndex: mode.sampleIndex,
    frequencyHz: mode.frequencyGHz * 1e9,
    kRadPerM: [mode.kVectorRadPerM[0], mode.kVectorRadPerM[1]],
  });
  return ref;
}

export function jumpToBlochModeVisualization(
  mode: BlochDispersionModePoint,
  target: FourierModeJumpTarget,
  analysisContext: AnalysisContextStore,
): ActiveResultFieldRef | null {
  const state = analysisContext.get();
  const ref = buildCanonicalBlochModeFieldRef(
    mode,
    state.activeSource,
    state.activeResultFieldRef,
  );

  if (!ref || (!mode.hasSpatialVector && target !== "eigensolve")) return null;
  analysisContext.setAnalyticOnlyNotice(false);
  analysisContext.patchFocus({
    modeId: mode.id,
    sampleIndex: mode.sampleIndex,
    frequencyHz: mode.frequencyGHz * 1e9,
    kRadPerM: [mode.kVectorRadPerM[0], mode.kVectorRadPerM[1]],
  });

  if (!mode.hasSpatialVector) {
    analysisContext.setActiveResultFieldRef(ref);
    analysisContext.setActiveModuleId("analysis.eigensolve");
    analysisContext.setViewSurface("charts");
    return null;
  }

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
