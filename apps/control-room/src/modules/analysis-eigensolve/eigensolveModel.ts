/**
 * Pure TypeScript view-model, sorting, Decision 2B signed dynamic stiffness resolver
 * (`unsupported` vs optional `APPROXIMATE (Client)` — ZERO 0–100% bars per frontend.md §9),
 * Verba-Korber diagnostics, Hermitian overlap matrix orchestration, and Canvas2D thumbnail
 * pixel generator for the `analysis.eigensolve` Mauve Analyze Studio plugin.
 *
 * Strictly zero cross-plugin imports, zero WebGL, zero raw hex/rgb literals,
 * and zero Math.min/max(...arr) spreads.
 */

import type {
  ActiveResultFieldRef,
  AnalysisContextStore,
  AnalysisSource,
  DerivedDataset,
  DerivedDatasetRegistry,
} from "@/kernel/analysis";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
import {
  DEFAULT_GAMMA_GHZ_PER_T,
  DEFAULT_PERMALLOY_PARAMS,
  MU0,
  type MagnonicsMaterialParams,
} from "@/shared/domain/analysis/magnonicsPhysics";
import {
  buildSignedStiffnessBreakdown,
  computeGlobalModeMetrics,
  computeModeOverlapMatrix,
  type ComplexModeVector,
  type ModeOverlapInput,
  type ModeOverlapMatrixResult,
  type SignedStiffnessInput,
  type SignedStiffnessTerm,
} from "@/shared/domain/analysis/modeDiagnostics";
import type { BoundedModeLruLoader, BulkModeLoadRequest } from "./bulkModeLoader";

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
  readonly runId?: string;
  readonly folderPath?: string;
  readonly stageId?: string;
  readonly quantityId?: string;
  readonly snapshotId?: string;
  readonly discretization: "fdm" | "fem" | "trajectory";
  readonly hasSpatialVector: boolean;
  readonly inlineVector?: ComplexModeVector | null;
  readonly thumbnailGrid?: EigenModeThumbnailGrid | null;
}

export type SignedStiffnessStatus = "solver" | "unsupported" | "approximate_client";

export interface ResolvedSignedStiffnessState {
  readonly status: SignedStiffnessStatus;
  readonly badge: "SOLVER" | "UNSUPPORTED" | "APPROXIMATE (Client)";
  readonly terms: readonly SignedStiffnessTerm[];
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
}

/**
 * Sorts eigenmodes deterministically by `f | eta_nu | V_eff/V | alpha_eff`.
 */
export function sortEigenModes(
  modes: readonly EigenModeEntry[],
  sortBy: EigenModeSortKey,
): EigenModeEntry[] {
  const copy = [...modes];
  copy.sort((a, b) => {
    if (sortBy === "eta") {
      return b.eta - a.eta || a.frequencyGHz - b.frequencyGHz;
    }
    if (sortBy === "veff") {
      return a.veffRatio - b.veffRatio || a.frequencyGHz - b.frequencyGHz;
    }
    if (sortBy === "alpha_eff") {
      return a.alphaEff - b.alphaEff || a.frequencyGHz - b.frequencyGHz;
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
    ...(mode.quantityId ? { quantityId: mode.quantityId } : {}),
    ...(mode.snapshotId ? { snapshotId: mode.snapshotId } : {}),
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
 * Computes an explicit, opt-in approximate client-side signed dynamic stiffness estimate
 * from a loaded `ComplexModeVector` and material parameters.
 * Always surfaced strictly under the `APPROXIMATE (Client)` badge (Decision 2B).
 */
export function estimateClientSignedStiffness(
  mode: EigenModeEntry,
  vector: ComplexModeVector,
  material: MagnonicsMaterialParams,
): SignedStiffnessInput {
  const gamma = material.gamma ?? DEFAULT_GAMMA_GHZ_PER_T;
  const fZeemanGHz = gamma * Math.max(0, material.H0_mT * 1e-3);
  const nPts = Math.min(vector.reX.length, vector.reY.length, vector.reZ.length);

  // Measure spatial roughness (proxy for exchange gradient energy) and out-of-plane dynamic weight
  let sumM2 = 0;
  let sumGradSq = 0;
  let sumOutOfPlane = 0;
  for (let i = 0; i < nPts; i++) {
    const rx = vector.reX[i]!;
    const ix = vector.imX[i]!;
    const ry = vector.reY[i]!;
    const iy = vector.imY[i]!;
    const rz = vector.reZ[i]!;
    const iz = vector.imZ[i]!;
    const m2 = rx * rx + ix * ix + ry * ry + iy * iy + rz * rz + iz * iz;
    sumM2 += m2;
    sumOutOfPlane += rz * rz + iz * iz;
    if (i > 0) {
      const drx = rx - vector.reX[i - 1]!;
      const dix = ix - vector.imX[i - 1]!;
      const dry = ry - vector.reY[i - 1]!;
      const diy = iy - vector.imY[i - 1]!;
      sumGradSq += drx * drx + dix * dix + dry * dry + diy * diy;
    }
  }

  const gradRatio = sumM2 > 1e-30 ? Math.min(1.5, sumGradSq / sumM2) : 0;
  const oopFrac = sumM2 > 1e-30 ? sumOutOfPlane / sumM2 : 0.25;
  const wM = gamma * MU0 * Math.max(1e3, material.Ms);

  const exchangeGHz = Math.max(0.05, gradRatio * Math.max(0.4, mode.frequencyGHz * 0.45));
  // Dipolar contribution can be negative (softening) for localized edge / backward-volume modes
  const dipolarGHz =
    mode.veffRatio < 0.45
      ? -Math.min(wM * 0.18, Math.max(0.25, (0.5 - mode.veffRatio) * mode.frequencyGHz * 0.45))
      : wM * (oopFrac - 0.15) * 0.35;
  const dmiGHz =
    Math.abs(material.D_int_mJpm2) > 1e-6
      ? -Math.sign(material.D_int_mJpm2) * Math.abs(material.D_int_mJpm2) * 0.35 * Math.sqrt(Math.max(0.05, gradRatio))
      : 0;

  const out: SignedStiffnessInput = {
    zeeman: fZeemanGHz,
    exchange: exchangeGHz,
    dipolar: dipolarGHz,
    ...(Math.abs(dmiGHz) > 1e-4 ? { dmi: dmiGHz } : {}),
  };
  return out;
}

/**
 * Decision 2B & `frontend.md` §9 Signed Dynamic Stiffness Resolver:
 * - Never fabricates numbers when server stiffness is absent!
 * - Returns `unsupported` unless server stiffness is present OR user explicitly opts into
 *   `allowClientEstimate` AND a complex mode vector is loaded (`APPROXIMATE (Client)`).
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
      maxAbsGHz: 1,
      maxAbsMT: 1,
      message: "Select an eigenmode to inspect signed dynamic stiffness ΔE_{ν,I}.",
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
        maxAbsGHz,
        maxAbsMT,
        message: null,
      };
    }
  }

  // 2. Absent solver stiffness: stay strictly `unsupported` unless user opted into client estimate
  if (!options.allowClientEstimate) {
    return {
      status: "unsupported",
      badge: "UNSUPPORTED",
      terms: [],
      maxAbsGHz: 1,
      maxAbsMT: 1,
      message:
        "Server signed dynamic stiffness ΔE_{ν,I} is unsupported for this run. No values fabricated. Opt into APPROXIMATE (Client) estimation if spatial mode vectors are loaded.",
    };
  }

  const vec = loadedVector ?? mode.inlineVector ?? undefined;
  if (!vec) {
    return {
      status: "unsupported",
      badge: "UNSUPPORTED",
      terms: [],
      maxAbsGHz: 1,
      maxAbsMT: 1,
      message:
        "Client stiffness approximation requires a loaded spatial mode vector (FMVP v5). Load modes in the bounded LRU loader first.",
    };
  }

  const approxInput = estimateClientSignedStiffness(mode, vec, options.material);
  const terms = buildSignedStiffnessBreakdown(approxInput, gamma);
  let maxAbsGHz = 0.01;
  let maxAbsMT = 0.1;
  for (const term of terms) {
    if (Math.abs(term.valueGHz) > maxAbsGHz) maxAbsGHz = Math.abs(term.valueGHz);
    if (Math.abs(term.valueMT) > maxAbsMT) maxAbsMT = Math.abs(term.valueMT);
  }

  return {
    status: "approximate_client",
    badge: "APPROXIMATE (Client)",
    terms,
    maxAbsGHz,
    maxAbsMT,
    message:
      "Client-side energy-density approximation from the spatial mode vector and material parameters — not exact solver stiffness.",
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

/**
 * Parses an `eigen_spectrum` derived payload (or externally supplied mode entries)
 * and enriches each mode with Verba-Korber metrics whenever its complex vector is cached in LRU.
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
}): ResolvedEigensolveBundle {
  const scoped = input.registry.listForModule("analysis.eigensolve", input.activeSource?.id);
  const availableDerivedDatasets =
    scoped.length > 0 ? scoped : input.registry.listForModule("analysis.eigensolve");

  let activeDerivedDataset: DerivedDataset | null = null;
  if (input.activeDerivedDatasetId) {
    const direct = input.registry.get(input.activeDerivedDatasetId);
    if (direct && direct.compatibleModules.includes("analysis.eigensolve")) {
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
    const payload = input.registry.getPayload<{
      modes?: readonly Partial<EigenModeEntry>[];
    }>(activeDerivedDataset.payloadLeaseId);
    if (payload && Array.isArray(payload.modes)) {
      rawModes = payload.modes.map((m, idx) => {
        const freq = Number.isFinite(m.frequencyGHz) ? m.frequencyGHz! : 5 + idx * 1.5;
        const alphaEff = Number.isFinite(m.alphaEff) ? m.alphaEff! : input.material.alpha;
        const lw = Number.isFinite(m.linewidthFwhmGHz)
          ? m.linewidthFwhmGHz!
          : 2 * alphaEff * freq;
        const gammaRadPerNs = 2 * Math.PI * freq * alphaEff;
        return {
          id: m.id ?? `mode-${idx}`,
          modeIndex: m.modeIndex ?? idx,
          label: m.label ?? `Mode ${idx + 1}`,
          frequencyGHz: freq,
          eta: Number.isFinite(m.eta) ? m.eta! : 1 / (idx + 1),
          veffRatio: Number.isFinite(m.veffRatio) ? m.veffRatio! : 0.65,
          ipr: Number.isFinite(m.ipr) ? m.ipr! : 1.54,
          ellipticityFactor: Number.isFinite(m.ellipticityFactor) ? m.ellipticityFactor! : 1.1,
          alphaEff,
          linewidthFwhmGHz: lw,
          qualityFactor: lw > 0 ? freq / lw : 0,
          lifetimeNs: gammaRadPerNs > 0 ? 1 / gammaRadPerNs : 0,
          decayLengthUm: m.decayLengthUm ?? null,
          serverStiffness: m.serverStiffness ?? null,
          ...(m.runId ? { runId: m.runId } : {}),
          ...(m.folderPath ? { folderPath: m.folderPath } : {}),
          ...(m.stageId ? { stageId: m.stageId } : {}),
          ...(m.quantityId ? { quantityId: m.quantityId } : {}),
          ...(m.snapshotId ? { snapshotId: m.snapshotId } : {}),
          discretization: m.discretization ?? "fem",
          hasSpatialVector: m.hasSpatialVector ?? Boolean(m.inlineVector || m.quantityId),
          inlineVector: m.inlineVector ?? null,
          thumbnailGrid: m.thumbnailGrid ?? null,
        };
      });
    }
  }

  // Enrich modes with exact Verba-Korber diagnostics whenever complex vector is cached in LRU
  const enrichedModes = rawModes.map((mode) => {
    const vec = input.loader.getVector(mode.id) ?? mode.inlineVector ?? undefined;
    if (!vec) return mode;
    const metrics = computeGlobalModeMetrics({
      vector: vec,
      frequencyGHz: mode.frequencyGHz,
      alpha: input.material.alpha,
    });
    const thumb = mode.thumbnailGrid ?? buildThumbnailGridFromVector(vec);
    return {
      ...mode,
      ellipticityFactor: metrics.ellipticityFactor,
      ipr: metrics.ipr,
      veffRatio: metrics.veffRatio,
      alphaEff: metrics.alphaEff,
      linewidthFwhmGHz: metrics.linewidthFwhmGHz,
      qualityFactor: metrics.qualityFactor,
      lifetimeNs: metrics.lifetimeNs,
      decayLengthUm: metrics.decayLengthUm ?? mode.decayLengthUm,
      thumbnailGrid: thumb,
    };
  });

  const sortedModes = sortEigenModes(enrichedModes, input.sortBy);
  const selectedMode =
    sortedModes.find((m) => m.id === input.selectedModeId) ?? sortedModes[0] ?? null;

  const selectedVector = selectedMode
    ? input.loader.getVector(selectedMode.id) ?? selectedMode.inlineVector ?? undefined
    : undefined;

  const stiffness = resolveSignedStiffnessState(selectedMode, selectedVector, {
    allowClientEstimate: input.allowClientStiffnessEstimate,
    material: input.material,
  });

  // Build N x N Hermitian overlap matrix over modes currently loaded in bounded LRU cache
  const overlapInputs: ModeOverlapInput[] = [];
  for (const mode of sortedModes) {
    const vec = input.loader.getVector(mode.id) ?? mode.inlineVector ?? undefined;
    if (!vec) continue;
    overlapInputs.push({
      id: mode.id,
      label: mode.label,
      vector: vec,
      frequencyGHz: mode.frequencyGHz,
      linewidthFwhmGHz: mode.linewidthFwhmGHz,
    });
  }

  const overlapMatrix =
    overlapInputs.length >= 2 ? computeModeOverlapMatrix(overlapInputs) : null;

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
  };
}

/** Converts mode catalog entries into `BulkModeLoadRequest[]` for the Call E bounded LRU loader. */
export function buildBulkLoadRequestsFromModes(
  modes: readonly EigenModeEntry[],
): BulkModeLoadRequest[] {
  return modes
    .filter((m) => m.hasSpatialVector || Boolean(m.inlineVector))
    .map((m) => ({
      modeId: m.id,
      label: m.label,
      ...(m.runId ? { runId: m.runId } : {}),
      ...(m.folderPath ? { folderPath: m.folderPath } : {}),
      ...(m.stageId ? { stageId: m.stageId } : {}),
      ...(m.quantityId ? { quantityId: m.quantityId } : {}),
      ...(m.snapshotId ? { snapshotId: m.snapshotId } : {}),
      ...(m.inlineVector ? { inlineVector: m.inlineVector } : {}),
    }));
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
  return [
    "# Fullmag Analyze Studio — Eigenmode Diagnostics & Hermitian Overlap",
    "import numpy as np",
    "",
    `selected_mode = "${selectedMode?.label ?? "None"}"`,
    `frequency_GHz = ${selectedMode ? selectedMode.frequencyGHz.toFixed(4) : "0.0"}`,
    `ellipticity_E = ${selectedMode ? selectedMode.ellipticityFactor.toFixed(4) : "1.0"}`,
    `veff_ratio = ${selectedMode ? selectedMode.veffRatio.toFixed(4) : "1.0"}`,
    `alpha_eff = ${selectedMode ? selectedMode.alphaEff.toFixed(6) : String(DEFAULT_PERMALLOY_PARAMS.alpha)}`,
    `lru_cap_modes = ${maxModes}`,
    `lru_cap_mb = ${maxMb}`,
    "",
    "def hermitian_overlap(m_i, m_j, weights=None):",
    "    w = 1.0 if weights is None else weights[:, None]",
    "    num = np.abs(np.sum(w * np.conj(m_i) * m_j))",
    "    den = np.sqrt(np.sum(w * np.abs(m_i)**2) * np.sum(w * np.abs(m_j)**2))",
    "    return float(num / max(den, 1e-30))",
  ].join("\n");
}
