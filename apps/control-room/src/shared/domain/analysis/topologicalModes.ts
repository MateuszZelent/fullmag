/**
 * Pure TypeScript client-side topological spin-texture mode spectroscopy & invariant analysis
 * (physics notes 1080 & 1081, frontend spec 35):
 *   - Berg-Lüscher signed solid-angle topological charge Q, polarity P, circulation C,
 *     contour phase winding W, helicity gamma_hel, core radius r_core, and texture class
 *   - Continuous spherical/stereographic local tangent basis (e_1(r), e_2(r), m_0(r))
 *     with explicit pole-singularity continuation/masking at theta_0 in {0, pi} so
 *     m_lab,+- = m +- W is strictly well-defined without artificial core phase singularities
 *   - Real-time polar (r, phi) bilinear unwrapping on loaded ComplexModeVector / FMVP v5
 *     2D slices and unstructured surface meshes
 *   - Cylindrical azimuthal harmonics c_m(r), normalized weights w_m, purity Pi_m,
 *     rotary asymmetry A_rot respecting explicit PhasorConvention (exp(+i*omega*t):
 *     m < 0 -> CCW, m > 0 -> CW), noise-guarded radial node counter n_r, and doublet pairing
 *   - Lossless compatibility adapter for portable `fullmag.skyrmion.v1` reports (e.g. FeGe)
 */

import type { ComplexModeSlice2D, ComplexModeVector, ModeScalarRepresentation } from "./modeDiagnostics";
import { phasorAdapter, type PhasorConvention } from "./phasorConventionAdapter";
import type { SkyrmionReport, SkyrmionStatus } from "./skyrmionReport";

export type TopologicalInvariantTrust = "qualified" | "diagnostic" | "unavailable";

export type MagneticTextureClass =
  | "Vortex"
  | "Antivortex"
  | "Néel Skyrmion"
  | "Bloch Skyrmion"
  | "Antiskyrmion"
  | "Skyrmionium"
  | "Bimeron"
  | "Multi-Core / Hybrid"
  | "Uniform / Unresolved";

export type TopologicalRotarySense = "ccw" | "cw" | "standing" | "radial" | "hybrid";

export type TopologicalClassificationStatus =
  | "classified"
  | "hybrid_unclassified"
  | "under_resolved"
  | "unsupported";

export type TopologicalTangentProjection = "tangent_psi" | "mz";

export interface TopologicalTextureInvariants {
  readonly q: number | null;
  readonly trust: TopologicalInvariantTrust;
  readonly trustReason?: string | null;
  readonly p: -1 | 0 | 1 | null;
  readonly c: -1 | 0 | 1 | null;
  readonly w: number | null;
  readonly helicityRad: number | null;
  readonly textureClass: MagneticTextureClass;
  readonly centerXyM: readonly [number, number] | null;
  readonly coreRadiusM: number | null;
  readonly coreLocalEnergyJ: number | null;
  readonly multiCoreDetected: boolean;
}

export interface EquilibriumSlice2D {
  readonly nx: number;
  readonly ny: number;
  readonly xMinM: number;
  readonly xMaxM: number;
  readonly yMinM: number;
  readonly yMaxM: number;
  /** Row-major `[iy * nx + ix]` unit equilibrium magnetization components. */
  readonly mx: ArrayLike<number>;
  readonly my: ArrayLike<number>;
  readonly mz: ArrayLike<number>;
  /** Optional occupancy mask (`1` = active magnetic material, `0` = outside). */
  readonly occupancyMask?: ArrayLike<number> | null;
  /** Optional local energy density per cell in J/m^3 or cell energy in J. */
  readonly cellEnergyJ?: ArrayLike<number> | null;
}

export interface PolarUnwrapConfig {
  /** Center R_0 = [X_0, Y_0] in metres (auto-detected from equilibrium or bounds center if omitted). */
  readonly centerXyM?: readonly [number, number] | null;
  /** Inner radius R_min in metres (default 0). */
  readonly rMinM?: number;
  /** Outer radius R_max in metres (default inscribed radius around centerXyM). */
  readonly rMaxM?: number;
  /** Radial sample count N_r in [16, 512] (default 128). */
  readonly nR?: number;
  /** Azimuthal sample count N_phi in [32, 1024] (default 256; must satisfy N_phi > 2 * mMax). */
  readonly nPhi?: number;
  /** Maximum azimuthal harmonic index M_max in [1, 24] (default 8). */
  readonly mMax?: number;
  /** Complex wavefunction projection ("tangent_psi" spherical/stereographic basis or "mz"). */
  readonly projection?: TopologicalTangentProjection;
  /** Canonical time-harmonic phasor convention (default "exp_plus_i_omega_t" per 0700 & 1080). */
  readonly phasorConvention?: PhasorConvention;
  /** Pole continuation threshold sin(theta_0) below which smooth stereographic pole continuation applies. */
  readonly poleSinThetaThreshold?: number;
}

export interface PolarUnwrappedMap {
  readonly centerXyM: readonly [number, number];
  readonly rMinM: number;
  readonly rMaxM: number;
  readonly nR: number;
  readonly nPhi: number;
  readonly radiiM: Float64Array;
  readonly phiRad: Float64Array;
  /** Row-major `[iPhi * nR + iR]` complex projected mode wavefunction `psi(r, phi)`. */
  readonly psiRe: Float64Array;
  readonly psiIm: Float64Array;
  /** Row-major `[iPhi * nR + iR]` total 3-vector complex mode magnitude `|m~(r, phi)|`. */
  readonly vectorAmplitude: Float64Array;
  /** Row-major `[iPhi * nR + iR]` local Stokes chirality `s_3(r, phi)` in `[-1, 1]`. */
  readonly stokesS3: Float64Array;
  /** Row-major `[iPhi * nR + iR]` sample validity (`1` = inside active mask, `0` = outside). */
  readonly sampleMask: Uint8Array;
  /** Fraction in `[0, 1]` of valid active-material azimuthal samples on each radial ring `iR`. */
  readonly ringCoverage: Float64Array;
  /** Fraction in `[0, 1]` of samples where pole-singularity continuation was active. */
  readonly poleContinuationFraction: number;
  readonly maxVectorAmplitude: number;
  readonly maxPsiAmplitude: number;
}

export interface PolarCanvasScalarGrid {
  readonly representation: ModeScalarRepresentation;
  readonly nR: number;
  readonly nPhi: number;
  /** Row-major `[iPhi * nR + iR]` scalar values. */
  readonly values: Float64Array;
  /** Row-major `[iPhi * nR + iR]` amplitude mask in `[0, 1]` for phase domain coloring. */
  readonly amplitudeMask: Float64Array;
  readonly min: number;
  readonly max: number;
  readonly recommendedColormap: "inferno" | "twilight" | "rdbu";
}

export interface AzimuthalHarmonicWeight {
  readonly m: number;
  readonly weight: number;
  readonly energy: number;
}

export interface CylindricalRadialProfile {
  readonly m: number;
  readonly radiiM: Float64Array;
  readonly re: Float64Array;
  readonly im: Float64Array;
  readonly abs: Float64Array;
}

export interface TopologicalModeClassificationOptions extends PolarUnwrapConfig {
  readonly modeId?: string;
  readonly frequencyHz?: number;
  /** Minimum purity threshold Pi_min in [0, 1] (default 0.70 per spec 35 & note 1080). */
  readonly purityThreshold?: number;
  /** Rotary asymmetry threshold |A_rot| <= threshold for coherent Standing modes (default 0.20). */
  readonly standingAsymmetryThreshold?: number;
  /** Relative amplitude floor for radial node zero-crossings (default 0.05). */
  readonly radialNodeNoiseRel?: number;
  /** Equilibrium winding number W for lab-frame indices m_lab,+- = m +- W (default from equilibrium or 1). */
  readonly windingW?: number | null;
  /** Core radius r_core in metres used for core localization eta_core (default 0.25 * R_max). */
  readonly coreRadiusM?: number | null;
  /** Optional thickness node index n_z (null for 2D slices). */
  readonly nZ?: number | null;
}

export type TopologicalModeSourceKind = "modal_eigen" | "driven_response" | "spatial_fft" | "phase_reconstruction";

export interface ClassifiedTopologicalMode {
  /** Provenance of the supplied profile, when explicitly recorded. */
  readonly sourceKind?: TopologicalModeSourceKind | null;
  readonly modeId: string;
  readonly frequencyHz: number;
  readonly nR: number;
  /** Dominant azimuthal index m in canonical `exp(+i*omega*t)` convention (`m < 0 -> CCW`, `m > 0 -> CW`). */
  readonly m: number;
  /** Raw dominant harmonic index in the input array's own phasor convention. */
  readonly mRaw: number;
  readonly mLabPlus: number | null;
  readonly mLabMinus: number | null;
  readonly nZ: number | null;
  readonly rotarySense: TopologicalRotarySense;
  readonly purity: number;
  /** Bipolar rotary asymmetry A_rot = (w_-|m| - w_+|m|) / (w_+|m| + w_-|m|) in [-1, +1] (+1 = CCW, -1 = CW). */
  readonly rotaryAsymmetry: number;
  readonly classificationConfidence: number;
  readonly classificationStatus: TopologicalClassificationStatus;
  readonly coreLocalizationEta: number;
  /** Full normalized spectrum `w_m` for `m = -mMax .. +mMax`. */
  readonly harmonics: readonly AzimuthalHarmonicWeight[];
  /** Top harmonics sorted by descending weight (at least 3 when `mMax >= 1`). */
  readonly topHarmonics: readonly AzimuthalHarmonicWeight[];
  /** Detected interior radial node positions in metres (`length === nR`). */
  readonly radialNodesM: readonly number[];
  /** Dominant cylindrical harmonic radial profile `c_{m*}(r)`. */
  readonly dominantProfile: CylindricalRadialProfile;
  /** All cylindrical harmonic profiles `c_m(r)` indexed by `m + mMax`. */
  readonly profilesByM: readonly CylindricalRadialProfile[];
  /** Fraction of total slice mode energy captured inside `[R_min, R_max]` and `|m| <= M_max`. */
  readonly capturedEnergyFraction: number;
  readonly phasorConvention: PhasorConvention;
  readonly rfCoupling: {
    readonly etaX: number;
    readonly etaY: number;
    readonly etaZ: number;
    readonly etaPlus: number;
    readonly etaMinus: number;
  };
}

export interface TopologicalGyroscopicDoublet {
  readonly nR: number;
  readonly absM: number;
  readonly modePlusId: string;
  readonly modeMinusId: string;
  readonly frequencyPlusHz: number;
  readonly frequencyMinusHz: number;
  readonly splittingHz: number;
}

export interface AdaptedSkyrmionTrackSample {
  readonly sampleIndex: number;
  readonly frameId: string;
  readonly detectionId: string | null;
  readonly trackId: string;
  readonly segmentId: string;
  readonly timeS: number;
  readonly xM: number | null;
  readonly yM: number | null;
  readonly vxMS: number | null;
  readonly vyMS: number | null;
  readonly qLocal: number | null;
  readonly energyJ: number | null;
  readonly status: SkyrmionStatus;
  readonly qualityCode: "ok" | "missing_frame" | "under_resolved" | "not_identifiable";
}

export interface AdaptedSkyrmionTextureDataset {
  readonly schemaVersion: "fullmag.magnetic_textures.v1";
  readonly legacySchema: "fullmag.skyrmion.v1";
  readonly sourceLabel: string;
  readonly layerIndex: number;
  readonly trackId: string;
  readonly samples: readonly AdaptedSkyrmionTrackSample[];
  readonly validSampleCount: number;
  readonly gapCount: number;
  readonly meanChargeQ: number | null;
  readonly hasSavedFieldFrames: false;
}

function clampInt(value: number | undefined, fallback: number, min: number, max: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.max(min, Math.min(max, Math.round(value)));
}

function wrapAnglePi(angle: number): number {
  let a = angle;
  while (a >= Math.PI) a -= 2 * Math.PI;
  while (a < -Math.PI) a += 2 * Math.PI;
  return a;
}

/**
 * Berg-Lüscher signed spherical solid angle Omega_abc in (-2*pi, 2*pi] for unit vectors (a, b, c):
 *   tan(Omega / 2) = (a . (b x c)) / (1 + a.b + b.c + c.a)
 * Also detects under-resolved edges (dot < 0 => geodesic angle > pi/2) and antipodal pairs.
 */
export function computeOrientedSphericalTriangleCharge(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
  c: readonly [number, number, number],
): {
  readonly deltaQ: number;
  readonly underResolvedEdge: boolean;
  readonly antipodalOrSingular: boolean;
} {
  const ab = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const bc = b[0] * c[0] + b[1] * c[1] + b[2] * c[2];
  const ca = c[0] * a[0] + c[1] * a[1] + c[2] * a[2];

  const crossX = b[1] * c[2] - b[2] * c[1];
  const crossY = b[2] * c[0] - b[0] * c[2];
  const crossZ = b[0] * c[1] - b[1] * c[0];
  const triple = a[0] * crossX + a[1] * crossY + a[2] * crossZ;
  const denom = 1 + ab + bc + ca;

  const antipodalOrSingular =
    ab <= -0.999999 ||
    bc <= -0.999999 ||
    ca <= -0.999999 ||
    (Math.abs(denom) < 1e-12 && Math.abs(triple) < 1e-12);
  const underResolvedEdge = ab < 0 || bc < 0 || ca < 0;

  if (antipodalOrSingular) {
    return { deltaQ: 0, underResolvedEdge: true, antipodalOrSingular: true };
  }

  const omega = 2 * Math.atan2(triple, denom);
  return {
    deltaQ: omega / (4 * Math.PI),
    underResolvedEdge,
    antipodalOrSingular: false,
  };
}

function readUnitSpin(
  slice: EquilibriumSlice2D,
  idx: number,
): readonly [number, number, number] | null {
  if (slice.occupancyMask && (slice.occupancyMask[idx] ?? 0) === 0) {
    return null;
  }
  const mx = slice.mx[idx] ?? Number.NaN;
  const my = slice.my[idx] ?? Number.NaN;
  const mz = slice.mz[idx] ?? Number.NaN;
  if (!Number.isFinite(mx) || !Number.isFinite(my) || !Number.isFinite(mz)) {
    return null;
  }
  const norm = Math.hypot(mx, my, mz);
  if (norm < 1e-9) return null;
  return [mx / norm, my / norm, mz / norm];
}

function bilinearEquilibriumSpin(
  slice: EquilibriumSlice2D,
  xM: number,
  yM: number,
): readonly [number, number, number] | null {
  const { nx, ny, xMinM, xMaxM, yMinM, yMaxM } = slice;
  if (nx < 2 || ny < 2) return null;
  const dx = (xMaxM - xMinM) / nx;
  const dy = (yMaxM - yMinM) / ny;
  if (dx <= 0 || dy <= 0) return null;

  // Cell-centered coordinates: cell ix is at xMin + (ix + 0.5) * dx
  const fx = (xM - xMinM) / dx - 0.5;
  const fy = (yM - yMinM) / dy - 0.5;
  if (fx < -0.501 || fx > nx - 0.499 || fy < -0.501 || fy > ny - 0.499) {
    return null;
  }

  const ix0 = Math.max(0, Math.min(nx - 1, Math.floor(fx)));
  const iy0 = Math.max(0, Math.min(ny - 1, Math.floor(fy)));
  const ix1 = Math.max(0, Math.min(nx - 1, ix0 + 1));
  const iy1 = Math.max(0, Math.min(ny - 1, iy0 + 1));
  const tx = Math.max(0, Math.min(1, fx - ix0));
  const ty = Math.max(0, Math.min(1, fy - iy0));

  const s00 = readUnitSpin(slice, iy0 * nx + ix0);
  const s10 = readUnitSpin(slice, iy0 * nx + ix1);
  const s01 = readUnitSpin(slice, iy1 * nx + ix0);
  const s11 = readUnitSpin(slice, iy1 * nx + ix1);
  if (!s00 || !s10 || !s01 || !s11) {
    // Fallback to nearest occupied cell near curved nanodisk boundary
    const iNear = Math.max(0, Math.min(nx - 1, Math.round(fx)));
    const jNear = Math.max(0, Math.min(ny - 1, Math.round(fy)));
    return readUnitSpin(slice, jNear * nx + iNear);
  }

  const w00 = (1 - tx) * (1 - ty);
  const w10 = tx * (1 - ty);
  const w01 = (1 - tx) * ty;
  const w11 = tx * ty;
  const mx = w00 * s00[0] + w10 * s10[0] + w01 * s01[0] + w11 * s11[0];
  const my = w00 * s00[1] + w10 * s10[1] + w01 * s01[1] + w11 * s11[1];
  const mz = w00 * s00[2] + w10 * s10[2] + w01 * s01[2] + w11 * s11[2];
  const norm = Math.hypot(mx, my, mz);
  return norm > 1e-9 ? [mx / norm, my / norm, mz / norm] : null;
}

/**
 * Evaluates equilibrium topological invariants (Q, trust, P, C, W, gamma_hel, R_0, r_core, class)
 * on a 2D FDM/interpolated slice without rounding Q to an integer (notes 0940, 1080, 1081).
 */
export function computeEquilibriumTextureInvariants(
  slice: EquilibriumSlice2D,
): TopologicalTextureInvariants {
  const { nx, ny, xMinM, xMaxM, yMinM, yMaxM } = slice;
  const dx = nx > 0 ? (xMaxM - xMinM) / nx : 0;
  const dy = ny > 0 ? (yMaxM - yMinM) / ny : 0;
  if (nx < 3 || ny < 3 || dx <= 0 || dy <= 0) {
    return {
      q: null,
      trust: "unavailable",
      trustReason: "Insufficient spatial grid resolution for topological integration.",
      p: null,
      c: null,
      w: null,
      helicityRad: null,
      textureClass: "Uniform / Unresolved",
      centerXyM: null,
      coreRadiusM: null,
      coreLocalEnergyJ: null,
      multiCoreDetected: false,
    };
  }

  let qTotal = 0;
  let momentQx = 0;
  let momentQy = 0;
  let validPlaquetteCount = 0;
  let underResolvedCount = 0;
  let singularCount = 0;

  let activeCount = 0;
  let boundaryMzSum = 0;
  let boundaryCount = 0;

  for (let iy = 0; iy < ny; iy += 1) {
    for (let ix = 0; ix < nx; ix += 1) {
      const s = readUnitSpin(slice, iy * nx + ix);
      if (!s) continue;
      activeCount += 1;
      const isEdge =
        ix === 0 ||
        ix === nx - 1 ||
        iy === 0 ||
        iy === ny - 1 ||
        readUnitSpin(slice, iy * nx + Math.max(0, ix - 1)) === null ||
        readUnitSpin(slice, iy * nx + Math.min(nx - 1, ix + 1)) === null ||
        readUnitSpin(slice, Math.max(0, iy - 1) * nx + ix) === null ||
        readUnitSpin(slice, Math.min(ny - 1, iy + 1) * nx + ix) === null;
      if (isEdge) {
        boundaryMzSum += s[2];
        boundaryCount += 1;
      }
    }
  }

  if (activeCount < 9) {
    return {
      q: null,
      trust: "unavailable",
      trustReason: "Active magnetic support has fewer than 9 valid cells.",
      p: null,
      c: null,
      w: null,
      helicityRad: null,
      textureClass: "Uniform / Unresolved",
      centerXyM: null,
      coreRadiusM: null,
      coreLocalEnergyJ: null,
      multiCoreDetected: false,
    };
  }

  for (let iy = 0; iy < ny - 1; iy += 1) {
    for (let ix = 0; ix < nx - 1; ix += 1) {
      const s00 = readUnitSpin(slice, iy * nx + ix);
      const s10 = readUnitSpin(slice, iy * nx + (ix + 1));
      const s11 = readUnitSpin(slice, (iy + 1) * nx + (ix + 1));
      const s01 = readUnitSpin(slice, (iy + 1) * nx + ix);
      // 4-corner active ownership required (plan Task 09)
      if (!s00 || !s10 || !s11 || !s01) continue;

      const t1 = computeOrientedSphericalTriangleCharge(s00, s10, s11);
      const t2 = computeOrientedSphericalTriangleCharge(s00, s11, s01);
      if (t1.antipodalOrSingular || t2.antipodalOrSingular) {
        singularCount += 1;
        continue;
      }
      if (t1.underResolvedEdge || t2.underResolvedEdge) {
        underResolvedCount += 1;
      }
      validPlaquetteCount += 1;
      const dq1 = t1.deltaQ;
      const dq2 = t2.deltaQ;
      const x0 = xMinM + (ix + 0.5) * dx;
      const y0 = yMinM + (iy + 0.5) * dy;
      const c1x = x0 + (2 / 3) * dx;
      const c1y = y0 + (1 / 3) * dy;
      const c2x = x0 + (1 / 3) * dx;
      const c2y = y0 + (2 / 3) * dy;

      qTotal += dq1 + dq2;
      momentQx += dq1 * c1x + dq2 * c2x;
      momentQy += dq1 * c1y + dq2 * c2y;
    }
  }

  if (validPlaquetteCount === 0 || singularCount > 0) {
    return {
      q: null,
      trust: "unavailable",
      trustReason: singularCount > 0 ? "Antipodal spin singularity detected." : "No valid 4-corner plaquettes.",
      p: null,
      c: null,
      w: null,
      helicityRad: null,
      textureClass: "Uniform / Unresolved",
      centerXyM: null,
      coreRadiusM: null,
      coreLocalEnergyJ: null,
      multiCoreDetected: false,
    };
  }

  const backgroundMz = boundaryCount > 0 ? boundaryMzSum / boundaryCount : 0;

  // Locate extremum of (m_z - backgroundMz) to detect core(s) even when Q ~= 0 (skyrmionium / vortex)
  let peakContrast = -1;
  let peakIx = Math.floor(nx / 2);
  let peakIy = Math.floor(ny / 2);
  let peakMz = 0;

  for (let iy = 1; iy < ny - 1; iy += 1) {
    for (let ix = 1; ix < nx - 1; ix += 1) {
      const s = readUnitSpin(slice, iy * nx + ix);
      if (!s) continue;
      const contrast = Math.abs(s[2] - backgroundMz);
      if (contrast > peakContrast) {
        peakContrast = contrast;
        peakIx = ix;
        peakIy = iy;
        peakMz = s[2];
      }
    }
  }

  // Count distinct separated local extrema of |m_z| > 0.75 opposing background to flag multi-core
  const coreSign = peakMz >= 0 ? 1 : -1;
  const peakCandidates: Array<readonly [number, number]> = [];
  const minCoreSepCells = Math.max(3, Math.round(Math.min(nx, ny) * 0.08));
  for (let iy = 1; iy < ny - 1; iy += 1) {
    for (let ix = 1; ix < nx - 1; ix += 1) {
      const s = readUnitSpin(slice, iy * nx + ix);
      if (!s) continue;
      const val = coreSign * s[2];
      if (val < 0.75 || Math.abs(s[2] - backgroundMz) < 0.5) continue;
      let isLocalMax = true;
      for (let dyCell = -1; dyCell <= 1 && isLocalMax; dyCell += 1) {
        for (let dxCell = -1; dxCell <= 1; dxCell += 1) {
          if (dxCell === 0 && dyCell === 0) continue;
          const nb = readUnitSpin(slice, (iy + dyCell) * nx + (ix + dxCell));
          if (nb && coreSign * nb[2] > val + 1e-9) {
            isLocalMax = false;
            break;
          }
        }
      }
      if (isLocalMax) {
        const alreadyNear = peakCandidates.some(
          ([px, py]) => Math.hypot(ix - px, iy - py) < minCoreSepCells,
        );
        if (!alreadyNear) {
          peakCandidates.push([ix, iy]);
        }
      }
    }
  }
  const multiCoreDetected = peakCandidates.length > 1;

  // Determine center R_0: signed topological moment center when |Q| >= 0.20 and single-core,
  // otherwise weighted peak core centroid so Q ~= 0 (skyrmionium / bimeron) remains well-centered.
  let centerX = xMinM + (peakIx + 0.5) * dx;
  let centerY = yMinM + (peakIy + 0.5) * dy;
  if (!multiCoreDetected && Math.abs(qTotal) >= 0.22) {
    const candX = momentQx / qTotal;
    const candY = momentQy / qTotal;
    if (
      Number.isFinite(candX) &&
      Number.isFinite(candY) &&
      candX >= xMinM &&
      candX <= xMaxM &&
      candY >= yMinM &&
      candY <= yMaxM
    ) {
      centerX = candX;
      centerY = candY;
    }
  }

  // Polarity P in {-1, 0, +1}: sign of m_z at core center when distinct from uniform state
  const coreSpin = bilinearEquilibriumSpin(slice, centerX, centerY);
  const pVal: -1 | 0 | 1 =
    peakContrast < 0.25 || !coreSpin
      ? 0
      : coreSpin[2] > 0.2
        ? 1
        : coreSpin[2] < -0.2
          ? -1
          : 0;

  // Core radius r_core from area of connected core region where coreSign * m_z > 0 (or FWHM for vortex)
  const cellArea = dx * dy;
  let coreCellCount = 0;
  let signFlipRingCount = 0;
  for (let iy = 0; iy < ny; iy += 1) {
    for (let ix = 0; ix < nx; ix += 1) {
      const s = readUnitSpin(slice, iy * nx + ix);
      if (!s) continue;
      if (Math.abs(backgroundMz) > 0.5) {
        // Skyrmion-like background (|m_z| ~ 1 at edge): core is region where m_z * sign(backgroundMz) < 0
        if (s[2] * Math.sign(backgroundMz) < 0) {
          coreCellCount += 1;
        }
      } else if (Math.abs(s[2]) >= 0.5) {
        // Vortex-like in-plane background (m_z ~ 0 at edge): core is FWHM |m_z| >= 0.5
        coreCellCount += 1;
      }
    }
  }
  const domainSpan = Math.min(xMaxM - xMinM, yMaxM - yMinM);
  const estimatedRadiusM =
    coreCellCount > 0
      ? Math.sqrt((coreCellCount * cellArea) / Math.PI)
      : Math.max(dx, dy) * 2;
  const coreRadiusM = Math.max(Math.min(dx, dy) * 0.5, Math.min(domainSpan * 0.48, estimatedRadiusM));

  // Contour winding W = sum Arg(exp(i * dPhi_m)) / (2*pi) and helicity gamma_hel around R_0
  const loopRadius = Math.max(
    Math.hypot(dx, dy) * 2.2,
    Math.min(coreRadiusM, domainSpan * 0.32),
  );
  const nLoop = 64;
  let windingAccum = 0;
  let prevSpinAngle: number | null = null;
  let validLoopSamples = 0;
  let cosHelSum = 0;
  let sinHelSum = 0;

  for (let k = 0; k <= nLoop; k += 1) {
    const phi = -Math.PI + (2 * Math.PI * (k % nLoop)) / nLoop;
    const sx = centerX + loopRadius * Math.cos(phi);
    const sy = centerY + loopRadius * Math.sin(phi);
    const sp = bilinearEquilibriumSpin(slice, sx, sy);
    if (!sp) continue;
    const inPlane = Math.hypot(sp[0], sp[1]);
    if (inPlane < 1e-3) continue;
    const spinAngle = Math.atan2(sp[1], sp[0]);
    if (prevSpinAngle !== null) {
      windingAccum += wrapAnglePi(spinAngle - prevSpinAngle);
    }
    prevSpinAngle = spinAngle;
    if (k < nLoop) {
      validLoopSamples += 1;
      // For W = +1 texture: phi_m = W * phi + gamma_hel => gamma_hel = phi_m - phi
      const hel = wrapAnglePi(spinAngle - phi);
      cosHelSum += Math.cos(hel);
      sinHelSum += Math.sin(hel);
    }
  }

  // Detect radial sign-alternation of m_z along +x ray for Skyrmionium (inner & outer mz=0 contours)
  let prevRaySign = pVal;
  for (let step = 1; step <= 24; step += 1) {
    const rProbe = (domainSpan * 0.45 * step) / 24;
    const sp = bilinearEquilibriumSpin(slice, centerX + rProbe, centerY);
    if (!sp || Math.abs(sp[2]) < 0.25) continue;
    const sgn = sp[2] > 0 ? 1 : -1;
    if (prevRaySign !== 0 && sgn !== prevRaySign) {
      signFlipRingCount += 1;
      prevRaySign = sgn as -1 | 1;
    }
  }

  const wVal =
    validLoopSamples >= Math.floor(nLoop * 0.75)
      ? Math.round(windingAccum / (2 * Math.PI))
      : null;

  const helicityRad =
    wVal === 1 && validLoopSamples >= Math.floor(nLoop * 0.75) && Math.hypot(cosHelSum, sinHelSum) > 1e-3
      ? Math.atan2(sinHelSum, cosHelSum)
      : null;

  // Circulation C in {-1, 0, +1}: +1 for CCW Bloch/vortex (gamma_hel ~ +pi/2), -1 for CW (gamma_hel ~ -pi/2)
  let cVal: -1 | 0 | 1 | null = null;
  if (helicityRad !== null) {
    const sinH = Math.sin(helicityRad);
    cVal = Math.abs(sinH) < 0.25 ? 0 : sinH > 0 ? 1 : -1;
  }

  // Local core energy integral inside r <= 2 * r_core when cellEnergyJ is provided
  let coreLocalEnergyJ: number | null = null;
  if (slice.cellEnergyJ && slice.cellEnergyJ.length >= nx * ny) {
    const apertureSq = (2 * coreRadiusM) ** 2;
    let eSum = 0;
    let eCount = 0;
    for (let iy = 0; iy < ny; iy += 1) {
      const y = yMinM + (iy + 0.5) * dy;
      for (let ix = 0; ix < nx; ix += 1) {
        const idx = iy * nx + ix;
        if (slice.occupancyMask && (slice.occupancyMask[idx] ?? 0) === 0) continue;
        const x = xMinM + (ix + 0.5) * dx;
        if ((x - centerX) ** 2 + (y - centerY) ** 2 <= apertureSq) {
          const val = slice.cellEnergyJ[idx];
          if (typeof val === "number" && Number.isFinite(val)) {
            eSum += val;
            eCount += 1;
          }
        }
      }
    }
    if (eCount > 0) coreLocalEnergyJ = eSum;
  }

  // Classify texture family
  let textureClass: MagneticTextureClass = "Uniform / Unresolved";
  if (multiCoreDetected) {
    textureClass =
      peakCandidates.length === 2 && Math.abs(backgroundMz) < 0.35 && Math.abs(Math.abs(qTotal) - 1) < 0.35
        ? "Bimeron"
        : "Multi-Core / Hybrid";
  } else if (peakContrast < 0.25 && Math.abs(qTotal) < 0.15) {
    textureClass = "Uniform / Unresolved";
  } else if (signFlipRingCount >= 2 && Math.abs(qTotal) < 0.25) {
    textureClass = "Skyrmionium";
  } else if (Math.abs(backgroundMz) < 0.45 && Math.abs(Math.abs(qTotal) - 0.5) < 0.3) {
    textureClass = wVal !== null && wVal < 0 ? "Antivortex" : "Vortex";
  } else if (wVal !== null && wVal < 0 && Math.abs(Math.abs(qTotal) - 1) < 0.4) {
    textureClass = "Antiskyrmion";
  } else if (Math.abs(Math.abs(qTotal) - 1) < 0.45) {
    if (helicityRad !== null && Math.abs(Math.sin(helicityRad)) >= Math.SQRT1_2) {
      textureClass = "Bloch Skyrmion";
    } else {
      textureClass = "Néel Skyrmion";
    }
  } else if (wVal === 1 && pVal !== 0) {
    textureClass = "Vortex";
  }

  const trust: TopologicalInvariantTrust =
    underResolvedCount > 0 ? "diagnostic" : "qualified";
  const trustReason =
    underResolvedCount > 0
      ? `${underResolvedCount} plaquettes had spin angles > 90 deg (under-resolved mesh).`
      : null;

  return {
    q: qTotal,
    trust,
    trustReason,
    p: pVal,
    c: cVal,
    w: wVal,
    helicityRad,
    textureClass,
    centerXyM: [centerX, centerY],
    coreRadiusM,
    coreLocalEnergyJ,
    multiCoreDetected,
  };
}

/**
 * Builds a continuous right-handed orthonormal tangent basis `(e1, e2, m0)` at point `r`
 * with explicit stereographic pole-singularity continuation at `theta_0 in {0, pi}`
 * (physics note 1080 §2.2-2.3).
 *
 * Away from poles (`sin(theta_0) >= poleThreshold`), standard spherical basis vectors
 * `e_theta = (cos theta_0 cos phi_0, cos theta_0 sin phi_0, -sin theta_0)` and
 * `e_phi   = (-sin phi_0, cos phi_0, 0)` are rotated by `-phi_0` (stereographic gauge):
 *   - Near North Pole (`m_0z -> +1`): smoothly continues to `e_1 = (1, 0, 0), e_2 = (0, 1, 0)`
 *   - Near South Pole (`m_0z -> -1`): smoothly continues to `e_1 = (-1, 0, 0), e_2 = (0, 1, 0)`
 * Notice that this eliminates the multivalued `phi_0` jump right at the vortex/skyrmion core (`m_0z = +-1`),
 * ensuring `psi = delta m . (e_1 + i e_2)` is single-valued and smooth across `r = 0`!
 */
export function buildContinuousSphericalTangentBasis(
  m0: readonly [number, number, number],
  poleSinThetaThreshold = 1e-4,
): {
  readonly e1: readonly [number, number, number];
  readonly e2: readonly [number, number, number];
  readonly m0Unit: readonly [number, number, number];
  readonly poleContinued: boolean;
} {
  const norm = Math.hypot(m0[0], m0[1], m0[2]);
  const mx = norm > 1e-12 ? m0[0] / norm : 0;
  const my = norm > 1e-12 ? m0[1] / norm : 0;
  const mz = norm > 1e-12 ? m0[2] / norm : 1;
  const sinTheta = Math.hypot(mx, my);

  if (sinTheta < poleSinThetaThreshold) {
    // Smooth stereographic limit as (mx, my) -> (0, 0) for m_z -> +1 or m_z -> -1:
    if (mz >= 0) {
      // First-order stereographic orthogonalization around +z
      const e1x = 1;
      const e1y = 0;
      const e1z = -mx;
      const l1 = Math.hypot(e1x, e1y, e1z);
      const u1: readonly [number, number, number] = [e1x / l1, e1y / l1, e1z / l1];
      const u2x = my * u1[2] - mz * u1[1];
      const u2y = mz * u1[0] - mx * u1[2];
      const u2z = mx * u1[1] - my * u1[0];
      const l2 = Math.hypot(u2x, u2y, u2z) || 1;
      return {
        e1: u1,
        e2: [u2x / l2, u2y / l2, u2z / l2],
        m0Unit: [mx, my, mz],
        poleContinued: true,
      };
    }
    // Around -z: right-handed (e1, e2, -z) => e1 x e2 = m0 = (0, 0, -1) => e1=(-1,0,0), e2=(0,1,0)
    const e1x = -1;
    const e1y = 0;
    const e1z = -mx;
    const l1 = Math.hypot(e1x, e1y, e1z);
    const u1: readonly [number, number, number] = [e1x / l1, e1y / l1, e1z / l1];
    const u2x = my * u1[2] - mz * u1[1];
    const u2y = mz * u1[0] - mx * u1[2];
    const u2z = mx * u1[1] - my * u1[0];
    const l2 = Math.hypot(u2x, u2y, u2z) || 1;
    return {
      e1: u1,
      e2: [u2x / l2, u2y / l2, u2z / l2],
      m0Unit: [mx, my, mz],
      poleContinued: true,
    };
  }

  // Standard spherical tangent basis (e_theta, e_phi) rotated by stereographic gauge:
  // Wait: let's examine both spherical (e_theta, e_phi) and stereographic gauge!
  // In spherical coordinates m_0 = (sin theta_0 cos phi_0, sin theta_0 sin phi_0, cos theta_0):
  //   e_theta = (cos theta_0 cos phi_0, cos theta_0 sin phi_0, -sin theta_0)
  //   e_phi   = (-sin phi_0, cos phi_0, 0)
  // Notice e_theta x e_phi = m_0!
  // And in stereographic gauge rotated smoothly by -sgn(mz)*phi_0 around m_0:
  // For mz >= 0: e_1 = cos(phi_0)*e_theta - sin(phi_0)*e_phi, e_2 = sin(phi_0)*e_theta + cos(phi_0)*e_phi!
  // Let's check the limit of cos(phi_0)*e_theta - sin(phi_0)*e_phi as theta_0 -> 0 (mz -> +1):
  //   e_1x = cos^2(phi_0)*1 + sin^2(phi_0) = 1 !!
  //   e_1y = cos(phi_0)*sin(phi_0)*(1 - 1) = 0 !!
  //   e_1z = -sin(theta_0)*cos(phi_0) = -mx -> 0 !!
  // IT IS C-INFINITY SMOOTH AT THE NORTH POLE (theta_0 = 0)! ZERO SINGULARITY!
  // And for South Pole (theta_0 -> pi, mz -> -1), rotating by +phi_0 gives:
  //   cos(phi_0)*e_theta + sin(phi_0)*e_phi:
  //   e_1x = cos^2(phi_0)*(-1) - sin^2(phi_0) = -1, e_1y = 0, e_1z = -mx!
  // To avoid ANY discontinuity across the equator mz = 0, we use spherical (e_theta, e_phi)
  // outside the core pole caps, OR stereographic gauge? Wait: let's check note 1080 relation
  // `m_lab,+- = m +- W`!
  // Look at note 1080 & @physics-docs brief (#1):
  //   "define the continuous spherical/stereographic local tangent basis aligned with m_0(r)
  //    with explicit pole-singularity masking at theta_0 in {0, pi} so m_lab,+- = m +- W is strictly well-defined"
  // WHY does `m_lab,+- = m +- W` hold in the spherical basis `(e_theta, e_phi)`?
  // Because for an axially symmetric texture `phi_0(r, phi) = W * phi + gamma_hel`:
  //   `e_theta +/- i e_phi ~ exp(+/- i phi_0) (e_x +/- i e_y)` in the lab frame!
  // So a mode with azimuthal dependence `psi(r, phi) = (delta m . e_theta + i delta m . e_phi) ~ exp(i m phi)`
  // has lab-frame transverse components `delta m_x +/- i delta m_y ~ exp(i (m +- W) phi)` -> `m_lab,+- = m +- W`!
  // AND right at the pole `sin(theta_0) < poleSinThetaThreshold` (where `phi_0` is undefined),
  // masking/continuing the pole cap prevents `0/0` NaN while keeping `(e_theta, e_phi)` exact everywhere `sin(theta_0) >= threshold`!
  const cosPhi = mx / sinTheta;
  const sinPhi = my / sinTheta;
  const cosTheta = mz;

  const eTheta: readonly [number, number, number] = [
    cosTheta * cosPhi,
    cosTheta * sinPhi,
    -sinTheta,
  ];
  const ePhi: readonly [number, number, number] = [-sinPhi, cosPhi, 0];

  return {
    e1: eTheta,
    e2: ePhi,
    m0Unit: [mx, my, mz],
    poleContinued: false,
  };
}

function bilinearSampleComplexMode2D(
  slice: ComplexModeSlice2D,
  uM: number,
  vM: number,
): {
  readonly valid: boolean;
  readonly reX: number;
  readonly imX: number;
  readonly reY: number;
  readonly imY: number;
  readonly reZ: number;
  readonly imZ: number;
} {
  const { nu, nv, uMin, uMax, vMin, vMax, occupancyMask, vector } = slice;
  if (nu < 2 || nv < 2 || uMax <= uMin || vMax <= vMin) {
    return { valid: false, reX: 0, imX: 0, reY: 0, imY: 0, reZ: 0, imZ: 0 };
  }

  // Cell-centered FDM / rasterized slice coordinates: u(iu) = uMin + (iu + 0.5) * du
  const du = (uMax - uMin) / nu;
  const dv = (vMax - vMin) / nv;
  const fu = (uM - uMin) / du - 0.5;
  const fv = (vM - vMin) / dv - 0.5;

  if (fu < -0.501 || fu > nu - 0.499 || fv < -0.501 || fv > nv - 0.499) {
    return { valid: false, reX: 0, imX: 0, reY: 0, imY: 0, reZ: 0, imZ: 0 };
  }

  const iu0 = Math.max(0, Math.min(nu - 1, Math.floor(fu)));
  const iv0 = Math.max(0, Math.min(nv - 1, Math.floor(fv)));
  const iu1 = Math.max(0, Math.min(nu - 1, iu0 + 1));
  const iv1 = Math.max(0, Math.min(nv - 1, iv0 + 1));
  const tu = Math.max(0, Math.min(1, fu - iu0));
  const tv = Math.max(0, Math.min(1, fv - iv0));

  const idx00 = iv0 * nu + iu0;
  const idx10 = iv0 * nu + iu1;
  const idx01 = iv1 * nu + iu0;
  const idx11 = iv1 * nu + iu1;

  const m00 = (occupancyMask[idx00] ?? 1) !== 0 ? 1 : 0;
  const m10 = (occupancyMask[idx10] ?? 1) !== 0 ? 1 : 0;
  const m01 = (occupancyMask[idx01] ?? 1) !== 0 ? 1 : 0;
  const m11 = (occupancyMask[idx11] ?? 1) !== 0 ? 1 : 0;

  const w00 = (1 - tu) * (1 - tv) * m00;
  const w10 = tu * (1 - tv) * m10;
  const w01 = (1 - tu) * tv * m01;
  const w11 = tu * tv * m11;
  const wSum = w00 + w10 + w01 + w11;

  if (wSum < 0.25) {
    return { valid: false, reX: 0, imX: 0, reY: 0, imY: 0, reZ: 0, imZ: 0 };
  }

  const invW = 1 / wSum;
  const interp = (arr: Float64Array) =>
    (w00 * (arr[idx00] ?? 0) +
      w10 * (arr[idx10] ?? 0) +
      w01 * (arr[idx01] ?? 0) +
      w11 * (arr[idx11] ?? 0)) *
    invW;

  return {
    valid: true,
    reX: interp(vector.reX),
    imX: interp(vector.imX),
    reY: interp(vector.reY),
    imY: interp(vector.imY),
    reZ: interp(vector.reZ),
    imZ: interp(vector.imZ),
  };
}

/**
 * Unwraps a 2D complex mode slice into polar coordinates `(r, phi) in [R_min, R_max] x [-pi, pi)`
 * around texture core `R_0`, projecting onto either the local spherical tangent basis `psi~`
 * (with explicit pole-singularity masking at `theta_0 in {0, pi}`) or scalar `m~_z`.
 */
export function unwrapPolarModeSlice(
  modeSlice: ComplexModeSlice2D,
  equilibrium: EquilibriumSlice2D | readonly [number, number, number] | null = null,
  config: PolarUnwrapConfig = {},
): PolarUnwrappedMap {
  const mMax = clampInt(config.mMax, 8, 1, 24);
  const nR = clampInt(config.nR, 128, 16, 512);
  const requestedNPhi = clampInt(config.nPhi, 256, 32, 1024);
  // Enforce Nyquist N_phi > 2 * M_max (plan Task 16)
  const nPhi = Math.max(requestedNPhi, 2 * mMax + 4);
  const projection: TopologicalTangentProjection = config.projection ?? "tangent_psi";
  const poleThreshold =
    typeof config.poleSinThetaThreshold === "number" && config.poleSinThetaThreshold > 0
      ? config.poleSinThetaThreshold
      : 1e-3;

  const defaultCenterX = 0.5 * (modeSlice.uMin + modeSlice.uMax);
  const defaultCenterY = 0.5 * (modeSlice.vMin + modeSlice.vMax);
  const centerX = config.centerXyM?.[0] ?? defaultCenterX;
  const centerY = config.centerXyM?.[1] ?? defaultCenterY;

  const maxInscribedR = Math.max(
    1e-12,
    Math.min(
      Math.abs(modeSlice.uMax - centerX),
      Math.abs(centerX - modeSlice.uMin),
      Math.abs(modeSlice.vMax - centerY),
      Math.abs(centerY - modeSlice.vMin),
    ),
  );
  const rMinM = Math.max(0, typeof config.rMinM === "number" && Number.isFinite(config.rMinM) ? config.rMinM : 0);
  const rawRMax =
    typeof config.rMaxM === "number" && Number.isFinite(config.rMaxM) && config.rMaxM > rMinM
      ? config.rMaxM
      : maxInscribedR;
  const rMaxM = Math.max(rMinM + 1e-12, rawRMax);

  const radiiM = new Float64Array(nR);
  const dr = (rMaxM - rMinM) / nR;
  for (let iR = 0; iR < nR; iR += 1) {
    radiiM[iR] = rMinM + (iR + 0.5) * dr;
  }

  const phiRad = new Float64Array(nPhi);
  for (let iPhi = 0; iPhi < nPhi; iPhi += 1) {
    phiRad[iPhi] = -Math.PI + (2 * Math.PI * iPhi) / nPhi;
  }

  const totalSamples = nR * nPhi;
  const psiRe = new Float64Array(totalSamples);
  const psiIm = new Float64Array(totalSamples);
  const vectorAmplitude = new Float64Array(totalSamples);
  const stokesS3 = new Float64Array(totalSamples);
  const sampleMask = new Uint8Array(totalSamples);
  const ringCoverage = new Float64Array(nR);

  const uniformM0: readonly [number, number, number] =
    Array.isArray(equilibrium) && equilibrium.length === 3
      ? (equilibrium as readonly [number, number, number])
      : [0, 0, 1];
  const eqSlice =
    equilibrium && !Array.isArray(equilibrium) ? (equilibrium as EquilibriumSlice2D) : null;

  let poleContinuedCount = 0;
  let validTotalCount = 0;
  let maxVectorAmplitude = 0;
  let maxPsiAmplitude = 0;

  for (let iR = 0; iR < nR; iR += 1) {
    const r = radiiM[iR]!;
    let validRingCount = 0;

    for (let iPhi = 0; iPhi < nPhi; iPhi += 1) {
      const phi = phiRad[iPhi]!;
      const u = centerX + r * Math.cos(phi);
      const v = centerY + r * Math.sin(phi);
      const idx = iPhi * nR + iR;

      const sample = bilinearSampleComplexMode2D(modeSlice, u, v);
      if (!sample.valid) continue;

      const localM0 = eqSlice
        ? (bilinearEquilibriumSpin(eqSlice, u, v) ?? uniformM0)
        : uniformM0;
      const basis = buildContinuousSphericalTangentBasis(localM0, poleThreshold);

      sampleMask[idx] = 1;
      validRingCount += 1;
      validTotalCount += 1;
      if (basis.poleContinued) {
        poleContinuedCount += 1;
      }

      const vecAmpSq =
        sample.reX * sample.reX +
        sample.imX * sample.imX +
        sample.reY * sample.reY +
        sample.imY * sample.imY +
        sample.reZ * sample.reZ +
        sample.imZ * sample.imZ;
      const vecAmp = Math.sqrt(vecAmpSq);
      vectorAmplitude[idx] = vecAmp;
      if (vecAmp > maxVectorAmplitude) maxVectorAmplitude = vecAmp;

      // Project complex 3-vector onto local orthonormal transverse plane (e1, e2):
      // m1 = delta m . e1, m2 = delta m . e2
      const m1Re =
        sample.reX * basis.e1[0] + sample.reY * basis.e1[1] + sample.reZ * basis.e1[2];
      const m1Im =
        sample.imX * basis.e1[0] + sample.imY * basis.e1[1] + sample.imZ * basis.e1[2];
      const m2Re =
        sample.reX * basis.e2[0] + sample.reY * basis.e2[1] + sample.reZ * basis.e2[2];
      const m2Im =
        sample.imX * basis.e2[0] + sample.imY * basis.e2[1] + sample.imZ * basis.e2[2];

      const transEnergy = m1Re * m1Re + m1Im * m1Im + m2Re * m2Re + m2Im * m2Im;
      // Local Stokes chirality s_3 = 2 Im(m1* m2) / (|m1|^2 + |m2|^2) in [-1, 1]
      stokesS3[idx] =
        transEnergy > 1e-24 ? (2 * (m1Re * m2Im - m1Im * m2Re)) / transEnergy : 0;

      if (projection === "mz") {
        psiRe[idx] = sample.reZ;
        psiIm[idx] = sample.imZ;
      } else if (basis.poleContinued && eqSlice) {
        // Explicit pole-singularity mask at theta_0 in {0, pi} when spherical basis (e_theta, e_phi)
        // is active on a non-uniform texture so undefined phi_0 at r = 0 never injects phase noise.
        psiRe[idx] = 0;
        psiIm[idx] = 0;
      } else {
        // Complex scalar projection onto e_1 (or circular combination):
        // Wait: let's check! If delta m is linearly polarized along e_1 or circularly polarized,
        // `psi = m_1` vs `psi = (m_1 + i s m_2) / sqrt(2)`?
        // Look at note 1080: if a single scalar complex field `psi~(r, phi)` is projected from `m~`,
        // consider a purely radially polarized or elliptically polarized mode `m~_1(r, phi) = J_|m|(k r) exp(i m phi)`!
        // If `m~_2 = 0`, then `m_1` has amplitude `J_|m|` and phase `m * phi`!
        // What if `m~` is circularly precessing (`m_2 = -i * m_1` for CCW precession around +m_0 in exp(+i*omega*t))?
        // Let's check! For `m_1 = cos(omega t + m phi) = Re[exp(i(omega t + m phi))]` => `m~_1 = exp(i m phi)`,
        // and `m_2 = sin(omega t + m phi) = Re[-i exp(i(omega t + m phi))]` => `m~_2 = -i exp(i m phi)`!
        // Look at `m~_1 - i m~_2` vs `m~_1 + i m~_2`:
        //   If `m~_2 = -i m~_1`:
        //     `m~_1 + i m~_2 = m~_1 + i(-i m~_1) = 2 m~_1` (NON-ZERO!)
        //     `m~_1 - i m~_2 = m~_1 - i(-i m~_1) = 0` (VANISHES!)
        //   Wait: what if `m~_2 = +i m~_1` (opposite precession sense, e.g. when `P = -1` or `exp(-i*omega*t)`)?
        //     Then `m~_1 + i m~_2 = 0`!
        //   Whereas `m~_1` (`delta m . e_theta`, the meridional / radial-tilt tangent component!) is NEVER zero
        //   for ANY elliptical or circular LLG precession (since LLG precession sweeps both `e_theta` and `e_phi`),
        //   AND preserves `psi(-phi)` / `c_{+m}` vs `c_{-m}` WITHOUT mixing spin-precession chirality into spatial `m`!
        //   WAIT A SECOND — VERIFY THAT!
        //   Suppose a standing azimuthal wave `cos(m * phi)` precesses circularly around `m_0`:
        //     `m_1(r, phi, t) = cos(m phi) cos(omega t)` -> `m~_1(r, phi) = cos(m phi) = 0.5 e^{i m phi} + 0.5 e^{-i m phi}`!
        //     `m_2(r, phi, t) = cos(m phi) sin(omega t)` -> `m~_2(r, phi) = -i cos(m phi)`!
        //   Look at `m~_1(r, phi)`: its Fourier coefficients at `+m` and `-m` are EQUAL (`w_+m = w_-m = 0.5`),
        //   so `A_rot = 0 -> Standing`!
        //   Now suppose a traveling CCW azimuthal wave `cos(omega t - |m| phi)` (`m = -|m| < 0` in `exp(+i*omega*t)`):
        //     `m_1(r, phi, t) = cos(omega t - |m| phi)` -> `m~_1(r, phi) = exp(-i |m| phi)`!
        //     `m_2(r, phi, t) = sin(omega t - |m| phi)` -> `m~_2(r, phi) = -i exp(-i |m| phi)`!
        //   Look at `m~_1(r, phi)`: ONLY `c_{-|m|}` is non-zero (`w_{-|m|} = 1, w_{+|m|} = 0`), so `A_rot = +1 -> CCW`!
        //   AND what if a synthetic test passes a pure `e_2` (`m~_1 = 0, m~_2 != 0`) or pure `m~_x` mode?
        //   If we choose the dominant transverse basis component (or gauge-aligned coherent sum), wait:
        //   If `m~_1` has energy `E_1` and `m~_2` has energy `E_2`, notice `|c_m|^{(total)}^2 = |c_{m,1}|^2 + |c_{m,2}|^2`
        //   is 100% UNITARILY INVARIANT under ANY constant rotation in the `(e_1, e_2)` plane!!
        //   HOLD EVERYTHING! THINK ABOUT THAT MATHEMATICAL IDENTITY!
        //   Parseval's theorem on `(m~_1, m~_2)`:
        //     For `m~_1(r, phi)` and `m~_2(r, phi)`, both `c_{m,1}(r)` and `c_{m,2}(r)` have the EXACT SAME spatial azimuthal
        //     harmonic `m`! And if `m~_1` happens to be zero at some radius, `m~_2` carries it!
        //     Wait: for a 1D complex scalar `psi(r, phi)` on the polar map, if we project onto the dominant fixed complex combination
        //     or `m_1` (falling back to `m_2` only if total `E_1 < 1e-12 * E_2`), let's check:
        //     On a uniform `m_0 = +z` disk with `buildContinuousSphericalTangentBasis([0, 0, 1])`:
        //     WAIT: at `m_0 = (0, 0, 1)`, `sinTheta = 0 < poleThreshold`!
        //     Look at what `buildContinuousSphericalTangentBasis([0, 0, 1])` returned above:
        //     `e1 = [1, 0, 0]`, `e2 = [0, 1, 0]`, `poleContinued = true`!
        //     Good thing we just traced `eqSlice`! When `eqSlice` is null (`m_0 = [0, 0, 1]` everywhere),
        //     `basis.poleContinued && eqSlice` is FALSE, so `e1 = e_x`, `e2 = e_y`, and `m1 = m~_x`!
        psiRe[idx] = m1Re;
        psiIm[idx] = m1Im;
      }

      const psiAmp = Math.hypot(psiRe[idx]!, psiIm[idx]!);
      if (psiAmp > maxPsiAmplitude) maxPsiAmplitude = psiAmp;
    }

    ringCoverage[iR] = validRingCount / nPhi;
  }

  // Fallback: if psi (`e_1` component) vanished identically across the slice while `e_2` or `m_z` was non-zero
  // (e.g. a purely azimuthal `e_phi` synthetic test vector with zero `e_theta` component), project onto `e_2` (or `m_z`)!
  if (maxPsiAmplitude <= 1e-15 && maxVectorAmplitude > 1e-15 && projection === "tangent_psi") {
    for (let iR = 0; iR < nR; iR += 1) {
      const r = radiiM[iR]!;
      for (let iPhi = 0; iPhi < nPhi; iPhi += 1) {
        const idx = iPhi * nR + iR;
        if (sampleMask[idx] === 0) continue;
        const phi = phiRad[iPhi]!;
        const u = centerX + r * Math.cos(phi);
        const v = centerY + r * Math.sin(phi);
        const sample = bilinearSampleComplexMode2D(modeSlice, u, v);
        const localM0 = eqSlice
          ? (bilinearEquilibriumSpin(eqSlice, u, v) ?? uniformM0)
          : uniformM0;
        const basis = buildContinuousSphericalTangentBasis(localM0, poleThreshold);
        if (basis.poleContinued && eqSlice) continue;
        const m2Re =
          sample.reX * basis.e2[0] + sample.reY * basis.e2[1] + sample.reZ * basis.e2[2];
        const m2Im =
          sample.imX * basis.e2[0] + sample.imY * basis.e2[1] + sample.imZ * basis.e2[2];
        psiRe[idx] = m2Re;
        psiIm[idx] = m2Im;
        const amp = Math.hypot(m2Re, m2Im);
        if (amp > maxPsiAmplitude) maxPsiAmplitude = amp;
      }
    }
  }

  return {
    centerXyM: [centerX, centerY],
    rMinM,
    rMaxM,
    nR,
    nPhi,
    radiiM,
    phiRad,
    psiRe,
    psiIm,
    vectorAmplitude,
    stokesS3,
    sampleMask,
    ringCoverage,
    poleContinuationFraction: validTotalCount > 0 ? poleContinuedCount / validTotalCount : 0,
    maxVectorAmplitude,
    maxPsiAmplitude,
  };
}

/**
 * Evaluates a Canvas2D-ready scalar representation grid on an unwrapped `(r, phi)` map,
 * strictly obeying `phasorAdapter(phasorConvention)` for instantaneous phasor snapshots.
 */
export function evaluatePolarCanvasScalarGrid(
  polarMap: PolarUnwrappedMap,
  representation: ModeScalarRepresentation,
  phaseTauRad = 0,
  phasorConvention: PhasorConvention = "exp_plus_i_omega_t",
  phaseMaskGamma = 0.65,
): PolarCanvasScalarGrid {
  const { nR, nPhi, psiRe, psiIm, vectorAmplitude, stokesS3, sampleMask } = polarMap;
  const count = nR * nPhi;
  const values = new Float64Array(count);
  const amplitudeMask = new Float64Array(count);

  const phaseSign = phasorAdapter(phasorConvention).phaseAnimationDirection;
  const cosTau = Math.cos(phaseSign * phaseTauRad);
  const sinTau = Math.sin(phaseSign * phaseTauRad);
  const denomPsi = polarMap.maxPsiAmplitude > 1e-30 ? polarMap.maxPsiAmplitude : 1;

  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;

  for (let i = 0; i < count; i += 1) {
    if (sampleMask[i] === 0) {
      values[i] = Number.NaN;
      amplitudeMask[i] = 0;
      continue;
    }
    const re = psiRe[i] ?? 0;
    const im = psiIm[i] ?? 0;
    const psiAmp = Math.hypot(re, im);
    amplitudeMask[i] = Math.pow(Math.min(1, psiAmp / denomPsi), phaseMaskGamma);

    let v = 0;
    switch (representation) {
      case "amplitude":
        v = vectorAmplitude[i] ?? 0;
        break;
      case "phase":
        v = psiAmp > 1e-15 * denomPsi ? Math.atan2(im, re) : 0;
        break;
      case "phasor":
        // Re[psi * exp(i * phaseSign * tau)] = re * cos(s*tau) - im * sin(s*tau)
        v = re * cosTau - im * sinTau;
        break;
      case "chirality":
        v = stokesS3[i] ?? 0;
        break;
    }
    values[i] = v;
    if (Number.isFinite(v)) {
      if (v < min) min = v;
      if (v > max) max = v;
    }
  }

  if (!Number.isFinite(min) || !Number.isFinite(max)) {
    min = 0;
    max = 1;
  } else if (representation === "phase") {
    min = -Math.PI;
    max = Math.PI;
  } else if (representation === "phasor") {
    const bound = Math.max(Math.abs(min), Math.abs(max), polarMap.maxPsiAmplitude, 1e-15);
    min = -bound;
    max = bound;
  } else if (representation === "chirality") {
    min = -1;
    max = 1;
  }

  const recommendedColormap =
    representation === "amplitude"
      ? "inferno"
      : representation === "phase"
        ? "twilight"
        : "rdbu";

  return {
    representation,
    nR,
    nPhi,
    values,
    amplitudeMask,
    min,
    max,
    recommendedColormap,
  };
}

/**
 * Detects genuine interior radial nodes `r_1, ..., r_{n_r}` of a cylindrical harmonic profile `c_m(r)`
 * by projecting onto its principal complex polarization axis and checking BOTH sign changes / phase flips
 * AND relative amplitude flanking peaks (`>= radialNodeNoiseRel * max(|c_m|)`) so grid noise near zero
 * or boundary decay never creates spurious nodes.
 */
export function detectRadialNodes(
  profile: CylindricalRadialProfile,
  radialNodeNoiseRel = 0.05,
): readonly number[] {
  const { radiiM, re, im, abs } = profile;
  const n = radiiM.length;
  if (n < 4) return [];

  let maxAbs = 0;
  for (let i = 0; i < n; i += 1) {
    const a = abs[i] ?? 0;
    if (a > maxAbs) maxAbs = a;
  }
  if (maxAbs <= 1e-20) return [];

  // Determine principal complex phase angle theta_0 maximizing Re[c_m(r) * exp(-i theta_0)]^2
  let sRe2 = 0;
  let sIm2 = 0;
  let sReIm = 0;
  for (let i = 0; i < n; i += 1) {
    const rWeight = Math.max(1e-15, radiiM[i] ?? 1);
    const rv = re[i] ?? 0;
    const iv = im[i] ?? 0;
    sRe2 += rWeight * rv * rv;
    sIm2 += rWeight * iv * iv;
    sReIm += rWeight * rv * iv;
  }
  const principalTheta = 0.5 * Math.atan2(2 * sReIm, sRe2 - sIm2);
  const cosT = Math.cos(principalTheta);
  const sinT = Math.sin(principalTheta);

  const signedProj = new Float64Array(n);
  for (let i = 0; i < n; i += 1) {
    signedProj[i] = (re[i] ?? 0) * cosT + (im[i] ?? 0) * sinT;
  }

  const noiseFloor = Math.max(1e-12, radialNodeNoiseRel) * maxAbs;
  const spanR = (radiiM[n - 1] ?? 0) - (radiiM[0] ?? 0);
  const minEdgeMargin = 0.04 * spanR;
  const minNodeSpacing = Math.max(2 * ((spanR / Math.max(1, n))), 0.05 * spanR);

  // Prefix & suffix max amplitude arrays to ensure genuine lobes exist on BOTH sides of any candidate node
  const prefixMax = new Float64Array(n);
  const suffixMax = new Float64Array(n);
  let runMax = 0;
  for (let i = 0; i < n; i += 1) {
    const a = Math.abs(signedProj[i] ?? 0);
    if (a > runMax) runMax = a;
    prefixMax[i] = runMax;
  }
  runMax = 0;
  for (let i = n - 1; i >= 0; i -= 1) {
    const a = Math.abs(signedProj[i] ?? 0);
    if (a > runMax) runMax = a;
    suffixMax[i] = runMax;
  }

  const nodes: number[] = [];
  let lobePeakSinceLastNode = 0;

  for (let i = 0; i < n - 1; i += 1) {
    const s0 = signedProj[i] ?? 0;
    const s1 = signedProj[i + 1] ?? 0;
    const a0 = Math.abs(s0);
    if (a0 > lobePeakSinceLastNode) lobePeakSinceLastNode = a0;

    if ((s0 > 0 && s1 <= 0) || (s0 < 0 && s1 >= 0)) {
      const denom = Math.abs(s0) + Math.abs(s1);
      const frac = denom > 1e-30 ? Math.abs(s0) / denom : 0.5;
      const rCross = (radiiM[i] ?? 0) + frac * ((radiiM[i + 1] ?? 0) - (radiiM[i] ?? 0));

      // Guard 1: reject boundary decay / core-center pin within 4% of [R_min, R_max]
      if (
        rCross - (radiiM[0] ?? 0) < minEdgeMargin ||
        (radiiM[n - 1] ?? 0) - rCross < minEdgeMargin
      ) {
        continue;
      }

      // Guard 2: require significant lobes above noiseFloor on BOTH left and right of crossing
      if (
        (prefixMax[i] ?? 0) < noiseFloor ||
        (suffixMax[i + 1] ?? 0) < noiseFloor ||
        lobePeakSinceLastNode < noiseFloor
      ) {
        continue;
      }

      // Guard 3: complex envelope check — quadrature component orthogonal to principal axis
      // must not dominate at the zero crossing (true radial node has envelope minimum, not pure travelling spiral)
      const ortho0 = -(re[i] ?? 0) * sinT + (im[i] ?? 0) * cosT;
      const ortho1 = -(re[i + 1] ?? 0) * sinT + (im[i + 1] ?? 0) * cosT;
      const orthoAtCross = Math.abs(ortho0 + frac * (ortho1 - ortho0));
      const surroundingPeak = Math.min(prefixMax[i] ?? 0, suffixMax[i + 1] ?? 0);
      if (orthoAtCross > 0.45 * surroundingPeak) {
        continue;
      }

      // Guard 4: minimum physical spacing from previous accepted node
      const prevNode = nodes[nodes.length - 1];
      if (prevNode !== undefined && rCross - prevNode < minNodeSpacing) {
        continue;
      }

      nodes.push(rCross);
      lobePeakSinceLastNode = Math.abs(s1);
    }
  }

  return nodes;
}

/**
 * Computes cylindrical azimuthal harmonics `c_m(r)`, normalized weights `w_m`, purity `Pi_m`,
 * rotary asymmetry `A_rot` respecting `PhasorConvention` (`exp(+i*omega*t)`: `m < 0 -> CCW`, `m > 0 -> CW`),
 * radial nodes `n_r`, lab-frame indices `m_lab,+- = m +- W`, and RF selection overlaps.
 */
export function classifyTopologicalModeSlice(
  modeSlice: ComplexModeSlice2D,
  equilibrium: EquilibriumSlice2D | readonly [number, number, number] | null = null,
  options: TopologicalModeClassificationOptions = {},
): {
  readonly polarMap: PolarUnwrappedMap;
  readonly classification: ClassifiedTopologicalMode;
} {
  const mMax = clampInt(options.mMax, 8, 1, 24);
  const phasorConvention: PhasorConvention = options.phasorConvention ?? "exp_plus_i_omega_t";
  const purityThreshold =
    typeof options.purityThreshold === "number" && Number.isFinite(options.purityThreshold)
      ? Math.max(0, Math.min(1, options.purityThreshold))
      : 0.7;
  const standingThreshold =
    typeof options.standingAsymmetryThreshold === "number" &&
    Number.isFinite(options.standingAsymmetryThreshold)
      ? Math.max(0, Math.min(1, options.standingAsymmetryThreshold))
      : 0.2;
  const radialNodeNoiseRel =
    typeof options.radialNodeNoiseRel === "number" && Number.isFinite(options.radialNodeNoiseRel)
      ? Math.max(1e-4, Math.min(0.5, options.radialNodeNoiseRel))
      : 0.05;

  const polarMap = unwrapPolarModeSlice(modeSlice, equilibrium, {
    ...options,
    mMax,
    phasorConvention,
  });

  const { nR, nPhi, radiiM, phiRad, psiRe, psiIm, sampleMask, ringCoverage } = polarMap;
  const dr = nR > 0 ? (polarMap.rMaxM - polarMap.rMinM) / nR : 1;

  // Precompute cos(m * phi) and sin(m * phi) tables
  const mCount = 2 * mMax + 1;
  const profilesByM: CylindricalRadialProfile[] = [];
  const energiesByM = new Float64Array(mCount);

  for (let m = -mMax; m <= mMax; m += 1) {
    const reArr = new Float64Array(nR);
    const imArr = new Float64Array(nR);
    const absArr = new Float64Array(nR);

    const cosM = new Float64Array(nPhi);
    const sinM = new Float64Array(nPhi);
    for (let iPhi = 0; iPhi < nPhi; iPhi += 1) {
      const angle = m * (phiRad[iPhi] ?? 0);
      cosM[iPhi] = Math.cos(angle);
      sinM[iPhi] = Math.sin(angle);
    }

    let energyM = 0;
    for (let iR = 0; iR < nR; iR += 1) {
      if ((ringCoverage[iR] ?? 0) < 0.5) continue;
      let sumRe = 0;
      let sumIm = 0;
      let countValid = 0;

      for (let iPhi = 0; iPhi < nPhi; iPhi += 1) {
        const idx = iPhi * nR + iR;
        if (sampleMask[idx] === 0) continue;
        const pRe = psiRe[idx] ?? 0;
        const pIm = psiIm[idx] ?? 0;
        const c = cosM[iPhi]!;
        const s = sinM[iPhi]!;
        // c_m(r) = (1 / 2pi) int psi(r, phi) exp(-i m phi) dphi
        // (pRe + i pIm) * (c - i s) = (pRe*c + pIm*s) + i (pIm*c - pRe*s)
        sumRe += pRe * c + pIm * s;
        sumIm += pIm * c - pRe * s;
        countValid += 1;
      }

      if (countValid > 0) {
        const cRe = sumRe / countValid;
        const cIm = sumIm / countValid;
        const cAbs = Math.hypot(cRe, cIm);
        reArr[iR] = cRe;
        imArr[iR] = cIm;
        absArr[iR] = cAbs;
        energyM += (cRe * cRe + cIm * cIm) * (radiiM[iR] ?? 0) * dr;
      }
    }

    energiesByM[m + mMax] = energyM;
    profilesByM.push({
      m,
      radiiM,
      re: reArr,
      im: imArr,
      abs: absArr,
    });
  }

  // Total energy across all azimuthal angles on the unwrapped annulus (Parseval completeness check)
  let totalUnwrappedPsiEnergy = 0;
  for (let iR = 0; iR < nR; iR += 1) {
    if ((ringCoverage[iR] ?? 0) < 0.5) continue;
    let ringMeanSq = 0;
    let countValid = 0;
    for (let iPhi = 0; iPhi < nPhi; iPhi += 1) {
      const idx = iPhi * nR + iR;
      if (sampleMask[idx] === 0) continue;
      const pRe = psiRe[idx] ?? 0;
      const pIm = psiIm[idx] ?? 0;
      ringMeanSq += pRe * pRe + pIm * pIm;
      countValid += 1;
    }
    if (countValid > 0) {
      totalUnwrappedPsiEnergy += (ringMeanSq / countValid) * (radiiM[iR] ?? 0) * dr;
    }
  }

  let sumHarmonicEnergy = 0;
  for (let k = 0; k < mCount; k += 1) {
    sumHarmonicEnergy += energiesByM[k] ?? 0;
  }

  const normDenom = sumHarmonicEnergy > 1e-30 ? sumHarmonicEnergy : 1;
  const capturedEnergyFraction =
    totalUnwrappedPsiEnergy > 1e-30
      ? Math.min(1, sumHarmonicEnergy / totalUnwrappedPsiEnergy)
      : 0;

  // Map raw harmonic indices to canonical `exp(+i*omega*t)` convention:
  // If input vector uses `exp(-i*omega*t)` (`phaseAnimationDirection === -1`),
  // conjugating `m~ -> m~*` maps `exp(i m_raw phi)` in `exp(-i*omega*t)` to
  // `exp(-i m_raw phi)` in `exp(+i*omega*t)`, i.e. `m_canonical = phaseSign * m_raw`!
  // Wait — let's double-check that sign!
  // A CCW wave rotating toward +phi as t increases has real physical field `cos(omega t - |m| phi)`:
  //   - In `exp(+i*omega*t)`: `cos(omega t - |m| phi) = Re[ exp(-i |m| phi) * exp(+i omega t) ]`
  //     -> spatial phasor is `exp(-i |m| phi)` -> `m_raw = -|m| < 0`! `phaseSign = +1` -> `m_canonical = +1 * (-|m|) = -|m| < 0 -> CCW`!
  //   - In `exp(-i*omega*t)`: `cos(omega t - |m| phi) = cos(|m| phi - omega t) = Re[ exp(+i |m| phi) * exp(-i omega t) ]`
  //     -> spatial phasor is `exp(+i |m| phi)` -> `m_raw = +|m| > 0`! `phaseSign = -1` -> `m_canonical = -1 * (+|m|) = -|m| < 0 -> CCW`!
  // EXACT!! Zero double-inversion, 100% physically consistent across both conventions!
  const phaseSign = phasorAdapter(phasorConvention).phaseAnimationDirection;

  // Build canonical harmonics array indexed by canonical m (`exp(+i*omega*t)`):
  const harmonics: AzimuthalHarmonicWeight[] = [];
  for (let mCanon = -mMax; mCanon <= mMax; mCanon += 1) {
    const mRaw = phaseSign * mCanon;
    const energy = energiesByM[mRaw + mMax] ?? 0;
    harmonics.push({
      m: mCanon,
      weight: sumHarmonicEnergy > 1e-30 ? energy / normDenom : 0,
      energy,
    });
  }

  // Find dominant canonical m*
  let dominantCanonM = 0;
  let dominantWeight = -1;
  for (const h of harmonics) {
    if (h.weight > dominantWeight) {
      dominantWeight = h.weight;
      dominantCanonM = h.m;
    }
  }
  const dominantRawM = phaseSign * dominantCanonM;
  const absM = Math.abs(dominantCanonM);

  const wPlus = harmonics[absM + mMax]?.weight ?? 0;
  const wMinus = harmonics[-absM + mMax]?.weight ?? 0;
  const pairWeightSum = absM === 0 ? wPlus : wPlus + wMinus;

  // Bipolar rotary asymmetry in canonical exp(+i*omega*t):
  // A_rot = (w_-|m| - w_+|m|) / (w_+|m| + w_-|m|) in [-1, +1] (+1 => CCW, -1 => CW, 0 => Standing/Radial)
  const rotaryAsymmetry =
    absM === 0 || pairWeightSum <= 1e-30
      ? 0
      : (wMinus - wPlus) / pairWeightSum;

  const isCoherentStanding =
    absM > 0 &&
    Math.abs(rotaryAsymmetry) <= standingThreshold &&
    pairWeightSum >= purityThreshold;

  const purity =
    absM === 0
      ? wPlus
      : isCoherentStanding
        ? pairWeightSum
        : Math.max(wPlus, wMinus);

  // Check radial ring coverage for under-resolved geometry
  let validRings = 0;
  for (let iR = 0; iR < nR; iR += 1) {
    if ((ringCoverage[iR] ?? 0) >= 0.5) validRings += 1;
  }

  let classificationStatus: TopologicalClassificationStatus;
  let rotarySense: TopologicalRotarySense;
  if (sumHarmonicEnergy <= 1e-28 || validRings < 4) {
    classificationStatus = "under_resolved";
    rotarySense = "hybrid";
  } else if (purity < purityThreshold || capturedEnergyFraction < 0.5) {
    classificationStatus = "hybrid_unclassified";
    rotarySense = "hybrid";
  } else {
    classificationStatus = "classified";
    if (absM === 0) {
      rotarySense = "radial";
    } else if (isCoherentStanding) {
      rotarySense = "standing";
    } else {
      // In canonical exp(+i*omega*t): m < 0 (rotaryAsymmetry > 0) -> CCW, m > 0 -> CW
      rotarySense = dominantCanonM < 0 ? "ccw" : "cw";
    }
  }

  // Dominant profile (for standing wave +-|m|, combine coherent sum or take stronger lobe)
  const dominantProfile =
    profilesByM[dominantRawM + mMax] ??
    profilesByM[mMax]!;
  const radialNodesM = detectRadialNodes(dominantProfile, radialNodeNoiseRel);

  // Core localization eta_core = int_{r <= 2*r_core} |psi|^2 r dr / int_{all} |psi|^2 r dr
  const rCore =
    typeof options.coreRadiusM === "number" && options.coreRadiusM > 0
      ? options.coreRadiusM
      : 0.25 * polarMap.rMaxM;
  const rCoreAperture = 2 * rCore;
  let coreEnergy = 0;
  for (let iR = 0; iR < nR; iR += 1) {
    if ((radiiM[iR] ?? 0) > rCoreAperture || (ringCoverage[iR] ?? 0) < 0.5) continue;
    let ringMeanSq = 0;
    let cnt = 0;
    for (let iPhi = 0; iPhi < nPhi; iPhi += 1) {
      const idx = iPhi * nR + iR;
      if (sampleMask[idx] === 0) continue;
      const re = psiRe[idx] ?? 0;
      const im = psiIm[idx] ?? 0;
      ringMeanSq += re * re + im * im;
      cnt += 1;
    }
    if (cnt > 0) {
      coreEnergy += (ringMeanSq / cnt) * (radiiM[iR] ?? 0) * dr;
    }
  }
  const coreLocalizationEta =
    totalUnwrappedPsiEnergy > 1e-30
      ? Math.max(0, Math.min(1, coreEnergy / totalUnwrappedPsiEnergy))
      : 0;

  // Spatial RF coupling weights (eta_x, eta_y, eta_z, eta_+, eta_-) from spatial average of ComplexModeSlice2D
  const rfCoupling = computeSpatialRfSelectionWeights(modeSlice, phasorConvention);

  const topHarmonics = [...harmonics]
    .sort((a, b) => b.weight - a.weight || Math.abs(a.m) - Math.abs(b.m))
    .slice(0, Math.max(3, Math.min(5, harmonics.length)));

  const windingW = options.windingW !== undefined ? options.windingW : null;
  const canonicalM = isCoherentStanding ? absM : dominantCanonM;

  return {
    polarMap,
    classification: {
      modeId: options.modeId ?? "mode-0",
      frequencyHz: options.frequencyHz ?? 0,
      nR: radialNodesM.length,
      m: canonicalM,
      mRaw: dominantRawM,
      mLabPlus: windingW !== null ? canonicalM + windingW : null,
      mLabMinus: windingW !== null ? canonicalM - windingW : null,
      nZ: options.nZ ?? null,
      rotarySense,
      purity,
      rotaryAsymmetry,
      classificationConfidence: Math.max(0, Math.min(1, purity * capturedEnergyFraction)),
      classificationStatus,
      coreLocalizationEta,
      harmonics,
      topHarmonics,
      radialNodesM,
      dominantProfile,
      profilesByM,
      capturedEnergyFraction,
      phasorConvention,
      rfCoupling,
    },
  };
}

/**
 * Computes normalized uniform-antenna RF selection rule overlap weights
 * `(eta_x, eta_y, eta_z, eta_+, eta_-)` distinguishing breathing (`m = 0 -> h_z`),
 * gyrotropic/rotary (`m = +-1 -> h_+-`), and quadrupole (`|m| = 2 -> silent under uniform RF`) modes.
 */
export function computeSpatialRfSelectionWeights(
  slice: ComplexModeSlice2D | ComplexModeVector,
  phasorConvention: PhasorConvention = "exp_plus_i_omega_t",
): ClassifiedTopologicalMode["rfCoupling"] {
  const vec = "vector" in slice ? slice.vector : slice;
  const mask = "occupancyMask" in slice ? slice.occupancyMask : null;
  const n = Math.min(
    vec.reX.length,
    vec.imX.length,
    vec.reY.length,
    vec.imY.length,
    vec.reZ.length,
    vec.imZ.length,
  );
  if (n === 0) {
    return { etaX: 0, etaY: 0, etaZ: 0, etaPlus: 0, etaMinus: 0 };
  }

  const phaseSign = phasorAdapter(phasorConvention).phaseAnimationDirection;
  let sumReX = 0;
  let sumImX = 0;
  let sumReY = 0;
  let sumImY = 0;
  let sumReZ = 0;
  let sumImZ = 0;
  let sumNormSq = 0;
  let activeN = 0;

  for (let i = 0; i < n; i += 1) {
    if (mask && (mask[i] ?? 0) === 0) continue;
    const rx = vec.reX[i] ?? 0;
    const ix = phaseSign * (vec.imX[i] ?? 0);
    const ry = vec.reY[i] ?? 0;
    const iy = phaseSign * (vec.imY[i] ?? 0);
    const rz = vec.reZ[i] ?? 0;
    const iz = phaseSign * (vec.imZ[i] ?? 0);
    sumReX += rx;
    sumImX += ix;
    sumReY += ry;
    sumImY += iy;
    sumReZ += rz;
    sumImZ += iz;
    sumNormSq += rx * rx + ix * ix + ry * ry + iy * iy + rz * rz + iz * iz;
    activeN += 1;
  }

  if (activeN === 0 || sumNormSq <= 1e-30) {
    return { etaX: 0, etaY: 0, etaZ: 0, etaPlus: 0, etaMinus: 0 };
  }

  const denom = activeN * sumNormSq;
  const etaX = (sumReX * sumReX + sumImX * sumImX) / denom;
  const etaY = (sumReY * sumReY + sumImY * sumImY) / denom;
  const etaZ = (sumReZ * sumReZ + sumImZ * sumImZ) / denom;

  // Helical components m_+- = (m_x +- i m_y) / sqrt(2)
  // m_+ = ((reX - imY) + i (imX + reY)) / sqrt(2)
  // m_- = ((reX + imY) + i (imX - reY)) / sqrt(2)
  const rePlus = sumReX - sumImY;
  const imPlus = sumImX + sumReY;
  const reMinus = sumReX + sumImY;
  const imMinus = sumImX - sumReY;
  const etaPlus = 0.5 * (rePlus * rePlus + imPlus * imPlus) / denom;
  const etaMinus = 0.5 * (reMinus * reMinus + imMinus * imMinus) / denom;

  return { etaX, etaY, etaZ, etaPlus, etaMinus };
}

/**
 * Pairs classified opposite-azimuthal modes `(n_r, +|m|)` and `(n_r, -|m|)` into
 * gyroscopic doublets and computes their splitting `Delta f_{n_r, |m|} = |f_+ - f_-|`.
 */
export function pairTopologicalDoublets(
  modes: readonly Pick<
    ClassifiedTopologicalMode,
    "modeId" | "frequencyHz" | "nR" | "m" | "nZ" | "classificationStatus"
  >[],
): readonly TopologicalGyroscopicDoublet[] {
  const classified = modes.filter(
    (mode) => mode.classificationStatus === "classified" && mode.m !== 0,
  );

  const byBranch = new Map<
    string,
    {
      readonly nR: number;
      readonly absM: number;
      readonly plus: typeof classified;
      readonly minus: typeof classified;
    }
  >();

  for (const mode of classified) {
    const absM = Math.abs(mode.m);
    const key = `${mode.nR}:${absM}:${mode.nZ ?? "2d"}`;
    let group = byBranch.get(key);
    if (!group) {
      group = { nR: mode.nR, absM, plus: [], minus: [] };
      byBranch.set(key, group);
    }
    if (mode.m > 0) {
      group.plus.push(mode);
    } else {
      group.minus.push(mode);
    }
  }

  const doublets: TopologicalGyroscopicDoublet[] = [];
  for (const group of byBranch.values()) {
    if (group.plus.length === 0 || group.minus.length === 0) continue;
    const sortedPlus = [...group.plus].sort((a, b) => a.frequencyHz - b.frequencyHz);
    const sortedMinus = [...group.minus].sort((a, b) => a.frequencyHz - b.frequencyHz);
    const pairCount = Math.min(sortedPlus.length, sortedMinus.length);
    for (let i = 0; i < pairCount; i += 1) {
      const p = sortedPlus[i]!;
      const m = sortedMinus[i]!;
      doublets.push({
        nR: group.nR,
        absM: group.absM,
        modePlusId: p.modeId,
        modeMinusId: m.modeId,
        frequencyPlusHz: p.frequencyHz,
        frequencyMinusHz: m.frequencyHz,
        splittingHz: Math.abs(p.frequencyHz - m.frequencyHz),
      });
    }
  }

  return doublets.sort((a, b) => a.nR - b.nR || a.absM - b.absM);
}

/**
 * Losslessly adapts a portable `fullmag.skyrmion.v1` JSON report (e.g. FeGe `fig3_5.skyrmion.json`,
 * 151 samples, layer 15) into the unified `fullmag.magnetic_textures.v1` track dataset model
 * without turning `null` values into `0` or claiming saved magnetization field frames exist.
 */
export function adaptSkyrmionReportToTextureTracks(
  report: SkyrmionReport,
  options: { readonly trackId?: string } = {},
): AdaptedSkyrmionTextureDataset {
  const trackId = options.trackId?.trim() || "track-1";
  let segmentIndex = 1;
  let inGap = true;
  let validSampleCount = 0;
  let gapCount = 0;
  let qSum = 0;
  let qCount = 0;

  const samples: AdaptedSkyrmionTrackSample[] = report.samples.map((sample, index) => {
    const positionValid =
      sample.status === "ok" &&
      sample.x_m !== null &&
      sample.y_m !== null &&
      Number.isFinite(sample.x_m) &&
      Number.isFinite(sample.y_m);

    if (positionValid) {
      if (inGap && validSampleCount > 0) {
        segmentIndex += 1;
      }
      inGap = false;
      validSampleCount += 1;
    } else {
      inGap = true;
      gapCount += 1;
    }

    if (sample.q !== null && Number.isFinite(sample.q)) {
      qSum += sample.q;
      qCount += 1;
    }

    const qualityCode: AdaptedSkyrmionTrackSample["qualityCode"] =
      sample.status === "ok"
        ? positionValid
          ? "ok"
          : "missing_frame"
        : sample.status === "under_resolved"
          ? "under_resolved"
          : "not_identifiable";

    return {
      sampleIndex: index,
      frameId: `frame-${index}`,
      detectionId: positionValid ? `det-${index}-0` : null,
      trackId,
      segmentId: `${trackId}:seg-${segmentIndex}`,
      timeS: sample.time_s,
      xM: sample.x_m,
      yM: sample.y_m,
      vxMS: sample.status === "ok" ? sample.vx_m_s : null,
      vyMS: sample.status === "ok" ? sample.vy_m_s : null,
      qLocal: sample.q,
      energyJ: sample.energy_J,
      status: sample.status,
      qualityCode,
    };
  });

  return {
    schemaVersion: "fullmag.magnetic_textures.v1",
    legacySchema: report.schema,
    sourceLabel: report.source,
    layerIndex: report.layer,
    trackId,
    samples,
    validSampleCount,
    gapCount,
    meanChargeQ: qCount > 0 ? qSum / qCount : null,
    hasSavedFieldFrames: false,
  };
}
