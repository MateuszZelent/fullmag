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
  AnalysisResultItemPageResource,
} from "@/kernel/api/apiTypes";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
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
  fetchRunScopedDatasets,
  type ControlRoomApiTargetLike,
  type RunScopedDatasetsQuery,
  type TrajectoryPostprocessingClient,
  type TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  buildModeVectorCacheKey,
  type BoundedModeLruLoader,
  type BulkModeLoadRequest,
  type ModeVectorCacheScope,
} from "./bulkModeLoader";

export type EigenModeSortKey = "frequency" | "eta" | "veff" | "alpha_eff";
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

export interface EigenModeEntry {
  readonly id: string;
  readonly modeIndex: number;
  readonly label: string;
  readonly frequencyGHz: number;
  /** Virtual antenna coupling weight eta_nu in [0, 1]. */
  readonly eta: number;
  /** Normalized effective mode volume V_eff / V in (0, 1]. */
  readonly veffRatio: number;
  /** Inverse participation ratio IPR = V / V_eff >= 1. */
  readonly ipr: number;
  /** Verba-Korber ellipticity factor E_nu >= 1. */
  readonly ellipticityFactor: number;
  /** Effective modal damping alpha_eff = alpha * E_nu. */
  readonly alphaEff: number;
  readonly linewidthFwhmGHz: number;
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
  readonly sampleIndex?: number;
  readonly sampleId?: string;
  readonly branchId?: string;
  readonly kVectorRadPerM?: readonly [number, number, number];
  readonly quantityId?: string;
  readonly snapshotId?: string;
  readonly discretization: "fdm" | "fem" | "trajectory";
  readonly hasSpatialVector: boolean;
  readonly inlineVector?: ComplexModeVector | null;
  readonly thumbnailGrid?: EigenModeThumbnailGrid | null;
}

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
  readonly stiffness: ResolvedSignedStiffnessState;
  readonly overlapMatrix: ModeOverlapMatrixResult | null;
  readonly loadedVectorCount: number;
  readonly activeDerivedDataset: DerivedDataset | null;
  readonly availableDerivedDatasets: readonly DerivedDataset[];
  readonly hasRealModes: boolean;
  readonly cacheScope: ModeVectorCacheScope;
}

/**
 * Sorts eigenmodes deterministically by `f | eta_nu | V_eff/V | alpha_eff`.
 */
export function sortEigenModes(
  modes: readonly EigenModeEntry[],
  sortBy: EigenModeSortKey,
): EigenModeEntry[] {
  const copy = [...modes];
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
  return {
    id: `eigen-mode:${mode.id}`,
    sourceId,
    sourceKind: "eigen-mode",
    discretization: mode.discretization,
    label: `${mode.label} (${formatEigenNumber(mode.frequencyGHz, 2, "GHz")})`,
    ...(mode.runId ? { runId: mode.runId } : {}),
    ...(mode.folderPath ? { folderPath: mode.folderPath } : {}),
    ...(mode.stageId ? { stageId: mode.stageId } : {}),
    ...(mode.hasSpatialVector && mode.quantityId ? { quantityId: mode.quantityId } : {}),
    ...(mode.hasSpatialVector && mode.snapshotId ? { snapshotId: mode.snapshotId } : {}),
    modeIndex: mode.modeIndex,
    modeId: mode.id,
    frequencyHz: mode.frequencyGHz * 1e9,
    representation: "amplitude",
    showNodes: true,
    showArrows: false,
    plane: "xy",
    sliceFraction: 0.5,
  };
}

/** Loads a single mode thumbnail click into `analysisContextStore.setActiveResultFieldRef`. */
export function selectEigenModeIntoContext(
  mode: EigenModeEntry,
  store: AnalysisContextStore,
): ActiveResultFieldRef {
  const sourceId = store.get().activeSource?.id ?? mode.runId ?? "eigensolve";
  const ref = buildModeFieldRef(mode, sourceId);
  store.setActiveResultFieldRef(ref);
  store.patchFocus({
    modeId: mode.id,
    frequencyHz: mode.frequencyGHz * 1e9,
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

  const alphaEff =
    typeof raw.alphaEff === "number" && Number.isFinite(raw.alphaEff)
      ? raw.alphaEff
      : typeof raw.alpha_eff === "number" && Number.isFinite(raw.alpha_eff)
        ? raw.alpha_eff
        : typeof raw.effective_damping === "number" && Number.isFinite(raw.effective_damping)
          ? raw.effective_damping
          : imagFreq != null && freqGHz > 0
            ? Math.abs(imagFreq) / freqGHz
            : Number.NaN;

  const lw =
    typeof raw.linewidthFwhmGHz === "number" && Number.isFinite(raw.linewidthFwhmGHz)
      ? raw.linewidthFwhmGHz
      : typeof raw.linewidth_ghz === "number" && Number.isFinite(raw.linewidth_ghz)
        ? raw.linewidth_ghz
        : Number.isFinite(alphaEff)
          ? 2 * alphaEff * freqGHz
          : Number.NaN;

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
      : typeof raw.branchId === "string" && raw.branchId.trim().length > 0
        ? raw.branchId.trim()
        : undefined;
  const rawKVec = raw.k_rad_per_m ?? raw.k_vector_rad_per_m ?? raw.wavevector_rad_per_m ?? raw.kVectorRadPerM;
  const kVectorRadPerM: readonly [number, number, number] | undefined =
    Array.isArray(rawKVec) &&
    rawKVec.length >= 3 &&
    rawKVec.slice(0, 3).every((v) => typeof v === "number" && Number.isFinite(v))
      ? [Number(rawKVec[0]), Number(rawKVec[1]), Number(rawKVec[2])]
      : undefined;

  const modeIndex =
    typeof raw.modeIndex === "number"
      ? raw.modeIndex
      : typeof raw.raw_mode_index === "number"
        ? raw.raw_mode_index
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
  const isAnalysisModeFieldId = (value: string | null): value is string =>
    Boolean(
      value &&
        (value.startsWith("analysis:eigen:") || value.startsWith("analysis:frequency-response:")),
    );
  const directAnalysisFieldId = isAnalysisModeFieldId(rawModeFieldId)
    ? rawModeFieldId
    : isAnalysisModeFieldId(fieldRefFieldId)
      ? fieldRefFieldId
      : null;

  // For analysis eigenmode/frequency-response fields (`analysis:eigen:...`), the
  // run-scoped field endpoint routes directly on `:quantity_id = field_id` (NOT
  // `quantity_id=m&snapshot_id=analysis:eigen:...`, which is reserved for hysteresis snapshots).
  const quantityId =
    typeof raw.quantityId === "string" && raw.quantityId.length > 0
      ? raw.quantityId
      : directAnalysisFieldId
        ? directAnalysisFieldId
        : rawModeFieldId
          ? rawModeFieldId
          : typeof fieldRef?.quantity_id === "string" && fieldRef.quantity_id.length > 0
            ? fieldRef.quantity_id
            : undefined;

  const snapshotId =
    typeof raw.snapshotId === "string" && raw.snapshotId.length > 0
      ? raw.snapshotId
      : directAnalysisFieldId
        ? undefined
        : fieldRefFieldId ?? undefined;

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

  const hasSpatialVector =
    typeof raw.hasSpatialVector === "boolean"
      ? raw.hasSpatialVector
      : typeof raw.mode_field_available === "boolean"
        ? raw.mode_field_available
        : Boolean(raw.inlineVector || directAnalysisFieldId || fieldRef || rawModeFieldId || raw.quantityId);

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
  const stageId = typeof raw.stageId === "string" ? raw.stageId : ctx.stageId;
  const discretization =
    raw.discretization === "fdm" || raw.discretization === "fem" || raw.discretization === "trajectory"
      ? raw.discretization
      : (ctx.discretization ?? "fem");

  return {
    id,
    modeIndex,
    label,
    frequencyGHz: freqGHz,
    eta: typeof raw.eta === "number" && Number.isFinite(raw.eta) ? raw.eta : Number.NaN,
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
    ...(branchId ? { branchId } : {}),
    ...(kVectorRadPerM ? { kVectorRadPerM } : {}),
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

  if (Array.isArray(rec.modes)) {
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
        ...(typeof sampleRec.branch_id === "string" ? { branch_id: sampleRec.branch_id } : {}),
        ...(sampleRec.k_rad_per_m !== undefined
          ? { k_rad_per_m: sampleRec.k_rad_per_m }
          : sampleRec.k_vector_rad_per_m !== undefined
            ? { k_vector_rad_per_m: sampleRec.k_vector_rad_per_m }
            : sampleRec.wavevector_rad_per_m !== undefined
              ? { wavevector_rad_per_m: sampleRec.wavevector_rad_per_m }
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
  for (let i = 0; i < rawList.length; i++) {
    const parsed = parseSingleNativeModeRecord(rawList[i]!, i, ctx);
    if (parsed) out.push(parsed);
  }
  return out;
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
  readonly fetchDatasetItems?: (
    runId: string,
    datasetId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<AnalysisResultItemPageResource>;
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

  const catalog = await listDatasets(runId, query, signal);
  const datasets = Array.isArray(catalog?.items) ? catalog.items : [];
  const eigenDatasets = datasets.filter(
    (ds) =>
      mapProductKindToDatasetKind(ds.product_kind, ds.title ?? "") === "eigen_spectrum" ||
      ds.product_kind === "modal_eigen",
  );
  const preferredDsId = deps.preferredDatasetId?.trim() || null;
  const preferredStageId = deps.preferredStageId?.trim() || null;
  const eigenDataset =
    (preferredDsId ? eigenDatasets.find((ds) => ds.dataset_id === preferredDsId) : undefined) ??
    (preferredStageId ? eigenDatasets.find((ds) => ds.stage_id === preferredStageId) : undefined) ??
    eigenDatasets[0];

  if (!eigenDataset) {
    return { datasetId: null, modes: [] };
  }

  const MAX_PAGES = 20;
  const allItems: AnalysisResultItemPageResource["items"] = [];
  let cursor: string | undefined;
  let lastPage: AnalysisResultItemPageResource | null = null;
  const seenCursors = new Set<string>();

  for (let pageIndex = 0; pageIndex < MAX_PAGES; pageIndex += 1) {
    const page = await loadItems(
      runId,
      eigenDataset.dataset_id,
      { ...query, limit: 200, ...(cursor ? { cursor } : {}) },
      signal,
    );
    lastPage = page;
    if (Array.isArray(page?.items) && page.items.length > 0) {
      allItems.push(...page.items);
    }
    const nextCursor =
      typeof page?.next_cursor === "string" && page.next_cursor.trim().length > 0
        ? page.next_cursor.trim()
        : null;
    if (!nextCursor || seenCursors.has(nextCursor) || !Array.isArray(page?.items) || page.items.length === 0) {
      break;
    }
    seenCursors.add(nextCursor);
    cursor = nextCursor;
  }

  const combinedPage = lastPage ? { ...lastPage, items: allItems } : { items: allItems };
  const resolvedStageId =
    typeof eigenDataset.stage_id === "string" && eigenDataset.stage_id.trim().length > 0
      ? eigenDataset.stage_id.trim()
      : eigenDataset.dataset_id;
  const modes = parseNativeEigenModesPayload(combinedPage, {
    runId,
    ...(folderPath ? { folderPath } : {}),
    stageId: resolvedStageId,
    discretization: source.discretization ?? "fem",
  });
  return { datasetId: eigenDataset.dataset_id, modes };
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
    "runId" | "folderPath" | "stageId" | "quantityId" | "snapshotId"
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

    return {
      ...mode,
      ellipticityFactor: keepOr(mode.ellipticityFactor, metrics.ellipticityFactor),
      ipr: keepOr(mode.ipr, metrics.ipr),
      veffRatio: keepOr(mode.veffRatio, metrics.veffRatio),
      alphaEff: keepOr(mode.alphaEff, metrics.alphaEff),
      linewidthFwhmGHz: keepOr(mode.linewidthFwhmGHz, metrics.linewidthFwhmGHz),
      qualityFactor: keepOr(mode.qualityFactor, metrics.qualityFactor),
      lifetimeNs: keepOr(mode.lifetimeNs, metrics.lifetimeNs),
      decayLengthUm: mode.decayLengthUm ?? metrics.decayLengthUm,
      thumbnailGrid: thumb,
    };
  });

  const sortedModes = sortEigenModes(enrichedModes, input.sortBy);
  const selectedMode =
    sortedModes.find((m) => m.id === input.selectedModeId) ?? sortedModes[0] ?? null;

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
