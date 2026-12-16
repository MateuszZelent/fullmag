"use client";

import { BookOpen, Magnet } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { MODEL_SCENE_PATH } from "@/kernel/api/apiPaths";
import type {
  MaterialReferenceResource,
  MaterialResource,
  SceneMaterialResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import {
  authoringWriteOptions,
  runAuthoringMutationWithHistory,
} from "@/kernel/authoring/authoringHistoryMutation";
import { invalidateAuthoringMutationDependents } from "@/kernel/authoring/authoringMutationInvalidation";
import { useKernel } from "@/kernel/KernelContext";
import { MaterialLibraryDialog } from "@/kernel/layout/MaterialLibraryDialog";
import {
  publishCommittedSceneResource,
  resolveMaterialResourceKey,
  resolveObjectInteractionResourceKey,
  useMaterialResource,
  useObjectInteractionResource,
  useSceneResource,
} from "@/kernel/resources/geometryLifecycleResources";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import { useSessionScopedResourceKey } from "@/kernel/resources/useSessionScopedResourceKey";
import type { KernelApi } from "@/kernel/types";
import {
  resolveMaterialClass,
  type MaterialCatalogSelection,
} from "@/shared/domain/material/materialLibrary";
import {
  isElasticSolidRole,
  isMagneticRole,
} from "@/shared/domain/physics/objectMagneticModel";

import type { InspectorPanelProps } from "../../../inspectorTypes";
import {
  buildObjectSelection,
  buildRootSelection,
  fallbackRevision,
  SpecInspectorHost,
} from "../../../panels/model-roots/SpecInspectorHost";
import {
  buildMaterialAssignmentPatch,
  createMaterialAssetThenAssign,
  independentMaterialAsset,
  magneticParameterMaterialResourceFromSceneResource,
  materialAssetFromLibraryEntry,
  MaterialAssignmentAfterCreateError,
  normalizeMaterialRef,
} from "../../../panels/ObjectMaterialPanelModel";
import type {
  InspectorActionContext,
  InspectorSpec,
} from "../../../template";
import {
  buildAtomicDuplicateAndUnlinkMergePatch,
  commitObjectMaterialDraft,
  type PhysicsActivationError,
} from "./materialPhysicsAutoActivation";
import { buildMaterialSpecSections } from "./materialSections";
import { validateCurvilinearVectorField } from "../curvilinearNormalField";
import {
  buildBaselineMaterialDraft,
  buildConstitutiveMergePatch,
  errorMessage,
  isRevisionConflictError,
  resolveDraftMaterialClass,
  resolveMaterialPropertiesFromDraft,
  type RevisionConflictState,
  suggestNewMaterialId,
  type UnifiedObjectMaterialDraft,
} from "./materialShared";
import {
  buildMaterialHeaderFacts,
  buildMaterialHeaderNotices,
  buildSessionMaterialOptions,
} from "./ObjectMaterialHeaderFacts";

/* ── Session-scoped History Context Hook ── */

function useMaterialHistoryContext(
  kernel: KernelApi,
  sceneData: SceneResource | null | undefined,
  sessionScopeKey: string | null,
) {
  const sessionScopeKeyRef = useRef(sessionScopeKey);
  const mountedRef = useRef(true);
  useEffect(() => {
    sessionScopeKeyRef.current = sessionScopeKey;
  }, [sessionScopeKey]);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  return useCallback(() => {
    const capturedScopeKey = sessionScopeKey;
    const historyGeneration = kernel.authoringHistory?.getGeneration?.();
    return {
      api: kernel.api,
      authoringHistory: kernel.authoringHistory,
      resourceData: sceneData ? { [MODEL_SCENE_PATH]: sceneData } : undefined,
      selection: typeof kernel.selection?.get === "function" ? kernel.selection : undefined,
      sessionScopeKey: capturedScopeKey,
      isCurrentSessionScope: () =>
        mountedRef.current &&
        sessionScopeKeyRef.current === capturedScopeKey &&
        (historyGeneration === undefined ||
          kernel.authoringHistory?.getGeneration?.() === historyGeneration),
    };
  }, [
    kernel.api,
    kernel.authoringHistory,
    kernel.selection,
    sceneData,
    sessionScopeKey,
  ]);
}

/* ── Unified ObjectMaterialInspectorPanel (`object.material`) ── */

export function ObjectMaterialInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useKernel();
  const scene = useSceneResource();
  const { sessionIdentity } = useSessionScopedResourceKey(MODEL_SCENE_PATH);
  const sessionScopeKey =
    sessionRequestScopeKey(sessionIdentity) ??
    kernel.commands?.getSessionScopeKey?.() ??
    null;
  const makeHistoryContext = useMaterialHistoryContext(
    kernel,
    scene.data,
    sessionScopeKey,
  );

  const [catalogOpen, setCatalogOpen] = useState(false);
  const [conflictState, setConflictState] = useState<RevisionConflictState | null>(null);
  const [activationErrors, setActivationErrors] = useState<readonly PhysicsActivationError[]>([]);

  const objectId =
    selection.ref?.type === "scene-object"
      ? selection.ref.objectId
      : selection.objectId ?? "";

  const sceneObj = useMemo(
    () => scene.data?.objects?.find((o) => o.id === objectId),
    [objectId, scene.data?.objects],
  );
  const activeSceneMatId = normalizeMaterialRef(sceneObj?.material_ref ?? "");
  const role = sceneObj?.role?.trim().toLowerCase() ?? "magnet";
  const isElasticSolidBody = isElasticSolidRole(role);
  const isMagneticBody = isMagneticRole(role);

  const materialResource = useMaterialResource(activeSceneMatId);
  const hasUniaxialInStack = useMemo(() => {
    const stack = sceneObj?.physics_stack;
    if (!Array.isArray(stack)) return false;
    return stack.some((entry) => {
      if (!entry || typeof entry !== "object") return false;
      return (
        String((entry as Record<string, unknown>).kind ?? "")
          .trim()
          .toLowerCase() === "uniaxial_anisotropy"
      );
    });
  }, [sceneObj?.physics_stack]);
  const uniaxialResource = useObjectInteractionResource(
    objectId || null,
    "uniaxial_anisotropy",
    { enabled: Boolean(objectId) && isMagneticBody && hasUniaxialInStack },
  );

  const resolvedMaterialResource = useMemo<MaterialResource | null>(() => {
    if (!activeSceneMatId) return null;
    const fromScene = scene.data
      ? magneticParameterMaterialResourceFromSceneResource(activeSceneMatId, scene.data)
      : null;
    if (
      materialResource.data &&
      materialResource.data.id === activeSceneMatId &&
      (materialResource.data.scene_revision >= (scene.data?.revision ?? 0) || !fromScene)
    ) {
      return materialResource.data;
    }
    return fromScene ?? materialResource.data ?? null;
  }, [activeSceneMatId, materialResource.data, scene.data]);

  const dialogModelMaterial = useMemo<SceneMaterialResource | undefined>(() => {
    if (!activeSceneMatId) return undefined;
    const rawFromScene = scene.data?.materials?.find((m) => m.id === activeSceneMatId);
    if (resolvedMaterialResource) {
      const materialClass = resolveMaterialClass(resolvedMaterialResource ?? rawFromScene);
      return {
        id: resolvedMaterialResource.id,
        ...(materialClass !== "ferromagnet" ? { material_class: materialClass } : {}),
        name: resolvedMaterialResource.name,
        properties: {
          ...(rawFromScene?.properties ?? {}),
          ...resolvedMaterialResource.properties,
        },
        references: resolvedMaterialResource.references ?? rawFromScene?.references,
        source: resolvedMaterialResource.source ?? rawFromScene?.source ?? null,
      };
    }
    return rawFromScene;
  }, [activeSceneMatId, resolvedMaterialResource, scene.data?.materials]);

  const baseline = useMemo(
    () =>
      buildBaselineMaterialDraft(
        objectId,
        selection.label ?? "Object",
        scene.data,
        resolvedMaterialResource,
        uniaxialResource.data
          ? {
              present: uniaxialResource.data.present,
              enabled: uniaxialResource.data.enabled,
              params: (uniaxialResource.data.params ?? {}) as Record<string, unknown>,
              scene_revision: uniaxialResource.data.scene_revision,
            }
          : null,
      ),
    [
      objectId,
      resolvedMaterialResource,
      scene.data,
      selection.label,
      uniaxialResource.data,
    ],
  );

  const existingMaterialIds = useMemo(
    () => new Set((scene.data?.materials ?? []).map((m) => m.id)),
    [scene.data?.materials],
  );

  const sessionMaterials = useMemo(
    () =>
      buildSessionMaterialOptions(scene.data?.materials, {
        targetRole: role,
        activeMaterialId: activeSceneMatId,
      }),
    [activeSceneMatId, role, scene.data?.materials],
  );

  const handleRefreshAndRebase = useCallback(() => {
    setConflictState(null);
    setActivationErrors([]);
    void scene.refetch?.();
    void materialResource.refetch?.();
    if (hasUniaxialInStack) {
      void uniaxialResource.refetch?.();
    }
  }, [hasUniaxialInStack, materialResource, scene, uniaxialResource]);

  const handleRetryFailedAssignment = useCallback(
    async (ctx: InspectorActionContext<UnifiedObjectMaterialDraft>) => {
      const pending = conflictState?.pendingAssignmentError;
      if (!pending || !objectId) return;
      const createdMaterialId = pending.materialId.trim();
      if (!createdMaterialId) return;
      const createdMaterialName =
        pending.created.committed_scene?.materials
          ?.find((m) => m.id === createdMaterialId)
          ?.name?.trim() || createdMaterialId;
      const historyContext = makeHistoryContext();
      try {
        const patchedScene = await runAuthoringMutationWithHistory(
          historyContext,
          `Assign material ${createdMaterialName}`,
          ({ baseRevision }) =>
            kernel.api.model.patchObject(
              objectId,
              buildMaterialAssignmentPatch(
                { materialRef: createdMaterialId },
                baseRevision ?? scene.data?.revision ?? pending.assignmentBaseRevision,
              ),
              sessionScopeKey ? { sessionScopeKey } : undefined,
            ),
        );
        const rev = fallbackRevision(patchedScene.revision);
        publishCommittedSceneResource(
          kernel.resources,
          patchedScene,
          rev,
          undefined,
          true,
          sessionScopeKey,
          kernel.api.resourceCacheScope,
        );
        invalidateAuthoringMutationDependents(kernel.resources, "material", rev);
        kernel.resources.invalidate(
          resolveMaterialResourceKey(createdMaterialId),
          rev,
        );
        setConflictState(null);
        ctx.patchDraft({
          materialId: createdMaterialId,
          newMaterialId: createdMaterialId,
          materialName: createdMaterialName,
          pendingNewMaterial: false,
        });
        ctx.notify("Material assignment completed", createdMaterialName);
      } catch (error) {
        if (isRevisionConflictError(error)) {
          setConflictState({
            message: errorMessage(error),
            conflictedRevision: scene.data?.revision ?? null,
            pendingAssignmentError: pending,
          });
          void scene.refetch?.();
        }
      }
    },
    [
      conflictState?.pendingAssignmentError,
      kernel.api.model,
      kernel.api.resourceCacheScope,
      kernel.resources,
      makeHistoryContext,
      objectId,
      scene,
      sessionScopeKey,
    ],
  );

  const handleDuplicateAndUnlink = useCallback(
    async (ctx: InspectorActionContext<UnifiedObjectMaterialDraft>) => {
      if (!objectId) return;
      const draftProperties = resolveMaterialPropertiesFromDraft(ctx.draft, baseline);
      const draftMaterialClass = resolveDraftMaterialClass(ctx.draft);
      const baseAsset = resolvedMaterialResource
        ? independentMaterialAsset(resolvedMaterialResource)
        : {
            materialId: suggestNewMaterialId(
              `mat-${objectId}`,
              existingMaterialIds,
            ),
            ...(draftMaterialClass !== "ferromagnet"
              ? { materialClass: draftMaterialClass }
              : {}),
            name: `${ctx.draft.materialName} (${ctx.draft.objectName})`,
            properties: draftProperties,
            references: [] as MaterialReferenceResource[],
            source: null,
          };
      const clonedAsset = {
        ...baseAsset,
        ...(draftMaterialClass !== "ferromagnet"
          ? { materialClass: draftMaterialClass }
          : {}),
        properties: draftProperties,
      };
      const historyContext = makeHistoryContext();
      try {
        const result = await runAuthoringMutationWithHistory(
          historyContext,
          `Duplicate & Unlink ${clonedAsset.name}`,
          async ({ baseRevision }) => {
            const initialRevision = baseRevision ?? scene.data?.revision ?? null;
            if (
              scene.data?.objects?.some((o) => o.id === objectId) &&
              typeof kernel.api.model.commitTransaction === "function"
            ) {
              const mergePatch = buildAtomicDuplicateAndUnlinkMergePatch(
                scene.data,
                objectId,
                clonedAsset,
                ctx.draft,
              );
              const tx = await kernel.api.model.commitTransaction(
                {
                  ...(initialRevision !== null
                    ? { base_revision: initialRevision }
                    : {}),
                  kind: "merge_patch",
                  merge_patch: mergePatch,
                },
                sessionScopeKey ? { sessionScopeKey } : undefined,
              );
              return {
                committed_scene: tx.committed_scene,
                scene_revision: tx.scene_revision,
              };
            }

            let latestScene: SceneResource;
            let latestRevision: number;
            const supportsAtomicAssign =
              ctx.draft.isMagneticBody || ctx.draft.isElasticSolidBody;
            if (supportsAtomicAssign && initialRevision !== null) {
              const assigned = await createMaterialAssetThenAssign(
                kernel.api,
                objectId,
                clonedAsset,
                initialRevision,
                historyContext.isCurrentSessionScope,
                sessionScopeKey,
              );
              latestScene = assigned.assigned;
              latestRevision = assigned.created.scene_revision;
            } else if (supportsAtomicAssign) {
              const created = await kernel.api.model.createMaterial(
                clonedAsset.materialId,
                clonedAsset.name,
                clonedAsset.properties,
                clonedAsset.references,
                authoringWriteOptions(initialRevision, sessionScopeKey),
                {
                  ...(clonedAsset.source ? { source: clonedAsset.source } : {}),
                  ...(clonedAsset.materialClass && clonedAsset.materialClass !== "ferromagnet"
                    ? { materialClass: clonedAsset.materialClass }
                    : {}),
                  assignToObjectId: objectId,
                },
              );
              latestScene = created.committed_scene;
              latestRevision = created.scene_revision;
            } else {
              const created = await kernel.api.model.createMaterial(
                clonedAsset.materialId,
                clonedAsset.name,
                clonedAsset.properties,
                clonedAsset.references,
                authoringWriteOptions(initialRevision, sessionScopeKey),
                clonedAsset.source ? { source: clonedAsset.source } : undefined,
              );
              publishCommittedSceneResource(
                kernel.resources,
                created.committed_scene,
                fallbackRevision(created.scene_revision),
                undefined,
                true,
                sessionScopeKey,
                kernel.api.resourceCacheScope,
              );
              try {
                const patched = await kernel.api.model.patchObject(
                  objectId,
                  buildMaterialAssignmentPatch(
                    { materialRef: clonedAsset.materialId },
                    created.scene_revision,
                  ),
                  sessionScopeKey ? { sessionScopeKey } : undefined,
                );
                latestScene = patched;
                latestRevision = patched.revision ?? created.scene_revision;
              } catch (patchErr) {
                throw new MaterialAssignmentAfterCreateError(
                  objectId,
                  clonedAsset.materialId,
                  created,
                  null,
                  patchErr,
                  sessionScopeKey,
                );
              }
            }

            if (typeof kernel.api.model.commitTransaction === "function") {
              const mergeTx = await kernel.api.model.commitTransaction(
                {
                  base_revision: latestRevision,
                  kind: "merge_patch",
                  merge_patch: buildConstitutiveMergePatch(
                    clonedAsset.materialId,
                    ctx.draft,
                  ),
                },
                sessionScopeKey ? { sessionScopeKey } : undefined,
              );
              latestScene = mergeTx.committed_scene;
              latestRevision = mergeTx.scene_revision;
            }

            return {
              committed_scene: latestScene,
              scene_revision: latestRevision,
            };
          },
        );
        const rev = result.scene_revision;
        publishCommittedSceneResource(
          kernel.resources,
          result.committed_scene,
          rev,
          undefined,
          true,
          sessionScopeKey,
          kernel.api.resourceCacheScope,
        );
        invalidateAuthoringMutationDependents(kernel.resources, "material", rev);
        kernel.resources.invalidate(
          resolveMaterialResourceKey(clonedAsset.materialId),
          rev,
        );
        if (ctx.draft.materialId) {
          kernel.resources.invalidate(
            resolveMaterialResourceKey(ctx.draft.materialId),
            rev,
          );
        }
        setConflictState(null);
        ctx.patchDraft({
          materialId: clonedAsset.materialId,
          newMaterialId: clonedAsset.materialId,
          materialName: clonedAsset.name,
          pendingNewMaterial: false,
        });
        ctx.notify("Material duplicated & unlinked", clonedAsset.name);
      } catch (error) {
        if (
          isRevisionConflictError(error) ||
          error instanceof MaterialAssignmentAfterCreateError
        ) {
          setConflictState({
            message: errorMessage(error),
            conflictedRevision: scene.data?.revision ?? null,
            pendingAssignmentError:
              error instanceof MaterialAssignmentAfterCreateError ? error : null,
          });
          void scene.refetch?.();
        }
        throw error;
      }
    },
    [
      baseline,
      existingMaterialIds,
      kernel.api,
      kernel.resources,
      makeHistoryContext,
      objectId,
      resolvedMaterialResource,
      scene,
      sessionScopeKey,
    ],
  );

  const handleUseCatalogMaterial = useCallback(
    async (catalogSelection: MaterialCatalogSelection) => {
      if (!objectId) return;
      const asset = materialAssetFromLibraryEntry(catalogSelection);
      const historyContext = makeHistoryContext();
      try {
        const result = await runAuthoringMutationWithHistory(
          historyContext,
          `Use material ${asset.name}`,
          async ({ baseRevision }) => {
            const initialRevision = baseRevision ?? scene.data?.revision ?? null;
            const supportsAtomicAssign = isMagneticBody || isElasticSolidBody;
            if (supportsAtomicAssign && initialRevision !== null) {
              const assigned = await createMaterialAssetThenAssign(
                kernel.api,
                objectId,
                asset,
                initialRevision,
                historyContext.isCurrentSessionScope,
                sessionScopeKey,
              );
              return {
                committed_scene: assigned.assigned,
                scene_revision: assigned.created.scene_revision,
              };
            }
            if (supportsAtomicAssign) {
              const created = await kernel.api.model.createMaterial(
                asset.materialId,
                asset.name,
                asset.properties,
                asset.references,
                authoringWriteOptions(initialRevision, sessionScopeKey),
                {
                  ...(asset.source ? { source: asset.source } : {}),
                  ...(asset.materialClass && asset.materialClass !== "ferromagnet"
                    ? { materialClass: asset.materialClass }
                    : {}),
                  assignToObjectId: objectId,
                },
              );
              return {
                committed_scene: created.committed_scene,
                scene_revision: created.scene_revision,
              };
            }
            const created = await kernel.api.model.createMaterial(
              asset.materialId,
              asset.name,
              asset.properties,
              asset.references,
              authoringWriteOptions(initialRevision, sessionScopeKey),
              asset.source ? { source: asset.source } : undefined,
            );
            publishCommittedSceneResource(
              kernel.resources,
              created.committed_scene,
              fallbackRevision(created.scene_revision),
              undefined,
              true,
              sessionScopeKey,
              kernel.api.resourceCacheScope,
            );
            let patched: SceneResource;
            try {
              patched = await kernel.api.model.patchObject(
                objectId,
                buildMaterialAssignmentPatch(
                  { materialRef: asset.materialId },
                  created.scene_revision,
                ),
                sessionScopeKey ? { sessionScopeKey } : undefined,
              );
            } catch (patchErr) {
              throw new MaterialAssignmentAfterCreateError(
                objectId,
                asset.materialId,
                created,
                null,
                patchErr,
                sessionScopeKey,
              );
            }
            return {
              committed_scene: patched,
              scene_revision: patched.revision ?? created.scene_revision,
            };
          },
        );
        const rev = result.scene_revision;
        publishCommittedSceneResource(
          kernel.resources,
          result.committed_scene,
          rev,
          undefined,
          true,
          sessionScopeKey,
          kernel.api.resourceCacheScope,
        );
        invalidateAuthoringMutationDependents(kernel.resources, "material", rev);
        kernel.resources.invalidate(resolveMaterialResourceKey(asset.materialId), rev);
        if (isElasticSolidBody) {
          kernel.resources.invalidate(
            resolveObjectInteractionResourceKey(objectId, "elasticity"),
            rev,
          );
        }
        if (activeSceneMatId) {
          kernel.resources.invalidate(
            resolveMaterialResourceKey(activeSceneMatId),
            rev,
          );
        }
        setConflictState(null);
      } catch (error) {
        if (
          isRevisionConflictError(error) ||
          error instanceof MaterialAssignmentAfterCreateError
        ) {
          setConflictState({
            message: errorMessage(error),
            conflictedRevision: scene.data?.revision ?? null,
            pendingAssignmentError:
              error instanceof MaterialAssignmentAfterCreateError ? error : null,
          });
          void scene.refetch?.();
        }
        throw error;
      }
    },
    [
      activeSceneMatId,
      isElasticSolidBody,
      isMagneticBody,
      kernel.api,
      kernel.resources,
      makeHistoryContext,
      objectId,
      scene,
      sessionScopeKey,
    ],
  );

  const activeSourceSnapshot = resolvedMaterialResource?.source ?? null;
  const activeReferences = useMemo(
    () => resolvedMaterialResource?.references ?? [],
    [resolvedMaterialResource?.references],
  );

  const spec = useMemo<InspectorSpec<UnifiedObjectMaterialDraft>>(
    () => ({
      id: "object.material",
      header: {
        breadcrumbs: [
          {
            id: "objects",
            label: "Objects",
            selection: buildRootSelection("objects.root", "model:objects", "Objects"),
          },
          {
            id: "object",
            label: baseline.objectName,
            selection: buildObjectSelection(objectId, "object.root", baseline.objectName),
          },
          { id: "material", label: "Material" },
        ],
        canFitView: baseline.exists,
        searchable: true,
        primaryHeaderAction: {
          label: "Full Catalog",
          icon: BookOpen,
          onRun: () => setCatalogOpen(true),
        },
      },
      identity: {
        domain: "material",
        icon: Magnet,
        title: (draft) => (draft.materialId ? draft.materialName : "Unassigned Material"),
        renameFieldKey: "materialName",
        kindLabel: "Unified constitutive material",
        entityId: baseline.materialId ?? (objectId || undefined),
        statePill: (draft) =>
          !draft.materialId && !draft.pendingNewMaterial
            ? { tone: "warn", label: "Unassigned" }
            : draft.pendingNewMaterial
              ? { tone: "info", label: "Staged New" }
              : draft.sharedWithObjects.length > 1
                ? { tone: "info", label: `Shared (${draft.sharedWithObjects.length})` }
                : { tone: "ok", label: "Assigned" },
      },
      facts: buildMaterialHeaderFacts,
      notices: (draft) =>
        buildMaterialHeaderNotices({
          draft,
          baseline,
          sceneRevision: scene.data?.revision,
          activationErrors,
          conflictState,
          onRetryFailedAssignment: handleRetryFailedAssignment,
          onRefreshAndRebase: handleRefreshAndRebase,
          onDuplicateAndUnlink: handleDuplicateAndUnlink,
        }),
      sections: buildMaterialSpecSections({
        baseline,
        sceneData: scene.data,
        sessionMaterials,
        existingMaterialIds,
        dialogModelMaterial,
        activeSourceSnapshot,
        activeReferences,
        conflictState,
        onOpenCatalog: () => setCatalogOpen(true),
        onRefreshAndRebase: () => handleRefreshAndRebase(),
        onRetryFailedAssignment: (ctx) => handleRetryFailedAssignment(ctx),
        onDuplicateAndUnlink: (ctx) => handleDuplicateAndUnlink(ctx),
      }),
      commitBar: {
        mode: "staged",
        allowCleanApply: (d, base) =>
          (!base.materialId && !d.materialId) || d.pendingNewMaterial,
        cleanMessage: () => "Material constants & anisotropy match committed SceneDocument",
        lockReason: (d) => {
          if (!d.exists) return "Select an existing scene object.";
          if (d.isMagneticBody && d.uniaxialEnabled) {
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
              "Uniaxial symmetry axis",
            );
            if (axisError) return axisError;
          }
          return null;
        },
        onApply: async (draft, prev) => {
          if (!objectId) return false;
          const historyContext = makeHistoryContext();
          const requestScopeOptions = sessionScopeKey ? { sessionScopeKey } : undefined;
          setActivationErrors([]);

          try {
            const commitResult = await runAuthoringMutationWithHistory(
              historyContext,
              !draft.materialId && !draft.pendingNewMaterial && prev.materialId
                ? `Unassign material from ${draft.objectName}`
                : `Apply material ${draft.materialName.trim() || draft.objectName}`,
              ({ baseRevision }) =>
                commitObjectMaterialDraft({
                  objectId,
                  draft,
                  prev,
                  baseRevision: baseRevision ?? null,
                  sceneData: scene.data,
                  existingMaterialIds,
                  sessionScopeKey,
                  requestScopeOptions,
                  api: kernel.api,
                  resources: kernel.resources,
                }),
            );
            setConflictState(null);
            if (commitResult.activationErrors.length > 0) {
              setActivationErrors(commitResult.activationErrors);
            }
            return true;
          } catch (error) {
            if (
              isRevisionConflictError(error) ||
              error instanceof MaterialAssignmentAfterCreateError
            ) {
              setConflictState({
                message: errorMessage(error),
                conflictedRevision: scene.data?.revision ?? null,
                pendingAssignmentError:
                  error instanceof MaterialAssignmentAfterCreateError ? error : null,
              });
              void scene.refetch?.();
            }
            throw error;
          }
        },
      },
    }),
    [
      activationErrors,
      activeReferences,
      activeSourceSnapshot,
      baseline,
      conflictState,
      dialogModelMaterial,
      existingMaterialIds,
      handleDuplicateAndUnlink,
      handleRefreshAndRebase,
      handleRetryFailedAssignment,
      kernel.api,
      kernel.resources,
      makeHistoryContext,
      objectId,
      scene,
      sessionMaterials,
      sessionScopeKey,
    ],
  );

  return (
    <SpecInspectorHost baseline={baseline} selection={selection} spec={spec}>
      <MaterialLibraryDialog
        modelMaterial={dialogModelMaterial}
        open={catalogOpen}
        targetObjectRole={sceneObj?.role}
        onOpenChange={setCatalogOpen}
        onUseMaterial={
          objectId && baseline.exists ? handleUseCatalogMaterial : undefined
        }
      />
    </SpecInspectorHost>
  );
}
