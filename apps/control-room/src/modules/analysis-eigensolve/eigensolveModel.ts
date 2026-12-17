/**
 * Pure TypeScript view-model, sorting, Decision 2B signed dynamic stiffness resolver
 * (`unsupported` vs optional `APPROXIMATE (Client)` — ZERO 0–100% bars per frontend.md §9),
 * Verba-Korber diagnostics, Hermitian overlap matrix orchestration, and Canvas2D thumbnail
 * pixel generator for the `analysis.eigensolve` Mauve Analyze Studio plugin.
 *
 * Strictly zero cross-plugin imports, zero WebGL, zero raw hex/rgb literals,
 * and zero Math.min/max(...arr) spreads.
 */

import {
  getSavedModeAvailabilityForActiveRun,
  buildDerivedDatasetOwnerKey,
  mapProductKindToDatasetKind,
  type ActiveResultFieldRef,
  type AnalysisContextStore,
  type AnalysisSource,
  type DerivedDataset,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import type {
  AnalysisResultDatasetCatalogResource,
  AnalysisResultDatasetManifestResource,
  AnalysisResultItemPageResource,
  FrequencyDomainJsonArtifactResource,
} from "@/kernel/api/apiTypes";
import { parseCanonicalFieldVectorResourceKey } from "@/kernel/api/fieldQueryIdentity";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
import {
  extractFourierModePeaksFromPayload,
  formatModeWavevectorBadge,
  formatSignedWavevectorScalar,
  getModeWavevectorSortKey,
  isZeroWavevector,
  type ExtractedFourierModePeaks,
  type FourierModePeakSummary,
  type WavevectorAxisLabel,
} from "@/shared/domain/analysis/eigenWavevector";
import {
  DEFAULT_GAMMA_GHZ_PER_T,
  DEFAULT_PERMALLOY_PARAMS,
  type MagnonicsMaterialParams,
} from "@/shared/domain/analysis/magnonicsPhysics";
import {
  buildSignedStiffnessBreakdown,
  computeGlobalModeMetrics,
  computeModeLocalization,
  computeModeOverlapMatrix,
  type ComplexModeVector,
  type ModeOverlapInput,
  type ModeOverlapMatrixResult,
  type SignedStiffnessInput,
  type SignedStiffnessTerm,
} from "@/shared/domain/analysis/modeDiagnostics";
import {
  fetchRunScopedDatasetItems,
  fetchRunScopedDatasetManifest,
  fetchRunScopedDatasets,
  fetchRunScopedEigenSpectrumV2,
  fetchRunScopedFourierSpectrumV1,
  fetchRunScopedFourierSpectrumV2,
  type ControlRoomApiTargetLike,
  type RunScopedDatasetsQuery,
  type RunScopedFrequencyDomainResource,
  type TrajectoryPostprocessingClient,
  type TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  buildModeVectorCacheKey,
  type BoundedModeLruLoader,
  type BulkModeLoadRequest,
  type ModeVectorCacheScope,
} from "./bulkModeLoader";
import { parseBdmmHarmonics, type BdmmHarmonic } from "./bdmmDispersion";
import { isFemBdmmSpectrum, parseFemBdmmHarmonics, type FemBdmmHarmonic } from "@/shared/domain/analysis/femBdmm";

export type EigenModeSortKey = "frequency" | "wavevector" | "eta" | "veff" | "alpha_eff";
export type StiffnessDisplayUnit = "GHz" | "mT";

export const UNICODE_MINUS = "\u2212";
export const THIN_SPACE = "\u2009";

export function formatEigenNumber(
  value: number | null | undefined,
  decimals = 2,
  unit?: string,
): string {
  if (value == null || !Number.isFinite(value)) return "—";
  const rounded = Math.abs(value) < Math.pow(10, -(decimals + 1)) ? 0 : value;
  const formatted = rounded.toFixed(decimals).replace(/^-/, UNICODE_MINUS);
  return unit ? `${formatted}${THIN_SPACE}${unit}` : formatted;
}

export interface EigenModeThumbnailGrid {
  readonly nu: number;
  readonly nv: number;
  readonly amplitude: Float64Array;
}

export interface EigenModeComponentParticipation {
  readonly x: number;
  readonly y: number;
  readonly z: number;
}

export type EigenSpectrumKind = "k0_fmr" | "dispersion" | "fixed_k" | "finite_fmr" | "generic";

export interface EigenSpectrumKPoint {
  readonly sampleId: string;
  readonly sampleIndex: number;
  readonly label: string;
  readonly kVector: readonly [number, number, number] | null;
  readonly pathS: number;
  readonly hasPhysicalPathS: boolean;
}

export interface EigenSpectrumContext {
  readonly kind: EigenSpectrumKind;
  readonly shortBadge: string;
  readonly title: string;
  readonly subtitle: string;
  readonly sampleCount: number;
  readonly kPoints: readonly EigenSpectrumKPoint[];
  readonly externalFieldMT: number | null;
  readonly freqRangeGHz: readonly [number, number] | null;
  readonly hasComponentParticipation: boolean;
  readonly hasEta: boolean;
  /** True when `k = 0` modes carry spatial Fourier projection peak wavevectors. */
  readonly hasFourierProjection: boolean;
  readonly fourierAxisLabel: WavevectorAxisLabel | null;
  readonly fourierKRangeRadPerUm: readonly [number, number] | null;
  /** True when modes have meaningful wavevector data (multi-k Bloch, fixed non-zero k, or Fourier k_peak). */
  readonly hasWavevectorData: boolean;
}

export interface EigenModeEntry {
  readonly id: string;
  readonly modeIndex: number;
  readonly label: string;
  readonly frequencyGHz: number;
  /** Source-reported modal weight eta_nu in [0, 1], when present. */
  readonly eta: number;
  /** Whether eta_nu was included in the source artifact; unavailable values remain NaN. */
  readonly etaProvenance?: "reported" | "unavailable";
  /** Normalized effective mode volume V_eff / V in (0, 1]. */
  readonly veffRatio: number;
  /** Inverse participation ratio IPR = V / V_eff >= 1. */
  readonly ipr: number;
  /** Verba-Korber ellipticity factor E_nu >= 1. */
  readonly ellipticityFactor: number;
  /** Effective modal damping alpha_eff = alpha * E_nu. */
  readonly alphaEff: number;
  readonly linewidthFwhmGHz: number;
  readonly linewidthProvenance?: EigenModeLinewidthProvenance;
  readonly qualityFactor: number;
  /** Amplitude relaxation lifetime tau_nu in ns. */
  readonly lifetimeNs: number;
  /** Propagation decay length L_dec in um (null when group velocity unavailable). */
  readonly decayLengthUm: number | null;
  /** Optional server-published per-interaction signed stiffness terms in GHz. */
  readonly serverStiffness?: SignedStiffnessInput | null;
  /** Optional solver imaginary frequency Im(f) in GHz (exact dissipative damping when provided). */
  readonly imaginaryFrequencyGHz?: number | null;
  /** Optional unit equilibrium magnetization direction m_0 for exact Verba-Korber ellipticity & symplectic overlap. */
  readonly m0Dir?: readonly [number, number, number] | null;
  /** Optional FEM/FDM cell volume weights for localization and inner-product integrals. */
  readonly weights?: ArrayLike<number> | null;
  /** Optional mesh/topology identity for overlap space validation. */
  readonly meshId?: string | null;
  readonly runId?: string;
  readonly folderPath?: string;
  readonly stageId?: string;
  readonly datasetId?: string;
  readonly datasetRevision?: string;
  readonly sampleIndex?: number;
  readonly sampleId?: string;
  readonly sampleLabel?: string | null;
  readonly branchId?: string;
  readonly kVectorRadPerM?: readonly [number, number, number];
  /** Optional spatial Fourier projection dominant wavevector summary for `k = 0` eigenmodes. */
  readonly fourierPeak?: FourierModePeakSummary | null;
  readonly pathS?: number | null;
  /** Optional static bias field magnitude |B0| in mT from solver metadata. */
  readonly externalFieldMT?: number | null;
  /** Optional dominant polarization tag from solver (e.g. "ip", "oop"). */
  readonly dominantPolarization?: string | null;
  /** Optional volume-weighted dynamic L2 component participation fractions (x, y, z). */
  readonly componentParticipation?: EigenModeComponentParticipation | null;
  readonly bdmmHarmonics?: readonly BdmmHarmonic[];
  readonly bdmmBandIndex?: number;
  readonly bdmmModeIndex?: number;
  readonly bdmmEnvelopeOffsetBytes?: number;
  readonly femBdmmHarmonics?: readonly FemBdmmHarmonic[];
  /** Optional solver relative residual ||A x - lambda B x|| / ||x||. */
  readonly residualRelativeL2?: number | null;
  /** API route identity for the mode vector, usually the analysis field id. */
  readonly fieldId?: string;
  /** Physical quantity represented by the result field (e.g. `m`). */
  readonly fieldQuantityId?: string;
  readonly fieldRevision?: string;
  readonly fieldResourceKey?: string;
  readonly quantityId?: string;
  readonly snapshotId?: string;
  readonly discretization: "fdm" | "fem" | "trajectory";
  readonly hasSpatialVector: boolean;
  readonly inlineVector?: ComplexModeVector | null;
  readonly thumbnailGrid?: EigenModeThumbnailGrid | null;
}

export type EigenModeLinewidthProvenance =
  | "solver_reported"
  | "complex_eigenfrequency"
  | "effective_damping"
  | "gilbert_estimate"
  | "unavailable";

export type SignedStiffnessStatus = "solver" | "unsupported" | "shape_diagnostics";

export interface ClientVectorShapeDiagnostics {
  readonly outOfPlaneFraction: number;
  readonly inPlaneFraction: number;
  readonly veffRatio: number;
  readonly ipr: number;
  readonly maxAmplitude: number;
}

export interface ResolvedSignedStiffnessState {
  readonly status: SignedStiffnessStatus;
  readonly badge: "SOLVER" | "UNSUPPORTED" | "SHAPE DIAGNOSTICS (Client)";
  readonly terms: readonly SignedStiffnessTerm[];
  readonly shapeDiagnostics?: ClientVectorShapeDiagnostics | null;
  readonly maxAbsGHz: number;
  readonly maxAbsMT: number;
  readonly message: string | null;
}

export interface ResolvedEigensolveBundle {
  readonly modes: readonly EigenModeEntry[];
  readonly sortedModes: readonly EigenModeEntry[];
  readonly selectedMode: EigenModeEntry | null;
  readonly spectrumContext: EigenSpectrumContext;
  readonly stiffness: ResolvedSignedStiffnessState;
  readonly overlapMatrix: ModeOverlapMatrixResult | null;
  readonly loadedVectorCount: number;
  readonly activeDerivedDataset: DerivedDataset | null;
  readonly availableDerivedDatasets: readonly DerivedDataset[];
  readonly hasRealModes: boolean;
  readonly cacheScope: ModeVectorCacheScope;
}

const MU0_SI = 4 * Math.PI * 1e-7;
const EIGEN_ZERO_K_TOL = 1e-12;

export interface ReportedModeEtaCoverage {
  readonly reported: number;
  readonly total: number;
  readonly complete: boolean;
}

export function getReportedModeEtaCoverage(
  modes: readonly EigenModeEntry[],
): ReportedModeEtaCoverage {
  const reported = modes.reduce((count, mode) => count + (Number.isFinite(mode.eta) ? 1 : 0), 0);
  return { reported, total: modes.length, complete: modes.length > 0 && reported === modes.length };
}

export function getReportedModeEtaForPlot(eta: number): number | null {
  return Number.isFinite(eta) ? eta : null;
}

/**
 * Builds an illustrative, unitless modal envelope. This is not a driven
 * susceptibility or absorbed-power response: it requires complete source-
 * reported modal weights and positive, provenance-tagged linewidths, and it
 * normalizes the resulting shape to one.
 */
export function buildQualitativeFmrEnvelope(
  modes: readonly EigenModeEntry[],
  pointCount = 280,
): { readonly freqsGHz: readonly number[]; readonly relativeAmplitude: readonly number[] } | null {
  if (!getReportedModeEtaCoverage(modes).complete) return null;
  const active = modes.filter((m) => m.eta > 0);
  if (
    active.length === 0 ||
    active.some(
      (mode) =>
        !Number.isFinite(mode.frequencyGHz) ||
        !Number.isFinite(mode.linewidthFwhmGHz) ||
        mode.linewidthFwhmGHz <= 0 ||
        !mode.linewidthProvenance ||
        mode.linewidthProvenance === "unavailable",
    )
  ) {
    return null;
  }

  let minF = Number.POSITIVE_INFINITY;
  let maxF = Number.NEGATIVE_INFINITY;
  for (const mode of active) {
    if (mode.frequencyGHz < minF) minF = mode.frequencyGHz;
    if (mode.frequencyGHz > maxF) maxF = mode.frequencyGHz;
  }
  const span = Math.max(0.5, maxF - minF);
  const pad = Math.max(0.25, span * 0.08);
  const fStart = Math.max(0, minF - pad);
  const fEnd = maxF + pad;
  const nPts = Math.max(64, pointCount);
  const freqsGHz: number[] = [];
  const raw: number[] = [];
  let rawMax = 0;

  for (let i = 0; i < nPts; i += 1) {
    const f = fStart + ((fEnd - fStart) * i) / (nPts - 1);
    let val = 0;
    for (const mode of active) {
      const hwhm = mode.linewidthFwhmGHz * 0.5;
      const df = f - mode.frequencyGHz;
      val += mode.eta * ((hwhm * hwhm) / (df * df + hwhm * hwhm));
    }
    freqsGHz.push(f);
    raw.push(val);
    if (val > rawMax) rawMax = val;
  }

  if (!(rawMax > 0)) return null;
  return {
    freqsGHz,
    relativeAmplitude: raw.map((value) => value / rawMax),
  };
}

/**
 * Classifies a loaded eigenmode list into its physical wavevector regime
 * (`k = 0 · FMR`, `Dispersion f(k)`, `Fixed k`, or `Finite · FMR`).
 */
export function resolveEigenSpectrumContext(
  modes: readonly EigenModeEntry[],
): EigenSpectrumContext {
  const kMap = new Map<string, EigenSpectrumKPoint>();
  let minF = Number.POSITIVE_INFINITY;
  let maxF = Number.NEGATIVE_INFINITY;
  let externalFieldMT: number | null = null;
  let hasComponentParticipation = false;
  let hasEta = false;
  let hasFourierProjection = false;
  let fourierAxisLabel: WavevectorAxisLabel | null = null;
  let minFourierK = Number.POSITIVE_INFINITY;
  let maxFourierK = Number.NEGATIVE_INFINITY;

  for (const mode of modes) {
    if (Number.isFinite(mode.frequencyGHz)) {
      if (mode.frequencyGHz < minF) minF = mode.frequencyGHz;
      if (mode.frequencyGHz > maxF) maxF = mode.frequencyGHz;
    }
    if (externalFieldMT === null && mode.externalFieldMT != null && Number.isFinite(mode.externalFieldMT)) {
      externalFieldMT = mode.externalFieldMT;
    }
    if (mode.componentParticipation) hasComponentParticipation = true;
    if (Number.isFinite(mode.eta)) hasEta = true;
    if (mode.fourierPeak && Number.isFinite(mode.fourierPeak.peakKRadPerUm)) {
      hasFourierProjection = true;
      if (fourierAxisLabel === null) fourierAxisLabel = mode.fourierPeak.axisLabel;
      const pk = mode.fourierPeak.peakKRadPerUm;
      if (pk < minFourierK) minFourierK = pk;
      if (pk > maxFourierK) maxFourierK = pk;
    }

    const kVec = mode.kVectorRadPerM ?? null;
    const kKey =
      mode.sampleId ??
      (kVec ? kVec.map((c) => c.toFixed(6)).join(",") : `sample-${mode.sampleIndex ?? 0}`);
    if (!kMap.has(kKey)) {
      const isZero =
        kVec !== null && kVec.every((c) => Number.isFinite(c) && Math.abs(c) <= EIGEN_ZERO_K_TOL);
      const label =
        mode.sampleLabel && mode.sampleLabel.trim().length > 0
          ? mode.sampleLabel.trim()
          : isZero
            ? "Γ"
            : kVec
              ? `(${(kVec[0] * 1e-6).toFixed(2)}, ${(kVec[1] * 1e-6).toFixed(2)}, ${(kVec[2] * 1e-6).toFixed(2)}) rad/μm`
              : mode.sampleId ?? "Sample 0";
      kMap.set(kKey, {
        sampleId: kKey,
        sampleIndex: mode.sampleIndex ?? kMap.size,
        label,
        kVector: kVec,
        pathS: mode.pathS ?? (kVec ? Math.hypot(kVec[0], kVec[1], kVec[2]) : kMap.size),
        hasPhysicalPathS: mode.pathS != null && Number.isFinite(mode.pathS),
      });
    } else if (mode.pathS != null && Number.isFinite(mode.pathS)) {
      const current = kMap.get(kKey)!;
      if (!current.hasPhysicalPathS) {
        kMap.set(kKey, { ...current, pathS: mode.pathS, hasPhysicalPathS: true });
      }
    }
  }

  const kPoints = Array.from(kMap.values()).sort((a, b) => a.sampleIndex - b.sampleIndex);
  const sampleCount = kPoints.length;
  const freqRangeGHz: readonly [number, number] | null =
    Number.isFinite(minF) && Number.isFinite(maxF) ? [minF, maxF] : null;
  const fourierKRangeRadPerUm: readonly [number, number] | null =
    hasFourierProjection && Number.isFinite(minFourierK) && Number.isFinite(maxFourierK)
      ? [minFourierK, maxFourierK]
      : null;
  const fieldPart =
    externalFieldMT !== null ? `B₀ = ${formatEigenNumber(externalFieldMT, 1, "mT")}` : null;
  const freqPart = freqRangeGHz
    ? `${formatEigenNumber(freqRangeGHz[0], 2)}–${formatEigenNumber(freqRangeGHz[1], 2, "GHz")}`
    : null;
  const fourierRangePart =
    fourierKRangeRadPerUm && fourierAxisLabel
      ? `FT ${fourierAxisLabel}* ∈ [${formatSignedWavevectorScalar(fourierKRangeRadPerUm[0], 1)}, ${formatSignedWavevectorScalar(fourierKRangeRadPerUm[1], 1)}] rad/μm`
      : null;

  if (sampleCount > 1) {
    const pathLabels = kPoints
      .map((p) => p.label)
      .filter((l, idx, arr) => idx === 0 || idx === arr.length - 1 || l !== arr[idx - 1]);
    const pathStr =
      pathLabels.length >= 2 && pathLabels.length <= 5
        ? pathLabels.join(" → ")
        : `${sampleCount} k-points`;
    return {
      kind: "dispersion",
      shortBadge: "Dispersion f(k)",
      title: "Eigenmode Dispersion · f(k)",
      subtitle: [pathStr, fieldPart, `${modes.length} modes`, freqPart].filter(Boolean).join(" · "),
      sampleCount,
      kPoints,
      externalFieldMT,
      freqRangeGHz,
      hasComponentParticipation,
      hasEta,
      hasFourierProjection,
      fourierAxisLabel,
      fourierKRangeRadPerUm,
      hasWavevectorData: true,
    };
  }

  const onlyK = kPoints[0] ?? null;
  const isZeroK =
    onlyK?.kVector != null &&
    onlyK.kVector.every((c) => Number.isFinite(c) && Math.abs(c) <= EIGEN_ZERO_K_TOL);
  const isGammaLabel =
    onlyK?.label != null && (onlyK.label === "Γ" || onlyK.label.toLowerCase() === "gamma");

  if (isZeroK || isGammaLabel) {
    if (hasFourierProjection) {
      return {
        kind: "k0_fmr",
        shortBadge: "k = 0 · FT k-proj",
        title: "Eigenmode Spectrum · k = 0 (Spatial FT k-projection)",
        subtitle: [fourierRangePart, fieldPart, `${modes.length} modes`, freqPart]
          .filter(Boolean)
          .join(" · "),
        sampleCount: 1,
        kPoints,
        externalFieldMT,
        freqRangeGHz,
        hasComponentParticipation,
        hasEta,
        hasFourierProjection: true,
        fourierAxisLabel,
        fourierKRangeRadPerUm,
        hasWavevectorData: true,
      };
    }
    return {
      kind: "k0_fmr",
      shortBadge: "k = 0 · FMR",
      title: "Eigenmode Spectrum · k = 0 (Γ · FMR)",
      subtitle: ["Uniform Bloch k = 0 (Γ)", fieldPart, `${modes.length} modes`, freqPart]
        .filter(Boolean)
        .join(" · "),
      sampleCount: 1,
      kPoints,
      externalFieldMT,
      freqRangeGHz,
      hasComponentParticipation,
      hasEta,
      hasFourierProjection: false,
      fourierAxisLabel: null,
      fourierKRangeRadPerUm: null,
      hasWavevectorData: false,
    };
  }

  if (onlyK?.kVector != null) {
    return {
      kind: "fixed_k",
      shortBadge: "Fixed k",
      title: `Eigenmode Spectrum · Fixed k (${onlyK.label})`,
      subtitle: [`Single Bloch k = ${onlyK.label}`, fieldPart, `${modes.length} modes`, freqPart]
        .filter(Boolean)
        .join(" · "),
      sampleCount: 1,
      kPoints,
      externalFieldMT,
      freqRangeGHz,
      hasComponentParticipation,
      hasEta,
      hasFourierProjection,
      fourierAxisLabel,
      fourierKRangeRadPerUm,
      hasWavevectorData: true,
    };
  }

  if (hasFourierProjection) {
    return {
      kind: "finite_fmr",
      shortBadge: "k = 0 · FT k-proj",
      title: "Eigenmode Spectrum · k = 0 (Spatial FT k-projection)",
      subtitle: [fourierRangePart, fieldPart, `${modes.length} modes`, freqPart]
        .filter(Boolean)
        .join(" · "),
      sampleCount,
      kPoints,
      externalFieldMT,
      freqRangeGHz,
      hasComponentParticipation,
      hasEta,
      hasFourierProjection: true,
      fourierAxisLabel,
      fourierKRangeRadPerUm,
      hasWavevectorData: true,
    };
  }

  return {
    kind: modes.length > 0 ? "finite_fmr" : "generic",
    shortBadge: modes.length > 0 ? "Eigenmodes" : "No Spectrum",
    title: "Eigenmode Spectrum",
    subtitle: [fieldPart, `${modes.length} modes`, freqPart].filter(Boolean).join(" · "),
    sampleCount,
    kPoints,
    externalFieldMT,
    freqRangeGHz,
    hasComponentParticipation,
    hasEta,
    hasFourierProjection: false,
    fourierAxisLabel: null,
    fourierKRangeRadPerUm: null,
    hasWavevectorData: false,
  };
}

export interface EigenDispersionChartPoint {
  readonly x: number;
  readonly mode: EigenModeEntry;
}

export interface EigenDispersionChartBranch {
  readonly branchId: string;
  readonly points: readonly EigenDispersionChartPoint[];
}

export interface EigenDispersionChartData {
  readonly usesPhysicalPath: boolean;
  readonly branches: readonly EigenDispersionChartBranch[];
}

/** Group modes by solver branch identity and retain physical path coordinates when published. */
export function buildEigenDispersionChartData(
  modes: readonly EigenModeEntry[],
  kPoints: readonly EigenSpectrumKPoint[],
): EigenDispersionChartData {
  const samplePositionByIndex = new Map<number, number>();
  const physicalPathByIndex = new Map<number, number>();
  kPoints.forEach((point, position) => {
    samplePositionByIndex.set(point.sampleIndex, position);
    if (point.hasPhysicalPathS && Number.isFinite(point.pathS)) {
      physicalPathByIndex.set(point.sampleIndex, point.pathS / 1e6);
    }
  });
  const usesPhysicalPath =
    kPoints.length > 1 &&
    kPoints.every((point) => point.hasPhysicalPathS && Number.isFinite(point.pathS)) &&
    modes.every((mode) =>
      physicalPathByIndex.has(mode.sampleIndex ?? 0) ||
      (mode.pathS != null && Number.isFinite(mode.pathS)),
    );
  const byBranch = new Map<string, EigenDispersionChartPoint[]>();
  for (const mode of modes) {
    const branchId = mode.branchId?.trim() || `mode-index:${mode.modeIndex}`;
    const sampleIndex = mode.sampleIndex ?? 0;
    const x = usesPhysicalPath
      ? mode.pathS != null && Number.isFinite(mode.pathS)
        ? mode.pathS / 1e6
        : (physicalPathByIndex.get(sampleIndex) ?? Number.NaN)
      : (samplePositionByIndex.get(sampleIndex) ?? sampleIndex);
    if (!Number.isFinite(x)) continue;
    const points = byBranch.get(branchId) ?? [];
    points.push({ x, mode });
    byBranch.set(branchId, points);
  }
  const branches = Array.from(byBranch.entries())
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([branchId, points]) => ({
      branchId,
      points: points.sort(
        (a, b) => a.x - b.x || (a.mode.sampleIndex ?? 0) - (b.mode.sampleIndex ?? 0),
      ),
    }));
  return { usesPhysicalPath, branches };
}

/**
 * Sorts eigenmodes deterministically by `f | eta_nu | V_eff/V | alpha_eff`.
 */
export function sortEigenModes(
  modes: readonly EigenModeEntry[],
  sortBy: EigenModeSortKey,
): EigenModeEntry[] {
  const copy = [...modes];
  const sampleKeys = new Set<string>();
  for (const mode of modes) {
    sampleKeys.add(mode.sampleId ?? `sample-${mode.sampleIndex ?? 0}`);
    if (sampleKeys.size > 1) break;
  }
  const isMultiK = sampleKeys.size > 1;
  const finDesc = (a: number, b: number) => {
    const fa = Number.isFinite(a) ? a : Number.NEGATIVE_INFINITY;
    const fb = Number.isFinite(b) ? b : Number.NEGATIVE_INFINITY;
    return fb - fa;
  };
  const finAsc = (a: number, b: number) => {
    const fa = Number.isFinite(a) ? a : Number.POSITIVE_INFINITY;
    const fb = Number.isFinite(b) ? b : Number.POSITIVE_INFINITY;
    return fa - fb;
  };
  copy.sort((a, b) => {
    if (sortBy === "wavevector") {
      const ka = getModeWavevectorSortKey({
        kVectorRadPerM: a.kVectorRadPerM,
        fourierPeak: a.fourierPeak,
        pathS: a.pathS,
        sampleIndex: a.sampleIndex,
        isMultiK,
      });
      const kb = getModeWavevectorSortKey({
        kVectorRadPerM: b.kVectorRadPerM,
        fourierPeak: b.fourierPeak,
        pathS: b.pathS,
        sampleIndex: b.sampleIndex,
        isMultiK,
      });
      return finAsc(ka, kb) || a.frequencyGHz - b.frequencyGHz || a.modeIndex - b.modeIndex;
    }
    if (sortBy === "eta") {
      return finDesc(a.eta, b.eta) || a.frequencyGHz - b.frequencyGHz;
    }
    if (sortBy === "veff") {
      return finAsc(a.veffRatio, b.veffRatio) || a.frequencyGHz - b.frequencyGHz;
    }
    if (sortBy === "alpha_eff") {
      return finAsc(a.alphaEff, b.alphaEff) || a.frequencyGHz - b.frequencyGHz;
    }
    return a.frequencyGHz - b.frequencyGHz || a.modeIndex - b.modeIndex;
  });
  return copy;
}

/** Builds a canonical `ActiveResultFieldRef` for loading a mode into Analyze 2D / 3D / Mode A vs B. */
export function buildModeFieldRef(
  mode: EigenModeEntry,
  sourceId: string,
): ActiveResultFieldRef {
  const isBlochNonZero =
    mode.kVectorRadPerM != null && !isZeroWavevector(mode.kVectorRadPerM);
  const resolvedKVector = isBlochNonZero
    ? mode.kVectorRadPerM
    : mode.fourierPeak
      ? mode.fourierPeak.peakKVectorRadPerM
      : mode.kVectorRadPerM;
  const kProvenance: "bloch" | "fourier-peak" | undefined = isBlochNonZero
    ? "bloch"
    : mode.fourierPeak
      ? "fourier-peak"
      : mode.kVectorRadPerM
        ? "bloch"
        : undefined;
  const wavevectorLabel = formatModeWavevectorBadge({
    kVectorRadPerM: mode.kVectorRadPerM,
    sampleLabel: mode.sampleLabel,
    fourierPeak: mode.fourierPeak,
    isMultiK: mode.sampleIndex != null && (mode.sampleIndex > 0 || Boolean(mode.sampleLabel)),
    compact: false,
    includeK0Context: false,
  });

  return {
    id: `eigen-mode:${mode.id}`,
    sourceId,
    sourceKind: "eigen-mode",
    discretization: mode.discretization,
    label: `${mode.label} (${formatEigenNumber(mode.frequencyGHz, 2, "GHz")})`,
    ...(mode.runId ? { runId: mode.runId } : {}),
    ...(mode.folderPath ? { folderPath: mode.folderPath } : {}),
    ...(mode.stageId ? { stageId: mode.stageId } : {}),
    ...(mode.datasetId ? { datasetId: mode.datasetId } : {}),
    ...(mode.datasetRevision ? { datasetRevision: mode.datasetRevision } : {}),
    ...(mode.hasSpatialVector && mode.quantityId ? { quantityId: mode.quantityId } : {}),
    ...(mode.hasSpatialVector && mode.fieldId ? { fieldId: mode.fieldId } : {}),
    ...(mode.hasSpatialVector && mode.fieldQuantityId
      ? { fieldQuantityId: mode.fieldQuantityId }
      : {}),
    ...(mode.hasSpatialVector && mode.fieldRevision
      ? { fieldRevision: mode.fieldRevision }
      : {}),
    ...(mode.hasSpatialVector && mode.fieldResourceKey
      ? { fieldResourceKey: mode.fieldResourceKey }
      : {}),
    ...(mode.hasSpatialVector && mode.snapshotId ? { snapshotId: mode.snapshotId } : {}),
    ...(mode.sampleIndex != null ? { sampleIndex: mode.sampleIndex } : {}),
    modeIndex: mode.modeIndex,
    modeId: mode.id,
    frequencyHz: mode.frequencyGHz * 1e9,
    ...(resolvedKVector ? { kVectorRadPerM: resolvedKVector } : {}),
    ...(wavevectorLabel ? { wavevectorLabel } : {}),
    ...(kProvenance ? { kProvenance } : {}),
    representation: "amplitude",
    showNodes: true,
    showArrows: false,
    plane: "xy",
    sliceFraction: 0.5,
  };
}

type EigenModeFieldSelection = Pick<
  ActiveResultFieldRef,
  "sourceKind" | "datasetId" | "stageId" | "modeId" | "modeIndex" | "sampleIndex"
>;

/** Reconciles legacy mode aliases only within a compatible dataset and sample. */
export function findEigenModeForFieldRef(
  modes: readonly EigenModeEntry[],
  ref: EigenModeFieldSelection,
): EigenModeEntry | undefined {
  if (ref.sourceKind !== "eigen-mode") return undefined;
  const candidates = modes.filter((mode) =>
    (!ref.stageId || !mode.stageId || ref.stageId === mode.stageId) &&
    (!ref.datasetId || !mode.datasetId || ref.datasetId === mode.datasetId) &&
    (ref.sampleIndex == null || ref.sampleIndex === (mode.sampleIndex ?? 0)),
  );
  const exact = candidates.filter((mode) => mode.id === ref.modeId);
  if (exact.length > 0) return exact.length === 1 ? exact[0] : undefined;
  const byIndex = candidates.filter((mode) => mode.modeIndex === ref.modeIndex);
  return byIndex.length === 1 ? byIndex[0] : undefined;
}

/** Loads a single mode thumbnail click into `analysisContextStore.setActiveResultFieldRef`. */
export function selectEigenModeIntoContext(
  mode: EigenModeEntry,
  store: AnalysisContextStore,
  expectedSourceId?: string,
): ActiveResultFieldRef {
  const currentSourceId = store.get().activeSource?.id;
  const sourceId = expectedSourceId ?? currentSourceId ?? mode.runId ?? "eigensolve";
  const ref = buildModeFieldRef(mode, sourceId);
  if (expectedSourceId !== undefined && currentSourceId !== expectedSourceId) {
    return ref;
  }
  const kVec = ref.kVectorRadPerM;
  store.setActiveResultFieldRef(ref);
  store.patchFocus({
    modeId: mode.id,
    ...(mode.sampleIndex != null ? { sampleIndex: mode.sampleIndex } : {}),
    frequencyHz: mode.frequencyGHz * 1e9,
    ...(kVec ? { kRadPerM: [kVec[0], kVec[1]] as readonly [number, number] } : {}),
  });
  return ref;
}

/**
 * Opens `Mode A vs B` side-by-side comparison from an overlap matrix cell `(i, j)` click
 * via `analysisContextStore.setComparisonFieldRefs(refA, refB, { activateCompareAB: true })`.
 */
export function openOverlapComparisonPair(
  modeA: EigenModeEntry,
  modeB: EigenModeEntry,
  store: AnalysisContextStore,
): { readonly primary: ActiveResultFieldRef; readonly secondary: ActiveResultFieldRef } {
  const sourceId = store.get().activeSource?.id ?? modeA.runId ?? "eigensolve";
  const primary = buildModeFieldRef(modeA, sourceId);
  const secondary = buildModeFieldRef(modeB, sourceId);
  store.setComparisonFieldRefs(primary, secondary, { activateCompareAB: true });
  store.patchFocus({
    modeId: modeA.id,
    frequencyHz: modeA.frequencyGHz * 1e9,
  });
  return { primary, secondary };
}

/**
 * Computes strictly dimensionless spatial shape diagnostics from a loaded `ComplexModeVector`
 * (out-of-plane / in-plane dynamic power fractions, localization `V_eff / V`, IPR, and peak
 * amplitude) — NEVER fabricating GHz or mT interaction stiffness values without solver operators.
 */
export function computeClientVectorShapeDiagnostics(
  vector: ComplexModeVector,
  weights?: ArrayLike<number> | null,
): ClientVectorShapeDiagnostics {
  const nPts = Math.min(
    vector.reX.length,
    vector.imX.length,
    vector.reY.length,
    vector.imY.length,
    vector.reZ.length,
    vector.imZ.length,
  );
  let sumM2 = 0;
  let sumOop = 0;
  let maxAmpSq = 0;
  for (let i = 0; i < nPts; i++) {
    const w = weights && i < weights.length ? Math.max(0, weights[i]!) : 1;
    const rx = vector.reX[i]!;
    const ix = vector.imX[i]!;
    const ry = vector.reY[i]!;
    const iy = vector.imY[i]!;
    const rz = vector.reZ[i]!;
    const iz = vector.imZ[i]!;
    const m2 = rx * rx + ix * ix + ry * ry + iy * iy + rz * rz + iz * iz;
    sumM2 += w * m2;
    sumOop += w * (rz * rz + iz * iz);
    if (m2 > maxAmpSq) maxAmpSq = m2;
  }
  const outOfPlaneFraction = sumM2 > 1e-30 ? Math.max(0, Math.min(1, sumOop / sumM2)) : 0;
  const loc = computeModeLocalization(vector, weights);
  return {
    outOfPlaneFraction,
    inPlaneFraction: 1 - outOfPlaneFraction,
    veffRatio: loc.veffRatio,
    ipr: loc.ipr,
    maxAmplitude: Math.sqrt(maxAmpSq),
  };
}

/**
 * Decision 2B & `frontend.md` §9 Signed Dynamic Stiffness Resolver:
 * - Never fabricates GHz or mT stiffness numbers when solver operators are absent!
 * - Returns `solver` when `mode.serverStiffness` is published by the backend.
 * - When `allowClientEstimate` is enabled AND a complex vector is loaded, surfaces ONLY
 *   dimensionless vector shape diagnostics (`shape_diagnostics`) with zero GHz/mT claims.
 */
export function resolveSignedStiffnessState(
  mode: EigenModeEntry | null,
  loadedVector: ComplexModeVector | undefined,
  options: {
    readonly allowClientEstimate: boolean;
    readonly material: MagnonicsMaterialParams;
  },
): ResolvedSignedStiffnessState {
  const gamma = options.material.gamma ?? DEFAULT_GAMMA_GHZ_PER_T;

  if (!mode) {
    return {
      status: "unsupported",
      badge: "UNSUPPORTED",
      terms: [],
      shapeDiagnostics: null,
      maxAbsGHz: 1,
      maxAbsMT: 1,
      message: "Select an eigenmode to inspect signed dynamic stiffness ΔEν,I.",
    };
  }

  // 1. Server-published signed stiffness breakdown (exact solver provenance)
  if (mode.serverStiffness) {
    const terms = buildSignedStiffnessBreakdown(mode.serverStiffness, gamma);
    if (terms.length > 0) {
      let maxAbsGHz = 0.01;
      let maxAbsMT = 0.1;
      for (const term of terms) {
        if (Math.abs(term.valueGHz) > maxAbsGHz) maxAbsGHz = Math.abs(term.valueGHz);
        if (Math.abs(term.valueMT) > maxAbsMT) maxAbsMT = Math.abs(term.valueMT);
      }
      return {
        status: "solver",
        badge: "SOLVER",
        terms,
        shapeDiagnostics: null,
        maxAbsGHz,
        maxAbsMT,
        message: null,
      };
    }
  }

  // 2. Absent solver stiffness: stay strictly `unsupported` unless user opts into dimensionless shape diagnostics
  if (!options.allowClientEstimate) {
    return {
      status: "unsupported",
      badge: "UNSUPPORTED",
      terms: [],
      shapeDiagnostics: null,
      maxAbsGHz: 1,
      maxAbsMT: 1,
      message:
        "Server signed dynamic stiffness ΔEν,I is unsupported for this run. No GHz/mT energy claims fabricated. Enable client shape diagnostics to inspect dimensionless mode-vector fractions.",
    };
  }

  const vec = loadedVector ?? mode.inlineVector ?? undefined;
  if (!vec) {
    return {
      status: "unsupported",
      badge: "UNSUPPORTED",
      terms: [],
      shapeDiagnostics: null,
      maxAbsGHz: 1,
      maxAbsMT: 1,
      message:
        "Client shape diagnostics require a loaded spatial mode vector. Load modes in the bounded cache first.",
    };
  }

  const shapeDiagnostics = computeClientVectorShapeDiagnostics(vec, mode.weights);

  return {
    status: "shape_diagnostics",
    badge: "SHAPE DIAGNOSTICS (Client)",
    terms: [],
    shapeDiagnostics,
    maxAbsGHz: 1,
    maxAbsMT: 1,
    message:
      "Solver interaction stiffness operators ΔEν,I (GHz/mT) are unavailable for this run; showing dimensionless eigenvector shape diagnostics only.",
  };
}

/**
 * Generates an amplitude thumbnail grid directly from a `ComplexModeVector`
 * (or synthesizes a clean 2D preview grid when point count is a near-square).
 */
export function buildThumbnailGridFromVector(vec: ComplexModeVector): EigenModeThumbnailGrid | null {
  const n = Math.min(vec.reX.length, vec.imX.length, vec.reY.length, vec.imY.length);
  if (n < 4) return null;
  const side = Math.max(2, Math.floor(Math.sqrt(n)));
  const nu = side;
  const nv = side;
  const amplitude = new Float64Array(nu * nv);
  for (let i = 0; i < nu * nv; i++) {
    const rx = vec.reX[i] ?? 0;
    const ix = vec.imX[i] ?? 0;
    const ry = vec.reY[i] ?? 0;
    const iy = vec.imY[i] ?? 0;
    const rz = vec.reZ[i] ?? 0;
    const iz = vec.imZ[i] ?? 0;
    amplitude[i] = Math.sqrt(rx * rx + ix * ix + ry * ry + iy * iy + rz * rz + iz * iz);
  }
  return { nu, nv, amplitude };
}

export interface NativeEigenModeParseContext {
  readonly runId?: string;
  readonly folderPath?: string;
  readonly stageId?: string;
  readonly discretization?: "fdm" | "fem" | "trajectory";
}

function parseSingleNativeModeRecord(
  raw: Record<string, unknown>,
  idx: number,
  ctx: NativeEigenModeParseContext,
  femBdmm = false,
): EigenModeEntry | null {
  const freqGHz =
    typeof raw.frequencyGHz === "number" && Number.isFinite(raw.frequencyGHz)
      ? raw.frequencyGHz
      : typeof raw.frequency_ghz === "number" && Number.isFinite(raw.frequency_ghz)
        ? raw.frequency_ghz
        : typeof raw.frequency_real_hz === "number" && Number.isFinite(raw.frequency_real_hz)
          ? raw.frequency_real_hz * 1e-9
          : typeof raw.frequency_hz === "number" && Number.isFinite(raw.frequency_hz)
            ? raw.frequency_hz * 1e-9
            : Number.NaN;
  if (!Number.isFinite(freqGHz)) return null;

  // Map solver `frequency_imag_hz` -> GHz while preserving explicit lossless `0` vs missing `null`
  const imagFreq =
    typeof raw.imaginaryFrequencyGHz === "number" && Number.isFinite(raw.imaginaryFrequencyGHz)
      ? raw.imaginaryFrequencyGHz
      : typeof raw.frequency_imag_hz === "number" && Number.isFinite(raw.frequency_imag_hz)
        ? raw.frequency_imag_hz * 1e-9
        : null;

  const rawAlphaEff =
    typeof raw.alphaEff === "number" && Number.isFinite(raw.alphaEff)
      ? raw.alphaEff
      : typeof raw.alpha_eff === "number" && Number.isFinite(raw.alpha_eff)
        ? raw.alpha_eff
        : typeof raw.effective_damping === "number" && Number.isFinite(raw.effective_damping)
          ? raw.effective_damping
          : null;
  const alphaEff = imagFreq != null && freqGHz > 0
    ? Math.abs(imagFreq) / freqGHz
    : rawAlphaEff ?? Number.NaN;

  const reportedLinewidth =
    typeof raw.linewidthFwhmGHz === "number" && Number.isFinite(raw.linewidthFwhmGHz)
      ? raw.linewidthFwhmGHz
      : typeof raw.linewidth_ghz === "number" && Number.isFinite(raw.linewidth_ghz)
        ? raw.linewidth_ghz
        : null;
  const lw = reportedLinewidth ?? (
    imagFreq != null ? 2 * Math.abs(imagFreq) : 2 * alphaEff * freqGHz
  );
  const linewidthProvenance: EigenModeLinewidthProvenance =
    reportedLinewidth != null
      ? "solver_reported"
      : imagFreq != null
        ? "complex_eigenfrequency"
        : rawAlphaEff != null
          ? "effective_damping"
          : "unavailable";

  const gammaRadPerNs = Number.isFinite(alphaEff) ? 2 * Math.PI * freqGHz * alphaEff : Number.NaN;
  const qualityFactor = !Number.isFinite(lw)
    ? Number.NaN
    : lw > 0
      ? freqGHz / lw
      : Number.POSITIVE_INFINITY;
  const lifetimeNs = !Number.isFinite(gammaRadPerNs)
    ? Number.NaN
    : gammaRadPerNs > 0
      ? 1 / gammaRadPerNs
      : Number.POSITIVE_INFINITY;

  const fieldRef =
    raw.field_ref && typeof raw.field_ref === "object"
      ? (raw.field_ref as Record<string, unknown>)
      : null;

  const sampleIndex =
    typeof raw.sample_index === "number" && Number.isFinite(raw.sample_index)
      ? Math.trunc(raw.sample_index)
      : typeof raw.sampleIndex === "number" && Number.isFinite(raw.sampleIndex)
        ? Math.trunc(raw.sampleIndex)
        : undefined;
  const sampleId =
    typeof raw.sample_id === "string" && raw.sample_id.trim().length > 0
      ? raw.sample_id.trim()
      : typeof raw.sampleId === "string" && raw.sampleId.trim().length > 0
        ? raw.sampleId.trim()
        : undefined;
  const branchId =
    typeof raw.branch_id === "string" && raw.branch_id.trim().length > 0
      ? raw.branch_id.trim()
      : typeof raw.branch_id === "number" && Number.isSafeInteger(raw.branch_id)
        ? String(raw.branch_id)
        : typeof raw.branchId === "string" && raw.branchId.trim().length > 0
          ? raw.branchId.trim()
          : undefined;
  const rawKVec =
    raw.k_rad_per_m ??
    raw.k_vector_rad_per_m ??
    raw.wavevector_rad_per_m ??
    raw.k_vector ??
    raw.wavevector_kf ??
    raw.kVectorRadPerM;
  const kVectorRadPerM: readonly [number, number, number] | undefined =
    Array.isArray(rawKVec) &&
    rawKVec.length >= 3 &&
    rawKVec.slice(0, 3).every((v) => typeof v === "number" && Number.isFinite(v))
      ? [Number(rawKVec[0]), Number(rawKVec[1]), Number(rawKVec[2])]
      : undefined;
  const sampleLabel =
    typeof raw.sample_label === "string" && raw.sample_label.trim().length > 0
      ? raw.sample_label.trim()
      : null;
  const pathS =
    typeof raw.path_s === "number" && Number.isFinite(raw.path_s) ? raw.path_s : null;
  const rawExtField = raw.external_field_a_per_m;
  const externalFieldMT =
    Array.isArray(rawExtField) &&
    rawExtField.length === 3 &&
    rawExtField.every((v) => typeof v === "number" && Number.isFinite(v))
      ? Math.hypot(
          rawExtField[0] as number,
          rawExtField[1] as number,
          rawExtField[2] as number,
        ) *
        MU0_SI *
        1e3
      : null;
  const dominantPolarization =
    typeof raw.dominant_polarization === "string" && raw.dominant_polarization.length > 0
      ? raw.dominant_polarization
      : null;
  const rawCompPart =
    raw.component_participation && typeof raw.component_participation === "object"
      ? (raw.component_participation as Record<string, unknown>)
      : null;
  const compGlobal =
    rawCompPart?.global && typeof rawCompPart.global === "object"
      ? (rawCompPart.global as Record<string, unknown>)
      : rawCompPart;
  const componentParticipation: EigenModeComponentParticipation | null =
    compGlobal &&
    typeof compGlobal.x === "number" &&
    Number.isFinite(compGlobal.x) &&
    typeof compGlobal.y === "number" &&
    Number.isFinite(compGlobal.y) &&
    typeof compGlobal.z === "number" &&
    Number.isFinite(compGlobal.z)
      ? { x: compGlobal.x, y: compGlobal.y, z: compGlobal.z }
      : null;
  const qualityRec =
    raw.quality && typeof raw.quality === "object"
      ? (raw.quality as Record<string, unknown>)
      : null;
  const residualRelativeL2 =
    typeof raw.residual_relative_l2 === "number" && Number.isFinite(raw.residual_relative_l2)
      ? raw.residual_relative_l2
      : typeof qualityRec?.residual_relative_l2 === "number" &&
          Number.isFinite(qualityRec.residual_relative_l2)
        ? qualityRec.residual_relative_l2
        : null;

  const modeIndex =
    typeof raw.modeIndex === "number"
      ? raw.modeIndex
      : typeof raw.raw_mode_index === "number"
        ? raw.raw_mode_index
        : typeof raw.mode_index === "number"
          ? raw.mode_index
          : typeof raw.display_index === "number"
            ? raw.display_index
            : idx;

  const id =
    typeof raw.id === "string" && raw.id.length > 0
      ? raw.id
      : typeof raw.mode_id === "string" && raw.mode_id.length > 0
        ? raw.mode_id
        : typeof raw.item_id === "string" && raw.item_id.length > 0
          ? raw.item_id
          : sampleIndex != null
            ? `sample-${sampleIndex}:mode-${modeIndex}`
            : `mode-${idx}`;

  const label =
    typeof raw.label === "string" && raw.label.length > 0
      ? raw.label
      : typeof raw.dominant_polarization === "string" && raw.dominant_polarization.length > 0
        ? `Mode ${modeIndex} (${raw.dominant_polarization})`
        : `Mode ${modeIndex + 1}`;

  const rawModeFieldId =
    typeof raw.mode_field_id === "string" && raw.mode_field_id.length > 0
      ? raw.mode_field_id
      : null;
  const fieldRefFieldId =
    typeof fieldRef?.field_id === "string" && fieldRef.field_id.length > 0
      ? fieldRef.field_id
      : null;
  const fieldId =
    typeof raw.fieldId === "string" && raw.fieldId.length > 0
      ? raw.fieldId
      : typeof raw.field_id === "string" && raw.field_id.length > 0
        ? raw.field_id
        : fieldRefFieldId ?? rawModeFieldId ?? undefined;
  const fieldQuantityId =
    typeof raw.fieldQuantityId === "string" && raw.fieldQuantityId.length > 0
      ? raw.fieldQuantityId
      : typeof fieldRef?.quantity_id === "string" && fieldRef.quantity_id.length > 0
        ? fieldRef.quantity_id
        : undefined;
  const fieldRevision =
    typeof raw.fieldRevision === "string" && raw.fieldRevision.length > 0
      ? raw.fieldRevision
      : typeof fieldRef?.field_revision === "string" && fieldRef.field_revision.length > 0
        ? fieldRef.field_revision
        : undefined;
  const fieldResourceKey =
    typeof raw.fieldResourceKey === "string" && raw.fieldResourceKey.length > 0
      ? raw.fieldResourceKey
      : typeof raw.mode_field_resource_key === "string" && raw.mode_field_resource_key.length > 0
        ? raw.mode_field_resource_key
        : typeof fieldRef?.resource_key === "string" && fieldRef.resource_key.length > 0
          ? fieldRef.resource_key
          : undefined;
  const fieldResourceQuery = fieldResourceKey
    ? parseCanonicalFieldVectorResourceKey(fieldResourceKey)
    : null;
  const isAnalysisModeFieldId = (value: string | null): value is string =>
    Boolean(
      value &&
        (value.startsWith("analysis:eigen:") || value.startsWith("analysis:frequency-response:")),
    );
  const directAnalysisFieldId = isAnalysisModeFieldId(fieldId ?? rawModeFieldId)
    ? (fieldId ?? rawModeFieldId)
    : isAnalysisModeFieldId(fieldRefFieldId)
      ? fieldRefFieldId
      : null;

  // For analysis eigenmode/frequency-response fields (`analysis:eigen:...`), the
  // run-scoped field endpoint routes directly on `:quantity_id = field_id` (NOT
  // `quantity_id=m&snapshot_id=analysis:eigen:...`, which is reserved for hysteresis snapshots).
  const quantityId =
    typeof raw.quantityId === "string" && raw.quantityId.length > 0
      ? raw.quantityId
      : fieldResourceQuery?.quantityId
        ? fieldResourceQuery.quantityId
        : directAnalysisFieldId
        ? directAnalysisFieldId
        : rawModeFieldId
          ? rawModeFieldId
          : fieldQuantityId
            ? fieldQuantityId
            : undefined;

  const snapshotId =
    typeof raw.snapshotId === "string" && raw.snapshotId.length > 0
      ? raw.snapshotId
      : typeof raw.snapshot_id === "string" && raw.snapshot_id.length > 0
        ? raw.snapshot_id
        : fieldResourceQuery?.snapshotId ??
          (directAnalysisFieldId ? undefined : fieldRefFieldId ?? undefined);

  const meshRef =
    fieldRef?.mesh_ref && typeof fieldRef.mesh_ref === "object"
      ? (fieldRef.mesh_ref as Record<string, unknown>)
      : null;
  const meshId =
    typeof raw.meshId === "string"
      ? raw.meshId
      : typeof raw.source_mesh_topology_sha256 === "string"
        ? raw.source_mesh_topology_sha256
        : typeof meshRef?.topology_fingerprint === "string"
          ? meshRef.topology_fingerprint
          : typeof meshRef?.mesh_id === "string"
            ? meshRef.mesh_id
            : null;

  const fieldRefStatus =
    typeof fieldRef?.status === "string" ? fieldRef.status.trim().toLowerCase() : null;
  const hasSpatialVector =
    typeof raw.hasSpatialVector === "boolean"
      ? raw.hasSpatialVector
      : typeof raw.mode_field_available === "boolean"
        ? raw.mode_field_available
        : Boolean(
            raw.inlineVector ||
              (fieldRefStatus === "ready" && (fieldId || fieldResourceKey)),
          );

  const serverStiffness =
    raw.serverStiffness && typeof raw.serverStiffness === "object"
      ? (raw.serverStiffness as SignedStiffnessInput)
      : raw.stiffness && typeof raw.stiffness === "object"
        ? (raw.stiffness as SignedStiffnessInput)
        : null;

  const m0Dir =
    Array.isArray(raw.m0Dir) && raw.m0Dir.length === 3
      ? ([Number(raw.m0Dir[0]), Number(raw.m0Dir[1]), Number(raw.m0Dir[2])] as readonly [
          number,
          number,
          number,
        ])
      : null;

  const runId = typeof raw.runId === "string" ? raw.runId : ctx.runId;
  const folderPath = typeof raw.folderPath === "string" ? raw.folderPath : ctx.folderPath;
  const stageId =
    typeof raw.stageId === "string"
      ? raw.stageId
      : fieldResourceQuery?.stageId ?? ctx.stageId;
  const discretization =
    raw.discretization === "fdm" || raw.discretization === "fem" || raw.discretization === "trajectory"
      ? raw.discretization
      : (ctx.discretization ?? "fem");

  const reportedEta = typeof raw.eta === "number" && Number.isFinite(raw.eta);
  const bdmmHarmonics = parseBdmmHarmonics(raw.harmonics);
  const femBdmmHarmonics = femBdmm ? parseFemBdmmHarmonics(raw.bloch_harmonics) : undefined;
  const bdmmModeIndex = bdmmHarmonics && typeof raw.mode_index === "number" && Number.isSafeInteger(raw.mode_index) && raw.mode_index >= 0
    ? raw.mode_index : undefined;
  const bdmmEnvelopeOffsetBytes = bdmmHarmonics && typeof raw.envelope_offset_bytes === "number" &&
    Number.isSafeInteger(raw.envelope_offset_bytes) && raw.envelope_offset_bytes >= 0 && raw.envelope_offset_bytes % 16 === 0
    ? raw.envelope_offset_bytes : undefined;
  const bdmmBandIndex = typeof raw.band_index === "number" && Number.isSafeInteger(raw.band_index) && raw.band_index >= 0
    ? raw.band_index : undefined;

  return {
    id,
    modeIndex,
    label: bdmmModeIndex === undefined ? label : `Mode ${bdmmModeIndex + 1}`,
    frequencyGHz: freqGHz,
    eta: reportedEta ? (raw.eta as number) : Number.NaN,
    etaProvenance: reportedEta ? "reported" : "unavailable",
    veffRatio:
      typeof raw.veffRatio === "number" && Number.isFinite(raw.veffRatio)
        ? raw.veffRatio
        : Number.NaN,
    ipr: typeof raw.ipr === "number" && Number.isFinite(raw.ipr) ? raw.ipr : Number.NaN,
    ellipticityFactor:
      typeof raw.ellipticityFactor === "number" && Number.isFinite(raw.ellipticityFactor)
        ? raw.ellipticityFactor
        : Number.NaN,
    alphaEff,
    linewidthFwhmGHz: lw,
    linewidthProvenance,
    qualityFactor,
    lifetimeNs,
    decayLengthUm:
      typeof raw.decayLengthUm === "number" && Number.isFinite(raw.decayLengthUm)
        ? raw.decayLengthUm
        : null,
    serverStiffness,
    imaginaryFrequencyGHz: imagFreq,
    m0Dir,
    weights: (raw.weights as ArrayLike<number> | null | undefined) ?? null,
    meshId,
    ...(runId ? { runId } : {}),
    ...(folderPath ? { folderPath } : {}),
    ...(stageId ? { stageId } : {}),
    ...(sampleIndex != null ? { sampleIndex } : {}),
    ...(sampleId ? { sampleId } : {}),
    ...(sampleLabel !== null ? { sampleLabel } : {}),
    ...(branchId ? { branchId } : {}),
    ...(kVectorRadPerM ? { kVectorRadPerM } : {}),
    ...(pathS !== null ? { pathS } : {}),
    ...(externalFieldMT !== null ? { externalFieldMT } : {}),
    ...(dominantPolarization !== null ? { dominantPolarization } : {}),
    ...(componentParticipation !== null ? { componentParticipation } : {}),
    ...(bdmmHarmonics ? { bdmmHarmonics } : {}),
    ...(femBdmmHarmonics ? { femBdmmHarmonics } : {}),
    ...(bdmmBandIndex !== undefined ? { bdmmBandIndex } : {}),
    ...(bdmmModeIndex !== undefined ? { bdmmModeIndex } : {}),
    ...(bdmmEnvelopeOffsetBytes !== undefined ? { bdmmEnvelopeOffsetBytes } : {}),
    ...(residualRelativeL2 !== null ? { residualRelativeL2 } : {}),
    ...(fieldId ? { fieldId } : {}),
    ...(fieldQuantityId ? { fieldQuantityId } : {}),
    ...(fieldRevision ? { fieldRevision } : {}),
    ...(fieldResourceKey ? { fieldResourceKey } : {}),
    ...(quantityId ? { quantityId } : {}),
    ...(snapshotId ? { snapshotId } : {}),
    discretization,
    hasSpatialVector,
    inlineVector: (raw.inlineVector as ComplexModeVector | null | undefined) ?? null,
    thumbnailGrid: (raw.thumbnailGrid as EigenModeThumbnailGrid | null | undefined) ?? null,
  };
}

/**
 * Parses native eigenmode manifests & item pages (`AnalysisResultItemPageResource`,
 * `modal_manifest.rs` `samples[].modes[]`, or derived `{ modes: [...] }`) into canonical
 * `EigenModeEntry[]`, mapping `frequency_imag_hz -> imaginaryFrequencyGHz` (* 1e-9).
 */
export function parseNativeEigenModesPayload(
  payload: unknown,
  ctx: NativeEigenModeParseContext = {},
): EigenModeEntry[] {
  if (!payload || typeof payload !== "object") return [];
  const rec = payload as Record<string, unknown>;
  const rawList: Record<string, unknown>[] = [];
  const femBdmm = isFemBdmmSpectrum(rec);

  if (Array.isArray(rec.modes) && !((rec.solver_model === "fdm_bdmm" || femBdmm) && Array.isArray(rec.samples))) {
    for (const item of rec.modes) {
      if (item && typeof item === "object") rawList.push(item as Record<string, unknown>);
    }
  } else if (Array.isArray(rec.items)) {
    for (const item of rec.items) {
      if (!item || typeof item !== "object") continue;
      const it = item as Record<string, unknown>;
      if (it.item_kind && it.item_kind !== "eigen_mode") continue;
      rawList.push(it);
    }
  } else if (Array.isArray(rec.samples)) {
    for (let sampleIdx = 0; sampleIdx < rec.samples.length; sampleIdx += 1) {
      const sample = rec.samples[sampleIdx];
      if (!sample || typeof sample !== "object") continue;
      const sampleRec = sample as Record<string, unknown>;
      const sampleModes = sampleRec.modes;
      const resolvedSampleIndex =
        typeof sampleRec.sample_index === "number" && Number.isFinite(sampleRec.sample_index)
          ? Math.trunc(sampleRec.sample_index)
          : sampleIdx;
      const sampleEnvelope: Record<string, unknown> = {
        sample_index: resolvedSampleIndex,
        ...(typeof sampleRec.sample_id === "string" ? { sample_id: sampleRec.sample_id } : {}),
        ...(typeof (sampleRec.sample_label ?? sampleRec.label) === "string"
          ? { sample_label: sampleRec.sample_label ?? sampleRec.label } : {}),
        ...(typeof sampleRec.branch_id === "string" ? { branch_id: sampleRec.branch_id } : {}),
        ...(typeof sampleRec.path_s === "number" ? { path_s: sampleRec.path_s } : {}),
        ...(sampleRec.external_field_a_per_m !== undefined
          ? { external_field_a_per_m: sampleRec.external_field_a_per_m }
          : {}),
        ...(sampleRec.k_rad_per_m !== undefined
          ? { k_rad_per_m: sampleRec.k_rad_per_m }
          : sampleRec.k_vector_rad_per_m !== undefined
            ? { k_vector_rad_per_m: sampleRec.k_vector_rad_per_m }
            : sampleRec.wavevector_rad_per_m !== undefined
              ? { wavevector_rad_per_m: sampleRec.wavevector_rad_per_m }
              : sampleRec.k_vector !== undefined
                ? { k_vector: sampleRec.k_vector }
                : {}),
      };
      if (Array.isArray(sampleModes)) {
        for (const item of sampleModes) {
          if (item && typeof item === "object") {
            rawList.push({ ...sampleEnvelope, ...(item as Record<string, unknown>) });
          }
        }
      }
    }
  }

  const out: EigenModeEntry[] = [];
  const resolvedContext: NativeEigenModeParseContext = rec.solver_model === "fdm_bdmm"
    ? { ...ctx, discretization: "fdm" } : ctx;
  for (let i = 0; i < rawList.length; i++) {
    const parsed = parseSingleNativeModeRecord(rawList[i]!, i, resolvedContext, femBdmm);
    if (parsed) out.push(parsed);
  }
  return out;
}

interface ModalSpectrumResource {
  readonly status?: string;
  readonly payload?: unknown;
  readonly artifact_path?: string;
  readonly run_id?: string | null;
  readonly session_id?: string | null;
  readonly stage_id?: string | null;
  readonly generation_id?: string | null;
}

export interface NativeEigenModeLoaderDeps {
  readonly client?: TrajectoryPostprocessingClient;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  readonly preferredDatasetId?: string | null;
  readonly preferredStageId?: string | null;
  readonly fetchDatasets?: (
    runId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<AnalysisResultDatasetCatalogResource>;
  readonly fetchDatasetManifest?: (
    runId: string,
    datasetId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<AnalysisResultDatasetManifestResource>;
  readonly fetchDatasetItems?: (
    runId: string,
    datasetId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<AnalysisResultItemPageResource>;
  readonly fetchSpectrumV3?: (
    signal?: AbortSignal,
  ) => Promise<FrequencyDomainJsonArtifactResource | null>;
  readonly fetchSpectrumV2?: (
    runId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<RunScopedFrequencyDomainResource | null>;
  readonly fetchFourierSpectrumV1?: (
    runId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<ModalSpectrumResource | null>;
  readonly fetchFourierSpectrumV2?: (
    signal?: AbortSignal,
  ) => Promise<ModalSpectrumResource | null>;
}

function enrichModesWithManifestAndSpectrum(
  modes: readonly EigenModeEntry[],
  manifest: AnalysisResultDatasetManifestResource | null,
  spectrum: ModalSpectrumResource | null,
  fourierPeaks: ExtractedFourierModePeaks | null = null,
  fourierSampleIndex = 0,
): EigenModeEntry[] {
  const kByToken = new Map<
    string,
    {
      readonly kVector: readonly [number, number, number] | null;
      readonly label: string | null;
      readonly index: number;
    }
  >();
  if (manifest && Array.isArray(manifest.axes)) {
    const waveAxis = manifest.axes.find(
      (axis) => axis.axis_id === "wavevector" || axis.role === "wavevector",
    );
    if (waveAxis && Array.isArray(waveAxis.inline_values)) {
      waveAxis.inline_values.forEach((val, idx) => {
        const token = typeof val.token === "string" ? val.token : `k-sample-${idx}`;
        const v3 = val.vector3_si;
        const kVec: readonly [number, number, number] | null =
          Array.isArray(v3) &&
          v3.length === 3 &&
          v3.every((n) => typeof n === "number" && Number.isFinite(n))
            ? [v3[0] as number, v3[1] as number, v3[2] as number]
            : null;
        kByToken.set(token, {
          kVector: kVec,
          label: typeof val.label === "string" && val.label !== token ? val.label : null,
          index: idx,
        });
      });
    }
  }

  const specModes =
    spectrum?.status === "ready" && spectrum.payload
      ? parseNativeEigenModesPayload(spectrum.payload)
      : [];
  const specById = new Map<string, EigenModeEntry>();
  const specBySample = new Map<string, EigenModeEntry>();
  const uniqueByIndex = new Map<number, EigenModeEntry | null>();
  for (const sm of specModes) {
    specById.set(sm.id, sm);
    if (sm.sampleIndex != null) specBySample.set(`${sm.sampleIndex}:${sm.modeIndex}`, sm);
    if (sm.sampleId) specBySample.set(`${sm.sampleId}:${sm.modeIndex}`, sm);
    uniqueByIndex.set(sm.modeIndex, uniqueByIndex.has(sm.modeIndex) ? null : sm);
  }

  return modes.map((mode) => {
    const axisMatch = mode.sampleId ? kByToken.get(mode.sampleId) ?? null : null;
    const sourceSample = mode.sampleIndex ?? axisMatch?.index;
    const specMatch = specById.get(mode.id) ??
      (mode.sampleId ? specBySample.get(`${mode.sampleId}:${mode.modeIndex}`) : undefined) ??
      (sourceSample != null ? specBySample.get(`${sourceSample}:${mode.modeIndex}`) : uniqueByIndex.get(mode.modeIndex));
    const bdmmHarmonics = mode.bdmmHarmonics ?? specMatch?.bdmmHarmonics;
    const bdmmBandIndex = mode.bdmmBandIndex ?? specMatch?.bdmmBandIndex;
    const kVectorRadPerM =
      mode.kVectorRadPerM ?? specMatch?.kVectorRadPerM ?? axisMatch?.kVector ?? undefined;
    const sampleLabel = mode.sampleLabel ?? specMatch?.sampleLabel ?? axisMatch?.label ?? null;
    const sampleIndex = mode.sampleIndex ?? specMatch?.sampleIndex ?? axisMatch?.index;
    const pathS = mode.pathS ?? specMatch?.pathS ?? null;
    const externalFieldMT = mode.externalFieldMT ?? specMatch?.externalFieldMT ?? null;
    const dominantPolarization = mode.dominantPolarization ?? specMatch?.dominantPolarization ?? null;
    const componentParticipation =
      mode.componentParticipation ?? specMatch?.componentParticipation ?? null;
    const residualRelativeL2 = mode.residualRelativeL2 ?? specMatch?.residualRelativeL2 ?? null;
    const imaginaryFrequencyGHz =
      mode.imaginaryFrequencyGHz ?? specMatch?.imaginaryFrequencyGHz ?? null;
    const fourierPeak = mode.fourierPeak ??
      ((sampleIndex ?? 0) === fourierSampleIndex ? fourierPeaks?.peaksByModeIndex.get(mode.modeIndex) : null);

    return {
      ...mode,
      ...(bdmmHarmonics ? { bdmmHarmonics } : {}),
      ...(bdmmBandIndex !== undefined ? { bdmmBandIndex } : {}),
      ...(sampleIndex !== undefined ? { sampleIndex } : {}),
      ...(sampleLabel !== null ? { sampleLabel } : {}),
      ...(kVectorRadPerM ? { kVectorRadPerM } : {}),
      ...(fourierPeak ? { fourierPeak } : {}),
      ...(pathS !== null ? { pathS } : {}),
      ...(externalFieldMT !== null ? { externalFieldMT } : {}),
      ...(dominantPolarization !== null ? { dominantPolarization } : {}),
      ...(componentParticipation !== null ? { componentParticipation } : {}),
      ...(residualRelativeL2 !== null ? { residualRelativeL2 } : {}),
      ...(imaginaryFrequencyGHz !== null ? { imaginaryFrequencyGHz } : {}),
    };
  });
}

/**
 * Loads native `eigen_spectrum` modes directly from a saved-run or active-study run/stage
 * manifest & items catalog even when `derivedDatasetRegistry` is completely empty.
 */
export async function loadNativeEigenModesForSource(
  source: AnalysisSource | null,
  deps: NativeEigenModeLoaderDeps = {},
  signal?: AbortSignal,
): Promise<{ readonly datasetId: string | null; readonly modes: EigenModeEntry[] }> {
  if (!source || (source.kind !== "saved-run" && source.kind !== "active-study")) {
    return { datasetId: null, modes: [] };
  }

  const runId = source.runId;
  const folderPath = source.kind === "saved-run" ? source.folderPath : undefined;
  const projectId = source.kind === "saved-run" ? source.projectId : undefined;
  const query: RunScopedDatasetsQuery | undefined =
    folderPath || projectId
      ? {
          ...(folderPath ? { folder_path: folderPath } : {}),
          ...(projectId ? { project_id: projectId } : {}),
        }
      : undefined;

  interface LiveEigenResultsApiLike {
    readonly analysis?: {
      readonly eigen?: {
        readonly eigenSpectrumV2?: (
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<FrequencyDomainJsonArtifactResource>;
        readonly eigenSpectrumV3?: (
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<FrequencyDomainJsonArtifactResource>;
      };
      readonly frequencyDomain?: {
        readonly eigenFourierSpectrumV2?: (
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<FrequencyDomainJsonArtifactResource>;
        readonly eigenFourierSpectrumV1?: (
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<FrequencyDomainJsonArtifactResource>;
      };
      readonly results?: {
        readonly datasets?: (
          runId: string,
          query?: Record<string, unknown>,
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<AnalysisResultDatasetCatalogResource>;
        readonly items?: (
          runId: string,
          datasetId: string,
          query?: { limit?: number; cursor?: string },
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<AnalysisResultItemPageResource>;
      };
    };
  }
  const maybeLiveApi = deps.clientOptions?.api as LiveEigenResultsApiLike | undefined;
  const liveDatasetsFn = maybeLiveApi?.analysis?.results?.datasets;
  const liveItemsFn = maybeLiveApi?.analysis?.results?.items;
  const liveSpectrumV2Fn = maybeLiveApi?.analysis?.eigen?.eigenSpectrumV2;
  const liveSpectrumV3Fn = maybeLiveApi?.analysis?.eigen?.eigenSpectrumV3;
  const liveFourierSpectrumV2Fn = maybeLiveApi?.analysis?.frequencyDomain?.eigenFourierSpectrumV2;
  const liveFourierSpectrumV1Fn = maybeLiveApi?.analysis?.frequencyDomain?.eigenFourierSpectrumV1;
  const useLiveApi =
    source.kind === "active-study" &&
    !folderPath &&
    !projectId &&
    typeof liveDatasetsFn === "function" &&
    typeof liveItemsFn === "function" &&
    (runId === "current" || Boolean(deps.clientOptions?.sessionScopeKey));
  const sessionScopeKey = deps.clientOptions?.sessionScopeKey ?? undefined;

  const listDatasets =
    deps.fetchDatasets ??
    ((rid: string, q?: RunScopedDatasetsQuery, sig?: AbortSignal) =>
      useLiveApi && liveDatasetsFn
        ? liveDatasetsFn(rid, {}, { sessionScopeKey, signal: sig })
        : fetchRunScopedDatasets(rid, q, deps.client ?? { sessionless: true, ...deps.clientOptions }, {
            signal: sig,
          }));
  const loadItems =
    deps.fetchDatasetItems ??
    ((rid: string, did: string, q?: RunScopedDatasetsQuery, sig?: AbortSignal) =>
      useLiveApi && liveItemsFn
        ? liveItemsFn(
            rid,
            did,
            {
              limit: q?.limit ?? 200,
              ...(q?.cursor ? { cursor: q.cursor } : {}),
            },
            { sessionScopeKey, signal: sig },
          )
        : fetchRunScopedDatasetItems(
            rid,
            did,
            q,
            deps.client ?? { sessionless: true, ...deps.clientOptions },
            { signal: sig },
          ));

  let catalog: AnalysisResultDatasetCatalogResource | null = null;
  let primaryCatalogError: unknown = null;
  try {
    catalog = await listDatasets(runId, query, signal);
  } catch (err: unknown) {
    if (signal?.aborted) throw err;
    primaryCatalogError = err;
  }

  const concreteRun = (id: string | null | undefined) =>
    id && id !== "current" && id !== "run:current" ? id : null;
  const requestedRun = concreteRun(runId);
  if (requestedRun && concreteRun(catalog?.run_id) && catalog?.run_id !== requestedRun) {
    catalog = null;
  }
  const datasets = Array.isArray(catalog?.items) ? catalog.items : [];
  const eigenDatasets = datasets.filter(
    (ds) =>
      mapProductKindToDatasetKind(ds.product_kind, ds.title ?? "") === "eigen_spectrum" ||
      ds.product_kind === "modal_eigen",
  );
  const preferredDsId = deps.preferredDatasetId?.trim() || null;
  const preferredStageId = deps.preferredStageId?.trim() || null;
  const eigenDataset =
    (preferredDsId && preferredStageId
      ? eigenDatasets.find(
          (ds) => ds.dataset_id === preferredDsId && ds.stage_id === preferredStageId,
        )
      : undefined) ??
    (preferredDsId && !preferredStageId
      ? eigenDatasets.find((ds) => ds.dataset_id === preferredDsId)
      : undefined) ??
    (!preferredDsId && preferredStageId
      ? eigenDatasets.find((ds) => ds.stage_id === preferredStageId)
      : undefined) ??
    (!preferredDsId && !preferredStageId ? eigenDatasets[0] : undefined);

  if (!eigenDataset && (preferredDsId || (preferredStageId && eigenDatasets.length))) {
    throw new Error("No eigenmode dataset matches the selected dataset and stage.");
  }

  const pinnedRunId = requestedRun ?? concreteRun(catalog?.run_id);
  const sourceSessionId = source.sessionId && source.sessionId !== "current" ? source.sessionId : null;
  const stageHint = eigenDataset?.stage_id || preferredStageId || (source.kind === "active-study" ? source.stageId : null);
  const sourceQueryClient = deps.client ?? { sessionless: true, ...deps.clientOptions };
  const inScope = (resource: ModalSpectrumResource | null, expectedRunId: string | null) =>
    resource?.status === "ready" && resource.payload != null &&
    (!expectedRunId || !resource.run_id || resource.run_id === expectedRunId) &&
    (!sourceSessionId || !resource.session_id || resource.session_id === sourceSessionId) &&
    (!stageHint || !resource.stage_id || resource.stage_id === stageHint)
      ? resource
      : null;

  const liveSpectrum = deps.fetchSpectrumV3 ??
    (source.kind === "active-study" && liveSpectrumV3Fn
      ? (sig?: AbortSignal) => liveSpectrumV3Fn({ sessionScopeKey, signal: sig })
      : null);
  const runSpectrum = deps.fetchSpectrumV2 ??
    (deps.fetchDatasets ? null : (rid: string, q?: RunScopedDatasetsQuery, sig?: AbortSignal) =>
      fetchRunScopedEigenSpectrumV2(rid, q, sourceQueryClient, { signal: sig }));
  const runFourierV1 = deps.fetchFourierSpectrumV1 ??
    (deps.fetchDatasets ? null : (rid: string, q?: RunScopedDatasetsQuery, sig?: AbortSignal) =>
      fetchRunScopedFourierSpectrumV1(rid, q, sourceQueryClient, { signal: sig }));

  async function loadSpectrum(): Promise<ModalSpectrumResource | null> {
    let partialLiveSpectrum: ModalSpectrumResource | null = null;
    if (liveSpectrum) {
      const current = inScope(await liveSpectrum(signal).catch(() => null), pinnedRunId);
      const currentModes = current ? parseNativeEigenModesPayload(current.payload) : [];
      const payload = current?.payload && typeof current.payload === "object"
        ? current.payload as Record<string, unknown> : null;
      if (current && currentModes.length > 0 &&
          (payload?.solver_model !== "fdm_bdmm" || currentModes.some((mode) => mode.bdmmHarmonics?.length))) return current;
      if (current && currentModes.length > 0 && !liveSpectrumV2Fn) return current;
      if (current && currentModes.length > 0) partialLiveSpectrum = current;
    }
    if (source?.kind === "active-study" && liveSpectrumV2Fn && !signal?.aborted) {
      const current = inScope(await liveSpectrumV2Fn({ sessionScopeKey, signal }).catch(() => null), pinnedRunId);
      if (current && parseNativeEigenModesPayload(current.payload).length > 0) return current;
    }
    const stored = pinnedRunId && runSpectrum && !signal?.aborted
      ? inScope(await runSpectrum(pinnedRunId, query, signal).catch(() => null), pinnedRunId)
      : null;
    return stored ?? partialLiveSpectrum;
  }
  async function loadFourier(): Promise<ModalSpectrumResource | null> {
    if (deps.fetchFourierSpectrumV2) {
      const provided = inScope(await deps.fetchFourierSpectrumV2(signal).catch(() => null), pinnedRunId);
      if (provided) return provided;
    }
    if (source?.kind === "active-study" && liveFourierSpectrumV2Fn) {
      const current = inScope(await liveFourierSpectrumV2Fn({ sessionScopeKey, signal }).catch(() => null), pinnedRunId);
      if (current) return current;
    }
    if (pinnedRunId && !deps.fetchDatasets && !signal?.aborted) {
      const stored = inScope(await fetchRunScopedFourierSpectrumV2(
        pinnedRunId, query, sourceQueryClient, { signal },
      ).catch(() => null), pinnedRunId);
      if (stored) return stored;
    }
    if (source?.kind === "active-study" && liveFourierSpectrumV1Fn && !deps.fetchFourierSpectrumV1) {
      const current = inScope(await liveFourierSpectrumV1Fn({ sessionScopeKey, signal }).catch(() => null), pinnedRunId);
      if (current) return current;
    }
    return pinnedRunId && runFourierV1 && !signal?.aborted
      ? inScope(await runFourierV1(pinnedRunId, query, signal).catch(() => null), pinnedRunId)
      : null;
  }
  const MAX_PAGES = 1_000;
  const allItems: AnalysisResultItemPageResource["items"] = [];
  let cursor: string | undefined;
  let lastPage: AnalysisResultItemPageResource | null = null;
  const seenCursors = new Set<string>();
  const seenItemIds = new Set<string>();
  const advertisedItemCount =
    typeof eigenDataset?.item_count === "number" && Number.isFinite(eigenDataset.item_count)
      ? Math.max(0, Math.floor(eigenDataset.item_count))
      : null;
  let totalItemCount: number | null = advertisedItemCount;
  let datasetRevision: string | null = null;
  let paginationComplete = false;

  for (let pageIndex = 0; eigenDataset && pageIndex < MAX_PAGES; pageIndex += 1) {
    const page = await loadItems(
      pinnedRunId ?? runId,
      eigenDataset.dataset_id,
      { ...query, limit: 200, ...(cursor ? { cursor } : {}) },
      signal,
    );
    lastPage = page;
    const pageRevision =
      typeof page?.dataset_revision === "string" && page.dataset_revision.length > 0
        ? page.dataset_revision
        : null;
    if (pageIndex === 0) {
      datasetRevision = pageRevision;
    } else if (datasetRevision !== pageRevision) {
      throw new Error(`Eigenmode dataset ${eigenDataset.dataset_id} changed during pagination.`);
    }
    if (
      pageRevision &&
      typeof eigenDataset.dataset_revision === "string" &&
      pageRevision !== eigenDataset.dataset_revision
    ) {
      throw new Error(`Eigenmode dataset ${eigenDataset.dataset_id} changed after catalog publication.`);
    }
    if (typeof page?.total_count === "number" && Number.isFinite(page.total_count)) {
      totalItemCount = Math.max(totalItemCount ?? 0, Math.floor(page.total_count));
    }
    let pageNewItemCount = 0;
    if (Array.isArray(page?.items) && page.items.length > 0) {
      for (const item of page.items) {
        const itemId = typeof item?.item_id === "string" ? item.item_id : null;
        if (itemId && seenItemIds.has(itemId)) continue;
        if (itemId) seenItemIds.add(itemId);
        allItems.push(item);
        pageNewItemCount += 1;
      }
    }
    const nextCursor =
      typeof page?.next_cursor === "string" && page.next_cursor.trim().length > 0
        ? page.next_cursor.trim()
        : null;
    if (!nextCursor) {
      paginationComplete = true;
      break;
    }
    if (seenCursors.has(nextCursor)) {
      throw new Error(`Eigenmode dataset ${eigenDataset.dataset_id} returned a repeated page cursor.`);
    }
    if (!Array.isArray(page?.items) || pageNewItemCount === 0) {
      throw new Error(`Eigenmode dataset ${eigenDataset.dataset_id} returned a page with no new items.`);
    }
    seenCursors.add(nextCursor);
    cursor = nextCursor;
  }
  if (eigenDataset && !paginationComplete) {
    throw new Error(
      `Eigenmode dataset ${eigenDataset.dataset_id} exceeded the ${MAX_PAGES}-page safety limit; data is incomplete.`,
    );
  }
  if (eigenDataset && totalItemCount !== null && allItems.length < totalItemCount) {
    throw new Error(
      `Eigenmode dataset ${eigenDataset.dataset_id} returned ${allItems.length} of ${totalItemCount} items; data is incomplete.`,
    );
  }

  const loadManifest =
    deps.fetchDatasetManifest ??
    (deps.fetchDatasets
      ? null
      : (rid: string, did: string, q?: RunScopedDatasetsQuery, sig?: AbortSignal) =>
          fetchRunScopedDatasetManifest(
            rid,
            did,
            q,
            deps.client ?? { sessionless: true, ...deps.clientOptions },
            { signal: sig },
          ));
  const [manifest, spectrum, fetchedFourier] = await Promise.all([
    loadManifest && eigenDataset
      ? loadManifest(pinnedRunId ?? runId, eigenDataset.dataset_id, query, signal).catch(() => null)
      : Promise.resolve(null),
    loadSpectrum(),
    loadFourier(),
  ]);
  const resolvedRunId = pinnedRunId ?? concreteRun(spectrum?.run_id) ?? concreteRun(fetchedFourier?.run_id) ?? runId;
  const fourier = spectrum?.generation_id && fetchedFourier?.generation_id &&
      spectrum.generation_id !== fetchedFourier.generation_id
    ? null
    : inScope(fetchedFourier, concreteRun(resolvedRunId));
  const fourierSampleIndex = fourier?.payload && typeof fourier.payload === "object" && "sample_index" in fourier.payload
    && typeof fourier.payload.sample_index === "number" ? fourier.payload.sample_index : 0;
  const fourierPeaks = fourier ? extractFourierModePeaksFromPayload(fourier.payload) : null;
  const stageId = eigenDataset?.stage_id?.trim() || spectrum?.stage_id || fourier?.stage_id || eigenDataset?.dataset_id;
  const parseContext: NativeEigenModeParseContext = {
    runId: resolvedRunId,
    ...(folderPath ? { folderPath } : {}),
    ...(stageId ? { stageId } : {}),
    discretization: source.discretization ?? "fem",
  };
  const combinedPage = lastPage ? { ...lastPage, items: allItems } : { items: allItems };
  const itemModes = parseNativeEigenModesPayload(combinedPage, parseContext);
  const bindDataset = (modes: EigenModeEntry[]): EigenModeEntry[] =>
    eigenDataset ? modes.map((mode) => ({
      ...mode,
      datasetId: eigenDataset.dataset_id,
      ...(datasetRevision ? { datasetRevision } : {}),
    })) : modes;
  // Legacy catalog rows have no Bloch sample index. Their raw mode index
  // repeats at each q, so only the scoped spectrum can bind the harmonics.
  const isBdmm = isFemBdmmSpectrum(spectrum?.payload) || (spectrum?.payload && typeof spectrum.payload === "object"
    && "solver_model" in spectrum.payload && spectrum.payload.solver_model === "fdm_bdmm");
  if (eigenDataset && itemModes.length && !isBdmm) {
    return {
      datasetId: eigenDataset.dataset_id,
      modes: bindDataset(enrichModesWithManifestAndSpectrum(itemModes, manifest, spectrum, fourierPeaks, fourierSampleIndex)),
    };
  }
  const spectrumModes = parseNativeEigenModesPayload(spectrum?.payload, parseContext);
  if (spectrumModes.length) {
    return {
      datasetId: eigenDataset?.dataset_id ?? `${resolvedRunId}:eigen-spectrum.${spectrum?.artifact_path?.endsWith("v3.json") ? "v3" : "v2"}`,
      modes: bindDataset(enrichModesWithManifestAndSpectrum(spectrumModes, manifest, null, fourierPeaks, fourierSampleIndex)),
    };
  }
  const fourierModes = parseNativeEigenModesPayload(fourier?.payload, parseContext);
  if (fourierModes.length) {
    const availability = getSavedModeAvailabilityForActiveRun({ ...source, runId: resolvedRunId });
    const modes = fourierModes.map((entry) => {
      const sample = entry.sampleIndex ?? fourierSampleIndex;
      const mode = { ...entry, sampleIndex: sample };
      const saved = availability.isModeSaved(mode.modeIndex, sample);
      if (saved === null) return mode;
      if (!saved) return { ...mode, hasSpatialVector: false, quantityId: undefined };
      const samplePart = String(sample).padStart(4, "0");
      const modePart = String(mode.modeIndex).padStart(4, "0");
      return { ...mode, hasSpatialVector: true, quantityId: mode.quantityId ?? `analysis:eigen:sample-${samplePart}:mode-${modePart}` };
    });
    return {
      datasetId: eigenDataset?.dataset_id ?? `${resolvedRunId}:eigen-fourier-spectrum.v1`,
      modes: bindDataset(enrichModesWithManifestAndSpectrum(modes, manifest, null, fourierPeaks, fourierSampleIndex)),
    };
  }
  if (primaryCatalogError) throw primaryCatalogError;
  return { datasetId: eigenDataset?.dataset_id ?? null, modes: [] };
}

// Memoization cache for the O(n_modes^2 * n_nodes) overlap matrix so switching `selectedModeId`
// or rendering Left/Center/Right panels does not redundantly recompute identical inner products.
interface OverlapMemoEntry {
  readonly signature: string;
  readonly vectors: readonly ComplexModeVector[];
  readonly weights: ArrayLike<number> | null;
  readonly result: ModeOverlapMatrixResult;
}
let lastOverlapMemo: OverlapMemoEntry | null = null;

function computeOverlapMatrixMemoized(
  overlapInputs: readonly ModeOverlapInput[],
  sharedWeights: ArrayLike<number> | null,
  scopeSignature: string,
): ModeOverlapMatrixResult | null {
  if (overlapInputs.length < 2) return null;
  const sig = `${scopeSignature}##${overlapInputs
    .map(
      (m) =>
        `${String(m.id)}:${m.frequencyGHz ?? ""}:${m.linewidthFwhmGHz ?? ""}:${m.meshId ?? ""}:${m.m0Dir ? m.m0Dir.join(",") : ""}`,
    )
    .join("|")}`;
  if (
    lastOverlapMemo &&
    lastOverlapMemo.signature === sig &&
    lastOverlapMemo.weights === sharedWeights &&
    lastOverlapMemo.vectors.length === overlapInputs.length &&
    lastOverlapMemo.vectors.every((v, i) => v === overlapInputs[i]!.vector)
  ) {
    return lastOverlapMemo.result;
  }
  const result = computeModeOverlapMatrix(overlapInputs, sharedWeights);
  lastOverlapMemo = {
    signature: sig,
    vectors: overlapInputs.map((m) => m.vector),
    weights: sharedWeights,
    result,
  };
  return result;
}

/**
 * Builds the canonical LRU cache scope shared across bulk mode loads and bundle reads so
 * modes with identical native IDs (`sample-0000/mode-0000`) across different runs, folders,
 * sessions, or remote backends never collide in `BoundedModeLruLoader`.
 */
export function buildEigenModeVectorCacheScope(input: {
  readonly api?: ControlRoomApiTargetLike | null;
  readonly cacheScope?: ModeVectorCacheScope | null;
  readonly activeSource?: AnalysisSource | null;
  readonly mode?: Pick<
    EigenModeEntry,
    | "runId"
    | "folderPath"
    | "stageId"
    | "quantityId"
    | "fieldId"
    | "fieldQuantityId"
    | "fieldRevision"
    | "fieldResourceKey"
    | "snapshotId"
  > | null;
}): ModeVectorCacheScope {
  const apiBaseUrl = input.cacheScope?.apiBaseUrl ?? input.api?.getBaseUrl?.() ?? null;
  const rawSourceSessionId =
    input.activeSource?.kind === "active-study"
      ? (input.activeSource.sessionId?.trim() || null)
      : null;
  const explicitSourceSessionId =
    rawSourceSessionId && rawSourceSessionId !== "current" ? rawSourceSessionId : null;
  const rawApiSessionId = input.api?.getActiveSessionId?.()?.trim() || null;
  const explicitApiSessionId =
    rawApiSessionId && rawApiSessionId !== "current" ? rawApiSessionId : null;
  const sessionId =
    input.cacheScope?.sessionId ??
    explicitSourceSessionId ??
    explicitApiSessionId ??
    rawSourceSessionId ??
    null;
  const sessionScopeKey =
    input.cacheScope?.sessionScopeKey?.trim() ||
    input.api?.getSessionScopeKey?.()?.trim() ||
    null;
  const sourceId = input.cacheScope?.sourceId ?? input.activeSource?.id ?? null;
  const sourceRunId =
    input.activeSource?.kind === "saved-run" || input.activeSource?.kind === "active-study"
      ? (input.activeSource.runId ?? null)
      : null;
  const sourceFolderPath =
    input.activeSource?.kind === "saved-run" ? (input.activeSource.folderPath ?? null) : null;
  const sourceProjectId =
    input.activeSource?.kind === "saved-run" ? (input.activeSource.projectId ?? null) : null;
  const runId = input.mode?.runId ?? input.cacheScope?.runId ?? sourceRunId ?? null;
  const folderPath =
    input.mode?.folderPath ?? input.cacheScope?.folderPath ?? sourceFolderPath ?? null;
  const projectId = input.cacheScope?.projectId ?? sourceProjectId ?? null;
  const stageId = input.mode?.stageId ?? input.cacheScope?.stageId ?? null;
  const quantityId = input.mode?.quantityId ?? input.cacheScope?.quantityId ?? null;
  const fieldId = input.mode?.fieldId ?? input.cacheScope?.fieldId ?? null;
  const fieldQuantityId =
    input.mode?.fieldQuantityId ?? input.cacheScope?.fieldQuantityId ?? null;
  const fieldRevision = input.mode?.fieldRevision ?? input.cacheScope?.fieldRevision ?? null;
  const fieldResourceKey =
    input.mode?.fieldResourceKey ?? input.cacheScope?.fieldResourceKey ?? null;
  const snapshotId = input.mode?.snapshotId ?? input.cacheScope?.snapshotId ?? null;

  return {
    ...(apiBaseUrl ? { apiBaseUrl } : {}),
    ...(sessionId ? { sessionId } : {}),
    ...(sessionScopeKey ? { sessionScopeKey } : {}),
    ...(sourceId ? { sourceId } : {}),
    ...(runId ? { runId } : {}),
    ...(folderPath ? { folderPath } : {}),
    ...(projectId ? { projectId } : {}),
    ...(stageId ? { stageId } : {}),
    ...(quantityId ? { quantityId } : {}),
    ...(fieldId ? { fieldId } : {}),
    ...(fieldQuantityId ? { fieldQuantityId } : {}),
    ...(fieldRevision ? { fieldRevision } : {}),
    ...(fieldResourceKey ? { fieldResourceKey } : {}),
    ...(snapshotId ? { snapshotId } : {}),
  };
}

/**
 * Parses an `eigen_spectrum` derived payload (or externally supplied native manifest modes)
 * and enriches missing fields with Verba-Korber metrics whenever its complex vector is cached
 * in LRU — strictly preserving solver-published metrics rather than overwriting them with defaults.
 */
export function resolveEigensolveBundle(input: {
  readonly activeSource: AnalysisSource | null;
  readonly activeDerivedDatasetId: string | null;
  readonly registry: DerivedDatasetRegistry;
  readonly loader: BoundedModeLruLoader;
  readonly sortBy: EigenModeSortKey;
  readonly selectedModeId: string | null;
  readonly allowClientStiffnessEstimate: boolean;
  readonly material: MagnonicsMaterialParams;
  readonly explicitModes?: readonly EigenModeEntry[];
  readonly fallbackActiveRef?: EigenModeFieldSelection | null;
  readonly api?: ControlRoomApiTargetLike | null;
  readonly cacheScope?: ModeVectorCacheScope | null;
  readonly ownerKey?: string | null;
}): ResolvedEigensolveBundle {
  const activeSourceId = input.activeSource?.id;
  const effectiveOwnerKey =
    input.ownerKey?.trim() ||
    buildDerivedDatasetOwnerKey({
      api: input.api,
      apiBaseUrl: input.cacheScope?.apiBaseUrl,
      sessionId: input.cacheScope?.sessionId,
      sessionScopeKey: input.cacheScope?.sessionScopeKey,
    });
  const rawModuleDatasets =
    activeSourceId !== undefined
      ? input.registry.listForModule("analysis.eigensolve", activeSourceId, effectiveOwnerKey)
      : input.registry.listForModule("analysis.eigensolve", undefined, effectiveOwnerKey);
  const availableDerivedDatasets = rawModuleDatasets.filter((d) => d.isSynthetic !== true);

  let activeDerivedDataset: DerivedDataset | null = null;
  if (input.activeDerivedDatasetId) {
    const direct = input.registry.get(input.activeDerivedDatasetId, effectiveOwnerKey);
    const matchesSource =
      activeSourceId === undefined || direct?.parentSourceId === activeSourceId;
    if (
      direct &&
      matchesSource &&
      direct.isSynthetic !== true &&
      direct.compatibleModules.includes("analysis.eigensolve")
    ) {
      activeDerivedDataset = direct;
    }
  }
  if (!activeDerivedDataset && availableDerivedDatasets.length > 0) {
    activeDerivedDataset = availableDerivedDatasets[availableDerivedDatasets.length - 1] ?? null;
  }

  let rawModes: EigenModeEntry[] = [];
  if (input.explicitModes && input.explicitModes.length > 0) {
    rawModes = [...input.explicitModes];
  } else if (activeDerivedDataset) {
    const payload = input.registry.getPayload(activeDerivedDataset.payloadLeaseId);
    const runId =
      input.activeSource?.kind === "saved-run" || input.activeSource?.kind === "active-study"
        ? input.activeSource.runId
        : undefined;
    const folderPath =
      input.activeSource?.kind === "saved-run" ? input.activeSource.folderPath : undefined;
    const discretization =
      input.activeSource?.kind === "saved-run" || input.activeSource?.kind === "active-study"
        ? (input.activeSource.discretization ?? "fem")
        : "fem";
    rawModes = parseNativeEigenModesPayload(payload, {
      ...(runId ? { runId } : {}),
      ...(folderPath ? { folderPath } : {}),
      discretization,
    });
  }

  const baseCacheScope = buildEigenModeVectorCacheScope({
    api: input.api,
    cacheScope: input.cacheScope,
    activeSource: input.activeSource,
  });
  const resolveModeVector = (mode: EigenModeEntry): ComplexModeVector | undefined => {
    const modeScope = buildEigenModeVectorCacheScope({
      api: input.api,
      cacheScope: input.cacheScope,
      activeSource: input.activeSource,
      mode,
    });
    return input.loader.getVector(mode.id, modeScope) ?? mode.inlineVector ?? undefined;
  };

  // Enrich modes with client Verba-Korber diagnostics ONLY for fields not already published by the solver.
  // Never overwrite published solver metrics with defaulted m0=(0,0,1) / uniform w_i=1 calculations!
  const enrichedModes = rawModes.map((mode) => {
    const vec = resolveModeVector(mode);
    if (!vec) return mode;
    const metrics = computeGlobalModeMetrics({
      vector: vec,
      frequencyGHz: mode.frequencyGHz,
      alpha: input.material.alpha,
      ...(mode.imaginaryFrequencyGHz != null ? { imaginaryFrequencyGHz: mode.imaginaryFrequencyGHz } : {}),
      ...(mode.m0Dir ? { m0Dir: mode.m0Dir } : {}),
      ...(mode.weights ? { weights: mode.weights } : {}),
    });
    const thumb = mode.thumbnailGrid ?? buildThumbnailGridFromVector(vec);
    const keepOr = (published: number, computed: number) =>
      Number.isFinite(published) ? published : computed;
    const linewidthProvenance = Number.isFinite(mode.linewidthFwhmGHz)
      ? (mode.linewidthProvenance ?? "solver_reported")
      : Number.isFinite(metrics.linewidthFwhmGHz)
        ? mode.imaginaryFrequencyGHz != null
          ? "complex_eigenfrequency"
          : "gilbert_estimate"
        : "unavailable";

    return {
      ...mode,
      eta: Number.isFinite(mode.eta) ? mode.eta : Number.NaN,
      etaProvenance: Number.isFinite(mode.eta) ? (mode.etaProvenance ?? "reported") : "unavailable",
      ellipticityFactor: keepOr(mode.ellipticityFactor, metrics.ellipticityFactor),
      ipr: keepOr(mode.ipr, metrics.ipr),
      veffRatio: keepOr(mode.veffRatio, metrics.veffRatio),
      alphaEff: keepOr(mode.alphaEff, metrics.alphaEff),
      linewidthFwhmGHz: keepOr(mode.linewidthFwhmGHz, metrics.linewidthFwhmGHz),
      linewidthProvenance,
      qualityFactor: keepOr(mode.qualityFactor, metrics.qualityFactor),
      lifetimeNs: keepOr(mode.lifetimeNs, metrics.lifetimeNs),
      decayLengthUm: mode.decayLengthUm ?? metrics.decayLengthUm,
      thumbnailGrid: thumb,
    };
  });

  const sortedModes = sortEigenModes(enrichedModes, input.sortBy);
  const matchedBySelectedId = input.selectedModeId
    ? sortedModes.find((m) => m.id === input.selectedModeId)
    : undefined;
  const matchedByFallbackRef =
    !matchedBySelectedId && input.fallbackActiveRef
      ? findEigenModeForFieldRef(sortedModes, input.fallbackActiveRef)
      : undefined;
  const selectedMode = matchedBySelectedId ?? matchedByFallbackRef ?? sortedModes[0] ?? null;
  const spectrumContext = resolveEigenSpectrumContext(enrichedModes);

  const selectedVector = selectedMode ? resolveModeVector(selectedMode) : undefined;

  const stiffness = resolveSignedStiffnessState(selectedMode, selectedVector, {
    allowClientEstimate: input.allowClientStiffnessEstimate,
    material: input.material,
  });

  // Build N x N Hermitian & symplectic overlap matrices (memoized across selectedModeId changes)
  const overlapInputs: ModeOverlapInput[] = [];
  for (const mode of sortedModes) {
    const vec = resolveModeVector(mode);
    if (!vec) continue;
    overlapInputs.push({
      id: mode.id,
      label: mode.label,
      vector: vec,
      frequencyGHz: mode.frequencyGHz,
      linewidthFwhmGHz: mode.linewidthFwhmGHz,
      ...(mode.m0Dir ? { m0Dir: mode.m0Dir } : {}),
      ...(mode.meshId ? { meshId: mode.meshId } : {}),
      ...(mode.weights ? { weights: mode.weights } : {}),
    });
  }

  const sharedWeights = sortedModes.find((m) => m.weights)?.weights ?? null;
  const overlapMatrix = computeOverlapMatrixMemoized(
    overlapInputs,
    sharedWeights,
    buildModeVectorCacheKey("__overlap__", baseCacheScope),
  );

  return {
    modes: enrichedModes,
    sortedModes,
    selectedMode,
    spectrumContext,
    stiffness,
    overlapMatrix,
    loadedVectorCount: overlapInputs.length,
    activeDerivedDataset,
    availableDerivedDatasets,
    hasRealModes: enrichedModes.length > 0,
    cacheScope: baseCacheScope,
  };
}

/** Converts mode catalog entries into `BulkModeLoadRequest[]` for the Call E bounded LRU loader. */
export function buildBulkLoadRequestsFromModes(
  modes: readonly EigenModeEntry[],
  cacheScope?: ModeVectorCacheScope | null,
): BulkModeLoadRequest[] {
  return modes
    .filter((m) => m.hasSpatialVector || Boolean(m.inlineVector))
    .map((m) => {
      const modeScope = buildEigenModeVectorCacheScope({
        cacheScope,
        mode: m,
      });
      return {
        modeId: m.id,
        cacheKey: buildModeVectorCacheKey(m.id, modeScope),
        ...(modeScope.apiBaseUrl ? { apiBaseUrl: modeScope.apiBaseUrl } : {}),
        ...(modeScope.sessionId ? { sessionId: modeScope.sessionId } : {}),
        ...(modeScope.sessionScopeKey ? { sessionScopeKey: modeScope.sessionScopeKey } : {}),
        ...(modeScope.sourceId ? { sourceId: modeScope.sourceId } : {}),
        label: m.label,
        ...(modeScope.runId ? { runId: modeScope.runId } : {}),
        ...(modeScope.folderPath ? { folderPath: modeScope.folderPath } : {}),
        ...(modeScope.projectId ? { projectId: modeScope.projectId } : {}),
        ...(modeScope.stageId ? { stageId: modeScope.stageId } : {}),
        ...(modeScope.quantityId ? { quantityId: modeScope.quantityId } : {}),
        ...(modeScope.fieldId ? { fieldId: modeScope.fieldId } : {}),
        ...(modeScope.fieldQuantityId ? { fieldQuantityId: modeScope.fieldQuantityId } : {}),
        ...(modeScope.fieldRevision ? { fieldRevision: modeScope.fieldRevision } : {}),
        ...(modeScope.fieldResourceKey ? { fieldResourceKey: modeScope.fieldResourceKey } : {}),
        ...(modeScope.snapshotId ? { snapshotId: modeScope.snapshotId } : {}),
        ...(m.inlineVector ? { inlineVector: m.inlineVector } : {}),
      };
    });
}

// Numeric Inferno LUT for pure ImageData thumbnail rendering (0 raw hex/rgb literals)
const THUMB_LUT: readonly (readonly [number, number, number])[] = [
  [14, 11, 32],
  [70, 20, 118],
  [148, 38, 108],
  [214, 78, 66],
  [248, 162, 34],
  [252, 250, 168],
];

/** Builds RGBA pixel buffer for a mode thumbnail canvas (`0` raw hex/rgb literals). */
export function buildModeThumbnailPixels(
  grid: EigenModeThumbnailGrid,
): { readonly width: number; readonly height: number; readonly rgba: Uint8ClampedArray } {
  const { nu, nv, amplitude } = grid;
  const rgba = new Uint8ClampedArray(nu * nv * 4);
  const extrema = minMaxFinite(amplitude);
  const maxVal = extrema && extrema.max > 1e-12 ? extrema.max : 1;

  for (let i = 0; i < nu * nv; i++) {
    const t = Math.max(0, Math.min(1, (amplitude[i] ?? 0) / maxVal));
    const scaled = t * (THUMB_LUT.length - 1);
    const idx0 = Math.min(THUMB_LUT.length - 2, Math.floor(scaled));
    const frac = scaled - idx0;
    const c0 = THUMB_LUT[idx0]!;
    const c1 = THUMB_LUT[idx0 + 1]!;
    const out = i * 4;
    rgba[out] = Math.round(c0[0] + frac * (c1[0] - c0[0]));
    rgba[out + 1] = Math.round(c0[1] + frac * (c1[1] - c0[1]));
    rgba[out + 2] = Math.round(c0[2] + frac * (c1[2] - c0[2]));
    rgba[out + 3] = 255;
  }
  return { width: nu, height: nv, rgba };
}

/** Generates a reproducible Python script for eigenmode Verba-Korber & overlap analysis. */
export function generateEigensolvePythonSnippet(
  selectedMode: EigenModeEntry | null,
  maxModes: number,
  maxBytes: number,
): string {
  const maxMb = Math.round(maxBytes / (1024 * 1024));
  const pyFloat = (v: number | undefined, decimals: number, fallback: string): string =>
    v !== undefined && Number.isFinite(v) ? v.toFixed(decimals) : fallback;
  return [
    "# Fullmag Analyze Studio — Eigenmode Diagnostics & Hermitian Overlap",
    "import numpy as np",
    "",
    `selected_mode = ${JSON.stringify(selectedMode?.label ?? "None")}`,
    `frequency_GHz = ${pyFloat(selectedMode?.frequencyGHz, 4, "0.0")}`,
    `ellipticity_E = ${pyFloat(selectedMode?.ellipticityFactor, 4, "1.0")}`,
    `veff_ratio = ${pyFloat(selectedMode?.veffRatio, 4, "1.0")}`,
    `alpha_eff = ${pyFloat(selectedMode?.alphaEff, 6, String(DEFAULT_PERMALLOY_PARAMS.alpha))}`,
    `lru_cap_modes = ${maxModes}`,
    `lru_cap_mib = ${maxMb}`,
    "",
    "def hermitian_overlap(m_i, m_j, weights=None):",
    "    w = 1.0 if weights is None else weights[:, None]",
    "    num = np.abs(np.sum(w * np.conj(m_i) * m_j))",
    "    den = np.sqrt(np.sum(w * np.abs(m_i)**2) * np.sum(w * np.abs(m_j)**2))",
    "    return float(num / max(den, 1e-30))",
  ].join("\n");
}
