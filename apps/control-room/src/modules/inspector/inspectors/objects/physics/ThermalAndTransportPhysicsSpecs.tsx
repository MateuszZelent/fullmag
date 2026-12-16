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

import {
  TEMPERATURE_UNITS,
} from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorRowSpec } from "../../../template";
import {
  formatCurvilinearScalarSampledSummary,
  SCALAR_FIELD_MODE_OPTIONS,
  SCALAR_FUNCTION_FRAME_OPTIONS,
} from "../curvilinearScalarField";
import { ElasticityModuleCard } from "./ElasticityModuleCard";
import { MagnetoelasticModuleCard } from "./MagnetoelasticModuleCard";
import { PiezoelectricModuleCard } from "./PiezoelectricModuleCard";
import {
  asJsonRecord,
  type PhysicsModuleDraft,
} from "./physicsShared";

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
    /* Spatial Tc_field & StrainThermodynamicLaw (`study.thermodynamics` + `tc` field) */
    {
      key: "tcMode",
      type: "segmented",
      label: "Curie temperature field",
      symbol: (
        <>
          T<sub>c</sub>(r)
        </>
      ),
      structural: true,
      options: SCALAR_FIELD_MODE_OPTIONS,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.scopeKind === "object",
      hint: "Uniform scalar Tc on assigned material or spatially varying Tc(x, y, z) field in K (e.g. strain-enhanced Tc at wrinkle crest).",
    },
    {
      key: "tcScalar",
      type: "quantity",
      label: "Reference Curie temperature",
      symbol: (
        <>
          T<sub>c</sub>
        </>
      ),
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "uniform",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "uniform" &&
        !(v > 0)
          ? "Curie temperature Tc must be strictly positive (> 0 K)."
          : null,
    },
    {
      key: "tcFrame",
      type: "segmented",
      label: "Tc(r) coordinate frame",
      options: SCALAR_FUNCTION_FRAME_OPTIONS,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "function",
    },
    {
      key: "tcExpr",
      type: "expression",
      label: "Spatial Curie temperature Tc(r) (K)",
      symbol: (
        <>
          T<sub>c</sub>(r)
        </>
      ),
      placeholder: "61.0 + 45.0 * exp(-(x / 120e-9)**2)",
      allowedVariables: ["x", "y", "z"],
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "function",
      validate: (v: string, d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "function" &&
        v.trim().length === 0
          ? "Spatial Tc(r) expression is required."
          : null,
    },
    {
      type: "readonly",
      label: "Authored sampled Tc field",
      mono: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "sampled",
      format: (d: PhysicsModuleDraft) =>
        formatCurvilinearScalarSampledSummary(d.tcSampledField),
    },
    {
      key: "strainLawEnabled",
      type: "switch",
      label: "Enable StrainThermodynamicLaw scaling",
      structural: true,
      hint: "Applies Kuz'min Ms(T/Tc) and power-law A(r,T), K(r,T), D(r,T) renormalization from spatial Tc(r).",
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "thermodynamics",
    },
    {
      key: "strainTc0K",
      type: "quantity",
      label: "Unstrained reference Tc0",
      symbol: (
        <>
          T<sub>c0</sub>
        </>
      ),
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "Reference Tc0 must be strictly positive (> 0 K)." : null,
    },
    {
      key: "strainTemperatureSet",
      type: "switch",
      label: "Specify thermodynamic operating temperature",
      structural: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
    },
    {
      key: "strainTemperatureK",
      type: "quantity",
      label: "Operating temperature T",
      symbol: <>T</>,
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.strainLawEnabled &&
        d.strainTemperatureSet,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && d.strainTemperatureSet && !(v > 0)
          ? "Operating temperature T must be strictly positive (> 0 K)."
          : null,
    },
    {
      key: "strainNuA",
      type: "number",
      label: "Exchange scaling exponent",
      symbol: (
        <>
          &nu;<sub>A</sub>
        </>
      ),
      min: 0.01,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "nu_A must be strictly positive." : null,
    },
    {
      key: "strainNuK",
      type: "number",
      label: "Anisotropy scaling exponent",
      symbol: (
        <>
          &nu;<sub>K</sub>
        </>
      ),
      min: 0.01,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "nu_K must be strictly positive." : null,
    },
    {
      key: "strainNuD",
      type: "number",
      label: "DMI scaling exponent",
      symbol: (
        <>
          &nu;<sub>D</sub>
        </>
      ),
      min: 0.01,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "nu_D must be strictly positive." : null,
    },
    {
      key: "strainKuzminS",
      type: "number",
      label: "Kuz'min shape parameter",
      symbol: <>s</>,
      min: 0.01,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "Kuz'min s must be strictly positive." : null,
    },
    {
      key: "strainKuzminBeta",
      type: "number",
      label: "Critical exponent",
      symbol: <>&beta;</>,
      min: 0.01,
      max: 0.99,
      step: 0.01,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0 && v < 1)
          ? "Critical exponent beta must lie strictly in (0, 1)."
          : null,
    },
    {
      key: "strainAllowZeroMs",
      type: "switch",
      label: "Permit paramagnetic Ms = 0 subdomains",
      hint: "Allow Ms(r, T) = 0 where T >= Tc(r) without fail-closed rejection (essential for strained wrinkles at 60–90 K).",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
    },
    {
      key: "strainChiPmCurieConstantK",
      type: "number",
      label: "Paramagnetic Curie constant (K)",
      symbol: (
        <>
          C<sub>pm</sub>
        </>
      ),
      min: 0,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && v < 0
          ? "Paramagnetic Curie constant C_pm must be non-negative."
          : null,
    },
    /* Spin Dynamics Equation (`study.dynamics`: LLG vs LLB cleanly separated) */
    {
      key: "dynamicsKind",
      type: "segmented",
      label: "Spin dynamics formulation",
      structural: true,
      options: [
        { value: "llg", label: "LLG (|m| = 1)" },
        { value: "llb", label: "LLB (finite-T |m|)" },
      ],
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "llb_dynamics",
      hint: "LLG preserves unit magnetization length; LLB evolves unnormalized m in R^3 across Tc(r) with longitudinal susceptibility.",
    },
    {
      type: "readonly",
      label: "Active LLG contract",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llg",
      format: () =>
        "Constant-length Landau-Lifshitz-Gilbert dynamics (|m(r,t)| = 1). Configure Gilbert damping on Material and optional Brown noise in Thermal Stochastic Field.",
    },
    {
      key: "llbTemperatureK",
      type: "quantity",
      label: "LLB bath temperature",
      symbol: <>T</>,
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb" && !(v > 0)
          ? "LLB temperature_k must be strictly positive (> 0 K)."
          : null,
    },
    {
      key: "llbSpinS",
      type: "number",
      label: "Effective atomic spin S",
      symbol: <>S</>,
      min: 0.5,
      step: 0.5,
      hint: "Brillouin spin quantum number (1.5 for Cr3+ in Cr2Ge2Te6).",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb" && !(v > 0)
          ? "LLB spin_s must be strictly positive."
          : null,
    },
    {
      key: "llbLambdaDamp",
      type: "number",
      label: "Microscopic bath coupling",
      symbol: <>&lambda;</>,
      min: 1e-6,
      step: 0.005,
      hint: "Atomistic coupling parameter governing longitudinal (alpha_parallel) and transverse (alpha_perp) LLB damping.",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb" && !(v > 0)
          ? "LLB lambda_damp must be strictly positive."
          : null,
    },
    {
      key: "llbMuAtSet",
      type: "switch",
      label: "Explicit atomic magnetic moment (mu_at)",
      structural: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
    },
    {
      key: "llbMuAt",
      type: "number",
      label: "Atomic magnetic moment (A\u00b7m\u00b2)",
      symbol: (
        <>
          &mu;<sub>at</sub>
        </>
      ),
      min: 0,
      step: 1e-24,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" &&
        d.dynamicsKind === "llb" &&
        d.llbMuAtSet,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" &&
        d.dynamicsKind === "llb" &&
        d.llbMuAtSet &&
        !(v > 0)
          ? "Atomic magnetic moment mu_at must be strictly positive (> 0 A·m²)."
          : null,
    },
    {
      key: "llbStochastic",
      type: "switch",
      label: "Stochastic LLB thermal noise (sLLB)",
      structural: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
    },
    {
      key: "llbThermalSeed",
      type: "text",
      mono: true,
      label: "sLLB deterministic PRNG seed",
      placeholder: "Leave empty for entropy",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" &&
        d.dynamicsKind === "llb" &&
        d.llbStochastic,
      validate: (v: string, d: PhysicsModuleDraft) => {
        if (
          d.moduleKind !== "llb_dynamics" ||
          d.dynamicsKind !== "llb" ||
          !d.llbStochastic ||
          v.trim() === ""
        ) {
          return null;
        }
        return /^[1-9][0-9]*$/.test(v.trim())
          ? null
          : "Seed must be a positive decimal integer without leading zeroes.";
      },
    },
    {
      key: "llbMReg",
      type: "number",
      label: "Transverse regularization floor",
      symbol: (
        <>
          m<sub>reg</sub>
        </>
      ),
      min: 0,
      step: 1e-12,
      hint: "Guards transverse 1/(|m|^2 + m_reg^2) division near the paramagnetic phase.",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb" && !(v > 0)
          ? "LLB regularization floor m_reg must be strictly positive."
          : null,
    },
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
  if (draft.moduleKind === "thermodynamics") {
    studyPatch.thermodynamics = draft.strainLawEnabled
      ? {
          allow_zero_ms: draft.strainAllowZeroMs,
          scaling: {
            tc0_k: draft.strainTc0K,
            nu_a: draft.strainNuA,
            nu_k: draft.strainNuK,
            nu_d: draft.strainNuD,
            kuzmin_s: draft.strainKuzminS,
            kuzmin_beta: draft.strainKuzminBeta,
            temperature_k: draft.strainTemperatureSet ? draft.strainTemperatureK : null,
            allow_zero_ms: draft.strainAllowZeroMs,
            chi_pm_curie_constant_k: draft.strainChiPmCurieConstantK,
          },
        }
      : null;
    return true;
  }
  if (draft.moduleKind === "llb_dynamics") {
    studyPatch.dynamics =
      draft.dynamicsKind === "llb"
        ? {
            kind: "llb",
            temperature_k: draft.llbTemperatureK,
            spin_s: draft.llbSpinS,
            lambda_damp: draft.llbLambdaDamp,
            ...(draft.llbMuAtSet ? { mu_at: draft.llbMuAt } : {}),
            stochastic: draft.llbStochastic,
            ...(draft.llbStochastic && draft.llbThermalSeed.trim()
              ? { thermal_seed: draft.llbThermalSeed.trim() }
              : {}),
            m_reg: draft.llbMReg,
          }
        : {
            kind: "llg",
          };
    return true;
  }
  return false;
}
