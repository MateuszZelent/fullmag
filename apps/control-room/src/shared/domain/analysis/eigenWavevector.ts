/**
 * Shared pure wavevector formatting, axis classification, and spatial Fourier peak
 * extraction helpers for modal eigenmodes (`k = 0` + FT projection and Bloch/Floquet `KPath`).
 *
 * Kept in `shared/domain/analysis` so `analysis-eigensolve`, `analysis-dispersion`,
 * and `analysis-plots` share one canonical wavevector contract with zero cross-module
 * store imports.
 */

const UNICODE_MINUS = "\u2212";
const THIN_SPACE = "\u2009";
export const EIGEN_ZERO_K_TOL_RAD_PER_M = 1e-12;

export type EigenWavevectorProvenance = "bloch" | "fourier-peak";

export type WavevectorAxisLabel = "k_x" | "k_y" | "k_z" | "k";

export interface FourierModePeakSummary {
  readonly modeIndex: number;
  readonly axisLabel: WavevectorAxisLabel;
  readonly axisUnit: readonly [number, number, number];
  /** Signed projected wavevector at maximum Fourier power (rad/um). */
  readonly peakKRadPerUm: number;
  /** Full 3D wavevector at maximum Fourier power (rad/m). */
  readonly peakKVectorRadPerM: readonly [number, number, number];
  readonly peakIntensity: number;
  /** Opposite-sign mirror peak coordinate (rad/um) when significant for standing waves. */
  readonly secondaryPeakKRadPerUm: number | null;
  /** True when opposite-sign mirror peak carries >= 50% of the primary peak power. */
  readonly isStandingMirrorPair: boolean;
}

export interface ExtractedFourierModePeaks {
  readonly axisLabel: WavevectorAxisLabel;
  readonly axisUnit: readonly [number, number, number];
  readonly kMinRadPerUm: number;
  readonly kMaxRadPerUm: number;
  readonly kPointCount: number;
  readonly peaksByModeIndex: ReadonlyMap<number, FourierModePeakSummary>;
}

export function isZeroWavevector(
  kVec: readonly [number, number, number] | null | undefined,
  tol = EIGEN_ZERO_K_TOL_RAD_PER_M,
): boolean {
  if (!kVec) return true;
  return kVec.every((c) => Number.isFinite(c) && Math.abs(c) <= tol);
}

export function classifyWavevectorAxis(
  dx: number,
  dy: number,
  dz: number,
): {
  readonly axisLabel: WavevectorAxisLabel;
  readonly axisUnit: readonly [number, number, number];
} {
  const span = Math.hypot(dx, dy, dz);
  const ux = span > EIGEN_ZERO_K_TOL_RAD_PER_M ? dx / span : 1;
  const uy = span > EIGEN_ZERO_K_TOL_RAD_PER_M ? dy / span : 0;
  const uz = span > EIGEN_ZERO_K_TOL_RAD_PER_M ? dz / span : 0;

  let axisLabel: WavevectorAxisLabel = "k";
  if (Math.abs(ux) >= 0.98) axisLabel = "k_x";
  else if (Math.abs(uy) >= 0.98) axisLabel = "k_y";
  else if (Math.abs(uz) >= 0.98) axisLabel = "k_z";

  return { axisLabel, axisUnit: [ux, uy, uz] };
}

export function formatSignedWavevectorScalar(valRadPerUm: number, decimals = 1): string {
  if (!Number.isFinite(valRadPerUm)) return "—";
  const rounded = Math.abs(valRadPerUm) < Math.pow(10, -(decimals + 1)) ? 0 : valRadPerUm;
  return rounded.toFixed(decimals).replace(/^-/, UNICODE_MINUS);
}

/**
 * Extracts per-mode dominant spatial Fourier peak wavevectors from an
 * `eigen_fourier_spectrum.v1` JSON payload.
 */
export function extractFourierModePeaksFromPayload(
  raw: unknown,
): ExtractedFourierModePeaks | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  if (obj.schema_version !== "eigen_fourier_spectrum.v1") return null;
  const rawK = obj.k_vectors_rad_per_m;
  const rawModes = obj.modes;
  if (!Array.isArray(rawK) || rawK.length < 2 || !Array.isArray(rawModes) || rawModes.length === 0) {
    return null;
  }

  const kVectors: [number, number, number][] = [];
  for (let i = 0; i < rawK.length; i += 1) {
    const entry = rawK[i];
    if (!Array.isArray(entry) || entry.length < 3) return null;
    const kx = Number(entry[0]);
    const ky = Number(entry[1]);
    const kz = Number(entry[2]);
    if (!Number.isFinite(kx) || !Number.isFinite(ky) || !Number.isFinite(kz)) return null;
    kVectors.push([kx, ky, kz]);
  }

  const firstK = kVectors[0]!;
  const lastK = kVectors[kVectors.length - 1]!;
  const { axisLabel, axisUnit } = classifyWavevectorAxis(
    lastK[0] - firstK[0],
    lastK[1] - firstK[1],
    lastK[2] - firstK[2],
  );
  const [ux, uy, uz] = axisUnit;

  const kAxisRadPerUm: number[] = new Array(kVectors.length);
  let kMinRadPerUm = Number.POSITIVE_INFINITY;
  let kMaxRadPerUm = Number.NEGATIVE_INFINITY;
  for (let j = 0; j < kVectors.length; j += 1) {
    const kv = kVectors[j]!;
    const coord = (kv[0] * ux + kv[1] * uy + kv[2] * uz) * 1e-6;
    kAxisRadPerUm[j] = coord;
    if (coord < kMinRadPerUm) kMinRadPerUm = coord;
    if (coord > kMaxRadPerUm) kMaxRadPerUm = coord;
  }

  const peaksByModeIndex = new Map<number, FourierModePeakSummary>();
  for (let i = 0; i < rawModes.length; i += 1) {
    const item = rawModes[i];
    if (!item || typeof item !== "object") continue;
    const rec = item as Record<string, unknown>;
    const total = rec.intensity_total;
    if (!Array.isArray(total) || total.length !== kVectors.length) continue;

    const modeIndex = Number.isFinite(Number(rec.mode_index))
      ? Math.trunc(Number(rec.mode_index))
      : i;

    let bestIdx = 0;
    let bestVal = -1;
    for (let j = 0; j < kVectors.length; j += 1) {
      const v = Number(total[j]);
      const clean = Number.isFinite(v) && v > 0 ? v : 0;
      if (clean > bestVal) {
        bestVal = clean;
        bestIdx = j;
      }
    }
    if (bestVal <= 0) continue;

    const peakKRadPerUm = kAxisRadPerUm[bestIdx] ?? 0;
    const peakKVectorRadPerM = kVectors[bestIdx]!;

    // Detect mirror opposite-sign standing-wave peak when primary peak is away from k = 0.
    let secondaryPeakKRadPerUm: number | null = null;
    let isStandingMirrorPair = false;
    if (Math.abs(peakKRadPerUm) > 0.25) {
      const wantNegative = peakKRadPerUm > 0;
      let oppIdx = -1;
      let oppVal = -1;
      for (let j = 0; j < kVectors.length; j += 1) {
        const coord = kAxisRadPerUm[j]!;
        if ((wantNegative && coord >= -0.25) || (!wantNegative && coord <= 0.25)) continue;
        const v = Number(total[j]);
        const clean = Number.isFinite(v) && v > 0 ? v : 0;
        if (clean > oppVal) {
          oppVal = clean;
          oppIdx = j;
        }
      }
      if (oppIdx >= 0 && oppVal >= bestVal * 0.5) {
        secondaryPeakKRadPerUm = kAxisRadPerUm[oppIdx] ?? null;
        isStandingMirrorPair = true;
      }
    }

    peaksByModeIndex.set(modeIndex, {
      modeIndex,
      axisLabel,
      axisUnit,
      peakKRadPerUm,
      peakKVectorRadPerM,
      peakIntensity: bestVal,
      secondaryPeakKRadPerUm,
      isStandingMirrorPair,
    });
  }

  if (peaksByModeIndex.size === 0) return null;
  return {
    axisLabel,
    axisUnit,
    kMinRadPerUm,
    kMaxRadPerUm,
    kPointCount: kVectors.length,
    peaksByModeIndex,
  };
}

function isSymbolicSampleLabel(sampleLabel: string | null | undefined): sampleLabel is string {
  if (!sampleLabel) return false;
  const trimmed = sampleLabel.trim();
  if (trimmed.length === 0 || trimmed.length > 14) return false;
  // Exclude raw coordinate tuples or generic "sample-0" tokens
  if (trimmed.startsWith("(") || trimmed.startsWith("[")) return false;
  if (/^k?-?sample[-_\s]*\d+$/i.test(trimmed)) return false;
  return true;
}

export function formatBlochWavevector(
  kVec: readonly [number, number, number],
  options: {
    readonly sampleLabel?: string | null;
    readonly compact?: boolean;
    readonly decimals?: number;
  } = {},
): string {
  const { sampleLabel = null, compact = false, decimals = compact ? 1 : 2 } = options;
  if (isZeroWavevector(kVec)) {
    if (compact) {
      return isSymbolicSampleLabel(sampleLabel) ? sampleLabel.trim() : "Γ (k=0)";
    }
    return isSymbolicSampleLabel(sampleLabel) && sampleLabel.trim() !== "Γ"
      ? `${sampleLabel.trim()} (k = 0)`
      : "k = 0 (Γ)";
  }

  const kx = kVec[0] * 1e-6;
  const ky = kVec[1] * 1e-6;
  const kz = kVec[2] * 1e-6;
  const mag = Math.hypot(kx, ky, kz);

  let coordStr: string;
  if (Math.abs(kx) >= 0.98 * mag) {
    coordStr = compact
      ? `k_x=${formatSignedWavevectorScalar(kx, decimals)}`
      : `k_x = ${formatSignedWavevectorScalar(kx, decimals)}${THIN_SPACE}rad/μm`;
  } else if (Math.abs(ky) >= 0.98 * mag) {
    coordStr = compact
      ? `k_y=${formatSignedWavevectorScalar(ky, decimals)}`
      : `k_y = ${formatSignedWavevectorScalar(ky, decimals)}${THIN_SPACE}rad/μm`;
  } else if (Math.abs(kz) >= 0.98 * mag) {
    coordStr = compact
      ? `k_z=${formatSignedWavevectorScalar(kz, decimals)}`
      : `k_z = ${formatSignedWavevectorScalar(kz, decimals)}${THIN_SPACE}rad/μm`;
  } else if (Math.abs(kz) <= 1e-6) {
    coordStr = compact
      ? `(${formatSignedWavevectorScalar(kx, decimals)}, ${formatSignedWavevectorScalar(ky, decimals)})`
      : `k = (${formatSignedWavevectorScalar(kx, decimals)}, ${formatSignedWavevectorScalar(ky, decimals)}, 0)${THIN_SPACE}rad/μm`;
  } else {
    coordStr = compact
      ? `(${formatSignedWavevectorScalar(kx, decimals)}, ${formatSignedWavevectorScalar(ky, decimals)}, ${formatSignedWavevectorScalar(kz, decimals)})`
      : `k = (${formatSignedWavevectorScalar(kx, decimals)}, ${formatSignedWavevectorScalar(ky, decimals)}, ${formatSignedWavevectorScalar(kz, decimals)})${THIN_SPACE}rad/μm`;
  }

  if (isSymbolicSampleLabel(sampleLabel)) {
    const sym = sampleLabel.trim();
    if (sym !== coordStr && !coordStr.startsWith(sym)) {
      return `${sym} · ${coordStr}`;
    }
  }
  return coordStr;
}

export function formatFourierPeakWavevector(
  peak: Pick<FourierModePeakSummary, "axisLabel" | "peakKRadPerUm" | "secondaryPeakKRadPerUm" | "isStandingMirrorPair">,
  options: {
    readonly compact?: boolean;
    readonly decimals?: number;
    readonly includeK0Context?: boolean;
  } = {},
): string {
  const { compact = false, decimals = 1, includeK0Context = false } = options;
  const valStr = formatSignedWavevectorScalar(peak.peakKRadPerUm, decimals);
  if (compact) {
    return `${peak.axisLabel}* ${valStr}`;
  }
  const base = `FT ${peak.axisLabel}* = ${valStr}${THIN_SPACE}rad/μm`;
  const mirrorNote =
    includeK0Context && peak.isStandingMirrorPair && peak.secondaryPeakKRadPerUm != null
      ? ` (mirror ${formatSignedWavevectorScalar(peak.secondaryPeakKRadPerUm, decimals)})`
      : "";
  return includeK0Context ? `k = 0 · ${base}${mirrorNote}` : base;
}

export function formatModeWavevectorBadge(input: {
  readonly kVectorRadPerM?: readonly [number, number, number] | null;
  readonly sampleLabel?: string | null;
  readonly fourierPeak?: FourierModePeakSummary | null;
  readonly isMultiK?: boolean;
  readonly compact?: boolean;
  readonly includeK0Context?: boolean;
  readonly decimals?: number;
}): string | null {
  const {
    kVectorRadPerM,
    sampleLabel = null,
    fourierPeak = null,
    isMultiK = false,
    compact = false,
    includeK0Context = false,
    decimals,
  } = input;

  if (kVectorRadPerM && (!isZeroWavevector(kVectorRadPerM) || isMultiK)) {
    return formatBlochWavevector(kVectorRadPerM, { sampleLabel, compact, decimals });
  }
  if (fourierPeak) {
    return formatFourierPeakWavevector(fourierPeak, { compact, decimals, includeK0Context });
  }
  if (kVectorRadPerM && !compact) {
    return formatBlochWavevector(kVectorRadPerM, { sampleLabel, compact: false, decimals });
  }
  return null;
}

/**
 * Computes a deterministic numeric sort key for ordering eigenmodes by wavevector `k`:
 * - Multi-`k` Bloch dispersion: `pathS` (if finite) -> `sampleIndex` -> signed dominant `k`
 * - Single non-zero Bloch `k`: signed dominant `k` component (rad/um)
 * - `k = 0` + Fourier projection: signed dominant `k_peak` (rad/um)
 */
export function getModeWavevectorSortKey(input: {
  readonly kVectorRadPerM?: readonly [number, number, number] | null;
  readonly fourierPeak?: FourierModePeakSummary | null;
  readonly pathS?: number | null;
  readonly sampleIndex?: number;
  readonly isMultiK?: boolean;
}): number {
  const { kVectorRadPerM, fourierPeak, pathS, sampleIndex, isMultiK = false } = input;
  if (isMultiK) {
    if (pathS != null && Number.isFinite(pathS)) return pathS;
    if (sampleIndex != null && Number.isFinite(sampleIndex)) return sampleIndex;
  }
  if (kVectorRadPerM && !isZeroWavevector(kVectorRadPerM)) {
    const [kx, ky, kz] = kVectorRadPerM;
    const ax = Math.abs(kx);
    const ay = Math.abs(ky);
    const az = Math.abs(kz);
    if (ax >= ay && ax >= az) return kx * 1e-6;
    if (ay >= ax && ay >= az) return ky * 1e-6;
    return kz * 1e-6;
  }
  if (fourierPeak && Number.isFinite(fourierPeak.peakKRadPerUm)) {
    return fourierPeak.peakKRadPerUm;
  }
  if (kVectorRadPerM) return 0;
  return Number.POSITIVE_INFINITY;
}

/**
 * Computes a 1D plotting coordinate (rad/um) for a sequence of Bloch wavevectors:
 * - If collinear along a single direction, returns signed coordinate along that line.
 * - If multi-segment (e.g. Γ -> BV -> Γ -> DE), returns cumulative path arc length `s`.
 */
export function computeBlochPathCoordinatesRadPerUm(
  kVectors: readonly (readonly [number, number, number])[],
): {
  readonly axisLabel: string;
  readonly isCollinear: boolean;
  readonly coordsRadPerUm: readonly number[];
} {
  if (kVectors.length === 0) {
    return { axisLabel: "k (rad/μm)", isCollinear: true, coordsRadPerUm: [] };
  }
  if (kVectors.length === 1) {
    const kv = kVectors[0]!;
    const mag = Math.hypot(kv[0], kv[1], kv[2]) * 1e-6;
    return { axisLabel: "k (rad/μm)", isCollinear: true, coordsRadPerUm: [mag] };
  }

  // Check collinearity via first non-zero displacement vector
  let dirX = 0;
  let dirY = 0;
  let dirZ = 0;
  for (let i = 1; i < kVectors.length; i += 1) {
    const dx = kVectors[i]![0] - kVectors[0]![0];
    const dy = kVectors[i]![1] - kVectors[0]![1];
    const dz = kVectors[i]![2] - kVectors[0]![2];
    const n = Math.hypot(dx, dy, dz);
    if (n > EIGEN_ZERO_K_TOL_RAD_PER_M) {
      dirX = dx / n;
      dirY = dy / n;
      dirZ = dz / n;
      break;
    }
  }

  const hasDir = Math.hypot(dirX, dirY, dirZ) > 0.5;
  let collinear = hasDir;
  if (hasDir) {
    // Canonicalize positive axis direction when aligned with +x/+y/+z
    if (Math.abs(dirX) >= 0.98 && dirX < 0) {
      dirX = -dirX;
      dirY = -dirY;
      dirZ = -dirZ;
    } else if (Math.abs(dirY) >= 0.98 && dirY < 0) {
      dirX = -dirX;
      dirY = -dirY;
      dirZ = -dirZ;
    } else if (Math.abs(dirZ) >= 0.98 && dirZ < 0) {
      dirX = -dirX;
      dirY = -dirY;
      dirZ = -dirZ;
    }

    for (let i = 0; i < kVectors.length; i += 1) {
      const kv = kVectors[i]!;
      const norm = Math.hypot(kv[0], kv[1], kv[2]);
      if (norm <= EIGEN_ZERO_K_TOL_RAD_PER_M) continue;
      const proj = kv[0] * dirX + kv[1] * dirY + kv[2] * dirZ;
      const perp = Math.hypot(kv[0] - proj * dirX, kv[1] - proj * dirY, kv[2] - proj * dirZ);
      if (perp > norm * 0.02 + 1e-6) {
        collinear = false;
        break;
      }
    }
  }

  if (collinear) {
    const { axisLabel } = classifyWavevectorAxis(dirX, dirY, dirZ);
    const coords = kVectors.map((kv) => (kv[0] * dirX + kv[1] * dirY + kv[2] * dirZ) * 1e-6);
    return {
      axisLabel: `${axisLabel} (rad/μm)`,
      isCollinear: true,
      coordsRadPerUm: coords,
    };
  }

  const coords: number[] = [0];
  let s = 0;
  for (let i = 1; i < kVectors.length; i += 1) {
    const prev = kVectors[i - 1]!;
    const cur = kVectors[i]!;
    s += Math.hypot(cur[0] - prev[0], cur[1] - prev[1], cur[2] - prev[2]) * 1e-6;
    coords.push(s);
  }
  return {
    axisLabel: "k-path s (rad/μm)",
    isCollinear: false,
    coordsRadPerUm: coords,
  };
}
