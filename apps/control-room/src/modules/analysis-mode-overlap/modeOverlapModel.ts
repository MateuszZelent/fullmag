import type { TargetDiscretizationKind } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

/**
 * Pure domain model for `Mode Overlap` (`analysis.mode-overlap`), extracted cleanly
 * for comparing eigenmodes on a verified common spatial basis (spec 36 §4, masterplan Stage 3).
 *
 * Critical invariant:
 * Comparing fields with different topologies (`topologyFingerprint`), discretizations,
 * or DOF counts MUST fail closed (`topology_mismatch`) rather than computing a silent
 * inner product over incompatible vectors.
 */

export interface ModeOverlapOperand {
  readonly modeId: string;
  readonly branchId: string;
  readonly sampleId: string;
  readonly label: string;
  readonly discretization: TargetDiscretizationKind;
  readonly topologyFingerprint: string;
  readonly frequencyHz: number;
  /** Interleaved complex mode components: `[re_0, re_1, ...]` and `[im_0, im_1, ...]`. */
  readonly re: ArrayLike<number>;
  readonly im: ArrayLike<number>;
  /** Optional positive nodal/cell volume weights matching `re.length / nComponents` or `re.length`. */
  readonly weights?: ArrayLike<number>;
}

export type ModeOverlapResult =
  | {
      readonly ok: true;
      readonly modeAId: string;
      readonly modeBId: string;
      readonly branchAId: string;
      readonly branchBId: string;
      readonly topologyFingerprint: string;
      readonly overlapMagnitude: number;
      readonly overlapSquared: number;
      readonly phaseRad: number;
      readonly frequencyDeltaHz: number;
      readonly weighted: boolean;
    }
  | {
      readonly ok: false;
      readonly code: "topology_mismatch" | "discretization_mismatch" | "dof_mismatch" | "zero_norm";
      readonly message: string;
    };

/**
 * Computes normalized weighted Hermitian overlap `|<m_A | W | m_B>| / (||m_A||_W ||m_B||_W)`
 * after verifying strict topology, discretization, and DOF parity.
 */
export function computeModeOverlap(
  modeA: ModeOverlapOperand,
  modeB: ModeOverlapOperand,
): ModeOverlapResult {
  if (modeA.discretization !== modeB.discretization) {
    return {
      ok: false,
      code: "discretization_mismatch",
      message: `Cannot compute mode overlap across different discretizations ("${modeA.discretization}" vs "${modeB.discretization}").`,
    };
  }
  if (!modeA.topologyFingerprint.trim() || modeA.topologyFingerprint !== modeB.topologyFingerprint) {
    return {
      ok: false,
      code: "topology_mismatch",
      message: `Mode fields do not share a compatible mesh/grid topology ("${modeA.topologyFingerprint}" vs "${modeB.topologyFingerprint}").`,
    };
  }
  const n = modeA.re.length;
  if (n === 0 || modeA.im.length !== n || modeB.re.length !== n || modeB.im.length !== n) {
    return {
      ok: false,
      code: "dof_mismatch",
      message: `Mode field DOF counts differ (${modeA.re.length} vs ${modeB.re.length}); overlap requires an identical basis.`,
    };
  }

  const weights = modeA.weights ?? modeB.weights;
  const weighted = Boolean(weights && weights.length > 0);
  const weightStride =
    weighted && weights && n % weights.length === 0 ? n / weights.length : 1;

  let dotRe = 0;
  let dotIm = 0;
  let normA2 = 0;
  let normB2 = 0;

  for (let i = 0; i < n; i += 1) {
    const w =
      weighted && weights
        ? weights[Math.floor(i / weightStride)] ?? 1
        : 1;
    const ar = modeA.re[i]!;
    const ai = modeA.im[i]!;
    const br = modeB.re[i]!;
    const bi = modeB.im[i]!;
    // Hermitian <A|B> = sum w * conj(A) * B
    dotRe += w * (ar * br + ai * bi);
    dotIm += w * (ar * bi - ai * br);
    normA2 += w * (ar * ar + ai * ai);
    normB2 += w * (br * br + bi * bi);
  }

  if (normA2 <= 0 || normB2 <= 0 || !Number.isFinite(normA2) || !Number.isFinite(normB2)) {
    return {
      ok: false,
      code: "zero_norm",
      message: "One or both mode fields have zero or non-finite norm.",
    };
  }

  const denom = Math.sqrt(normA2 * normB2);
  const mag = Math.min(1, Math.hypot(dotRe, dotIm) / denom);
  return {
    ok: true,
    modeAId: modeA.modeId,
    modeBId: modeB.modeId,
    branchAId: modeA.branchId,
    branchBId: modeB.branchId,
    topologyFingerprint: modeA.topologyFingerprint,
    overlapMagnitude: mag,
    overlapSquared: mag * mag,
    phaseRad: Math.atan2(dotIm, dotRe),
    frequencyDeltaHz: modeB.frequencyHz - modeA.frequencyHz,
    weighted,
  };
}
