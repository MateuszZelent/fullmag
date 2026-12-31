import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

/**
 * Modular `Hysteresis` (`analysis.hysteresis`) instance contract (spec 36 §4,
 * masterplan Stage 3):
 * - Stable branch & point identity (`branchId`, `pointId`, `sampleId`, `fieldId`)
 *   strictly invariant to table re-sorting.
 * - Full sessionless reopen of saved hysteresis loops without an active runtime
 *   session and with zero simulation compute calls.
 */

export const HYSTERESIS_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.hysteresis",
  title: "Hysteresis",
  shortTitle: "Hysteresis",
  category: "quasi-static",
  description:
    "Inspect M(H) hysteresis branches, minor loops, coercivity/remanence metrics, and saved field snapshots with or without an active session.",
  inputContract: "single-source",
  requiredDatasetKinds: ["hysteresis_loop"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: [],
  defaultViewKind: "hysteresis-loop",
  defaultViewLabel: "M(H) Loop",
};

export interface StableHysteresisPointRow {
  readonly pointId: string;
  readonly sampleId: string;
  readonly branchId: string;
  readonly fieldId?: string | null;
  readonly stepIndex: number;
  readonly fieldT: number;
  readonly mParallel: number;
  readonly converged: boolean;
}

export type HysteresisPointSortKey = "step" | "field" | "mParallel" | "branch";

export interface SortedHysteresisTableResult {
  readonly rows: readonly StableHysteresisPointRow[];
  readonly selectedPointId: string | null;
  readonly selectedBranchId: string | null;
  readonly selectedRow: StableHysteresisPointRow | null;
  readonly selectedRowDisplayIndex: number;
}

/**
 * Sorts hysteresis sweep points while keeping `selectedPointId` and its `branchId`
 * strictly invariant to table ordering (masterplan Stage 3).
 */
export function sortHysteresisPointsPreservingSelection(
  rows: readonly StableHysteresisPointRow[],
  sortKey: HysteresisPointSortKey,
  direction: "asc" | "desc",
  selectedPointId: string | null,
): SortedHysteresisTableResult {
  const dir = direction === "asc" ? 1 : -1;
  const sorted = [...rows].sort((a, b) => {
    let cmp = 0;
    switch (sortKey) {
      case "step":
        cmp = a.stepIndex - b.stepIndex;
        break;
      case "field":
        cmp = a.fieldT - b.fieldT;
        break;
      case "mParallel":
        cmp = a.mParallel - b.mParallel;
        break;
      case "branch":
        cmp = a.branchId.localeCompare(b.branchId);
        break;
    }
    if (cmp !== 0) return cmp * dir;
    return a.pointId.localeCompare(b.pointId);
  });

  const idx =
    selectedPointId !== null
      ? sorted.findIndex((row) => row.pointId === selectedPointId)
      : -1;
  const selected = idx >= 0 ? sorted[idx]! : null;

  return {
    rows: sorted,
    selectedPointId: selected?.pointId ?? null,
    selectedBranchId: selected?.branchId ?? null,
    selectedRow: selected,
    selectedRowDisplayIndex: idx,
  };
}

export interface SessionlessHysteresisReopenResult {
  readonly openedWithoutSession: boolean;
  readonly runId: string;
  readonly stageId: string;
  readonly branchCount: number;
  readonly pointCount: number;
  readonly savedFieldPointCount: number;
  readonly triggeredSimulationCompute: false;
}

/**
 * Reopens a saved hysteresis loop directly from persisted run/folder data without
 * requiring an active live session and without invoking any simulation solver.
 */
export async function reopenSavedHysteresisLoopSessionless(
  ref: {
    readonly runId: string;
    readonly stageId: string;
    readonly folderPath?: string;
    readonly hasLiveSession: boolean;
  },
  loader: (query: {
    readonly runId: string;
    readonly stageId: string;
    readonly folderPath?: string;
  }) => Promise<{
    readonly points: readonly StableHysteresisPointRow[];
    readonly branchIds: readonly string[];
  }>,
): Promise<SessionlessHysteresisReopenResult> {
  const loaded = await loader({
    runId: ref.runId,
    stageId: ref.stageId,
    ...(ref.folderPath ? { folderPath: ref.folderPath } : {}),
  });
  return {
    openedWithoutSession: !ref.hasLiveSession,
    runId: ref.runId,
    stageId: ref.stageId,
    branchCount: loaded.branchIds.length,
    pointCount: loaded.points.length,
    savedFieldPointCount: loaded.points.filter((p) => Boolean(p.fieldId)).length,
    triggeredSimulationCompute: false,
  };
}
