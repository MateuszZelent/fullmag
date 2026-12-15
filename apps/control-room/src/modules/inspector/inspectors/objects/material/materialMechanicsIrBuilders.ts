import type { JsonObject, JsonValue, SceneResource } from "@/kernel/api/apiTypes";
import {
  cubicLambda100ToB1Pa,
  cubicLambda111ToB2Pa,
} from "@/shared/domain/material/elasticMath";
import {
  DEFAULT_SHAPE_NORMAL,
  normalizeElasticKinematics,
  normalizeFiniteStrainConstitutiveModel,
  normalizeShapeNormal,
  resolveKelvinVoigtFromFQ,
} from "@/shared/domain/material/materialLibrary";
export { buildCanonicalPiezoelectricModuleIR } from "@/shared/domain/physics/piezoelectricPresets";

import type { UnifiedObjectMaterialDraft } from "./materialDraftTypes";
import { asRecord, draftToStiffness6x6 } from "./materialMechanicsHelpers";

/**
 * Builds canonical `fullmag_ir::ObjectElasticityModuleIR` JSON for `scene.elasticity_modules`
 * and `objects[i].physics_stack` (`kind: "elasticity"`), supporting all 7 symmetries,
 * SO(3) crystal rotation, and all 5 v2 damping models.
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
        | "elasticKinematics"
        | "finiteStrainConstitutiveModel"
      >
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
      // fullmag-ir StiffnessTensorIR::Trigonal3m serializes as "trigonal3m".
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
    case "tetragonal_4mmm":
      // fullmag-ir StiffnessTensorIR::Tetragonal4mmm serializes as "tetragonal4mmm".
      stiffness = {
        symmetry: "tetragonal4mmm",
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c13_pa: draft.c13,
        c33_pa: draft.c33,
        c44_pa: draft.c44,
        c66_pa: draft.c66 ?? draft.c44,
      };
      break;
    case "orthorhombic":
      stiffness = {
        symmetry: "orthorhombic",
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c13_pa: draft.c13,
        c22_pa: draft.c22 ?? draft.c11,
        c23_pa: draft.c23 ?? draft.c12,
        c33_pa: draft.c33,
        c44_pa: draft.c44,
        c55_pa: draft.c55 ?? draft.c44,
        c66_pa: draft.c66 ?? draft.c44,
      };
      break;
    case "anisotropic":
      // fullmag-ir StiffnessTensorIR::AnisotropicVoigt21 serializes as "anisotropic_voigt21".
      stiffness = {
        symmetry: "anisotropic_voigt21",
        upper_triangle_pa: [...(draft.voigt21Pa ?? new Array<number>(21).fill(0))],
      };
      break;
  }

  let damping: JsonObject;
  if (draft.mechanicalDampingKind !== undefined) {
    switch (draft.mechanicalDampingKind) {
      case "none":
        damping = { kind: "none" };
        break;
      case "mass_proportional":
        damping =
          Number.isFinite(draft.mechanicalDampingEta) && draft.mechanicalDampingEta > 0
            ? { kind: "mass_proportional", eta_m_per_s: draft.mechanicalDampingEta }
            : { kind: "none" };
        break;
      case "kelvin_voigt": {
        let viscosity: number[] = [...(draft.kelvinVoigtPaS ?? new Array<number>(21).fill(0))];
        if (draft.kelvinVoigtMode !== "voigt21") {
          const mat = draftToStiffness6x6(draft);
          if (mat) {
            const resolved = resolveKelvinVoigtFromFQ(
              mat,
              draft.kelvinVoigtFqL ?? 1e13,
              draft.kelvinVoigtFqT ?? 1e13,
            );
            if (resolved.ok) viscosity = resolved.viscosityVoigtPaS;
          }
        }
        damping = { kind: "kelvin_voigt", viscosity_voigt_pa_s: viscosity };
        break;
      }
      case "rayleigh":
        damping = {
          kind: "rayleigh",
          alpha_r_per_s: draft.rayleighAlphaR ?? 0,
          beta_r_s: draft.rayleighBetaR ?? 0,
        };
        break;
      case "combined":
        damping = {
          kind: "combined",
          eta_m_per_s: draft.mechanicalDampingEta,
          viscosity_voigt_pa_s: [...(draft.kelvinVoigtPaS ?? new Array<number>(21).fill(0))],
        };
        break;
    }
  } else {
    // Partial drafts (e.g. legacy scalar callers) preserve existing non-scalar damping from existingModule
    const existingDamping = asRecord(existingModule?.damping);
    const existingDampingKind =
      typeof existingDamping?.kind === "string" ? existingDamping.kind : null;
    const hasPositiveEta =
      Number.isFinite(draft.mechanicalDampingEta) && draft.mechanicalDampingEta > 0;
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
  }

  const crystalRotationIr: JsonValue | undefined =
    "crystalRotationSo3" in draft
      ? draft.crystalRotationSo3 != null
        ? (draft.crystalRotationSo3.map((row) => [...row]) as JsonValue)
        : undefined
      : existingModule?.crystal_rotation_so3 != null
        ? (existingModule.crystal_rotation_so3 as JsonValue)
        : undefined;

  const kinematics =
    "elasticKinematics" in draft && draft.elasticKinematics !== undefined
      ? normalizeElasticKinematics(draft.elasticKinematics)
      : normalizeElasticKinematics(existingModule?.kinematics);
  const constitutiveModel =
    "finiteStrainConstitutiveModel" in draft && draft.finiteStrainConstitutiveModel !== undefined
      ? normalizeFiniteStrainConstitutiveModel(draft.finiteStrainConstitutiveModel)
      : normalizeFiniteStrainConstitutiveModel(existingModule?.constitutive_model);

  return {
    id:
      typeof existingModule?.id === "string" && existingModule.id.trim().length > 0
        ? existingModule.id
        : `${objectId}_elasticity`,
    object_id: objectId,
    density_kg_m3: draft.density,
    stiffness,
    damping,
    ...(crystalRotationIr !== undefined ? { crystal_rotation_so3: crystalRotationIr } : {}),
    ...(existingModule?.absorbing_boundary != null
      ? { absorbing_boundary: existingModule.absorbing_boundary as JsonValue }
      : {}),
    thermal_bath_enabled:
      typeof existingModule?.thermal_bath_enabled === "boolean"
        ? existingModule.thermal_bath_enabled
        : false,
    ...(kinematics !== "small_strain" ? { kinematics } : {}),
    ...(constitutiveModel !== "saint_venant_kirchhoff"
      ? { constitutive_model: constitutiveModel }
      : {}),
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
    | "elasticSymmetry"
    | "youngsModulusPa"
    | "poissonsRatio"
    | "c11"
    | "c12"
    | "c44"
  > &
    Partial<
      Pick<
        UnifiedObjectMaterialDraft,
        "includeBarnettGyromagnetic" | "includeShapeRotation" | "shapeNormal"
      >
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
    case "cubic": {
      let c11Pa = draft.c11;
      let c12Pa = draft.c12;
      let c44Pa = draft.c44;
      if (draft.elasticSymmetry === "isotropic") {
        const { youngsModulusPa: e, poissonsRatio: nu } = draft;
        if (e > 0 && nu > -1 && nu < 0.5) {
          const muPa = e / (2 * (1 + nu));
          const lambdaPa = (e * nu) / ((1 + nu) * (1 - 2 * nu));
          c11Pa = lambdaPa + 2 * muPa;
          c12Pa = lambdaPa;
          c44Pa = muPa;
        }
      }
      const b1 = draft.magnetoelasticB1Input === "lambda100"
        ? cubicLambda100ToB1Pa(draft.lambda100, c11Pa, c12Pa) ?? draft.b1
        : draft.b1;
      const b2 = draft.magnetoelasticB2Input === "lambda111"
        ? cubicLambda111ToB2Pa(draft.lambda111, c44Pa) ?? draft.b2
        : draft.b2;
      law = {
        kind: "cubic",
        name: lawName,
        b1,
        b2,
      };
      break;
    }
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

  const includeShapeRotation =
    typeof draft.includeShapeRotation === "boolean"
      ? draft.includeShapeRotation
      : typeof existingModule?.include_shape_rotation === "boolean"
        ? existingModule.include_shape_rotation
        : false;
  const includeBarnettGyromagnetic =
    typeof draft.includeBarnettGyromagnetic === "boolean"
      ? draft.includeBarnettGyromagnetic
      : typeof existingModule?.include_barnett_gyromagnetic === "boolean"
        ? existingModule.include_barnett_gyromagnetic
        : false;
  const existingNormalRaw =
    Array.isArray(existingModule?.shape_normal) &&
    existingModule.shape_normal.length === 3 &&
    existingModule.shape_normal.every((c) => typeof c === "number" && Number.isFinite(c))
      ? (existingModule.shape_normal as [number, number, number])
      : DEFAULT_SHAPE_NORMAL;
  const candidateNormal = draft.shapeNormal ?? existingNormalRaw;
  const normalizedNormal = normalizeShapeNormal(candidateNormal);
  const shapeNormal: [number, number, number] = normalizedNormal.ok
    ? normalizedNormal.unit
    : [...DEFAULT_SHAPE_NORMAL];

  return {
    id:
      typeof existingModule?.id === "string" && existingModule.id.trim().length > 0
        ? existingModule.id
        : `${objectId}_magnetoelastic`,
    object_id: objectId,
    law,
    include_lattice_rotation: draft.includeLatticeRotation,
    include_shape_rotation: includeShapeRotation,
    include_barnett_gyromagnetic: includeBarnettGyromagnetic,
    anisotropy_reference: draft.anisotropyReference,
    shape_normal: shapeNormal,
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
