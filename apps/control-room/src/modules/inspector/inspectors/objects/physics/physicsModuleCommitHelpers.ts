import { MODEL_PHYSICS_GRAPH_PATH } from "@/kernel/api/apiPaths";
import type {
  JsonObject,
  SceneMaterialResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import {
  authoringWriteOptions,
  runAuthoringMutationWithHistory,
} from "@/kernel/authoring/authoringHistoryMutation";
import {
  acknowledgedAuthoringSceneRevision,
  invalidateAuthoringMutationDependents,
} from "@/kernel/authoring/authoringMutationInvalidation";
import type { CommandContext } from "@/kernel/commands/commandTypes";
import {
  publishCommittedSceneResource,
  resolveMaterialResourceKey,
} from "@/kernel/resources/geometryLifecycleResources";
import { PHYSICS_GRAPH_RESOURCE_KEY } from "@/kernel/resources/physicsGraphResources";
import type { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";

import {
  curvilinearScalarDraftEquals,
  serializeCurvilinearScalarFieldToSceneField,
  upsertObjectMaterialParameterField,
} from "../curvilinearScalarField";
import { buildExchangeObjectParams } from "./ExchangeAndDmiSpecs";
import {
  asJsonRecord,
  commitObjectExchangeMutation,
  type PhysicsModuleDraft,
} from "./physicsShared";
import { applyThermalOrPbcStudyPatch } from "./ThermalAndTransportPhysicsSpecs";

export interface ObjectPhysicsModuleCommitContext {
  readonly draft: PhysicsModuleDraft;
  readonly base: PhysicsModuleDraft;
  readonly targetObjId: string;
  readonly mat: SceneMaterialResource | undefined;
  readonly sceneData: SceneResource | null | undefined;
  readonly sceneBaseRevision: number | null;
  readonly interactionSceneRevision?: number | null;
  readonly api: ControlRoomApi;
  readonly authoringHistory: CommandContext["authoringHistory"];
  readonly resources: ResourceInvalidationController;
  readonly sessionScopeKey: string | null | undefined;
}

export async function commitObjectThermodynamicsMutation(
  ctx: ObjectPhysicsModuleCommitContext,
): Promise<void> {
  const {
    draft,
    base,
    targetObjId,
    mat,
    sceneData,
    sceneBaseRevision,
    api,
    authoringHistory,
    resources,
    sessionScopeKey,
  } = ctx;

  const studyPatch: JsonObject = {};
  applyThermalOrPbcStudyPatch(draft, studyPatch);
  const tcFieldPayload = serializeCurvilinearScalarFieldToSceneField({
    mode: draft.tcMode,
    uniform: draft.tcScalar,
    expr: draft.tcExpr,
    frame: draft.tcFrame,
    unit: "K",
    preservedFunctionMeta: draft.tcFunctionMeta,
    preservedSampledField: draft.tcSampledField,
  });
  const tcChanged = !curvilinearScalarDraftEquals(
    {
      mode: draft.tcMode,
      uniform: draft.tcScalar,
      expr: draft.tcExpr,
      frame: draft.tcFrame,
      unit: "K",
      preservedFunctionMeta: draft.tcFunctionMeta,
      preservedSampledField: draft.tcSampledField,
    },
    {
      mode: base.tcMode,
      uniform: base.tcScalar,
      expr: base.tcExpr,
      frame: base.tcFrame,
      unit: "K",
      preservedFunctionMeta: base.tcFunctionMeta,
      preservedSampledField: base.tcSampledField,
    },
  );
  await runAuthoringMutationWithHistory(
    {
      api,
      authoringHistory,
      sessionScopeKey,
    },
    "Strain thermodynamics & Tc(r)",
    async ({ baseRevision }) => {
      let currentRev = baseRevision ?? sceneBaseRevision ?? 0;
      if (
        mat?.id &&
        draft.tcMode === "uniform" &&
        (draft.tcScalar !== base.tcScalar || base.tcMode !== "uniform")
      ) {
        const matResp = await api.model.patchMaterialAsset(
          mat.id,
          {
            properties: {
              ...(asJsonRecord(mat.properties) ?? {}),
              Tc: draft.tcScalar,
            },
          },
          authoringWriteOptions(currentRev, sessionScopeKey),
        );
        currentRev = acknowledgedAuthoringSceneRevision(matResp);
        publishCommittedSceneResource(
          resources,
          matResp.committed_scene,
          currentRev,
          undefined,
          true,
          sessionScopeKey,
          api.resourceCacheScope,
        );
        resources.invalidate(resolveMaterialResourceKey(mat.id), currentRev);
      }
      const mergePatch: JsonObject = { study: studyPatch };
      if (tcChanged && sceneData?.objects) {
        const nextObjects = sceneData.objects.map((obj) =>
          obj.id === targetObjId
            ? {
                ...obj,
                material_parameter_fields: upsertObjectMaterialParameterField(
                  obj.material_parameter_fields,
                  targetObjId,
                  "tc",
                  tcFieldPayload,
                ),
              }
            : obj,
        );
        mergePatch.objects = structuredClone(nextObjects) as JsonObject[];
      }
      const tx = await api.model.commitTransaction(
        {
          kind: "merge_patch",
          base_revision: currentRev,
          merge_patch: mergePatch,
        },
        sessionScopeKey ? { sessionScopeKey } : undefined,
      );
      const rev = acknowledgedAuthoringSceneRevision(tx);
      publishCommittedSceneResource(
        resources,
        tx.committed_scene,
        rev,
        undefined,
        true,
        sessionScopeKey,
        api.resourceCacheScope,
      );
      invalidateAuthoringMutationDependents(resources, "interaction", rev);
      resources.invalidate(MODEL_PHYSICS_GRAPH_PATH, rev);
      resources.invalidate(PHYSICS_GRAPH_RESOURCE_KEY, rev);
      return tx;
    },
  );
}

export async function commitObjectVdwExchangeMutation(
  ctx: ObjectPhysicsModuleCommitContext,
): Promise<void> {
  const {
    draft,
    base,
    targetObjId,
    mat,
    sceneData,
    sceneBaseRevision,
    interactionSceneRevision,
    api,
    authoringHistory,
    resources,
    sessionScopeKey,
  } = ctx;

  const exchangeParams = buildExchangeObjectParams(draft);
  const aPerpFieldPayload = draft.vdwAnisotropicExchange
    ? serializeCurvilinearScalarFieldToSceneField({
        mode: draft.aPerpMode,
        uniform: draft.aPerp,
        expr: draft.aPerpExpr,
        frame: draft.aPerpFrame,
        unit: "J/m",
        preservedFunctionMeta: draft.aPerpFunctionMeta,
        preservedSampledField: draft.aPerpSampledField,
      })
    : null;
  const aPerpFieldChanged =
    draft.vdwAnisotropicExchange !== base.vdwAnisotropicExchange ||
    !curvilinearScalarDraftEquals(
      {
        mode: draft.aPerpMode,
        uniform: draft.aPerp,
        expr: draft.aPerpExpr,
        frame: draft.aPerpFrame,
        unit: "J/m",
        preservedFunctionMeta: draft.aPerpFunctionMeta,
        preservedSampledField: draft.aPerpSampledField,
      },
      {
        mode: base.aPerpMode,
        uniform: base.aPerp,
        expr: base.aPerpExpr,
        frame: base.aPerpFrame,
        unit: "J/m",
        preservedFunctionMeta: base.aPerpFunctionMeta,
        preservedSampledField: base.aPerpSampledField,
      },
    );
  const scalarAPerpChanged =
    draft.vdwAnisotropicExchange !== base.vdwAnisotropicExchange ||
    draft.aPerpMode !== base.aPerpMode ||
    draft.aPerp !== base.aPerp;
  const shouldIncludeExchangeParams =
    draft.vdwAnisotropicExchange || scalarAPerpChanged || aPerpFieldChanged;

  await runAuthoringMutationWithHistory(
    {
      api,
      authoringHistory,
      sessionScopeKey,
    },
    "Exchange interaction",
    async ({ baseRevision }) => {
      let currentRev =
        baseRevision ?? interactionSceneRevision ?? sceneBaseRevision;
      if (mat?.id && (draft.aex !== base.aex || scalarAPerpChanged)) {
        const matOptions = authoringWriteOptions(currentRev, sessionScopeKey);
        const nextAPerpScalar =
          draft.vdwAnisotropicExchange && draft.aPerpMode === "uniform"
            ? draft.aPerp
            : null;
        const matResp = await api.model.patchMaterialAsset(
          mat.id,
          {
            properties: {
              ...(asJsonRecord(mat.properties) ?? {}),
              Aex: draft.aex,
              A_perp: nextAPerpScalar,
            },
          },
          matOptions,
        );
        currentRev = acknowledgedAuthoringSceneRevision(matResp);
        publishCommittedSceneResource(
          resources,
          matResp.committed_scene,
          currentRev,
          undefined,
          true,
          sessionScopeKey,
          api.resourceCacheScope,
        );
        resources.invalidate(resolveMaterialResourceKey(mat.id), currentRev);
        invalidateAuthoringMutationDependents(resources, "material", currentRev);
      }
      if (aPerpFieldChanged && sceneData?.objects) {
        const nextObjects = sceneData.objects.map((obj) =>
          obj.id === targetObjId
            ? {
                ...obj,
                material_parameter_fields: upsertObjectMaterialParameterField(
                  obj.material_parameter_fields,
                  targetObjId,
                  "aex_perp",
                  aPerpFieldPayload,
                ),
              }
            : obj,
        );
        const fieldTx = await api.model.commitTransaction(
          {
            kind: "merge_patch",
            base_revision: currentRev ?? 0,
            merge_patch: {
              objects: structuredClone(nextObjects) as JsonObject[],
            },
          },
          sessionScopeKey ? { sessionScopeKey } : undefined,
        );
        currentRev = acknowledgedAuthoringSceneRevision(fieldTx);
        publishCommittedSceneResource(
          resources,
          fieldTx.committed_scene,
          currentRev,
          undefined,
          true,
          sessionScopeKey,
          api.resourceCacheScope,
        );
      }
      return commitObjectExchangeMutation({
        objectId: targetObjId,
        enabled: draft.enabled,
        ...(shouldIncludeExchangeParams ? { params: exchangeParams } : {}),
        baseRevision: currentRev,
        studyRec: asJsonRecord(sceneData?.study),
        sceneObjects: sceneData?.objects,
        sceneMaterials: sceneData?.materials,
        sessionScopeKey,
        api,
        resources,
      });
    },
  );
}
