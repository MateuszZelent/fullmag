/**
 * Shared `parametric_cube` selection, retention, and mesh-staleness gating contract
 * placed in `src/shared/domain/analysis/` so `analysis-dispersion` and
 * `analysis-eigensolve` can coordinate parametric cube views with zero cross-plugin
 * imports (spec 36 §4, masterplan Stage 2 & Stage 3).
 */

export type ParametricCubeAxisMode = "k_axis" | "sweep_axis";

export interface ParametricCubePointIdentity {
  readonly caseId: string;
  readonly kPointId: string;
  readonly branchId: string;
  readonly modeId: string;
  readonly sampleId: string;
}

export type ParametricCubeFieldReadErrorCode =
  | "mode_field_omitted_by_retention"
  | "stale_eigen_mode_mesh"
  | "topology_mismatch"
  | "network_error";

export interface ParametricCubeFieldGateResult {
  readonly canFetchField: boolean;
  readonly spectrumRemainsInteractive: true;
  readonly selectionRemainsPreserved: true;
  readonly blockedCode: ParametricCubeFieldReadErrorCode | null;
  readonly message: string | null;
}

/**
 * Evaluates whether fetching a spatial mode field from a `parametric_cube` is safe.
 *
 * Critical masterplan Stage 3 invariant:
 * `mode_field_omitted_by_retention` and `stale_eigen_mode_mesh` block ONLY the unsafe
 * spatial field fetch — spectra, branch curves, heatmaps, and point selection MUST remain
 * interactive with a clear explanation!
 */
export function evaluateParametricCubeFieldGate(params: {
  readonly retainedByPolicy: boolean;
  readonly retentionSummary?: string | null;
  readonly meshTopologyMatches: boolean;
  readonly expectedTopologyFingerprint?: string | null;
  readonly activeTopologyFingerprint?: string | null;
}): ParametricCubeFieldGateResult {
  if (!params.retainedByPolicy) {
    return {
      canFetchField: false,
      spectrumRemainsInteractive: true,
      selectionRemainsPreserved: true,
      blockedCode: "mode_field_omitted_by_retention",
      message: params.retentionSummary
        ? `Spatial mode field was omitted by retention policy (${params.retentionSummary}). Spectrum and branch selection remain active.`
        : "Spatial mode field was omitted by retention policy. Spectrum and branch selection remain active.",
    };
  }

  if (!params.meshTopologyMatches) {
    return {
      canFetchField: false,
      spectrumRemainsInteractive: true,
      selectionRemainsPreserved: true,
      blockedCode: "stale_eigen_mode_mesh",
      message: `Mode field mesh topology (${params.expectedTopologyFingerprint ?? "unknown"}) does not match the active mesh (${params.activeTopologyFingerprint ?? "unknown"}). Re-select or restore the matching mesh to visualize the field; spectrum selection remains active.`,
    };
  }

  return {
    canFetchField: true,
    spectrumRemainsInteractive: true,
    selectionRemainsPreserved: true,
    blockedCode: null,
    message: null,
  };
}

/**
 * Builds a deterministic Carbon #2 `ParametricCubePointIdentity` from published
 * metadata (never relying on mutable UI table row positions).
 */
export function buildParametricCubePointIdentity(params: {
  readonly caseId: string;
  readonly kPointId: string;
  readonly branchId: string;
  readonly modeId: string;
}): ParametricCubePointIdentity {
  return {
    caseId: params.caseId,
    kPointId: params.kPointId,
    branchId: params.branchId,
    modeId: params.modeId,
    sampleId: `${params.caseId}:${params.kPointId}:${params.branchId}:${params.modeId}`,
  };
}

/**
 * Resolves whether a `parametric_cube` supports the requested primary axis
 * (`k_axis` for Dispersion vs `sweep_axis` for Eigensolve).
 */
export function supportsParametricCubeAxis(
  dims: { readonly kCount: number; readonly sweepCaseCount: number },
  axis: ParametricCubeAxisMode,
): { readonly supported: boolean; readonly reason: string | null } {
  if (axis === "k_axis") {
    if (dims.kCount <= 1) {
      return {
        supported: false,
        reason: "Dispersion k-axis slice requires more than 1 k-point in parametric_cube.",
      };
    }
    return { supported: true, reason: null };
  }
  if (dims.sweepCaseCount <= 0) {
    return {
      supported: false,
      reason: "Parametric sweep axis requires at least 1 published sweep case.",
    };
  }
  return { supported: true, reason: null };
}
