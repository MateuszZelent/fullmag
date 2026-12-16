import { createElement } from "react";

import type {
  JsonObject,
  ObjectInteractionResource,
  PhysicsGraphModuleResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import {
  resolveActiveLaneOperation,
  type useActiveLaneCapabilities,
} from "@/kernel/resources/useActiveLaneCapabilities";
import {
  interactionAvailabilityForDiscretization,
  validateInteractionDraftForDiscretization,
  type InteractionDiscretization,
} from "@/shared/domain/physics/interactions";
import {
  fromIrStiffnessSymmetry,
  DEFAULT_SHAPE_NORMAL,
  normalizeElasticKinematics,
  normalizeFiniteStrainConstitutiveModel,
  validateFiniteStrainElasticityCompatibility,
  validateShapeNormal,
} from "@/shared/domain/material/elasticMath";
import {
  defaultPermittivityUpper6,
  defaultPiezoelectricEVoigt,
  parseCrystalRotationSo3,
  parsePermittivityUpper6,
  parsePiezoEVoigt3x6,
  validatePiezoelectricModuleDraft,
} from "@/shared/domain/physics/piezoelectricPresets";

import type { SceneObjectItem as SceneObject } from "../../../panels/model-roots/SpecInspectorHost";
import {
  parseCurvilinearVectorField,
  validateCurvilinearVectorField,
} from "../curvilinearNormalField";
import {
  findObjectMaterialParameterField,
  parseCurvilinearScalarField,
  validateCurvilinearScalarField,
} from "../curvilinearScalarField";
import {
  activeLaneOperationIdForModule,
  activeObjectScopedDmiKind,
  asJsonRecord,
  findObjectPhysicsStackEntry,
  findSceneMechanicsModule,
  formatGraphAppliesTo,
  formatGraphCapability,
  isRestFetchableInteractionKind,
  resolveTargetStudyExchangeEnabled,
  ROTATED_DMI_EXCHANGE_ERROR,
  studyRotatedDmiNumber,
  type CanonicalPhysicsModuleKind,
  type GraphModuleProvenanceSummary,
  type PhysicsModuleDraft,
} from "./physicsShared";
import {
  DEFAULT_VISCOSITY_VOIGT_21_PA_S,
  DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA,
  validateStiffnessTensorSpd,
} from "./ElasticityModuleCard";

export const effectiveFieldMath = createElement(
  "math",
  {
    display: "block",
    "aria-label":
      "Effective field B eff equals minus one over Ms times variational derivative of energy density E with respect to m",
  },
  createElement(
    "mrow",
    null,
    createElement(
      "msub",
      null,
      createElement("mi", null, "B"),
      createElement("mtext", null, "eff"),
    ),
    createElement("mo", null, "="),
    createElement("mo", null, "\u2212"),
    createElement(
      "mfrac",
      null,
      createElement("mn", null, "1"),
      createElement(
        "msub",
        null,
        createElement("mi", null, "M"),
        createElement("mi", null, "s"),
      ),
    ),
    createElement(
      "mfrac",
      null,
      createElement(
        "mrow",
        null,
        createElement("mo", null, "\u03b4"),
        createElement("mi", null, "\u2130"),
      ),
      createElement(
        "mrow",
        null,
        createElement("mo", null, "\u03b4"),
        createElement("mi", null, "m"),
      ),
    ),
  ),
);

export function hydratePhysicsModuleBaseline(input: {
  currentSceneRevision?: number | null;
  matId: string | undefined;
  matProperties: unknown;
  moduleKind: CanonicalPhysicsModuleKind | null;
  objectId: string | null;
  objectInteractionData: ObjectInteractionResource | null | undefined;
  objectInteractionStatus: string;
  physicsActivation: string | undefined;
  physicsGraphModuleCount: number;
  physicsGraphSceneRevision?: number | null;
  physicsGraphStatus: string;
  physicsModuleId: string | undefined;
  rawKind: string;
  scene?: SceneResource | null;
  sceneObj: SceneObject | undefined;
  sceneStudy: unknown;
  scopeKind: "global" | "object";
  selectedGraphModule: PhysicsGraphModuleResource | null;
}): PhysicsModuleDraft {
  const {
    currentSceneRevision,
    matId,
    matProperties,
    moduleKind,
    objectId,
    objectInteractionData,
    objectInteractionStatus,
    physicsActivation,
    physicsGraphModuleCount,
    physicsGraphSceneRevision,
    physicsGraphStatus,
    physicsModuleId,
    rawKind,
    scene,
    sceneObj,
    sceneStudy,
    scopeKind,
    selectedGraphModule,
  } = input;

  const studyRec = asJsonRecord(sceneStudy) ?? {};
  const props = asJsonRecord(matProperties) ?? {};
  const matched = moduleKind
    ? findObjectPhysicsStackEntry(sceneObj, moduleKind)
    : null;
  const sceneMechanicsFallback =
    scopeKind === "object" &&
    (moduleKind === "elasticity" ||
      moduleKind === "magnetoelastic" ||
      moduleKind === "piezoelectricity")
      ? findSceneMechanicsModule(scene, objectId ?? sceneObj?.id, moduleKind)
      : null;
  const fetchedResource =
    scopeKind === "object" &&
    isRestFetchableInteractionKind(moduleKind) &&
    objectInteractionStatus === "ready" &&
    objectInteractionData
      ? objectInteractionData
      : null;
  const rawParamsSource =
    asJsonRecord(
      fetchedResource?.params ??
        matched?.params ??
        matched ??
        sceneMechanicsFallback,
    ) ?? null;
  const params = rawParamsSource ?? {};

  const readV3 = (
    v: unknown,
    fb: readonly [number, number, number],
  ): [number, number, number] =>
    Array.isArray(v) && v.length >= 3
      ? [Number(v[0]) || 0, Number(v[1]) || 0, Number(v[2]) || 0]
      : [fb[0], fb[1], fb[2]];

  const readStrain6 = (
    v: unknown,
  ): [number, number, number, number, number, number] | null =>
    Array.isArray(v) && v.length === 6
      ? [
          Number(v[0]) || 0,
          Number(v[1]) || 0,
          Number(v[2]) || 0,
          Number(v[3]) || 0,
          Number(v[4]) || 0,
          Number(v[5]) || 0,
        ]
      : null;

  const demagRealization =
    typeof studyRec.demag_realization === "string" &&
    studyRec.demag_realization.trim()
      ? studyRec.demag_realization.trim()
      : "auto";
  const extField =
    Array.isArray(studyRec.external_field) &&
    studyRec.external_field.length === 3
      ? readV3(studyRec.external_field, [0, 0, 0])
      : null;
  const rotDmiVal = studyRotatedDmiNumber(studyRec);
  const thermalNoiseRec = asJsonRecord(studyRec.thermal_noise);
  const dynamicsRec = asJsonRecord(studyRec.dynamics);
  const thermodynamicsRec = asJsonRecord(studyRec.thermodynamics);
  const scalingRec = asJsonRecord(thermodynamicsRec?.scaling);
  const pbcRec = asJsonRecord(studyRec.pbc);
  const pbcAxesRaw = Array.isArray(pbcRec?.axes) ? pbcRec.axes : null;
  const pbcAxes = pbcAxesRaw
    ? (["x", "y", "z"] as const).filter((_, i) => pbcAxesRaw[i] === "periodic")
    : [];
  const pbcImageCounts =
    Array.isArray(pbcRec?.image_counts) && pbcRec.image_counts.length === 3
      ? [
          Math.max(0, Math.trunc(Number(pbcRec.image_counts[0]) || 0)),
          Math.max(0, Math.trunc(Number(pbcRec.image_counts[1]) || 0)),
          Math.max(0, Math.trunc(Number(pbcRec.image_counts[2]) || 0)),
        ]
      : [10, 10, 10];

  let present = true;
  let enabled = true;
  if (scopeKind === "global") {
    switch (moduleKind) {
      case "exchange":
        present = true;
        enabled = studyRec.exchange_enabled !== false;
        break;
      case "demag":
        present = true;
        enabled = studyRec.demag_enabled !== false;
        break;
      case "zeeman":
        present = true;
        enabled = extField !== null;
        break;
      case "rotated_interfacial_dmi":
        present = true;
        enabled = rotDmiVal !== null;
        break;
      case "thermal_noise":
        present = true;
        enabled = thermalNoiseRec !== null;
        break;
      case "periodic_bc":
        present = true;
        enabled = pbcAxes.length > 0;
        break;
      case "thermodynamics":
        present = true;
        enabled = scalingRec !== null;
        break;
      case "llb_dynamics":
        present = true;
        enabled = String(dynamicsRec?.kind ?? "llg").toLowerCase() === "llb";
        break;
      default:
        present = true;
        enabled = physicsActivation !== "inactive";
    }
  } else if (fetchedResource) {
    present =
      moduleKind === "exchange" || moduleKind === "demag"
        ? true
        : fetchedResource.present;
    enabled = fetchedResource.present
      ? fetchedResource.enabled
      : physicsActivation === "active";
  } else if (matched) {
    present = true;
    enabled = matched.enabled !== false;
  } else if (sceneMechanicsFallback) {
    present = true;
    enabled = true;
  } else if (moduleKind === "exchange" || moduleKind === "demag") {
    present = true;
    enabled = physicsActivation !== "inactive";
  } else {
    present = physicsActivation === "active";
    enabled = physicsActivation === "active";
  }

  if (
    scopeKind === "object" &&
    moduleKind === "exchange" &&
    studyRec.exchange_enabled === false
  ) {
    enabled = false;
  }

  const strain6 = readStrain6(params.strain);
  const provenance: GraphModuleProvenanceSummary | null = selectedGraphModule
    ? {
        id: selectedGraphModule.id,
        kind: selectedGraphModule.kind,
        sourcePath: selectedGraphModule.source_path,
        activation: selectedGraphModule.activation,
        capabilitySummary: formatGraphCapability(
          selectedGraphModule.capability,
        ),
        appliesToSummary: formatGraphAppliesTo(selectedGraphModule),
        dependsOn: selectedGraphModule.depends_on,
      }
    : null;

  const resolvedCurrentSceneRev =
    currentSceneRevision !== undefined
      ? currentSceneRevision
      : typeof (scene as { revision?: unknown } | null | undefined)?.revision === "number" &&
          Number.isFinite((scene as { revision?: number }).revision)
        ? (scene as { revision: number }).revision
        : null;
  const graphBehindScene =
    physicsGraphSceneRevision !== undefined &&
    physicsGraphSceneRevision !== null &&
    resolvedCurrentSceneRev !== null &&
    physicsGraphSceneRevision < resolvedCurrentSceneRev;
  const isSyntheticKindId =
    Boolean(physicsModuleId) &&
    (physicsModuleId === moduleKind || physicsModuleId === rawKind);
  const missingFromGraph = Boolean(
    physicsModuleId &&
      !isSyntheticKindId &&
      present &&
      enabled &&
      !graphBehindScene &&
      physicsGraphStatus === "ready" &&
      physicsGraphModuleCount > 0 &&
      !selectedGraphModule,
  );

  const stiffnessRec = asJsonRecord(params.stiffness);
  const dampingRec = asJsonRecord(params.damping);
  const lawRec = asJsonRecord(params.law);
  const normalizedElasticSymmetry = fromIrStiffnessSymmetry(stiffnessRec?.symmetry);
  const elasticSymmetry: PhysicsModuleDraft["elasticSymmetry"] =
    normalizedElasticSymmetry === "anisotropic"
      ? "anisotropic_voigt_21"
      : normalizedElasticSymmetry ?? "cubic";
  const dampingKindRaw =
    typeof dampingRec?.kind === "string" ? dampingRec.kind : "none";
  const elasticDampingKind = (
    dampingKindRaw === "none" ||
    dampingKindRaw === "mass_proportional" ||
    dampingKindRaw === "kelvin_voigt" ||
    dampingKindRaw === "rayleigh" ||
    dampingKindRaw === "combined"
      ? dampingKindRaw
      : "none"
  );
  const lawKindRaw = typeof lawRec?.kind === "string" ? lawRec.kind : "cubic";
  const melLawKind =
    lawKindRaw === "isotropic" || lawKindRaw === "hexagonal" ? lawKindRaw : "cubic";

  const readNumber21 = (
    v: unknown,
    fallback: readonly number[],
  ): readonly number[] => {
    if (!Array.isArray(v) || v.length !== 21) return [...fallback];
    const parsed = v.map((entry) => Number(entry));
    return parsed.every((n) => Number.isFinite(n)) ? parsed : [...fallback];
  };
  const readFinite = (v: unknown, fallback: number): number =>
    typeof v === "number" && Number.isFinite(v) ? v : fallback;

  const clonedRawParams: JsonObject | null = rawParamsSource
    ? (structuredClone(rawParamsSource) as JsonObject)
    : null;

  const wholeObjectAxisAssignment = Array.isArray(sceneObj?.material_parameter_fields)
    ? sceneObj.material_parameter_fields.find(
        (entry) =>
          !entry.region_id && entry.parameter === "anisotropy_axis",
      )
    : undefined;
  const parsedUniaxialAxis = parseCurvilinearVectorField(
    params.axis_field ?? wholeObjectAxisAssignment?.value,
    params.axis,
    [0, 0, 1],
  );
  const wholeObjectDmiNormalAssignment = Array.isArray(
    sceneObj?.material_parameter_fields,
  )
    ? sceneObj.material_parameter_fields.find(
        (entry) =>
          !entry.region_id &&
          (entry.parameter as string) === "dmi_interface_normal",
      )
    : undefined;
  const parsedInterfaceNormal = parseCurvilinearVectorField(
    params.interface_normal_field ?? wholeObjectDmiNormalAssignment?.value,
    params.interface_normal,
    [0, 0, 1],
  );

  const wholeObjectAPerpField = findObjectMaterialParameterField(sceneObj, "aex_perp");
  const rawAPerpField = params.a_perp_field ?? wholeObjectAPerpField;
  const rawAPerpScalar =
    typeof params.a_perp === "number"
      ? params.a_perp
      : typeof props.A_perp === "number"
        ? props.A_perp
        : typeof props.exchange_stiffness_perp === "number"
          ? props.exchange_stiffness_perp
          : null;
  const vdwAnisotropicExchange =
    rawAPerpField !== null && rawAPerpField !== undefined
      ? true
      : rawAPerpScalar !== null && Number.isFinite(rawAPerpScalar);
  const parsedAPerp = parseCurvilinearScalarField(
    rawAPerpField,
    rawAPerpScalar,
    typeof props.Aex === "number" && props.Aex > 0 ? props.Aex * 0.1 : 0.1e-12,
    "0.1e-12",
    "J/m",
  );

  const wholeObjectTcField = findObjectMaterialParameterField(sceneObj, "tc");
  const rawTcScalar =
    typeof props.Tc === "number"
      ? props.Tc
      : typeof props.curie_temperature === "number"
        ? props.curie_temperature
        : null;
  const parsedTc = parseCurvilinearScalarField(
    wholeObjectTcField,
    rawTcScalar,
    61.0,
    "61.0 + 45.0 * exp(-(x / 120e-9)**2)",
    "K",
  );

  const strainLawEnabled = scalingRec !== null;
  const strainTemperatureRaw =
    typeof scalingRec?.temperature_k === "number" && Number.isFinite(scalingRec.temperature_k)
      ? scalingRec.temperature_k
      : null;

  const dynamicsKind: "llg" | "llb" =
    String(dynamicsRec?.kind ?? "llg").trim().toLowerCase() === "llb"
      ? "llb"
      : "llg";
  const llbMuAtRaw =
    typeof dynamicsRec?.mu_at === "number" && Number.isFinite(dynamicsRec.mu_at)
      ? dynamicsRec.mu_at
      : null;

  return {
    moduleId: physicsModuleId ?? rawKind,
    rawKind,
    moduleKind,
    scopeKind,
    objectId,
    objectName: sceneObj?.name?.trim() || objectId || "Global Physics",
    present:
      moduleKind === "thermodynamics" || moduleKind === "llb_dynamics" ? true : present,
    enabled:
      moduleKind === "thermodynamics"
        ? strainLawEnabled
        : moduleKind === "llb_dynamics"
          ? dynamicsKind === "llb"
          : enabled,
    aex: typeof props.Aex === "number" ? props.Aex : 13e-12,
    vdwAnisotropicExchange,
    aPerpMode: parsedAPerp.mode,
    aPerp: parsedAPerp.uniform,
    aPerpExpr: parsedAPerp.expr,
    aPerpFrame: parsedAPerp.frame,
    aPerpFunctionMeta: parsedAPerp.preservedFunctionMeta,
    aPerpSampledField: parsedAPerp.preservedSampledField,
    hasAssignedMaterial: Boolean(matId),
    demagRealization,
    zeemanVectorT: extField ?? readV3(params.field_t, [0, 0, 0.02]),
    ku1: typeof params.ku1 === "number" ? params.ku1 : 0,
    ku2: typeof params.ku2 === "number" ? params.ku2 : 0,
    uniaxialAxisMode: parsedUniaxialAxis.mode,
    uniaxialAxis: parsedUniaxialAxis.uniform,
    uniaxialAxisPolarity: parsedUniaxialAxis.polarity,
    uniaxialAxisSource: parsedUniaxialAxis.source,
    uniaxialAxisExprX: parsedUniaxialAxis.exprX,
    uniaxialAxisExprY: parsedUniaxialAxis.exprY,
    uniaxialAxisExprZ: parsedUniaxialAxis.exprZ,
    uniaxialAxisFrame: parsedUniaxialAxis.frame,
    uniaxialAxisFunctionMeta: parsedUniaxialAxis.preservedFunctionMeta,
    uniaxialAxisSampledField: parsedUniaxialAxis.preservedSampledField,
    materialMs: typeof props.Ms === "number" ? props.Ms : null,
    kc1: typeof params.kc1 === "number" ? params.kc1 : 4.8e4,
    kc2: typeof params.kc2 === "number" ? params.kc2 : 5.0e3,
    kc3: typeof params.kc3 === "number" ? params.kc3 : 0,
    cubicAxis1: readV3(params.axis1 ?? params.c1, [1, 0, 0]),
    cubicAxis2: readV3(params.axis2 ?? params.c2, [0, 1, 0]),
    dind:
      typeof params.dind === "number"
        ? params.dind
        : typeof props.Dind === "number"
          ? props.Dind
          : 1.0e-3,
    interfaceNormalMode: parsedInterfaceNormal.mode,
    interfaceNormal: parsedInterfaceNormal.uniform,
    interfaceNormalPolarity: parsedInterfaceNormal.polarity,
    interfaceNormalSource: parsedInterfaceNormal.source,
    interfaceNormalExprX: parsedInterfaceNormal.exprX,
    interfaceNormalExprY: parsedInterfaceNormal.exprY,
    interfaceNormalExprZ: parsedInterfaceNormal.exprZ,
    interfaceNormalFrame: parsedInterfaceNormal.frame,
    interfaceNormalFunctionMeta: parsedInterfaceNormal.preservedFunctionMeta,
    interfaceNormalSampledField: parsedInterfaceNormal.preservedSampledField,
    rotatedDmiD: rotDmiVal ?? 0.003,
    dbulk:
      typeof params.dbulk === "number"
        ? params.dbulk
        : typeof props.Dbulk === "number"
          ? props.Dbulk
          : 1.0e-3,
    b1: readFinite(lawRec?.b1 ?? lawRec?.b1_pa ?? params.b1, 3.48e5),
    b2: readFinite(lawRec?.b2 ?? lawRec?.b2_pa ?? params.b2, 6.96e5),
    melB3Pa: readFinite(lawRec?.b3_pa ?? params.b3_pa, 0),
    melB4Pa: readFinite(lawRec?.b4_pa ?? params.b4_pa, 0),
    melLawKind,
    melLambdaS: readFinite(lawRec?.lambda_s ?? params.lambda_s, 20e-6),
    melIncludeLatticeRotation: params.include_lattice_rotation !== false,
    melIncludeBarnettGyromagnetic: params.include_barnett_gyromagnetic === true,
    melIncludeShapeRotation: params.include_shape_rotation === true,
    melShapeNormal: readV3(params.shape_normal, DEFAULT_SHAPE_NORMAL),
    melAnisotropyReference:
      params.anisotropy_reference === "clamped" ? "clamped" : "stress_free",
    rawMagnetoelasticParams:
      moduleKind === "magnetoelastic" ? clonedRawParams : null,
    elasticSymmetry,
    elasticDensityKgM3: readFinite(params.density_kg_m3, 5170),
    elasticLambdaPa: readFinite(stiffnessRec?.lambda_pa, 107.7e9),
    elasticMuPa: readFinite(stiffnessRec?.mu_pa, 76.4e9),
    elasticDampingKind,
    elasticRayleighAlphaPerS: readFinite(dampingRec?.alpha_r_per_s, 0),
    elasticRayleighBetaS: readFinite(dampingRec?.beta_r_s, 0),
    elasticMassProportionalEtaPerS: readFinite(dampingRec?.eta_m_per_s, 0),
    elasticKelvinVoigtViscosityPaS: readNumber21(
      dampingRec?.viscosity_voigt_pa_s,
      DEFAULT_VISCOSITY_VOIGT_21_PA_S,
    ),
    elasticThermalBathEnabled: params.thermal_bath_enabled === true,
    elasticKinematics: normalizeElasticKinematics(params.kinematics),
    elasticConstitutiveModel: normalizeFiniteStrainConstitutiveModel(
      params.constitutive_model,
    ),
    rawElasticityParams: moduleKind === "elasticity" ? clonedRawParams : null,
    piezoEVoigtCPerM2:
      parsePiezoEVoigt3x6(params.e_voigt_c_per_m2) ?? defaultPiezoelectricEVoigt(),
    piezoEpsilonSUpperFPerM:
      parsePermittivityUpper6(params.epsilon_s_upper_f_per_m) ?? defaultPermittivityUpper6(),
    piezoFreeChargeDensityCPerM3: readFinite(params.free_charge_density_c_per_m3, 0),
    piezoCrystalRotationSo3: parseCrystalRotationSo3(params.crystal_rotation_so3) ?? null,
    piezoElasticRotation: moduleKind === "piezoelectricity"
      ? parseCrystalRotationSo3(
          findSceneMechanicsModule(scene, objectId ?? sceneObj?.id, "elasticity")?.crystal_rotation_so3,
        )
      : null,
    rawPiezoelectricParams: moduleKind === "piezoelectricity" ? clonedRawParams : null,
    c11: readFinite(stiffnessRec?.c11_pa ?? params.c11, 269e9),
    c12: readFinite(stiffnessRec?.c12_pa ?? params.c12, 107.7e9),
    c13: readFinite(stiffnessRec?.c13_pa, 107.7e9),
    c14: readFinite(stiffnessRec?.c14_pa, 0),
    c22: readFinite(stiffnessRec?.c22_pa, 269e9),
    c23: readFinite(stiffnessRec?.c23_pa, 107.7e9),
    c33: readFinite(stiffnessRec?.c33_pa, 269e9),
    c44: readFinite(stiffnessRec?.c44_pa ?? params.c44, 76.4e9),
    c55: readFinite(stiffnessRec?.c55_pa, 76.4e9),
    c66: readFinite(stiffnessRec?.c66_pa, 76.4e9),
    elasticUpperTrianglePa: readNumber21(
      stiffnessRec?.upper_triangle_pa,
      DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA,
    ),
    voigtExx: strain6
      ? strain6[0]
      : typeof params.exx === "number"
        ? params.exx
        : 0.001,
    voigtEyy: strain6
      ? strain6[1]
      : typeof params.eyy === "number"
        ? params.eyy
        : -0.0005,
    voigtEzz: strain6
      ? strain6[2]
      : typeof params.ezz === "number"
        ? params.ezz
        : 0,
    voigtEyz: strain6
      ? strain6[3]
      : typeof params.eyz === "number"
        ? params.eyz
        : 0,
    voigtExz: strain6
      ? strain6[4]
      : typeof params.exz === "number"
        ? params.exz
        : 0,
    voigtExy: strain6
      ? strain6[5]
      : typeof params.exy === "number"
        ? params.exy
        : 0,
    temperatureK:
      typeof thermalNoiseRec?.temperature === "number"
        ? thermalNoiseRec.temperature
        : 300,
    thermalSeed:
      typeof thermalNoiseRec?.seed === "string"
        ? thermalNoiseRec.seed
        : typeof thermalNoiseRec?.seed === "number"
          ? String(thermalNoiseRec.seed)
          : "",
    pbcAxes: pbcAxes.length > 0 ? pbcAxes : ["x"],
    pbcDemag:
      pbcRec?.demag === "open"
        ? "open"
        : pbcRec?.demag === "periodic_airbox_k0"
          ? "periodic_airbox_k0"
          : "truncated_images",
    pbcImagesX: pbcImageCounts[0] || 10,
    pbcImagesY: pbcImageCounts[1] || 10,
    pbcImagesZ: pbcImageCounts[2] || 10,
    tcMode: parsedTc.mode,
    tcScalar: parsedTc.uniform,
    tcExpr: parsedTc.expr,
    tcFrame: parsedTc.frame,
    tcFunctionMeta: parsedTc.preservedFunctionMeta,
    tcSampledField: parsedTc.preservedSampledField,
    strainLawEnabled,
    strainTc0K: readFinite(scalingRec?.tc0_k, rawTcScalar ?? 61.0),
    strainTemperatureSet: strainTemperatureRaw !== null,
    strainTemperatureK: strainTemperatureRaw ?? 70.0,
    strainNuA: readFinite(scalingRec?.nu_a, 1.8),
    strainNuK: readFinite(scalingRec?.nu_k, 3.0),
    strainNuD: readFinite(scalingRec?.nu_d, 1.8),
    strainKuzminS: readFinite(scalingRec?.kuzmin_s, 1.6),
    strainKuzminBeta: readFinite(scalingRec?.kuzmin_beta, 0.36),
    strainAllowZeroMs:
      typeof scalingRec?.allow_zero_ms === "boolean"
        ? scalingRec.allow_zero_ms
        : typeof thermodynamicsRec?.allow_zero_ms === "boolean"
          ? thermodynamicsRec.allow_zero_ms
          : true,
    strainChiPmCurieConstantK: readFinite(scalingRec?.chi_pm_curie_constant_k, 0.0),
    dynamicsKind,
    llbTemperatureK: readFinite(dynamicsRec?.temperature_k, 70.0),
    llbSpinS: readFinite(dynamicsRec?.spin_s, 1.5),
    llbLambdaDamp: readFinite(dynamicsRec?.lambda_damp, 0.02),
    llbMuAtSet: llbMuAtRaw !== null,
    llbMuAt: llbMuAtRaw ?? 2.78e-23,
    llbStochastic: dynamicsRec?.stochastic === true,
    llbThermalSeed:
      typeof dynamicsRec?.thermal_seed === "string"
        ? dynamicsRec.thermal_seed
        : typeof dynamicsRec?.thermal_seed === "number"
          ? String(dynamicsRec.thermal_seed)
          : "",
    llbMReg: readFinite(dynamicsRec?.m_reg, 1e-12),
    provenance,
    missingFromGraph,
  };
}

export function evaluatePhysicsModuleConflictOrLaneError(
  d: PhysicsModuleDraft,
  interactionDiscretization: InteractionDiscretization,
  activeLane: ReturnType<typeof useActiveLaneCapabilities>,
  sceneObjects: SceneResource["objects"] | undefined,
  sceneStudy: unknown,
  sceneMaterials?: SceneResource["materials"],
): string | null {
  if (d.moduleKind === null) {
    return `Physics module kind '${d.rawKind}' has no editable authoring schema; displaying graph provenance read-only.`;
  }
  if (interactionDiscretization === "unknown") {
    return "Physics interaction lane is unresolved; resolve FDM or FEM before editing.";
  }
  if (d.moduleKind === "magnetoelastic" && d.objectId) {
    const target = sceneObjects?.find((object) => object.id === d.objectId) as
      | (Record<string, unknown> & { id: string })
      | undefined;
    if (target?.role !== "magnet") {
      return "Magnetoelastic coupling requires an explicitly ferromagnetic object (role=magnet); non-magnetic solids and airbox support Elasticity only.";
    }
  }
  if (d.moduleKind === "magnetoelastic" || d.moduleKind === "elasticity") {
    const avail = interactionAvailabilityForDiscretization(
      d.moduleKind,
      interactionDiscretization,
    );
    if (avail.status !== "supported") {
      return (
        avail.reason ??
        `${d.moduleKind} is unavailable in the current discretization lane.`
      );
    }
  }
  if (d.moduleKind === "elasticity" && d.present && d.enabled) {
    if (!(d.elasticDensityKgM3 > 0)) {
      return "Mass density ρ must be strictly positive.";
    }
    const spdError = validateStiffnessTensorSpd({
      symmetry: d.elasticSymmetry,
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
    });
    if (spdError) return spdError;
    if (
      d.elasticDampingKind === "rayleigh" &&
      (d.elasticRayleighAlphaPerS < 0 || d.elasticRayleighBetaS < 0)
    ) {
      return "Rayleigh damping coefficients α_R and β_R must be non-negative.";
    }
    if (
      (d.elasticDampingKind === "mass_proportional" ||
        d.elasticDampingKind === "combined") &&
      d.elasticMassProportionalEtaPerS < 0
    ) {
      return "Mass-proportional damping η_m must be non-negative.";
    }
    const finiteStrainError = validateFiniteStrainElasticityCompatibility(
      d.elasticKinematics,
      d.elasticConstitutiveModel,
      d.elasticSymmetry,
    );
    if (finiteStrainError) return finiteStrainError;
  }
  if (d.moduleKind === "piezoelectricity" && d.present && d.enabled) {
    const piezoError = validatePiezoelectricModuleDraft({
      crystalRotationSo3: d.piezoCrystalRotationSo3,
      elasticRotation: d.piezoElasticRotation,
      eVoigtCPerM2: d.piezoEVoigtCPerM2,
      epsilonSUpperFPerM: d.piezoEpsilonSUpperFPerM,
      freeChargeDensityCPerM3: d.piezoFreeChargeDensityCPerM3,
    });
    if (piezoError) return piezoError;
  }
  if (d.moduleKind === "magnetoelastic" && d.present && d.enabled) {
    const normalError = validateShapeNormal(d.melShapeNormal, d.melIncludeShapeRotation);
    if (normalError) return normalError;
  }
  if (d.moduleKind === "interfacial_dmi" && d.present && d.enabled) {
    const dmiNormalError = validateCurvilinearVectorField(
      {
        mode: d.interfaceNormalMode,
        uniform: d.interfaceNormal,
        polarity: d.interfaceNormalPolarity,
        source: d.interfaceNormalSource,
        exprX: d.interfaceNormalExprX,
        exprY: d.interfaceNormalExprY,
        exprZ: d.interfaceNormalExprZ,
        frame: d.interfaceNormalFrame,
        preservedFunctionMeta: d.interfaceNormalFunctionMeta,
        preservedSampledField: d.interfaceNormalSampledField,
      },
      "Interface normal",
    );
    if (dmiNormalError) return dmiNormalError;
  }
  if (d.moduleKind === "uniaxial_anisotropy" && d.present && d.enabled) {
    const axisError = validateCurvilinearVectorField(
      {
        mode: d.uniaxialAxisMode,
        uniform: d.uniaxialAxis,
        polarity: d.uniaxialAxisPolarity,
        source: d.uniaxialAxisSource,
        exprX: d.uniaxialAxisExprX,
        exprY: d.uniaxialAxisExprY,
        exprZ: d.uniaxialAxisExprZ,
        frame: d.uniaxialAxisFrame,
        preservedFunctionMeta: d.uniaxialAxisFunctionMeta,
        preservedSampledField: d.uniaxialAxisSampledField,
      },
      "Uniaxial axis",
    );
    if (axisError) return axisError;
  }
  if (d.moduleKind === "exchange" && d.scopeKind === "object" && d.vdwAnisotropicExchange) {
    const aPerpError = validateCurvilinearScalarField(
      {
        mode: d.aPerpMode,
        uniform: d.aPerp,
        expr: d.aPerpExpr,
        frame: d.aPerpFrame,
        unit: "J/m",
        preservedFunctionMeta: d.aPerpFunctionMeta,
        preservedSampledField: d.aPerpSampledField,
      },
      "Interlayer exchange A_perp",
      { nonNegative: true },
    );
    if (aPerpError) return aPerpError;
  }
  if (d.moduleKind === "thermodynamics") {
    if (d.scopeKind === "object") {
      const tcError = validateCurvilinearScalarField(
        {
          mode: d.tcMode,
          uniform: d.tcScalar,
          expr: d.tcExpr,
          frame: d.tcFrame,
          unit: "K",
          preservedFunctionMeta: d.tcFunctionMeta,
          preservedSampledField: d.tcSampledField,
        },
        "Curie temperature Tc",
        { strictlyPositive: true },
      );
      if (tcError) return tcError;
    }
    if (d.strainLawEnabled) {
      if (!(d.strainTc0K > 0)) return "StrainThermodynamicLaw tc0_k must be strictly positive.";
      if (d.strainTemperatureSet && !(d.strainTemperatureK > 0)) {
        return "StrainThermodynamicLaw temperature_k must be strictly positive.";
      }
      if (!(d.strainNuA > 0) || !(d.strainNuK > 0) || !(d.strainNuD > 0)) {
        return "StrainThermodynamicLaw exponents (nu_a, nu_k, nu_d) must be strictly positive.";
      }
      if (!(d.strainKuzminS > 0)) {
        return "StrainThermodynamicLaw kuzmin_s must be strictly positive.";
      }
      if (!(d.strainKuzminBeta > 0 && d.strainKuzminBeta < 1)) {
        return "StrainThermodynamicLaw kuzmin_beta must lie strictly in (0, 1).";
      }
      if (!(d.strainChiPmCurieConstantK >= 0)) {
        return "StrainThermodynamicLaw chi_pm_curie_constant_k must be non-negative.";
      }
    }
  }
  if (d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb") {
    if (!(d.llbTemperatureK > 0)) return "LLB temperature_k must be strictly positive (> 0 K).";
    if (!(d.llbSpinS > 0)) return "LLB spin_s must be strictly positive.";
    if (!(d.llbLambdaDamp > 0)) return "LLB lambda_damp must be strictly positive.";
    if (d.llbMuAtSet && !(d.llbMuAt > 0)) return "LLB mu_at must be strictly positive.";
    if (!(d.llbMReg > 0)) return "LLB m_reg must be strictly positive.";
    if (
      d.llbStochastic &&
      d.llbThermalSeed.trim() !== "" &&
      !/^[1-9][0-9]*$/.test(d.llbThermalSeed.trim())
    ) {
      return "LLB thermal_seed must be a positive decimal integer without leading zeroes.";
    }
  }
  const opId = activeLaneOperationIdForModule(d.moduleKind);
  if (opId && activeLane) {
    const op = resolveActiveLaneOperation(activeLane, opId);
    if (!op.enabled) return op.reason;
  }
  if (d.moduleKind === "demag" && d.scopeKind === "global") {
    const check = validateInteractionDraftForDiscretization(
      {
        id: "demag",
        enabled: d.enabled,
        present: true,
        values: { method: d.demagRealization },
      },
      interactionDiscretization,
    );
    if (check) return check.error;
  }

  const studyRec = asJsonRecord(sceneStudy);
  if (d.moduleKind === "rotated_interfacial_dmi" && d.enabled) {
    const conflicting = activeObjectScopedDmiKind(sceneObjects);
    if (conflicting) {
      return `Rotated interfacial DMI conflicts with active object-scoped ${conflicting}. Disable or remove the object-scoped DMI before applying the study-level term.`;
    }
    if (d.rotatedDmiD !== 0 && studyRec?.exchange_enabled === false) {
      return ROTATED_DMI_EXCHANGE_ERROR;
    }
  }
  if (
    (d.moduleKind === "interfacial_dmi" || d.moduleKind === "bulk_dmi") &&
    d.scopeKind === "object" &&
    d.present &&
    d.enabled &&
    studyRotatedDmiNumber(studyRec) !== null
  ) {
    return `Object-scoped ${d.moduleKind} conflicts with active study-level rotated interfacial DMI. Disable or remove the study-level term before applying the object-scoped DMI.`;
  }
  if (d.moduleKind === "exchange" && !d.enabled) {
    const disablesStudyExchange =
      d.scopeKind === "global" ||
      (d.objectId !== null &&
        resolveTargetStudyExchangeEnabled({
          objectId: d.objectId,
          nextEnabled: false,
          studyRec,
          sceneObjects,
          sceneMaterials,
        }) === false);
    if (disablesStudyExchange) {
      const rotVal = studyRotatedDmiNumber(studyRec);
      if (rotVal !== null && rotVal !== 0) {
        return ROTATED_DMI_EXCHANGE_ERROR;
      }
    }
  }
  return null;
}
