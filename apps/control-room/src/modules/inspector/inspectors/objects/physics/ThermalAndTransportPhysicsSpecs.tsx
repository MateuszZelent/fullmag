"use client";

import type {
  JsonObject,
  PhysicsGraphModuleResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import type { Selection } from "@/kernel/selection/selectionTypes";
import {
  DEFAULT_SHAPE_NORMAL,
  normalizeShapeNormal,
  toIrStiffnessSymmetry,
} from "@/shared/domain/material/elasticMath";
import type { InteractionDiscretization } from "@/shared/domain/physics/interactions";

import { TEMPERATURE_UNITS } from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorRowSpec } from "../../../template";
import { ElasticityModuleCard } from "./ElasticityModuleCard";
import { MagnetoelasticModuleCard } from "./MagnetoelasticModuleCard";
import { PiezoelectricModuleCard } from "./PiezoelectricModuleCard";
import {
  asJsonRecord,
  type PhysicsModuleDraft,
} from "./physicsShared";
import {
  applyVdwThermodynamicsOrDynamicsStudyPatch,
  buildVdwThermodynamicsAndLlbRows,
} from "./VdwThermodynamicsAndLlbSpecs";

function buildStiffnessFromDraft(draft: PhysicsModuleDraft): JsonObject {
  switch (draft.elasticSymmetry) {
    case "isotropic":
      return {
        symmetry: "isotropic",
        lambda_pa: draft.elasticLambdaPa,
        mu_pa: draft.elasticMuPa,
      };
    case "cubic":
      return {
        symmetry: "cubic",
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c44_pa: draft.c44,
      };
    case "hexagonal":
      return {
        symmetry: "hexagonal",
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c13_pa: draft.c13,
        c33_pa: draft.c33,
        c44_pa: draft.c44,
      };
    case "trigonal_3m":
      return {
        symmetry: toIrStiffnessSymmetry(draft.elasticSymmetry) ?? draft.elasticSymmetry,
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c13_pa: draft.c13,
        c14_pa: draft.c14,
        c33_pa: draft.c33,
        c44_pa: draft.c44,
      };
    case "tetragonal_4mmm":
      return {
        symmetry: toIrStiffnessSymmetry(draft.elasticSymmetry) ?? draft.elasticSymmetry,
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c13_pa: draft.c13,
        c33_pa: draft.c33,
        c44_pa: draft.c44,
        c66_pa: draft.c66,
      };
    case "orthorhombic":
      return {
        symmetry: "orthorhombic",
        c11_pa: draft.c11,
        c12_pa: draft.c12,
        c13_pa: draft.c13,
        c22_pa: draft.c22,
        c23_pa: draft.c23,
        c33_pa: draft.c33,
        c44_pa: draft.c44,
        c55_pa: draft.c55,
        c66_pa: draft.c66,
      };
    case "anisotropic_voigt_21":
      return {
        symmetry: toIrStiffnessSymmetry(draft.elasticSymmetry) ?? draft.elasticSymmetry,
        upper_triangle_pa: [...draft.elasticUpperTrianglePa],
      };
  }
}

function buildDampingFromDraft(draft: PhysicsModuleDraft): JsonObject {
  switch (draft.elasticDampingKind) {
    case "none":
      return { kind: "none" };
    case "rayleigh":
      return {
        kind: "rayleigh",
        alpha_r_per_s: draft.elasticRayleighAlphaPerS,
        beta_r_s: draft.elasticRayleighBetaS,
      };
    case "mass_proportional":
      return {
        kind: "mass_proportional",
        eta_m_per_s: draft.elasticMassProportionalEtaPerS,
      };
    case "kelvin_voigt":
      return {
        kind: "kelvin_voigt",
        viscosity_voigt_pa_s: [...draft.elasticKelvinVoigtViscosityPaS],
      };
    case "combined":
      return {
        kind: "combined",
        eta_m_per_s: draft.elasticMassProportionalEtaPerS,
        viscosity_voigt_pa_s: [...draft.elasticKelvinVoigtViscosityPaS],
      };
  }
}

export function buildElasticityAndMagnetoelasticObjectParams(
  draft: PhysicsModuleDraft,
): JsonObject | null {
  if (draft.moduleKind === "elasticity") {
    const preserved = draft.rawElasticityParams
      ? (structuredClone(draft.rawElasticityParams) as JsonObject)
      : {};
    delete preserved.kinematics;
    delete preserved.constitutive_model;
    return {
      ...preserved,
      density_kg_m3: draft.elasticDensityKgM3,
      stiffness: buildStiffnessFromDraft(draft),
      damping: buildDampingFromDraft(draft),
      thermal_bath_enabled: draft.elasticThermalBathEnabled,
      ...(draft.elasticKinematics !== "small_strain"
        ? { kinematics: draft.elasticKinematics }
        : {}),
      ...(draft.elasticConstitutiveModel !== "saint_venant_kirchhoff"
        ? { constitutive_model: draft.elasticConstitutiveModel }
        : {}),
    };
  }
  if (draft.moduleKind === "magnetoelastic") {
    const preserved = draft.rawMagnetoelasticParams
      ? (structuredClone(draft.rawMagnetoelasticParams) as JsonObject)
      : {};
    const existingLaw = asJsonRecord(preserved.law);
    const lawName =
      typeof existingLaw?.name === "string" && existingLaw.name.trim()
        ? existingLaw.name
        : `${draft.objectId ?? "object"}_mel`;
    let law: JsonObject;
    if (draft.melLawKind === "isotropic") {
      law = {
        kind: "isotropic",
        name: lawName,
        lambda_s: draft.melLambdaS,
      };
    } else if (draft.melLawKind === "hexagonal") {
      law = {
        kind: "hexagonal",
        name: lawName,
        b1_pa: draft.b1,
        b2_pa: draft.b2,
        b3_pa: draft.melB3Pa,
        b4_pa: draft.melB4Pa,
      };
    } else {
      law = {
        kind: "cubic",
        name: lawName,
        b1: draft.b1,
        b2: draft.b2,
      };
    }
    const normalizedNormal = normalizeShapeNormal(draft.melShapeNormal);
    const shapeNormalPayload: [number, number, number] = normalizedNormal.ok
      ? normalizedNormal.unit
      : [...DEFAULT_SHAPE_NORMAL];
    return {
      ...preserved,
      law,
      include_lattice_rotation: draft.melIncludeLatticeRotation,
      include_shape_rotation: draft.melIncludeShapeRotation,
      include_barnett_gyromagnetic: draft.melIncludeBarnettGyromagnetic,
      anisotropy_reference: draft.melAnisotropyReference,
      shape_normal: shapeNormalPayload,
    };
  }
  return null;
}

export interface ScopedModuleLink {
  id: string;
  kind: string;
  label: string;
  selection: Omit<Selection, "moduleSource">;
}

export function buildObjectTransportAndSpinLinks(
  objectId: string,
  modules: readonly PhysicsGraphModuleResource[] | undefined,
): readonly ScopedModuleLink[] {
  const mods = modules ?? [];
  const links: ScopedModuleLink[] = [];
  for (const mod of mods) {
    const kind = String(mod.kind ?? "");
    if (
      kind !== "current_transport" &&
      kind !== "spin_transport" &&
      kind !== "spin_torque" &&
      kind !== "oersted_field"
    ) {
      continue;
    }
    const scopes = Array.isArray(mod.applies_to) ? mod.applies_to : [];
    const targetsObject = scopes.some(
      (s) => "object_id" in s && s.object_id === objectId,
    );
    if (!targetsObject) continue;
    const id = String(mod.id ?? "");
    const label = String(mod.presentation?.label ?? id);
    const nodeId = `model:object:${objectId}:physics:module:${encodeURIComponent(id)}`;
    const selectionItem: Omit<Selection, "moduleSource"> =
      kind === "current_transport"
        ? {
            kind: "physics.current-transport",
            label,
            nodeId,
            objectId,
            ref: {
              currentTransportId: id,
              kind: "physics.current-transport",
              nodeId,
              type: "current-transport",
            },
          }
        : kind === "spin_transport"
          ? {
              kind: "physics.spin-transport",
              label,
              nodeId,
              objectId,
              ref: {
                kind: "physics.spin-transport",
                nodeId,
                spinTransportId: id,
                type: "spin-transport",
              },
            }
          : kind === "spin_torque"
            ? {
                kind: "physics.spin-torque",
                label,
                nodeId,
                objectId,
                ref: {
                  kind: "physics.spin-torque",
                  nodeId,
                  spinTorqueId: id,
                  type: "spin-torque",
                },
              }
            : {
                kind: "physics.oersted-field",
                label,
                nodeId,
                objectId,
                ref: {
                  kind: "physics.oersted-field",
                  nodeId,
                  oerstedFieldId: id,
                  type: "oersted-field",
                },
              };
    links.push({
      id,
      kind,
      label,
      selection: selectionItem,
    });
  }
  return links;
}

export function buildThermalElasticAndPbcRows(
  sceneStudy: unknown,
  interactionDiscretization: InteractionDiscretization,
  sceneResource?: SceneResource | null,
): InspectorRowSpec<PhysicsModuleDraft>[] {
  return [
    /* Continuum Elasticity interactive module card */
    {
      type: "custom",
      wide: true,
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "elasticity",
      render: ({ draft: d, setField }) => (
        <ElasticityModuleCard
          value={{
            symmetry: d.elasticSymmetry,
            densityKgM3: d.elasticDensityKgM3,
            lambdaPa: d.elasticLambdaPa,
            muPa: d.elasticMuPa,
            c11: d.c11,
            c12: d.c12,
            c13: d.c13,
            c14: d.c14,
            c22: d.c22,
            c23: d.c23,
            c33: d.c33,
            c44: d.c44,
            c55: d.c55,
            c66: d.c66,
            upperTrianglePa: d.elasticUpperTrianglePa,
            dampingKind: d.elasticDampingKind,
            rayleighAlphaPerS: d.elasticRayleighAlphaPerS,
            rayleighBetaS: d.elasticRayleighBetaS,
            massProportionalEtaPerS: d.elasticMassProportionalEtaPerS,
            kelvinVoigtViscosityPaS: d.elasticKelvinVoigtViscosityPaS,
            thermalBathEnabled: d.elasticThermalBathEnabled,
            kinematics: d.elasticKinematics,
            constitutiveModel: d.elasticConstitutiveModel,
            hasCrystalRotation: d.rawElasticityParams?.crystal_rotation_so3 != null,
            absorbingBoundary: asJsonRecord(d.rawElasticityParams?.absorbing_boundary)
              ? (asJsonRecord(d.rawElasticityParams?.absorbing_boundary) as JsonObject)
              : null,
            isFemLane: interactionDiscretization === "fem",
            hasMagnetoelasticCoupling: (() => {
              if (!d.objectId) return false;
              const canonical = (sceneResource?.magnetoelastic_modules ?? []).find(
                (module) => module.object_id === d.objectId && module.enabled !== false,
              );
              const sceneObject = sceneResource?.objects?.find((object) => object.id === d.objectId);
              const objectRecord = asJsonRecord(sceneObject);
              const stackModule = Array.isArray(objectRecord?.physics_stack)
                ? objectRecord.physics_stack
                    .map(asJsonRecord)
                    .find((module) => module?.kind === "magnetoelastic" && module.enabled !== false)
                : null;
              return Boolean(canonical || stackModule);
            })(),
            displacementOrder:
              typeof asJsonRecord(sceneStudy)?.displacement_order === "number"
                ? (asJsonRecord(sceneStudy)?.displacement_order as number)
                : typeof d.rawElasticityParams?.displacement_order === "number"
                  ? (d.rawElasticityParams.displacement_order as number)
                  : null,
            useTaylorHoodP2P1:
              typeof asJsonRecord(sceneStudy)?.use_taylor_hood_p2_p1 === "boolean"
                ? (asJsonRecord(sceneStudy)?.use_taylor_hood_p2_p1 as boolean)
                : typeof d.rawElasticityParams?.use_taylor_hood_p2_p1 === "boolean"
                  ? (d.rawElasticityParams.use_taylor_hood_p2_p1 as boolean)
                  : null,
          }}
          onChange={(patch) => {
            if (patch.symmetry !== undefined) setField("elasticSymmetry", patch.symmetry);
            if (patch.densityKgM3 !== undefined) setField("elasticDensityKgM3", patch.densityKgM3);
            if (patch.lambdaPa !== undefined) setField("elasticLambdaPa", patch.lambdaPa);
            if (patch.muPa !== undefined) setField("elasticMuPa", patch.muPa);
            if (patch.c11 !== undefined) setField("c11", patch.c11);
            if (patch.c12 !== undefined) setField("c12", patch.c12);
            if (patch.c13 !== undefined) setField("c13", patch.c13);
            if (patch.c14 !== undefined) setField("c14", patch.c14);
            if (patch.c22 !== undefined) setField("c22", patch.c22);
            if (patch.c23 !== undefined) setField("c23", patch.c23);
            if (patch.c33 !== undefined) setField("c33", patch.c33);
            if (patch.c44 !== undefined) setField("c44", patch.c44);
            if (patch.c55 !== undefined) setField("c55", patch.c55);
            if (patch.c66 !== undefined) setField("c66", patch.c66);
            if (patch.upperTrianglePa !== undefined) {
              setField("elasticUpperTrianglePa", patch.upperTrianglePa);
            }
            if (patch.dampingKind !== undefined) setField("elasticDampingKind", patch.dampingKind);
            if (patch.rayleighAlphaPerS !== undefined) {
              setField("elasticRayleighAlphaPerS", patch.rayleighAlphaPerS);
            }
            if (patch.rayleighBetaS !== undefined) {
              setField("elasticRayleighBetaS", patch.rayleighBetaS);
            }
            if (patch.massProportionalEtaPerS !== undefined) {
              setField("elasticMassProportionalEtaPerS", patch.massProportionalEtaPerS);
            }
            if (patch.kelvinVoigtViscosityPaS !== undefined) {
              setField("elasticKelvinVoigtViscosityPaS", patch.kelvinVoigtViscosityPaS);
            }
            if (patch.thermalBathEnabled !== undefined) {
              setField("elasticThermalBathEnabled", patch.thermalBathEnabled);
            }
            if (patch.kinematics !== undefined) {
              setField("elasticKinematics", patch.kinematics);
            }
            if (patch.constitutiveModel !== undefined) {
              setField("elasticConstitutiveModel", patch.constitutiveModel);
            }
            if (patch.absorbingBoundary !== undefined) {
              const nextParams = structuredClone(d.rawElasticityParams ?? {});
              if (patch.absorbingBoundary === null) {
                delete nextParams.absorbing_boundary;
              } else {
                nextParams.absorbing_boundary = patch.absorbingBoundary;
              }
              setField("rawElasticityParams", nextParams);
            }
          }}
        />
      ),
    },
    /* Coupled Piezoelectricity interactive module card */
    {
      type: "custom",
      wide: true,
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "piezoelectricity",
      render: ({ draft: d, setField }) => (
        <PiezoelectricModuleCard
          elasticRotation={d.piezoElasticRotation}
          value={{
            eVoigtCPerM2: d.piezoEVoigtCPerM2,
            epsilonSUpperFPerM: d.piezoEpsilonSUpperFPerM,
            freeChargeDensityCPerM3: d.piezoFreeChargeDensityCPerM3,
            crystalRotationSo3: d.piezoCrystalRotationSo3,
          }}
          onChange={(patch) => {
            if (patch.eVoigtCPerM2 !== undefined) {
              setField("piezoEVoigtCPerM2", patch.eVoigtCPerM2);
            }
            if (patch.epsilonSUpperFPerM !== undefined) {
              setField("piezoEpsilonSUpperFPerM", patch.epsilonSUpperFPerM);
            }
            if (patch.freeChargeDensityCPerM3 !== undefined) {
              setField("piezoFreeChargeDensityCPerM3", patch.freeChargeDensityCPerM3);
            }
            if (patch.crystalRotationSo3 !== undefined) {
              setField("piezoCrystalRotationSo3", patch.crystalRotationSo3);
            }
          }}
        />
      ),
    },
    /* Magnetoelastic interactive module card */
    {
      type: "custom",
      wide: true,
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "magnetoelastic",
      render: ({ draft: d, setField }) => (
        <MagnetoelasticModuleCard
          value={{
            lawKind: d.melLawKind,
            b1: d.b1,
            b2: d.b2,
            b3Pa: d.melB3Pa,
            b4Pa: d.melB4Pa,
            lambdaS: d.melLambdaS,
            includeLatticeRotation: d.melIncludeLatticeRotation,
            includeBarnettGyromagnetic: d.melIncludeBarnettGyromagnetic,
            includeShapeRotation: d.melIncludeShapeRotation,
            shapeNormal: d.melShapeNormal,
            anisotropyReference: d.melAnisotropyReference,
          }}
          onChange={(patch) => {
            if (patch.lawKind !== undefined) setField("melLawKind", patch.lawKind);
            if (patch.b1 !== undefined) setField("b1", patch.b1);
            if (patch.b2 !== undefined) setField("b2", patch.b2);
            if (patch.b3Pa !== undefined) setField("melB3Pa", patch.b3Pa);
            if (patch.b4Pa !== undefined) setField("melB4Pa", patch.b4Pa);
            if (patch.lambdaS !== undefined) setField("melLambdaS", patch.lambdaS);
            if (patch.includeLatticeRotation !== undefined) {
              setField("melIncludeLatticeRotation", patch.includeLatticeRotation);
            }
            if (patch.includeBarnettGyromagnetic !== undefined) {
              setField("melIncludeBarnettGyromagnetic", patch.includeBarnettGyromagnetic);
            }
            if (patch.includeShapeRotation !== undefined) {
              setField("melIncludeShapeRotation", patch.includeShapeRotation);
            }
            if (patch.shapeNormal !== undefined) {
              setField("melShapeNormal", patch.shapeNormal);
            }
            if (patch.anisotropyReference !== undefined) {
              setField("melAnisotropyReference", patch.anisotropyReference);
            }
          }}
        />
      ),
    },
    /* Thermal Noise (`study.thermal_noise`) */
    {
      key: "temperatureK",
      type: "quantity",
      label: "Bath temperature",
      symbol: <>T</>,
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "thermal_noise",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.enabled && !(v > 0)
          ? "Bath temperature must be strictly positive (T > 0 K)."
          : null,
    },
    {
      key: "thermalSeed",
      type: "text",
      mono: true,
      label: "Deterministic PRNG seed",
      placeholder: "Leave empty for entropy",
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "thermal_noise",
      validate: (v: string, d: PhysicsModuleDraft) => {
        if (!d.enabled || v.trim() === "") return null;
        return /^[1-9][0-9]*$/.test(v.trim())
          ? null
          : "Seed must be a positive decimal integer without leading zeroes (e.g. 42).";
      },
    },
    /* Periodic BC (`study.pbc`) */
    {
      key: "pbcAxes",
      type: "toggles",
      label: "Periodic translation axes",
      structural: true,
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "periodic_bc",
      options: [
        { value: "x", label: "X periodic" },
        { value: "y", label: "Y periodic" },
        { value: "z", label: "Z periodic" },
      ],
      validate: (axes: readonly string[], d: PhysicsModuleDraft) =>
        d.enabled && axes.length === 0
          ? "Select at least one periodic axis (1D, 2D, or 3D)."
          : null,
    },
    {
      key: "pbcDemag",
      type: "segmented",
      label: "Demag boundary kernel",
      structural: true,
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "periodic_bc",
      options: [
        { value: "truncated_images", label: "Truncated images" },
        { value: "periodic_airbox_k0", label: "Periodic airbox k=0" },
        { value: "open", label: "Open (no demag)" },
      ],
      validate: (val: string, d: PhysicsModuleDraft) => {
        const studyRec = asJsonRecord(sceneStudy);
        if (
          d.enabled &&
          d.pbcAxes.length > 0 &&
          studyRec?.demag_enabled !== false &&
          val === "open"
        ) {
          return "Periodic axes with active demagnetization require 'Truncated images' or 'Periodic airbox k=0'.";
        }
        return null;
      },
    },
    {
      key: "pbcImagesX",
      type: "number",
      integer: true,
      min: 1,
      label: "Image repeats along X",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "periodic_bc" &&
        d.pbcDemag === "truncated_images" &&
        d.pbcAxes.includes("x"),
    },
    {
      key: "pbcImagesY",
      type: "number",
      integer: true,
      min: 1,
      label: "Image repeats along Y",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "periodic_bc" &&
        d.pbcDemag === "truncated_images" &&
        d.pbcAxes.includes("y"),
    },
    {
      key: "pbcImagesZ",
      type: "number",
      integer: true,
      min: 1,
      label: "Image repeats along Z",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "periodic_bc" &&
        d.pbcDemag === "truncated_images" &&
        d.pbcAxes.includes("z"),
    },
    ...buildVdwThermodynamicsAndLlbRows(),
  ];
}

export function applyThermalOrPbcStudyPatch(
  draft: PhysicsModuleDraft,
  studyPatch: JsonObject,
): boolean {
  if (draft.moduleKind === "thermal_noise") {
    studyPatch.thermal_noise = draft.enabled
      ? {
          temperature: draft.temperatureK,
          seed: draft.thermalSeed.trim() ? draft.thermalSeed.trim() : null,
        }
      : null;
    return true;
  }
  if (draft.moduleKind === "periodic_bc") {
    studyPatch.pbc = draft.enabled
      ? {
          axes: [
            draft.pbcAxes.includes("x") ? "periodic" : "open",
            draft.pbcAxes.includes("y") ? "periodic" : "open",
            draft.pbcAxes.includes("z") ? "periodic" : "open",
          ],
          demag: draft.pbcDemag,
          ...(draft.pbcDemag === "truncated_images"
            ? {
                image_counts: [
                  draft.pbcAxes.includes("x") ? draft.pbcImagesX : 0,
                  draft.pbcAxes.includes("y") ? draft.pbcImagesY : 0,
                  draft.pbcAxes.includes("z") ? draft.pbcImagesZ : 0,
                ],
              }
            : {}),
        }
      : null;
    return true;
  }
  return applyVdwThermodynamicsOrDynamicsStudyPatch(draft, studyPatch);
}
