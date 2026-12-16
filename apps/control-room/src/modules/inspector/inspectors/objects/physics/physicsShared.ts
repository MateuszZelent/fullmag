import { MODEL_PHYSICS_GRAPH_PATH } from "@/kernel/api/apiPaths";
import type {
  AuthoringTransactionRequest,
  AuthoringTransactionResponse,
  JsonObject,
  ObjectInteractionKind,
  ObjectInteractionPatchRequest,
  PhysicsGraphModuleResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import {
  acknowledgedAuthoringSceneRevision,
  invalidateAuthoringMutationDependents,
} from "@/kernel/authoring/authoringMutationInvalidation";
import {
  publishCommittedSceneResource,
  resolveObjectInteractionResourceKey,
} from "@/kernel/resources/geometryLifecycleResources";
import { PHYSICS_GRAPH_RESOURCE_KEY } from "@/kernel/resources/physicsGraphResources";
import type { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import type { ActiveLaneOperationId } from "@/kernel/resources/useActiveLaneCapabilities";
import type {
  ElasticKinematicsKind,
  FiniteStrainConstitutiveModelKind,
  Matrix3x3,
} from "@/shared/domain/material/elasticMath";
import type {
  PermittivityUpper6,
  PiezoEVoigt3x6,
} from "@/shared/domain/physics/piezoelectricPresets";
import type { InteractionDiscretization } from "@/shared/domain/physics/interactions";
import type { Selection } from "@/kernel/selection/selectionTypes";

import type {
  CurvilinearNormalMode,
  SurfaceNormalPolarity,
  SurfaceNormalSource,
  VectorFunctionFrame,
} from "../curvilinearNormalField";
import type { ScalarFieldMode } from "../curvilinearScalarField";
import { commitObjectInteractionMutation } from "../../../panels/PhysicsInteractionPanel.model";
import type { SceneObjectItem as SceneObject } from "../../../panels/model-roots/SpecInspectorHost";

export {
  buildModuleHelpContent,
  decodeEndpointKey,
  encodeEndpointKey,
  endpointSignature,
  formatEndpointResolutionStatus,
  formatToleranceMeters,
  uniqueCouplingId,
  type CouplingSpecDraft,
} from "./physicsCouplingAndHelp";

export type SceneCoupling = Extract<
  AuthoringTransactionRequest,
  { kind: "create_coupling" }
>["coupling"];
export type SceneCouplingPatch = Extract<
  AuthoringTransactionRequest,
  { kind: "patch_coupling" }
>["patch"];
export type SceneCouplingEndpoint = SceneCoupling["source"];
export type SceneCouplingParameters = SceneCoupling["parameters"];
export type SceneCouplingCapabilityPolicy = NonNullable<
  SceneCoupling["capability_policy"]
>;

export type BackendWritableObjectInteractionKind =
  | "exchange"
  | "demag"
  | "uniaxial_anisotropy"
  | "cubic_anisotropy"
  | "interfacial_dmi"
  | "bulk_dmi"
  | "elasticity"
  | "magnetoelastic";

export interface ObjectInteractionToggleRow {
  kind:
    | "exchange"
    | "uniaxial_anisotropy"
    | "cubic_anisotropy"
    | "interfacial_dmi"
    | "bulk_dmi"
    | "elasticity"
    | "magnetoelastic";
  label: string;
  subtitle: string;
  present: boolean;
  enabled: boolean;
  required: boolean;
  writable: boolean;
  disabledReason: string | null;
}

export interface ScopedPhysicsModuleLink {
  id: string;
  kind: string;
  label: string;
  selection: Omit<Selection, "moduleSource">;
}

export interface ObjectPhysicsMatrixDraft {
  objectId: string;
  objectName: string;
  exists: boolean;
  interactions: readonly ObjectInteractionToggleRow[];
  transportAndSpinLinks: readonly ScopedPhysicsModuleLink[];
  demagGlobalEnabled: boolean;
  discretization: InteractionDiscretization;
  vdwAPerpSummary: string;
  tcFieldSummary: string;
  strainLawEnabled: boolean;
  strainLawSummary: string;
  dynamicsKind: "llg" | "llb";
  dynamicsSummary: string;
}

export const ROTATED_DMI_EXCHANGE_ERROR =
  "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition";

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function isRevisionConflict(error: unknown): boolean {
  if (!error || typeof error !== "object") return false;
  const candidate = error as { code?: unknown; status?: unknown };
  return (
    candidate.status === 409 &&
    (candidate.code === "revision_conflict" ||
      candidate.code === "scene_revision_conflict" ||
      candidate.code == null)
  );
}

export function asJsonRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

export function studyRotatedDmiNumber(
  studyRec: Record<string, unknown> | null,
): number | null {
  const value = studyRec?.rotated_interfacial_dmi;
  if (typeof value === "number") return Number.isFinite(value) ? value : null;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

export function activeObjectScopedDmiKind(
  objects: readonly SceneObject[] | undefined,
): "interfacial_dmi" | "bulk_dmi" | null {
  if (!Array.isArray(objects)) return null;
  for (const obj of objects) {
    const role = (obj as Record<string, unknown>).role;
    if (typeof role === "string" && role !== "magnet") continue;
    const stack = (obj as unknown as { physics_stack?: unknown[] }).physics_stack;
    if (!Array.isArray(stack)) continue;
    for (const entry of stack) {
      const rec = asJsonRecord(entry);
      if (!rec) continue;
      const kind = String(rec.kind ?? "").trim().toLowerCase();
      if (
        (kind === "interfacial_dmi" || kind === "bulk_dmi") &&
        rec.enabled !== false
      ) {
        return kind;
      }
    }
  }
  return null;
}

export function findObjectPhysicsStackEntry(
  sceneObj: SceneObject | undefined,
  kind: string,
): Record<string, unknown> | null {
  const stack = (sceneObj as unknown as { physics_stack?: unknown[] } | undefined)
    ?.physics_stack;
  if (!Array.isArray(stack)) return null;
  let lastMatch: Record<string, unknown> | null = null;
  for (const entry of stack) {
    const rec = asJsonRecord(entry);
    if (rec && String(rec.kind ?? "").trim().toLowerCase() === kind) {
      lastMatch = rec;
    }
  }
  return lastMatch;
}

export function findSceneMechanicsModule(
  scene: SceneResource | null | undefined,
  objectId: string | null | undefined,
  kind: "elasticity" | "magnetoelastic" | "piezoelectricity",
): Record<string, unknown> | null {
  if (!scene || !objectId) return null;
  const sceneRec = scene as unknown as {
    elasticity_modules?: unknown[];
    magnetoelastic_modules?: unknown[];
    piezoelectric_modules?: unknown[];
  };
  const list =
    kind === "elasticity"
      ? sceneRec.elasticity_modules
      : kind === "magnetoelastic"
        ? sceneRec.magnetoelastic_modules
        : sceneRec.piezoelectric_modules;
  if (!Array.isArray(list)) return null;
  for (const entry of list) {
    const rec = asJsonRecord(entry);
    if (rec && String(rec.object_id ?? "").trim() === objectId) {
      return rec;
    }
  }
  return null;
}

export function readObjectInteractionState(
  sceneObj: SceneObject | undefined,
  matProps: Record<string, unknown>,
  studyRec: Record<string, unknown> | null,
  kind: ObjectInteractionToggleRow["kind"],
  scene?: SceneResource | null,
): { present: boolean; enabled: boolean } {
  const stackEntry = findObjectPhysicsStackEntry(sceneObj, kind);
  if (kind === "exchange") {
    const stackEnabled = stackEntry
      ? stackEntry.enabled !== false
      : typeof matProps.Aex === "number"
        ? matProps.Aex > 0
        : true;
    return {
      present: true,
      enabled: studyRec?.exchange_enabled === false ? false : stackEnabled,
    };
  }
  if (stackEntry) {
    return {
      present: true,
      enabled: stackEntry.enabled !== false,
    };
  }
  if (kind === "elasticity" || kind === "magnetoelastic") {
    const sceneModule = findSceneMechanicsModule(scene, sceneObj?.id, kind);
    if (sceneModule) {
      return { present: true, enabled: true };
    }
  }
  if (kind === "interfacial_dmi") {
    const implicit =
      typeof matProps.Dind === "number" && Math.abs(matProps.Dind) > 0;
    return { present: false, enabled: implicit };
  }
  if (kind === "bulk_dmi") {
    const implicit =
      typeof matProps.Dbulk === "number" && Math.abs(matProps.Dbulk) > 0;
    return { present: false, enabled: implicit };
  }
  return { present: false, enabled: false };
}

/**
 * Returns true if any magnetic object other than `excludedObjectId` currently
 * has Symmetric exchange enabled on its object-level physics stack.
 */
export function hasOtherMagnetWithExchangeEnabled(
  sceneObjects: SceneResource["objects"] | undefined,
  sceneMaterials: SceneResource["materials"] | undefined,
  excludedObjectId: string,
): boolean {
  if (!Array.isArray(sceneObjects)) return false;
  const matPropsById = new Map<string, Record<string, unknown>>();
  if (Array.isArray(sceneMaterials)) {
    for (const mat of sceneMaterials) {
      const props = asJsonRecord(mat.properties);
      if (mat.id && props) matPropsById.set(mat.id, props);
    }
  }
  for (const obj of sceneObjects) {
    if (!obj || obj.id === excludedObjectId) continue;
    const role = (obj as Record<string, unknown>).role;
    if (typeof role === "string" && role !== "magnet") continue;
    const stackEntry = findObjectPhysicsStackEntry(obj as SceneObject, "exchange");
    const matProps = obj.material_ref
      ? matPropsById.get(obj.material_ref) ?? {}
      : {};
    const stackEnabled = stackEntry
      ? stackEntry.enabled !== false
      : typeof matProps.Aex === "number"
        ? matProps.Aex > 0
        : true;
    if (stackEnabled) return true;
  }
  return false;
}

/**
 * Determines whether toggling object-scoped Symmetric exchange requires
 * updating `study.exchange_enabled` so the study gate stays aligned with
 * the object stack (unlocking when enabling, or disabling only when no
 * other magnetic object keeps exchange enabled).
 */
export function resolveTargetStudyExchangeEnabled(input: {
  objectId: string;
  nextEnabled: boolean;
  studyRec: Record<string, unknown> | null;
  sceneObjects: SceneResource["objects"] | undefined;
  sceneMaterials: SceneResource["materials"] | undefined;
}): boolean | null {
  const { objectId, nextEnabled, studyRec, sceneObjects, sceneMaterials } = input;
  const currentStudyEnabled = studyRec?.exchange_enabled !== false;
  if (nextEnabled) {
    return currentStudyEnabled ? null : true;
  }
  if (!currentStudyEnabled) return null;
  if (
    !Array.isArray(sceneObjects) ||
    !sceneObjects.some((obj) => obj.id === objectId)
  ) {
    return null;
  }
  return hasOtherMagnetWithExchangeEnabled(sceneObjects, sceneMaterials, objectId)
    ? null
    : false;
}

/**
 * Patches object-level Symmetric exchange and synchronizes `study.exchange_enabled`
 * when the global study gate would otherwise keep exchange out of sync.
 */
export async function commitObjectExchangeMutation(input: {
  objectId: string;
  enabled: boolean;
  params?: JsonObject;
  baseRevision: number | null;
  studyRec: Record<string, unknown> | null;
  sceneObjects: SceneResource["objects"] | undefined;
  sceneMaterials: SceneResource["materials"] | undefined;
  sessionScopeKey: string | null | undefined;
  api: ControlRoomApi;
  resources: ResourceInvalidationController;
}): Promise<number | AuthoringTransactionResponse> {
  const {
    objectId,
    enabled,
    params,
    baseRevision,
    studyRec,
    sceneObjects,
    sceneMaterials,
    sessionScopeKey,
    api,
    resources,
  } = input;
  const scopeOptions = sessionScopeKey ? { sessionScopeKey } : undefined;
  const patchPayload: ObjectInteractionPatchRequest = {
    base_revision: baseRevision,
    present: true,
    enabled,
    ...(params ? { params } : {}),
  };
  const committedRev = await commitObjectInteractionMutation({
    interactionKind: "exchange",
    objectId,
    patch: () =>
      api.model.patchObjectInteraction(
        objectId,
        "exchange",
        patchPayload,
        scopeOptions,
      ),
    resources,
  });

  const targetStudyExchange = resolveTargetStudyExchangeEnabled({
    objectId,
    nextEnabled: enabled,
    studyRec,
    sceneObjects,
    sceneMaterials,
  });
  if (
    targetStudyExchange !== null &&
    typeof api.model.commitTransaction === "function"
  ) {
    const tx = await api.model.commitTransaction(
      {
        kind: "merge_patch",
        base_revision: committedRev,
        merge_patch: { study: { exchange_enabled: targetStudyExchange } },
      },
      scopeOptions,
    );
    const txRev = acknowledgedAuthoringSceneRevision(tx);
    if (tx.committed_scene) {
      publishCommittedSceneResource(
        resources,
        tx.committed_scene,
        txRev,
        undefined,
        true,
        sessionScopeKey,
        api.resourceCacheScope,
      );
    }
    resources.invalidate(
      resolveObjectInteractionResourceKey(objectId, "exchange"),
      txRev,
    );
    invalidateAuthoringMutationDependents(resources, "interaction", txRev);
    resources.invalidate(MODEL_PHYSICS_GRAPH_PATH, txRev);
    resources.invalidate(PHYSICS_GRAPH_RESOURCE_KEY, txRev);
    return tx;
  }

  resources.invalidate(MODEL_PHYSICS_GRAPH_PATH, committedRev);
  resources.invalidate(PHYSICS_GRAPH_RESOURCE_KEY, committedRev);
  return committedRev;
}

export function activeLaneOperationIdForModule(
  kind: string,
): ActiveLaneOperationId | null {
  switch (kind) {
    case "exchange":
      return "interaction.exchange";
    case "demag":
      return "interaction.demag";
    case "zeeman":
      return "interaction.zeeman";
    case "uniaxial_anisotropy":
      return "interaction.uniaxial_anisotropy";
    case "cubic_anisotropy":
      return "interaction.cubic_anisotropy";
    case "interfacial_dmi":
      return "interaction.interfacial_dmi";
    case "bulk_dmi":
      return "interaction.bulk_dmi";
    case "rotated_interfacial_dmi":
      return "interaction.rotated_interfacial_dmi";
    case "elasticity":
      return "interaction.elasticity";
    case "magnetoelastic":
      return "interaction.magnetoelastic";
    case "thermal_noise":
      return "interaction.thermal";
    case "current_transport":
      return "interaction.current_transport";
    case "spin_torque":
      return "interaction.spin_torque";
    case "oersted_field":
      return "interaction.oersted_field";
    default:
      return null;
  }
}

export type { ModuleHelpContent } from "./physicsModuleHelp";

export type CanonicalPhysicsModuleKind =
  | "exchange"
  | "demag"
  | "zeeman"
  | "uniaxial_anisotropy"
  | "cubic_anisotropy"
  | "interfacial_dmi"
  | "bulk_dmi"
  | "rotated_interfacial_dmi"
  | "elasticity"
  | "magnetoelastic"
  | "piezoelectricity"
  | "thermal_noise"
  | "periodic_bc"
  | "thermodynamics"
  | "llb_dynamics";

export interface GraphModuleProvenanceSummary {
  id: string;
  kind: string;
  sourcePath: string;
  activation: string;
  capabilitySummary: string;
  appliesToSummary: string;
  dependsOn: readonly string[];
}

export interface PhysicsModuleDraft {
  moduleId: string;
  rawKind: string;
  moduleKind: CanonicalPhysicsModuleKind | null;
  scopeKind: "global" | "object";
  objectId: string | null;
  objectName: string;
  present: boolean;
  enabled: boolean;
  aex: number;
  vdwAnisotropicExchange: boolean;
  aPerpMode: ScalarFieldMode;
  aPerp: number;
  aPerpExpr: string;
  aPerpFrame: VectorFunctionFrame;
  aPerpFunctionMeta: JsonObject | null;
  aPerpSampledField: JsonObject | null;
  hasAssignedMaterial: boolean;
  demagRealization: string;
  zeemanVectorT: readonly [number, number, number];
  ku1: number;
  ku2: number;
  uniaxialAxisMode: CurvilinearNormalMode;
  uniaxialAxis: readonly [number, number, number];
  uniaxialAxisPolarity: SurfaceNormalPolarity;
  uniaxialAxisSource: SurfaceNormalSource;
  uniaxialAxisExprX: string;
  uniaxialAxisExprY: string;
  uniaxialAxisExprZ: string;
  uniaxialAxisFrame: VectorFunctionFrame;
  uniaxialAxisFunctionMeta: JsonObject | null;
  uniaxialAxisSampledField: JsonObject | null;
  materialMs: number | null;
  kc1: number;
  kc2: number;
  kc3: number;
  cubicAxis1: readonly [number, number, number];
  cubicAxis2: readonly [number, number, number];
  dind: number;
  interfaceNormalMode: CurvilinearNormalMode;
  interfaceNormal: readonly [number, number, number];
  interfaceNormalPolarity: SurfaceNormalPolarity;
  interfaceNormalSource: SurfaceNormalSource;
  interfaceNormalExprX: string;
  interfaceNormalExprY: string;
  interfaceNormalExprZ: string;
  interfaceNormalFrame: VectorFunctionFrame;
  interfaceNormalFunctionMeta: JsonObject | null;
  interfaceNormalSampledField: JsonObject | null;
  rotatedDmiD: number;
  dbulk: number;
  b1: number;
  b2: number;
  melB3Pa: number;
  melB4Pa: number;
  melLawKind: "cubic" | "isotropic" | "hexagonal";
  melLambdaS: number;
  melIncludeLatticeRotation: boolean;
  melIncludeBarnettGyromagnetic: boolean;
  melIncludeShapeRotation: boolean;
  melShapeNormal: readonly [number, number, number];
  melAnisotropyReference: "stress_free" | "clamped";
  rawMagnetoelasticParams: JsonObject | null;
  elasticSymmetry:
    | "isotropic"
    | "cubic"
    | "hexagonal"
    | "trigonal_3m"
    | "tetragonal_4mmm"
    | "orthorhombic"
    | "anisotropic_voigt_21";
  elasticDensityKgM3: number;
  elasticLambdaPa: number;
  elasticMuPa: number;
  elasticDampingKind:
    | "none"
    | "mass_proportional"
    | "kelvin_voigt"
    | "rayleigh"
    | "combined";
  elasticRayleighAlphaPerS: number;
  elasticRayleighBetaS: number;
  elasticMassProportionalEtaPerS: number;
  elasticKelvinVoigtViscosityPaS: readonly number[];
  elasticThermalBathEnabled: boolean;
  elasticKinematics: ElasticKinematicsKind;
  elasticConstitutiveModel: FiniteStrainConstitutiveModelKind;
  rawElasticityParams: JsonObject | null;
  piezoEVoigtCPerM2: PiezoEVoigt3x6;
  piezoEpsilonSUpperFPerM: PermittivityUpper6;
  piezoFreeChargeDensityCPerM3: number;
  piezoCrystalRotationSo3: Matrix3x3 | null;
  piezoElasticRotation?: Matrix3x3 | null;
  rawPiezoelectricParams: JsonObject | null;
  c11: number;
  c12: number;
  c13: number;
  c14: number;
  c22: number;
  c23: number;
  c33: number;
  c44: number;
  c55: number;
  c66: number;
  elasticUpperTrianglePa: readonly number[];
  voigtExx: number;
  voigtEyy: number;
  voigtEzz: number;
  voigtEyz: number;
  voigtExz: number;
  voigtExy: number;
  temperatureK: number;
  thermalSeed: string;
  pbcAxes: readonly string[];
  pbcDemag: "truncated_images" | "periodic_airbox_k0" | "open";
  pbcImagesX: number;
  pbcImagesY: number;
  pbcImagesZ: number;
  // Spatial Tc(r) & StrainThermodynamicLaw
  tcMode: ScalarFieldMode;
  tcScalar: number;
  tcExpr: string;
  tcFrame: VectorFunctionFrame;
  tcFunctionMeta: JsonObject | null;
  tcSampledField: JsonObject | null;
  strainLawEnabled: boolean;
  strainTc0K: number;
  strainTemperatureSet: boolean;
  strainTemperatureK: number;
  strainNuA: number;
  strainNuK: number;
  strainNuD: number;
  strainKuzminS: number;
  strainKuzminBeta: number;
  strainAllowZeroMs: boolean;
  strainChiPmCurieConstantK: number;
  // Spin dynamics regime (LLG vs LLB cleanly separated)
  dynamicsKind: "llg" | "llb";
  llbTemperatureK: number;
  llbSpinS: number;
  llbLambdaDamp: number;
  llbMuAtSet: boolean;
  llbMuAt: number;
  llbStochastic: boolean;
  llbThermalSeed: string;
  llbMReg: number;
  provenance: GraphModuleProvenanceSummary | null;
  missingFromGraph: boolean;
}

export function resolveCanonicalPhysicsModuleKind(
  raw: string | null | undefined,
): CanonicalPhysicsModuleKind | null {
  const k = (raw ?? "").trim().toLowerCase();
  if (!k) return null;
  if (
    k === "exchange" ||
    k === "demag" ||
    k === "zeeman" ||
    k === "uniaxial_anisotropy" ||
    k === "cubic_anisotropy" ||
    k === "interfacial_dmi" ||
    k === "bulk_dmi" ||
    k === "rotated_interfacial_dmi" ||
    k === "elasticity" ||
    k === "magnetoelastic" ||
    k === "piezoelectricity" ||
    k === "thermal_noise" ||
    k === "periodic_bc" ||
    k === "thermodynamics" ||
    k === "llb_dynamics"
  ) {
    return k;
  }
  if (k === "piezoelectric" || k === "piezo") return "piezoelectricity";
  if (k === "demagnetization") return "demag";
  if (k === "external_field" || k === "zeeman_field") return "zeeman";
  if (k === "thermal" || k === "brown_noise") return "thermal_noise";
  if (k === "pbc" || k === "physics.pbc") return "periodic_bc";
  if (
    k === "strain_thermodynamics" ||
    k === "strain_thermodynamic_law" ||
    k === "tc_field"
  ) {
    return "thermodynamics";
  }
  if (k === "llb" || k === "dynamics" || k === "llg_llb") {
    return "llb_dynamics";
  }
  return null;
}

export function moduleTitleForKind(
  kind: CanonicalPhysicsModuleKind | null,
  rawKind: string,
): string {
  switch (kind) {
    case "exchange":
      return "Symmetric Exchange";
    case "demag":
      return "Demagnetization Field";
    case "zeeman":
      return "External Zeeman Field";
    case "uniaxial_anisotropy":
      return "Uniaxial Anisotropy";
    case "cubic_anisotropy":
      return "Cubic Anisotropy";
    case "interfacial_dmi":
      return "Interfacial DMI";
    case "bulk_dmi":
      return "Bulk Chiral DMI";
    case "rotated_interfacial_dmi":
      return "Rotated Interfacial DMI";
    case "elasticity":
      return "Continuum Elasticity";
    case "magnetoelastic":
      return "Magnetoelastic Coupling";
    case "piezoelectricity":
      return "Coupled Piezoelectricity";
    case "thermal_noise":
      return "Thermal Stochastic Field";
    case "periodic_bc":
      return "Periodic Boundary Conditions";
    case "thermodynamics":
      return "Strain Thermodynamics & Tc(r)";
    case "llb_dynamics":
      return "Spin Dynamics (LLG / LLB)";
    case null:
      return rawKind ? `Physics Module (${rawKind})` : "Physics Module";
  }
}

export function formatGraphAppliesTo(mod: PhysicsGraphModuleResource): string {
  const scopes = mod.applies_to;
  if (!scopes || scopes.length === 0) return "Global";
  return scopes
    .map((scope) => {
      switch (scope.kind) {
        case "global":
          return "Global";
        case "object":
          return `Object · ${scope.object_id}`;
        case "region":
          return `Region · ${scope.object_id}:${scope.region_id}`;
        case "interface":
          return `Interface · ${scope.side_a.object_id}:${scope.side_a.region_id ?? "default"} ↔ ${scope.side_b.object_id}:${scope.side_b.region_id ?? "default"}`;
        case "cross_object":
          return `Cross-object · ${scope.object_ids.join(", ")}`;
        case "unresolved":
          return `Unresolved · ${scope.source_path}`;
      }
    })
    .join("; ");
}

export function formatGraphCapability(
  capability: PhysicsGraphModuleResource["capability"],
): string {
  const rec = asJsonRecord(capability);
  if (!rec) return "Declared";
  const status = typeof rec.status === "string" ? rec.status : null;
  const lane = typeof rec.lane === "string" ? rec.lane : null;
  const parts = [status, lane].filter(
    (p): p is string =>
      typeof p === "string" && p.length > 0 && !/unknown|unavailable/i.test(p),
  );
  return parts.length > 0 ? parts.join(" · ") : "Graph verified";
}

export function isRestFetchableInteractionKind(
  kind: CanonicalPhysicsModuleKind | null,
): kind is ObjectInteractionKind {
  return (
    kind === "exchange" ||
    kind === "demag" ||
    kind === "interfacial_dmi" ||
    kind === "bulk_dmi" ||
    kind === "uniaxial_anisotropy" ||
    kind === "cubic_anisotropy" ||
    kind === "elasticity" ||
    kind === "magnetoelastic"
  );
}

export function isRequiredModuleKind(
  kind: CanonicalPhysicsModuleKind | null,
  scopeKind: "global" | "object",
): boolean {
  if (scopeKind === "global") return true;
  return kind === "exchange" || kind === "demag";
}
