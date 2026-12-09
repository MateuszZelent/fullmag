import type { AnalysisSource } from "./analysisContextTypes";
import { analysisRunCatalogStore, findCatalogRunForSource } from "./analysisRunCatalogStore";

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
  const catalog = analysisRunCatalogStore.get();
  const match = findCatalogRunForSource(catalog.runs, activeSource, catalog);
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
