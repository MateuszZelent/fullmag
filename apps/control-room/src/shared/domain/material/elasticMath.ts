import type {
  MaterialElasticSymmetry,
  MaterialPropertiesResource,
} from "@/kernel/api/apiTypes";

export type Matrix3x3 = readonly [
  readonly [number, number, number],
  readonly [number, number, number],
  readonly [number, number, number],
];

export type Matrix6x6 = readonly (readonly number[])[];
export type Voigt21 = readonly number[];

export type CholeskyBornResult =
  | {
      readonly ok: true;
      readonly pivots: readonly [number, number, number, number, number, number];
    }
  | {
      readonly ok: false;
      readonly failedIndex: number;
      readonly pivot: number;
      readonly error: string;
    };

export interface So3AnalysisResult {
  readonly valid: boolean;
  readonly det: number;
  readonly maxOrthoError: number;
  readonly detError: number;
  readonly isIdentity: boolean;
  readonly error: string | null;
}

export type Voigt21PsdResult =
  | {
      readonly ok: true;
      readonly minEigenvalue: number;
      readonly frobeniusNorm: number;
    }
  | {
      readonly ok: false;
      readonly minEigenvalue: number | null;
      readonly error: string;
    };

export interface CrystalOrientationPreset {
  readonly id: string;
  readonly label: string;
  readonly millerX: readonly [number, number, number];
  readonly millerZ: readonly [number, number, number];
  readonly matrix: Matrix3x3;
}

export const VOIGT_LABELS = [
  "11 (xx)",
  "22 (yy)",
  "33 (zz)",
  "23 (yz)",
  "13 (xz)",
  "12 (xy)",
] as const;

export const VOIGT_SHORT_LABELS = ["11", "22", "33", "23", "13", "12"] as const;

export const VOIGT21_DIAGONAL_INDICES = [0, 6, 11, 15, 18, 20] as const;

export const SO3_TOLERANCE = 1e-12;

/**
 * Threshold for automatic near-incompressible mixed u-p (FDM) and Taylor-Hood P2/P1 (FEM)
 * formulation matching `crates/fullmag-plan/src/mechanics.rs` (`nu_eff >= 0.499`).
 */
export const NEAR_INCOMPRESSIBLE_POISSON_THRESHOLD = 0.499;

/** Default unit film/surface normal n0 for Nanson surface-tilt shape anisotropy. */
export const DEFAULT_SHAPE_NORMAL: readonly [number, number, number] = [0, 0, 1];

/** Minimum Euclidean norm ||n0||_2 required for a valid non-zero surface normal. */
export const SHAPE_NORMAL_ZERO_TOL = 1e-12;

export const IDENTITY_3X3: Matrix3x3 = [
  [1, 0, 0],
  [0, 1, 0],
  [0, 0, 1],
];

export type IrStiffnessSymmetry =
  | "isotropic"
  | "cubic"
  | "hexagonal"
  | "trigonal3m"
  | "tetragonal4mmm"
  | "orthorhombic"
  | "anisotropic_voigt21";

export function normalizeCatalogElasticSymmetry(
  raw: unknown,
): MaterialElasticSymmetry | null {
  if (typeof raw !== "string") return null;
  switch (raw.trim().toLowerCase()) {
    case "isotropic":
      return "isotropic";
    case "cubic":
      return "cubic";
    case "hexagonal":
      return "hexagonal";
    case "trigonal_3m":
    case "trigonal3m":
      return "trigonal_3m";
    case "tetragonal_4mmm":
    case "tetragonal4mmm":
      return "tetragonal_4mmm";
    case "orthorhombic":
      return "orthorhombic";
    case "anisotropic":
    case "anisotropic_voigt21":
    case "anisotropic_voigt_21":
    case "general_anisotropic":
      return "anisotropic";
    default:
      return null;
  }
}

export function toIrStiffnessSymmetry(
  symmetry: MaterialElasticSymmetry | string,
): IrStiffnessSymmetry | null {
  const canonical = normalizeCatalogElasticSymmetry(symmetry);
  if (!canonical) return null;
  switch (canonical) {
    case "isotropic":
      return "isotropic";
    case "cubic":
      return "cubic";
    case "hexagonal":
      return "hexagonal";
    case "trigonal_3m":
      return "trigonal3m";
    case "tetragonal_4mmm":
      return "tetragonal4mmm";
    case "orthorhombic":
      return "orthorhombic";
    case "anisotropic":
      return "anisotropic_voigt21";
  }
}

export function fromIrStiffnessSymmetry(
  raw: unknown,
): MaterialElasticSymmetry | null {
  return normalizeCatalogElasticSymmetry(raw);
}

export function cubicLambda100ToB1Pa(lambda100: number, c11Pa: number, c12Pa: number): number | null {
  if (![lambda100, c11Pa, c12Pa].every(Number.isFinite) || c11Pa <= c12Pa) return null;
  return -1.5 * lambda100 * (c11Pa - c12Pa);
}

export function cubicLambda111ToB2Pa(lambda111: number, c44Pa: number): number | null {
  if (![lambda111, c44Pa].every(Number.isFinite) || c44Pa <= 0) return null;
  return -3 * lambda111 * c44Pa;
}

export function cubicB1PaToLambda100(b1Pa: number, c11Pa: number, c12Pa: number): number | null {
  if (![b1Pa, c11Pa, c12Pa].every(Number.isFinite) || c11Pa <= c12Pa) return null;
  return (-2 * b1Pa) / (3 * (c11Pa - c12Pa));
}

export function cubicB2PaToLambda111(b2Pa: number, c44Pa: number): number | null {
  if (![b2Pa, c44Pa].every(Number.isFinite) || c44Pa <= 0) return null;
  return -b2Pa / (3 * c44Pa);
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

/** Row-major upper-triangle index k in [0..20] for symmetric 6x6 entry (row, col). */
export function voigtUpperIndex(row: number, col: number): number {
  const r = Math.min(row, col);
  const c = Math.max(row, col);
  return r * 6 - (r * (r - 1)) / 2 + (c - r);
}

export function unpackVoigt21To6x6(upper: readonly number[]): number[][] {
  const matrix: number[][] = Array.from({ length: 6 }, () => new Array<number>(6).fill(0));
  for (let r = 0; r < 6; r += 1) {
    for (let c = r; c < 6; c += 1) {
      const value = upper[voigtUpperIndex(r, c)] ?? 0;
      matrix[r]![c] = value;
      matrix[c]![r] = value;
    }
  }
  return matrix;
}

export function packVoigt6x6To21(matrix: readonly (readonly number[])[]): number[] {
  const upper: number[] = [];
  for (let r = 0; r < 6; r += 1) {
    for (let c = r; c < 6; c += 1) {
      upper.push(matrix[r]?.[c] ?? 0);
    }
  }
  return upper;
}

function zeroMatrix6x6(): number[][] {
  return Array.from({ length: 6 }, () => new Array<number>(6).fill(0));
}

export function assembleVoigt6x6FromProperties(
  properties: Readonly<MaterialPropertiesResource>,
): { readonly ok: true; readonly matrix: number[][] } | { readonly ok: false; readonly error: string } {
  const symmetry = normalizeCatalogElasticSymmetry(properties.elastic_symmetry);
  if (!symmetry) {
    return {
      ok: false,
      error: `Unsupported elastic symmetry "${String(properties.elastic_symmetry ?? "")}".`,
    };
  }

  switch (symmetry) {
    case "isotropic": {
      const E = properties.youngs_modulus_pa;
      const nu = properties.poissons_ratio;
      if (!isFiniteNumber(E) || E <= 0) {
        return {
          ok: false,
          error: "Born stability (isotropic) requires Young's modulus E > 0 Pa.",
        };
      }
      if (!isFiniteNumber(nu) || nu <= -1.0 || nu >= 0.5) {
        return {
          ok: false,
          error: "Born stability (isotropic) requires Poisson's ratio -1 < \u03bd < 0.5.",
        };
      }
      const mu = E / (2 * (1 + nu));
      const lambda = (E * nu) / ((1 + nu) * (1 - 2 * nu));
      const c11 = lambda + 2 * mu;
      const c12 = lambda;
      const c44 = mu;
      const m = zeroMatrix6x6();
      m[0]![0] = c11;
      m[1]![1] = c11;
      m[2]![2] = c11;
      m[0]![1] = c12;
      m[1]![0] = c12;
      m[0]![2] = c12;
      m[2]![0] = c12;
      m[1]![2] = c12;
      m[2]![1] = c12;
      m[3]![3] = c44;
      m[4]![4] = c44;
      m[5]![5] = c44;
      return { ok: true, matrix: m };
    }
    case "cubic": {
      const { c11_pa: c11, c12_pa: c12, c44_pa: c44 } = properties;
      if (!isFiniteNumber(c11) || !isFiniteNumber(c12) || !isFiniteNumber(c44)) {
        return {
          ok: false,
          error: "Born stability (cubic) requires finite C11, C12, and C44.",
        };
      }
      const m = zeroMatrix6x6();
      m[0]![0] = c11;
      m[1]![1] = c11;
      m[2]![2] = c11;
      m[0]![1] = c12;
      m[1]![0] = c12;
      m[0]![2] = c12;
      m[2]![0] = c12;
      m[1]![2] = c12;
      m[2]![1] = c12;
      m[3]![3] = c44;
      m[4]![4] = c44;
      m[5]![5] = c44;
      return { ok: true, matrix: m };
    }
    case "hexagonal": {
      const { c11_pa: c11, c12_pa: c12, c13_pa: c13, c33_pa: c33, c44_pa: c44 } = properties;
      if (
        !isFiniteNumber(c11) ||
        !isFiniteNumber(c12) ||
        !isFiniteNumber(c13) ||
        !isFiniteNumber(c33) ||
        !isFiniteNumber(c44)
      ) {
        return {
          ok: false,
          error: "Born stability (hexagonal) requires finite C11, C12, C13, C33, and C44.",
        };
      }
      const m = zeroMatrix6x6();
      m[0]![0] = c11;
      m[1]![1] = c11;
      m[2]![2] = c33;
      m[0]![1] = c12;
      m[1]![0] = c12;
      m[0]![2] = c13;
      m[2]![0] = c13;
      m[1]![2] = c13;
      m[2]![1] = c13;
      m[3]![3] = c44;
      m[4]![4] = c44;
      m[5]![5] = 0.5 * (c11 - c12);
      return { ok: true, matrix: m };
    }
    case "trigonal_3m": {
      const {
        c11_pa: c11,
        c12_pa: c12,
        c13_pa: c13,
        c14_pa: c14,
        c33_pa: c33,
        c44_pa: c44,
      } = properties;
      if (
        !isFiniteNumber(c11) ||
        !isFiniteNumber(c12) ||
        !isFiniteNumber(c13) ||
        !isFiniteNumber(c14) ||
        !isFiniteNumber(c33) ||
        !isFiniteNumber(c44)
      ) {
        return {
          ok: false,
          error:
            "Born stability (trigonal 3m) requires finite C11, C12, C13, C14, C33, and C44.",
        };
      }
      const m = zeroMatrix6x6();
      m[0]![0] = c11;
      m[1]![1] = c11;
      m[2]![2] = c33;
      m[0]![1] = c12;
      m[1]![0] = c12;
      m[0]![2] = c13;
      m[2]![0] = c13;
      m[1]![2] = c13;
      m[2]![1] = c13;
      m[3]![3] = c44;
      m[4]![4] = c44;
      m[5]![5] = 0.5 * (c11 - c12);
      m[0]![3] = c14;
      m[3]![0] = c14;
      m[1]![3] = -c14;
      m[3]![1] = -c14;
      m[4]![5] = c14;
      m[5]![4] = c14;
      return { ok: true, matrix: m };
    }
    case "tetragonal_4mmm": {
      const {
        c11_pa: c11,
        c12_pa: c12,
        c13_pa: c13,
        c33_pa: c33,
        c44_pa: c44,
        c66_pa: c66,
      } = properties;
      if (
        !isFiniteNumber(c11) ||
        !isFiniteNumber(c12) ||
        !isFiniteNumber(c13) ||
        !isFiniteNumber(c33) ||
        !isFiniteNumber(c44) ||
        !isFiniteNumber(c66)
      ) {
        return {
          ok: false,
          error:
            "Born stability (tetragonal 4/mmm) requires finite C11, C12, C13, C33, C44, and C66.",
        };
      }
      const m = zeroMatrix6x6();
      m[0]![0] = c11;
      m[1]![1] = c11;
      m[2]![2] = c33;
      m[0]![1] = c12;
      m[1]![0] = c12;
      m[0]![2] = c13;
      m[2]![0] = c13;
      m[1]![2] = c13;
      m[2]![1] = c13;
      m[3]![3] = c44;
      m[4]![4] = c44;
      m[5]![5] = c66;
      return { ok: true, matrix: m };
    }
    case "orthorhombic": {
      const {
        c11_pa: c11,
        c12_pa: c12,
        c13_pa: c13,
        c22_pa: c22,
        c23_pa: c23,
        c33_pa: c33,
        c44_pa: c44,
        c55_pa: c55,
        c66_pa: c66,
      } = properties;
      if (
        !isFiniteNumber(c11) ||
        !isFiniteNumber(c12) ||
        !isFiniteNumber(c13) ||
        !isFiniteNumber(c22) ||
        !isFiniteNumber(c23) ||
        !isFiniteNumber(c33) ||
        !isFiniteNumber(c44) ||
        !isFiniteNumber(c55) ||
        !isFiniteNumber(c66)
      ) {
        return {
          ok: false,
          error:
            "Born stability (orthorhombic) requires finite C11, C12, C13, C22, C23, C33, C44, C55, and C66.",
        };
      }
      const m = zeroMatrix6x6();
      m[0]![0] = c11;
      m[1]![1] = c22;
      m[2]![2] = c33;
      m[0]![1] = c12;
      m[1]![0] = c12;
      m[0]![2] = c13;
      m[2]![0] = c13;
      m[1]![2] = c23;
      m[2]![1] = c23;
      m[3]![3] = c44;
      m[4]![4] = c55;
      m[5]![5] = c66;
      return { ok: true, matrix: m };
    }
    case "anisotropic": {
      const upper = properties.voigt_21_pa;
      if (!Array.isArray(upper) || upper.length !== 21) {
        return {
          ok: false,
          error: "Born stability (anisotropic) requires 21 upper-triangular Voigt entries (voigt_21_pa).",
        };
      }
      for (let i = 0; i < 21; i += 1) {
        if (!isFiniteNumber(upper[i])) {
          return {
            ok: false,
            error: `voigt_21_pa[${i}] must be a finite number in Pa.`,
          };
        }
      }
      return { ok: true, matrix: unpackVoigt21To6x6(upper) };
    }
  }
}

/** Exact FP64 Cholesky positive-definiteness check for a 6x6 symmetric Voigt stiffness matrix. */
export function checkCholeskyBorn6x6(matrix: Matrix6x6): CholeskyBornResult {
  if (!Array.isArray(matrix) || matrix.length !== 6) {
    return {
      ok: false,
      failedIndex: 0,
      pivot: Number.NaN,
      error: "6x6 Voigt stiffness matrix must have 6 rows.",
    };
  }
  for (let i = 0; i < 6; i += 1) {
    const row = matrix[i];
    if (!Array.isArray(row) || row.length !== 6) {
      return {
        ok: false,
        failedIndex: i,
        pivot: Number.NaN,
        error: `6x6 Voigt stiffness row ${i + 1} must have 6 columns.`,
      };
    }
    for (let j = 0; j < 6; j += 1) {
      if (!isFiniteNumber(row[j])) {
        return {
          ok: false,
          failedIndex: i,
          pivot: Number.NaN,
          error: `non-finite entry at (${i + 1},${j + 1})`,
        };
      }
    }
    const diag = row[i]!;
    if (diag <= 0.0) {
      return {
        ok: false,
        failedIndex: i,
        pivot: diag,
        error: `diagonal C_${i + 1}${i + 1} must be > 0`,
      };
    }
  }

  const L = zeroMatrix6x6();
  const pivots = [0, 0, 0, 0, 0, 0] as [number, number, number, number, number, number];
  for (let i = 0; i < 6; i += 1) {
    for (let j = 0; j <= i; j += 1) {
      let sum = matrix[i]![j]!;
      for (let k = 0; k < j; k += 1) {
        sum -= L[i]![k]! * L[j]![k]!;
      }
      if (i === j) {
        if (!Number.isFinite(sum) || sum <= 0.0) {
          return {
            ok: false,
            failedIndex: i,
            pivot: sum,
            error: `6x6 Voigt stiffness is not strictly positive definite (Cholesky pivot ${i + 1} = ${sum.toExponential(3)} <= 0)`,
          };
        }
        L[i]![j] = Math.sqrt(sum);
        pivots[i] = sum;
      } else {
        L[i]![j] = sum / L[j]![j]!;
      }
    }
  }
  return { ok: true, pivots };
}

/** Seeds a valid 21-entry upper-triangle Voigt array from current properties (or cubic fallback). */
export function defaultVoigt21FromSymmetry(
  properties: Readonly<MaterialPropertiesResource>,
): number[] {
  const assembled = assembleVoigt6x6FromProperties(properties);
  if (assembled.ok && checkCholeskyBorn6x6(assembled.matrix).ok) {
    return packVoigt6x6To21(assembled.matrix);
  }
  // Safe SPD cubic fallback (YIG-scale stiffness in Pa)
  const fallback = assembleVoigt6x6FromProperties({
    elastic_symmetry: "cubic",
    c11_pa: 269e9,
    c12_pa: 107.7e9,
    c44_pa: 76.4e9,
  });
  return fallback.ok ? packVoigt6x6To21(fallback.matrix) : new Array<number>(21).fill(0);
}

/** Exact SO(3) analysis matching fullmag-ir and Python CrystalOrientation (tol = 1e-12). */
export function analyzeCrystalRotationSo3(
  matrix: readonly (readonly number[])[],
): So3AnalysisResult {
  if (!Array.isArray(matrix) || matrix.length !== 3) {
    return {
      valid: false,
      det: Number.NaN,
      maxOrthoError: Number.POSITIVE_INFINITY,
      detError: Number.POSITIVE_INFINITY,
      isIdentity: false,
      error: "crystal_rotation_so3 must be a 3x3 matrix.",
    };
  }
  for (let r = 0; r < 3; r += 1) {
    const row = matrix[r];
    if (!Array.isArray(row) || row.length !== 3) {
      return {
        valid: false,
        det: Number.NaN,
        maxOrthoError: Number.POSITIVE_INFINITY,
        detError: Number.POSITIVE_INFINITY,
        isIdentity: false,
        error: "crystal_rotation_so3 must be a 3x3 matrix.",
      };
    }
    for (let c = 0; c < 3; c += 1) {
      if (!isFiniteNumber(row[c])) {
        return {
          valid: false,
          det: Number.NaN,
          maxOrthoError: Number.POSITIVE_INFINITY,
          detError: Number.POSITIVE_INFINITY,
          isIdentity: false,
          error: `crystal_rotation_so3[${r}][${c}] must be a finite number.`,
        };
      }
    }
  }

  let maxOrthoError = 0;
  let maxIdentityError = 0;
  for (let i = 0; i < 3; i += 1) {
    for (let j = 0; j < 3; j += 1) {
      let dot = 0;
      for (let k = 0; k < 3; k += 1) {
        dot += matrix[k]![i]! * matrix[k]![j]!;
      }
      const target = i === j ? 1 : 0;
      const err = Math.abs(dot - target);
      if (err > maxOrthoError) maxOrthoError = err;
      const idErr = Math.abs(matrix[i]![j]! - target);
      if (idErr > maxIdentityError) maxIdentityError = idErr;
    }
  }

  const r00 = matrix[0]![0]!;
  const r01 = matrix[0]![1]!;
  const r02 = matrix[0]![2]!;
  const r10 = matrix[1]![0]!;
  const r11 = matrix[1]![1]!;
  const r12 = matrix[1]![2]!;
  const r20 = matrix[2]![0]!;
  const r21 = matrix[2]![1]!;
  const r22 = matrix[2]![2]!;

  const det =
    r00 * (r11 * r22 - r12 * r21) -
    r01 * (r10 * r22 - r12 * r20) +
    r02 * (r10 * r21 - r11 * r20);
  const detError = Math.abs(det - 1.0);
  const isIdentity = maxIdentityError <= SO3_TOLERANCE;

  if (maxOrthoError > SO3_TOLERANCE) {
    return {
      valid: false,
      det,
      maxOrthoError,
      detError,
      isIdentity,
      error: `crystal_rotation_so3 is not orthogonal (max|RᵀR − I| = ${maxOrthoError.toExponential(2)} > 1e-12).`,
    };
  }
  if (detError > SO3_TOLERANCE) {
    return {
      valid: false,
      det,
      maxOrthoError,
      detError,
      isIdentity,
      error: `crystal_rotation_so3 must be a proper rotation with det(R) = +1 (got ${det.toFixed(6)}).`,
    };
  }
  return {
    valid: true,
    det,
    maxOrthoError,
    detError,
    isIdentity,
    error: null,
  };
}

function norm3(v: readonly [number, number, number]): number {
  return Math.hypot(v[0], v[1], v[2]);
}

function dot3(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): number {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

function cross3(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): [number, number, number] {
  return [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ];
}

function scale3(
  v: readonly [number, number, number],
  s: number,
): [number, number, number] {
  return [v[0] * s, v[1] * s, v[2] * s];
}

/** Exact match to Python CrystalOrientation.miller(x, z): rows are [x̂, ŷ, ẑ]. */
export function crystalRotationFromMiller(
  x: readonly [number, number, number],
  z: readonly [number, number, number],
): { readonly ok: true; readonly matrix: Matrix3x3 } | { readonly ok: false; readonly error: string } {
  if (!x.every(isFiniteNumber) || !z.every(isFiniteNumber)) {
    return { ok: false, error: "Miller vectors x and z must have finite components." };
  }
  const nx = norm3(x);
  const nz = norm3(z);
  if (nx === 0 || nz === 0) {
    return { ok: false, error: "Miller vectors x and z must be non-zero." };
  }
  const xh = scale3(x, 1 / nx);
  const zh = scale3(z, 1 / nz);
  const absDot = Math.abs(dot3(xh, zh));
  if (absDot > SO3_TOLERANCE) {
    return {
      ok: false,
      error: `Miller vectors x and z must be orthogonal (|x̂·ẑ| = ${absDot.toExponential(2)} > 1e-12).`,
    };
  }
  const y = cross3(zh, xh);
  const ny = norm3(y);
  if (ny <= SO3_TOLERANCE) {
    return { ok: false, error: "Miller vectors x and z are degenerate." };
  }
  const yh = scale3(y, 1 / ny);
  const xh2 = cross3(yh, zh);
  const nx2 = norm3(xh2);
  if (nx2 <= SO3_TOLERANCE) {
    return { ok: false, error: "Miller vectors x and z are degenerate." };
  }
  const xhClean = scale3(xh2, 1 / nx2);
  return {
    ok: true,
    matrix: [xhClean, yh, zh],
  };
}

/** User-triggered Gram-Schmidt orthonormalization on rows producing right-handed det = +1. */
export function orthonormalizeRotationSo3(
  matrix: readonly (readonly number[])[],
): { readonly ok: true; readonly matrix: Matrix3x3 } | { readonly ok: false; readonly error: string } {
  if (
    !Array.isArray(matrix) ||
    matrix.length !== 3 ||
    matrix.some((row) => !Array.isArray(row) || row.length !== 3 || !row.every(isFiniteNumber))
  ) {
    return { ok: false, error: "Cannot orthonormalize a non-finite or non-3x3 matrix." };
  }
  const r0Raw: [number, number, number] = [matrix[0]![0]!, matrix[0]![1]!, matrix[0]![2]!];
  const r2Raw: [number, number, number] = [matrix[2]![0]!, matrix[2]![1]!, matrix[2]![2]!];
  const n0 = norm3(r0Raw);
  if (n0 <= SO3_TOLERANCE) {
    return { ok: false, error: "Row 1 (x̂_lab) is zero and cannot be orthonormalized." };
  }
  const r0 = scale3(r0Raw, 1 / n0);
  const proj = dot3(r2Raw, r0);
  const r2Ortho: [number, number, number] = [
    r2Raw[0] - proj * r0[0],
    r2Raw[1] - proj * r0[1],
    r2Raw[2] - proj * r0[2],
  ];
  const n2 = norm3(r2Ortho);
  if (n2 <= SO3_TOLERANCE) {
    return { ok: false, error: "Row 1 and Row 3 are collinear and cannot span SO(3)." };
  }
  const r2 = scale3(r2Ortho, 1 / n2);
  const r1Raw = cross3(r2, r0);
  const n1 = norm3(r1Raw);
  if (n1 <= SO3_TOLERANCE) {
    return { ok: false, error: "Rows are degenerate and cannot span SO(3)." };
  }
  const r1 = scale3(r1Raw, 1 / n1);
  const r0CleanRaw = cross3(r1, r2);
  const r0Clean = scale3(r0CleanRaw, 1 / norm3(r0CleanRaw));
  return {
    ok: true,
    matrix: [r0Clean, r1, r2],
  };
}

function makePreset(
  id: string,
  label: string,
  millerX: readonly [number, number, number],
  millerZ: readonly [number, number, number],
): CrystalOrientationPreset {
  const built = crystalRotationFromMiller(millerX, millerZ);
  return {
    id,
    label,
    millerX,
    millerZ,
    matrix: built.ok ? built.matrix : IDENTITY_3X3,
  };
}

export const CRYSTAL_ORIENTATION_PRESETS: readonly CrystalOrientationPreset[] = [
  makePreset("identity", "Identity [100] / [001]", [1, 0, 0], [0, 0, 1]),
  makePreset("wafer-111", "(111) wafer — [1 -1 0] / [1 1 1]", [1, -1, 0], [1, 1, 1]),
  makePreset("cut-110", "(110) cut — [0 0 1] / [1 1 0]", [0, 0, 1], [1, 1, 0]),
  makePreset("inplane-45", "45° in-plane — [1 1 0] / [0 0 1]", [1, 1, 0], [0, 0, 1]),
  makePreset("y-cut", "Y-cut — [0 0 1] / [0 1 0]", [0, 0, 1], [0, 1, 0]),
];

/** Exact 6x6 cyclic Jacobi PSD check matching fullmag_ir::validation::validate_voigt21_psd. */
export function validateVoigt21Psd(upper: readonly number[]): Voigt21PsdResult {
  if (!Array.isArray(upper) || upper.length !== 21) {
    return {
      ok: false,
      minEigenvalue: null,
      error: "viscosity_voigt_pa_s must have exactly 21 entries.",
    };
  }
  for (let i = 0; i < 21; i += 1) {
    if (!isFiniteNumber(upper[i])) {
      return {
        ok: false,
        minEigenvalue: null,
        error: `viscosity_voigt_pa_s[${i}] must be a finite number.`,
      };
    }
  }
  for (const idx of VOIGT21_DIAGONAL_INDICES) {
    if (upper[idx]! < 0.0) {
      return {
        ok: false,
        minEigenvalue: upper[idx]!,
        error: `diagonal viscosity entry at index ${idx} must be >= 0`,
      };
    }
  }

  let scale = 0;
  for (let i = 0; i < 21; i += 1) {
    const absVal = Math.abs(upper[i]!);
    if (absVal > scale) scale = absVal;
  }
  if (scale === 0.0) {
    return { ok: true, minEigenvalue: 0.0, frobeniusNorm: 0.0 };
  }

  const scaledUpper = upper.map((v) => v / scale);
  const A = unpackVoigt21To6x6(scaledUpper);
  let frobSq = 0;
  for (let i = 0; i < 6; i += 1) {
    for (let j = 0; j < 6; j += 1) {
      frobSq += A[i]![j]! * A[i]![j]!;
    }
  }
  const frob = Math.sqrt(frobSq);
  const eps = 1e-15 * Math.max(frob, 1.0);

  for (let sweep = 0; sweep < 100; sweep += 1) {
    let maxOff = 0;
    for (let p = 0; p < 6; p += 1) {
      for (let q = p + 1; q < 6; q += 1) {
        const off = Math.abs(A[p]![q]!);
        if (off > maxOff) maxOff = off;
      }
    }
    if (maxOff <= eps) break;
    for (let p = 0; p < 6; p += 1) {
      for (let q = p + 1; q < 6; q += 1) {
        const apq = A[p]![q]!;
        if (Math.abs(apq) <= eps) continue;
        const tau = (A[q]![q]! - A[p]![p]!) / (2.0 * apq);
        const t = (tau >= 0 ? 1 : -1) / (Math.abs(tau) + Math.sqrt(1 + tau * tau));
        const c = 1.0 / Math.sqrt(1 + t * t);
        const s = t * c;
        const app = A[p]![p]!;
        const aqq = A[q]![q]!;
        A[p]![p] = app - t * apq;
        A[q]![q] = aqq + t * apq;
        A[p]![q] = 0.0;
        A[q]![p] = 0.0;
        for (let r = 0; r < 6; r += 1) {
          if (r === p || r === q) continue;
          const arp = A[r]![p]!;
          const arq = A[r]![q]!;
          const nrp = c * arp - s * arq;
          const nrq = s * arp + c * arq;
          A[r]![p] = nrp;
          A[p]![r] = nrp;
          A[r]![q] = nrq;
          A[q]![r] = nrq;
        }
      }
    }
  }

  let minEigScaled = Number.POSITIVE_INFINITY;
  for (let i = 0; i < 6; i += 1) {
    if (A[i]![i]! < minEigScaled) minEigScaled = A[i]![i]!;
  }
  const minEig = minEigScaled * scale;
  if (!Number.isFinite(minEigScaled) || minEigScaled < -1e-12 * Math.max(frob, 1.0)) {
    return {
      ok: false,
      minEigenvalue: minEig,
      error: `viscosity_voigt_pa_s must be positive semidefinite (min eigenvalue ${minEig.toExponential(3)} < 0)`,
    };
  }
  return {
    ok: true,
    minEigenvalue: minEig,
    frobeniusNorm: frob * scale,
  };
}

/** Akhiezer congruence eta_V = D C_V D matching Python KelvinVoigtDamping.resolve_viscosity_voigt_pa_s. */
export function resolveKelvinVoigtFromFQ(
  stiffness6x6: Matrix6x6,
  fqLongitudinalHz: number,
  fqTransverseHz: number,
):
  | { readonly ok: true; readonly viscosityVoigtPaS: number[] }
  | { readonly ok: false; readonly error: string } {
  if (!isFiniteNumber(fqLongitudinalHz) || fqLongitudinalHz <= 0) {
    return { ok: false, error: "fQ_longitudinal_hz must be finite and > 0 Hz." };
  }
  if (!isFiniteNumber(fqTransverseHz) || fqTransverseHz <= 0) {
    return { ok: false, error: "fQ_transverse_hz must be finite and > 0 Hz." };
  }
  const born = checkCholeskyBorn6x6(stiffness6x6);
  if (!born.ok) {
    return { ok: false, error: `Cannot resolve Akhiezer f·Q viscosity: ${born.error}` };
  }
  const tauL = 1.0 / (2.0 * Math.PI * fqLongitudinalHz);
  const tauT = 1.0 / (2.0 * Math.PI * fqTransverseHz);
  const sqrtL = Math.sqrt(tauL);
  const sqrtT = Math.sqrt(tauT);
  const diagD = [sqrtL, sqrtL, sqrtL, sqrtT, sqrtT, sqrtT] as const;

  const upper: number[] = [];
  for (let r = 0; r < 6; r += 1) {
    for (let c = r; c < 6; c += 1) {
      upper.push(stiffness6x6[r]![c]! * diagD[r]! * diagD[c]!);
    }
  }
  return { ok: true, viscosityVoigtPaS: upper };
}

/** Rayleigh damping from Q window matching Python RayleighDamping.from_Q_window(f1_hz, f2_hz, Q). */
export function computeRayleighFromQWindow(
  f1Hz: number,
  f2Hz: number,
  q: number,
):
  | { readonly ok: true; readonly alphaRPerS: number; readonly betaRS: number }
  | { readonly ok: false; readonly error: string } {
  if (!isFiniteNumber(f1Hz) || f1Hz <= 0) {
    return { ok: false, error: "f1 must be finite and > 0 Hz." };
  }
  if (!isFiniteNumber(f2Hz) || f2Hz <= 0) {
    return { ok: false, error: "f2 must be finite and > 0 Hz." };
  }
  if (!isFiniteNumber(q) || q <= 0) {
    return { ok: false, error: "Quality factor Q must be finite and > 0." };
  }
  const w1 = 2.0 * Math.PI * f1Hz;
  const w2 = 2.0 * Math.PI * f2Hz;
  const alphaRPerS = (w1 * w2) / (q * (w1 + w2));
  const betaRS = 1.0 / (q * (w1 + w2));
  return { ok: true, alphaRPerS, betaRS };
}

/**
 * Voigt-averaged effective Poisson ratio matching
 * `crates/fullmag-plan/src/mechanics.rs::effective_voigt_poisson_ratio`.
 */
export function computeEffectiveVoigtPoissonRatio(stiffness6x6: Matrix6x6): number | null {
  if (
    !Array.isArray(stiffness6x6) ||
    stiffness6x6.length !== 6 ||
    stiffness6x6.some((row) => !Array.isArray(row) || row.length !== 6)
  ) {
    return null;
  }
  for (let i = 0; i < 6; i += 1) {
    for (let j = 0; j < 6; j += 1) {
      if (!isFiniteNumber(stiffness6x6[i]?.[j])) return null;
    }
  }
  const c = stiffness6x6;
  const kV =
    (c[0]![0]! + c[1]![1]! + c[2]![2]! + 2.0 * (c[0]![1]! + c[0]![2]! + c[1]![2]!)) / 9.0;
  const gV =
    (c[0]![0]! +
      c[1]![1]! +
      c[2]![2]! -
      (c[0]![1]! + c[0]![2]! + c[1]![2]!) +
      3.0 * (c[3]![3]! + c[4]![4]! + c[5]![5]!)) /
    15.0;
  const denom = 2.0 * (3.0 * kV + gV);
  if (!Number.isFinite(denom) || Math.abs(denom) <= 0.0) return null;
  const nu = (3.0 * kV - 2.0 * gV) / denom;
  return Number.isFinite(nu) ? nu : null;
}

/** Returns true when `nu_eff >= 0.499` triggers automatic Taylor-Hood P2/P1 (FEM) / mixed u-p (FDM). */
export function isNearIncompressiblePoisson(nuEff: number | null | undefined): boolean {
  return (
    typeof nuEff === "number" &&
    Number.isFinite(nuEff) &&
    nuEff >= NEAR_INCOMPRESSIBLE_POISSON_THRESHOLD
  );
}

export type ShapeNormalNormalizationResult =
  | {
      readonly ok: true;
      readonly unit: [number, number, number];
      readonly norm: number;
    }
  | {
      readonly ok: false;
      readonly norm: number;
      readonly error: string;
    };

/**
 * Normalizes a 3-component Nanson surface normal `n0 = [nx, ny, nz]` matching
 * `crates/fullmag-plan/src/mechanics.rs` (`||n0||_2 > 1e-12`).
 */
export function normalizeShapeNormal(
  vector: readonly [number, number, number],
): ShapeNormalNormalizationResult {
  if (
    !Array.isArray(vector) ||
    vector.length !== 3 ||
    !vector.every(isFiniteNumber)
  ) {
    return {
      ok: false,
      norm: Number.NaN,
      error: "Surface normal n\u2080 must have three finite components [nx, ny, nz].",
    };
  }
  const n = norm3(vector);
  if (!Number.isFinite(n) || n <= SHAPE_NORMAL_ZERO_TOL) {
    return {
      ok: false,
      norm: Number.isFinite(n) ? n : 0,
      error:
        "Surface normal n\u2080 must be a non-zero vector (||n\u2080||\u2082 > 1e-12) when Nanson shape rotation is enabled.",
    };
  }
  return {
    ok: true,
    unit: [vector[0] / n, vector[1] / n, vector[2] / n],
    norm: n,
  };
}

/** Validates `shape_normal` for Nanson shape-anisotropy coupling. */
export function validateShapeNormal(
  vector: readonly [number, number, number],
  includeShapeRotation: boolean,
): string | null {
  if (
    !Array.isArray(vector) ||
    vector.length !== 3 ||
    !vector.every(isFiniteNumber)
  ) {
    return "Surface normal n\u2080 must have three finite components [nx, ny, nz].";
  }
  if (!includeShapeRotation) return null;
  const res = normalizeShapeNormal(vector);
  return res.ok ? null : res.error;
}

/** True when `shape_normal` has a non-zero out-of-plane `z` component (`|n0.z| > 1e-12`). */
export function hasOutOfPlaneShapeNormalComponent(
  vector: readonly [number, number, number],
): boolean {
  const normRes = normalizeShapeNormal(vector);
  if (!normRes.ok) return false;
  return Math.abs(normRes.unit[2]) > SHAPE_NORMAL_ZERO_TOL;
}

/* ── v2.2 Finite-Strain Green–Lagrange Elasticity Helpers ── */

export type ElasticKinematicsKind = "small_strain" | "green_lagrange";
export type FiniteStrainConstitutiveModelKind = "saint_venant_kirchhoff" | "neo_hookean";

export const ELASTIC_KINEMATICS_LABELS: Record<ElasticKinematicsKind, string> = {
  small_strain: "Small strain (linear)",
  green_lagrange: "Green–Lagrange (finite strain)",
};

export const FINITE_STRAIN_CONSTITUTIVE_MODEL_LABELS: Record<
  FiniteStrainConstitutiveModelKind,
  string
> = {
  saint_venant_kirchhoff: "Saint Venant–Kirchhoff (SVK)",
  neo_hookean: "Compressible Neo-Hookean (isotropic)",
};

export const FINITE_STRAIN_SPECTRAL_COMPATIBILITY_NOTE =
  "Green–Lagrange finite-strain elasticity uses Total-Lagrangian FP64 quasistatic/elastodynamic solvers and is incompatible with linear Eigenmodes or FrequencyResponse stages.";

export function normalizeElasticKinematics(value: unknown): ElasticKinematicsKind {
  return value === "green_lagrange" ? "green_lagrange" : "small_strain";
}

export function normalizeFiniteStrainConstitutiveModel(
  value: unknown,
): FiniteStrainConstitutiveModelKind {
  if (value === "neo_hookean") return "neo_hookean";
  return "saint_venant_kirchhoff";
}

/**
 * Live fail-closed compatibility validation matching
 * `crates/fullmag-ir/src/validation.rs::validate_v22_mechanics_extensions`:
 * - `constitutive_model === "neo_hookean"` requires `kinematics === "green_lagrange"`
 * - `constitutive_model === "neo_hookean"` requires `isotropic` elastic stiffness symmetry.
 */
export function validateFiniteStrainElasticityCompatibility(
  kinematics: ElasticKinematicsKind,
  constitutiveModel: FiniteStrainConstitutiveModelKind,
  elasticSymmetry: string,
): string | null {
  if (constitutiveModel === "neo_hookean") {
    if (kinematics !== "green_lagrange") {
      return "Neo-Hookean hyperelasticity requires Green–Lagrange finite-strain kinematics (kinematics='green_lagrange').";
    }
    if (elasticSymmetry !== "isotropic") {
      return "Compressible Neo-Hookean hyperelasticity requires isotropic elastic stiffness symmetry.";
    }
  }
  return null;
}
