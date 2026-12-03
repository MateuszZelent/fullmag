import type {
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialLibraryEntryResource,
  MaterialMagnetoelasticKind,
  MaterialPropertiesResource,
  MaterialReferenceResource,
  PublishedMaterialVersion,
  SceneMaterialSource,
} from "@/kernel/api/apiTypes";

export type {
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialMagnetoelasticKind,
};

export type MaterialClassFilter = "all" | MaterialClass;

export const MATERIAL_CLASS_LABELS: Record<MaterialClass, string> = {
  ferromagnet: "Ferromagnet",
  magnetoelastic: "Magnetoelastic",
  elastic_solid: "Elastic Solid",
};

export const ELASTIC_SYMMETRY_LABELS: Record<MaterialElasticSymmetry, string> = {
  isotropic: "Isotropic",
  cubic: "Cubic",
  hexagonal: "Hexagonal",
  trigonal_3m: "Trigonal 3m",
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

const ELASTIC_PROPERTY_KEYS = [
  "density_kg_m3",
  "elastic_symmetry",
  "youngs_modulus_pa",
  "poissons_ratio",
  "c11_pa",
  "c12_pa",
  "c44_pa",
  "c13_pa",
  "c33_pa",
  "c14_pa",
  "mechanical_damping_eta_m_per_s",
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

function parseElasticSymmetryAlias(value: unknown): MaterialElasticSymmetry | null {
  if (
    value === "isotropic" ||
    value === "cubic" ||
    value === "hexagonal" ||
    value === "trigonal_3m"
  ) {
    return value;
  }
  if (value === "trigonal3m") return "trigonal_3m";
  return null;
}

function finiteNumber(value: number | null | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

/**
 * Exact client-side mirror of fullmag-ir / fullmag-authoring Born elastic
 * positive-definiteness (SPD) stability checks for all 4 catalog symmetries.
 */
export function validateElasticBornStability(
  symmetry: MaterialElasticSymmetry | "trigonal3m",
  values: ElasticConstantsInput,
): string | null {
  const normalizedSymmetry = parseElasticSymmetryAlias(symmetry);
  if (!normalizedSymmetry) {
    return `Unsupported elastic symmetry "${String(symmetry)}".`;
  }
  switch (normalizedSymmetry) {
    case "isotropic": {
      const E = values.youngs_modulus_pa;
      const nu = values.poissons_ratio;
      if (!finiteNumber(E) || E <= 0) {
        return "Born stability (isotropic) requires Young's modulus E > 0 Pa.";
      }
      if (!finiteNumber(nu) || nu <= -1.0 || nu >= 0.5) {
        return "Born stability (isotropic) requires Poisson's ratio -1 < ν < 0.5.";
      }
      return null;
    }
    case "cubic": {
      const { c11_pa: c11, c12_pa: c12, c44_pa: c44 } = values;
      if (!finiteNumber(c11) || !finiteNumber(c12) || !finiteNumber(c44)) {
        return "Born stability (cubic) requires finite C11, C12, and C44.";
      }
      if (c11 - c12 <= 0) {
        return "Born stability (cubic) requires C11 - C12 > 0.";
      }
      if (c11 + 2 * c12 <= 0) {
        return "Born stability (cubic) requires C11 + 2·C12 > 0.";
      }
      if (c44 <= 0) {
        return "Born stability (cubic) requires shear modulus C44 > 0.";
      }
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
      if (c11 <= Math.abs(c12)) {
        return "Born stability (hexagonal) requires C11 > |C12|.";
      }
      if (c33 <= 0) {
        return "Born stability (hexagonal) requires C33 > 0.";
      }
      if (c44 <= 0) {
        return "Born stability (hexagonal) requires C44 > 0.";
      }
      if ((c11 + c12) * c33 <= 2 * c13 * c13) {
        return "Born stability (hexagonal) requires (C11 + C12)·C33 > 2·C13².";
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
      if (c11 <= Math.abs(c12)) {
        return "Born stability (trigonal 3m) requires C11 > |C12|.";
      }
      if (c33 <= 0) {
        return "Born stability (trigonal 3m) requires C33 > 0.";
      }
      if (c44 <= 0) {
        return "Born stability (trigonal 3m) requires C44 > 0.";
      }
      if ((c11 + c12) * c33 <= 2 * c13 * c13) {
        return "Born stability (trigonal 3m) requires (C11 + C12)·C33 > 2·C13².";
      }
      if ((c11 - c12) * c44 <= 2 * c14 * c14) {
        return "Born stability (trigonal 3m) requires (C11 - C12)·C44 > 2·C14².";
      }
      return null;
    }
  }
}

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
  mechanical_damping_eta_m_per_s: string;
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

function normalizeElasticSymmetry(value: unknown): MaterialElasticSymmetry {
  if (value === "isotropic" || value === "cubic" || value === "hexagonal" || value === "trigonal_3m") {
    return value;
  }
  if (value === "trigonal3m") return "trigonal_3m";
  return "cubic";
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
  return {
    ...materialPropertiesToDraft(properties),
    density_kg_m3: numberText(properties.density_kg_m3),
    elastic_symmetry: normalizeElasticSymmetry(properties.elastic_symmetry),
    youngs_modulus_pa: numberText(properties.youngs_modulus_pa),
    poissons_ratio: numberText(properties.poissons_ratio),
    c11_pa: numberText(properties.c11_pa),
    c12_pa: numberText(properties.c12_pa),
    c44_pa: numberText(properties.c44_pa),
    c13_pa: numberText(properties.c13_pa),
    c33_pa: numberText(properties.c33_pa),
    c14_pa: numberText(properties.c14_pa),
    mechanical_damping_eta_m_per_s: numberText(properties.mechanical_damping_eta_m_per_s),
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
  const rhoParsed = parseRequiredDecimal(draft.density_kg_m3, "density_kg_m3", "Density ρ");
  if ("error" in rhoParsed) return rhoParsed;
  if (rhoParsed.value <= 0) {
    return { error: "Density ρ must be greater than 0 kg/m³.", field: "density_kg_m3" };
  }

  const etaParsed = parseOptionalDecimal(
    draft.mechanical_damping_eta_m_per_s,
    "mechanical_damping_eta_m_per_s",
    "Mechanical damping η",
  );
  if ("error" in etaParsed) return etaParsed;
  if (etaParsed.value !== null && etaParsed.value < 0) {
    return {
      error: "Mechanical damping η must be zero or greater.",
      field: "mechanical_damping_eta_m_per_s",
    };
  }

  const symmetry = draft.elastic_symmetry;
  const elasticProps: Partial<MaterialPropertiesResource> = {
    density_kg_m3: rhoParsed.value,
    elastic_symmetry: symmetry,
    ...(etaParsed.value !== null ? { mechanical_damping_eta_m_per_s: etaParsed.value } : {}),
  };

  if (symmetry === "isotropic") {
    const eParsed = parseRequiredDecimal(draft.youngs_modulus_pa, "youngs_modulus_pa", "Young's modulus E");
    if ("error" in eParsed) return eParsed;
    const nuParsed = parseRequiredDecimal(draft.poissons_ratio, "poissons_ratio", "Poisson's ratio ν");
    if ("error" in nuParsed) return nuParsed;
    elasticProps.youngs_modulus_pa = eParsed.value;
    elasticProps.poissons_ratio = nuParsed.value;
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
    if (symmetry === "hexagonal" || symmetry === "trigonal_3m") {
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
  }

  const bornError = validateElasticBornStability(symmetry, elasticProps);
  if (bornError) {
    return {
      error: bornError,
      field: symmetry === "isotropic" ? "youngs_modulus_pa" : "c11_pa",
    };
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
    const lambdaS = parseRequiredDecimal(draft.lambda_s, "lambda_s", "Saturation magnetostriction λ_s");
    if ("error" in lambdaS) return lambdaS;
    melProps.lambda_s = lambdaS.value;
    return { properties: melProps };
  }

  if (kind === "cubic") {
    const b1 = parseOptionalDecimal(draft.b1_j_m3, "b1_j_m3", "B1");
    if ("error" in b1) return b1;
    const lambda100 = parseOptionalDecimal(draft.lambda_100, "lambda_100", "λ_100");
    if ("error" in lambda100) return lambda100;
    if ((b1.value === null) === (lambda100.value === null)) {
      return {
        error: "Cubic magnetoelastic coupling requires either B1 or λ_100 (not both, not neither).",
        field: "b1_j_m3",
      };
    }

    const b2 = parseOptionalDecimal(draft.b2_j_m3, "b2_j_m3", "B2");
    if ("error" in b2) return b2;
    const lambda111 = parseOptionalDecimal(draft.lambda_111, "lambda_111", "λ_111");
    if ("error" in lambda111) return lambda111;
    if ((b2.value === null) === (lambda111.value === null)) {
      return {
        error: "Cubic magnetoelastic coupling requires either B2 or λ_111 (not both, not neither).",
        field: "b2_j_m3",
      };
    }

    if (
      (lambda100.value !== null || lambda111.value !== null) &&
      draft.elastic_symmetry !== "cubic" &&
      draft.elastic_symmetry !== "isotropic"
    ) {
      return {
        error: "Cubic magnetostriction constants λ_100/λ_111 require cubic or isotropic elastic symmetry.",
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

  const normalizedSymmetry = parseElasticSymmetryAlias(properties.elastic_symmetry);
  if (materialClass === "elastic_solid" || materialClass === "magnetoelastic") {
    if (properties.density_kg_m3 == null || properties.density_kg_m3 <= 0) {
      return {
        field: "density_kg_m3",
        message: "Density ρ must be greater than 0 kg/m³ to publish a version.",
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
        field: normalizedSymmetry === "isotropic" ? "youngs_modulus_pa" : "c11_pa",
        message: bornError,
      };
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
        return { field: "lambda_s", message: "Isotropic coupling requires λ_s to publish a version." };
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
          message: "Cubic magnetoelastic coupling requires B1/λ_100 and B2/λ_111 to publish a version.",
        };
      }
      if (
        (finiteNumber(properties.lambda_100) || finiteNumber(properties.lambda_111)) &&
        normalizedSymmetry !== "cubic" &&
        normalizedSymmetry !== "isotropic"
      ) {
        return {
          field: "elastic_symmetry",
          message: "Cubic magnetostriction constants λ_100/λ_111 require cubic or isotropic elastic symmetry.",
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
          message: "Hexagonal magnetoelastic coupling requires B1, B2, B3, and B4 to publish a version.",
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
    properties: { ...source.properties },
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

interface ExtendedMaterialSourceField {
  readonly key: ExtendedMaterialPropertyKey;
  readonly label: string;
  readonly unit: string | null;
}

const EXTENDED_MATERIAL_SOURCE_FIELDS: readonly ExtendedMaterialSourceField[] = [
  { key: "density_kg_m3", label: "Density ρ", unit: "kg/m³" },
  { key: "elastic_symmetry", label: "Elastic symmetry", unit: null },
  { key: "youngs_modulus_pa", label: "Young's modulus E", unit: "Pa" },
  { key: "poissons_ratio", label: "Poisson's ratio ν", unit: "1" },
  { key: "c11_pa", label: "C11", unit: "Pa" },
  { key: "c12_pa", label: "C12", unit: "Pa" },
  { key: "c44_pa", label: "C44", unit: "Pa" },
  { key: "c13_pa", label: "C13", unit: "Pa" },
  { key: "c33_pa", label: "C33", unit: "Pa" },
  { key: "c14_pa", label: "C14", unit: "Pa" },
  { key: "mechanical_damping_eta_m_per_s", label: "Mechanical damping η", unit: "s⁻¹" },
  { key: "magnetoelastic_kind", label: "Magnetoelastic law", unit: null },
  { key: "b1_j_m3", label: "B1", unit: "J/m³" },
  { key: "b2_j_m3", label: "B2", unit: "J/m³" },
  { key: "b3_j_m3", label: "B3", unit: "J/m³" },
  { key: "b4_j_m3", label: "B4", unit: "J/m³" },
  { key: "lambda_s", label: "λ_s", unit: "1" },
  { key: "lambda_100", label: "λ_100", unit: "1" },
  { key: "lambda_111", label: "λ_111", unit: "1" },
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
  return left.length === right.length && left.every((reference, index) =>
    REFERENCE_FIELDS.every((key) => (reference[key] ?? "") === (right[index][key] ?? "")),
  );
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
  for (const { key, label, unit } of EXTENDED_MATERIAL_SOURCE_FIELDS) {
    const before = source.properties[key] ?? null;
    const after = properties[key] ?? null;
    if (before !== after) changes.push({ key, label, unit, before, after });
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
        ? references.map((reference) => REFERENCE_FIELDS
          .map((key) => reference[key])
          .filter((value): value is string => typeof value === "string" && value !== "")
          .join(" — ") || "Empty reference").join("; ")
        : "None";
    return `References: ${referencesText(change.before)} → ${referencesText(change.after)}`;
  }
  const valueText = (value: number | string | boolean | null): string => {
    if (value === null) return "Not set";
    if (typeof value === "boolean") return value ? "On" : "Off";
    return String(value);
  };
  return change.unit
    ? `${change.label}: ${valueText(change.before)} → ${valueText(change.after)} ${change.unit}`
    : `${change.label}: ${valueText(change.before)} → ${valueText(change.after)}`;
}
