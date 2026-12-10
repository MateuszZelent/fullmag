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

export type WavevectorAxisLabel = "k_x" | "k_y" | "k_z" | "k" | "k-path s";
export type WavevectorCoordinateKind = "signed_projection" | "path_arclength";

export interface FourierModePeakSummary {
  readonly modeIndex: number;
  readonly axisLabel: WavevectorAxisLabel;
  readonly axisUnit: readonly [number, number, number] | null;
  readonly coordinatesKind?: WavevectorCoordinateKind;
  /** Coordinate at maximum Fourier power: signed k projection or path arclength (rad/um). */
  readonly peakKRadPerUm: number;
  /** Full 3D wavevector at maximum Fourier power (rad/m). */
  readonly peakKVectorRadPerM: readonly [number, number, number];
  /** Exact sampled wavevector of the opposite-k partner when present (rad/m). */
  readonly secondaryPeakKVectorRadPerM?: readonly [number, number, number] | null;
  readonly peakIntensity: number;
  /** Opposite-sign mirror peak coordinate (rad/um) when significant for standing waves. */
  readonly secondaryPeakKRadPerUm: number | null;
  /** True when opposite-sign mirror peak carries >= 50% of the primary peak power. */
  readonly isStandingMirrorPair: boolean;
}

export interface ExtractedFourierModePeaks {
  readonly axisLabel: WavevectorAxisLabel;
  readonly axisUnit: readonly [number, number, number] | null;
  readonly coordinatesKind: WavevectorCoordinateKind;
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
  if (
    obj.schema_version !== "eigen_fourier_spectrum.v1" &&
    obj.schema_version !== "eigen_fourier_spectrum.v2"
  ) return null;
  const rawK = obj.k_vectors_rad_per_m;
  const rawModes = obj.modes;
  if (!Array.isArray(rawK) || rawK.length === 0 || !Array.isArray(rawModes) || rawModes.length === 0) {
    return null;
  }

  const kVectors: [number, number, number][] = [];
  for (const entry of rawK) {
    if (!Array.isArray(entry) || entry.length !== 3) return null;
    const kx = Number(entry[0]);
    const ky = Number(entry[1]);
    const kz = Number(entry[2]);
    if (!Number.isFinite(kx) || !Number.isFinite(ky) || !Number.isFinite(kz)) return null;
    kVectors.push([kx, ky, kz]);
  }

  const path = computeBlochPathCoordinatesRadPerUm(kVectors);
  const axisLabel: WavevectorAxisLabel =
    path.coordinatesKind === "path_arclength" ? "k-path s" :
      path.axisLabel.startsWith("k_x") ? "k_x" :
        path.axisLabel.startsWith("k_y") ? "k_y" :
          path.axisLabel.startsWith("k_z") ? "k_z" : "k";
  const kAxisRadPerUm = path.coordsRadPerUm;
  let kMinRadPerUm = Number.POSITIVE_INFINITY;
  let kMaxRadPerUm = Number.NEGATIVE_INFINITY;
  for (const coord of kAxisRadPerUm) {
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

    const modeIndex = Number.isSafeInteger(Number(rec.mode_index)) && Number(rec.mode_index) >= 0
      ? Number(rec.mode_index)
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

    // A mirror is a sampled vector near the exact physical opposite -k, not merely
    // any strong point with a negative scalar coordinate.
    let secondaryPeakKRadPerUm: number | null = null;
    let secondaryPeakKVectorRadPerM: readonly [number, number, number] | null = null;
    let isStandingMirrorPair = false;
    const peakNorm = Math.hypot(...peakKVectorRadPerM);
    if (path.coordinatesKind === "signed_projection" && peakNorm > 0) {
      const oppositeTolerance = Math.max(1e-6, peakNorm * 1e-6);
      let oppIdx = -1;
      let oppVal = -1;
      let oppDistance = Number.POSITIVE_INFINITY;
      for (let j = 0; j < kVectors.length; j += 1) {
        if (j === bestIdx) continue;
        const candidate = kVectors[j]!;
        const distance = Math.hypot(
          candidate[0] + peakKVectorRadPerM[0],
          candidate[1] + peakKVectorRadPerM[1],
          candidate[2] + peakKVectorRadPerM[2],
        );
        if (distance > oppositeTolerance) continue;
        const value = Number(total[j]);
        const clean = Number.isFinite(value) && value > 0 ? value : 0;
        if (clean > oppVal || (clean === oppVal && distance < oppDistance)) {
          oppVal = clean;
          oppIdx = j;
          oppDistance = distance;
        }
      }
      if (oppIdx >= 0 && oppVal >= bestVal * 0.5) {
        secondaryPeakKRadPerUm = kAxisRadPerUm[oppIdx] ?? null;
        secondaryPeakKVectorRadPerM = kVectors[oppIdx]!;
        isStandingMirrorPair = true;
      }
    }

    peaksByModeIndex.set(modeIndex, {
      modeIndex,
      axisLabel,
      axisUnit: path.directionUnit,
      coordinatesKind: path.coordinatesKind,
      peakKRadPerUm,
      peakKVectorRadPerM,
      secondaryPeakKVectorRadPerM,
      peakIntensity: bestVal,
      secondaryPeakKRadPerUm,
      isStandingMirrorPair,
    });
  }

  if (peaksByModeIndex.size === 0) return null;
  return {
    axisLabel,
    axisUnit: path.directionUnit,
    coordinatesKind: path.coordinatesKind,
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
  peak: Pick<FourierModePeakSummary, "axisLabel" | "peakKRadPerUm" | "secondaryPeakKRadPerUm" | "isStandingMirrorPair"> & { readonly coordinatesKind?: WavevectorCoordinateKind },
  options: {
    readonly compact?: boolean;
    readonly decimals?: number;
    readonly includeK0Context?: boolean;
  } = {},
): string {
  const { compact = false, decimals = 1, includeK0Context = false } = options;
  const valStr = formatSignedWavevectorScalar(peak.peakKRadPerUm, decimals);
  const coordLabel = peak.coordinatesKind === "path_arclength" ? "s" : `${peak.axisLabel}*`;
  if (compact) {
    return `${coordLabel} ${valStr}`;
  }
  const base = `FT ${coordLabel} = ${valStr}${THIN_SPACE}rad/μm`;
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
 * Computes a 1D plotting coordinate (rad/um) for sampled wavevectors.
 * Fourier grids use signed projections for collinear, unordered samples; ordered Bloch
 * paths can set `preserveTraversal` so a retraced segment gets cumulative arclength `s`.
 * Geometrically non-collinear paths always use cumulative arclength.
 */
export interface WavevectorPathCoordinates {
  readonly axisLabel: string;
  readonly isCollinear: boolean;
  readonly coordinatesKind: WavevectorCoordinateKind;
  readonly coordsRadPerUm: readonly number[];
  readonly directionUnit: readonly [number, number, number] | null;
  readonly originRadPerM: readonly [number, number, number] | null;
}

export function computeBlochPathCoordinatesRadPerUm(
  kVectors: readonly (readonly [number, number, number])[],
  options: { readonly preserveTraversal?: boolean } = {},
): WavevectorPathCoordinates {
  if (kVectors.length === 0) {
    return {
      axisLabel: "k (rad/μm)",
      isCollinear: true,
      coordinatesKind: "path_arclength",
      coordsRadPerUm: [],
      directionUnit: null,
      originRadPerM: null,
    };
  }
  const origin = kVectors[0]!;
  let dirX = 0;
  let dirY = 0;
  let dirZ = 0;
  let directionFound = false;
  for (let i = 1; i < kVectors.length; i += 1) {
    const dx = kVectors[i]![0] - origin[0];
    const dy = kVectors[i]![1] - origin[1];
    const dz = kVectors[i]![2] - origin[2];
    const norm = Math.hypot(dx, dy, dz);
    if (norm > EIGEN_ZERO_K_TOL_RAD_PER_M) {
      dirX = dx / norm;
      dirY = dy / norm;
      dirZ = dz / norm;
      directionFound = true;
      break;
    }
  }

  // A single repeated nonzero k point still has a radial direction, but no signed
  // sweep. Use arclength semantics for that degenerate grid rather than inventing -k.
  if (!directionFound && Math.hypot(origin[0], origin[1], origin[2]) > EIGEN_ZERO_K_TOL_RAD_PER_M) {
    const norm = Math.hypot(origin[0], origin[1], origin[2]);
    dirX = origin[0] / norm;
    dirY = origin[1] / norm;
    dirZ = origin[2] / norm;
    directionFound = true;
  }

  if (directionFound) {
    // Canonicalize signed coordinates for coordinate-aligned axes.
    if (Math.abs(dirX) >= 0.98 && dirX < 0) {
      dirX = -dirX; dirY = -dirY; dirZ = -dirZ;
    } else if (Math.abs(dirY) >= 0.98 && dirY < 0) {
      dirX = -dirX; dirY = -dirY; dirZ = -dirZ;
    } else if (Math.abs(dirZ) >= 0.98 && dirZ < 0) {
      dirX = -dirX; dirY = -dirY; dirZ = -dirZ;
    }
  }

  let collinear = directionFound;
  if (directionFound) {
    let pathScale = 0;
    for (const kv of kVectors) {
      pathScale = Math.max(pathScale, Math.hypot(kv[0] - origin[0], kv[1] - origin[1], kv[2] - origin[2]));
    }
    for (const kv of kVectors) {
      const dx = kv[0] - origin[0];
      const dy = kv[1] - origin[1];
      const dz = kv[2] - origin[2];
      const projection = dx * dirX + dy * dirY + dz * dirZ;
      const perpendicular = Math.hypot(
        dx - projection * dirX,
        dy - projection * dirY,
        dz - projection * dirZ,
      );
      // Keep genuine small-angle curvature as a path; 2% would collapse distinct k vectors.
      if (perpendicular > Math.max(1e-6, Math.max(pathScale, 1) * 1e-8)) {
        collinear = false;
        break;
      }
    }
  } else {
    collinear = true;
  }

  const rawDirection = directionFound ? [dirX, dirY, dirZ] : null;
  const directionUnit = rawDirection
    ? rawDirection.map((value) => value === 0 ? 0 : value) as [number, number, number]
    : null;
  let turnsBack = false;
  if (options.preserveTraversal && collinear && directionUnit) {
    let previousStepSign = 0;
    let pathScale = 1;
    for (const kv of kVectors) {
      pathScale = Math.max(pathScale, Math.hypot(kv[0] - origin[0], kv[1] - origin[1], kv[2] - origin[2]));
    }
    const stepTolerance = Math.max(1e-6, pathScale * 1e-12);
    for (let i = 1; i < kVectors.length; i += 1) {
      const previous = kVectors[i - 1]!;
      const current = kVectors[i]!;
      const step = (current[0] - previous[0]) * directionUnit[0] +
        (current[1] - previous[1]) * directionUnit[1] +
        (current[2] - previous[2]) * directionUnit[2];
      if (Math.abs(step) <= stepTolerance) continue;
      const stepSign = Math.sign(step);
      if (previousStepSign !== 0 && stepSign !== previousStepSign) {
        turnsBack = true;
        break;
      }
      previousStepSign = stepSign;
    }
  }
  if (collinear && directionUnit && !turnsBack) {
    const { axisLabel } = classifyWavevectorAxis(directionUnit[0], directionUnit[1], directionUnit[2]);
    return {
      axisLabel: `${axisLabel} (rad/μm)`,
      isCollinear: true,
      coordinatesKind: "signed_projection",
      coordsRadPerUm: kVectors.map((kv) => (kv[0] * directionUnit[0] + kv[1] * directionUnit[1] + kv[2] * directionUnit[2]) * 1e-6),
      directionUnit,
      originRadPerM: origin,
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
    isCollinear: collinear,
    coordinatesKind: "path_arclength",
    coordsRadPerUm: coords,
    directionUnit: null,
    originRadPerM: origin,
  };
}
