import type {
  JsonObject,
  JsonValue,
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialMagnetoelasticKind,
  MaterialPropertiesResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import { validateElasticBornStability } from "@/shared/domain/material/materialLibrary";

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

/* ── Elastic Born Stability & Wave Speed Helpers ── */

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

export function validateDraftBornStability(
  draft: Pick<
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
  >,
): string | null {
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
  });
}

export function computeEffectiveC11Pa(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    "elasticSymmetry" | "youngsModulusPa" | "poissonsRatio" | "c11"
  >,
): number | null {
  if (draft.elasticSymmetry === "isotropic") {
    const E = draft.youngsModulusPa;
    const nu = draft.poissonsRatio;
    if (!Number.isFinite(E) || E <= 0 || !Number.isFinite(nu) || nu <= -1 || nu >= 0.5) {
      return null;
    }
    return (E * (1 - nu)) / ((1 + nu) * (1 - 2 * nu));
  }
  return Number.isFinite(draft.c11) && draft.c11 > 0 ? draft.c11 : null;
}

export function computeLongitudinalWaveSpeedMetersPerSec(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    "density" | "elasticSymmetry" | "youngsModulusPa" | "poissonsRatio" | "c11"
  >,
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
  >,
): Partial<MaterialPropertiesResource> {
  const base: Partial<MaterialPropertiesResource> = {
    density_kg_m3: draft.density,
    elastic_symmetry: draft.elasticSymmetry,
    ...(Number.isFinite(draft.mechanicalDampingEta) && draft.mechanicalDampingEta > 0
      ? { mechanical_damping_eta_m_per_s: draft.mechanicalDampingEta }
      : {}),
  };
  if (draft.elasticSymmetry === "isotropic") {
    base.youngs_modulus_pa = draft.youngsModulusPa;
    base.poissons_ratio = draft.poissonsRatio;
  } else {
    base.c11_pa = draft.c11;
    base.c12_pa = draft.c12;
    base.c44_pa = draft.c44;
    if (draft.elasticSymmetry === "hexagonal" || draft.elasticSymmetry === "trigonal_3m") {
      base.c13_pa = draft.c13;
      base.c33_pa = draft.c33;
    }
    if (draft.elasticSymmetry === "trigonal_3m") {
      base.c14_pa = draft.c14;
    }
  }
  return base;
}

function buildMagnetoelasticPropertiesFromDraft(
  draft: Pick<
    UnifiedObjectMaterialDraft,
    | "magnetoelasticKind"
    | "lambdaS"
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
    base.b1_j_m3 = draft.b1;
    base.b2_j_m3 = draft.b2;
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
        | "mechanicalDampingEta"
        | "magnetoelasticEnabled"
        | "magnetoelasticKind"
        | "lambdaS"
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
  >,
): MaterialPropertiesResource {
  if (draft.isElasticSolidBody || draft.materialClass === "elastic_solid") {
    return {
      Ms: null,
      Aex: null,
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
        mechanicalDampingEta: draft.mechanicalDampingEta ?? 0,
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
    alpha: draft.alpha,
    Dind: rawDind,
    Dbulk: rawDbulk,
  };

  const isMagnetoelastic =
    draft.magnetoelasticEnabled === true ||
    draft.materialClass === "magnetoelastic";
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
      mechanicalDampingEta: draft.mechanicalDampingEta ?? 0,
    }),
    ...buildMagnetoelasticPropertiesFromDraft({
      magnetoelasticKind: draft.magnetoelasticKind ?? "cubic",
      lambdaS: draft.lambdaS ?? 1e-6,
      b1: draft.b1 ?? -12.5e6,
      b2: draft.b2 ?? -4.3e6,
      b3: draft.b3 ?? 0,
      b4: draft.b4 ?? 0,
      anisotropyReference: draft.anisotropyReference ?? "stress_free",
      includeLatticeRotation: draft.includeLatticeRotation ?? true,
    }),
  };
}

/**
 * Builds canonical `fullmag_ir::ObjectElasticityModuleIR` JSON for `scene.elasticity_modules`
 * and `objects[i].physics_stack` (`kind: "elasticity"`).
 */
export function buildCanonicalElasticityModuleIR(
  objectId: string,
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
  >,
  existingModule?: Record<string, unknown> | null,
): JsonObject {
  let stiffness: JsonObject;
  switch (draft.elasticSymmetry) {
    case "isotropic": {
      const E = draft.youngsModulusPa;
      const nu = draft.poissonsRatio;
      const muPa = E / (2 * (1 + nu));
      const lambdaPa = (E * nu) / ((1 + nu) * (1 - 2 * nu));
      stiffness = {
        symmetry: "isotropic",
        lambda_pa: lambdaPa,
        mu_pa: muPa,
      };
      break;
    }
    case "cubic":
      stiffness = {
        symmetry: "cubic",
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c44_pa: draft.c44,
      };
      break;
    case "hexagonal":
      stiffness = {
        symmetry: "hexagonal",
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c13_pa: draft.c13,
        c33_pa: draft.c33,
        c44_pa: draft.c44,
      };
      break;
    case "trigonal_3m":
      // fullmag-ir StiffnessTensorIR::Trigonal3m serializes as "trigonal3m" under snake_case.
      stiffness = {
        symmetry: "trigonal3m",
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c13_pa: draft.c13,
        c14_pa: draft.c14,
        c33_pa: draft.c33,
        c44_pa: draft.c44,
      };
      break;
  }

  const existingDamping = asRecord(existingModule?.damping);
  const existingDampingKind =
    typeof existingDamping?.kind === "string" ? existingDamping.kind : null;
  const hasPositiveEta =
    Number.isFinite(draft.mechanicalDampingEta) && draft.mechanicalDampingEta > 0;

  let damping: JsonObject;
  if (
    existingDampingKind === "combined" &&
    Array.isArray(existingDamping?.viscosity_voigt_pa_s)
  ) {
    damping = hasPositiveEta
      ? {
          kind: "combined",
          eta_m_per_s: draft.mechanicalDampingEta,
          viscosity_voigt_pa_s: existingDamping.viscosity_voigt_pa_s as JsonValue,
        }
      : {
          kind: "kelvin_voigt",
          viscosity_voigt_pa_s: existingDamping.viscosity_voigt_pa_s as JsonValue,
        };
  } else if (
    existingDampingKind === "kelvin_voigt" &&
    Array.isArray(existingDamping?.viscosity_voigt_pa_s)
  ) {
    damping = hasPositiveEta
      ? {
          kind: "combined",
          eta_m_per_s: draft.mechanicalDampingEta,
          viscosity_voigt_pa_s: existingDamping.viscosity_voigt_pa_s as JsonValue,
        }
      : (existingDamping as JsonObject);
  } else if (existingDampingKind === "rayleigh" && !hasPositiveEta) {
    damping = existingDamping as JsonObject;
  } else if (hasPositiveEta) {
    damping = { kind: "mass_proportional", eta_m_per_s: draft.mechanicalDampingEta };
  } else {
    damping = { kind: "none" };
  }

  return {
    id:
      typeof existingModule?.id === "string" && existingModule.id.trim().length > 0
        ? existingModule.id
        : `${objectId}_elasticity`,
    object_id: objectId,
    density_kg_m3: draft.density,
    stiffness,
    damping,
    ...(existingModule?.crystal_rotation_so3 != null
      ? { crystal_rotation_so3: existingModule.crystal_rotation_so3 as JsonValue }
      : {}),
    ...(existingModule?.absorbing_boundary != null
      ? { absorbing_boundary: existingModule.absorbing_boundary as JsonValue }
      : {}),
    thermal_bath_enabled:
      typeof existingModule?.thermal_bath_enabled === "boolean"
        ? existingModule.thermal_bath_enabled
        : false,
  };
}

/**
 * Builds canonical `fullmag_ir::ObjectMagnetoelasticModuleIR` JSON for
 * `scene.magnetoelastic_modules` and `objects[i].physics_stack` (`kind: "magnetoelastic"`).
 */
export function buildCanonicalMagnetoelasticModuleIR(
  objectId: string,
  draft: Pick<
    UnifiedObjectMaterialDraft,
    | "magnetoelasticKind"
    | "lambdaS"
    | "b1"
    | "b2"
    | "b3"
    | "b4"
    | "anisotropyReference"
    | "includeLatticeRotation"
  >,
  existingModule?: Record<string, unknown> | null,
): JsonObject {
  const existingLaw = asRecord(existingModule?.law);
  const lawName =
    typeof existingLaw?.name === "string" && existingLaw.name.trim().length > 0
      ? existingLaw.name
      : `${objectId}_mel`;

  let law: JsonObject;
  switch (draft.magnetoelasticKind) {
    case "isotropic":
      law = {
        kind: "isotropic",
        name: lawName,
        lambda_s: draft.lambdaS,
      };
      break;
    case "cubic":
      law = {
        kind: "cubic",
        name: lawName,
        b1: draft.b1,
        b2: draft.b2,
      };
      break;
    case "hexagonal":
      law = {
        kind: "hexagonal",
        name: lawName,
        b1_pa: draft.b1,
        b2_pa: draft.b2,
        b3_pa: draft.b3,
        b4_pa: draft.b4,
      };
      break;
  }

  return {
    id:
      typeof existingModule?.id === "string" && existingModule.id.trim().length > 0
        ? existingModule.id
        : `${objectId}_magnetoelastic`,
    object_id: objectId,
    law,
    include_lattice_rotation: draft.includeLatticeRotation,
    include_shape_rotation:
      typeof existingModule?.include_shape_rotation === "boolean"
        ? existingModule.include_shape_rotation
        : false,
    include_barnett_gyromagnetic:
      typeof existingModule?.include_barnett_gyromagnetic === "boolean"
        ? existingModule.include_barnett_gyromagnetic
        : false,
    anisotropy_reference: draft.anisotropyReference,
  };
}

export function buildConstitutiveMergePatch(
  constitutiveKey: string,
  draft: Pick<
    UnifiedObjectMaterialDraft,
    | "objectId"
    | "isMagneticBody"
    | "gamma"
    | "landeG"
    | "sigma"
    | "density"
    | "magnetoelasticEnabled"
    | "b1"
    | "b2"
    | "c11"
    | "c12"
    | "c44"
  >,
  currentTransports?: SceneResource["current_transports"],
  syncTransportSigma = false,
): JsonObject {
  let updatedCurrentTransports: SceneResource["current_transports"] | undefined;
  if (
    syncTransportSigma &&
    Array.isArray(currentTransports) &&
    currentTransports.length > 0 &&
    draft.objectId
  ) {
    let touched = false;
    const mapped = currentTransports.map((entry) => {
      const rec = asRecord(entry);
      const mats = Array.isArray(rec?.materials) ? rec.materials : null;
      if (!rec || !mats) return entry;
      let entryTouched = false;
      const nextMats = mats.map((assignment) => {
        const assignRec = asRecord(assignment);
        const regionRec = asRecord(assignRec?.region);
        const matRec = asRecord(assignRec?.material);
        if (
          regionRec?.object_id === draft.objectId &&
          !regionRec.region_id &&
          matRec &&
          typeof matRec.sigma_Spm === "number"
        ) {
          entryTouched = true;
          touched = true;
          return {
            ...assignRec,
            material: {
              ...matRec,
              sigma_Spm: draft.sigma,
            },
          };
        }
        return assignment;
      });
      return entryTouched ? ({ ...rec, materials: nextMats } as typeof entry) : entry;
    });
    if (touched) {
      updatedCurrentTransports = mapped;
    }
  }

  const mergePatch: JsonObject = {
    study: {
      ...(draft.isMagneticBody && Number.isFinite(draft.gamma) && draft.gamma > 0
        ? { solver: { gamma: String(draft.gamma) } }
        : {}),
      visualization_hint: {
        material_constitutive: {
          [constitutiveKey]: {
            gamma: draft.gamma,
            lande_g: draft.landeG,
            conductivity: draft.sigma,
            density: draft.density,
            magnetoelastic: {
              enabled: draft.magnetoelasticEnabled,
              b1: draft.b1,
              b2: draft.b2,
              c11: draft.c11,
              c12: draft.c12,
              c44: draft.c44,
            },
          },
        },
      },
    },
  };
  if (updatedCurrentTransports) {
    mergePatch.current_transports = JSON.parse(
      JSON.stringify(updatedCurrentTransports),
    ) as JsonValue;
  }
  return mergePatch;
}
