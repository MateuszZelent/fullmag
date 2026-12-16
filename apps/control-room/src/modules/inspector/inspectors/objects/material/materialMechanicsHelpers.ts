import type {
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialMagnetoelasticKind,
  MaterialMechanicalDamping,
  MaterialPropertiesResource,
} from "@/kernel/api/apiTypes";
import {
  analyzeCrystalRotationSo3,
  assembleVoigt6x6FromProperties,
  canonicalDampingProperties,
  computeEffectiveVoigtPoissonRatio,
  normalizeElasticSymmetry as normalizeCatalogElasticSymmetry,
  validateElasticBornStability,
  validateFiniteStrainElasticityCompatibility,
  validateMaterialMechanicalDamping,
  validateShapeNormal,
} from "@/shared/domain/material/materialLibrary";
import { validatePiezoelectricModuleDraft } from "@/shared/domain/physics/piezoelectricPresets";

import type { UnifiedObjectMaterialDraft } from "./materialDraftTypes";

/* ── Shared Record & Normalization Primitives ── */

export function asRecord(value: unknown): Record<string, unknown> | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

export function finiteNumberOrNull(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

export function firstFiniteNumber(
  candidates: readonly unknown[],
  predicate?: (n: number) => boolean,
): number | null {
  for (const candidate of candidates) {
    const n = finiteNumberOrNull(candidate);
    if (n !== null && (!predicate || predicate(n))) {
      return n;
    }
  }
  return null;
}

export function normalizeElasticSymmetry(value: unknown): MaterialElasticSymmetry | null {
  return normalizeCatalogElasticSymmetry(value);
}

export function normalizeMagnetoelasticKind(
  value: unknown,
): MaterialMagnetoelasticKind | null {
  if (value === "isotropic" || value === "cubic" || value === "hexagonal") {
    return value;
  }
  return null;
}

export function normalizeAnisotropyReference(
  value: unknown,
): MaterialAnisotropyReference | null {
  if (value === "clamped" || value === "stress_free") return value;
  return null;
}

export function youngsAndPoissonFromLame(
  lambdaPa: number | null,
  muPa: number | null,
): { E: number; nu: number } | null {
  if (lambdaPa === null || muPa === null || muPa <= 0 || lambdaPa + muPa <= 0) {
    return null;
  }
  const E = (muPa * (3 * lambdaPa + 2 * muPa)) / (lambdaPa + muPa);
  const nu = lambdaPa / (2 * (lambdaPa + muPa));
  if (!Number.isFinite(E) || !Number.isFinite(nu)) return null;
  return { E, nu };
}

/* ── Elastic Born Stability, SO(3), Damping & Wave Speed Helpers ── */

export function validateBornCubicStability(
  c11: number,
  c12: number,
  c44: number,
): string | null {
  if (!Number.isFinite(c11) || c11 <= 0) {
    return "Born stability requires C11 > 0.";
  }
  if (!Number.isFinite(c44) || c44 <= 0) {
    return "Born stability requires shear modulus C44 > 0.";
  }
  if (!Number.isFinite(c12) || c11 - c12 <= 0) {
    return "Born tetragonal shear stability requires C11 - C12 > 0.";
  }
  if (c11 + 2 * c12 <= 0) {
    return "Born bulk modulus stability requires C11 + 2\u00b7C12 > 0.";
  }
  return null;
}

export type DraftElasticMathSlice = Pick<
  UnifiedObjectMaterialDraft,
  | "elasticSymmetry"
  | "youngsModulusPa"
  | "poissonsRatio"
  | "c11"
  | "c12"
  | "c44"
  | "c13"
  | "c33"
  | "c14"
> &
  Partial<Pick<UnifiedObjectMaterialDraft, "c22" | "c23" | "c55" | "c66" | "voigt21Pa">>;

export function draftToStiffness6x6(draft: DraftElasticMathSlice): number[][] | null {
  const assembled = assembleVoigt6x6FromProperties({
    elastic_symmetry: draft.elasticSymmetry,
    youngs_modulus_pa: draft.youngsModulusPa,
    poissons_ratio: draft.poissonsRatio,
    c11_pa: draft.c11,
    c12_pa: draft.c12,
    c44_pa: draft.c44,
    c13_pa: draft.c13,
    c33_pa: draft.c33,
    c14_pa: draft.c14,
    c22_pa: draft.c22 ?? draft.c11,
    c23_pa: draft.c23 ?? draft.c12,
    c55_pa: draft.c55 ?? draft.c44,
    c66_pa: draft.c66 ?? draft.c44,
    voigt_21_pa: draft.voigt21Pa ? [...draft.voigt21Pa] : null,
  });
  return assembled.ok ? assembled.matrix : null;
}

export function validateDraftBornStability(draft: DraftElasticMathSlice): string | null {
  if (draft.elasticSymmetry === "cubic") {
    return validateBornCubicStability(draft.c11, draft.c12, draft.c44);
  }
  return validateElasticBornStability(draft.elasticSymmetry, {
    youngs_modulus_pa: draft.youngsModulusPa,
    poissons_ratio: draft.poissonsRatio,
    c11_pa: draft.c11,
    c12_pa: draft.c12,
    c44_pa: draft.c44,
    c13_pa: draft.c13,
    c33_pa: draft.c33,
    c14_pa: draft.c14,
    c22_pa: draft.c22 ?? draft.c11,
    c23_pa: draft.c23 ?? draft.c12,
    c55_pa: draft.c55 ?? draft.c44,
    c66_pa: draft.c66 ?? draft.c44,
    voigt_21_pa: draft.voigt21Pa ? [...draft.voigt21Pa] : null,
  });
}

export function validateDraftCrystalOrientation(
  draft: Pick<UnifiedObjectMaterialDraft, "crystalRotationSo3">,
): string | null {
  if (draft.crystalRotationSo3 == null) return null;
  const analysis = analyzeCrystalRotationSo3(draft.crystalRotationSo3);
  return analysis.valid ? null : analysis.error ?? "Invalid crystal_rotation_so3 matrix.";
}

export function computeEffectivePoissonRatioForDraft(
  draft: DraftElasticMathSlice,
): number | null {
  const stiffness = draftToStiffness6x6(draft);
  return stiffness ? computeEffectiveVoigtPoissonRatio(stiffness) : null;
}

export function validateDraftShapeNormal(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    "isMagneticBody" | "magnetoelasticEnabled" | "includeShapeRotation" | "shapeNormal"
  >,
): string | null {
  if (!draft.isMagneticBody || !draft.magnetoelasticEnabled) return null;
  return validateShapeNormal(draft.shapeNormal, draft.includeShapeRotation);
}

export function validateDraftFiniteStrainCompatibility(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    | "isElasticSolidBody"
    | "isMagneticBody"
    | "elasticityEnabled"
    | "magnetoelasticEnabled"
    | "elasticSymmetry"
    | "elasticKinematics"
    | "finiteStrainConstitutiveModel"
  >,
): string | null {
  const elasticityActive =
    draft.isElasticSolidBody ||
    (draft.isMagneticBody && (draft.elasticityEnabled || draft.magnetoelasticEnabled));
  if (!elasticityActive) return null;
  return validateFiniteStrainElasticityCompatibility(
    draft.elasticKinematics,
    draft.finiteStrainConstitutiveModel,
    draft.elasticSymmetry,
  );
}

export function validateDraftPiezoelectricModule(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    | "isElasticSolidBody"
    | "isMagneticBody"
    | "elasticityEnabled"
    | "magnetoelasticEnabled"
    | "piezoelectricEnabled"
    | "piezoEVoigtCPerM2"
    | "piezoEpsilonSUpperFPerM"
    | "piezoFreeChargeDensityCPerM3"
    | "crystalRotationSo3"
    | "piezoCrystalRotationSo3"
  >,
): string | null {
  if (!draft.piezoelectricEnabled) return null;
  const elasticityActive =
    draft.isElasticSolidBody ||
    (draft.isMagneticBody && (draft.elasticityEnabled || draft.magnetoelasticEnabled));
  if (!elasticityActive) {
    return "Coupled piezoelectricity requires an active elasticity module on this object.";
  }
  return validatePiezoelectricModuleDraft({
    crystalRotationSo3: draft.piezoCrystalRotationSo3,
    elasticRotation: draft.crystalRotationSo3,
    eVoigtCPerM2: draft.piezoEVoigtCPerM2,
    epsilonSUpperFPerM: draft.piezoEpsilonSUpperFPerM,
    freeChargeDensityCPerM3: draft.piezoFreeChargeDensityCPerM3,
  });
}

export type DraftDampingSlice = Pick<UnifiedObjectMaterialDraft, "mechanicalDampingEta"> &
  Partial<
    Pick<
      UnifiedObjectMaterialDraft,
      | "mechanicalDampingKind"
      | "kelvinVoigtMode"
      | "kelvinVoigtFqL"
      | "kelvinVoigtFqT"
      | "kelvinVoigtPaS"
      | "rayleighAlphaR"
      | "rayleighBetaR"
    >
  >;

export function draftToMaterialMechanicalDamping(
  draft: DraftDampingSlice,
): MaterialMechanicalDamping {
  const kind =
    draft.mechanicalDampingKind ??
    (Number.isFinite(draft.mechanicalDampingEta) && draft.mechanicalDampingEta > 0
      ? "mass_proportional"
      : "none");
  switch (kind) {
    case "none":
      return { kind: "none" };
    case "mass_proportional":
      return { kind: "mass_proportional", eta_m_per_s: draft.mechanicalDampingEta };
    case "kelvin_voigt":
      if (draft.kelvinVoigtMode === "voigt21") {
        return {
          kind: "kelvin_voigt",
          viscosity_voigt_pa_s: [...(draft.kelvinVoigtPaS ?? new Array<number>(21).fill(0))],
        };
      }
      return {
        kind: "kelvin_voigt",
        fq_longitudinal_hz: draft.kelvinVoigtFqL ?? 1e13,
        fq_transverse_hz: draft.kelvinVoigtFqT ?? 1e13,
      };
    case "rayleigh":
      return {
        kind: "rayleigh",
        alpha_r_per_s: draft.rayleighAlphaR ?? 0,
        beta_r_s: draft.rayleighBetaR ?? 0,
      };
    case "combined":
      return {
        kind: "combined",
        eta_m_per_s: draft.mechanicalDampingEta,
        viscosity_voigt_pa_s: [...(draft.kelvinVoigtPaS ?? new Array<number>(21).fill(0))],
      };
  }
}

export function patchDraftFromMechanicalDamping(
  next: MaterialMechanicalDamping,
  current: UnifiedObjectMaterialDraft,
): Partial<UnifiedObjectMaterialDraft> {
  switch (next.kind) {
    case "none":
      return { mechanicalDampingKind: "none", mechanicalDampingEta: 0 };
    case "mass_proportional":
      return {
        mechanicalDampingKind: "mass_proportional",
        mechanicalDampingEta: next.eta_m_per_s,
      };
    case "kelvin_voigt":
      if (Array.isArray(next.viscosity_voigt_pa_s)) {
        return {
          mechanicalDampingKind: "kelvin_voigt",
          kelvinVoigtMode: "voigt21",
          kelvinVoigtPaS: [...next.viscosity_voigt_pa_s],
        };
      }
      return {
        mechanicalDampingKind: "kelvin_voigt",
        kelvinVoigtMode: "fq",
        kelvinVoigtFqL: next.fq_longitudinal_hz ?? current.kelvinVoigtFqL,
        kelvinVoigtFqT: next.fq_transverse_hz ?? current.kelvinVoigtFqT,
      };
    case "rayleigh":
      return {
        mechanicalDampingKind: "rayleigh",
        rayleighAlphaR: next.alpha_r_per_s,
        rayleighBetaR: next.beta_r_s,
      };
    case "combined":
      return {
        mechanicalDampingKind: "combined",
        mechanicalDampingEta: next.eta_m_per_s,
        kelvinVoigtPaS: [...next.viscosity_voigt_pa_s],
      };
  }
}

export function validateDraftMechanicalDamping(draft: DraftDampingSlice): string | null {
  return validateMaterialMechanicalDamping(draftToMaterialMechanicalDamping(draft));
}

export function computeEffectiveC11Pa(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    "elasticSymmetry" | "youngsModulusPa" | "poissonsRatio" | "c11"
  > &
    Partial<Pick<UnifiedObjectMaterialDraft, "voigt21Pa">>,
): number | null {
  if (draft.elasticSymmetry === "isotropic") {
    const E = draft.youngsModulusPa;
    const nu = draft.poissonsRatio;
    if (!Number.isFinite(E) || E <= 0 || !Number.isFinite(nu) || nu <= -1 || nu >= 0.5) {
      return null;
    }
    return (E * (1 - nu)) / ((1 + nu) * (1 - 2 * nu));
  }
  if (draft.elasticSymmetry === "anisotropic") {
    const c11 = draft.voigt21Pa?.[0];
    return typeof c11 === "number" && Number.isFinite(c11) && c11 > 0 ? c11 : null;
  }
  return Number.isFinite(draft.c11) && draft.c11 > 0 ? draft.c11 : null;
}

export function computeLongitudinalWaveSpeedMetersPerSec(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    "density" | "elasticSymmetry" | "youngsModulusPa" | "poissonsRatio" | "c11"
  > &
    Partial<Pick<UnifiedObjectMaterialDraft, "voigt21Pa">>,
): number | null {
  const c11Eff = computeEffectiveC11Pa(draft);
  if (c11Eff === null || !Number.isFinite(draft.density) || draft.density <= 0) {
    return null;
  }
  return Math.sqrt(c11Eff / draft.density);
}

/* ── Class Resolution, Material Properties & Canonical Mechanics IR Builders ── */

function resolveOptionalParam(
  value: number,
  prevValue: number,
  isSet: boolean,
  wasSet: boolean,
): number | null {
  if (!isSet && wasSet) return null;
  if (isSet) return value;
  if (value !== prevValue) return value;
  return null;
}

export function resolveDraftMaterialClass(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    "isElasticSolidBody" | "isMagneticBody" | "materialClass" | "magnetoelasticEnabled"
  >,
): MaterialClass {
  if (draft.isElasticSolidBody) return "elastic_solid";
  if (
    draft.isMagneticBody &&
    (draft.magnetoelasticEnabled || draft.materialClass === "magnetoelastic")
  ) {
    return "magnetoelastic";
  }
  return "ferromagnet";
}

function buildElasticPropertiesFromDraft(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    | "density"
    | "elasticSymmetry"
    | "youngsModulusPa"
    | "poissonsRatio"
    | "c11"
    | "c12"
    | "c44"
    | "c13"
    | "c33"
    | "c14"
    | "mechanicalDampingEta"
  > &
    Partial<
      Pick<
        UnifiedObjectMaterialDraft,
        | "c22"
        | "c23"
        | "c55"
        | "c66"
        | "voigt21Pa"
        | "crystalRotationSo3"
        | "mechanicalDampingKind"
        | "kelvinVoigtMode"
        | "kelvinVoigtFqL"
        | "kelvinVoigtFqT"
        | "kelvinVoigtPaS"
        | "rayleighAlphaR"
        | "rayleighBetaR"
      >
    >,
): Partial<MaterialPropertiesResource> {
  const damping = draftToMaterialMechanicalDamping(draft);
  const base: Partial<MaterialPropertiesResource> = {
    density_kg_m3: draft.density,
    elastic_symmetry: draft.elasticSymmetry,
    ...canonicalDampingProperties(damping),
    ...(draft.crystalRotationSo3 != null
      ? { crystal_rotation_so3: draft.crystalRotationSo3.map((row) => [...row]) }
      : {}),
  };
  if (draft.elasticSymmetry === "isotropic") {
    base.youngs_modulus_pa = draft.youngsModulusPa;
    base.poissons_ratio = draft.poissonsRatio;
  } else if (draft.elasticSymmetry === "anisotropic") {
    base.voigt_21_pa = [...(draft.voigt21Pa ?? new Array<number>(21).fill(0))];
  } else {
    base.c11_pa = draft.c11;
    base.c12_pa = draft.c12;
    base.c44_pa = draft.c44;
    if (
      draft.elasticSymmetry === "hexagonal" ||
      draft.elasticSymmetry === "trigonal_3m" ||
      draft.elasticSymmetry === "tetragonal_4mmm" ||
      draft.elasticSymmetry === "orthorhombic"
    ) {
      base.c13_pa = draft.c13;
      base.c33_pa = draft.c33;
    }
    if (draft.elasticSymmetry === "trigonal_3m") {
      base.c14_pa = draft.c14;
    }
    if (
      draft.elasticSymmetry === "tetragonal_4mmm" ||
      draft.elasticSymmetry === "orthorhombic"
    ) {
      base.c66_pa = draft.c66 ?? draft.c44;
    }
    if (draft.elasticSymmetry === "orthorhombic") {
      base.c22_pa = draft.c22 ?? draft.c11;
      base.c23_pa = draft.c23 ?? draft.c12;
      base.c55_pa = draft.c55 ?? draft.c44;
    }
  }
  return base;
}

function buildMagnetoelasticPropertiesFromDraft(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    | "magnetoelasticKind"
    | "magnetoelasticB1Input"
    | "magnetoelasticB2Input"
    | "lambdaS"
    | "lambda100"
    | "lambda111"
    | "b1"
    | "b2"
    | "b3"
    | "b4"
    | "anisotropyReference"
    | "includeLatticeRotation"
  >,
): Partial<MaterialPropertiesResource> {
  const base: Partial<MaterialPropertiesResource> = {
    magnetoelastic_kind: draft.magnetoelasticKind,
    anisotropy_reference: draft.anisotropyReference,
    include_lattice_rotation: draft.includeLatticeRotation,
  };
  if (draft.magnetoelasticKind === "isotropic") {
    base.lambda_s = draft.lambdaS;
  } else if (draft.magnetoelasticKind === "cubic") {
    if (draft.magnetoelasticB1Input === "lambda100") {
      base.lambda_100 = draft.lambda100;
    } else {
      base.b1_j_m3 = draft.b1;
    }
    if (draft.magnetoelasticB2Input === "lambda111") {
      base.lambda_111 = draft.lambda111;
    } else {
      base.b2_j_m3 = draft.b2;
    }
  } else {
    base.b1_j_m3 = draft.b1;
    base.b2_j_m3 = draft.b2;
    base.b3_j_m3 = draft.b3;
    base.b4_j_m3 = draft.b4;
  }
  return base;
}

export function resolveMaterialPropertiesFromDraft(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    "msSet" | "ms" | "aexSet" | "aex" | "alpha" | "dindSet" | "dind" | "dbulkSet" | "dbulk"
  > &
    Partial<
      Pick<
        UnifiedObjectMaterialDraft,
        | "aPerpSet"
        | "aPerp"
        | "tcSet"
        | "tc"
        | "isElasticSolidBody"
        | "isMagneticBody"
        | "materialClass"
        | "elasticityEnabled"
        | "density"
        | "elasticSymmetry"
        | "youngsModulusPa"
        | "poissonsRatio"
        | "c11"
        | "c12"
        | "c44"
        | "c13"
        | "c33"
        | "c14"
        | "c22"
        | "c23"
        | "c55"
        | "c66"
        | "voigt21Pa"
        | "crystalRotationSo3"
        | "mechanicalDampingKind"
        | "mechanicalDampingEta"
        | "kelvinVoigtMode"
        | "kelvinVoigtFqL"
        | "kelvinVoigtFqT"
        | "kelvinVoigtPaS"
        | "rayleighAlphaR"
        | "rayleighBetaR"
        | "magnetoelasticEnabled"
        | "magnetoelasticKind"
        | "magnetoelasticB1Input"
        | "magnetoelasticB2Input"
        | "lambdaS"
        | "lambda100"
        | "lambda111"
        | "b1"
        | "b2"
        | "b3"
        | "b4"
        | "anisotropyReference"
        | "includeLatticeRotation"
      >
    >,
  prev?: Pick<
    UnifiedObjectMaterialDraft,
    "msSet" | "ms" | "aexSet" | "aex" | "alpha" | "dindSet" | "dind" | "dbulkSet" | "dbulk"
  > &
    Partial<Pick<UnifiedObjectMaterialDraft, "aPerpSet" | "aPerp" | "tcSet" | "tc">>,
): MaterialPropertiesResource {
  if (draft.isElasticSolidBody || draft.materialClass === "elastic_solid") {
    return {
      Ms: null,
      Aex: null,
      ...(prev?.aPerpSet ? { A_perp: null } : {}),
      ...(prev?.tcSet ? { Tc: null } : {}),
      Dind: null,
      Dbulk: null,
      ...buildElasticPropertiesFromDraft({
        density: draft.density ?? 7080,
        elasticSymmetry: draft.elasticSymmetry ?? "cubic",
        youngsModulusPa: draft.youngsModulusPa ?? 73e9,
        poissonsRatio: draft.poissonsRatio ?? 0.17,
        c11: draft.c11 ?? 285.7e9,
        c12: draft.c12 ?? 114.9e9,
        c44: draft.c44 ?? 90.2e9,
        c13: draft.c13 ?? 75e9,
        c33: draft.c33 ?? 245e9,
        c14: draft.c14 ?? 9e9,
        c22: draft.c22,
        c23: draft.c23,
        c55: draft.c55,
        c66: draft.c66,
        voigt21Pa: draft.voigt21Pa,
        crystalRotationSo3: draft.crystalRotationSo3,
        mechanicalDampingKind: draft.mechanicalDampingKind,
        mechanicalDampingEta: draft.mechanicalDampingEta ?? 0,
        kelvinVoigtMode: draft.kelvinVoigtMode,
        kelvinVoigtFqL: draft.kelvinVoigtFqL,
        kelvinVoigtFqT: draft.kelvinVoigtFqT,
        kelvinVoigtPaS: draft.kelvinVoigtPaS,
        rayleighAlphaR: draft.rayleighAlphaR,
        rayleighBetaR: draft.rayleighBetaR,
      }),
    };
  }

  const rawMs = resolveOptionalParam(
    draft.ms,
    prev?.ms ?? draft.ms,
    draft.msSet,
    prev?.msSet ?? draft.msSet,
  );
  const rawAex = resolveOptionalParam(
    draft.aex,
    prev?.aex ?? draft.aex,
    draft.aexSet,
    prev?.aexSet ?? draft.aexSet,
  );
  const rawAPerp =
    draft.aPerpSet !== undefined
      ? resolveOptionalParam(
          draft.aPerp ?? 0,
          prev?.aPerp ?? draft.aPerp ?? 0,
          draft.aPerpSet,
          prev?.aPerpSet ?? draft.aPerpSet,
        )
      : undefined;
  const rawTc =
    draft.tcSet !== undefined
      ? resolveOptionalParam(
          draft.tc ?? 0,
          prev?.tc ?? draft.tc ?? 0,
          draft.tcSet,
          prev?.tcSet ?? draft.tcSet,
        )
      : undefined;
  const rawDind = resolveOptionalParam(
    draft.dind,
    prev?.dind ?? draft.dind,
    draft.dindSet,
    prev?.dindSet ?? draft.dindSet,
  );
  const rawDbulk = resolveOptionalParam(
    draft.dbulk,
    prev?.dbulk ?? draft.dbulk,
    draft.dbulkSet,
    prev?.dbulkSet ?? draft.dbulkSet,
  );
  const magnetic: MaterialPropertiesResource = {
    Ms: rawMs !== null && rawMs > 0 ? rawMs : null,
    Aex: rawAex !== null && rawAex >= 0 ? rawAex : null,
    ...(rawAPerp !== undefined
      ? { A_perp: rawAPerp !== null && rawAPerp >= 0 ? rawAPerp : null }
      : {}),
    ...(rawTc !== undefined ? { Tc: rawTc !== null && rawTc > 0 ? rawTc : null } : {}),
    alpha: draft.alpha,
    Dind: rawDind,
    Dbulk: rawDbulk,
  };

  const isMagnetoelastic =
    draft.magnetoelasticEnabled === true || draft.materialClass === "magnetoelastic";
  if (!isMagnetoelastic) {
    return magnetic;
  }

  return {
    ...magnetic,
    ...buildElasticPropertiesFromDraft({
      density: draft.density ?? 8700,
      elasticSymmetry: draft.elasticSymmetry ?? "cubic",
      youngsModulusPa: draft.youngsModulusPa ?? 200e9,
      poissonsRatio: draft.poissonsRatio ?? 0.3,
      c11: draft.c11 ?? 210e9,
      c12: draft.c12 ?? 130e9,
      c44: draft.c44 ?? 80e9,
      c13: draft.c13 ?? 75e9,
      c33: draft.c33 ?? 245e9,
      c14: draft.c14 ?? 9e9,
      c22: draft.c22,
      c23: draft.c23,
      c55: draft.c55,
      c66: draft.c66,
      voigt21Pa: draft.voigt21Pa,
      crystalRotationSo3: draft.crystalRotationSo3,
      mechanicalDampingKind: draft.mechanicalDampingKind,
      mechanicalDampingEta: draft.mechanicalDampingEta ?? 0,
      kelvinVoigtMode: draft.kelvinVoigtMode,
      kelvinVoigtFqL: draft.kelvinVoigtFqL,
      kelvinVoigtFqT: draft.kelvinVoigtFqT,
      kelvinVoigtPaS: draft.kelvinVoigtPaS,
      rayleighAlphaR: draft.rayleighAlphaR,
      rayleighBetaR: draft.rayleighBetaR,
    }),
    ...buildMagnetoelasticPropertiesFromDraft({
      magnetoelasticKind: draft.magnetoelasticKind ?? "cubic",
      magnetoelasticB1Input: draft.magnetoelasticB1Input ?? "b1",
      magnetoelasticB2Input: draft.magnetoelasticB2Input ?? "b2",
      lambdaS: draft.lambdaS ?? 1e-6,
      lambda100: draft.lambda100 ?? 0,
      lambda111: draft.lambda111 ?? 0,
      b1: draft.b1 ?? -12.5e6,
      b2: draft.b2 ?? -4.3e6,
      b3: draft.b3 ?? 0,
      b4: draft.b4 ?? 0,
      anisotropyReference: draft.anisotropyReference ?? "stress_free",
      includeLatticeRotation: draft.includeLatticeRotation ?? true,
    }),
  };
}
