import { MODEL_PHYSICS_GRAPH_PATH } from "@/kernel/api/apiPaths";
import type {
  AuthoringTransactionResponse,
  MaterialPatchRequest,
  ObjectInteractionKind,
  SceneResource,
} from "@/kernel/api/apiTypes";
import { authoringWriteOptions } from "@/kernel/authoring/authoringHistoryMutation";
import { invalidateAuthoringMutationDependents } from "@/kernel/authoring/authoringMutationInvalidation";
import {
  publishCommittedSceneResource,
  resolveMaterialResourceKey,
  resolveObjectInteractionResourceKey,
} from "@/kernel/resources/geometryLifecycleResources";
import type { KernelApi } from "@/kernel/types";
import { MECHANICAL_AND_MAGNETOELASTIC_PROPERTY_KEYS } from "@/shared/domain/material/materialLibrary";

import { fallbackRevision } from "../../../panels/model-roots/SpecInspectorHost";
import {
  buildMaterialAssignmentPatch,
  MaterialAssignmentAfterCreateError,
} from "../../../panels/ObjectMaterialPanelModel";
import {
  asJsonObject,
  buildAtomicDuplicateAndUnlinkMergePatch,
  buildAtomicMaterialCommitMergePatch,
  buildCubicInteractionPayload,
  computeAnisotropySyncPlan,
  readCommittedPhysicsStackState,
  readCommittedStudyPhysicsFlags,
} from "./materialCanonicalPatch";
import {
  buildConstitutiveMergePatch,
  buildUniaxialInteractionPayload,
  errorMessage,
  resolveDraftMaterialClass,
  resolveMaterialPropertiesFromDraft,
  suggestNewMaterialId,
  type UnifiedObjectMaterialDraft,
} from "./materialShared";

export { buildAtomicDuplicateAndUnlinkMergePatch };

export interface PendingPhysicsActivation {
  readonly id:
    | "exchange"
    | "uniaxial_anisotropy"
    | "cubic_anisotropy"
    | "interfacial_dmi"
    | "bulk_dmi"
    | "study.demag_enabled"
    | "study.exchange_enabled";
  readonly label: string;
  readonly scope: "object" | "study";
}

export interface PhysicsActivationError {
  readonly module: string;
  readonly label: string;
  readonly message: string;
}

function publishScene(
  resources: KernelApi["resources"],
  scene: SceneResource,
  rev: number | string | null | undefined,
  sessionScopeKey: string | null,
  resourceCacheScope: string | null | undefined,
) {
  publishCommittedSceneResource(
    resources,
    scene,
    fallbackRevision(rev),
    undefined,
    true,
    sessionScopeKey,
    resourceCacheScope,
  );
}

function invalidateMaterialCommitResources(
  resources: KernelApi["resources"],
  objectId: string,
  rev: ReturnType<typeof fallbackRevision>,
  materialTouched: boolean,
  interactionTouched: boolean,
  invalidatedMaterialIds: ReadonlySet<string>,
  invalidatedInteractionKinds: ReadonlySet<ObjectInteractionKind>,
) {
  if (materialTouched) {
    invalidateAuthoringMutationDependents(resources, "material", rev);
    for (const matId of invalidatedMaterialIds) {
      resources.invalidate(resolveMaterialResourceKey(matId), rev);
    }
  }
  if (interactionTouched) {
    invalidateAuthoringMutationDependents(resources, "interaction", rev);
    for (const kind of invalidatedInteractionKinds) {
      resources.invalidate(resolveObjectInteractionResourceKey(objectId, kind), rev);
    }
  }
  if (materialTouched || interactionTouched) {
    resources.invalidate(MODEL_PHYSICS_GRAPH_PATH, rev);
  }
}

/**
 * Pure summary of physics modules that will be enabled on Apply when the user
 * explicitly opts in via `draft.activateRequiredPhysics` (ADR 0086).
 */
export function computePendingPhysicsActivations(
  draft: UnifiedObjectMaterialDraft,
  scene: SceneResource | null | undefined,
): readonly PendingPhysicsActivation[] {
  if (!draft.isMagneticBody) return [];
  if (!draft.materialId && !draft.pendingNewMaterial && !draft.msSet && !draft.aexSet) {
    return [];
  }
  const stackState = readCommittedPhysicsStackState(scene, draft.objectId);
  const studyFlags = readCommittedStudyPhysicsFlags(scene);
  const pending: PendingPhysicsActivation[] = [];

  if (draft.aexSet && draft.aex > 0 && stackState.get("exchange") !== true) {
    pending.push({ id: "exchange", label: "Exchange", scope: "object" });
  }
  if (
    (draft.uniaxialEnabled || Math.abs(draft.ku1) > 0 || Math.abs(draft.ku2) > 0) &&
    stackState.get("uniaxial_anisotropy") !== true
  ) {
    pending.push({ id: "uniaxial_anisotropy", label: "Uniaxial anisotropy", scope: "object" });
  }
  if (
    (draft.cubicEnabled ||
      Math.abs(draft.kc1) > 0 ||
      Math.abs(draft.kc2) > 0 ||
      Math.abs(draft.kc3) > 0) &&
    stackState.get("cubic_anisotropy") !== true
  ) {
    pending.push({ id: "cubic_anisotropy", label: "Cubic anisotropy", scope: "object" });
  }
  if (draft.dindSet && draft.dind !== 0 && stackState.get("interfacial_dmi") !== true) {
    pending.push({ id: "interfacial_dmi", label: "Interfacial DMI", scope: "object" });
  }
  if (draft.dbulkSet && draft.dbulk !== 0 && stackState.get("bulk_dmi") !== true) {
    pending.push({ id: "bulk_dmi", label: "Bulk DMI", scope: "object" });
  }
  if (draft.msSet && draft.ms > 0 && studyFlags.demagEnabled === false) {
    pending.push({ id: "study.demag_enabled", label: "Demag", scope: "study" });
  }
  if (draft.aexSet && draft.aex > 0 && studyFlags.exchangeEnabled === false) {
    pending.push({ id: "study.exchange_enabled", label: "Exchange (study)", scope: "study" });
  }
  return pending;
}

export interface MaterialPhysicsSyncParams {
  readonly objectId: string;
  readonly draft: UnifiedObjectMaterialDraft;
  readonly prev: UnifiedObjectMaterialDraft;
  readonly sceneData: SceneResource | null | undefined;
  readonly studyFlagsAlreadyCommitted?: boolean;
  readonly latestRevision: number | null;
  readonly latestCommittedScene: SceneResource | null;
  readonly sessionScopeKey: string | null;
  readonly requestScopeOptions: { sessionScopeKey: string } | undefined;
  readonly api: KernelApi["api"];
  readonly resources: KernelApi["resources"];
}

export interface MaterialPhysicsSyncResult {
  readonly latestRevision: number | null;
  readonly latestCommittedScene: SceneResource | null;
  readonly interactionTouched: boolean;
  readonly activationErrors: readonly PhysicsActivationError[];
}

/**
 * Synchronizes explicit uniaxial & cubic anisotropy edits and — ONLY when the
 * user explicitly opts in via `draft.activateRequiredPhysics` (ADR 0086) —
 * enables required canonical physics interactions. Used when only a single
 * interaction patch is needed or as fallback when `commitTransaction` is absent.
 */
export async function syncMaterialPhysicsAutoActivation(
  params: MaterialPhysicsSyncParams,
): Promise<MaterialPhysicsSyncResult> {
  const {
    objectId,
    draft,
    prev,
    sceneData,
    studyFlagsAlreadyCommitted = false,
    sessionScopeKey,
    requestScopeOptions,
    api,
    resources,
  } = params;
  let { latestRevision, latestCommittedScene } = params;
  let interactionTouched = false;
  const activationErrors: PhysicsActivationError[] = [];

  const committedStackState = readCommittedPhysicsStackState(
    latestCommittedScene ?? sceneData,
    objectId,
  );
  const { effectiveUniaxialDraft, uniaxialChanged, effectiveCubicEnabled, cubicChanged } =
    computeAnisotropySyncPlan(draft, prev, committedStackState);

  if (uniaxialChanged) {
    const payload = buildUniaxialInteractionPayload(effectiveUniaxialDraft);
    const ack = await api.model.patchObjectInteraction(
      objectId,
      "uniaxial_anisotropy",
      { base_revision: latestRevision, ...payload },
      requestScopeOptions,
    );
    latestRevision = ack.scene_revision;
    interactionTouched = true;
    resources.invalidate(
      resolveObjectInteractionResourceKey(objectId, "uniaxial_anisotropy"),
      fallbackRevision(latestRevision),
    );
  }

  if (cubicChanged) {
    const payload = buildCubicInteractionPayload(draft, effectiveCubicEnabled);
    const ack = await api.model.patchObjectInteraction(
      objectId,
      "cubic_anisotropy",
      { base_revision: latestRevision, ...payload },
      requestScopeOptions,
    );
    latestRevision = ack.scene_revision;
    interactionTouched = true;
    resources.invalidate(
      resolveObjectInteractionResourceKey(objectId, "cubic_anisotropy"),
      fallbackRevision(latestRevision),
    );
  }

  if (
    draft.activateRequiredPhysics &&
    draft.isMagneticBody &&
    typeof api.model.patchObjectInteraction === "function"
  ) {
    const optInKinds: ReadonlyArray<{
      kind: ObjectInteractionKind;
      label: string;
      condition: boolean;
    }> = [
      { kind: "exchange", label: "Exchange", condition: draft.aexSet && draft.aex > 0 },
      {
        kind: "interfacial_dmi",
        label: "Interfacial DMI",
        condition: draft.dindSet && draft.dind !== 0,
      },
      { kind: "bulk_dmi", label: "Bulk DMI", condition: draft.dbulkSet && draft.dbulk !== 0 },
    ];
    for (const { kind, label, condition } of optInKinds) {
      if (!condition || committedStackState.get(kind) === true) continue;
      try {
        const ack = await api.model.patchObjectInteraction(
          objectId,
          kind,
          { base_revision: latestRevision, enabled: true, present: true, params: {} },
          requestScopeOptions,
        );
        latestRevision = ack.scene_revision;
        interactionTouched = true;
        resources.invalidate(
          resolveObjectInteractionResourceKey(objectId, kind),
          fallbackRevision(latestRevision),
        );
      } catch (error) {
        activationErrors.push({ module: kind, label, message: errorMessage(error) });
      }
    }

    if (!studyFlagsAlreadyCommitted) {
      const studyFlags = readCommittedStudyPhysicsFlags(latestCommittedScene ?? sceneData);
      const enableDemag = draft.msSet && draft.ms > 0 && studyFlags.demagEnabled === false;
      const enableExchange = draft.aexSet && draft.aex > 0 && studyFlags.exchangeEnabled === false;
      if ((enableDemag || enableExchange) && typeof api.model.commitTransaction === "function") {
        try {
          const studyTx = await api.model.commitTransaction(
            {
              ...(latestRevision !== null ? { base_revision: latestRevision } : {}),
              kind: "merge_patch",
              merge_patch: {
                study: {
                  ...(enableDemag ? { demag_enabled: true } : {}),
                  ...(enableExchange ? { exchange_enabled: true } : {}),
                },
              },
            },
            requestScopeOptions,
          );
          latestRevision = studyTx.scene_revision;
          latestCommittedScene = studyTx.committed_scene;
          interactionTouched = true;
          publishScene(resources, studyTx.committed_scene, studyTx.scene_revision, sessionScopeKey, api.resourceCacheScope);
        } catch (error) {
          const labels = [
            ...(enableDemag ? ["Demag"] : []),
            ...(enableExchange ? ["Exchange (study)"] : []),
          ];
          activationErrors.push({
            module: "study.physics_flags",
            label: labels.join(" & "),
            message: errorMessage(error),
          });
        }
      }
    }
  }

  return { latestRevision, latestCommittedScene, interactionTouched, activationErrors };
}

export interface CommitObjectMaterialDraftParams {
  readonly objectId: string;
  readonly draft: UnifiedObjectMaterialDraft;
  readonly prev: UnifiedObjectMaterialDraft;
  readonly baseRevision: number | null;
  readonly sceneData: SceneResource | null | undefined;
  readonly existingMaterialIds: ReadonlySet<string>;
  readonly sessionScopeKey: string | null;
  readonly requestScopeOptions: { sessionScopeKey: string } | undefined;
  readonly api: KernelApi["api"];
  readonly resources: KernelApi["resources"];
}

/**
 * Commits all material, assignment, constitutive, anisotropy, and explicit
 * opt-in physics activation changes (ADR 0086).
 *
 * Consolidates compound or study-level material edits (`materials`, `objects`,
 * `physics_stack`, `study`, `current_transports`) into a **single atomic
 * `commitTransaction` (`merge_patch`)** so the scene advances by one revision
 * with all-or-nothing failure safety (M8).
 */
export async function commitObjectMaterialDraft({
  objectId,
  draft,
  prev,
  baseRevision,
  sceneData,
  existingMaterialIds,
  sessionScopeKey,
  requestScopeOptions,
  api,
  resources,
}: CommitObjectMaterialDraftParams): Promise<{
  committed_scene: SceneResource | null;
  scene_revision: number | null;
  activationErrors: readonly PhysicsActivationError[];
}> {
  let latestRevision = baseRevision ?? sceneData?.revision ?? null;
  let latestCommittedScene: SceneResource | null = null;
  const invalidatedMaterialIds = new Set<string>();
  const invalidatedInteractionKinds = new Set<ObjectInteractionKind>();
  if (prev.materialId) invalidatedMaterialIds.add(prev.materialId);

  const isExplicitUnassign =
    !draft.materialId && !draft.pendingNewMaterial && Boolean(prev.materialId);
  const propertiesPayload = resolveMaterialPropertiesFromDraft(draft, prev);
  const prevProperties = resolveMaterialPropertiesFromDraft(prev, prev);
  const shouldCreateNewMaterial =
    !isExplicitUnassign &&
    (!draft.materialId || draft.pendingNewMaterial || !existingMaterialIds.has(draft.materialId));

  let resolvedMatId: string | null = isExplicitUnassign ? null : draft.materialId;
  if (shouldCreateNewMaterial) {
    resolvedMatId =
      draft.newMaterialId.trim() ||
      resolvedMatId?.trim() ||
      suggestNewMaterialId(`mat-${objectId}`, existingMaterialIds);
  }
  if (resolvedMatId) invalidatedMaterialIds.add(resolvedMatId);

  const materialReassigned =
    !isExplicitUnassign &&
    !shouldCreateNewMaterial &&
    Boolean(resolvedMatId) &&
    resolvedMatId !== prev.materialId;

  const resolvedMaterialClass = resolveDraftMaterialClass(draft);
  const prevMaterialClass = resolveDraftMaterialClass(prev);

  const effectiveElasticityActive =
    draft.isElasticSolidBody ||
    (draft.isMagneticBody && (draft.elasticityEnabled || draft.magnetoelasticEnabled));
  const prevElasticityActive =
    prev.isElasticSolidBody ||
    (prev.isMagneticBody && (prev.elasticityEnabled || prev.magnetoelasticEnabled));
  const effectiveMagnetoelasticActive = draft.isMagneticBody && draft.magnetoelasticEnabled;
  const prevMagnetoelasticActive = prev.isMagneticBody && prev.magnetoelasticEnabled;

  const elasticParamsChanged =
    effectiveElasticityActive !== prevElasticityActive ||
    (effectiveElasticityActive &&
      (draft.density !== prev.density ||
        draft.elasticSymmetry !== prev.elasticSymmetry ||
        draft.youngsModulusPa !== prev.youngsModulusPa ||
        draft.poissonsRatio !== prev.poissonsRatio ||
        draft.c11 !== prev.c11 ||
        draft.c12 !== prev.c12 ||
        draft.c44 !== prev.c44 ||
        draft.c13 !== prev.c13 ||
        draft.c33 !== prev.c33 ||
        draft.c14 !== prev.c14 ||
        draft.c22 !== prev.c22 ||
        draft.c23 !== prev.c23 ||
        draft.c55 !== prev.c55 ||
        draft.c66 !== prev.c66 ||
        JSON.stringify(draft.voigt21Pa) !== JSON.stringify(prev.voigt21Pa) ||
        JSON.stringify(draft.crystalRotationSo3) !== JSON.stringify(prev.crystalRotationSo3) ||
        draft.mechanicalDampingKind !== prev.mechanicalDampingKind ||
        draft.mechanicalDampingEta !== prev.mechanicalDampingEta ||
        draft.kelvinVoigtMode !== prev.kelvinVoigtMode ||
        draft.kelvinVoigtFqL !== prev.kelvinVoigtFqL ||
        draft.kelvinVoigtFqT !== prev.kelvinVoigtFqT ||
        JSON.stringify(draft.kelvinVoigtPaS) !== JSON.stringify(prev.kelvinVoigtPaS) ||
        draft.rayleighAlphaR !== prev.rayleighAlphaR ||
        draft.rayleighBetaR !== prev.rayleighBetaR ||
        draft.elasticKinematics !== prev.elasticKinematics ||
        draft.finiteStrainConstitutiveModel !== prev.finiteStrainConstitutiveModel));

  const effectivePiezoelectricActive = effectiveElasticityActive && draft.piezoelectricEnabled;
  const prevPiezoelectricActive = prevElasticityActive && prev.piezoelectricEnabled;
  const piezoParamsChanged =
    effectivePiezoelectricActive !== prevPiezoelectricActive ||
    (effectivePiezoelectricActive &&
      (JSON.stringify(draft.piezoEVoigtCPerM2) !== JSON.stringify(prev.piezoEVoigtCPerM2) ||
        JSON.stringify(draft.piezoEpsilonSUpperFPerM) !==
          JSON.stringify(prev.piezoEpsilonSUpperFPerM) ||
        draft.piezoFreeChargeDensityCPerM3 !== prev.piezoFreeChargeDensityCPerM3 ||
        JSON.stringify(draft.piezoCrystalRotationSo3) !==
          JSON.stringify(prev.piezoCrystalRotationSo3)));

  const magnetoelasticParamsChanged =
    effectiveMagnetoelasticActive !== prevMagnetoelasticActive ||
    (effectiveMagnetoelasticActive &&
      (draft.magnetoelasticKind !== prev.magnetoelasticKind ||
        draft.magnetoelasticB1Input !== prev.magnetoelasticB1Input ||
        draft.magnetoelasticB2Input !== prev.magnetoelasticB2Input ||
        draft.lambdaS !== prev.lambdaS ||
        draft.lambda100 !== prev.lambda100 ||
        draft.lambda111 !== prev.lambda111 ||
        draft.b1 !== prev.b1 ||
        draft.b2 !== prev.b2 ||
        draft.b3 !== prev.b3 ||
        draft.b4 !== prev.b4 ||
        draft.anisotropyReference !== prev.anisotropyReference ||
        draft.includeLatticeRotation !== prev.includeLatticeRotation ||
        draft.includeBarnettGyromagnetic !== prev.includeBarnettGyromagnetic ||
        draft.includeShapeRotation !== prev.includeShapeRotation ||
        JSON.stringify(draft.shapeNormal) !== JSON.stringify(prev.shapeNormal)));

  const needsElasticityModuleSync =
    !isExplicitUnassign &&
    (elasticParamsChanged ||
      (shouldCreateNewMaterial && effectiveElasticityActive) ||
      (materialReassigned && draft.isElasticSolidBody));
  const needsMagnetoelasticModuleSync =
    !isExplicitUnassign &&
    (magnetoelasticParamsChanged || (shouldCreateNewMaterial && effectiveMagnetoelasticActive));
  const needsPiezoelectricModuleSync =
    !isExplicitUnassign &&
    (piezoParamsChanged || (shouldCreateNewMaterial && effectivePiezoelectricActive));

  const constantsChanged =
    !isExplicitUnassign &&
    !shouldCreateNewMaterial &&
    Boolean(resolvedMatId) &&
    (draft.materialName !== prev.materialName ||
      resolvedMaterialClass !== prevMaterialClass ||
      JSON.stringify(propertiesPayload) !== JSON.stringify(prevProperties));

  const constitutiveChanged =
    !isExplicitUnassign &&
    (draft.gamma !== prev.gamma ||
      draft.landeG !== prev.landeG ||
      draft.sigma !== prev.sigma ||
      draft.density !== prev.density ||
      draft.magnetoelasticEnabled !== prev.magnetoelasticEnabled ||
      draft.b1 !== prev.b1 ||
      draft.b2 !== prev.b2 ||
      draft.c11 !== prev.c11 ||
      draft.c12 !== prev.c12 ||
      draft.c44 !== prev.c44);
  const needsConstitutivePatch =
    !isExplicitUnassign &&
    (constitutiveChanged ||
      (shouldCreateNewMaterial && draft.magnetoelasticEnabled) ||
      needsElasticityModuleSync ||
      needsMagnetoelasticModuleSync);

  const committedStackState = readCommittedPhysicsStackState(sceneData, objectId);
  const { effectiveUniaxialDraft, uniaxialChanged, effectiveCubicEnabled, cubicChanged } =
    computeAnisotropySyncPlan(draft, prev, committedStackState);

  const optInObjectInteractions: ObjectInteractionKind[] = [];
  let enableDemag = false;
  let enableExchange = false;
  if (draft.activateRequiredPhysics && draft.isMagneticBody) {
    if (draft.aexSet && draft.aex > 0 && committedStackState.get("exchange") !== true) {
      optInObjectInteractions.push("exchange");
    }
    if (draft.dindSet && draft.dind !== 0 && committedStackState.get("interfacial_dmi") !== true) {
      optInObjectInteractions.push("interfacial_dmi");
    }
    if (draft.dbulkSet && draft.dbulk !== 0 && committedStackState.get("bulk_dmi") !== true) {
      optInObjectInteractions.push("bulk_dmi");
    }
    const studyFlags = readCommittedStudyPhysicsFlags(sceneData);
    enableDemag = draft.msSet && draft.ms > 0 && studyFlags.demagEnabled === false;
    enableExchange = draft.aexSet && draft.aex > 0 && studyFlags.exchangeEnabled === false;
  }

  const hasStudyStep =
    needsConstitutivePatch ||
    enableDemag ||
    enableExchange ||
    needsElasticityModuleSync ||
    needsMagnetoelasticModuleSync ||
    needsPiezoelectricModuleSync;
  const totalMutationSteps =
    (isExplicitUnassign ? 1 : 0) +
    (shouldCreateNewMaterial ? (draft.isMagneticBody || draft.isElasticSolidBody ? 1 : 2) : 0) +
    (materialReassigned ? 1 : 0) +
    (constantsChanged ? 1 : 0) +
    (hasStudyStep ? 1 : 0) +
    (uniaxialChanged ? 1 : 0) +
    (cubicChanged ? 1 : 0) +
    (needsElasticityModuleSync ? 1 : 0) +
    (needsMagnetoelasticModuleSync ? 1 : 0) +
    (needsPiezoelectricModuleSync ? 1 : 0) +
    optInObjectInteractions.length;

  const canCommitAtomically =
    typeof api.model.commitTransaction === "function" &&
    Boolean(sceneData?.objects?.some((o) => o.id === objectId));

  // M8: Single atomic commitTransaction(merge_patch) for compound or study-level applies.
  if (canCommitAtomically && (totalMutationSteps > 1 || hasStudyStep) && sceneData) {
    const patchPlan = buildAtomicMaterialCommitMergePatch({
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
      needsPiezoelectricModuleSync,
      effectivePiezoelectricActive,
      effectiveUniaxialDraft,
      uniaxialChanged,
      effectiveCubicEnabled,
      cubicChanged,
      optInObjectInteractions,
      enableDemag,
      enableExchange,
    });
    for (const kind of patchPlan.invalidatedInteractionKinds) {
      invalidatedInteractionKinds.add(kind);
    }

    const tx = await api.model.commitTransaction(
      {
        ...(latestRevision !== null ? { base_revision: latestRevision } : {}),
        kind: "merge_patch",
        merge_patch: patchPlan.mergePatch,
      },
      requestScopeOptions,
    );
    latestRevision = tx.scene_revision;
    latestCommittedScene = tx.committed_scene;
    const rev = fallbackRevision(latestRevision);
    publishScene(resources, tx.committed_scene, rev, sessionScopeKey, api.resourceCacheScope);
    invalidateMaterialCommitResources(
      resources,
      objectId,
      rev,
      patchPlan.materialTouched,
      patchPlan.interactionTouched,
      invalidatedMaterialIds,
      invalidatedInteractionKinds,
    );
    return {
      committed_scene: latestCommittedScene,
      scene_revision: latestRevision,
      activationErrors: [],
    };
  }

  // Single-operation atomic endpoints & sequential fallback (when commitTransaction is unavailable).
  let materialTouched = false;
  let studyFlagsAlreadyCommitted = false;

  if (isExplicitUnassign) {
    const patchedScene = await api.model.patchObject(
      objectId,
      buildMaterialAssignmentPatch({ materialRef: "" }, latestRevision),
      requestScopeOptions,
    );
    latestRevision = patchedScene.revision ?? latestRevision;
    latestCommittedScene = patchedScene;
    materialTouched = true;
    publishScene(resources, patchedScene, patchedScene.revision, sessionScopeKey, api.resourceCacheScope);
  } else {
    if (shouldCreateNewMaterial && resolvedMatId) {
      const createdName = draft.materialName.trim() || `Material (${draft.objectName})`;
      if (draft.isMagneticBody || draft.isElasticSolidBody) {
        const tx: AuthoringTransactionResponse = await api.model.createMaterial(
          resolvedMatId,
          createdName,
          propertiesPayload,
          [],
          authoringWriteOptions(latestRevision, sessionScopeKey),
          {
            assignToObjectId: objectId,
            ...(resolvedMaterialClass !== "ferromagnet"
              ? { materialClass: resolvedMaterialClass }
              : {}),
          },
        );
        latestRevision = tx.scene_revision;
        latestCommittedScene = tx.committed_scene;
      } else {
        const tx: AuthoringTransactionResponse = await api.model.createMaterial(
          resolvedMatId,
          createdName,
          propertiesPayload,
          [],
          authoringWriteOptions(latestRevision, sessionScopeKey),
        );
        publishScene(resources, tx.committed_scene, tx.scene_revision, sessionScopeKey, api.resourceCacheScope);
        try {
          const patchedScene = await api.model.patchObject(
            objectId,
            buildMaterialAssignmentPatch({ materialRef: resolvedMatId }, tx.scene_revision),
            requestScopeOptions,
          );
          latestRevision = patchedScene.revision ?? tx.scene_revision;
          latestCommittedScene = patchedScene;
        } catch (patchErr) {
          throw new MaterialAssignmentAfterCreateError(
            objectId,
            resolvedMatId,
            tx,
            null,
            patchErr,
            sessionScopeKey,
          );
        }
      }
      materialTouched = true;
      publishScene(resources, latestCommittedScene, latestRevision, sessionScopeKey, api.resourceCacheScope);
    } else if (resolvedMatId) {
      if (materialReassigned) {
        const patchedScene = await api.model.patchObject(
          objectId,
          buildMaterialAssignmentPatch({ materialRef: resolvedMatId }, latestRevision),
          requestScopeOptions,
        );
        latestRevision = patchedScene.revision ?? latestRevision;
        latestCommittedScene = patchedScene;
        materialTouched = true;
        publishScene(resources, patchedScene, patchedScene.revision, sessionScopeKey, api.resourceCacheScope);
      }
      if (constantsChanged) {
        const existingMat = sceneData?.materials?.find((m) => m.id === resolvedMatId);
        const existingProps = (existingMat?.properties ?? {}) as Record<string, unknown>;
        const nextPropsRecord = propertiesPayload as Record<string, unknown>;
        const clearedStaleKeys: Record<string, null> = {};
        for (const key of MECHANICAL_AND_MAGNETOELASTIC_PROPERTY_KEYS) {
          if (
            existingProps[key] !== undefined &&
            existingProps[key] !== null &&
            !(key in nextPropsRecord)
          ) {
            clearedStaleKeys[key] = null;
          }
        }
        const patchPayload: MaterialPatchRequest = {
          ...(resolvedMaterialClass !== prevMaterialClass ||
          resolvedMaterialClass !== "ferromagnet"
            ? { material_class: resolvedMaterialClass }
            : {}),
          name: draft.materialName.trim(),
          properties: {
            ...clearedStaleKeys,
            ...propertiesPayload,
          } as MaterialPatchRequest["properties"],
        };
        const tx = await api.model.patchMaterialAsset(
          resolvedMatId,
          patchPayload,
          authoringWriteOptions(latestRevision, sessionScopeKey),
        );
        latestRevision = tx.scene_revision;
        latestCommittedScene = tx.committed_scene;
        materialTouched = true;
        publishScene(resources, tx.committed_scene, tx.scene_revision, sessionScopeKey, api.resourceCacheScope);
      }
    }

    if (needsConstitutivePatch && typeof api.model.commitTransaction === "function") {
      const mergePatch = buildConstitutiveMergePatch(
        resolvedMatId ?? objectId,
        draft,
        sceneData?.current_transports,
        draft.sigma !== prev.sigma,
      );
      if (enableDemag || enableExchange) {
        mergePatch.study = {
          ...(asJsonObject(mergePatch.study) ?? {}),
          ...(enableDemag ? { demag_enabled: true } : {}),
          ...(enableExchange ? { exchange_enabled: true } : {}),
        };
        studyFlagsAlreadyCommitted = true;
      }
      const mergeTx = await api.model.commitTransaction(
        {
          ...(latestRevision !== null ? { base_revision: latestRevision } : {}),
          kind: "merge_patch",
          merge_patch: mergePatch,
        },
        requestScopeOptions,
      );
      latestRevision = mergeTx.scene_revision;
      latestCommittedScene = mergeTx.committed_scene;
      materialTouched = true;
      publishScene(resources, mergeTx.committed_scene, mergeTx.scene_revision, sessionScopeKey, api.resourceCacheScope);
    }
  }

  const physicsSync = await syncMaterialPhysicsAutoActivation({
    objectId,
    draft,
    prev,
    sceneData,
    studyFlagsAlreadyCommitted,
    latestRevision,
    latestCommittedScene,
    sessionScopeKey,
    requestScopeOptions,
    api,
    resources,
  });
  latestRevision = physicsSync.latestRevision;
  latestCommittedScene = physicsSync.latestCommittedScene;

  invalidateMaterialCommitResources(
    resources,
    objectId,
    fallbackRevision(latestRevision),
    materialTouched,
    physicsSync.interactionTouched || studyFlagsAlreadyCommitted,
    invalidatedMaterialIds,
    invalidatedInteractionKinds,
  );

  return {
    committed_scene: latestCommittedScene,
    scene_revision: latestRevision,
    activationErrors: physicsSync.activationErrors,
  };
}
