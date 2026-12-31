import type { ThreeMagnonBicoherenceResourceV2 } from "@/kernel/api/apiTypes";
import {
  validateTextureModuleInputs,
  type TextureInputDescriptor,
  type TextureInputValidationResult,
} from "@/shared/domain/analysis/magneticTextureInstances";
import { classifyThreeMagnonChannel } from "@/shared/domain/analysis/threeMagnonChannels";
import type { PhasorConvention } from "@/shared/domain/analysis/phasorConventionAdapter";
import {
  pairTopologicalDoublets,
  type ClassifiedTopologicalMode,
  type TopologicalGyroscopicDoublet,
  type TopologicalTangentProjection,
} from "@/shared/domain/analysis/topologicalModes";

export type TopologicalModesRegimeId = "eigensolve" | "driven" | "nonlinear";

export interface TopologicalModesDraftParams {
  readonly centerMode: "auto_core" | "manual";
  readonly manualCenterXyM: readonly [number, number];
  readonly rMinM: number;
  readonly rMaxM: number;
  readonly mMax: number;
  readonly nR: number;
  readonly nPhi: number;
  readonly projection: TopologicalTangentProjection;
  readonly purityThreshold: number;
  readonly standingAsymmetryThreshold: number;
  readonly radialNodeNoiseRel: number;
  readonly phasorConvention: PhasorConvention;
  readonly welchSegmentLength: number;
  readonly welchOverlapFraction: number;
  readonly floquetSectorM: number;
}

export const DEFAULT_TOPOLOGICAL_MODES_PARAMS: TopologicalModesDraftParams = {
  centerMode: "auto_core",
  manualCenterXyM: [0, 0],
  rMinM: 0,
  rMaxM: 100e-9,
  mMax: 8,
  nR: 128,
  nPhi: 256,
  projection: "tangent_psi",
  purityThreshold: 0.7,
  standingAsymmetryThreshold: 0.2,
  radialNodeNoiseRel: 0.05,
  phasorConvention: "exp_plus_i_omega_t",
  welchSegmentLength: 256,
  welchOverlapFraction: 0.5,
  floquetSectorM: 0,
};

/**
 * Verba-Körber damping diagnostics strictly separating topological charge Q_top
 * from resonance quality factor Q_factor (Spec 35 §2.6).
 */
export interface VerbaKorberModeDampingRecord {
  readonly modeId: string;
  readonly modeEnergyJ: number;
  readonly alphaEff: number;
  readonly resonanceQualityFactor: number;
  readonly lifetimeS: number;
  readonly effectiveVolumeRatio: number;
  readonly topologicalChargeQ: number | null;
}

export interface MultipletBranchGroup {
  readonly branchId: string;
  readonly nR: number;
  readonly nZ: number | null;
  readonly modes: readonly ClassifiedTopologicalMode[];
}

export interface MultipletSummary {
  readonly classifiedBranches: readonly MultipletBranchGroup[];
  readonly hybridUnclassifiedModes: readonly ClassifiedTopologicalMode[];
  readonly doublets: readonly TopologicalGyroscopicDoublet[];
}

export type BicoherenceChannelAudit = Readonly<Record<
  ReturnType<typeof classifyThreeMagnonChannel>,
  ThreeMagnonBicoherenceResourceV2["detected_channels"]
>>;

export interface FloquetStabilitySummary {
  readonly maxRealExponentPerS: number | null;
  readonly growthResolutionPerS: number;
  readonly unstableModeDetected: boolean;
}

export interface TopologicalModesDataset {
  readonly sourceLabel: string;
  readonly datasetRevision: string;
  readonly purityThreshold: number;
  readonly modes: readonly ClassifiedTopologicalMode[];
  readonly multipletSummary: MultipletSummary;
  readonly dampingRecords: readonly VerbaKorberModeDampingRecord[];
  readonly circularDichroism: readonly (number | null)[];
  readonly bicoherenceAudit: BicoherenceChannelAudit | null;
  readonly floquetSummary: FloquetStabilitySummary | null;
}

export function validateTopologicalModesInputs(
  inputs: readonly TextureInputDescriptor[],
): TextureInputValidationResult {
  return validateTextureModuleInputs("analysis.topological-modes", inputs);
}

/**
 * Groups classified modes into f(n_r, m) branches while strictly isolating
 * `hybrid_unclassified` modes (purity < purityThreshold) so they are never
 * connected by smooth branch lines (Spec 35 §2.4).
 */
export function buildMultipletSummary(
  modes: readonly ClassifiedTopologicalMode[],
  purityThreshold = 0.7,
): MultipletSummary {
  const hybridUnclassifiedModes: ClassifiedTopologicalMode[] = [];
  const classified: ClassifiedTopologicalMode[] = [];
  const branchMap = new Map<string, { nR: number; nZ: number | null; modes: ClassifiedTopologicalMode[] }>();

  for (const mode of modes) {
    const isHybrid =
      mode.classificationStatus !== "classified" || mode.purity < purityThreshold;
    if (isHybrid) {
      hybridUnclassifiedModes.push(mode);
      continue;
    }
    classified.push(mode);
    const branchId = `nr:${mode.nR}:nz:${mode.nZ ?? "2d"}`;
    let group = branchMap.get(branchId);
    if (!group) {
      group = { nR: mode.nR, nZ: mode.nZ, modes: [] };
      branchMap.set(branchId, group);
    }
    group.modes.push(mode);
  }

  const classifiedBranches: MultipletBranchGroup[] = [...branchMap.entries()]
    .map(([branchId, group]) => ({
      branchId,
      nR: group.nR,
      nZ: group.nZ,
      modes: [...group.modes].sort((a, b) => a.m - b.m || a.frequencyHz - b.frequencyHz),
    }))
    .sort((a, b) => a.nR - b.nR || (a.nZ ?? -1) - (b.nZ ?? -1));

  return {
    classifiedBranches,
    hybridUnclassifiedModes,
    doublets: pairTopologicalDoublets(classified),
  };
}

/**
 * Computes circular dichroism D_CD(f) = (chi_+'' - chi_-'') / (chi_+'' + chi_-'')
 * guarding near-zero denominators with `null` instead of NaN/Infinity.
 */
export function computeCircularDichroism(
  chiPlusImag: readonly number[],
  chiMinusImag: readonly number[],
  denominatorFloor = 1e-18,
): readonly (number | null)[] {
  const len = Math.min(chiPlusImag.length, chiMinusImag.length);
  const out: (number | null)[] = [];
  for (let i = 0; i < len; i += 1) {
    const cp = chiPlusImag[i] ?? 0;
    const cm = chiMinusImag[i] ?? 0;
    const denom = cp + cm;
    if (!Number.isFinite(cp) || !Number.isFinite(cm) || Math.abs(denom) <= denominatorFloor) {
      out.push(null);
    } else {
      out.push((cp - cm) / denom);
    }
  }
  return out;
}

/** Keep the same evidence categories in the summary and the per-channel table. */
export function auditBicoherenceChannels(
  bicoherence: ThreeMagnonBicoherenceResourceV2,
): BicoherenceChannelAudit {
  const groups: Record<ReturnType<typeof classifyThreeMagnonChannel>,
    ThreeMagnonBicoherenceResourceV2["detected_channels"][number][]> = {
    selectionRuleCandidates: [],
    phaseCoupledCandidates: [],
    commonDriveRejectedChannels: [],
    unverifiedCandidates: [],
  };
  for (const channel of bicoherence.detected_channels) {
    groups[classifyThreeMagnonChannel(channel)].push(channel);
  }
  return groups;
}

export function evaluateFloquetStability(
  exponentsRealPerS: readonly number[],
  growthResolutionPerS: number,
): FloquetStabilitySummary {
  let maxVal: number | null = null;
  for (const value of exponentsRealPerS) {
    if (Number.isFinite(value) && (maxVal === null || value > maxVal)) {
      maxVal = value;
    }
  }
  return {
    maxRealExponentPerS: maxVal,
    growthResolutionPerS,
    unstableModeDetected: maxVal !== null && maxVal > Math.max(0, growthResolutionPerS),
  };
}

export function selectTopologicalModeById(
  modes: readonly ClassifiedTopologicalMode[],
  modeId: string | null,
): ClassifiedTopologicalMode | null {
  if (!modeId) return null;
  return modes.find((mode) => mode.modeId === modeId) ?? null;
}
