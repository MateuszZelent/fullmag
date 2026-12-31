/**
 * Pure TypeScript complex spin-wave eigenmode & harmonic response diagnostics:
 *   - Spatial scalar projections: |m~|, amplitude-masked cyclic phase (twilight), Re[m~ e^(-i phi)],
 *     and local polarization Stokes s_3(r) & ellipticity epsilon(r) = b/a
 *   - Global mode observables: Verba-Korber ellipticity factor E_nu >= 1, IPR & effective mode volume V_eff/V,
 *     effective modal damping alpha_eff, lifetime tau, and propagation decay length L_dec
 *   - Signed dynamic stiffness breakdown (SignedStiffnessTerm[], never 0..100% shares per frontend.md §9)
 *   - Hermitian mode overlap matrix |<m_i|m_j>| + anticrossing gap 2g & cooperativity C
 *   - Client-side 2D plane slicing for 3D structured FDM grids & unstructured FEM tet4/point meshes
 *     with 1D chord cut node counting and Marching Squares nodal lines
 */

import type { DecodedComplexFieldVector } from "@/kernel/api/codecs/types";
import {
  DEFAULT_GAMMA_GHZ_PER_T,
  type IsoContourSegment,
  marchingSquaresSegments,
  resolveGammaGHzPerT,
} from "./magnonicsPhysics";
import { phasorAdapter, type PhasorConvention } from "./phasorConventionAdapter";

export interface ComplexModeVector {
  reX: Float64Array | Float32Array | readonly number[];
  imX: Float64Array | Float32Array | readonly number[];
  reY: Float64Array | Float32Array | readonly number[];
  imY: Float64Array | Float32Array | readonly number[];
  reZ: Float64Array | Float32Array | readonly number[];
  imZ: Float64Array | Float32Array | readonly number[];
}

export type ModeScalarRepresentation = "amplitude" | "phase" | "phasor" | "chirality";
export type ModeComponentSelector = "transverse_1" | "transverse_2" | "x" | "y" | "z" | "dominant";

export interface ModeScalarFieldOptions {
  /** Component used for signed phase / phasor projection (default "transverse_1"). */
  component?: ModeComponentSelector;
  /** Time-harmonic phasor convention (default "exp_minus_i_omega_t" => Re[m~ e^(-i phi)]). */
  phasorConvention?: PhasorConvention;
  /** Exponent gamma for amplitude-masked phase domain coloring (default 0.65). */
  phaseMaskGamma?: number;
}

export interface ModeScalarFieldResult {
  repr: ModeScalarRepresentation;
  /** Primary scalar field values for the requested representation. */
  values: Float64Array;
  /** Normalized amplitude mask in [0, 1] for cyclic twilight domain coloring (suppresses nodal phase noise). */
  amplitudeMask: Float64Array;
  /** Local Stokes parameter s_3(r) in [-1, +1] (CW vs CCW precession handedness). */
  stokesS3: Float64Array;
  /** Local polarization ellipticity ratio b/a in [0, 1] (0 = linear, 1 = circular). */
  ellipticity: Float64Array;
  min: number;
  max: number;
  maxAmplitude: number;
  /** Phase-invariant maximum amplitude of the selected scalar component over phi in [0, 2pi). */
  componentMaxAmplitude: number;
  recommendedColormap: "inferno" | "twilight" | "rdbu";
}

export interface GlobalModeMetricsInput {
  vector: ComplexModeVector;
  frequencyGHz: number;
  /** Intrinsic Gilbert damping alpha (default 0.008). */
  alpha?: number;
  /** Optional explicit imaginary frequency Im(f) in GHz (overrides alpha * E_nu when provided). */
  imaginaryFrequencyGHz?: number | null;
  /** Optional group velocity magnitude |v_g| in km/s for decay length L_dec = |v_g| * tau. */
  vgKmPerS?: number | null;
  /** Equilibrium magnetization unit direction m_0 (default [0, 0, 1]). */
  m0Dir?: readonly [number, number, number];
  /** Optional volume / mass integration weights per point. */
  weights?: ArrayLike<number> | null;
}

export interface GlobalModeMetrics {
  /** Verba-Korber ellipticity factor E_nu >= 1 (1 = circular, > 1 = elliptical). */
  ellipticityFactor: number;
  /** Inverse participation ratio IPR = V / V_eff >= 1. */
  ipr: number;
  /** Normalized effective mode volume V_eff / V in (0, 1]. */
  veffRatio: number;
  /** Effective modal Gilbert damping alpha_eff = alpha * E_nu. */
  alphaEff: number;
  /** Angular decay rate Gamma_nu = 2*pi*f * alpha_eff in rad/ns (equivalently 10^9 rad/s). */
  gammaRadPerNs: number;
  /** Modal FWHM linewidth Delta f = 2 * alpha_eff * f in GHz. */
  linewidthFwhmGHz: number;
  /** Modal quality factor Q = f / FWHM. */
  qualityFactor: number;
  /** Amplitude relaxation lifetime tau = 1 / Gamma_nu in ns (consistent with modalDampingObservables.ts). */
  lifetimeNs: number;
  /** Energy/intensity lifetime tau_E = 1 / (2 * Gamma_nu) in ns. */
  energyLifetimeNs: number;
  /** Magnon propagation decay length L_dec = |v_g| * tau in um (null if vgKmPerS omitted). */
  decayLengthUm: number | null;
}

export type StiffnessInteractionKind =
  | "exchange"
  | "dipolar"
  | "zeeman"
  | "anisotropy"
  | "dmi"
  | "iec";

export interface SignedStiffnessTerm {
  kind: StiffnessInteractionKind;
  label: string;
  /** Signed quadratic dynamic stiffness contribution in GHz (negative = mode softening). */
  valueGHz: number;
  /** Signed equivalent effective field in mT (valueGHz * 1000 / gamma_GHz_T). */
  valueMT: number;
  role: "stiffening" | "softening" | "neutral";
}

export type SignedStiffnessInput = Partial<Record<StiffnessInteractionKind, number>>;

export interface ModeOverlapInput {
  id: string | number;
  label?: string;
  vector: ComplexModeVector;
  frequencyGHz?: number;
  linewidthFwhmGHz?: number;
  /** Optional unit equilibrium magnetization direction m_0 for symplectic (Krein-space) overlap. */
  m0Dir?: readonly [number, number, number];
  /** Optional mesh/topology identity used to validate that two modes live on the same space. */
  meshId?: string | null;
  /** Optional per-mode mass/volume integration weights (validated against vector length). */
  weights?: ArrayLike<number> | null;
}

export interface ModeHybridizationPair {
  i: number;
  j: number;
  idA: string | number;
  idB: string | number;
  /** Normalized Hermitian Euclidean overlap |<m_i|m_j>| / (||m_i|| ||m_j||) in [0, 1], or NaN if spaces are incompatible. */
  overlap: number;
  /** Normalized LLG symplectic (Krein-space) overlap |<m_i | i m_0 x m_j>| / sqrt(|Q_ii| |Q_jj|) (unclamped; null if norm vanishes or incompatible). */
  symplecticOverlap: number | null;
  /** Non-null when the two modes cannot be inner-producted (mismatched lengths, meshes, weights, or m0). */
  incompatibleReason?: string | null;
  /** Frequency detuning |f_i - f_j| in GHz (null if frequencies unavailable). */
  detuningGHz: number | null;
  /** Single-field heuristic upper-bound splitting estimate (not a sweep-fitted anticrossing). */
  anticrossingGap2gGHz: number | null;
  /** Heuristic coupling cooperativity from single-field overlap estimate. */
  cooperativity: number | null;
  /** True because anticrossingGap2gGHz is estimated from single-field overlap rather than an avoided-crossing sweep. */
  isHeuristicGap: boolean;
}

export interface ModeOverlapMatrixResult {
  size: number;
  ids: Array<string | number>;
  /** Symmetric N x N matrix of Hermitian overlaps |<m_i|m_j>| / (||m_i|| ||m_j||) in [0, 1] (NaN for incompatible pairs). */
  matrix: number[][];
  /** Symmetric N x N matrix of normalized LLG symplectic (Krein-space) overlaps (NaN when symplectic norm vanishes or incompatible). */
  symplecticMatrix: number[][];
  /** Off-diagonal pairs sorted by descending overlap magnitude. */
  hybridizations: ModeHybridizationPair[];
}

export type SlicePlaneAxis = "xy" | "xz" | "yz";

export interface ComplexModeGrid3DSource {
  kind: "grid3d";
  nx: number;
  ny: number;
  nz: number;
  /** Optional x-fastest vector support. A zero excludes that sample from slices. */
  supportMask?: Uint8Array;
  /** Physical bounding box [minX, maxX, minY, maxY, minZ, maxZ] (defaults to [-1,1]^3). */
  bounds?: readonly [number, number, number, number, number, number];
  vector: ComplexModeVector;
}

export interface ComplexModeUnstructuredSource {
  kind: "unstructured";
  /** Interleaved node coordinates [x0, y0, z0, x1, y1, z1, ...]. */
  positions: Float64Array | Float32Array | readonly number[];
  /** Optional tet4 cell connectivity (4 node indices per tetrahedron). */
  tetIndices?: Uint32Array | readonly number[] | null;
  vector: ComplexModeVector;
}

export type ComplexMode3DSource = ComplexModeGrid3DSource | ComplexModeUnstructuredSource;

export interface ComplexModeSlice2D {
  plane: SlicePlaneAxis;
  sliceCoordinate: number;
  sliceFraction: number;
  nu: number;
  nv: number;
  uMin: number;
  uMax: number;
  vMin: number;
  vMax: number;
  /** 1 = available vector sample, 0 = outside the domain or missing vector support. */
  occupancyMask: Uint8Array;
  /** Row-major [v * nu + u] 6-component complex vector across the 2D slice. */
  vector: {
    reX: Float64Array;
    imX: Float64Array;
    reY: Float64Array;
    imY: Float64Array;
    reZ: Float64Array;
    imZ: Float64Array;
  };
}

export interface ModeChordCutResult {
  /** Positions on the original sampling grid when the cut skips unsupported cells. */
  support?: { count: number; indices: number[] };
  coords: number[];
  re: number[];
  im: number[];
  amplitude: number[];
  zeroCrossings: number;
}

const STIFFNESS_LABELS: Record<StiffnessInteractionKind, string> = {
  exchange: "Exchange",
  dipolar: "Dipolar",
  zeeman: "Zeeman",
  anisotropy: "Anisotropy",
  dmi: "Int. DMI",
  iec: "Interlayer IEC",
};

const STIFFNESS_ORDER: readonly StiffnessInteractionKind[] = [
  "exchange",
  "dipolar",
  "zeeman",
  "anisotropy",
  "dmi",
  "iec",
];

/** Builds a right-handed orthonormal transverse basis (e1, e2, m0Hat) with e1 x e2 = m0Hat. */
function buildTransverseBasis(
  m0Dir: readonly [number, number, number],
): readonly [
  readonly [number, number, number],
  readonly [number, number, number],
  readonly [number, number, number],
] {
  const len = Math.hypot(m0Dir[0], m0Dir[1], m0Dir[2]);
  const m0: readonly [number, number, number] =
    len > 1e-12 ? [m0Dir[0] / len, m0Dir[1] / len, m0Dir[2] / len] : [0, 0, 1];

  // Choose reference vector not parallel to m0; for m0=(0,0,1), ref=(0,1,0) gives e1=(1,0,0), e2=(0,1,0).
  const ref: readonly [number, number, number] =
    Math.abs(m0[1]) < 0.9 ? [0, 1, 0] : [1, 0, 0];

  const c1x = ref[1] * m0[2] - ref[2] * m0[1];
  const c1y = ref[2] * m0[0] - ref[0] * m0[2];
  const c1z = ref[0] * m0[1] - ref[1] * m0[0];
  const c1Len = Math.hypot(c1x, c1y, c1z) || 1;
  const e1: readonly [number, number, number] = [c1x / c1Len, c1y / c1Len, c1z / c1Len];

  const e2: readonly [number, number, number] = [
    m0[1] * e1[2] - m0[2] * e1[1],
    m0[2] * e1[0] - m0[0] * e1[2],
    m0[0] * e1[1] - m0[1] * e1[0],
  ];

  return [e1, e2, m0];
}

function vectorPointCount(vec: ComplexModeVector): number {
  return Math.min(
    vec.reX.length,
    vec.imX.length,
    vec.reY.length,
    vec.imY.length,
    vec.reZ.length,
    vec.imZ.length,
  );
}

/**
 * Unpacks an interleaved backend `DecodedComplexFieldVector` (FMVP v5: [reX, imX, reY, imY, reZ, imZ] per node)
 * into SoA `ComplexModeVector` typed arrays.
 */
export function complexModeVectorFromInterleaved(
  decoded: DecodedComplexFieldVector,
): ComplexModeVector {
  const n = decoded.pointCount;
  const compCount = decoded.componentCount;
  const reX = new Float64Array(n);
  const imX = new Float64Array(n);
  const reY = new Float64Array(n);
  const imY = new Float64Array(n);
  const reZ = new Float64Array(n);
  const imZ = new Float64Array(n);

  for (let i = 0; i < n; i++) {
    const base = i * compCount * 2;
    if (compCount >= 1) {
      reX[i] = decoded.values[base] ?? 0;
      imX[i] = decoded.values[base + 1] ?? 0;
    }
    if (compCount >= 2) {
      reY[i] = decoded.values[base + 2] ?? 0;
      imY[i] = decoded.values[base + 3] ?? 0;
    }
    if (compCount >= 3) {
      reZ[i] = decoded.values[base + 4] ?? 0;
      imZ[i] = decoded.values[base + 5] ?? 0;
    }
  }

  return { reX, imX, reY, imY, reZ, imZ };
}

/**
 * Single shared phasor rotation `(cos(s * phi), sin(s * phi))` for `Re[m~ * exp(i * s * phi)]`
 * so scalar colormaps, vector arrows, direction maps, and 1D chord cuts always obey the exact
 * same time-harmonic phasor convention (`exp_minus_i_omega_t` -> `s = -1`, `exp_plus_i_omega_t` -> `s = +1`).
 */
export function resolvePhasorTrig(
  phaseRad: number,
  phasorConvention: PhasorConvention = "exp_minus_i_omega_t",
): { readonly phaseSign: 1 | -1; readonly cosP: number; readonly sinP: number } {
  const phaseSign = phasorAdapter(phasorConvention).phaseAnimationDirection;
  const rotAngle = phaseSign * phaseRad;
  return {
    phaseSign,
    cosP: Math.cos(rotAngle),
    sinP: Math.sin(rotAngle),
  };
}

/**
 * Evaluates instantaneous real 3D magnetization vectors `Re[m~ * exp(i * s * phi)]`
 * packed into `[x0, y0, z0, ...]` using the canonical shared phasor convention.
 */
export function rotateComplexVectorsByPhasor(
  vec: ComplexModeVector,
  count: number,
  phaseRad: number,
  phasorConvention: PhasorConvention = "exp_minus_i_omega_t",
): Float32Array {
  const { cosP, sinP } = resolvePhasorTrig(phaseRad, phasorConvention);
  const out = new Float32Array(count * 3);
  for (let i = 0; i < count; i += 1) {
    out[i * 3] = (vec.reX[i] ?? 0) * cosP - (vec.imX[i] ?? 0) * sinP;
    out[i * 3 + 1] = (vec.reY[i] ?? 0) * cosP - (vec.imY[i] ?? 0) * sinP;
    out[i * 3 + 2] = (vec.reZ[i] ?? 0) * cosP - (vec.imZ[i] ?? 0) * sinP;
  }
  return out;
}

/** A chord must use the dominant axis of its entire parent plane. */
function resolveModeComponent(
  vec: ComplexModeVector,
  component: ModeComponentSelector = "transverse_1",
): Exclude<ModeComponentSelector, "dominant"> {
  if (component !== "dominant") return component;
  const n = vectorPointCount(vec);
  let sx = 0;
  let sy = 0;
  let sz = 0;
  for (let i = 0; i < n; i++) {
    sx += vec.reX[i]! * vec.reX[i]! + vec.imX[i]! * vec.imX[i]!;
    sy += vec.reY[i]! * vec.reY[i]! + vec.imY[i]! * vec.imY[i]!;
    sz += vec.reZ[i]! * vec.reZ[i]! + vec.imZ[i]! * vec.imZ[i]!;
  }
  return sx >= sy && sx >= sz ? "x" : sy >= sz ? "y" : "z";
}

/** Borrow Cartesian channels for a full plane or gather only the requested chord. */
function projectComplexComponent(
  vec: ComplexModeVector,
  m0Dir: readonly [number, number, number],
  selector?: ModeComponentSelector,
  indices?: readonly number[],
) {
  const component = resolveModeComponent(vec, selector);
  const channel = (values: ArrayLike<number>) => indices ? indices.map(i => values[i]!) : values;
  if (component === "x") return { re: channel(vec.reX), im: channel(vec.imX) };
  if (component === "y") return { re: channel(vec.reY), im: channel(vec.imY) };
  if (component === "z") return { re: channel(vec.reZ), im: channel(vec.imZ) };

  const basis = buildTransverseBasis(m0Dir)[component === "transverse_1" ? 0 : 1];
  const n = indices?.length ?? vectorPointCount(vec);
  const re = new Float64Array(n);
  const im = new Float64Array(n);
  for (let i = 0; i < n; i++) {
    const j = indices ? indices[i]! : i;
    re[i] = basis[0] * vec.reX[j]! + basis[1] * vec.reY[j]! + basis[2] * vec.reZ[j]!;
    im[i] = basis[0] * vec.imX[j]! + basis[1] * vec.imY[j]! + basis[2] * vec.imZ[j]!;
  }
  return { re, im };
}

/** Prepare an immutable slice once. Only the signed projection changes each frame. */
export function prepareModePhasor(
  vec: ComplexModeVector,
  m0Dir: readonly [number, number, number] = [0, 0, 1],
  options: ModeScalarFieldOptions = {},
) {
  const { re, im } = projectComplexComponent(vec, m0Dir, options.component);
  const n = vectorPointCount(vec);
  let componentMaxAmplitude = 0;
  for (let i = 0; i < n; i++) {
    const amplitude = Math.hypot(re[i]!, im[i]!);
    if (amplitude > componentMaxAmplitude) componentMaxAmplitude = amplitude;
  }
  return {
    componentMaxAmplitude,
    sample(phaseRad: number): Float32Array {
      const { cosP, sinP } = resolvePhasorTrig(phaseRad, options.phasorConvention);
      const values = new Float32Array(n);
      for (let i = 0; i < n; i++) values[i] = re[i]! * cosP - im[i]! * sinP;
      return values;
    },
  };
}

/**
 * Computes spatial scalar representations for a complex spin-wave mode vector:
 *   - `"amplitude"`: total complex magnitude |m~(r)| (recommended colormap: `inferno`)
 *   - `"phase"`: cyclic phase phi(r) in [-pi, pi] paired with `amplitudeMask` for `twilight` domain coloring
 *   - `"phasor"`: harmonic snapshot Re[m~(r) e^(+/- i phi)] (recommended colormap: `rdbu`)
 *   - `"chirality"`: local normalized Stokes s_3(r) in [-1, 1] + ellipticity b/a in [0, 1] (`rdbu`)
 */
export function computeModeScalarField(
  vec: ComplexModeVector,
  repr: ModeScalarRepresentation,
  phaseRad = 0,
  m0Dir: readonly [number, number, number] = [0, 0, 1],
  options: ModeScalarFieldOptions = {},
): ModeScalarFieldResult {
  const n = vectorPointCount(vec);
  const values = new Float64Array(n);
  const amplitudeMask = new Float64Array(n);
  const stokesS3 = new Float64Array(n);
  const ellipticity = new Float64Array(n);

  if (n === 0) {
    return {
      repr,
      values,
      amplitudeMask,
      stokesS3,
      ellipticity,
      min: 0,
      max: 0,
      maxAmplitude: 0,
      componentMaxAmplitude: 0,
      recommendedColormap:
        repr === "amplitude" ? "inferno" : repr === "phase" ? "twilight" : "rdbu",
    };
  }

  const [e1, e2] = buildTransverseBasis(m0Dir);
  const component = resolveModeComponent(vec, options.component);
  const { phaseSign, cosP, sinP } = resolvePhasorTrig(
    phaseRad,
    options.phasorConvention ?? "exp_minus_i_omega_t",
  );
  const maskGamma = options.phaseMaskGamma ?? 0.65;

  const ampArr = new Float64Array(n);
  let maxAmplitude = 0;

  let minVal = Number.POSITIVE_INFINITY;
  let maxVal = Number.NEGATIVE_INFINITY;
  let componentMaxAmplitude = 0;

  for (let i = 0; i < n; i++) {
    const rx = vec.reX[i]!;
    const ix = vec.imX[i]!;
    const ry = vec.reY[i]!;
    const iy = vec.imY[i]!;
    const rz = vec.reZ[i]!;
    const iz = vec.imZ[i]!;

    const amp = Math.sqrt(rx * rx + ix * ix + ry * ry + iy * iy + rz * rz + iz * iz);
    ampArr[i] = amp;
    if (amp > maxAmplitude) maxAmplitude = amp;

    // Project onto transverse basis (e1, e2)
    const m1Re = e1[0] * rx + e1[1] * ry + e1[2] * rz;
    const m1Im = e1[0] * ix + e1[1] * iy + e1[2] * iz;
    const m2Re = e2[0] * rx + e2[1] * ry + e2[2] * rz;
    const m2Im = e2[0] * ix + e2[1] * iy + e2[2] * iz;

    const pTrans = m1Re * m1Re + m1Im * m1Im + m2Re * m2Re + m2Im * m2Im;
    // Physical Stokes s_3 = (-phaseSign) * 2 * Im(m1^* m2) / (|m1|^2 + |m2|^2),
    // ensuring s_3 = +1 always represents right-handed precession (e1 -> e2) in both phasor conventions.
    const s3 =
      pTrans > 1e-30
        ? Math.max(-1, Math.min(1, (-phaseSign * 2 * (m1Re * m2Im - m1Im * m2Re)) / pTrans))
        : 0;
    stokesS3[i] = s3;
    const absS3 = Math.abs(s3);
    // Exact polarization ellipse axis ratio b/a = |s3| / (1 + sqrt(1 - s3^2)) in [0, 1]
    ellipticity[i] = absS3 / (1 + Math.sqrt(Math.max(0, 1 - absS3 * absS3)));

    // Pick scalar complex component for phase / phasor
    let compRe: number;
    let compIm: number;
    if (component === "transverse_1") {
      compRe = m1Re;
      compIm = m1Im;
    } else if (component === "transverse_2") {
      compRe = m2Re;
      compIm = m2Im;
    } else if (component === "x") {
      compRe = rx;
      compIm = ix;
    } else if (component === "y") {
      compRe = ry;
      compIm = iy;
    } else {
      compRe = rz;
      compIm = iz;
    }

    const compAmp = Math.hypot(compRe, compIm);
    if (compAmp > componentMaxAmplitude) componentMaxAmplitude = compAmp;

    // Rotate phasor by exp(i * phaseSign * phaseRad):
    // (compRe + i*compIm) * (cosP + i*sinP) = (compRe*cosP - compIm*sinP) + i*(compRe*sinP + compIm*cosP)
    const rotRe = compRe * cosP - compIm * sinP;
    const rotIm = compRe * sinP + compIm * cosP;

    let v: number;
    if (repr === "amplitude") {
      v = amp;
    } else if (repr === "phase") {
      v = Math.atan2(rotIm, rotRe);
    } else if (repr === "chirality") {
      v = s3;
    } else {
      v = rotRe;
    }

    values[i] = v;
    if (v < minVal) minVal = v;
    if (v > maxVal) maxVal = v;
  }

  const invMaxAmp = maxAmplitude > 1e-30 ? 1 / maxAmplitude : 0;
  for (let i = 0; i < n; i++) {
    amplitudeMask[i] = Math.pow(Math.min(1, ampArr[i]! * invMaxAmp), maskGamma);
  }

  return {
    repr,
    values,
    amplitudeMask,
    stokesS3,
    ellipticity,
    min: Number.isFinite(minVal) ? minVal : 0,
    max: Number.isFinite(maxVal) ? maxVal : 0,
    maxAmplitude,
    componentMaxAmplitude,
    recommendedColormap:
      repr === "amplitude" ? "inferno" : repr === "phase" ? "twilight" : "rdbu",
  };
}

/**
 * Computes the global Verba-Korber ellipticity factor
 *   E_nu = int |m~|^2 dV / | int i * m_0 . (m~^* x m~) dV | >= 1.
 * Equals 1.0 for pure circular precession and increases with ellipticity.
 */
export function computeVerbaKorberEllipticity(
  vec: ComplexModeVector,
  m0Dir: readonly [number, number, number] = [0, 0, 1],
  weights?: ArrayLike<number> | null,
): number {
  const n = vectorPointCount(vec);
  if (n === 0) return 1;
  const [e1, e2] = buildTransverseBasis(m0Dir);

  let num = 0;
  let denSigned = 0;
  for (let i = 0; i < n; i++) {
    const w = weights && i < weights.length ? weights[i]! : 1;
    const rx = vec.reX[i]!;
    const ix = vec.imX[i]!;
    const ry = vec.reY[i]!;
    const iy = vec.imY[i]!;
    const rz = vec.reZ[i]!;
    const iz = vec.imZ[i]!;

    num += w * (rx * rx + ix * ix + ry * ry + iy * iy + rz * rz + iz * iz);
    const m1Re = e1[0] * rx + e1[1] * ry + e1[2] * rz;
    const m1Im = e1[0] * ix + e1[1] * iy + e1[2] * iz;
    const m2Re = e2[0] * rx + e2[1] * ry + e2[2] * rz;
    const m2Im = e2[0] * ix + e2[1] * iy + e2[2] * iz;
    // i * m0 . (m^* x m) = -2 * Im(m1^* m2)
    denSigned += w * 2 * (m1Re * m2Im - m1Im * m2Re);
  }

  const den = Math.abs(denSigned);
  if (num <= 1e-30) return 1;
  if (den <= 1e-30) return Number.POSITIVE_INFINITY;
  return Math.max(1.0, num / den);
}

/**
 * Computes Inverse Participation Ratio (IPR) and normalized effective mode volume
 *   V_eff = (sum w_i |m_i|^2)^2 / (sum w_i |m_i|^4),  V_eff / V in (0, 1].
 */
export function computeModeLocalization(
  vec: ComplexModeVector,
  weights?: ArrayLike<number> | null,
): { veffRatio: number; ipr: number; veff: number; totalVolume: number } {
  const n = vectorPointCount(vec);
  if (n === 0) {
    return { veffRatio: 0, ipr: 0, veff: 0, totalVolume: 0 };
  }

  let totalVolume = 0;
  let sumM2 = 0;
  let sumM4 = 0;
  for (let i = 0; i < n; i++) {
    const w = weights && i < weights.length ? weights[i]! : 1;
    if (w <= 0) continue;
    const m2 =
      vec.reX[i]! * vec.reX[i]! +
      vec.imX[i]! * vec.imX[i]! +
      vec.reY[i]! * vec.reY[i]! +
      vec.imY[i]! * vec.imY[i]! +
      vec.reZ[i]! * vec.reZ[i]! +
      vec.imZ[i]! * vec.imZ[i]!;
    totalVolume += w;
    sumM2 += w * m2;
    sumM4 += w * m2 * m2;
  }

  if (totalVolume <= 0 || sumM4 <= 1e-30) {
    return { veffRatio: 0, ipr: 0, veff: 0, totalVolume };
  }

  const veff = (sumM2 * sumM2) / sumM4;
  const veffRatio = Math.max(0, Math.min(1, veff / totalVolume));
  const ipr = veffRatio > 0 ? 1 / veffRatio : 0;
  return { veffRatio, ipr, veff, totalVolume };
}

/**
 * Computes the complete set of global physical diagnostics for a complex mode:
 * Verba-Korber ellipticity, IPR & V_eff/V, effective modal damping alpha_eff,
 * linewidth FWHM, Q factor, lifetime tau, and propagation decay length L_dec.
 *
 * Preserves singular symplectic norm (`ellipticityFactor = Infinity`) rather than
 * clamping to circular `1`, and distinguishes explicit lossless `Im(f) === 0` from
 * missing `Im(f)` (`null`/`undefined`).
 */
export function computeGlobalModeMetrics(
  input: GlobalModeMetricsInput,
): GlobalModeMetrics {
  const alpha = input.alpha ?? 0.008;
  const validAlpha = Number.isFinite(alpha) && alpha >= 0;
  const fGHz = Math.abs(input.frequencyGHz);
  const ellipticityFactor = computeVerbaKorberEllipticity(
    input.vector,
    input.m0Dir ?? [0, 0, 1],
    input.weights,
  );
  const loc = computeModeLocalization(input.vector, input.weights);

  const hasExplicitImag =
    fGHz > 0 && input.imaginaryFrequencyGHz != null && Number.isFinite(input.imaginaryFrequencyGHz);
  const alphaEff = hasExplicitImag
    ? Math.abs(input.imaginaryFrequencyGHz!) / fGHz
    : validAlpha && Number.isFinite(ellipticityFactor)
      ? alpha * ellipticityFactor
      : Number.NaN;

  const gammaRadPerNs = Number.isFinite(alphaEff) ? 2 * Math.PI * fGHz * alphaEff : Number.NaN;
  const linewidthFwhmGHz = Number.isFinite(alphaEff) ? 2 * alphaEff * fGHz : Number.NaN;
  const qualityFactor = !Number.isFinite(linewidthFwhmGHz)
    ? Number.NaN
    : linewidthFwhmGHz > 0
      ? fGHz / linewidthFwhmGHz
      : Number.POSITIVE_INFINITY;
  const lifetimeNs = !Number.isFinite(gammaRadPerNs)
    ? Number.NaN
    : gammaRadPerNs > 0
      ? 1 / gammaRadPerNs
      : Number.POSITIVE_INFINITY;
  const energyLifetimeNs = Number.isFinite(lifetimeNs) ? 0.5 * lifetimeNs : lifetimeNs;
  const decayLengthUm =
    input.vgKmPerS != null && Number.isFinite(input.vgKmPerS) && Number.isFinite(lifetimeNs)
      ? Math.abs(input.vgKmPerS) * lifetimeNs // km/s * ns = um
      : null;

  return {
    ellipticityFactor,
    ipr: loc.ipr,
    veffRatio: loc.veffRatio,
    alphaEff,
    gammaRadPerNs,
    linewidthFwhmGHz,
    qualityFactor,
    lifetimeNs,
    energyLifetimeNs,
    decayLengthUm,
  };
}

/**
 * Builds a signed dynamic stiffness breakdown (`SignedStiffnessTerm[]`) in GHz and mT.
 * Preserves negative (mode-softening) interaction terms directly — NEVER computes
 * physically meaningless 0..100% percentage shares across mixed-sign energies (frontend.md §9).
 */
export function buildSignedStiffnessBreakdown(
  input: SignedStiffnessInput,
  gammaGHzPerT: number = DEFAULT_GAMMA_GHZ_PER_T,
): SignedStiffnessTerm[] {
  const gamma = resolveGammaGHzPerT(gammaGHzPerT);
  const terms: SignedStiffnessTerm[] = [];

  for (const kind of STIFFNESS_ORDER) {
    const val = input[kind];
    if (val == null || !Number.isFinite(val)) continue;
    terms.push({
      kind,
      label: STIFFNESS_LABELS[kind],
      valueGHz: val,
      valueMT: (val * 1000) / gamma,
      role: val > 1e-9 ? "stiffening" : val < -1e-9 ? "softening" : "neutral",
    });
  }

  return terms;
}

/**
 * Computes the LLG symplectic (Krein-space) sesquilinear inner product:
 *   Q(m_a, m_b) = <m_a | i * m_0 x m_b> = sum_p w_p * conj(m_a(p)) . (i * m_0 x m_b(p)).
 * Distinct lossless LLG eigenmodes are strictly symplectically orthogonal (Q = 0),
 * whereas Hermitian Euclidean overlap is non-zero for elliptical modes.
 */
export function computeSymplecticInnerProduct(
  va: ComplexModeVector,
  vb: ComplexModeVector,
  m0Dir: readonly [number, number, number] = [0, 0, 1],
  weights?: ArrayLike<number> | null,
): { re: number; im: number; abs: number } {
  const nPts = Math.min(vectorPointCount(va), vectorPointCount(vb));
  const m0Len = Math.hypot(m0Dir[0], m0Dir[1], m0Dir[2]);
  const nx = m0Len > 1e-12 ? m0Dir[0] / m0Len : 0;
  const ny = m0Len > 1e-12 ? m0Dir[1] / m0Len : 0;
  const nz = m0Len > 1e-12 ? m0Dir[2] / m0Len : 1;

  let re = 0;
  let im = 0;
  for (let p = 0; p < nPts; p++) {
    const w = weights && p < weights.length ? weights[p]! : 1;
    const brx = vb.reX[p]!;
    const bix = vb.imX[p]!;
    const bry = vb.reY[p]!;
    const biy = vb.imY[p]!;
    const brz = vb.reZ[p]!;
    const biz = vb.imZ[p]!;

    // c = m_0 x m_b
    const crx = ny * brz - nz * bry;
    const cix = ny * biz - nz * biy;
    const cry = nz * brx - nx * brz;
    const ciy = nz * bix - nx * biz;
    const crz = nx * bry - ny * brx;
    const ciz = nx * biy - ny * bix;

    // d = i * c => re(d) = -im(c), im(d) = +re(c)
    const drx = -cix;
    const dix = crx;
    const dry = -ciy;
    const diy = cry;
    const drz = -ciz;
    const diz = crz;

    const arx = va.reX[p]!;
    const aix = va.imX[p]!;
    const ary = va.reY[p]!;
    const aiy = va.imY[p]!;
    const arz = va.reZ[p]!;
    const aiz = va.imZ[p]!;

    // conj(a) . d
    re += w * (arx * drx + aix * dix + ary * dry + aiy * diy + arz * drz + aiz * diz);
    im += w * (arx * dix - aix * drx + ary * diy - aiy * dry + arz * diz - aiz * drz);
  }
  return { re, im, abs: Math.hypot(re, im) };
}

function normalizeM0Tuple(dir?: readonly [number, number, number]): readonly [number, number, number] {
  const d = dir ?? [0, 0, 1];
  const len = Math.hypot(d[0], d[1], d[2]);
  return len > 1e-12 ? [d[0] / len, d[1] / len, d[2] / len] : [0, 0, 1];
}

function validateModePairCompatibility(
  a: ModeOverlapInput,
  b: ModeOverlapInput,
  sharedWeights: ArrayLike<number> | null | undefined,
): string | null {
  const nA = vectorPointCount(a.vector);
  const nB = vectorPointCount(b.vector);
  if (nA === 0 || nB === 0) {
    return "Empty mode vector.";
  }
  if (nA !== nB) {
    return `Vector length mismatch (${nA} vs ${nB} nodes).`;
  }
  if (a.meshId && b.meshId && a.meshId !== b.meshId) {
    return `Mesh identity mismatch (${a.meshId} vs ${b.meshId}).`;
  }
  const wA = a.weights ?? sharedWeights;
  const wB = b.weights ?? sharedWeights;
  if (wA && wA.length !== nA) {
    return `Weight array length (${wA.length}) does not match node count (${nA}).`;
  }
  if (wB && wB.length !== nB) {
    return `Weight array length (${wB.length}) does not match node count (${nB}).`;
  }
  if (a.m0Dir && b.m0Dir) {
    const uA = normalizeM0Tuple(a.m0Dir);
    const uB = normalizeM0Tuple(b.m0Dir);
    const diff = Math.hypot(uA[0] - uB[0], uA[1] - uB[1], uA[2] - uB[2]);
    if (diff > 1e-4) {
      return "Equilibrium magnetization m0 direction mismatch between modes.";
    }
  }
  return null;
}

/**
 * Computes the symmetric N x N Hermitian Euclidean overlap matrix AND the exact
 * LLG symplectic (Krein-space) overlap matrix |<m_i | i m_0 x m_j>| / sqrt(|Q_ii| |Q_jj|).
 *
 * Strictly validates vector length, mesh identity, weight length, and equilibrium `m0Dir`
 * (never truncates mismatched vectors to a common prefix), keeps singular/missing symplectic
 * norms as `NaN` (never conflating them with `0` orthogonality), and does not artificially
 * clamp indefinite Krein-space symplectic overlaps to `1`.
 */
export function computeModeOverlapMatrix(
  modes: readonly ModeOverlapInput[],
  weights?: ArrayLike<number> | null,
  defaultM0Dir: readonly [number, number, number] = [0, 0, 1],
): ModeOverlapMatrixResult {
  const N = modes.length;
  const ids = modes.map((m) => m.id);
  const norms = new Float64Array(N);
  const sympNorms = new Float64Array(N);

  for (let i = 0; i < N; i++) {
    const mode = modes[i]!;
    const v = mode.vector;
    const nPts = vectorPointCount(v);
    const wArr = mode.weights ?? weights;
    const weightsValid = !wArr || wArr.length === nPts;
    let normSq = 0;
    if (weightsValid) {
      for (let p = 0; p < nPts; p++) {
        const w = wArr ? wArr[p]! : 1;
        normSq +=
          w *
          (v.reX[p]! * v.reX[p]! +
            v.imX[p]! * v.imX[p]! +
            v.reY[p]! * v.reY[p]! +
            v.imY[p]! * v.imY[p]! +
            v.reZ[p]! * v.reZ[p]! +
            v.imZ[p]! * v.imZ[p]!);
      }
      norms[i] = Math.sqrt(normSq);
      const m0 = mode.m0Dir ?? defaultM0Dir;
      const qii = computeSymplecticInnerProduct(v, v, m0, wArr);
      sympNorms[i] = Math.sqrt(qii.abs);
    } else {
      norms[i] = Number.NaN;
      sympNorms[i] = Number.NaN;
    }
  }

  const matrix: number[][] = Array.from({ length: N }, () => new Array<number>(N).fill(Number.NaN));
  const symplecticMatrix: number[][] = Array.from({ length: N }, () =>
    new Array<number>(N).fill(Number.NaN),
  );
  const hybridizations: ModeHybridizationPair[] = [];

  for (let i = 0; i < N; i++) {
    matrix[i]![i] = Number.isFinite(norms[i]) && norms[i]! > 1e-30 ? 1.0 : Number.NaN;
    symplecticMatrix[i]![i] =
      Number.isFinite(sympNorms[i]) && sympNorms[i]! > 1e-30 ? 1.0 : Number.NaN;
    const modeA = modes[i]!;
    const va = modeA.vector;
    const m0 = modeA.m0Dir ?? defaultM0Dir;
    for (let j = i + 1; j < N; j++) {
      const modeB = modes[j]!;
      const vb = modeB.vector;
      const incompatibleReason = validateModePairCompatibility(modeA, modeB, weights);
      if (incompatibleReason) {
        matrix[i]![j] = Number.NaN;
        matrix[j]![i] = Number.NaN;
        symplecticMatrix[i]![j] = Number.NaN;
        symplecticMatrix[j]![i] = Number.NaN;
        hybridizations.push({
          i,
          j,
          idA: modeA.id,
          idB: modeB.id,
          overlap: Number.NaN,
          symplecticOverlap: null,
          incompatibleReason,
          detuningGHz:
            modeA.frequencyGHz != null && modeB.frequencyGHz != null
              ? Math.abs(modeA.frequencyGHz - modeB.frequencyGHz)
              : null,
          anticrossingGap2gGHz: null,
          cooperativity: null,
          isHeuristicGap: true,
        });
        continue;
      }

      const nPts = vectorPointCount(va);
      const wArr = modeA.weights ?? modeB.weights ?? weights;
      let dotRe = 0;
      let dotIm = 0;
      for (let p = 0; p < nPts; p++) {
        const w = wArr ? wArr[p]! : 1;
        // Hermitian inner product <va | vb> = sum va^* . vb
        dotRe +=
          w *
          (va.reX[p]! * vb.reX[p]! +
            va.imX[p]! * vb.imX[p]! +
            va.reY[p]! * vb.reY[p]! +
            va.imY[p]! * vb.imY[p]! +
            va.reZ[p]! * vb.reZ[p]! +
            va.imZ[p]! * vb.imZ[p]!);
        dotIm +=
          w *
          (va.reX[p]! * vb.imX[p]! -
            va.imX[p]! * vb.reX[p]! +
            va.reY[p]! * vb.imY[p]! -
            va.imY[p]! * vb.reY[p]! +
            va.reZ[p]! * vb.imZ[p]! -
            va.imZ[p]! * vb.reZ[p]!);
      }

      const denom = norms[i]! * norms[j]!;
      const overlap =
        Number.isFinite(denom) && denom > 1e-30
          ? Math.min(1.0, Math.hypot(dotRe, dotIm) / denom)
          : Number.NaN;

      const qij = computeSymplecticInnerProduct(va, vb, m0, wArr);
      const sympDenom = sympNorms[i]! * sympNorms[j]!;
      // Do NOT clamp indefinite Krein-space symplectic overlap to 1.0; represent vanished norm as null/NaN.
      const symplecticOverlap =
        Number.isFinite(sympDenom) && sympDenom > 1e-30 ? qij.abs / sympDenom : null;

      matrix[i]![j] = overlap;
      matrix[j]![i] = overlap;
      symplecticMatrix[i]![j] = symplecticOverlap ?? Number.NaN;
      symplecticMatrix[j]![i] = symplecticOverlap ?? Number.NaN;

      const fA = modeA.frequencyGHz;
      const fB = modeB.frequencyGHz;
      const detuningGHz = fA != null && fB != null ? Math.abs(fA - fB) : null;
      // Single-field heuristic upper-bound estimate (exact anticrossing requires a field/k sweep).
      const anticrossingGap2gGHz =
        detuningGHz != null && Number.isFinite(overlap)
          ? detuningGHz *
            Math.min(1, 2 * overlap * Math.sqrt(Math.max(0.05, 1 - overlap * overlap)))
          : null;

      const lwA = modeA.linewidthFwhmGHz;
      const lwB = modeB.linewidthFwhmGHz;
      const cooperativity =
        anticrossingGap2gGHz != null && lwA != null && lwB != null && lwA > 0 && lwB > 0
          ? Math.pow(0.5 * anticrossingGap2gGHz, 2) / (0.5 * lwA * (0.5 * lwB))
          : null;

      hybridizations.push({
        i,
        j,
        idA: modeA.id,
        idB: modeB.id,
        overlap,
        symplecticOverlap,
        incompatibleReason: null,
        detuningGHz,
        anticrossingGap2gGHz,
        cooperativity,
        isHeuristicGap: true,
      });
    }
  }

  hybridizations.sort((a, b) => {
    const oa = Number.isFinite(a.overlap) ? a.overlap : Number.NEGATIVE_INFINITY;
    const ob = Number.isFinite(b.overlap) ? b.overlap : Number.NEGATIVE_INFINITY;
    return ob - oa;
  });

  return {
    size: N,
    ids,
    matrix,
    symplecticMatrix,
    hybridizations,
  };
}

/**
 * Slices a 3D complex mode (structured FDM grid OR unstructured FEM tet4/node cloud)
 * onto an interactive 2D plane ("xy" | "xz" | "yz") for seamless 2D <-> 3D viewing
 * while preserving all 6 complex field components.
 */
export function sliceComplexMode2D(
  source: ComplexMode3DSource,
  plane: SlicePlaneAxis = "xy",
  sliceFraction = 0.5,
  resolution: number | readonly [number, number] = 48,
): ComplexModeSlice2D {
  const frac = Math.max(0, Math.min(1, sliceFraction));

  if (source.kind === "grid3d") {
    return sliceStructuredGrid3D(source, plane, frac);
  }

  const [nu, nv] = Array.isArray(resolution)
    ? [Math.max(4, Math.round(resolution[0])), Math.max(4, Math.round(resolution[1]))]
    : [Math.max(4, Math.round(resolution as number)), Math.max(4, Math.round(resolution as number))];

  return sliceUnstructured3D(source, plane, frac, nu, nv);
}

function sliceStructuredGrid3D(
  source: ComplexModeGrid3DSource,
  plane: SlicePlaneAxis,
  frac: number,
): ComplexModeSlice2D {
  const { nx, ny, nz, vector, supportMask } = source;
  if (supportMask && supportMask.length !== nx * ny * nz) {
    throw new RangeError("Mode support mask length does not match the grid.");
  }
  const bounds = source.bounds ?? [-1, 1, -1, 1, -1, 1];
  const [xMin, xMax, yMin, yMax, zMin, zMax] = bounds;

  let nu: number;
  let nv: number;
  let uMin: number;
  let uMax: number;
  let vMin: number;
  let vMax: number;
  let sliceCoordinate: number;
  let slicePosIdx: number;
  let s0: number;
  let s1: number;
  let t: number;

  if (plane === "xy") {
    nu = nx;
    nv = ny;
    uMin = xMin;
    uMax = xMax;
    vMin = yMin;
    vMax = yMax;
    sliceCoordinate = zMin + frac * (zMax - zMin);
    slicePosIdx = frac * Math.max(0, nz - 1);
    s0 = Math.floor(slicePosIdx);
    s1 = Math.min(nz - 1, s0 + 1);
    t = slicePosIdx - s0;
  } else if (plane === "xz") {
    nu = nx;
    nv = nz;
    uMin = xMin;
    uMax = xMax;
    vMin = zMin;
    vMax = zMax;
    sliceCoordinate = yMin + frac * (yMax - yMin);
    slicePosIdx = frac * Math.max(0, ny - 1);
    s0 = Math.floor(slicePosIdx);
    s1 = Math.min(ny - 1, s0 + 1);
    t = slicePosIdx - s0;
  } else {
    nu = ny;
    nv = nz;
    uMin = yMin;
    uMax = yMax;
    vMin = zMin;
    vMax = zMax;
    sliceCoordinate = xMin + frac * (xMax - xMin);
    slicePosIdx = frac * Math.max(0, nx - 1);
    s0 = Math.floor(slicePosIdx);
    s1 = Math.min(nx - 1, s0 + 1);
    t = slicePosIdx - s0;
  }

  const total = nu * nv;
  const reX = new Float64Array(total);
  const imX = new Float64Array(total);
  const reY = new Float64Array(total);
  const imY = new Float64Array(total);
  const reZ = new Float64Array(total);
  const imZ = new Float64Array(total);
  const occupancyMask = new Uint8Array(total);

  const flatIndex = (ix: number, iy: number, iz: number): number =>
    (iz * ny + iy) * nx + ix;

  const w0 = 1 - t;
  const w1 = t;

  for (let iv = 0; iv < nv; iv++) {
    for (let iu = 0; iu < nu; iu++) {
      let idx0: number;
      let idx1: number;
      if (plane === "xy") {
        idx0 = flatIndex(iu, iv, s0);
        idx1 = flatIndex(iu, iv, s1);
      } else if (plane === "xz") {
        idx0 = flatIndex(iu, s0, iv);
        idx1 = flatIndex(iu, s1, iv);
      } else {
        idx0 = flatIndex(s0, iu, iv);
        idx1 = flatIndex(s1, iu, iv);
      }

      // Every contributing layer must support the vector. An exact layer
      // sample does not depend on the next layer when its weight is zero.
      if (supportMask && (!supportMask[idx0] || (w1 > 0 && !supportMask[idx1]))) continue;
      const outIdx = iv * nu + iu;
      occupancyMask[outIdx] = 1;
      reX[outIdx] = w0 * (vector.reX[idx0] ?? 0) + w1 * (vector.reX[idx1] ?? 0);
      imX[outIdx] = w0 * (vector.imX[idx0] ?? 0) + w1 * (vector.imX[idx1] ?? 0);
      reY[outIdx] = w0 * (vector.reY[idx0] ?? 0) + w1 * (vector.reY[idx1] ?? 0);
      imY[outIdx] = w0 * (vector.imY[idx0] ?? 0) + w1 * (vector.imY[idx1] ?? 0);
      reZ[outIdx] = w0 * (vector.reZ[idx0] ?? 0) + w1 * (vector.reZ[idx1] ?? 0);
      imZ[outIdx] = w0 * (vector.imZ[idx0] ?? 0) + w1 * (vector.imZ[idx1] ?? 0);
    }
  }

  return {
    plane,
    sliceCoordinate,
    sliceFraction: frac,
    nu,
    nv,
    uMin,
    uMax,
    vMin,
    vMax,
    occupancyMask,
    vector: { reX, imX, reY, imY, reZ, imZ },
  };
}

function planeCoordAxes(plane: SlicePlaneAxis): readonly [0 | 1 | 2, 0 | 1 | 2, 0 | 1 | 2] {
  if (plane === "xy") return [0, 1, 2];
  if (plane === "xz") return [0, 2, 1];
  return [1, 2, 0];
}

function sliceUnstructured3D(
  source: ComplexModeUnstructuredSource,
  plane: SlicePlaneAxis,
  frac: number,
  nu: number,
  nv: number,
): ComplexModeSlice2D {
  const { positions, tetIndices, vector } = source;
  const nNodes = Math.min(Math.floor(positions.length / 3), vectorPointCount(vector));
  const [uAx, vAx, wAx] = planeCoordAxes(plane);

  const total = nu * nv;
  const reX = new Float64Array(total);
  const imX = new Float64Array(total);
  const reY = new Float64Array(total);
  const imY = new Float64Array(total);
  const reZ = new Float64Array(total);
  const imZ = new Float64Array(total);
  const occupancyMask = new Uint8Array(total);

  if (nNodes === 0) {
    return {
      plane,
      sliceCoordinate: 0,
      sliceFraction: frac,
      nu,
      nv,
      uMin: 0,
      uMax: 1,
      vMin: 0,
      vMax: 1,
      occupancyMask,
      vector: { reX, imX, reY, imY, reZ, imZ },
    };
  }

  let uMin = Number.POSITIVE_INFINITY;
  let uMax = Number.NEGATIVE_INFINITY;
  let vMin = Number.POSITIVE_INFINITY;
  let vMax = Number.NEGATIVE_INFINITY;
  let wMin = Number.POSITIVE_INFINITY;
  let wMax = Number.NEGATIVE_INFINITY;

  for (let i = 0; i < nNodes; i++) {
    const u = positions[3 * i + uAx]!;
    const v = positions[3 * i + vAx]!;
    const w = positions[3 * i + wAx]!;
    if (u < uMin) uMin = u;
    if (u > uMax) uMax = u;
    if (v < vMin) vMin = v;
    if (v > vMax) vMax = v;
    if (w < wMin) wMin = w;
    if (w > wMax) wMax = w;
  }

  if (uMax - uMin < 1e-12) uMax = uMin + 1;
  if (vMax - vMin < 1e-12) vMax = vMin + 1;
  const sliceCoordinate = wMin + frac * (wMax - wMin);

  // Path 1: Exact tetrahedron-plane intersection with barycentric interpolation
  if (tetIndices && tetIndices.length >= 4) {
    const nTets = Math.floor(tetIndices.length / 4);
    const du = (uMax - uMin) / (nu - 1);
    const dv = (vMax - vMin) / (nv - 1);

    const tetEdges: readonly (readonly [number, number])[] = [
      [0, 1],
      [0, 2],
      [0, 3],
      [1, 2],
      [1, 3],
      [2, 3],
    ];

    interface SliceVertex {
      u: number;
      v: number;
      reX: number;
      imX: number;
      reY: number;
      imY: number;
      reZ: number;
      imZ: number;
    }

    const rasterizeTriangle = (a: SliceVertex, b: SliceVertex, c: SliceVertex) => {
      const minU = Math.min(a.u, b.u, c.u);
      const maxU = Math.max(a.u, b.u, c.u);
      const minV = Math.min(a.v, b.v, c.v);
      const maxV = Math.max(a.v, b.v, c.v);

      const i0 = Math.max(0, Math.floor((minU - uMin) / du));
      const i1 = Math.min(nu - 1, Math.ceil((maxU - uMin) / du));
      const j0 = Math.max(0, Math.floor((minV - vMin) / dv));
      const j1 = Math.min(nv - 1, Math.ceil((maxV - vMin) / dv));

      const det = (b.v - c.v) * (a.u - c.u) + (c.u - b.u) * (a.v - c.v);
      if (Math.abs(det) < 1e-18) return;
      const invDet = 1 / det;

      for (let j = j0; j <= j1; j++) {
        const pv = vMin + j * dv;
        for (let i = i0; i <= i1; i++) {
          const pu = uMin + i * du;
          const l1 = ((b.v - c.v) * (pu - c.u) + (c.u - b.u) * (pv - c.v)) * invDet;
          const l2 = ((c.v - a.v) * (pu - c.u) + (a.u - c.u) * (pv - c.v)) * invDet;
          const l3 = 1 - l1 - l2;
          if (l1 >= -1e-4 && l2 >= -1e-4 && l3 >= -1e-4) {
            const idx = j * nu + i;
            occupancyMask[idx] = 1;
            reX[idx] = l1 * a.reX + l2 * b.reX + l3 * c.reX;
            imX[idx] = l1 * a.imX + l2 * b.imX + l3 * c.imX;
            reY[idx] = l1 * a.reY + l2 * b.reY + l3 * c.reY;
            imY[idx] = l1 * a.imY + l2 * b.imY + l3 * c.imY;
            reZ[idx] = l1 * a.reZ + l2 * b.reZ + l3 * c.reZ;
            imZ[idx] = l1 * a.imZ + l2 * b.imZ + l3 * c.imZ;
          }
        }
      }
    };

    for (let t = 0; t < nTets; t++) {
      const nodes = [
        tetIndices[4 * t]!,
        tetIndices[4 * t + 1]!,
        tetIndices[4 * t + 2]!,
        tetIndices[4 * t + 3]!,
      ];
      const dw = [
        positions[3 * nodes[0]! + wAx]! - sliceCoordinate,
        positions[3 * nodes[1]! + wAx]! - sliceCoordinate,
        positions[3 * nodes[2]! + wAx]! - sliceCoordinate,
        positions[3 * nodes[3]! + wAx]! - sliceCoordinate,
      ];

      const minDw = Math.min(dw[0]!, dw[1]!, dw[2]!, dw[3]!);
      const maxDw = Math.max(dw[0]!, dw[1]!, dw[2]!, dw[3]!);
      if (minDw > 0 || maxDw < 0) continue;

      const poly: SliceVertex[] = [];
      for (const [ea, eb] of tetEdges) {
        const da = dw[ea]!;
        const db = dw[eb]!;
        if ((da < 0 && db < 0) || (da > 0 && db > 0)) continue;
        const na = nodes[ea]!;
        const nb = nodes[eb]!;
        const denom = db - da;
        const alpha = Math.abs(denom) < 1e-18 ? 0.5 : Math.max(0, Math.min(1, -da / denom));
        const oneMinus = 1 - alpha;
        const vu = oneMinus * positions[3 * na + uAx]! + alpha * positions[3 * nb + uAx]!;
        const vv = oneMinus * positions[3 * na + vAx]! + alpha * positions[3 * nb + vAx]!;
        // Avoid duplicate vertices when plane passes right through a tet vertex
        if (poly.some((p) => Math.hypot(p.u - vu, p.v - vv) < 1e-12)) continue;
        poly.push({
          u: vu,
          v: vv,
          reX: oneMinus * vector.reX[na]! + alpha * vector.reX[nb]!,
          imX: oneMinus * vector.imX[na]! + alpha * vector.imX[nb]!,
          reY: oneMinus * vector.reY[na]! + alpha * vector.reY[nb]!,
          imY: oneMinus * vector.imY[na]! + alpha * vector.imY[nb]!,
          reZ: oneMinus * vector.reZ[na]! + alpha * vector.reZ[nb]!,
          imZ: oneMinus * vector.imZ[na]! + alpha * vector.imZ[nb]!,
        });
      }

      if (poly.length < 3) continue;
      if (poly.length === 4) {
        // Order quad counter-clockwise around centroid
        const cu = 0.25 * (poly[0]!.u + poly[1]!.u + poly[2]!.u + poly[3]!.u);
        const cv = 0.25 * (poly[0]!.v + poly[1]!.v + poly[2]!.v + poly[3]!.v);
        poly.sort((p, q) => Math.atan2(p.v - cv, p.u - cu) - Math.atan2(q.v - cv, q.u - cu));
        rasterizeTriangle(poly[0]!, poly[1]!, poly[2]!);
        rasterizeTriangle(poly[0]!, poly[2]!, poly[3]!);
      } else {
        rasterizeTriangle(poly[0]!, poly[1]!, poly[2]!);
      }
    }

    return {
      plane,
      sliceCoordinate,
      sliceFraction: frac,
      nu,
      nv,
      uMin,
      uMax,
      vMin,
      vMax,
      occupancyMask,
      vector: { reX, imX, reY, imY, reZ, imZ },
    };
  }

  // Path 2: Point-cloud slab projection with Gaussian kernel splatting
  const wSpan = Math.max(1e-9, wMax - wMin);
  const slabHalf = Math.max(wSpan * 0.12, 1e-9);
  const du = (uMax - uMin) / (nu - 1);
  const dv = (vMax - vMin) / (nv - 1);
  const sigmaU = Math.max(du * 1.15, (uMax - uMin) * 0.04);
  const sigmaV = Math.max(dv * 1.15, (vMax - vMin) * 0.04);
  const weightSum = new Float64Array(total);

  for (let p = 0; p < nNodes; p++) {
    const dw = Math.abs(positions[3 * p + wAx]! - sliceCoordinate);
    if (wMax - wMin > 1e-12 && dw > slabHalf) continue;
    const pu = positions[3 * p + uAx]!;
    const pv = positions[3 * p + vAx]!;
    const wSlab = Math.exp(-0.5 * Math.pow(dw / slabHalf, 2));

    const i0 = Math.max(0, Math.floor((pu - 2.5 * sigmaU - uMin) / du));
    const i1 = Math.min(nu - 1, Math.ceil((pu + 2.5 * sigmaU - uMin) / du));
    const j0 = Math.max(0, Math.floor((pv - 2.5 * sigmaV - vMin) / dv));
    const j1 = Math.min(nv - 1, Math.ceil((pv + 2.5 * sigmaV - vMin) / dv));

    for (let j = j0; j <= j1; j++) {
      const gv = vMin + j * dv;
      const dy = (gv - pv) / sigmaV;
      for (let i = i0; i <= i1; i++) {
        const gu = uMin + i * du;
        const dx = (gu - pu) / sigmaU;
        const wt = wSlab * Math.exp(-0.5 * (dx * dx + dy * dy));
        const idx = j * nu + i;
        weightSum[idx]! += wt;
        reX[idx]! += wt * vector.reX[p]!;
        imX[idx]! += wt * vector.imX[p]!;
        reY[idx]! += wt * vector.reY[p]!;
        imY[idx]! += wt * vector.imY[p]!;
        reZ[idx]! += wt * vector.reZ[p]!;
        imZ[idx]! += wt * vector.imZ[p]!;
      }
    }
  }

  for (let idx = 0; idx < total; idx++) {
    const ws = weightSum[idx]!;
    if (ws > 1e-6) {
      occupancyMask[idx] = 1;
      reX[idx]! /= ws;
      imX[idx]! /= ws;
      reY[idx]! /= ws;
      imY[idx]! /= ws;
      reZ[idx]! /= ws;
      imZ[idx]! /= ws;
    }
  }

  return {
    plane,
    sliceCoordinate,
    sliceFraction: frac,
    nu,
    nv,
    uMin,
    uMax,
    vMin,
    vMax,
    occupancyMask,
    vector: { reX, imX, reY, imY, reZ, imZ },
  };
}

/**
 * Extracts a 1D chord profile along `u` (horizontal) or `v` (vertical) across a 2D complex
 * mode slice and counts phase-rotated real zero crossings (spatial node counter).
 */
export function extractModeChordCut(
  slice: ComplexModeSlice2D,
  axis: "u" | "v" = "u",
  positionFraction = 0.5,
  phaseRad = 0,
  m0Dir: readonly [number, number, number] = [0, 0, 1],
  options: ModeScalarFieldOptions = {},
): ModeChordCutResult {
  return prepareModeChordCut(slice, axis, positionFraction, m0Dir, options)(phaseRad);
}

/** Keep coordinates, vector magnitude and complex coefficients fixed during playback. */
export function prepareModeChordCut(
  slice: ComplexModeSlice2D,
  axis: "u" | "v" = "u",
  positionFraction = 0.5,
  m0Dir: readonly [number, number, number] = [0, 0, 1],
  options: ModeScalarFieldOptions = {},
): (phaseRad: number) => ModeChordCutResult {
  const frac = Math.max(0, Math.min(1, positionFraction));
  const count = axis === "u" ? slice.nu : slice.nv;
  const fixedIdx = Math.round(frac * Math.max(0, (axis === "u" ? slice.nv : slice.nu) - 1));
  const min = axis === "u" ? slice.uMin : slice.vMin;
  const max = axis === "u" ? slice.uMax : slice.vMax;
  const indices: number[] = [];
  const sourceIndices: number[] = [];
  const coords: number[] = [];
  const amplitude: number[] = [];
  const vec = slice.vector;
  for (let k = 0; k < count; k++) {
    const idx = axis === "u" ? fixedIdx * slice.nu + k : k * slice.nu + fixedIdx;
    if (slice.occupancyMask[idx] === 0) continue;
    indices.push(k);
    sourceIndices.push(idx);
    coords.push(min + (count > 1 ? (k / (count - 1)) * (max - min) : 0));
    const rx = vec.reX[idx]!, ix = vec.imX[idx]!;
    const ry = vec.reY[idx]!, iy = vec.imY[idx]!;
    const rz = vec.reZ[idx]!, iz = vec.imZ[idx]!;
    amplitude.push(Math.sqrt(rx * rx + ix * ix + ry * ry + iy * iy + rz * rz + iz * iz));
  }

  const projected = projectComplexComponent(vec, m0Dir, options.component, sourceIndices);
  const support = indices.length < count ? { count, indices } : undefined;
  return (phaseRad) => {
    const phase = resolvePhasorTrig(phaseRad, options.phasorConvention);
    // Keep the existing quarter-period trace for either time convention.
    const quadrature = resolvePhasorTrig(phaseRad + Math.PI / 2, options.phasorConvention);
    const re: number[] = [];
    const im: number[] = [];
    let zeroCrossings = 0;
    let prevRe: number | null = null;
    for (let i = 0; i < indices.length; i++) {
      if (i > 0 && indices[i]! !== indices[i - 1]! + 1) prevRe = null;
      const a = projected.re[i]!;
      const b = projected.im[i]!;
      const rv = a * phase.cosP - b * phase.sinP;
      re.push(rv);
      im.push(a * quadrature.cosP - b * quadrature.sinP);
      if (prevRe !== null && prevRe * rv < 0) zeroCrossings++;
      if (Math.abs(rv) > 1e-12) prevRe = rv;
    }
    return { coords, re, im, amplitude, zeroCrossings, ...(support ? { support } : {}) };
  };
}

/**
 * Extracts Marching Squares nodal line segments (Re[m~(r) e^(-i phi)] = 0) across a 2D slice.
 */
export function extractModeNodalLines(
  slice: ComplexModeSlice2D,
  phaseRad = 0,
  m0Dir: readonly [number, number, number] = [0, 0, 1],
  options: ModeScalarFieldOptions = {},
): IsoContourSegment[] {
  const phasor = computeModeScalarField(slice.vector, "phasor", phaseRad, m0Dir, options);
  // Mask out unoccupied pixels with NaN so Marching Squares never draws bogus edges on background
  const masked = new Float64Array(phasor.values.length);
  for (let i = 0; i < masked.length; i++) {
    masked[i] = slice.occupancyMask[i] ? phasor.values[i]! : Number.NaN;
  }
  return marchingSquaresSegments(
    masked,
    slice.nu,
    slice.nv,
    0.0,
    slice.uMin,
    slice.uMax,
    slice.vMin,
    slice.vMax,
  );
}
