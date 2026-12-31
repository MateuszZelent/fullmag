import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  buildParametricCubePointIdentity,
  evaluateParametricCubeFieldGate,
  type ParametricCubeFieldGateResult,
  type ParametricCubePointIdentity,
} from "@/shared/domain/analysis/parametricCubeShared";

/**
 * Modular `Eigenmode Analysis` (`analysis.eigensolve`) instance contract (spec 36 §4,
 * masterplan Stage 3):
 * - Stable `modeId` / `branchId` / `sampleId` selection invariant to table re-sorting.
 * - Shared `parametric_cube` integration via `parametricCubeShared.ts` (zero cross-plugin imports).
 * - `mode_field_omitted_by_retention` and `stale_eigen_mode_mesh` block ONLY unsafe field
 *   fetches while leaving the eigenvalue table and point selection interactive.
 */

export const EIGENMODE_ANALYSIS_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.eigensolve",
  title: "Eigenmode Analysis",
  shortTitle: "Eigenmodes",
  category: "eigenmodes",
  description:
    "Inspect eigenmode frequencies, damping/Q-factor diagnostics, tracked branches, parametric_cube sweep slices, and retained spatial mode fields.",
  inputContract: "single-source",
  requiredDatasetKinds: ["eigen_spectrum", "parametric_cube"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["f0_scalar", "f_of_H", "f_of_k"],
  defaultViewKind: "eigen-table",
  defaultViewLabel: "Eigenmode Spectrum",
};

export interface StableEigenModeRow {
  readonly modeId: string;
  readonly branchId: string;
  readonly sampleId: string;
  readonly fieldId?: string | null;
  readonly frequencyHz: number;
  readonly qFactor?: number | null;
  readonly alphaEff?: number | null;
  readonly stiffness?: number | null;
  readonly topologyFingerprint?: string | null;
  readonly retainedByPolicy: boolean;
}

export type EigenTableSortKey = "frequency" | "qFactor" | "alphaEff" | "stiffness" | "branch";
export type SortDirection = "asc" | "desc";

export interface SortedEigenTableResult {
  readonly rows: readonly StableEigenModeRow[];
  readonly selectedModeId: string | null;
  readonly selectedRow: StableEigenModeRow | null;
  readonly selectedRowDisplayIndex: number;
}

/**
 * Sorts eigenmode rows while keeping the selected `modeId` strictly bound to the same
 * physical mode identity regardless of display ordering (masterplan Stage 3).
 */
export function sortEigenModesPreservingSelection(
  rows: readonly StableEigenModeRow[],
  sortKey: EigenTableSortKey,
  direction: SortDirection,
  selectedModeId: string | null,
): SortedEigenTableResult {
  const dir = direction === "asc" ? 1 : -1;
  const sorted = [...rows].sort((a, b) => {
    let cmp = 0;
    switch (sortKey) {
      case "frequency":
        cmp = a.frequencyHz - b.frequencyHz;
        break;
      case "qFactor":
        cmp = (a.qFactor ?? Number.NEGATIVE_INFINITY) - (b.qFactor ?? Number.NEGATIVE_INFINITY);
        break;
      case "alphaEff":
        cmp = (a.alphaEff ?? Number.POSITIVE_INFINITY) - (b.alphaEff ?? Number.POSITIVE_INFINITY);
        break;
      case "stiffness":
        cmp = (a.stiffness ?? Number.NEGATIVE_INFINITY) - (b.stiffness ?? Number.NEGATIVE_INFINITY);
        break;
      case "branch":
        cmp = a.branchId.localeCompare(b.branchId);
        break;
    }
    if (cmp !== 0) return cmp * dir;
    return a.modeId.localeCompare(b.modeId);
  });

  const idx =
    selectedModeId !== null
      ? sorted.findIndex((row) => row.modeId === selectedModeId)
      : -1;

  return {
    rows: sorted,
    selectedModeId: idx >= 0 ? sorted[idx]!.modeId : null,
    selectedRow: idx >= 0 ? sorted[idx]! : null,
    selectedRowDisplayIndex: idx,
  };
}

/**
 * Evaluates spatial mode field fetch safety for a selected eigenmode / parametric cube point.
 */
export function evaluateEigenModeFieldReadGate(
  row: StableEigenModeRow,
  activeMeshTopologyFingerprint: string | null,
  retentionSummary?: string | null,
): {
  readonly pointIdentity: ParametricCubePointIdentity;
  readonly fieldGate: ParametricCubeFieldGateResult;
} {
  const meshMatches =
    !row.topologyFingerprint ||
    !activeMeshTopologyFingerprint ||
    row.topologyFingerprint === activeMeshTopologyFingerprint;
  return {
    pointIdentity: buildParametricCubePointIdentity({
      caseId: row.sampleId,
      kPointId: "k0",
      branchId: row.branchId,
      modeId: row.modeId,
    }),
    fieldGate: evaluateParametricCubeFieldGate({
      retainedByPolicy: row.retainedByPolicy,
      retentionSummary,
      meshTopologyMatches: meshMatches,
      expectedTopologyFingerprint: row.topologyFingerprint ?? null,
      activeTopologyFingerprint: activeMeshTopologyFingerprint,
    }),
  };
}
