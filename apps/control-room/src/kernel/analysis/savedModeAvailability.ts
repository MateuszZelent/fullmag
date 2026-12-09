import type { AnalysisSource } from "./analysisContextTypes";
import { analysisRunCatalogStore, extractRunIdFromAnalysisSource } from "./analysisRunCatalogStore";

export interface SavedModeAvailability {
  readonly savedModeCount: number | null;
  readonly savedModeIndices: readonly number[] | null;
  readonly isModeSaved: (modeIndex: number, sampleIndex?: number) => boolean | null;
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
    return `${savedModeCount} saved`;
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
      isModeSaved: () => null,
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
  const bySample = match?.saved_mode_indices_by_sample;
  const aggregate = match?.saved_mode_indices ?? null;
  const savedModeIndices = bySample ? bySample["0"] ?? [] : null;
  const indexSets = new Map<number, Set<number>>();
  const aggregateSet = aggregate && new Set(aggregate);
  function isModeSaved(modeIndex: number, sampleIndex = 0): boolean | null {
    if (bySample) {
      let indices = indexSets.get(sampleIndex);
      if (!indices) {
        indices = new Set(bySample[String(sampleIndex)] ?? []);
        indexSets.set(sampleIndex, indices);
      }
      return indices.has(modeIndex);
    }
    if (savedModeCount === 0 || (aggregateSet && !aggregateSet.has(modeIndex))) return false;
    return null;
  }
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
