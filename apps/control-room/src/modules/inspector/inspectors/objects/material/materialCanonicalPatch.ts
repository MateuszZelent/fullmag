import type {
  JsonObject,
  JsonValue,
  MaterialClass,
  MaterialPropertiesResource,
  MaterialReferenceResource,
  ObjectInteractionKind,
  SceneMaterialSource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import { stripMechanicalAndMagnetoelasticProperties } from "@/shared/domain/material/materialLibrary";

import { normalizeVector3 } from "../../../panels/model-roots/SpecInspectorHost";
import {
  buildCanonicalElasticityModuleIR,
  buildCanonicalMagnetoelasticModuleIR,
  buildCanonicalPiezoelectricModuleIR,
  buildConstitutiveMergePatch,
  buildUniaxialInteractionPayload,
  orthogonalizeAxisGramSchmidt,
  type UnifiedObjectMaterialDraft,
} from "./materialShared";
import { curvilinearVectorDraftEquals } from "../curvilinearNormalField";

export function asJsonObject(value: unknown): JsonObject | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonObject)
    : null;
}

export function cloneJsonValue(value: unknown): JsonValue {
  return JSON.parse(JSON.stringify(value)) as JsonValue;
}

export function readCommittedPhysicsStackState(
  scene: SceneResource | null | undefined,
  objectId: string,
): Map<string, boolean> {
  const state = new Map<string, boolean>();
  const stack = scene?.objects?.find((o) => o.id === objectId)?.physics_stack;
  if (!Array.isArray(stack)) return state;
  for (const entry of stack) {
    if (!entry || typeof entry !== "object") continue;
    const kind = typeof entry.kind === "string" ? entry.kind.trim().toLowerCase() : "";
    if (kind) state.set(kind, entry.enabled !== false);
  }
  return state;
}

export function readCommittedStudyPhysicsFlags(scene: SceneResource | null | undefined): {
  demagEnabled?: boolean;
  exchangeEnabled?: boolean;
} {
  const study = scene?.study;
  return {
    demagEnabled: typeof study?.demag_enabled === "boolean" ? study.demag_enabled : undefined,
    exchangeEnabled:
      typeof study?.exchange_enabled === "boolean" ? study.exchange_enabled : undefined,
  };
}

export function upsertPhysicsStackEntry(
  stack: readonly Record<string, unknown>[],
  kind: ObjectInteractionKind,
  entry: { enabled: boolean; params: Record<string, unknown> } | null,
): Record<string, unknown>[] {
  const normalizedKind = kind.toLowerCase();
  const nextStack = stack.map((item) => ({ ...item }));
  const existingIndex = nextStack.findIndex(
    (item) => typeof item.kind === "string" && item.kind.trim().toLowerCase() === normalizedKind,
  );
  if (entry === null) {
    if (existingIndex >= 0) nextStack.splice(existingIndex, 1);
    return nextStack;
  }
  const updated: Record<string, unknown> = {
    ...(existingIndex >= 0 ? nextStack[existingIndex] : {}),
    kind,
    enabled: entry.enabled,
    params: entry.params,
  };
  if (existingIndex >= 0) {
    nextStack[existingIndex] = updated;
  } else {
    nextStack.push(updated);
  }
  return nextStack;
}

export function readExistingInteractionParams(
  stack: readonly Record<string, unknown>[],
  kind: ObjectInteractionKind,
): Record<string, unknown> {
  const normalizedKind = kind.toLowerCase();
  const existing = stack.find(
    (item) => typeof item.kind === "string" && item.kind.trim().toLowerCase() === normalizedKind,
  );
  return existing?.params && typeof existing.params === "object" && !Array.isArray(existing.params)
    ? { ...(existing.params as Record<string, unknown>) }
    : {};
}

export function syncDmiParamsOnPhysicsStack(
  stack: readonly Record<string, unknown>[],
  dind: number | null | undefined,
  dbulk: number | null | undefined,
): { stack: Record<string, unknown>[]; changed: boolean } {
  let changed = false;
  const nextStack = stack.map((item) => {
    const kind = typeof item.kind === "string" ? item.kind.trim().toLowerCase() : "";
    if (kind !== "interfacial_dmi" && kind !== "bulk_dmi") return { ...item };
    const key = kind === "interfacial_dmi" ? "dind" : "dbulk";
    const nextCoeff = (kind === "interfacial_dmi" ? dind : dbulk) ?? 0;
    const prevParams =
      item.params && typeof item.params === "object" && !Array.isArray(item.params)
        ? (item.params as Record<string, unknown>)
        : {};
    if (prevParams[key] === nextCoeff) return { ...item };
    changed = true;
    return { ...item, params: { ...prevParams, [key]: nextCoeff } };
  });
  return { stack: nextStack, changed };
}

export function computeAnisotropySyncPlan(
  draft: UnifiedObjectMaterialDraft,
  prev: UnifiedObjectMaterialDraft,
  committedStackState: ReadonlyMap<string, boolean>,
) {
  const effectiveUniaxialEnabled = draft.activateRequiredPhysics
    ? draft.uniaxialEnabled || Math.abs(draft.ku1) > 0 || Math.abs(draft.ku2) > 0
    : draft.uniaxialEnabled;
  const effectiveUniaxialDraft =
    effectiveUniaxialEnabled !== draft.uniaxialEnabled
      ? { ...draft, uniaxialEnabled: effectiveUniaxialEnabled }
      : draft;
  const uniaxialChanged =
    draft.isMagneticBody &&
    (effectiveUniaxialDraft.uniaxialEnabled !== prev.uniaxialEnabled ||
      (draft.activateRequiredPhysics &&
        effectiveUniaxialEnabled &&
        committedStackState.get("uniaxial_anisotropy") !== true) ||
      draft.ku1 !== prev.ku1 ||
      draft.ku2 !== prev.ku2 ||
      !curvilinearVectorDraftEquals(
        {
          mode: draft.uniaxialAxisMode,
          uniform: draft.uniaxialAxis,
          polarity: draft.uniaxialAxisPolarity,
          source: draft.uniaxialAxisSource,
          exprX: draft.uniaxialAxisExprX,
          exprY: draft.uniaxialAxisExprY,
          exprZ: draft.uniaxialAxisExprZ,
          frame: draft.uniaxialAxisFrame,
          preservedFunctionMeta: draft.uniaxialAxisFunctionMeta,
          preservedSampledField: draft.uniaxialAxisSampledField,
        },
        {
          mode: prev.uniaxialAxisMode,
          uniform: prev.uniaxialAxis,
          polarity: prev.uniaxialAxisPolarity,
          source: prev.uniaxialAxisSource,
          exprX: prev.uniaxialAxisExprX,
          exprY: prev.uniaxialAxisExprY,
          exprZ: prev.uniaxialAxisExprZ,
          frame: prev.uniaxialAxisFrame,
          preservedFunctionMeta: prev.uniaxialAxisFunctionMeta,
          preservedSampledField: prev.uniaxialAxisSampledField,
        },
      ));

  const effectiveCubicEnabled = draft.activateRequiredPhysics
    ? draft.cubicEnabled ||
      Math.abs(draft.kc1) > 0 ||
      Math.abs(draft.kc2) > 0 ||
      Math.abs(draft.kc3) > 0
    : draft.cubicEnabled;
  const cubicChanged =
    draft.isMagneticBody &&
    (effectiveCubicEnabled !== prev.cubicEnabled ||
      (draft.activateRequiredPhysics &&
        effectiveCubicEnabled &&
        committedStackState.get("cubic_anisotropy") !== true) ||
      draft.kc1 !== prev.kc1 ||
      draft.kc2 !== prev.kc2 ||
      draft.kc3 !== prev.kc3 ||
      JSON.stringify(draft.cubicAxis1) !== JSON.stringify(prev.cubicAxis1) ||
      JSON.stringify(draft.cubicAxis2) !== JSON.stringify(prev.cubicAxis2));

  return {
    effectiveUniaxialDraft,
    uniaxialChanged,
    effectiveCubicEnabled,
    cubicChanged,
  };
}

export function buildCubicInteractionPayload(
  draft: UnifiedObjectMaterialDraft,
  effectiveCubicEnabled: boolean,
) {
  const axis1 = normalizeVector3(draft.cubicAxis1, [1, 0, 0]);
  const axis2 = orthogonalizeAxisGramSchmidt(axis1, draft.cubicAxis2);
  const present =
    effectiveCubicEnabled ||
    Math.abs(draft.kc1) > 0 ||
    Math.abs(draft.kc2) > 0 ||
    Math.abs(draft.kc3) > 0;
  return {
    enabled: effectiveCubicEnabled,
    present,
    params: { kc1: draft.kc1, kc2: draft.kc2, kc3: draft.kc3, axis1, axis2 },
  };
}

/**
 * Builds a single atomic `merge_patch` consolidating Duplicate & Unlink
 * (cloned material creation with source/references provenance + object assignment
 * + constitutive study metadata) into one scene revision.
 */
export function buildAtomicDuplicateAndUnlinkMergePatch(
  sceneData: SceneResource,
  objectId: string,
  clonedAsset: {
    readonly materialId: string;
    readonly materialClass?: MaterialClass;
    readonly name: string;
    readonly properties: MaterialPropertiesResource;
    readonly references: readonly MaterialReferenceResource[];
    readonly source: SceneMaterialSource | null;
  },
  draft: UnifiedObjectMaterialDraft,
): JsonObject {
  const nextMaterials = [
    ...(sceneData.materials ?? []),
    {
      id: clonedAsset.materialId,
      ...(clonedAsset.materialClass && clonedAsset.materialClass !== "ferromagnet"
        ? { material_class: clonedAsset.materialClass }
        : {}),
      name: clonedAsset.name,
      properties: clonedAsset.properties,
      references: clonedAsset.references,
      ...(clonedAsset.source ? { source: clonedAsset.source } : {}),
    },
  ];
  const nextObjects = (sceneData.objects ?? []).map((obj) =>
    obj.id === objectId ? { ...obj, material_ref: clonedAsset.materialId } : obj,
  );
  return {
    ...buildConstitutiveMergePatch(clonedAsset.materialId, draft),
    materials: cloneJsonValue(nextMaterials),
    objects: cloneJsonValue(nextObjects),
  };
}

export interface AtomicMaterialCommitPatchInput {
  readonly sceneData: SceneResource;
  readonly objectId: string;
  readonly draft: UnifiedObjectMaterialDraft;
  readonly prev: UnifiedObjectMaterialDraft;
  readonly resolvedMatId: string | null;
  readonly resolvedMaterialClass: MaterialClass;
  readonly propertiesPayload: MaterialPropertiesResource;
  readonly prevProperties: MaterialPropertiesResource;
  readonly isExplicitUnassign: boolean;
  readonly shouldCreateNewMaterial: boolean;
  readonly materialReassigned: boolean;
  readonly constantsChanged: boolean;
  readonly needsConstitutivePatch: boolean;
  readonly needsElasticityModuleSync: boolean;
  readonly effectiveElasticityActive: boolean;
  readonly needsMagnetoelasticModuleSync: boolean;
  readonly effectiveMagnetoelasticActive: boolean;
  readonly needsPiezoelectricModuleSync?: boolean;
  readonly effectivePiezoelectricActive?: boolean;
  readonly effectiveUniaxialDraft: UnifiedObjectMaterialDraft;
  readonly uniaxialChanged: boolean;
  readonly effectiveCubicEnabled: boolean;
  readonly cubicChanged: boolean;
  readonly optInObjectInteractions: readonly ObjectInteractionKind[];
  readonly enableDemag: boolean;
  readonly enableExchange: boolean;
}

export interface AtomicMaterialCommitPatchResult {
  readonly mergePatch: JsonObject;
  readonly materialTouched: boolean;
  readonly interactionTouched: boolean;
  readonly invalidatedInteractionKinds: ReadonlySet<ObjectInteractionKind>;
}

/**
 * Pure builder for the single atomic `merge_patch` used by `commitObjectMaterialDraft`
 * (M8), consolidating `materials`, `elasticity_modules`, `magnetoelastic_modules`,
 * `objects` (`material_ref` + `physics_stack`), `study`, and `current_transports`.
 */
export function buildAtomicMaterialCommitMergePatch(
  input: AtomicMaterialCommitPatchInput,
): AtomicMaterialCommitPatchResult {
  const {
    sceneData,
    objectId,
    draft,
    prev,
    resolvedMatId,
    resolvedMaterialClass,
    propertiesPayload,
    prevProperties,
    isExplicitUnassign,
    shouldCreateNewMaterial,
    materialReassigned,
    constantsChanged,
    needsConstitutivePatch,
    needsElasticityModuleSync,
    effectiveElasticityActive,
    needsMagnetoelasticModuleSync,
    effectiveMagnetoelasticActive,
    needsPiezoelectricModuleSync = false,
    effectivePiezoelectricActive = false,
    effectiveUniaxialDraft,
    uniaxialChanged,
    effectiveCubicEnabled,
    cubicChanged,
    optInObjectInteractions,
    enableDemag,
    enableExchange,
  } = input;

  const mergePatch: JsonObject = {};
  let materialTouched = false;
  let interactionTouched = false;
  const invalidatedInteractionKinds = new Set<ObjectInteractionKind>();

  if (shouldCreateNewMaterial && resolvedMatId) {
    const createdName = draft.materialName.trim() || `Material (${draft.objectName})`;
    mergePatch.materials = cloneJsonValue([
      ...(sceneData.materials ?? []),
      {
        id: resolvedMatId,
        ...(resolvedMaterialClass !== "ferromagnet"
          ? { material_class: resolvedMaterialClass }
          : {}),
        name: createdName,
        properties: propertiesPayload,
        references: [],
      },
    ]);
    materialTouched = true;
  } else if (constantsChanged && resolvedMatId) {
    mergePatch.materials = cloneJsonValue(
      (sceneData.materials ?? []).map((mat) => {
        if (mat.id !== resolvedMatId) return mat;
        const { material_class: _omittedMaterialClass, ...matWithoutClass } = mat;
        return {
          ...matWithoutClass,
          ...(resolvedMaterialClass !== "ferromagnet"
            ? { material_class: resolvedMaterialClass }
            : {}),
          name: draft.materialName.trim(),
          properties: {
            ...stripMechanicalAndMagnetoelasticProperties(mat.properties),
            ...propertiesPayload,
          },
        };
      }),
    );
    materialTouched = true;
  }

  const existingElModule =
    (sceneData.elasticity_modules ?? [])
      .map(asJsonObject)
      .find((entry) => entry?.object_id === objectId) ?? null;
  const canonicalElModule =
    needsElasticityModuleSync && effectiveElasticityActive
      ? buildCanonicalElasticityModuleIR(objectId, draft, existingElModule)
      : null;
  if (needsElasticityModuleSync) {
    const preserved = (sceneData.elasticity_modules ?? []).filter(
      (entry) => asJsonObject(entry)?.object_id !== objectId,
    );
    mergePatch.elasticity_modules = cloneJsonValue(
      canonicalElModule ? [...preserved, canonicalElModule] : preserved,
    );
    interactionTouched = true;
    invalidatedInteractionKinds.add("elasticity");
  }

  const existingMelModule =
    (sceneData.magnetoelastic_modules ?? [])
      .map(asJsonObject)
      .find((entry) => entry?.object_id === objectId) ?? null;
  const canonicalMelModule =
    needsMagnetoelasticModuleSync && effectiveMagnetoelasticActive
      ? buildCanonicalMagnetoelasticModuleIR(objectId, draft, existingMelModule)
      : null;
  if (needsMagnetoelasticModuleSync) {
    const preserved = (sceneData.magnetoelastic_modules ?? []).filter(
      (entry) => asJsonObject(entry)?.object_id !== objectId,
    );
    mergePatch.magnetoelastic_modules = cloneJsonValue(
      canonicalMelModule ? [...preserved, canonicalMelModule] : preserved,
    );
    interactionTouched = true;
    invalidatedInteractionKinds.add("magnetoelastic");
  }

  const existingPiezoModule =
    (sceneData.piezoelectric_modules ?? [])
      .map(asJsonObject)
      .find((entry) => entry?.object_id === objectId) ?? null;
  const canonicalPiezoModule =
    needsPiezoelectricModuleSync && effectivePiezoelectricActive
      ? buildCanonicalPiezoelectricModuleIR(
          objectId,
          {
            eVoigtCPerM2: draft.piezoEVoigtCPerM2,
            epsilonSUpperFPerM: draft.piezoEpsilonSUpperFPerM,
            freeChargeDensityCPerM3: draft.piezoFreeChargeDensityCPerM3,
            crystalRotationSo3: draft.piezoCrystalRotationSo3,
          },
          existingPiezoModule,
        )
      : null;
  if (needsPiezoelectricModuleSync) {
    const preserved = (sceneData.piezoelectric_modules ?? []).filter(
      (entry) => asJsonObject(entry)?.object_id !== objectId,
    );
    mergePatch.piezoelectric_modules = cloneJsonValue(
      canonicalPiezoModule ? [...preserved, canonicalPiezoModule] : preserved,
    );
    interactionTouched = true;
  }

  const dmiParamsChanged =
    constantsChanged &&
    (propertiesPayload.Dind !== prevProperties.Dind ||
      propertiesPayload.Dbulk !== prevProperties.Dbulk);
  const needsObjectsPatch =
    isExplicitUnassign ||
    shouldCreateNewMaterial ||
    materialReassigned ||
    uniaxialChanged ||
    cubicChanged ||
    needsElasticityModuleSync ||
    needsMagnetoelasticModuleSync ||
    optInObjectInteractions.length > 0 ||
    dmiParamsChanged;

  if (needsObjectsPatch) {
    let objectsMutated = false;
    const nextObjects = (sceneData.objects ?? []).map((obj) => {
      const isTarget = obj.id === objectId;
      const usesUpdatedMaterial =
        Boolean(resolvedMatId) &&
        (isTarget ? !isExplicitUnassign : obj.material_ref === resolvedMatId);
      if (!isTarget && !(dmiParamsChanged && usesUpdatedMaterial)) return obj;

      let nextMaterialRef = obj.material_ref ?? "";
      if (isTarget) {
        if (isExplicitUnassign) {
          nextMaterialRef = "";
          materialTouched = true;
          objectsMutated = true;
        } else if ((shouldCreateNewMaterial || materialReassigned) && resolvedMatId) {
          nextMaterialRef = resolvedMatId;
          materialTouched = true;
          objectsMutated = true;
        }
      }

      let nextStack: Record<string, unknown>[] = Array.isArray(obj.physics_stack)
        ? obj.physics_stack.map((entry) => ({ ...entry }))
        : [];
      let stackChanged = false;

      if (isTarget && uniaxialChanged) {
        const payload = buildUniaxialInteractionPayload(effectiveUniaxialDraft);
        nextStack = upsertPhysicsStackEntry(
          nextStack,
          "uniaxial_anisotropy",
          payload.present ? { enabled: payload.enabled, params: payload.params } : null,
        );
        stackChanged = true;
        interactionTouched = true;
        invalidatedInteractionKinds.add("uniaxial_anisotropy");
      }

      if (isTarget && cubicChanged) {
        const payload = buildCubicInteractionPayload(draft, effectiveCubicEnabled);
        nextStack = upsertPhysicsStackEntry(
          nextStack,
          "cubic_anisotropy",
          payload.present ? { enabled: payload.enabled, params: payload.params } : null,
        );
        stackChanged = true;
        interactionTouched = true;
        invalidatedInteractionKinds.add("cubic_anisotropy");
      }

      if (isTarget && needsElasticityModuleSync) {
        nextStack = upsertPhysicsStackEntry(
          nextStack,
          "elasticity",
          canonicalElModule
            ? { enabled: true, params: canonicalElModule as Record<string, unknown> }
            : null,
        );
        stackChanged = true;
        interactionTouched = true;
        invalidatedInteractionKinds.add("elasticity");
      }

      if (isTarget && needsMagnetoelasticModuleSync) {
        nextStack = upsertPhysicsStackEntry(
          nextStack,
          "magnetoelastic",
          canonicalMelModule
            ? { enabled: true, params: canonicalMelModule as Record<string, unknown> }
            : null,
        );
        stackChanged = true;
        interactionTouched = true;
        invalidatedInteractionKinds.add("magnetoelastic");
      }

      if (isTarget && optInObjectInteractions.length > 0) {
        for (const kind of optInObjectInteractions) {
          const existingParams = readExistingInteractionParams(nextStack, kind);
          const hasExistingNormalField =
            existingParams.interface_normal_field != null;
          const params =
            kind === "interfacial_dmi"
              ? hasExistingNormalField
                ? { ...existingParams, dind: draft.dind }
                : { interface_normal: [0, 0, 1], ...existingParams, dind: draft.dind }
              : kind === "bulk_dmi"
                ? { ...existingParams, dbulk: draft.dbulk }
                : existingParams;
          nextStack = upsertPhysicsStackEntry(nextStack, kind, { enabled: true, params });
          stackChanged = true;
          interactionTouched = true;
          invalidatedInteractionKinds.add(kind);
        }
      }

      if (dmiParamsChanged && usesUpdatedMaterial) {
        const synced = syncDmiParamsOnPhysicsStack(
          nextStack,
          propertiesPayload.Dind,
          propertiesPayload.Dbulk,
        );
        if (synced.changed) {
          nextStack = synced.stack;
          stackChanged = true;
          interactionTouched = true;
        }
      }

      if (stackChanged) {
        objectsMutated = true;
        const nextFields =
          isTarget && uniaxialChanged && Array.isArray(obj.material_parameter_fields)
            ? obj.material_parameter_fields.filter(
                (entry) =>
                  !(!entry.region_id && entry.parameter === "anisotropy_axis"),
              )
            : obj.material_parameter_fields;
        return {
          ...obj,
          material_ref: nextMaterialRef,
          physics_stack: nextStack,
          ...(nextFields !== obj.material_parameter_fields
            ? { material_parameter_fields: nextFields }
            : {}),
        };
      }
      return isTarget ? { ...obj, material_ref: nextMaterialRef } : obj;
    });
    if (objectsMutated) mergePatch.objects = cloneJsonValue(nextObjects);
  }

  if (needsConstitutivePatch) {
    Object.assign(
      mergePatch,
      buildConstitutiveMergePatch(
        resolvedMatId ?? objectId,
        draft,
        sceneData.current_transports,
        draft.sigma !== prev.sigma,
      ),
    );
    materialTouched = true;
  }

  if (enableDemag || enableExchange) {
    mergePatch.study = {
      ...(asJsonObject(mergePatch.study) ?? {}),
      ...(enableDemag ? { demag_enabled: true } : {}),
      ...(enableExchange ? { exchange_enabled: true } : {}),
    };
    interactionTouched = true;
  }

  return {
    mergePatch,
    materialTouched,
    interactionTouched,
    invalidatedInteractionKinds,
  };
}
