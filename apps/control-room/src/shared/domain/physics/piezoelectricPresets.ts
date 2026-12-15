import type { JsonObject, JsonValue, SceneResource } from "@/kernel/api/apiTypes";
import {
  analyzeCrystalRotationSo3,
  type Matrix3x3,
  SO3_TOLERANCE,
} from "@/shared/domain/material/elasticMath";

/** CODATA 2018 vacuum permittivity ε₀ [F/m], matching `packages/fullmag-py/src/fullmag/model/mechanics.py`. */
export const EPSILON_0_F_PER_M = 8.8541878128e-12;

export type PiezoEVoigt3x6 = readonly [
  readonly [number, number, number, number, number, number],
  readonly [number, number, number, number, number, number],
  readonly [number, number, number, number, number, number],
];

export type PermittivityUpper6 = readonly [number, number, number, number, number, number];

export type PiezoelectricPresetId =
  | "YZ-LiNbO3"
  | "128YX-LiNbO3"
  | "YX-LiTaO3"
  | "AlN"
  | "ZnO";

export interface ObjectPiezoelectricModuleIR {
  readonly id: string;
  readonly object_id: string;
  readonly e_voigt_c_per_m2: PiezoEVoigt3x6;
  readonly epsilon_s_upper_f_per_m: PermittivityUpper6;
  readonly free_charge_density_c_per_m3: number;
  readonly crystal_rotation_so3?: Matrix3x3;
}

export interface PiezoelectricPresetSpec {
  readonly id: PiezoelectricPresetId;
  readonly label: string;
  readonly symmetryClass: "trigonal_3m" | "hexagonal_6mm";
  readonly citation: string;
  readonly eVoigtCPerM2: PiezoEVoigt3x6;
  readonly epsilonSUpperFPerM: PermittivityUpper6;
  readonly epsilonRDiag: readonly [number, number, number];
  readonly crystalRotationSo3: Matrix3x3 | null;
  readonly elasticCompanion: {
    readonly symmetry: "trigonal_3m" | "hexagonal";
    readonly densityKgM3: number;
    readonly c11Pa: number;
    readonly c12Pa: number;
    readonly c13Pa: number;
    readonly c14Pa?: number;
    readonly c33Pa: number;
    readonly c44Pa: number;
  };
}

export interface PermittivitySpdAnalysis {
  readonly valid: boolean;
  readonly delta1: number;
  readonly delta2: number;
  readonly delta3: number;
  readonly error: string | null;
}

export const PIEZO_VOIGT_COL_LABELS = ["11", "22", "33", "23", "13", "12"] as const;
export const PIEZO_ROW_LABELS = ["e₁ (x)", "e₂ (y)", "e₃ (z)"] as const;
export const PERMITTIVITY_UPPER6_LABELS = ["ε₁₁", "ε₁₂", "ε₁₃", "ε₂₂", "ε₂₃", "ε₃₃"] as const;

function buildTrigonal3mEVoigt(
  e15: number,
  e22: number,
  e31: number,
  e33: number,
): PiezoEVoigt3x6 {
  return [
    [0, 0, 0, 0, e15, -e22],
    [-e22, e22, 0, e15, 0, 0],
    [e31, e31, e33, 0, 0, 0],
  ];
}

function buildHexagonal6mmEVoigt(e15: number, e31: number, e33: number): PiezoEVoigt3x6 {
  return [
    [0, 0, 0, 0, e15, 0],
    [0, 0, 0, e15, 0, 0],
    [e31, e31, e33, 0, 0, 0],
  ];
}

function buildDiagPermittivityUpper6(eps11R: number, eps33R: number): PermittivityUpper6 {
  const e11 = eps11R * EPSILON_0_F_PER_M;
  const e33 = eps33R * EPSILON_0_F_PER_M;
  return [e11, 0, 0, e11, 0, e33];
}

const RAD_128_DEG = (128.0 * Math.PI) / 180.0;
const COS_128_DEG = Math.cos(RAD_128_DEG);
const SIN_128_DEG = Math.sin(RAD_128_DEG);

/**
 * Verified 5-preset SI piezoelectric catalog matching
 * `packages/fullmag-py/src/fullmag/model/mechanics.py::PiezoelectricMaterial` verbatim.
 */
export const PIEZOELECTRIC_PRESETS: readonly PiezoelectricPresetSpec[] = [
  {
    id: "YZ-LiNbO3",
    label: "YZ-LiNbO₃ (Trigonal 3m)",
    symmetryClass: "trigonal_3m",
    citation: "Warner, Onoe & Coquin (1967)",
    eVoigtCPerM2: buildTrigonal3mEVoigt(3.7, 2.5, 0.2, 1.3),
    epsilonSUpperFPerM: buildDiagPermittivityUpper6(44.0, 29.0),
    epsilonRDiag: [44.0, 44.0, 29.0],
    crystalRotationSo3: [
      [0, 0, 1],
      [1, 0, 0],
      [0, 1, 0],
    ],
    elasticCompanion: {
      symmetry: "trigonal_3m",
      densityKgM3: 4647.0,
      c11Pa: 203.0e9,
      c12Pa: 53.0e9,
      c13Pa: 75.0e9,
      c14Pa: 9.0e9,
      c33Pa: 245.0e9,
      c44Pa: 60.0e9,
    },
  },
  {
    id: "128YX-LiNbO3",
    label: "128° YX-LiNbO₃ (Trigonal 3m)",
    symmetryClass: "trigonal_3m",
    citation: "Warner, Onoe & Coquin (1967)",
    eVoigtCPerM2: buildTrigonal3mEVoigt(3.7, 2.5, 0.2, 1.3),
    epsilonSUpperFPerM: buildDiagPermittivityUpper6(44.0, 29.0),
    epsilonRDiag: [44.0, 44.0, 29.0],
    crystalRotationSo3: [
      [1, 0, 0],
      [0, SIN_128_DEG, -COS_128_DEG],
      [0, COS_128_DEG, SIN_128_DEG],
    ],
    elasticCompanion: {
      symmetry: "trigonal_3m",
      densityKgM3: 4647.0,
      c11Pa: 203.0e9,
      c12Pa: 53.0e9,
      c13Pa: 75.0e9,
      c14Pa: 9.0e9,
      c33Pa: 245.0e9,
      c44Pa: 60.0e9,
    },
  },
  {
    id: "YX-LiTaO3",
    label: "YX-LiTaO₃ (Trigonal 3m)",
    symmetryClass: "trigonal_3m",
    citation: "Warner, Onoe & Coquin (1967)",
    eVoigtCPerM2: buildTrigonal3mEVoigt(2.6, 1.6, 0.0, 1.9),
    epsilonSUpperFPerM: buildDiagPermittivityUpper6(41.0, 43.0),
    epsilonRDiag: [41.0, 41.0, 43.0],
    crystalRotationSo3: [
      [1, 0, 0],
      [0, 0, -1],
      [0, 1, 0],
    ],
    elasticCompanion: {
      symmetry: "trigonal_3m",
      densityKgM3: 7454.0,
      c11Pa: 233.0e9,
      c12Pa: 47.0e9,
      c13Pa: 80.0e9,
      c14Pa: -11.0e9,
      c33Pa: 275.0e9,
      c44Pa: 94.0e9,
    },
  },
  {
    id: "AlN",
    label: "AlN c-axis (Hexagonal 6mm)",
    symmetryClass: "hexagonal_6mm",
    citation: "Tsubouchi & Mikoshiba (1985)",
    eVoigtCPerM2: buildHexagonal6mmEVoigt(-0.48, -0.58, 1.55),
    epsilonSUpperFPerM: buildDiagPermittivityUpper6(8.0, 9.5),
    epsilonRDiag: [8.0, 8.0, 9.5],
    crystalRotationSo3: null,
    elasticCompanion: {
      symmetry: "hexagonal",
      densityKgM3: 3260.0,
      c11Pa: 345.0e9,
      c12Pa: 125.0e9,
      c13Pa: 120.0e9,
      c33Pa: 395.0e9,
      c44Pa: 118.0e9,
    },
  },
  {
    id: "ZnO",
    label: "ZnO c-axis (Hexagonal 6mm)",
    symmetryClass: "hexagonal_6mm",
    citation: "Kobiakov (1980)",
    eVoigtCPerM2: buildHexagonal6mmEVoigt(-0.48, -0.573, 1.32),
    epsilonSUpperFPerM: buildDiagPermittivityUpper6(8.55, 10.2),
    epsilonRDiag: [8.55, 8.55, 10.2],
    crystalRotationSo3: null,
    elasticCompanion: {
      symmetry: "hexagonal",
      densityKgM3: 5680.0,
      c11Pa: 209.7e9,
      c12Pa: 121.1e9,
      c13Pa: 105.1e9,
      c33Pa: 210.9e9,
      c44Pa: 42.47e9,
    },
  },
] as const;

export function findPiezoelectricPreset(
  presetId: string | null | undefined,
): PiezoelectricPresetSpec | null {
  if (!presetId) return null;
  return PIEZOELECTRIC_PRESETS.find((preset) => preset.id === presetId) ?? null;
}

export function clonePiezoEVoigt(matrix: PiezoEVoigt3x6): [
  [number, number, number, number, number, number],
  [number, number, number, number, number, number],
  [number, number, number, number, number, number],
] {
  return [
    [matrix[0][0], matrix[0][1], matrix[0][2], matrix[0][3], matrix[0][4], matrix[0][5]],
    [matrix[1][0], matrix[1][1], matrix[1][2], matrix[1][3], matrix[1][4], matrix[1][5]],
    [matrix[2][0], matrix[2][1], matrix[2][2], matrix[2][3], matrix[2][4], matrix[2][5]],
  ];
}

export function clonePermittivityUpper6(
  eps: PermittivityUpper6,
): [number, number, number, number, number, number] {
  return [eps[0], eps[1], eps[2], eps[3], eps[4], eps[5]];
}

export function defaultPiezoelectricEVoigt(): PiezoEVoigt3x6 {
  return clonePiezoEVoigt(PIEZOELECTRIC_PRESETS[3]!.eVoigtCPerM2);
}

export function defaultPermittivityUpper6(): PermittivityUpper6 {
  return clonePermittivityUpper6(PIEZOELECTRIC_PRESETS[3]!.epsilonSUpperFPerM);
}

/**
 * Exact 3×3 Sylvester criterion for symmetric positive-definite clamped permittivity
 * `epsilon^S` (`[ε11, ε12, ε13, ε22, ε23, ε33]` [F/m]), matching
 * `crates/fullmag-ir/src/validation.rs::validate_permittivity_3x3_spd`.
 */
export function analyzePermittivitySpd(
  epsUpper: readonly number[],
): PermittivitySpdAnalysis {
  if (!Array.isArray(epsUpper) || epsUpper.length !== 6) {
    return {
      valid: false,
      delta1: Number.NaN,
      delta2: Number.NaN,
      delta3: Number.NaN,
      error: "Clamped permittivity ε^S must contain 6 upper-triangle entries [ε11, ε12, ε13, ε22, ε23, ε33].",
    };
  }
  if (!epsUpper.every((v) => typeof v === "number" && Number.isFinite(v))) {
    return {
      valid: false,
      delta1: Number.NaN,
      delta2: Number.NaN,
      delta3: Number.NaN,
      error: "Clamped permittivity ε^S must contain 6 finite entries [F/m].",
    };
  }
  const [e11, e12, e13, e22, e23, e33] = epsUpper as [
    number,
    number,
    number,
    number,
    number,
    number,
  ];
  const delta1 = e11;
  const delta2 = e11 * e22 - e12 * e12;
  const delta3 =
    e11 * (e22 * e33 - e23 * e23) -
    e12 * (e12 * e33 - e23 * e13) +
    e13 * (e12 * e23 - e22 * e13);
  if (!(delta1 > 0 && delta2 > 0 && delta3 > 0)) {
    return {
      valid: false,
      delta1,
      delta2,
      delta3,
      error: `Clamped permittivity ε^S must be strictly positive definite (Δ₁=${delta1.toExponential(2)}, Δ₂=${delta2.toExponential(2)}, Δ₃=${delta3.toExponential(2)}).`,
    };
  }
  return { valid: true, delta1, delta2, delta3, error: null };
}

export function validatePiezoelectricOrientation(
  rotation: Matrix3x3 | null | undefined,
  elasticRotation: Matrix3x3 | null | undefined,
): string | null {
  if (!rotation) return null;
  const analysis = analyzeCrystalRotationSo3(rotation);
  if (!analysis.valid) return analysis.error ?? "Invalid piezoelectric crystal rotation.";
  if (
    elasticRotation &&
    rotation.some((row, i) =>
      row.some((value, j) => Math.abs(value - elasticRotation[i]![j]!) > SO3_TOLERANCE),
    )
  ) {
    return "The piezoelectric orientation must match elasticity. Clear the explicit orientation to inherit the elastic crystal axes.";
  }
  return null;
}

export function validatePiezoelectricModuleDraft(input: {
  readonly crystalRotationSo3?: Matrix3x3 | null;
  readonly elasticRotation?: Matrix3x3 | null;
  readonly eVoigtCPerM2: PiezoEVoigt3x6;
  readonly epsilonSUpperFPerM: PermittivityUpper6;
  readonly freeChargeDensityCPerM3: number;
}): string | null {
  if (
    !Array.isArray(input.eVoigtCPerM2) ||
    input.eVoigtCPerM2.length !== 3 ||
    !input.eVoigtCPerM2.every(
      (row) =>
        Array.isArray(row) &&
        row.length === 6 &&
        row.every((v) => typeof v === "number" && Number.isFinite(v)),
    )
  ) {
    return "Piezoelectric stress tensor e_voigt must contain 3×6 finite entries [C/m²].";
  }
  const spd = analyzePermittivitySpd(input.epsilonSUpperFPerM);
  if (!spd.valid) {
    return spd.error;
  }
  if (
    typeof input.freeChargeDensityCPerM3 !== "number" ||
    !Number.isFinite(input.freeChargeDensityCPerM3)
  ) {
    return "Free volume charge density ρ_free must be a finite number [C/m³].";
  }
  return validatePiezoelectricOrientation(input.crystalRotationSo3, input.elasticRotation);
}

export function parsePiezoEVoigt3x6(raw: unknown): PiezoEVoigt3x6 | null {
  if (!Array.isArray(raw) || raw.length !== 3) return null;
  const rows: [number, number, number, number, number, number][] = [];
  for (const row of raw) {
    if (
      !Array.isArray(row) ||
      row.length !== 6 ||
      !row.every((v) => typeof v === "number" && Number.isFinite(v))
    ) {
      return null;
    }
    rows.push([
      row[0] as number,
      row[1] as number,
      row[2] as number,
      row[3] as number,
      row[4] as number,
      row[5] as number,
    ]);
  }
  return [rows[0]!, rows[1]!, rows[2]!];
}

export function parsePermittivityUpper6(raw: unknown): PermittivityUpper6 | null {
  if (
    !Array.isArray(raw) ||
    raw.length !== 6 ||
    !raw.every((v) => typeof v === "number" && Number.isFinite(v))
  ) {
    return null;
  }
  return [
    raw[0] as number,
    raw[1] as number,
    raw[2] as number,
    raw[3] as number,
    raw[4] as number,
    raw[5] as number,
  ];
}

export function parseCrystalRotationSo3(raw: unknown): Matrix3x3 | null {
  if (
    !Array.isArray(raw) ||
    raw.length !== 3 ||
    !raw.every(
      (row) =>
        Array.isArray(row) &&
        row.length === 3 &&
        row.every((v) => typeof v === "number" && Number.isFinite(v)),
    )
  ) {
    return null;
  }
  return [
    [raw[0][0] as number, raw[0][1] as number, raw[0][2] as number],
    [raw[1][0] as number, raw[1][1] as number, raw[1][2] as number],
    [raw[2][0] as number, raw[2][1] as number, raw[2][2] as number],
  ];
}

export function findScenePiezoelectricModule(
  scene: SceneResource | null | undefined,
  objectId: string | null | undefined,
): Record<string, unknown> | null {
  if (!scene || !objectId || !Array.isArray(scene.piezoelectric_modules)) return null;
  for (const entry of scene.piezoelectric_modules) {
    if (
      entry &&
      typeof entry === "object" &&
      !Array.isArray(entry) &&
      (entry as Record<string, unknown>).object_id === objectId
    ) {
      return entry as Record<string, unknown>;
    }
  }
  return null;
}

export function buildCanonicalPiezoelectricModuleIR(
  objectId: string,
  input: {
    readonly eVoigtCPerM2: PiezoEVoigt3x6;
    readonly epsilonSUpperFPerM: PermittivityUpper6;
    readonly freeChargeDensityCPerM3: number;
    readonly crystalRotationSo3?: Matrix3x3 | null;
  },
  existingModule?: Record<string, unknown> | null,
): JsonObject {
  const rotationIr: JsonValue | undefined =
    "crystalRotationSo3" in input
      ? input.crystalRotationSo3 != null
        ? (input.crystalRotationSo3.map((row) => [...row]) as JsonValue)
        : undefined
      : existingModule?.crystal_rotation_so3 != null
        ? (existingModule.crystal_rotation_so3 as JsonValue)
        : undefined;

  return {
    id:
      typeof existingModule?.id === "string" && existingModule.id.trim().length > 0
        ? existingModule.id
        : `${objectId}_piezoelectric`,
    object_id: objectId,
    e_voigt_c_per_m2: clonePiezoEVoigt(input.eVoigtCPerM2),
    epsilon_s_upper_f_per_m: clonePermittivityUpper6(input.epsilonSUpperFPerM),
    free_charge_density_c_per_m3: Number.isFinite(input.freeChargeDensityCPerM3)
      ? input.freeChargeDensityCPerM3
      : 0,
    ...(rotationIr !== undefined ? { crystal_rotation_so3: rotationIr } : {}),
  };
}

/** Match the active e_voigt & epsilon_s tensors to a verified SI preset id, or return `"custom"`. */
export function matchPiezoelectricPresetId(
  eVoigt: PiezoEVoigt3x6,
  epsUpper: PermittivityUpper6,
  crystalRotationSo3: Matrix3x3 | null | undefined,
): PiezoelectricPresetId | "custom" {
  const approx = (a: number, b: number, rel = 1e-6) =>
    Math.abs(a - b) <= rel * Math.max(1e-18, Math.abs(a), Math.abs(b));
  for (const preset of PIEZOELECTRIC_PRESETS) {
    const eMatch = preset.eVoigtCPerM2.every((row, r) =>
      row.every((v, c) => approx(v, eVoigt[r]![c]!)),
    );
    const epsMatch = preset.epsilonSUpperFPerM.every((v, i) => approx(v, epsUpper[i]!));
    if (!eMatch || !epsMatch) continue;
    if (preset.crystalRotationSo3 === null && crystalRotationSo3 == null) {
      return preset.id;
    }
    if (preset.crystalRotationSo3 !== null && crystalRotationSo3 != null) {
      const rotMatch = preset.crystalRotationSo3.every((row, r) =>
        row.every((v, c) => approx(v, crystalRotationSo3[r]![c]!, 1e-5)),
      );
      if (rotMatch) return preset.id;
    }
  }
  return "custom";
}
