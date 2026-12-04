import type {
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialLibraryEntryResource,
  MaterialMagnetoelasticKind,
  MaterialMechanicalDamping,
  MaterialPropertiesResource,
  MaterialReferenceResource,
  PublishedMaterialVersion,
  SceneMaterialSource,
} from "@/kernel/api/apiTypes";

import {
  analyzeCrystalRotationSo3,
  assembleVoigt6x6FromProperties,
  checkCholeskyBorn6x6,
  defaultVoigt21FromSymmetry,
  type Matrix3x3,
  normalizeCatalogElasticSymmetry,
  validateVoigt21Psd,
} from "./elasticMath";

export * from "./elasticMath";

export type {
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialMagnetoelasticKind,
  MaterialMechanicalDamping,
};

export type MaterialClassFilter = "all" | MaterialClass;

export const MATERIAL_CLASS_LABELS: Record<MaterialClass, string> = {
  ferromagnet: "Ferromagnet",
  magnetoelastic: "Magnetoelastic",
  elastic_solid: "Elastic Solid",
};

export const ELASTIC_SYMMETRIES: readonly MaterialElasticSymmetry[] = [
  "isotropic",
  "cubic",
  "hexagonal",
  "trigonal_3m",
  "tetragonal_4mmm",
  "orthorhombic",
  "anisotropic",
] as const;

export const ELASTIC_SYMMETRY_LABELS: Record<MaterialElasticSymmetry, string> = {
  isotropic: "Isotropic",
  cubic: "Cubic",
  hexagonal: "Hexagonal",
  trigonal_3m: "Trigonal 3m",
  tetragonal_4mmm: "Tetragonal 4/mmm",
  orthorhombic: "Orthorhombic",
  anisotropic: "Anisotropic (Voigt-21)",
};

export const ELASTIC_SYMMETRY_OPTION_LABELS: Record<MaterialElasticSymmetry, string> = {
  isotropic: "Isotropic (E, \u03bd)",
  cubic: "Cubic (C\u2081\u2081, C\u2081\u2082, C\u2084\u2084)",
  hexagonal: "Hexagonal (C\u2081\u2081, C\u2081\u2082, C\u2081\u2083, C\u2083\u2083, C\u2084\u2084)",
  trigonal_3m: "Trigonal 3m (C\u2081\u2081, C\u2081\u2082, C\u2081\u2083, C\u2081\u2084, C\u2083\u2083, C\u2084\u2084)",
  tetragonal_4mmm: "Tetragonal 4/mmm (C\u2081\u2081, C\u2081\u2082, C\u2081\u2083, C\u2083\u2083, C\u2084\u2084, C\u2086\u2086)",
  orthorhombic: "Orthorhombic (9 constants)",
  anisotropic: "General anisotropic (Voigt-21)",
};

export const MECHANICAL_DAMPING_LABELS: Record<MaterialMechanicalDamping["kind"], string> = {
  none: "None (lossless)",
  mass_proportional: "Mass-proportional (\u03b7_m)",
  kelvin_voigt: "Kelvin\u2013Voigt (viscous tensor / f\u00b7Q)",
  rayleigh: "Rayleigh (\u03b1_R M + \u03b2_R K)",
  combined: "Combined (\u03b7_m + Kelvin\u2013Voigt)",
};

export const MAGNETOELASTIC_KIND_LABELS: Record<MaterialMagnetoelasticKind, string> = {
  isotropic: "Isotropic",
  cubic: "Cubic",
  hexagonal: "Hexagonal",
};

export const ANISOTROPY_REFERENCE_LABELS: Record<MaterialAnisotropyReference, string> = {
  stress_free: "Stress-free",
  clamped: "Clamped",
};

export type MaterialPropertyKey = "Ms" | "Aex" | "alpha" | "Dind" | "Dbulk";
export type MaterialPropertyUnit = "A/m" | "J/m" | "1" | "J/m²";

export interface MaterialPropertyField {
  readonly key: MaterialPropertyKey;
  readonly label: string;
  readonly unit: MaterialPropertyUnit;
}

export const MATERIAL_PROPERTY_FIELDS: readonly MaterialPropertyField[] = [
  { key: "Ms", label: "Ms", unit: "A/m" },
  { key: "Aex", label: "Aex", unit: "J/m" },
  { key: "alpha", label: "alpha", unit: "1" },
  { key: "Dind", label: "Dind", unit: "J/m²" },
  { key: "Dbulk", label: "Dbulk", unit: "J/m²" },
];

export type MaterialPropertiesDraft = Record<MaterialPropertyKey, string>;

export type MaterialPropertiesDraftResult =
  | { properties: MaterialPropertiesResource }
  | { error: string; field: MaterialPropertyKey };

const DECIMAL_NUMBER = /^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/;

/** Drafts use SI values, with absence represented separately from numeric zero. */
export function materialPropertiesFromDraft(
  draft: MaterialPropertiesDraft,
): MaterialPropertiesDraftResult {
  const properties: MaterialPropertiesResource = {
    Ms: null,
    Aex: null,
    alpha: 0,
    Dind: null,
    Dbulk: null,
  };
  for (const { key, label } of MATERIAL_PROPERTY_FIELDS) {
    const text = draft[key].trim();
    if (!text) {
      if (key === "alpha") return { error: "alpha is required.", field: key };
      continue;
    }
    const value = Number(text);
    if (!DECIMAL_NUMBER.test(text) || !Number.isFinite(value)) {
      return { error: `${label} must be a finite decimal SI value.`, field: key };
    }
    if (key === "Ms" && value <= 0) {
      return { error: "Ms must be greater than 0 A/m.", field: key };
    }
    if ((key === "Aex" || key === "alpha") && value < 0) {
      return { error: `${label} must be zero or greater.`, field: key };
    }
    properties[key] = value;
  }
  return { properties };
}

export function materialPropertiesToDraft(
  properties: Readonly<MaterialPropertiesResource>,
): MaterialPropertiesDraft {
  const numberText = (value: number | null | undefined): string =>
    typeof value === "number" && Number.isFinite(value) ? String(value) : "";
  return {
    Ms: numberText(properties.Ms),
    Aex: numberText(properties.Aex),
    alpha: numberText(properties.alpha),
    Dind: numberText(properties.Dind),
    Dbulk: numberText(properties.Dbulk),
  };
}

export function resolveMaterialClass(
  entryOrSource?: {
    material_class?: MaterialClass | string | null;
    properties?: Readonly<MaterialPropertiesResource> | null;
  } | null,
): MaterialClass {
  const raw = entryOrSource?.material_class;
  if (raw === "ferromagnet" || raw === "magnetoelastic" || raw === "elastic_solid") {
    return raw;
  }
  return "ferromagnet";
}

export function isMagneticMaterialClass(materialClass: MaterialClass): boolean {
  return materialClass !== "elastic_solid";
}

export function normalizeElasticSymmetry(raw: unknown): MaterialElasticSymmetry | null {
  return normalizeCatalogElasticSymmetry(raw);
}

export const STIFFNESS_PROPERTY_KEYS = [
  "youngs_modulus_pa",
  "poissons_ratio",
  "c11_pa",
  "c12_pa",
  "c44_pa",
  "c13_pa",
  "c33_pa",
  "c14_pa",
  "c22_pa",
  "c23_pa",
  "c55_pa",
  "c66_pa",
  "voigt_21_pa",
] as const;

export type StiffnessPropertyKey = (typeof STIFFNESS_PROPERTY_KEYS)[number];

export const ALLOWED_STIFFNESS_KEYS_BY_SYMMETRY: Record<
  MaterialElasticSymmetry,
  readonly StiffnessPropertyKey[]
> = {
  isotropic: ["youngs_modulus_pa", "poissons_ratio"],
  cubic: ["c11_pa", "c12_pa", "c44_pa"],
  hexagonal: ["c11_pa", "c12_pa", "c13_pa", "c33_pa", "c44_pa"],
  trigonal_3m: ["c11_pa", "c12_pa", "c13_pa", "c14_pa", "c33_pa", "c44_pa"],
  tetragonal_4mmm: ["c11_pa", "c12_pa", "c13_pa", "c33_pa", "c44_pa", "c66_pa"],
  orthorhombic: [
    "c11_pa",
    "c12_pa",
    "c13_pa",
    "c22_pa",
    "c23_pa",
    "c33_pa",
    "c44_pa",
    "c55_pa",
    "c66_pa",
  ],
  anisotropic: ["voigt_21_pa"],
};

const ELASTIC_PROPERTY_KEYS = [
  "density_kg_m3",
  "elastic_symmetry",
  ...STIFFNESS_PROPERTY_KEYS,
  "crystal_rotation_so3",
  "mechanical_damping_eta_m_per_s",
  "mechanical_damping",
] as const;

const MAGNETOELASTIC_PROPERTY_KEYS = [
  "magnetoelastic_kind",
  "b1_j_m3",
  "b2_j_m3",
  "b3_j_m3",
  "b4_j_m3",
  "lambda_s",
  "lambda_100",
  "lambda_111",
  "anisotropy_reference",
  "include_lattice_rotation",
] as const;

export const MECHANICAL_PROPERTY_KEYS = ELASTIC_PROPERTY_KEYS;

export function hasElasticProperties(
  properties: Readonly<MaterialPropertiesResource> | null | undefined,
): boolean {
  if (!properties) return false;
  return ELASTIC_PROPERTY_KEYS.some((key) => properties[key] != null);
}

export function hasMagnetoelasticProperties(
  properties: Readonly<MaterialPropertiesResource> | null | undefined,
): boolean {
  if (!properties) return false;
  return MAGNETOELASTIC_PROPERTY_KEYS.some((key) => properties[key] != null);
}

export interface ElasticConstantsInput {
  readonly youngs_modulus_pa?: number | null;
  readonly poissons_ratio?: number | null;
  readonly c11_pa?: number | null;
  readonly c12_pa?: number | null;
  readonly c44_pa?: number | null;
  readonly c13_pa?: number | null;
  readonly c33_pa?: number | null;
  readonly c14_pa?: number | null;
  readonly c22_pa?: number | null;
  readonly c23_pa?: number | null;
  readonly c55_pa?: number | null;
  readonly c66_pa?: number | null;
  readonly voigt_21_pa?: readonly number[] | null;
}

export const MECHANICAL_AND_MAGNETOELASTIC_PROPERTY_KEYS = [
  ...ELASTIC_PROPERTY_KEYS,
  ...MAGNETOELASTIC_PROPERTY_KEYS,
] as const;

export function stripMechanicalAndMagnetoelasticProperties(
  properties: Readonly<MaterialPropertiesResource> | null | undefined,
): MaterialPropertiesResource {
  const cleaned: Record<string, unknown> = { ...(properties ?? {}) };
  for (const key of MECHANICAL_AND_MAGNETOELASTIC_PROPERTY_KEYS) {
    delete cleaned[key];
  }
  return cleaned as MaterialPropertiesResource;
}

function finiteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function cloneMatrix3x3OrNull(
  raw: readonly (readonly number[])[] | null | undefined,
): Matrix3x3 | null {
  if (
    !Array.isArray(raw) ||
    raw.length !== 3 ||
    raw.some((row) => !Array.isArray(row) || row.length !== 3)
  ) {
    return null;
  }
  return [
    [raw[0]![0]!, raw[0]![1]!, raw[0]![2]!],
    [raw[1]![0]!, raw[1]![1]!, raw[1]![2]!],
    [raw[2]![0]!, raw[2]![1]!, raw[2]![2]!],
  ];
}

function cloneDamping(damping: MaterialMechanicalDamping): MaterialMechanicalDamping {
  switch (damping.kind) {
    case "none":
      return { kind: "none" };
    case "mass_proportional":
      return { kind: "mass_proportional", eta_m_per_s: damping.eta_m_per_s };
    case "kelvin_voigt":
      return {
        kind: "kelvin_voigt",
        ...(Array.isArray(damping.viscosity_voigt_pa_s)
          ? { viscosity_voigt_pa_s: [...damping.viscosity_voigt_pa_s] }
          : {}),
        ...(damping.fq_longitudinal_hz != null
          ? { fq_longitudinal_hz: damping.fq_longitudinal_hz }
          : {}),
        ...(damping.fq_transverse_hz != null
          ? { fq_transverse_hz: damping.fq_transverse_hz }
          : {}),
      };
    case "rayleigh":
      return {
        kind: "rayleigh",
        alpha_r_per_s: damping.alpha_r_per_s,
        beta_r_s: damping.beta_r_s,
      };
    case "combined":
      return {
        kind: "combined",
        eta_m_per_s: damping.eta_m_per_s,
        viscosity_voigt_pa_s: [...damping.viscosity_voigt_pa_s],
      };
  }
}

export function cloneMaterialProperties(
  properties: Readonly<MaterialPropertiesResource>,
): MaterialPropertiesResource {
  const cloned: MaterialPropertiesResource = { ...properties };
  if (Array.isArray(properties.voigt_21_pa)) {
    cloned.voigt_21_pa = [...properties.voigt_21_pa];
  }
  if (Array.isArray(properties.crystal_rotation_so3)) {
    cloned.crystal_rotation_so3 = properties.crystal_rotation_so3.map((row) => [...row]);
  }
  if (properties.mechanical_damping) {
    cloned.mechanical_damping = cloneDamping(properties.mechanical_damping);
  }
  return cloned;
}

/* ── Mechanical Damping Resolution, Validation & Canonicalization (Section 2.2 & 3.4) ── */

export function validateMaterialMechanicalDamping(
  damping: MaterialMechanicalDamping,
): string | null {
  switch (damping.kind) {
    case "none":
      return null;
    case "mass_proportional":
      if (!finiteNumber(damping.eta_m_per_s) || damping.eta_m_per_s < 0) {
        return "Mass-proportional damping \u03b7_m must be finite and >= 0 s\u207b\u00b9.";
      }
      return null;
    case "kelvin_voigt": {
      const hasVisc = damping.viscosity_voigt_pa_s != null;
      const hasFqL = damping.fq_longitudinal_hz != null;
      const hasFqT = damping.fq_transverse_hz != null;
      const hasAnyFq = hasFqL || hasFqT;
      if (hasVisc && hasAnyFq) {
        return "Kelvin\u2013Voigt damping requires either viscosity_voigt_pa_s OR (fq_longitudinal_hz, fq_transverse_hz), not both.";
      }
      if (!hasVisc && !hasAnyFq) {
        return "Kelvin\u2013Voigt damping requires either viscosity_voigt_pa_s (21 entries) or both fq_longitudinal_hz and fq_transverse_hz.";
      }
      if (hasVisc) {
        const psd = validateVoigt21Psd(damping.viscosity_voigt_pa_s!);
        return psd.ok ? null : psd.error;
      }
      if (!hasFqL || !hasFqT) {
        return "Kelvin\u2013Voigt Akhiezer f\u00b7Q mode requires both fq_longitudinal_hz and fq_transverse_hz.";
      }
      if (!finiteNumber(damping.fq_longitudinal_hz) || damping.fq_longitudinal_hz <= 0) {
        return "fq_longitudinal_hz must be finite and > 0 Hz.";
      }
      if (!finiteNumber(damping.fq_transverse_hz) || damping.fq_transverse_hz <= 0) {
        return "fq_transverse_hz must be finite and > 0 Hz.";
      }
      return null;
    }
    case "rayleigh":
      if (!finiteNumber(damping.alpha_r_per_s) || damping.alpha_r_per_s < 0) {
        return "Rayleigh \u03b1_R must be finite and >= 0 s\u207b\u00b9.";
      }
      if (!finiteNumber(damping.beta_r_s) || damping.beta_r_s < 0) {
        return "Rayleigh \u03b2_R must be finite and >= 0 s.";
      }
      return null;
    case "combined": {
      if (!finiteNumber(damping.eta_m_per_s) || damping.eta_m_per_s < 0) {
        return "Combined damping \u03b7_m must be finite and >= 0 s\u207b\u00b9.";
      }
      const psd = validateVoigt21Psd(damping.viscosity_voigt_pa_s);
      return psd.ok ? null : psd.error;
    }
  }
}

export function resolveMaterialMechanicalDampingChecked(
  properties: Readonly<MaterialPropertiesResource> | null | undefined,
):
  | { readonly ok: true; readonly damping: MaterialMechanicalDamping }
  | { readonly ok: false; readonly error: string } {
  const eta = properties?.mechanical_damping_eta_m_per_s;
  const md = properties?.mechanical_damping;

  if (eta != null && md != null) {
    if (!finiteNumber(eta) || eta < 0) {
      return { ok: false, error: "Mechanical damping \u03b7 must be zero or greater." };
    }
    const mdError = validateMaterialMechanicalDamping(md);
    if (mdError) return { ok: false, error: mdError };

    const isCompatibleNone = md.kind === "none" && eta === 0;
    const isCompatibleMassProp =
      md.kind === "mass_proportional" &&
      Math.abs(eta - md.eta_m_per_s) <=
        1e-12 * Math.max(Math.abs(eta), Math.abs(md.eta_m_per_s)) + 1e-15;
    if (!isCompatibleNone && !isCompatibleMassProp) {
      return {
        ok: false,
        error: "conflicting mechanical_damping and mechanical_damping_eta_m_per_s; specify only one",
      };
    }
    return {
      ok: true,
      damping:
        md.kind === "mass_proportional" && md.eta_m_per_s === 0 ? { kind: "none" } : cloneDamping(md),
    };
  }

  if (md != null) {
    const mdError = validateMaterialMechanicalDamping(md);
    if (mdError) return { ok: false, error: mdError };
    return { ok: true, damping: cloneDamping(md) };
  }

  if (eta != null) {
    if (!finiteNumber(eta) || eta < 0) {
      return { ok: false, error: "Mechanical damping \u03b7 must be zero or greater." };
    }
    return {
      ok: true,
      damping: eta > 0 ? { kind: "mass_proportional", eta_m_per_s: eta } : { kind: "none" },
    };
  }

  return { ok: true, damping: { kind: "none" } };
}

export function resolveMaterialMechanicalDamping(
  properties: Readonly<MaterialPropertiesResource> | null | undefined,
): MaterialMechanicalDamping {
  const resolved = resolveMaterialMechanicalDampingChecked(properties);
  if (resolved.ok) return resolved.damping;
  if (properties?.mechanical_damping) return cloneDamping(properties.mechanical_damping);
  const eta = properties?.mechanical_damping_eta_m_per_s;
  if (finiteNumber(eta) && eta > 0) {
    return { kind: "mass_proportional", eta_m_per_s: eta };
  }
  return { kind: "none" };
}

/** Canonical wire properties for damping (Section 2.2(2)). */
export function canonicalDampingProperties(
  damping: MaterialMechanicalDamping,
): Pick<MaterialPropertiesResource, "mechanical_damping_eta_m_per_s" | "mechanical_damping"> {
  switch (damping.kind) {
    case "none":
      return {};
    case "mass_proportional":
      return finiteNumber(damping.eta_m_per_s) && damping.eta_m_per_s > 0
        ? { mechanical_damping_eta_m_per_s: damping.eta_m_per_s }
        : {};
    case "kelvin_voigt":
    case "rayleigh":
    case "combined":
      return { mechanical_damping: cloneDamping(damping) };
  }
}

export function formatMechanicalDampingSummary(
  propertiesOrDamping: Readonly<MaterialPropertiesResource> | MaterialMechanicalDamping | null | undefined,
): string {
  const damping: MaterialMechanicalDamping =
    propertiesOrDamping && "kind" in propertiesOrDamping
      ? propertiesOrDamping
      : resolveMaterialMechanicalDamping(propertiesOrDamping);
  switch (damping.kind) {
    case "none":
      return "None (lossless)";
    case "mass_proportional":
      return damping.eta_m_per_s > 0
        ? `\u03b7_m = ${damping.eta_m_per_s} s\u207b\u00b9`
        : "None (lossless)";
    case "kelvin_voigt":
      if (damping.fq_longitudinal_hz != null && damping.fq_transverse_hz != null) {
        return `Kelvin\u2013Voigt (fQ_L = ${damping.fq_longitudinal_hz.toExponential(2)} Hz, fQ_T = ${damping.fq_transverse_hz.toExponential(2)} Hz)`;
      }
      return "Kelvin\u2013Voigt (Voigt-21)";
    case "rayleigh":
      return `Rayleigh (\u03b1_R = ${damping.alpha_r_per_s.toExponential(2)} s\u207b\u00b9, \u03b2_R = ${damping.beta_r_s.toExponential(2)} s)`;
    case "combined":
      return `Combined (\u03b7_m = ${damping.eta_m_per_s} s\u207b\u00b9, Voigt-21)`;
  }
}

/* ── Born Elastic Stability (All 7 Crystal Symmetries via 6x6 Cholesky) ── */

function algebraicDiagnosticHint(
  symmetry: MaterialElasticSymmetry,
  values: ElasticConstantsInput,
): string | null {
  switch (symmetry) {
    case "isotropic": {
      const E = values.youngs_modulus_pa;
      const nu = values.poissons_ratio;
      if (!finiteNumber(E) || E <= 0) {
        return "Born stability (isotropic) requires Young's modulus E > 0 Pa.";
      }
      if (!finiteNumber(nu) || nu <= -1.0 || nu >= 0.5) {
        return "Born stability (isotropic) requires Poisson's ratio -1 < \u03bd < 0.5.";
      }
      return null;
    }
    case "cubic": {
      const { c11_pa: c11, c12_pa: c12, c44_pa: c44 } = values;
      if (!finiteNumber(c11) || !finiteNumber(c12) || !finiteNumber(c44)) {
        return "Born stability (cubic) requires finite C11, C12, and C44.";
      }
      if (c11 - c12 <= 0) return "Born stability (cubic) requires C11 - C12 > 0.";
      if (c11 + 2 * c12 <= 0) return "Born stability (cubic) requires C11 + 2\u00b7C12 > 0.";
      if (c44 <= 0) return "Born stability (cubic) requires shear modulus C44 > 0.";
      return null;
    }
    case "hexagonal": {
      const { c11_pa: c11, c12_pa: c12, c13_pa: c13, c33_pa: c33, c44_pa: c44 } = values;
      if (
        !finiteNumber(c11) ||
        !finiteNumber(c12) ||
        !finiteNumber(c13) ||
        !finiteNumber(c33) ||
        !finiteNumber(c44)
      ) {
        return "Born stability (hexagonal) requires finite C11, C12, C13, C33, and C44.";
      }
      if (c11 <= Math.abs(c12)) return "Born stability (hexagonal) requires C11 > |C12|.";
      if (c33 <= 0) return "Born stability (hexagonal) requires C33 > 0.";
      if (c44 <= 0) return "Born stability (hexagonal) requires C44 > 0.";
      if ((c11 + c12) * c33 <= 2 * c13 * c13) {
        return "Born stability (hexagonal) requires (C11 + C12)\u00b7C33 > 2\u00b7C13\u00b2.";
      }
      return null;
    }
    case "trigonal_3m": {
      const {
        c11_pa: c11,
        c12_pa: c12,
        c13_pa: c13,
        c14_pa: c14,
        c33_pa: c33,
        c44_pa: c44,
      } = values;
      if (
        !finiteNumber(c11) ||
        !finiteNumber(c12) ||
        !finiteNumber(c13) ||
        !finiteNumber(c14) ||
        !finiteNumber(c33) ||
        !finiteNumber(c44)
      ) {
        return "Born stability (trigonal 3m) requires finite C11, C12, C13, C14, C33, and C44.";
      }
      if (c11 <= Math.abs(c12)) return "Born stability (trigonal 3m) requires C11 > |C12|.";
      if (c33 <= 0) return "Born stability (trigonal 3m) requires C33 > 0.";
      if (c44 <= 0) return "Born stability (trigonal 3m) requires C44 > 0.";
      if ((c11 + c12) * c33 <= 2 * c13 * c13) {
        return "Born stability (trigonal 3m) requires (C11 + C12)\u00b7C33 > 2\u00b7C13\u00b2.";
      }
      if ((c11 - c12) * c44 <= 2 * c14 * c14) {
        return "Born stability (trigonal 3m) requires (C11 - C12)\u00b7C44 > 2\u00b7C14\u00b2.";
      }
      return null;
    }
    case "tetragonal_4mmm": {
      const {
        c11_pa: c11,
        c12_pa: c12,
        c13_pa: c13,
        c33_pa: c33,
        c44_pa: c44,
        c66_pa: c66,
      } = values;
      if (
        !finiteNumber(c11) ||
        !finiteNumber(c12) ||
        !finiteNumber(c13) ||
        !finiteNumber(c33) ||
        !finiteNumber(c44) ||
        !finiteNumber(c66)
      ) {
        return "Born stability (tetragonal 4/mmm) requires finite C11, C12, C13, C33, C44, and C66.";
      }
      if (c11 <= Math.abs(c12)) return "Born stability (tetragonal 4/mmm) requires C11 > |C12|.";
      if (c33 <= 0) return "Born stability (tetragonal 4/mmm) requires C33 > 0.";
      if (c44 <= 0) return "Born stability (tetragonal 4/mmm) requires C44 > 0.";
      if (c66 <= 0) return "Born stability (tetragonal 4/mmm) requires C66 > 0.";
      if ((c11 + c12) * c33 <= 2 * c13 * c13) {
        return "Born stability (tetragonal 4/mmm) requires (C11 + C12)\u00b7C33 > 2\u00b7C13\u00b2.";
      }
      return null;
    }
    case "orthorhombic":
    case "anisotropic":
      return null;
  }
}

/**
 * Authoritative Born elastic positive-definiteness (SPD) gate for all 7 crystal symmetries,
 * executing exact 6x6 FP64 Cholesky decomposition with descriptive symmetry hints on failure.
 */
export function validateElasticBornStability(
  symmetry: MaterialElasticSymmetry | "trigonal3m" | "tetragonal4mmm" | "anisotropic_voigt21" | "anisotropic_voigt_21" | "general_anisotropic",
  values: ElasticConstantsInput,
): string | null {
  const normalizedSymmetry = normalizeCatalogElasticSymmetry(symmetry);
  if (!normalizedSymmetry) {
    return `Unsupported elastic symmetry "${String(symmetry)}".`;
  }
  const assembled = assembleVoigt6x6FromProperties({
    elastic_symmetry: normalizedSymmetry,
    youngs_modulus_pa: values.youngs_modulus_pa,
    poissons_ratio: values.poissons_ratio,
    c11_pa: values.c11_pa,
    c12_pa: values.c12_pa,
    c44_pa: values.c44_pa,
    c13_pa: values.c13_pa,
    c33_pa: values.c33_pa,
    c14_pa: values.c14_pa,
    c22_pa: values.c22_pa,
    c23_pa: values.c23_pa,
    c55_pa: values.c55_pa,
    c66_pa: values.c66_pa,
    voigt_21_pa: values.voigt_21_pa ? [...values.voigt_21_pa] : null,
  });
  if (!assembled.ok) {
    return algebraicDiagnosticHint(normalizedSymmetry, values) ?? assembled.error;
  }
  const hint = algebraicDiagnosticHint(normalizedSymmetry, values);
  const cholesky = checkCholeskyBorn6x6(assembled.matrix);
  if (hint) {
    return cholesky.ok ? hint : `${hint} (${cholesky.error})`;
  }
  if (cholesky.ok) {
    return null;
  }
  return cholesky.error;
}

export function validateBornStability(
  properties: Readonly<MaterialPropertiesResource>,
): string | null {
  const symmetry = normalizeCatalogElasticSymmetry(properties.elastic_symmetry);
  if (!symmetry) {
    return `Unsupported elastic symmetry "${String(properties.elastic_symmetry ?? "")}".`;
  }
  return validateElasticBornStability(symmetry, properties);
}

/**
 * Full class-aware material property validator mirroring Rust `validate_material_properties_for_class`.
 */
export function validateMaterialProperties(
  materialClass: MaterialClass,
  properties: Readonly<MaterialPropertiesResource>,
): { readonly field: string; readonly error: string } | null {
  if (materialClass === "ferromagnet") {
    if (hasElasticProperties(properties)) {
      return {
        field: "elastic_symmetry",
        error: "Ferromagnet materials cannot include mechanical or elastic properties.",
      };
    }
    if (hasMagnetoelasticProperties(properties)) {
      return {
        field: "magnetoelastic_kind",
        error: "Ferromagnet materials cannot include magnetoelastic coupling properties.",
      };
    }
    if (!finiteNumber(properties.alpha) || properties.alpha < 0) {
      return { field: "alpha", error: "alpha must be zero or greater." };
    }
    if (properties.Ms != null && (!finiteNumber(properties.Ms) || properties.Ms <= 0)) {
      return { field: "Ms", error: "Ms must be greater than 0 A/m." };
    }
    if (properties.Aex != null && (!finiteNumber(properties.Aex) || properties.Aex < 0)) {
      return { field: "Aex", error: "Aex must be zero or greater." };
    }
    return null;
  }

  if (materialClass === "elastic_solid") {
    if (
      properties.Ms != null ||
      properties.Aex != null ||
      properties.alpha != null ||
      properties.Dind != null ||
      properties.Dbulk != null
    ) {
      return {
        field: "Ms",
        error: "Elastic solid materials cannot include magnetic properties.",
      };
    }
    if (hasMagnetoelasticProperties(properties)) {
      return {
        field: "magnetoelastic_kind",
        error: "Elastic solid materials cannot include magnetoelastic coupling properties.",
      };
    }
  } else {
    // magnetoelastic
    if (!finiteNumber(properties.Ms) || properties.Ms <= 0) {
      return { field: "Ms", error: "Magnetoelastic materials require Ms > 0 A/m." };
    }
    if (!finiteNumber(properties.Aex) || properties.Aex < 0) {
      return { field: "Aex", error: "Magnetoelastic materials require Aex >= 0 J/m." };
    }
    if (!finiteNumber(properties.alpha) || properties.alpha < 0) {
      return { field: "alpha", error: "alpha must be zero or greater." };
    }
  }

  // Mechanical section (elastic_solid + magnetoelastic)
  if (!finiteNumber(properties.density_kg_m3) || properties.density_kg_m3 <= 0) {
    return { field: "density_kg_m3", error: "Density \u03c1 must be greater than 0 kg/m\u00b3." };
  }
  const symmetry = normalizeCatalogElasticSymmetry(properties.elastic_symmetry);
  if (!symmetry) {
    return { field: "elastic_symmetry", error: "Valid elastic_symmetry is required." };
  }
  const allowedKeys = new Set<string>(ALLOWED_STIFFNESS_KEYS_BY_SYMMETRY[symmetry]);
  for (const key of STIFFNESS_PROPERTY_KEYS) {
    if (!allowedKeys.has(key) && properties[key] != null) {
      return {
        field: key,
        error: `Property "${key}" is not allowed for elastic symmetry "${symmetry}".`,
      };
    }
  }
  const bornError = validateElasticBornStability(symmetry, properties);
  if (bornError) {
    return {
      field:
        symmetry === "isotropic"
          ? "youngs_modulus_pa"
          : symmetry === "anisotropic"
            ? "voigt_21_pa"
            : "c11_pa",
      error: bornError,
    };
  }

  if (properties.crystal_rotation_so3 != null) {
    const so3 = analyzeCrystalRotationSo3(properties.crystal_rotation_so3);
    if (!so3.valid) {
      return {
        field: "crystal_rotation_so3",
        error: so3.error ?? "Invalid crystal_rotation_so3 matrix.",
      };
    }
  }

  const dampingCheck = resolveMaterialMechanicalDampingChecked(properties);
  if (!dampingCheck.ok) {
    return { field: "mechanical_damping", error: dampingCheck.error };
  }

  if (materialClass === "magnetoelastic") {
    const kind = properties.magnetoelastic_kind;
    if (!kind) {
      return { field: "magnetoelastic_kind", error: "Magnetoelastic coupling law is required." };
    }
    if (kind === "isotropic") {
      if (symmetry !== "isotropic") {
        return {
          field: "elastic_symmetry",
          error: "Isotropic magnetoelastic coupling requires isotropic elastic symmetry.",
        };
      }
      if (!finiteNumber(properties.lambda_s)) {
        return { field: "lambda_s", error: "Isotropic magnetoelastic coupling requires \u03bb_s." };
      }
    } else if (kind === "cubic") {
      const hasB1OrLambda = finiteNumber(properties.b1_j_m3) !== finiteNumber(properties.lambda_100);
      const hasB2OrLambda = finiteNumber(properties.b2_j_m3) !== finiteNumber(properties.lambda_111);
      if (!hasB1OrLambda || !hasB2OrLambda) {
        return {
          field: "b1_j_m3",
          error: "Cubic magnetoelastic coupling requires B1/\u03bb_100 and B2/\u03bb_111 (one per axis).",
        };
      }
      if (
        (finiteNumber(properties.lambda_100) || finiteNumber(properties.lambda_111)) &&
        symmetry !== "cubic" &&
        symmetry !== "isotropic"
      ) {
        return {
          field: "elastic_symmetry",
          error: "Cubic magnetostriction constants \u03bb_100/\u03bb_111 require cubic or isotropic elastic symmetry.",
        };
      }
    } else if (kind === "hexagonal") {
      if (
        !finiteNumber(properties.b1_j_m3) ||
        !finiteNumber(properties.b2_j_m3) ||
        !finiteNumber(properties.b3_j_m3) ||
        !finiteNumber(properties.b4_j_m3)
      ) {
        return {
          field: "b1_j_m3",
          error: "Hexagonal magnetoelastic coupling requires B1, B2, B3, and B4.",
        };
      }
    }
  }

  return null;
}

/* ── Class-Aware Draft Serialization / Hydration (MaterialLibraryDialog & PanelModel) ── */

export interface MaterialClassPropertyDraft extends MaterialPropertiesDraft {
  density_kg_m3: string;
  elastic_symmetry: MaterialElasticSymmetry;
  youngs_modulus_pa: string;
  poissons_ratio: string;
  c11_pa: string;
  c12_pa: string;
  c44_pa: string;
  c13_pa: string;
  c33_pa: string;
  c14_pa: string;
  c22_pa: string;
  c23_pa: string;
  c55_pa: string;
  c66_pa: string;
  voigt_21_pa: number[];
  crystal_rotation_so3: Matrix3x3 | null;
  mechanical_damping_eta_m_per_s: string;
  mechanical_damping: MaterialMechanicalDamping;
  magnetoelastic_kind: MaterialMagnetoelasticKind;
  b1_j_m3: string;
  b2_j_m3: string;
  b3_j_m3: string;
  b4_j_m3: string;
  lambda_s: string;
  lambda_100: string;
  lambda_111: string;
  anisotropy_reference: MaterialAnisotropyReference;
  include_lattice_rotation: boolean;
}

export type MaterialClassPropertiesDraftResult =
  | { properties: MaterialPropertiesResource }
  | { error: string; field: string };

function normalizeElasticSymmetryOrDefault(value: unknown): MaterialElasticSymmetry {
  return normalizeCatalogElasticSymmetry(value) ?? "cubic";
}

function normalizeMagnetoelasticKind(value: unknown): MaterialMagnetoelasticKind {
  if (value === "isotropic" || value === "cubic" || value === "hexagonal") {
    return value;
  }
  return "cubic";
}

function normalizeAnisotropyReference(value: unknown): MaterialAnisotropyReference {
  return value === "clamped" ? "clamped" : "stress_free";
}

export function materialClassPropertiesToDraft(
  _materialClass: MaterialClass,
  properties: Readonly<MaterialPropertiesResource>,
): MaterialClassPropertyDraft {
  const numberText = (value: number | null | undefined): string =>
    typeof value === "number" && Number.isFinite(value) ? String(value) : "";
  const resolvedDamping = resolveMaterialMechanicalDamping(properties);
  const etaText =
    resolvedDamping.kind === "mass_proportional"
      ? numberText(resolvedDamping.eta_m_per_s)
      : numberText(properties.mechanical_damping_eta_m_per_s);
  const voigt21 =
    Array.isArray(properties.voigt_21_pa) && properties.voigt_21_pa.length === 21
      ? [...properties.voigt_21_pa]
      : defaultVoigt21FromSymmetry(properties);

  return {
    ...materialPropertiesToDraft(properties),
    density_kg_m3: numberText(properties.density_kg_m3),
    elastic_symmetry: normalizeElasticSymmetryOrDefault(properties.elastic_symmetry),
    youngs_modulus_pa: numberText(properties.youngs_modulus_pa),
    poissons_ratio: numberText(properties.poissons_ratio),
    c11_pa: numberText(properties.c11_pa),
    c12_pa: numberText(properties.c12_pa),
    c44_pa: numberText(properties.c44_pa),
    c13_pa: numberText(properties.c13_pa),
    c33_pa: numberText(properties.c33_pa),
    c14_pa: numberText(properties.c14_pa),
    c22_pa: numberText(properties.c22_pa),
    c23_pa: numberText(properties.c23_pa),
    c55_pa: numberText(properties.c55_pa),
    c66_pa: numberText(properties.c66_pa),
    voigt_21_pa: voigt21,
    crystal_rotation_so3: cloneMatrix3x3OrNull(properties.crystal_rotation_so3),
    mechanical_damping_eta_m_per_s: etaText,
    mechanical_damping: resolvedDamping,
    magnetoelastic_kind: normalizeMagnetoelasticKind(properties.magnetoelastic_kind),
    b1_j_m3: numberText(properties.b1_j_m3),
    b2_j_m3: numberText(properties.b2_j_m3),
    b3_j_m3: numberText(properties.b3_j_m3),
    b4_j_m3: numberText(properties.b4_j_m3),
    lambda_s: numberText(properties.lambda_s),
    lambda_100: numberText(properties.lambda_100),
    lambda_111: numberText(properties.lambda_111),
    anisotropy_reference: normalizeAnisotropyReference(properties.anisotropy_reference),
    include_lattice_rotation: properties.include_lattice_rotation ?? true,
  };
}

function parseOptionalDecimal(
  raw: string,
  field: string,
  label: string,
): { value: number | null } | { error: string; field: string } {
  const text = raw.trim();
  if (!text) return { value: null };
  const value = Number(text);
  if (!DECIMAL_NUMBER.test(text) || !Number.isFinite(value)) {
    return { error: `${label} must be a finite decimal SI value.`, field };
  }
  return { value };
}

function parseRequiredDecimal(
  raw: string,
  field: string,
  label: string,
): { value: number } | { error: string; field: string } {
  const parsed = parseOptionalDecimal(raw, field, label);
  if ("error" in parsed) return parsed;
  if (parsed.value === null) {
    return { error: `${label} is required.`, field };
  }
  return { value: parsed.value };
}

function parseElasticSectionFromDraft(
  draft: MaterialClassPropertyDraft,
): { properties: Partial<MaterialPropertiesResource> } | { error: string; field: string } {
  const rhoParsed = parseRequiredDecimal(draft.density_kg_m3, "density_kg_m3", "Density \u03c1");
  if ("error" in rhoParsed) return rhoParsed;
  if (rhoParsed.value <= 0) {
    return { error: "Density \u03c1 must be greater than 0 kg/m\u00b3.", field: "density_kg_m3" };
  }

  let resolvedDamping: MaterialMechanicalDamping = draft.mechanical_damping ?? { kind: "none" };
  // Legacy callers editing only `mechanical_damping_eta_m_per_s` keep working seamlessly
  if (
    resolvedDamping.kind === "none" &&
    typeof draft.mechanical_damping_eta_m_per_s === "string" &&
    draft.mechanical_damping_eta_m_per_s.trim().length > 0
  ) {
    const etaParsed = parseOptionalDecimal(
      draft.mechanical_damping_eta_m_per_s,
      "mechanical_damping_eta_m_per_s",
      "Mechanical damping \u03b7",
    );
    if ("error" in etaParsed) return etaParsed;
    if (etaParsed.value !== null && etaParsed.value < 0) {
      return {
        error: "Mechanical damping \u03b7 must be zero or greater.",
        field: "mechanical_damping_eta_m_per_s",
      };
    }
    if (etaParsed.value !== null && etaParsed.value > 0) {
      resolvedDamping = { kind: "mass_proportional", eta_m_per_s: etaParsed.value };
    }
  } else {
    const dampingError = validateMaterialMechanicalDamping(resolvedDamping);
    if (dampingError) {
      return { error: dampingError, field: "mechanical_damping" };
    }
  }

  const symmetry = draft.elastic_symmetry;
  const elasticProps: Partial<MaterialPropertiesResource> = {
    density_kg_m3: rhoParsed.value,
    elastic_symmetry: symmetry,
    ...canonicalDampingProperties(resolvedDamping),
  };

  if (symmetry === "isotropic") {
    const eParsed = parseRequiredDecimal(
      draft.youngs_modulus_pa,
      "youngs_modulus_pa",
      "Young's modulus E",
    );
    if ("error" in eParsed) return eParsed;
    const nuParsed = parseRequiredDecimal(
      draft.poissons_ratio,
      "poissons_ratio",
      "Poisson's ratio \u03bd",
    );
    if ("error" in nuParsed) return nuParsed;
    elasticProps.youngs_modulus_pa = eParsed.value;
    elasticProps.poissons_ratio = nuParsed.value;
  } else if (symmetry === "anisotropic") {
    if (!Array.isArray(draft.voigt_21_pa) || draft.voigt_21_pa.length !== 21) {
      return {
        error: "General anisotropic elasticity requires 21 upper-triangular Voigt stiffness entries.",
        field: "voigt_21_pa",
      };
    }
    for (let i = 0; i < 21; i += 1) {
      if (!finiteNumber(draft.voigt_21_pa[i])) {
        return {
          error: `Voigt entry #${i + 1} must be a finite SI value in Pa.`,
          field: "voigt_21_pa",
        };
      }
    }
    elasticProps.voigt_21_pa = [...draft.voigt_21_pa];
  } else {
    const c11 = parseRequiredDecimal(draft.c11_pa, "c11_pa", "C11");
    if ("error" in c11) return c11;
    const c12 = parseRequiredDecimal(draft.c12_pa, "c12_pa", "C12");
    if ("error" in c12) return c12;
    const c44 = parseRequiredDecimal(draft.c44_pa, "c44_pa", "C44");
    if ("error" in c44) return c44;
    elasticProps.c11_pa = c11.value;
    elasticProps.c12_pa = c12.value;
    elasticProps.c44_pa = c44.value;
    if (
      symmetry === "hexagonal" ||
      symmetry === "trigonal_3m" ||
      symmetry === "tetragonal_4mmm" ||
      symmetry === "orthorhombic"
    ) {
      const c13 = parseRequiredDecimal(draft.c13_pa, "c13_pa", "C13");
      if ("error" in c13) return c13;
      const c33 = parseRequiredDecimal(draft.c33_pa, "c33_pa", "C33");
      if ("error" in c33) return c33;
      elasticProps.c13_pa = c13.value;
      elasticProps.c33_pa = c33.value;
    }
    if (symmetry === "trigonal_3m") {
      const c14 = parseRequiredDecimal(draft.c14_pa, "c14_pa", "C14");
      if ("error" in c14) return c14;
      elasticProps.c14_pa = c14.value;
    }
    if (symmetry === "tetragonal_4mmm" || symmetry === "orthorhombic") {
      const c66 = parseRequiredDecimal(draft.c66_pa, "c66_pa", "C66");
      if ("error" in c66) return c66;
      elasticProps.c66_pa = c66.value;
    }
    if (symmetry === "orthorhombic") {
      const c22 = parseRequiredDecimal(draft.c22_pa, "c22_pa", "C22");
      if ("error" in c22) return c22;
      const c23 = parseRequiredDecimal(draft.c23_pa, "c23_pa", "C23");
      if ("error" in c23) return c23;
      const c55 = parseRequiredDecimal(draft.c55_pa, "c55_pa", "C55");
      if ("error" in c55) return c55;
      elasticProps.c22_pa = c22.value;
      elasticProps.c23_pa = c23.value;
      elasticProps.c55_pa = c55.value;
    }
  }

  const bornError = validateElasticBornStability(symmetry, elasticProps);
  if (bornError) {
    return {
      error: bornError,
      field:
        symmetry === "isotropic"
          ? "youngs_modulus_pa"
          : symmetry === "anisotropic"
            ? "voigt_21_pa"
            : "c11_pa",
    };
  }

  if (draft.crystal_rotation_so3 != null) {
    const so3 = analyzeCrystalRotationSo3(draft.crystal_rotation_so3);
    if (!so3.valid) {
      return {
        error: so3.error ?? "Invalid crystal_rotation_so3 matrix.",
        field: "crystal_rotation_so3",
      };
    }
    elasticProps.crystal_rotation_so3 = draft.crystal_rotation_so3.map((row) => [...row]);
  }

  return { properties: elasticProps };
}

function parseMagnetoelasticSectionFromDraft(
  draft: MaterialClassPropertyDraft,
): { properties: Partial<MaterialPropertiesResource> } | { error: string; field: string } {
  const kind = draft.magnetoelastic_kind;
  const melProps: Partial<MaterialPropertiesResource> = {
    magnetoelastic_kind: kind,
    anisotropy_reference: draft.anisotropy_reference,
    include_lattice_rotation: draft.include_lattice_rotation,
  };

  if (kind === "isotropic") {
    if (draft.elastic_symmetry !== "isotropic") {
      return {
        error: "Isotropic magnetoelastic coupling requires isotropic elastic symmetry.",
        field: "elastic_symmetry",
      };
    }
    const lambdaS = parseRequiredDecimal(
      draft.lambda_s,
      "lambda_s",
      "Saturation magnetostriction \u03bb_s",
    );
    if ("error" in lambdaS) return lambdaS;
    melProps.lambda_s = lambdaS.value;
    return { properties: melProps };
  }

  if (kind === "cubic") {
    const b1 = parseOptionalDecimal(draft.b1_j_m3, "b1_j_m3", "B1");
    if ("error" in b1) return b1;
    const lambda100 = parseOptionalDecimal(draft.lambda_100, "lambda_100", "\u03bb_100");
    if ("error" in lambda100) return lambda100;
    if ((b1.value === null) === (lambda100.value === null)) {
      return {
        error:
          "Cubic magnetoelastic coupling requires either B1 or \u03bb_100 (not both, not neither).",
        field: "b1_j_m3",
      };
    }

    const b2 = parseOptionalDecimal(draft.b2_j_m3, "b2_j_m3", "B2");
    if ("error" in b2) return b2;
    const lambda111 = parseOptionalDecimal(draft.lambda_111, "lambda_111", "\u03bb_111");
    if ("error" in lambda111) return lambda111;
    if ((b2.value === null) === (lambda111.value === null)) {
      return {
        error:
          "Cubic magnetoelastic coupling requires either B2 or \u03bb_111 (not both, not neither).",
        field: "b2_j_m3",
      };
    }

    if (
      (lambda100.value !== null || lambda111.value !== null) &&
      draft.elastic_symmetry !== "cubic" &&
      draft.elastic_symmetry !== "isotropic"
    ) {
      return {
        error:
          "Cubic magnetostriction constants \u03bb_100/\u03bb_111 require cubic or isotropic elastic symmetry.",
        field: "elastic_symmetry",
      };
    }

    if (b1.value !== null) melProps.b1_j_m3 = b1.value;
    if (b2.value !== null) melProps.b2_j_m3 = b2.value;
    if (lambda100.value !== null) melProps.lambda_100 = lambda100.value;
    if (lambda111.value !== null) melProps.lambda_111 = lambda111.value;
    return { properties: melProps };
  }

  // hexagonal
  const b1 = parseRequiredDecimal(draft.b1_j_m3, "b1_j_m3", "B1");
  if ("error" in b1) return b1;
  const b2 = parseRequiredDecimal(draft.b2_j_m3, "b2_j_m3", "B2");
  if ("error" in b2) return b2;
  const b3 = parseRequiredDecimal(draft.b3_j_m3, "b3_j_m3", "B3");
  if ("error" in b3) return b3;
  const b4 = parseRequiredDecimal(draft.b4_j_m3, "b4_j_m3", "B4");
  if ("error" in b4) return b4;
  melProps.b1_j_m3 = b1.value;
  melProps.b2_j_m3 = b2.value;
  melProps.b3_j_m3 = b3.value;
  melProps.b4_j_m3 = b4.value;
  return { properties: melProps };
}

export function materialClassPropertiesFromDraft(
  materialClass: MaterialClass,
  draft: MaterialClassPropertyDraft,
): MaterialClassPropertiesDraftResult {
  if (materialClass === "ferromagnet") {
    return materialPropertiesFromDraft({
      Ms: draft.Ms,
      Aex: draft.Aex,
      alpha: draft.alpha,
      Dind: draft.Dind,
      Dbulk: draft.Dbulk,
    });
  }

  if (materialClass === "elastic_solid") {
    const elastic = parseElasticSectionFromDraft(draft);
    if ("error" in elastic) return elastic;
    return {
      properties: {
        Ms: null,
        Aex: null,
        Dind: null,
        Dbulk: null,
        ...elastic.properties,
      },
    };
  }

  // magnetoelastic
  const magnetic = materialPropertiesFromDraft({
    Ms: draft.Ms,
    Aex: draft.Aex,
    alpha: draft.alpha,
    Dind: draft.Dind,
    Dbulk: draft.Dbulk,
  });
  if ("error" in magnetic) return magnetic;
  if (magnetic.properties.Ms == null || magnetic.properties.Ms <= 0) {
    return { error: "Magnetoelastic materials require Ms > 0 A/m.", field: "Ms" };
  }
  if (magnetic.properties.Aex == null || magnetic.properties.Aex < 0) {
    return { error: "Magnetoelastic materials require Aex >= 0 J/m.", field: "Aex" };
  }

  const elastic = parseElasticSectionFromDraft(draft);
  if ("error" in elastic) return elastic;
  const mel = parseMagnetoelasticSectionFromDraft(draft);
  if ("error" in mel) return mel;

  return {
    properties: {
      ...magnetic.properties,
      ...elastic.properties,
      ...mel.properties,
    },
  };
}

export function publicationRequirement(
  entryOrProperties:
    | { material_class?: MaterialClass | null; properties: Readonly<MaterialPropertiesResource> }
    | Readonly<MaterialPropertiesResource>,
): { field: string; message: string } | null {
  const isEnvelope =
    typeof entryOrProperties === "object" &&
    entryOrProperties !== null &&
    "properties" in entryOrProperties;
  const materialClass = isEnvelope ? resolveMaterialClass(entryOrProperties) : "ferromagnet";
  const properties = isEnvelope ? entryOrProperties.properties : entryOrProperties;

  if (materialClass !== "elastic_solid") {
    if (properties.Ms == null || properties.Ms <= 0) {
      return { field: "Ms", message: "Ms must be greater than 0 A/m to publish a version." };
    }
    if (properties.Aex == null || properties.Aex <= 0) {
      return { field: "Aex", message: "Aex must be greater than 0 J/m to publish a version." };
    }
  }

  const normalizedSymmetry = normalizeCatalogElasticSymmetry(properties.elastic_symmetry);
  if (materialClass === "elastic_solid" || materialClass === "magnetoelastic") {
    if (properties.density_kg_m3 == null || properties.density_kg_m3 <= 0) {
      return {
        field: "density_kg_m3",
        message: "Density \u03c1 must be greater than 0 kg/m\u00b3 to publish a version.",
      };
    }
    if (!normalizedSymmetry) {
      return {
        field: "elastic_symmetry",
        message: "Elastic symmetry and stiffness constants are required to publish a version.",
      };
    }
    const bornError = validateElasticBornStability(normalizedSymmetry, properties);
    if (bornError) {
      return {
        field:
          normalizedSymmetry === "isotropic"
            ? "youngs_modulus_pa"
            : normalizedSymmetry === "anisotropic"
              ? "voigt_21_pa"
              : "c11_pa",
        message: bornError,
      };
    }
    if (properties.crystal_rotation_so3 != null) {
      const so3 = analyzeCrystalRotationSo3(properties.crystal_rotation_so3);
      if (!so3.valid) {
        return {
          field: "crystal_rotation_so3",
          message: so3.error ?? "Invalid crystal_rotation_so3 matrix.",
        };
      }
    }
    const dampingCheck = resolveMaterialMechanicalDampingChecked(properties);
    if (!dampingCheck.ok) {
      return { field: "mechanical_damping", message: dampingCheck.error };
    }
  }

  if (materialClass === "magnetoelastic") {
    const kind = properties.magnetoelastic_kind;
    if (!kind) {
      return {
        field: "magnetoelastic_kind",
        message: "Magnetoelastic coupling law is required to publish a version.",
      };
    }
    if (kind === "isotropic") {
      if (!finiteNumber(properties.lambda_s)) {
        return {
          field: "lambda_s",
          message: "Isotropic coupling requires \u03bb_s to publish a version.",
        };
      }
      if (normalizedSymmetry !== "isotropic") {
        return {
          field: "elastic_symmetry",
          message: "Isotropic magnetoelastic coupling requires isotropic elastic symmetry.",
        };
      }
    } else if (kind === "cubic") {
      const hasB1OrLambda = finiteNumber(properties.b1_j_m3) !== finiteNumber(properties.lambda_100);
      const hasB2OrLambda = finiteNumber(properties.b2_j_m3) !== finiteNumber(properties.lambda_111);
      if (!hasB1OrLambda || !hasB2OrLambda) {
        return {
          field: "b1_j_m3",
          message:
            "Cubic magnetoelastic coupling requires B1/\u03bb_100 and B2/\u03bb_111 to publish a version.",
        };
      }
      if (
        (finiteNumber(properties.lambda_100) || finiteNumber(properties.lambda_111)) &&
        normalizedSymmetry !== "cubic" &&
        normalizedSymmetry !== "isotropic"
      ) {
        return {
          field: "elastic_symmetry",
          message:
            "Cubic magnetostriction constants \u03bb_100/\u03bb_111 require cubic or isotropic elastic symmetry.",
        };
      }
    } else if (kind === "hexagonal") {
      if (
        !finiteNumber(properties.b1_j_m3) ||
        !finiteNumber(properties.b2_j_m3) ||
        !finiteNumber(properties.b3_j_m3) ||
        !finiteNumber(properties.b4_j_m3)
      ) {
        return {
          field: "b1_j_m3",
          message:
            "Hexagonal magnetoelastic coupling requires B1, B2, B3, and B4 to publish a version.",
        };
      }
    }
  }

  return null;
}

/** A saved baseline remains sufficient after its catalog entry changes or is deleted. */
export interface MaterialSourceSnapshot {
  readonly catalog_id: string;
  readonly catalog_revision: number;
  readonly name: string;
  readonly kind: "builtin" | "custom" | "modified";
  readonly material_class?: MaterialClass;
  readonly properties: Readonly<MaterialPropertiesResource>;
  readonly references?: readonly MaterialReferenceResource[] | null;
  readonly version?: SceneMaterialSource["version"];
}

export type MaterialCatalogSelection = MaterialLibraryEntryResource | PublishedMaterialVersion;

export function copyMaterialSource(source: MaterialSourceSnapshot): SceneMaterialSource {
  return {
    catalog_id: source.catalog_id,
    catalog_revision: source.catalog_revision,
    name: source.name,
    kind: source.kind,
    ...(source.material_class && source.material_class !== "ferromagnet"
      ? { material_class: source.material_class }
      : {}),
    properties: cloneMaterialProperties(source.properties),
    references: (source.references ?? []).map((reference) => ({ ...reference })),
    ...(source.version ? { version: { ...source.version } } : {}),
  };
}

/** Published aliases name model copies; their source keeps the frozen publication name. */
export function materialCatalogSelectionSnapshot(selection: MaterialCatalogSelection) {
  if ("display_name" in selection) {
    return { name: selection.display_name, source: copyMaterialSource(selection.source) };
  }
  const source = copyMaterialSource({
    catalog_id: selection.id,
    catalog_revision: selection.revision,
    name: selection.name,
    kind: selection.kind,
    material_class: selection.material_class,
    properties: selection.properties,
    references: selection.references,
  });
  return { name: selection.name, source };
}

export type ExtendedMaterialPropertyKey =
  | (typeof ELASTIC_PROPERTY_KEYS)[number]
  | (typeof MAGNETOELASTIC_PROPERTY_KEYS)[number];

type ScalarExtendedMaterialPropertyKey = Exclude<
  ExtendedMaterialPropertyKey,
  "voigt_21_pa" | "crystal_rotation_so3" | "mechanical_damping" | "mechanical_damping_eta_m_per_s"
>;

interface ExtendedMaterialSourceField {
  readonly key: ScalarExtendedMaterialPropertyKey;
  readonly label: string;
  readonly unit: string | null;
}

const SCALAR_EXTENDED_MATERIAL_SOURCE_FIELDS: readonly ExtendedMaterialSourceField[] = [
  { key: "density_kg_m3", label: "Density \u03c1", unit: "kg/m\u00b3" },
  { key: "elastic_symmetry", label: "Elastic symmetry", unit: null },
  { key: "youngs_modulus_pa", label: "Young's modulus E", unit: "Pa" },
  { key: "poissons_ratio", label: "Poisson's ratio \u03bd", unit: "1" },
  { key: "c11_pa", label: "C11", unit: "Pa" },
  { key: "c12_pa", label: "C12", unit: "Pa" },
  { key: "c44_pa", label: "C44", unit: "Pa" },
  { key: "c13_pa", label: "C13", unit: "Pa" },
  { key: "c33_pa", label: "C33", unit: "Pa" },
  { key: "c14_pa", label: "C14", unit: "Pa" },
  { key: "c22_pa", label: "C22", unit: "Pa" },
  { key: "c23_pa", label: "C23", unit: "Pa" },
  { key: "c55_pa", label: "C55", unit: "Pa" },
  { key: "c66_pa", label: "C66", unit: "Pa" },
  { key: "magnetoelastic_kind", label: "Magnetoelastic law", unit: null },
  { key: "b1_j_m3", label: "B1", unit: "J/m\u00b3" },
  { key: "b2_j_m3", label: "B2", unit: "J/m\u00b3" },
  { key: "b3_j_m3", label: "B3", unit: "J/m\u00b3" },
  { key: "b4_j_m3", label: "B4", unit: "J/m\u00b3" },
  { key: "lambda_s", label: "\u03bb_s", unit: "1" },
  { key: "lambda_100", label: "\u03bb_100", unit: "1" },
  { key: "lambda_111", label: "\u03bb_111", unit: "1" },
  { key: "anisotropy_reference", label: "Anisotropy reference", unit: null },
  { key: "include_lattice_rotation", label: "Lattice rotation", unit: null },
];

export interface MaterialSourcePropertyChange {
  key: MaterialPropertyKey | ExtendedMaterialPropertyKey;
  label: string;
  unit: string | null;
  before: number | string | boolean | null;
  after: number | string | boolean | null;
}

export interface MaterialSourceReferenceChange {
  key: "references";
  label: "References";
  unit: null;
  before: readonly MaterialReferenceResource[];
  after: readonly MaterialReferenceResource[];
}

export type MaterialSourceChange = MaterialSourcePropertyChange | MaterialSourceReferenceChange;
export type MaterialSourceStatus = "unknown" | "unmodified" | "modified";

const REFERENCE_FIELDS = ["label", "url", "citation"] as const;

function referencesEqual(
  left: readonly MaterialReferenceResource[],
  right: readonly MaterialReferenceResource[],
): boolean {
  return (
    left.length === right.length &&
    left.every((reference, index) =>
      REFERENCE_FIELDS.every((key) => (reference[key] ?? "") === (right[index][key] ?? "")),
    )
  );
}

function numberArraysEqual(
  a: readonly number[] | null | undefined,
  b: readonly number[] | null | undefined,
): boolean {
  if (a == null && b == null) return true;
  if (a == null || b == null || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function matrices3x3Equal(
  a: readonly (readonly number[])[] | null | undefined,
  b: readonly (readonly number[])[] | null | undefined,
): boolean {
  if (a == null && b == null) return true;
  if (a == null || b == null || a.length !== b.length) return false;
  for (let r = 0; r < a.length; r += 1) {
    if (!numberArraysEqual(a[r], b[r])) return false;
  }
  return true;
}

function dampingEqual(
  a: MaterialMechanicalDamping,
  b: MaterialMechanicalDamping,
): boolean {
  const norm = (d: MaterialMechanicalDamping): MaterialMechanicalDamping =>
    d.kind === "mass_proportional" && d.eta_m_per_s === 0 ? { kind: "none" } : d;
  const la = norm(a);
  const lb = norm(b);
  if (la.kind !== lb.kind) return false;
  switch (la.kind) {
    case "none":
      return true;
    case "mass_proportional":
      return la.eta_m_per_s === (lb as Extract<MaterialMechanicalDamping, { kind: "mass_proportional" }>).eta_m_per_s;
    case "rayleigh": {
      const rb = lb as Extract<MaterialMechanicalDamping, { kind: "rayleigh" }>;
      return la.alpha_r_per_s === rb.alpha_r_per_s && la.beta_r_s === rb.beta_r_s;
    }
    case "kelvin_voigt": {
      const kb = lb as Extract<MaterialMechanicalDamping, { kind: "kelvin_voigt" }>;
      return (
        (la.fq_longitudinal_hz ?? null) === (kb.fq_longitudinal_hz ?? null) &&
        (la.fq_transverse_hz ?? null) === (kb.fq_transverse_hz ?? null) &&
        numberArraysEqual(la.viscosity_voigt_pa_s, kb.viscosity_voigt_pa_s)
      );
    }
    case "combined": {
      const cb = lb as Extract<MaterialMechanicalDamping, { kind: "combined" }>;
      return (
        la.eta_m_per_s === cb.eta_m_per_s &&
        numberArraysEqual(la.viscosity_voigt_pa_s, cb.viscosity_voigt_pa_s)
      );
    }
  }
}

export function materialSourceChanges(
  properties: Readonly<MaterialPropertiesResource>,
  references: readonly MaterialReferenceResource[] | null | undefined,
  source: MaterialSourceSnapshot | null | undefined,
): MaterialSourceChange[] {
  if (!source) return [];
  const changes: MaterialSourceChange[] = [];
  for (const { key, label, unit } of MATERIAL_PROPERTY_FIELDS) {
    const before = source.properties[key] ?? null;
    const after = properties[key] ?? null;
    if (before !== after) changes.push({ key, label, unit, before, after });
  }
  for (const { key, label, unit } of SCALAR_EXTENDED_MATERIAL_SOURCE_FIELDS) {
    const before = source.properties[key] ?? null;
    const after = properties[key] ?? null;
    if (before !== after) changes.push({ key, label, unit, before, after });
  }

  // Voigt-21 elementwise diff
  if (!numberArraysEqual(source.properties.voigt_21_pa, properties.voigt_21_pa)) {
    changes.push({
      key: "voigt_21_pa",
      label: "Voigt-21 stiffness",
      unit: null,
      before: source.properties.voigt_21_pa ? "21 constants" : null,
      after: properties.voigt_21_pa ? "21 constants (edited)" : null,
    });
  }

  // Crystal orientation SO(3) elementwise diff
  if (!matrices3x3Equal(source.properties.crystal_rotation_so3, properties.crystal_rotation_so3)) {
    changes.push({
      key: "crystal_rotation_so3",
      label: "Crystal orientation SO(3)",
      unit: null,
      before: source.properties.crystal_rotation_so3 ? "Custom SO(3)" : "Identity I\u2083",
      after: properties.crystal_rotation_so3 ? "Custom SO(3)" : "Identity I\u2083",
    });
  }

  // Mechanical damping structural diff (aware of legacy mechanical_damping_eta_m_per_s equivalence)
  const beforeDamping = resolveMaterialMechanicalDamping(source.properties);
  const afterDamping = resolveMaterialMechanicalDamping(properties);
  if (!dampingEqual(beforeDamping, afterDamping)) {
    const isScalarOnly =
      (beforeDamping.kind === "none" || beforeDamping.kind === "mass_proportional") &&
      (afterDamping.kind === "none" || afterDamping.kind === "mass_proportional");
    if (isScalarOnly) {
      changes.push({
        key: "mechanical_damping_eta_m_per_s",
        label: "Mechanical damping \u03b7",
        unit: "s\u207b\u00b9",
        before: beforeDamping.kind === "mass_proportional" ? beforeDamping.eta_m_per_s : null,
        after: afterDamping.kind === "mass_proportional" ? afterDamping.eta_m_per_s : null,
      });
    } else {
      changes.push({
        key: "mechanical_damping",
        label: "Mechanical damping",
        unit: null,
        before: formatMechanicalDampingSummary(beforeDamping),
        after: formatMechanicalDampingSummary(afterDamping),
      });
    }
  }

  const baselineReferences = source.references ?? [];
  const currentReferences = references ?? [];
  if (!referencesEqual(baselineReferences, currentReferences)) {
    changes.push({
      key: "references",
      label: "References",
      unit: null,
      before: baselineReferences.map((reference) => ({ ...reference })),
      after: currentReferences.map((reference) => ({ ...reference })),
    });
  }
  return changes;
}

export function materialSourceStatus(
  properties: Readonly<MaterialPropertiesResource>,
  references: readonly MaterialReferenceResource[] | null | undefined,
  source: MaterialSourceSnapshot | null | undefined,
): MaterialSourceStatus {
  if (!source) return "unknown";
  return materialSourceChanges(properties, references, source).length ? "modified" : "unmodified";
}

export function formatMaterialSourceChange(change: MaterialSourceChange): string {
  if (change.key === "references") {
    const referencesText = (references: readonly MaterialReferenceResource[]): string =>
      references.length
        ? references
            .map(
              (reference) =>
                REFERENCE_FIELDS.map((key) => reference[key])
                  .filter((value): value is string => typeof value === "string" && value !== "")
                  .join(" \u2014 ") || "Empty reference",
            )
            .join("; ")
        : "None";
    return `References: ${referencesText(change.before)} \u2192 ${referencesText(change.after)}`;
  }
  const valueText = (value: number | string | boolean | null): string => {
    if (value === null) return "Not set";
    if (typeof value === "boolean") return value ? "On" : "Off";
    return String(value);
  };
  return change.unit
    ? `${change.label}: ${valueText(change.before)} \u2192 ${valueText(change.after)} ${change.unit}`
    : `${change.label}: ${valueText(change.before)} \u2192 ${valueText(change.after)}`;
}
