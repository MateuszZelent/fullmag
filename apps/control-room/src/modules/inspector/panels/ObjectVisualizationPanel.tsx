"use client";

import { resolveMaterialClass } from "@/shared/domain/material/materialLibrary";
import { isTransportConductorRole } from "@/shared/domain/physics/objectMagneticModel";
import { hasSessionAcDcAntennaModule } from "@/kernel/resources/sessionPhysicsModules";
import { isScalarSpatialQuantityId, resolveCanonicalQuantityId } from "@/kernel/api/quantityIds";

import { artifactFieldCatalogMatchesOwner, artifactFieldLocatorHasAcceptedGlobalSampling, type ArtifactFieldSelection, artifactCarrierPresentationKey, artifactInspectionQuantity, artifactInspectorFieldBinding } from "@/kernel/visualization/artifactFieldSelection";
import { useVisualizationFieldMeta } from "@/kernel/resources/useVisualizationFieldMeta";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { Eye, TriangleAlert } from "lucide-react";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import React, {
  useCallback,
  useEffect,
  useEffectEvent,
  useMemo,
  useReducer,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import { useKernel } from "@/kernel/KernelContext";
import {
  useAnalysisFieldOverlay,
  useRenderableAnalysisFieldOverlay,
} from "@/kernel/visualization/AnalysisFieldOverlayController";
import { ActiveAnalysisOverlayNotice } from "./ActiveAnalysisOverlayNotice";
import { VISUALIZATION_STATE_PATH } from "@/kernel/api/apiPaths";
import type { VisualizationStateResource } from "@/kernel/api/apiTypes";
import { createCommandContext } from "@/kernel/commands/commandContext";
import type { VisualizationRegistrySyncController } from "@/kernel/visualization/VisualizationRegistrySyncController";
import {
  EMPTY_VISUALIZATION_DEBUG_SNAPSHOTS,
} from "@/kernel/visualization/VisualizationDebugController";
import {
  airboxLocalVisualizationPatchFromTargetPatch,
  airboxVisualizationStatePatchFromTargetPatch,
  displayLabelForVisualizationTarget,
  hasVisualizationStatePatch,
  isFdmUniverseOutsideSupportTarget,
  mergeVisualizationStateTargetOverride,
  persistentVisualizationTargetPatch,
  resetAirboxVisualizationState,
  resolveObjectVisualizationQuantityCatalog,
  resolveTargetVisualization,
  resolveVisualizationTargetFromSelection,
  visualizationTargetCapabilities,
  visualizationStateOverrideMatchesTarget,
  visualizationTargetKey,
  type ObjectVisualizationSnapshot,
  type VisualizationGeometryScope,
  type VisualizationTargetPatch,
  type VisualizationTargetRef,
  type VisualizationTargetSettings,
  type ViewportTargetRenderingPreferences,
} from "@/kernel/visualization/ObjectVisualizationController";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import {
  resolveSessionDiscretization,
  resolveSessionTopologyDiscretization,
} from "@/kernel/resources/sessionDiscretization";
import {
  shouldLoadRuntimeMeshManifest,
  useFieldCatalogResource,
  useQuantityCatalogResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useFieldAvailabilityResource } from "@/kernel/resources/fieldAvailabilityResources";
import {
  useObjectVisualizationController,
  useObjectVisualizationSelector,
} from "@/kernel/visualization/useObjectVisualization";
import {
  useVisualizationStateResource,
} from "@/kernel/visualization/useVisualizationStateResource";
import * as geometryLifecycleResources from "@/kernel/resources/geometryLifecycleResources";

const useMeshSharedDomainManifestResource =
  geometryLifecycleResources.useMeshSharedDomainManifestResource;
const useSceneResource = geometryLifecycleResources.useSceneResource;
const useMeshRegionMembershipResource =
  geometryLifecycleResources.useMeshRegionMembershipResource ??
  (() => ({ data: null, error: null, revision: null, status: "idle" as const }));
const useDomainMetaResource =
  geometryLifecycleResources.useDomainMetaResource ??
  (() => ({ data: null, error: null, revision: null, status: "idle" as const }));
const useFdmRegionMembershipResource =
  geometryLifecycleResources.useFdmRegionMembershipResource ??
  (() => ({ data: null, error: null, revision: null, status: "idle" as const }));
const useFdmRegionMembershipBinaryResource =
  geometryLifecycleResources.useFdmRegionMembershipBinaryResource ??
  (() => ({
    availability: { reason: "loading" as const, status: "pending" as const },
    data: null,
    error: null,
    revision: null,
    status: "idle" as const,
  }));
const useFdmMultilayerLayoutResource =
  geometryLifecycleResources.useFdmMultilayerLayoutResource ??
  (() => ({ data: null, error: null, revision: null, status: "idle" as const }));
const useFdmMultilayerLayerActiveMasksResource =
  geometryLifecycleResources.useFdmMultilayerLayerActiveMasksResource ??
  (() => ({ data: null, error: null, revision: null, status: "idle" as const }));
import {
  canonicalVisualizationSceneObjectId,
  isVisualizationAirboxIdentity,
  visualizationObjectIdForMeshPartLike,
  visualizationTargetIdForSceneObject,
} from "@/kernel/selection/selectionTypes";
import { visualizationSceneObjectIds } from "@/kernel/selection/visualizationTargetResolver";
import { useLayoutSelector } from "@/kernel/layout/useLayout";
import { useViewport3DArtifactInspectionPresentation, manifestRenderableCarriers } from "@/modules/viewport-3d/public";

import type { InspectorPanelProps } from "../inspectorTypes";
import { useRegisterInspectorEditSession } from "../InspectorEditSession";
import { ViewportCameraControls } from "../visualization/ViewportCameraControls";
import { ViewportClippingControls } from "../visualization/ViewportClippingControls";
import { ScientificInspectorContext } from "../components/InspectorContextGroups";
import { FieldRow } from "../primitives/FieldRow";
import { FeedbackBanner } from "../primitives/FeedbackBanner";
import { InspectorGroup } from "../primitives/InspectorGroup";
import { EmptyState } from "@/shared/ui/EmptyState";
import {
  buildVisualizationPanelSections,
  isElasticOnlySceneDocument,
  resolveDefaultObjectVisualizationQuantityId,
  resolveObjectVisualizationMaterialScope,
  visualizationQuantityItems,
  visualizationQuantitySelectionState,
  surfaceColorSourceFieldMetaComponent,
  vectorColorModeFieldMetaComponent,
  canonicalVisualizationStateForBaseline,
  resolveVisualizationVectorBudgetRange,
  resolveVisualizationVectorSceneCap,
  visualizationOverridesForTargetReset,
  resolveVisualizationVectorCapacityForTarget,
  resolveObjectVisualizationPanelTopologyFreshness,
  resolveObjectChildRegionVisualizationTargets,
  resolveChildRegionOverrideTargetIds,
  removeOwnerChildRegionVisualizationOverrides,
  resolveRegionVisualizationCarrier,
  resolveVisualizationRenderResolution,
  restoreVisualizationAppliedBaseline,
  fdmVisualizationResourceNotice,
  fieldAvailabilityQueryForVisualizationTarget,
  isVisualizationBaselineReady,
  resolveObjectVisualizationLane,
  resolveAirboxFieldCarrierIdentity,
  resolveObjectVisualizationResourceGates,
  resolveObjectVisualizationTargetForLane,
  resolveObjectVisualizationDataState,
  resolveArtifactInspectionDataState,
  resolveTargetFieldAvailabilityMap,
  resolveTargetFieldAvailabilityFromBackend,
  targetFieldCarrierDescriptorFromDebugSnapshots,
  resolveVisualizationTargetMutationStatus,
  resolvePendingVisualizationFields,
  resolveVisualizationPanelIdentityKey,
  shouldLoadObjectVisualizationFieldCatalog,
  shouldShowPrimitiveDisplayToggle,
  queuePartVectorVisibilityPatch,
  queueTargetVectorVisibilityPatch,
  resolveObjectVisualizationPanelTarget,
  resolveSelectedTargetVectorMeshPartRows,
  resolveObjectVisualizationPanelSelectionTarget,
  visualizationOverrideStateLabel,
  type VisualizationVectorBudgetRange,
  visualizationResetActionLabel,
  parseRegionVisualizationTargetId,
  resolveSceneObjectAuthoredMagnetizationAvailable,
  resolveSceneRegionAuthoredMagnetizationAvailable,
} from "./ObjectVisualizationPanelModel";
import {
  selectObjectVisualizationManifestStatus,
  objectVisualizationManifestStatusEquals,
  selectObjectVisualizationPanelSnapshot,
  objectVisualizationPanelSnapshotEquals,
  viewportRenderingPreferencesPatch,
} from "./ObjectVisualizationHelpers";
import { ObjectVisualizationOverview } from "./ObjectVisualizationOverview";
import { PlanarVisualizationSection } from "../visualization/PlanarVisualizationSection";
import {
  VisualizationViewSwitch,
  useVisualizationViewContext,
} from "../visualization/VisualizationContextSwitch";
import { planarPresentationPatchFromThreeDimensional } from "../visualization/presentationSemantics";

interface ObjectVisualizationAppliedBaseline {
  overrides: VisualizationStateResource["overrides"];
  targets: Array<{
    preferences: ViewportTargetRenderingPreferences | null;
    settings: VisualizationTargetSettings;
    target: VisualizationTargetRef;
  }>;
}

function primitiveRecordEquals(
  previous: Record<string, unknown> | null | undefined,
  next: Record<string, unknown> | null | undefined,
): boolean {
  if (previous === next) return true;
  if (!previous || !next) return previous === next;
  const keys = new Set([...Object.keys(previous), ...Object.keys(next)]);
  for (const key of keys) {
    if (!Object.is(previous[key], next[key])) return false;
  }
  return true;
}

function objectVisualizationAppliedBaselineEquals(
  previous: ObjectVisualizationAppliedBaseline,
  next: ObjectVisualizationAppliedBaseline,
): boolean {
  if (previous.targets.length !== next.targets.length) return false;
  for (let index = 0; index < previous.targets.length; index += 1) {
    const previousTarget = previous.targets[index];
    const nextTarget = next.targets[index];
    if (!previousTarget || !nextTarget) return false;
    if (
      visualizationTargetKey(previousTarget.target) !==
      visualizationTargetKey(nextTarget.target)
    ) {
      return false;
    }
    if (
      !primitiveRecordEquals(
        previousTarget.settings as unknown as Record<string, unknown>,
        nextTarget.settings as unknown as Record<string, unknown>,
      ) ||
      !primitiveRecordEquals(
        previousTarget.preferences as unknown as Record<string, unknown> | null,
        nextTarget.preferences as unknown as Record<string, unknown> | null,
      )
    ) {
      return false;
    }
  }
  return true;
}

function visualizationMutationStatusEquals(
  previous: ReturnType<typeof resolveVisualizationTargetMutationStatus>,
  next: ReturnType<typeof resolveVisualizationTargetMutationStatus>,
): boolean {
  return (
    previous.error === next.error &&
    previous.pending === next.pending &&
    previous.retryable === next.retryable &&
    previous.state === next.state
  );
}

function useVisualizationTargetMutationStatus(
  visualizationSync: VisualizationRegistrySyncController,
  targetIds: readonly string[],
) {
  const targetIdsKey = JSON.stringify(targetIds);
  const stableTargetIds = useMemo(
    () => JSON.parse(targetIdsKey) as string[],
    [targetIdsKey],
  );
  const selectedRef = useRef<
    ReturnType<typeof resolveVisualizationTargetMutationStatus> | undefined
  >(undefined);
  const subscribe = useCallback(
    (onStoreChange: () => void) => visualizationSync.subscribe(onStoreChange),
    [visualizationSync],
  );
  const getSnapshot = useCallback(() => {
    const next = resolveVisualizationTargetMutationStatus({
      snapshot: visualizationSync.getSnapshot(),
      targetIds: stableTargetIds,
    });
    if (
      selectedRef.current &&
      visualizationMutationStatusEquals(selectedRef.current, next)
    ) {
      return selectedRef.current;
    }
    selectedRef.current = next;
    return next;
  }, [stableTargetIds, visualizationSync]);
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
import {
  VisualizationDisplayPassesSection,
  VisualizationRenderModeSection,
  VisualizationSurfaceColoringSection,
  VisualizationQuantitySection,
  VisualizationPointsSection,
  VisualizationWireframeSection,
  VisualizationVectorsSection,
  VisualizationGeometryScopeSection,
  VisualizationWireframeGeometryScopeSection,
  VisualizationOverridesSection,
  ColorField,
  VisualizationRadioGroup,
  VisualizationToggleButton,
  type IsVisualizationFieldPending,
} from "./ObjectVisualizationTargetSection";

function useObjectVisualizationPanelState(
  selection: InspectorPanelProps["selection"],
  sceneOverride?: ReturnType<typeof useSceneResource>,
  artifactInspection = false,
  artifactInspectionOwner: ArtifactFieldSelection | null = null,
  visualizationStateOverride?: ReturnType<typeof useVisualizationStateResource>,
  quantityCatalogOverride?: ReturnType<typeof useQuantityCatalogResource>,
) {
  const selectionTarget = resolveVisualizationTargetFromSelection(selection);
  const kernel = useKernel();
  const { visualizationDebug, visualizationSync } = kernel;
  const visualization = useObjectVisualizationController();
  const activeModuleTab = useLayoutSelector((layout) => layout.activeModuleTab);
  const manifestStatus = useSessionStatusSelector(
    selectObjectVisualizationManifestStatus,
    {
      enabled: Boolean(selectionTarget),
      isEqual: objectVisualizationManifestStatusEquals,
    },
  );
  const lane = resolveObjectVisualizationLane(
    resolveSessionTopologyDiscretization(manifestStatus),
  );
  const unresolvedRuntimeLaneHasPublishedFemPreview =
    resolveSessionDiscretization(manifestStatus) === null && lane === "fem";
  const fdmMultilayerLayout = useFdmMultilayerLayoutResource({
    enabled: !artifactInspection && lane === "fdm",
  });
  const fdmMultilayerActiveMasks = useFdmMultilayerLayerActiveMasksResource(
    fdmMultilayerLayout.data,
    { enabled: !artifactInspection && lane === "fdm" },
  );
  const target = resolveObjectVisualizationTargetForLane({
    artifactInspection,
    fdmNativeLayers: fdmMultilayerLayout.data?.layers,
    lane,
    selection,
    selectionTarget,
  });
  const { fdm: fdmResourcesEnabled, fem: femResourcesEnabled } =
    resolveObjectVisualizationResourceGates({ lane, target, artifactInspection });
  const fdmTarget = fdmResourcesEnabled && target !== null;
  const visualizationStateEnabled = Boolean(
    target || (selection.ref?.type === "mesh-part" && selectionTarget),
  );
  const ownVisualizationState = useVisualizationStateResource({
    enabled: visualizationStateEnabled && !visualizationStateOverride,
  });
  const visualizationState = visualizationStateOverride ?? ownVisualizationState;
  const displayVisualizationState =
    visualizationState.optimisticData ?? visualizationState.data;
  const baselineVisualizationState = canonicalVisualizationStateForBaseline(
    visualizationState.data,
    visualizationState.optimisticData,
  );
  const [feedback, setFeedback] = useState<string | null>(null);
  const [patchChildRegions, setPatchChildRegions] = useState(false);
  const [fieldCatalogRequestedTargetKey, setFieldCatalogRequestedTargetKey] =
    useState<string | null>(null);
  const ownScene = useSceneResource({ enabled: Boolean(target) && !sceneOverride });
  const scene = sceneOverride ?? ownScene;
  const fdmDomain = useDomainMetaResource({ enabled: fdmResourcesEnabled });
  const fdmMembership = useFdmRegionMembershipResource({
    enabled: fdmResourcesEnabled,
  });
  const fdmMembershipRevision = fdmMembership.data
    ? `${fdmMembership.data.mesh_revision}:${fdmMembership.data.region_membership_revision}`
    : null;
  const fdmMembershipBinary = useFdmRegionMembershipBinaryResource(null, {
    enabled: fdmResourcesEnabled,
    revision: fdmMembershipRevision,
  });
  const manifest = useMeshSharedDomainManifestResource({
    enabled:
      femResourcesEnabled &&
      (shouldLoadRuntimeMeshManifest(Boolean(target), manifestStatus) ||
        (Boolean(target) && unresolvedRuntimeLaneHasPublishedFemPreview)),
  });
  const sceneObjectIds = useMemo(
    () => visualizationSceneObjectIds(scene.data),
    [scene.data],
  );
  const selectedMeshPart = useMemo(
    () =>
      selection.ref?.type === "mesh-part"
        ? manifestRenderableCarriers(manifest.data).find(
            (part) =>
              part.id ===
              (selection.ref?.type === "mesh-part"
                ? selection.ref.carrierPartId ?? selection.ref.nodeId
                : null),
          ) ?? null
        : null,
    [manifest.data, selection.ref],
  );
  /* The target resolver returns a scoped identity object; keep this memoized
   * because downstream resource selectors use its identity as a cache key. */
  const resolvedTarget = useMemo(
    () =>
      resolveObjectVisualizationPanelSelectionTarget({
        sceneObjectIds,
        selectedMeshPart,
        selection,
        selectionTarget: target,
        visualizationState: visualizationState.data,
      }),
    [
      sceneObjectIds,
      selectedMeshPart,
      selection,
      target,
      visualizationState.data,
    ],
  );
  const airboxFieldCarrierIdentity = useMemo(() => {
    if (resolvedTarget?.kind !== "airbox") return null;
    const airboxPartIds =
      lane === "fem"
        ? manifestRenderableCarriers(manifest.data).flatMap((part) =>
            isVisualizationAirboxIdentity(part) ? [part.id] : [],
          )
        : [];
    return resolveAirboxFieldCarrierIdentity({ airboxPartIds, lane });
  }, [lane, manifest.data, resolvedTarget?.kind]);
  const targetDebugSnapshots = useSyncExternalStore(
    (onStoreChange) =>
      resolvedTarget
        ? visualizationDebug.subscribe(resolvedTarget.id, onStoreChange)
        : () => undefined,
    () =>
      resolvedTarget
        ? visualizationDebug.getSnapshots(resolvedTarget.id)
        : EMPTY_VISUALIZATION_DEBUG_SNAPSHOTS,
    () => EMPTY_VISUALIZATION_DEBUG_SNAPSHOTS,
  );
  const regionTarget = useMemo(() => {
    if (resolvedTarget?.kind !== "region") return null;
    return parseRegionVisualizationTargetId(resolvedTarget.id);
  }, [resolvedTarget]);
  const regionMembership = useMeshRegionMembershipResource(
    regionTarget?.objectId,
    regionTarget?.regionId,
    { enabled: femResourcesEnabled && Boolean(regionTarget) },
  );
  const regionMemberships = useMemo(
    () => (regionMembership.data ? [regionMembership.data] : null),
    [regionMembership.data],
  );
  const childRegionTargets = useMemo(
    () =>
      resolvedTarget?.kind === "object"
        ? resolveObjectChildRegionVisualizationTargets({
            manifestRegions: manifest.data?.regions,
            objectId: selection.objectId,
            scene: scene.data,
          })
        : [],
    [manifest.data?.regions, resolvedTarget?.kind, scene.data, selection.objectId],
  );
  const visualizationTargets = useMemo(() => {
    const targets: VisualizationTargetRef[] = [];
    if (resolvedTarget) {
      targets.push(resolvedTarget);
      if (resolvedTarget.kind === "region" && selection.objectId) {
        targets.push({
          id: visualizationTargetIdForSceneObject(selection.objectId),
          kind: "object",
          label: selection.label,
        });
      }
    }

    if (resolvedTarget?.kind === "object") {
      targets.push(...childRegionTargets);
    }

    return targets;
  }, [
    childRegionTargets,
    selection.label,
    selection.objectId,
    resolvedTarget,
  ]);
  const selectPanelSnapshot = useCallback(
    (snapshot: ObjectVisualizationSnapshot) =>
      selectObjectVisualizationPanelSnapshot(snapshot, visualizationTargets),
    [visualizationTargets],
  );
  const snapshot = useObjectVisualizationSelector(selectPanelSnapshot, {
    isEqual: objectVisualizationPanelSnapshotEquals,
  });
  const contextObjectId = resolvedTarget?.kind === "object"
    ? resolvedTarget.id.slice("object:".length)
    : resolvedTarget?.kind === "region"
      ? parseRegionVisualizationTargetId(resolvedTarget.id)?.objectId ?? null
      : selection.ref?.type === "scene-object"
        ? selection.ref.objectId
        : selection.objectId ?? (selectedMeshPart ? visualizationObjectIdForMeshPartLike(selectedMeshPart) : null);
  const contextObject = scene.data?.objects?.find((object) => contextObjectId != null &&
    canonicalVisualizationSceneObjectId(object.id) === canonicalVisualizationSceneObjectId(contextObjectId)) ?? null;
  const hasObjectContext = Boolean(resolvedTarget && (
    resolvedTarget.kind === "object" || resolvedTarget.kind === "region" ||
      resolvedTarget.kind === "part" && Boolean(contextObjectId)
  ));
  const contextMaterialClass = useMemo(() => {
    const matRef = contextObject?.material_ref?.trim() ?? "";
    if (!matRef) return null;
    const mat = scene.data?.materials?.find((entry) => entry.id === matRef);
    return mat ? resolveMaterialClass(mat) : null;
  }, [contextObject?.material_ref, scene.data?.materials]);
  const elasticOnlyScene = useMemo(
    () => isElasticOnlySceneDocument(scene.data),
    [scene.data],
  );
  const materialScope = useMemo(
    () =>
      hasObjectContext
        ? resolveObjectVisualizationMaterialScope({ object: contextObject, scene: scene.data })
        : elasticOnlyScene
          ? "elastic_solid"
          : null,
    [contextObject, elasticOnlyScene, hasObjectContext, scene.data],
  );
  const hasElasticityModule = useMemo(
    () =>
      Boolean(
        contextObject &&
          (scene.data?.elasticity_modules ?? []).some(
            (mod) => (mod as { object_id?: unknown })?.object_id === contextObject.id,
          ),
      ),
    [contextObject, scene.data?.elasticity_modules],
  );
  const hasMagnetoelasticModule = useMemo(
    () =>
      Boolean(
        contextObject &&
          (scene.data?.magnetoelastic_modules ?? []).some(
            (mod) => (mod as { object_id?: unknown })?.object_id === contextObject.id,
          ),
      ),
    [contextObject, scene.data?.magnetoelastic_modules],
  );
  const ownQuantityCatalog = useQuantityCatalogResource({
    stageId: artifactInspection ? artifactInspectionOwner?.runtimeStageId ?? "" : undefined,
    runId: artifactInspectionOwner?.runId,
    enabled: !quantityCatalogOverride && (artifactInspection ? Boolean(artifactInspectionOwner) : Boolean(resolvedTarget)),
  });
  const rawQuantityCatalog = quantityCatalogOverride ?? ownQuantityCatalog;
  const quantityCatalog = useMemo(() => {
    const data = hasObjectContext
      ? resolveObjectVisualizationQuantityCatalog(rawQuantityCatalog.data, contextObject, {
          materialClass: contextMaterialClass,
          hasElasticityModule,
          hasMagnetoelasticModule,
          elasticOnlyScene,
        })
      : rawQuantityCatalog.data;
    return {
      ...rawQuantityCatalog,
      data: artifactInspection && data
        ? { ...data, quantities: data.quantities.filter((entry) => artifactInspectionQuantity(data, entry.id) && (resolvedTarget?.kind !== "airbox" || entry.id === "H_ant")) }
        : data,
    };
  }, [
    artifactInspection,
    contextMaterialClass,
    contextObject,
    elasticOnlyScene,
    hasElasticityModule,
    hasMagnetoelasticModule,
    hasObjectContext,
    rawQuantityCatalog,
    resolvedTarget?.kind,
  ]);
  const objectContext = hasObjectContext ? {
    object: contextObject,
    // Resource keys already isolate session/run/stage; keep the last-good selection during refresh.
    quantityCatalog: quantityCatalog.data,
    materialClass: contextMaterialClass,
    hasElasticityModule,
    hasMagnetoelasticModule,
    elasticOnlyScene,
  } : undefined;
  const inheritedSettings =
    resolvedTarget?.kind === "region" && selection.objectId
      ? resolveTargetVisualization({
          objectContext,
          snapshot,
          target: {
            id: visualizationTargetIdForSceneObject(selection.objectId),
            kind: "object",
            label: selection.label,
          },
          visualizationState: displayVisualizationState,
        }).settings
      : undefined;
  const targetVisualization = resolvedTarget
    ? resolveTargetVisualization({
        inheritedSettings,
        objectContext,
        snapshot,
        target: resolvedTarget,
        visualizationState: displayVisualizationState,
      })
    : null;
  const settings = targetVisualization?.settings ?? null;
  const effectiveSettings = targetVisualization?.effectiveSettings ?? null;
  const hasTargetOverride = Boolean(targetVisualization?.override);
  const appliedBaselineTargets = resolvedTarget
    ? [resolvedTarget, ...childRegionTargets]
    : [];
  const canonicalPanelSnapshot: ObjectVisualizationSnapshot = {
    ...snapshot,
    pendingOverrides: {},
  };
  const appliedBaseline: ObjectVisualizationAppliedBaseline = {
    overrides: (baselineVisualizationState?.overrides ?? []).filter((entry) =>
      appliedBaselineTargets.some((baselineTarget) =>
        visualizationStateOverrideMatchesTarget(entry, baselineTarget),
      ),
    ),
    targets: appliedBaselineTargets.map((baselineTarget) => {
      const baselineSettings = resolveTargetVisualization({
          objectContext,
          snapshot: canonicalPanelSnapshot,
          target: baselineTarget,
          visualizationState: baselineVisualizationState,
        }).settings;
      return {
        preferences:
          snapshot.viewportPreferences?.[
            visualizationTargetKey(baselineTarget)
          ] ?? null,
        settings: baselineSettings,
        target: baselineTarget,
      };
    }),
  };
  const visualizationBaselineReady = isVisualizationBaselineReady({
    target: resolvedTarget,
    visualizationState: visualizationState.data,
    visualizationStateEnabled,
  });
  const childRegionOverrideCount = resolveChildRegionOverrideTargetIds({
    backendOverrides: displayVisualizationState?.overrides ?? [],
    childTargets: childRegionTargets,
    objectId: selection.objectId ?? "",
    snapshot,
  }).size;
  const panelSettings = settings;
  const targetKey = resolvedTarget
    ? visualizationTargetKey(resolvedTarget)
    : null;
  const childRegionTargetIds = childRegionTargets.map((childTarget) =>
    visualizationTargetKey(childTarget),
  );
  const mutationTargetIds = targetKey
    ? [
        targetKey,
        ...(patchChildRegions ? childRegionTargetIds : []),
      ]
    : [];
  const childRegionMutationStatus = useVisualizationTargetMutationStatus(
    visualizationSync,
    childRegionTargetIds,
  );
  const targetMutationStatus = useVisualizationTargetMutationStatus(
    visualizationSync,
    mutationTargetIds,
  );
  const mutationStatus = useVisualizationTargetMutationStatus(
    visualizationSync,
    [targetKey ?? "", ...childRegionTargetIds],
  );
  const pending = Boolean(
    targetMutationStatus.pending ||
      mutationTargetIds.some((mutationTargetId) =>
        Boolean(snapshot.pendingOverrides?.[mutationTargetId]),
      ),
  );
  const pendingFields = resolvePendingVisualizationFields({
    snapshot,
    targetIds: mutationTargetIds,
  });
  const childRegionPending = Boolean(
    childRegionMutationStatus.pending ||
      childRegionTargetIds.some((mutationTargetId) =>
        Boolean(snapshot.pendingOverrides?.[mutationTargetId]),
      ),
  );
  const fieldCatalogRequested =
    targetKey !== null && fieldCatalogRequestedTargetKey === targetKey;
  const fieldCatalogEnabled = artifactInspection ? Boolean(artifactInspectionOwner) :
    fdmTarget ||
    target?.kind === "airbox" ||
    shouldLoadObjectVisualizationFieldCatalog({
      requested: fieldCatalogRequested,
      surfaceColorSource: settings?.surfaceColorSource,
      targetActive: Boolean(resolvedTarget),
      vectorsVisible: Boolean(settings?.vectorsVisible),
    });
  const rawFieldCatalog = useFieldCatalogResource({
    stageId: artifactInspection ? artifactInspectionOwner?.runtimeStageId ?? "" : undefined,
    runId: artifactInspectionOwner?.runId,
    enabled: fieldCatalogEnabled,
  });

  const catalogOwnerReady = !artifactInspection || artifactFieldCatalogMatchesOwner(rawFieldCatalog.data, artifactInspectionOwner);
  const catalogOwnerError = artifactInspection && Boolean(artifactInspectionOwner) && rawFieldCatalog.status === "ready" && !catalogOwnerReady;
  const fieldCatalog = useMemo(() => !rawFieldCatalog.data ? rawFieldCatalog : ({
    ...rawFieldCatalog,
    data: {
      ...rawFieldCatalog.data,
      quantities: rawFieldCatalog.data.quantities.filter((entry) =>
        (!hasObjectContext || Boolean(quantityCatalog.data?.quantities.some((quantity) =>
          resolveCanonicalQuantityId(quantity.id) === resolveCanonicalQuantityId(entry.quantity_id),
        ))) && (!artifactInspection || catalogOwnerReady && artifactInspectionQuantity(quantityCatalog.data, entry.quantity_id) &&
          (resolvedTarget?.kind !== "airbox" || entry.quantity_id === "H_ant" && artifactFieldLocatorHasAcceptedGlobalSampling(entry.artifact_field_locator))),
      ),
    },
  }), [artifactInspection, resolvedTarget?.kind, catalogOwnerReady, hasObjectContext, quantityCatalog.data, rawFieldCatalog]);
  const requiresFieldData = Boolean(
    resolvedTarget &&
      settings?.activeQuantityId &&
      visualizationTargetCapabilities(resolvedTarget).supportsFieldData &&
      (settings.vectorsVisible ||
        (settings.shaderVisible && settings.surfaceColorSource !== "solid")),
  );
  const artifactSelection = useObjectVisualizationSelector(snapshot => snapshot.artifactFieldSelection ?? null);
  const artifactSession = useSessionResourceIdentity();
  const fieldAvailabilityQuery = useMemo(
    () =>
      fieldAvailabilityQueryForVisualizationTarget(
        resolvedTarget,
        airboxFieldCarrierIdentity,
      ),
    [airboxFieldCarrierIdentity, resolvedTarget],
  );
  const artifactFieldBinding = artifactInspectorFieldBinding({
    catalog: rawQuantityCatalog.data,
    inspectionOnly: artifactInspection,
    catalogReady: catalogOwnerReady && rawQuantityCatalog.status === "ready" && !rawQuantityCatalog.refreshError,
    quantityId: settings?.activeQuantityId ?? "",
    selection: artifactSelection,
    sessionIdentity: artifactSession,
    presentationTarget: artifactInspection ? resolvedTarget : null,
    targetScope: artifactInspection && resolvedTarget?.kind === "airbox" ? { scopeKind: "full", scopeId: null } : artifactInspection && artifactSelection && artifactSelection.sourceObjectId === fieldAvailabilityQuery.scope_id
      ? { scopeKind: artifactSelection.carrierScopeKind ?? "", scopeId: artifactSelection.carrierScopeId ?? null }
      : fieldAvailabilityQuery ? { scopeKind: fieldAvailabilityQuery.scope_kind ?? "full", scopeId: fieldAvailabilityQuery.scope_id ?? null } : null,
  });
  const artifactPresentationKey = artifactInspection ? artifactCarrierPresentationKey(artifactFieldBinding.expectedOwner, artifactFieldBinding.query, resolvedTarget) : null;
  const artifactPresentation = useViewport3DArtifactInspectionPresentation(artifactPresentationKey);
  const surfaceMetadataComponent = settings ? surfaceColorSourceFieldMetaComponent(settings.surfaceColorSource, settings.activeQuantityId) : undefined;
  const vectorMetadataComponent = settings ? vectorColorModeFieldMetaComponent(settings.vectorColorMode, settings.activeQuantityId) : undefined;
  const shareArtifactMetadata = artifactInspection && surfaceMetadataComponent !== undefined && surfaceMetadataComponent === vectorMetadataComponent;
  const sharedMetadataResource = useVisualizationFieldMeta({ binding: artifactFieldBinding,
    enabled: shareArtifactMetadata && Boolean(artifactFieldBinding.query) && fieldCatalog.status === "ready" && !fieldCatalog.refreshError,
    quantityId: settings?.activeQuantityId ?? "", component: surfaceMetadataComponent ?? null });
  const sharedArtifactFieldMeta = shareArtifactMetadata ? sharedMetadataResource : null;
  const artifactQuantity = artifactFieldBinding.historical;
  const artifactOwnerReady = Boolean(artifactFieldBinding.query);
  const airboxFieldCarrierReady =
    artifactInspection || resolvedTarget?.kind !== "airbox" || airboxFieldCarrierIdentity !== null;
  const fieldAvailability = useFieldAvailabilityResource({
    ...(artifactQuantity ? artifactFieldBinding.query : fieldAvailabilityQuery),
    enabled: Boolean(
      resolvedTarget && requiresFieldData && airboxFieldCarrierReady && (!artifactInspection || artifactQuantity) && (!artifactQuantity || artifactOwnerReady),
    ),
    quantityId: settings?.activeQuantityId ?? "H_demag",
  });
  const fieldAvailabilityEnabled = Boolean(
    resolvedTarget && requiresFieldData && airboxFieldCarrierReady && (!artifactInspection || artifactQuantity) && (!artifactQuantity || artifactOwnerReady),
  );
  const targetFieldCarrier =
    resolvedTarget && settings
      ? targetFieldCarrierDescriptorFromDebugSnapshots({
          pass: settings.vectorsVisible ? "vector" : "surface",
          quantityId: settings.activeQuantityId,
          snapshots: targetDebugSnapshots,
          target: resolvedTarget,
        })
      : null;
  const ordinaryDataState = resolveObjectVisualizationDataState({
    backendAvailability: fieldAvailability.data,
    backendAvailabilityStatus: fieldAvailabilityEnabled
      ? fieldAvailability.status
      : undefined,
    carrier: targetFieldCarrier,
    fieldCatalog: fieldCatalog.data,
    fieldCatalogRequested: Boolean(fieldCatalogEnabled),
    fieldCatalogStatus: fieldCatalog.status,
    quantityId: settings?.activeQuantityId ?? "",
    requiresFieldData,
    target: resolvedTarget,
  });
  const dataState = artifactInspection ? resolveArtifactInspectionDataState({
    executionSelected: Boolean(artifactInspectionOwner),
    catalogReady: catalogOwnerReady && rawQuantityCatalog.status === "ready" && rawFieldCatalog.status === "ready",
    catalogError: catalogOwnerError || Boolean(rawQuantityCatalog.error || rawQuantityCatalog.refreshError || rawFieldCatalog.error || rawFieldCatalog.refreshError),
    quantityAvailable: artifactInspectionQuantity(quantityCatalog.data, settings?.activeQuantityId ?? "") &&
      Boolean(fieldCatalog.data?.quantities.some(entry => entry.quantity_id === settings?.activeQuantityId)),
    ownerReady: Boolean(artifactInspectionOwner), presentationReady: Boolean(artifactPresentation),
  }) : ordinaryDataState;
  const targetFieldAvailability = resolvedTarget
    ? (() => {
        const availability = new Map(
          resolveTargetFieldAvailabilityMap({
            carrier: targetFieldCarrier,
            fieldCatalog: fieldCatalog.data,
            quantityIds: fieldCatalog.data?.quantities.map(
              (quantity) => quantity.quantity_id,
            ),
            target: resolvedTarget,
          }),
        );
        const backendAvailability = fieldAvailability.data;
        if (backendAvailability?.target_id === resolvedTarget.id) {
          const targetAvailability = resolveTargetFieldAvailabilityFromBackend(
            backendAvailability,
            resolvedTarget,
          );
          availability.set(targetAvailability.quantityId, targetAvailability);
        }
        return availability;
      })()
    : new Map();
  const topologyFreshness = resolvedTarget && !artifactInspection
    ? resolveObjectVisualizationPanelTopologyFreshness({
        manifest: manifest.data,
        scene: scene.data,
        targetObjectId:
          resolvedTarget.kind === "object"
            ? resolvedTarget.id
            : selection.objectId,
        targetKind: resolvedTarget.kind,
      })
    : null;
  const staleAirboxPreview = !artifactInspection && lane === "fem" &&
    resolvedTarget?.kind === "airbox" &&
    topologyFreshness === "stale" &&
    manifest.status === "ready" &&
    airboxFieldCarrierIdentity !== null;
  const renderResolution = settings && effectiveSettings
    ? resolveVisualizationRenderResolution({
        effectiveSettings,
        settings,
        staleAirboxPreview,
        topologyFreshness,
      })
    : null;
  const sections = settings && effectiveSettings
    ? buildVisualizationPanelSections({
    artifactInspection,
        lane,
        effectiveSettings: renderResolution?.finalSettings ?? effectiveSettings,
        settings,
        target: resolvedTarget ?? undefined,
      })
    : [];
  const passControlsDisabled =
    !settings?.visible ||
    Boolean(renderResolution?.degradedReasons.length);
  const primitiveDisplayToggleVisible = resolvedTarget && !artifactInspection
    ? shouldShowPrimitiveDisplayToggle(
        activeModuleTab,
        resolvedTarget.kind,
        topologyFreshness,
      )
    : false;
  const revision = targetVisualization?.revision ?? snapshot.version;
  const visualizationResourceRevision = visualizationState.data?.revision ?? null;

  async function patch(patchValue: VisualizationTargetPatch): Promise<void> {
    if (!resolvedTarget) return;
    const patchTargets =
      resolvedTarget.kind === "object" && patchChildRegions && childRegionTargets.length > 0
        ? [resolvedTarget, ...childRegionTargets]
        : [resolvedTarget];
    if (resolvedTarget.kind === "airbox") {
      const localPatch =
        airboxLocalVisualizationPatchFromTargetPatch(patchValue);
      const statePatch = airboxVisualizationStatePatchFromTargetPatch(
        patchValue,
        displayVisualizationState?.overrides,
      );
      if (Object.keys(localPatch).length > 0) {
        visualization.patchViewportPreferences(resolvedTarget, localPatch);
      }
      if (!hasVisualizationStatePatch(statePatch)) {
        setFeedback(null);
        return;
      }

      const receipt = visualizationSync.queuePatch(
        statePatch,
        [targetKey ?? visualizationTargetKey(resolvedTarget)],
      );
      visualization.patchTargetPending(
        resolvedTarget,
        persistentVisualizationTargetPatch(patchValue),
        visualizationState.rawData?.revision ?? visualizationState.data?.revision ?? 0,
        receipt.transactionId,
      );
      setFeedback(null);
      return;
    }

    const remotePatch = persistentVisualizationTargetPatch(patchValue);
    const viewportPreferencesPatch = viewportRenderingPreferencesPatch(patchValue);
    if (Object.keys(viewportPreferencesPatch).length > 0) {
      for (const patchTarget of patchTargets) {
        visualization.patchViewportPreferences(patchTarget, viewportPreferencesPatch);
      }
    }
    if (Object.keys(remotePatch).length > 0) {
      let overrides = displayVisualizationState?.overrides ?? [];
      for (const patchTarget of patchTargets) {
        overrides = mergeVisualizationStateTargetOverride(
          overrides,
          patchTarget,
          remotePatch,
        );
      }
      const receipt = visualizationSync.queuePatch(
        {
          overrides,
        },
        patchTargets.map((patchTarget) => visualizationTargetKey(patchTarget)),
      );
      // Keep the remote patch locally only until a newer visualization-state
      // revision acknowledges the queued backend transaction.
      for (const patchTarget of patchTargets) {
        visualization.patchTargetPending(
          patchTarget,
          remotePatch,
          visualizationState.rawData?.revision ?? visualizationState.data?.revision ?? 0,
          receipt.transactionId,
        );
      }
    }
    setFeedback(null);
  }

  async function resetTarget(): Promise<void> {
    if (!resolvedTarget) return;
    if (resolvedTarget.kind === "airbox") {
      visualizationSync.queuePatch(
        resetAirboxVisualizationState(displayVisualizationState ?? { overrides: [] }),
        [visualizationTargetKey(resolvedTarget)],
      );
      visualization.clearTarget(resolvedTarget);
      setFeedback(null);
      return;
    }

    if (!displayVisualizationState) {
      setFeedback("Visualization state is still loading.");
      return;
    }

    visualizationSync.queuePatch(
      {
        overrides: visualizationOverridesForTargetReset(
          displayVisualizationState ?? { overrides: [] },
          resolvedTarget,
        ),
      },
      [visualizationTargetKey(resolvedTarget)],
    );
    visualization.clearTarget(resolvedTarget);
    setFeedback(null);
  }

  async function resetChildRegionTargets(): Promise<void> {
    if (childRegionOverrideCount === 0) return;
    if (!displayVisualizationState) {
      setFeedback("Visualization state is still loading.");
      return;
    }

    visualizationSync.queuePatch(
      {
        overrides: removeOwnerChildRegionVisualizationOverrides({
          objectId: selection.objectId ?? "",
          overrides: displayVisualizationState?.overrides ?? [],
        }),
      },
      childRegionTargets.map((childTarget) => visualizationTargetKey(childTarget)),
    );
    for (const childTarget of childRegionTargets) {
      visualization.clearTarget(childTarget);
    }
    setFeedback(null);
  }

  async function restoreAppliedBaseline(
    baseline: ObjectVisualizationAppliedBaseline,
  ): Promise<void> {
    restoreVisualizationAppliedBaseline({
      baseline,
      currentOverrides: displayVisualizationState?.overrides ?? [],
      queuePatch: (statePatch, targetIds) =>
        visualizationSync.queuePatch(statePatch, targetIds),
      visualization,
    });
    setFeedback(null);
  }

  async function retryRejectedMutation(): Promise<void> {
    if (!mutationStatus.retryable) return;
    await visualizationSync.retryRejectedMutation();
    setFeedback(null);
  }

  function sectionDisabled(
    id: ReturnType<typeof buildVisualizationPanelSections>[number]["id"],
  ): boolean {
    return sections.find((section) => section.id === id)?.disabled ?? true;
  }

  function patchColor(
    field: "pointColor" | "shaderMonoColor" | "vectorMonoColor" | "wireframeColor",
    value: string,
  ) {
    if (field === "pointColor") {
      void patch({ pointColor: value });
      return;
    }
    if (field === "shaderMonoColor") {
      void executeColorCommand("visualization.target.set-shader-mono-color", value);
      return;
    }
    if (field === "vectorMonoColor") {
      void patch({ vectorMonoColor: value });
      return;
    }
    void executeColorCommand("visualization.target.set-wireframe-color", value);
  }

  async function executeColorCommand(
    commandId:
      | "visualization.target.set-shader-mono-color"
      | "visualization.target.set-wireframe-color",
    value: string,
  ): Promise<void> {
    if (!resolvedTarget) return;
    const result = await kernel.commands.execute(
      commandId,
      createCommandContext("inspector", kernel, {
        resourceData: displayVisualizationState
          ? { [VISUALIZATION_STATE_PATH]: displayVisualizationState }
          : undefined,
        sourceDetail: "ObjectVisualizationPanel",
        visualizationTarget: resolvedTarget,
      }),
      value,
    );
    setFeedback(result.status === "failed" ? result.message ?? "Color update failed." : null);
  }

  function patchNumber(
    field:
      | "vectorAlphaPercent"
      | "vectorBudget"
      | "vectorLengthScale"
      | "vectorSurfaceOffsetScale"
      | "vectorThickness"
      | "wireframeOpacityPercent",
    value: number,
  ) {
    if (field === "vectorAlphaPercent") {
      void patch({ vectorAlphaPercent: value });
      return;
    }
    if (field === "vectorBudget") {
      void patch({ vectorBudget: value });
      return;
    }
    if (field === "vectorLengthScale") {
      void patch({ vectorLengthScale: value });
      return;
    }
    if (field === "vectorSurfaceOffsetScale") {
      void patch({ vectorSurfaceOffsetScale: value });
      return;
    }
    if (field === "vectorThickness") {
      void patch({ vectorThickness: value });
      return;
    }
    void patch({ wireframeOpacityPercent: value });
  }

  // Build arrow visibility rows from carriers of the selected visualization target.
  const vectorMeshParts = (() => {
    if (!resolvedTarget) return undefined;
    const scopedPartRows = resolveSelectedTargetVectorMeshPartRows({
      manifestRegions: manifest.data?.regions,
      meshParts: manifest.data?.mesh_parts,
      sceneObjectIds,
      target: resolvedTarget,
      visualizationState: displayVisualizationState,
    });
    if (scopedPartRows.length <= 1) return undefined;
    const rawMeshParts = manifest.data?.mesh_parts ?? [];
    return scopedPartRows.map((part) => {
      const matchedPart = rawMeshParts.find((candidate) => candidate.id === part.id);
      const partTarget = matchedPart
        ? resolveObjectVisualizationPanelTarget({
            part: matchedPart,
            sceneObjectIds,
            visualizationState: displayVisualizationState,
          })
        : null;
      const partSettings = partTarget
        ? resolveTargetVisualization({
            inheritedSettings: settings ?? undefined,
            objectContext,
            snapshot,
            target: partTarget,
            visualizationState: displayVisualizationState,
          }).settings
        : null;
      return {
        ...part,
        vectorsVisible:
          partSettings?.vectorsVisible ?? settings?.vectorsVisible ?? false,
      };
    });
  })();

  const displaySettings =
    renderResolution?.finalSettings ?? effectiveSettings ?? panelSettings;
  const renderWarning = renderResolution?.degradedReasons[0]?.message ?? null;
  const fdmNotice = fdmTarget
    ? fdmVisualizationResourceNotice({
        domain: fdmDomain.data,
        domainError: fdmDomain.error,
        domainStatus: fdmDomain.status,
        membership: fdmMembership.data,
        membershipError: fdmMembership.error,
        membershipStatus: fdmMembership.status,
        membershipBinaryReason:
          "reason" in fdmMembershipBinary.availability
            ? fdmMembershipBinary.availability.reason
            : null,
        membershipBinaryStatus: fdmMembershipBinary.availability.status,
      })
    : null;
  const regionCarrier = resolveRegionVisualizationCarrier({
    manifestRegions: fdmTarget ? null : manifest.data?.regions,
    memberships: fdmTarget ? null : regionMemberships,
    target: fdmTarget ? null : resolvedTarget,
  });
  const nativeLayer =
    resolvedTarget?.kind === "fdm-native-layer"
      ? fdmMultilayerLayout.data?.layers.find(
          (layer) =>
            resolvedTarget.id ===
            `fdm-native-layer:${encodeURIComponent(layer.layer_id)}`,
        )
      : resolvedTarget?.kind === "object"
        ? fdmMultilayerLayout.data?.layers.find((layer) => {
            const rawObjectId = resolvedTarget.id.startsWith("object:")
              ? resolvedTarget.id.slice("object:".length)
              : resolvedTarget.id;
            return (
              layer.object_id === rawObjectId ||
              canonicalVisualizationSceneObjectId(layer.object_id) ===
                canonicalVisualizationSceneObjectId(rawObjectId)
            );
          })
        : null;
  const nativeLayerCapacity = nativeLayer
    ? {
        activeCellCount: nativeLayer.active_cell_count,
        carrierId: `fdm-native-layer:${encodeURIComponent(nativeLayer.layer_id)}`,
        domainGenerationId:
          nativeLayer.region_membership_generation_id ??
          fdmMultilayerLayout.data?.domain_generation_id ??
          null,
        gridFingerprint: nativeLayer.native_grid_fingerprint ?? null,
        inactiveCellCount: nativeLayer.inactive_cell_count,
        revision:
          nativeLayer.region_membership_revision ??
          fdmMultilayerLayout.data?.layout_revision ??
          null,
        shape: [
          nativeLayer.native_grid[0] ?? 0,
          nativeLayer.native_grid[1] ?? 0,
          nativeLayer.native_grid[2] ?? 0,
        ] as const,
      }
    : null;
  const multilayerAirboxCapacity =
    resolvedTarget?.kind === "airbox" &&
    fdmMultilayerLayout.data?.available &&
    fdmMultilayerLayout.data.airbox?.carrier_available &&
    fdmMultilayerLayout.data.airbox.cells
      ? {
          carrierFingerprint:
            fdmMultilayerLayout.data.airbox.carrier_fingerprint ?? null,
          cellCount:
            fdmMultilayerLayout.data.airbox.cells.reduce(
              (total, value) => total * value,
              1,
            ),
          carrierId: `fdm-multilayer-airbox:${fdmMultilayerLayout.data.airbox.carrier_fingerprint ?? fdmMultilayerLayout.data.layout_fingerprint ?? "unknown"}`,
          domainGenerationId:
            fdmMultilayerLayout.data.domain_generation_id ?? null,
          revision: fdmMultilayerLayout.data.airbox.carrier_revision ?? null,
          shape: [
            fdmMultilayerLayout.data.airbox.cells[0] ?? 0,
            fdmMultilayerLayout.data.airbox.cells[1] ?? 0,
            fdmMultilayerLayout.data.airbox.cells[2] ?? 0,
          ] as const,
        }
      : null;
  const vectorCapacity = artifactInspection ? artifactPresentation?.capacity ?? null : resolveVisualizationVectorCapacityForTarget({
    domain: fdmTarget ? fdmDomain.data : null,
    fdmMembership: fdmTarget ? fdmMembership.data : null,
    fdmNativeActiveMask: nativeLayer
      ? fdmMultilayerActiveMasks.data?.masks.get(nativeLayer.layer_id)
          ?.activeMask ?? null
      : null,
    fdmNativeLayer: nativeLayerCapacity,
    fdmRealizedMembership: fdmTarget
      ? fdmMembershipBinary.data ?? null
      : null,
    femManifest: fdmTarget ? null : manifest.data,
    multilayerAirbox: multilayerAirboxCapacity,
    target: resolvedTarget,
  });
  const vectorSceneCap = resolveVisualizationVectorSceneCap(
    displayVisualizationState,
  );
  const vectorBudgetRanges = {
    full: resolveVisualizationVectorBudgetRange({
      capacity: vectorCapacity,
      geometryScope: "full",
      manifestRegions: fdmTarget ? null : manifest.data?.regions,
      memberships: fdmTarget ? null : regionMemberships,
      meshParts: fdmTarget ? null : manifest.data?.mesh_parts,
      sceneCap: vectorSceneCap,
      target: resolvedTarget,
    }),
    surface: resolveVisualizationVectorBudgetRange({
      capacity: vectorCapacity,
      geometryScope: "surface",
      manifestRegions: fdmTarget ? null : manifest.data?.regions,
      memberships: fdmTarget ? null : regionMemberships,
      meshParts: fdmTarget ? null : manifest.data?.mesh_parts,
      sceneCap: vectorSceneCap,
      target: resolvedTarget,
    }),
  } satisfies Record<
    VisualizationGeometryScope,
    VisualizationVectorBudgetRange
  >;
  const vectorBudgetRange =
    vectorBudgetRanges[settings?.geometryScope ?? "full"];
  const vectorTopologyHash =
    vectorCapacity?.topologyHash ??
    (fdmTarget
      ? fdmMembership.data?.grid_fingerprint ?? null
      : manifest.data?.topology_fingerprint ?? null);
  function onTogglePartVectors(partId: string, visible: boolean) {
    if (!resolvedTarget || !displayVisualizationState) return;
    const matchedPart = manifest.data?.mesh_parts?.find(
      (candidate) => candidate.id === partId,
    );
    if (matchedPart) {
      queuePartVectorVisibilityPatch({
        controller: visualization,
        part: matchedPart,
        sceneObjectIds,
        state: displayVisualizationState,
        sync: visualizationSync,
        visible,
      });
      return;
    }
    queueTargetVectorVisibilityPatch({
      controller: visualization,
      state: displayVisualizationState,
      sync: visualizationSync,
      target: resolvedTarget,
      visible,
    });
  }

  const meshState = artifactInspection
    ? artifactPresentation
      ? "Own carrier ready"
      : "Awaiting owned carrier"
    : renderResolution?.degradedReasons.length
      ? "Degraded"
      : lane === "unresolved"
        ? "Unresolved"
        : lane === "fem"
          ? manifest.status === "error"
            ? "Unavailable"
            : manifest.status !== "ready" || !manifest.data
              ? manifestStatus?.resources.mesh_revision === 0
                ? "Not published"
                : "Loading"
              : "Ready"
          : "Ready";

  const fdmMultilayerAirboxCarrierMissing =
    resolvedTarget?.kind === "airbox" &&
    !artifactInspection &&
    fdmMultilayerLayout.data?.available === true &&
    fdmMultilayerLayout.data.airbox?.carrier_available === false &&
    (!fdmMultilayerLayout.data.airbox.unavailable_reason ||
      fdmMultilayerLayout.data.airbox.unavailable_reason === "airbox_carrier_missing");

  const onConfigureAirboxExtent = useCallback(() => {
    kernel.selection?.set(
      {
        kind: "airbox.root",
        label: "Airbox",
        nodeId: "model:airbox",
        objectId: null,
        ref: {
          kind: "airbox.root",
          nodeId: "model:airbox",
          type: "airbox",
          visualizationTargetId: "airbox",
        },
      },
      "inspector",
    );
  }, [kernel]);

  return {
    lane,
    visualizationState,
    meshState,
    fdmMultilayerAirboxCarrierMissing,
    onConfigureAirboxExtent,
    artifactInspection,
    catalogOwnerReady,
    artifactExecutionSelected: Boolean(artifactInspectionOwner),
    artifactPresentation,
    sharedArtifactFieldMeta,
    artifactFieldBinding,
    artifactQuantity,
    artifactOwnerReady,
    appliedBaseline,
    airboxFieldCarrierIdentity,
    displaySettings,
    effectiveSettings,
    feedback,
    fdmTarget,
    fieldCatalog,
    quantityCatalog: artifactInspection && resolvedTarget?.kind === "airbox" && quantityCatalog.data
      ? { ...quantityCatalog, data: { ...quantityCatalog.data, quantities: quantityCatalog.data.quantities.filter(entry =>
          entry.id === "H_ant" && fieldCatalog.data?.quantities.some(field => field.quantity_id === "H_ant")) } }
      : quantityCatalog,
    childRegionOverrideCount,
    childRegionTargets,
    dataState,
    hasTargetOverride,
    onFieldCatalogRequest: () => setFieldCatalogRequestedTargetKey(targetKey),
    onTogglePartVectors,
    passControlsDisabled,
    planarVisualizationState: visualizationState.data?.planar ?? null,
    patch,
    patchChildRegions,
    patchColor,
    patchNumber,
    pending,
    pendingFields,
    mutationError:
      mutationStatus.state === "rejected" ? mutationStatus.error : null,
    mutationStatus,
    childRegionPending,
    retryRejectedMutation,
    renderResolution,
    renderWarning,
    staleAirboxPreview,
    regionCarrier,
    resetChildRegionTargets,
    resetTarget,
    restoreAppliedBaseline,
    revision,
    sectionDisabled,
    settings: panelSettings,
    target: resolvedTarget,
    targetFieldAvailability,
    carrierIdentity: vectorCapacity?.carrierId ?? targetFieldCarrier?.carrierId ?? null,
    setPatchChildRegions,
    primitiveDisplayToggleVisible,
    presentationRole: contextObject?.role,
    materialScope,
    elasticSolidQuantityScope: materialScope === "elastic_solid",
    conductorQuantityScope: hasObjectContext && isTransportConductorRole(contextObject?.role),
    vectorBudgetRange,
    vectorBudgetRanges,
    vectorCapacity,
    vectorSceneCap,
    sessionIdentityKey: manifestStatus
      ? `${manifestStatus.session.session_id}\u0000${manifestStatus.session.session_epoch}`
      : null,
    visualizationResourceRevision,
    vectorMeshParts,
    vectorTopologyHash,
    visualizationBaselineReady,
    fdmNotice,
  } as const;
}

type ObjectVisualizationPanelState = ReturnType<
  typeof useObjectVisualizationPanelState
>;
type ResolvedObjectVisualizationPanelState = Omit<
  ObjectVisualizationPanelState,
  "displaySettings" | "settings" | "target"
> & {
  displaySettings: VisualizationTargetSettings;
  settings: VisualizationTargetSettings;
  target: VisualizationTargetRef;
};

export interface VisualizationInspectorOwner {
  actionSummary: string;
  capabilityDescription: string;
  id: string;
  targetLabel: string;
  title: string;
}

const OBJECT_VISUALIZATION_OWNER: VisualizationInspectorOwner = {
  actionSummary: "Display passes, quantity, vectors, wireframe, and target overrides",
  capabilityDescription:
    "Uses the canonical object visualization target and its resolved FDM or FEM capabilities.",
  id: "object.visualization",
  targetLabel: "Magnetic object",
  title: "Object visualization",
};

export function VisualizationTargetInspectorPanel({
  children,
  owner,
  selection,
  sceneOverride,
  artifactInspection = false,
  artifactInspectionOwner = null,
  visualizationStateOverride,
  quantityCatalogOverride,
}: InspectorPanelProps & {
  /** Owner-specific nav sections (e.g. complex representation and phase for a mode), shown after "View" in 3D. */
  children?: React.ReactNode;
  owner: VisualizationInspectorOwner;
  sceneOverride?: ReturnType<typeof useSceneResource>;
  artifactInspection?: boolean;
  artifactInspectionOwner?: ArtifactFieldSelection | null;
  visualizationStateOverride?: ReturnType<typeof useVisualizationStateResource>;
  quantityCatalogOverride?: ReturnType<typeof useQuantityCatalogResource>;
}) {
  const panel = useObjectVisualizationPanelState(selection, sceneOverride, artifactInspection, artifactInspectionOwner, visualizationStateOverride, quantityCatalogOverride);
  const {
    carrierIdentity,
    displaySettings,
    planarVisualizationState,
    settings,
    target,
    visualizationBaselineReady,
    vectorTopologyHash,
  } = panel;
  const resolvedPanel =
    target && settings && displaySettings
      ? ({ ...panel, displaySettings, settings, target } satisfies ResolvedObjectVisualizationPanelState)
      : null;
  const targetId = target
    ? target.kind === "airbox"
      ? "airbox"
      : target.id
    : null;
  type RetainedPanel = {
    identityKey: string;
    panel: ResolvedObjectVisualizationPanelState;
    revision: string | number | null;
    targetKey: string;
  };
  const [lastGoodPanel, retainLastGoodPanel] = useReducer(
    (current: RetainedPanel | null, next: RetainedPanel) =>
      current?.revision === next.revision && current.identityKey === next.identityKey
        ? current
        : next,
    null,
  );
  const panelIdentityKey = resolveVisualizationPanelIdentityKey({
    carrierFingerprint: carrierIdentity,
    sessionIdentityKey: panel.sessionIdentityKey,
    targetId,
    topologyHash: vectorTopologyHash,
  });
  const canRetainPanel = visualizationBaselineReady && resolvedPanel !== null;
  const panelRevision = panel.visualizationResourceRevision;
  const readResolvedPanel = useEffectEvent(() => resolvedPanel);
  useEffect(() => {
    if (!canRetainPanel || !targetId || !panelIdentityKey) return;
    const snapshot = readResolvedPanel();
    if (snapshot) {
      retainLastGoodPanel({
        panel: snapshot,
        identityKey: panelIdentityKey,
        revision: panelRevision,
        targetKey: targetId,
      });
    }
  }, [canRetainPanel, panelIdentityKey, panelRevision, targetId]);
  const stablePanel = visualizationBaselineReady
    ? resolvedPanel
    : lastGoodPanel?.identityKey === panelIdentityKey
      ? lastGoodPanel.panel
      : null;
  const activeSettings = stablePanel?.settings ?? settings;
  const visualizationViewContext = useVisualizationViewContext();
  const { visualizationSync } = useKernel();
  const syncSharedQuiverIntent = useCallback(() => {
    const planar = planarVisualizationState;
    if (!planar) return;
    const presentationPatch = planarPresentationPatchFromThreeDimensional({
      vectorBudget: activeSettings?.vectorBudget ?? planar.resolution.vector_budget,
      vectorColorMode: activeSettings?.vectorColorMode ?? "orientation",
      vectorLengthScale: activeSettings?.vectorLengthScale ?? 1,
    }, planar.resolution, planar.vector_style);
    if (presentationPatch) visualizationSync.queuePatch({ planar: presentationPatch });
  }, [activeSettings?.vectorBudget, activeSettings?.vectorColorMode, activeSettings?.vectorLengthScale, planarVisualizationState, visualizationSync]);
  const scientificInspectorContext = (
    <ScientificInspectorContext
      collapsible
      defaultOpen={false}
      properties={[
        { label: "Target scope", value: owner.targetLabel },
        { label: "Capabilities", value: owner.capabilityDescription },
        { label: "Actions", value: owner.actionSummary },
      ]}
      provenance={
        target
          ? [
              { label: "Target ID", mono: true, value: targetId },
              { label: "Target kind", value: target.kind },
            ]
          : []
      }
      status={{
        availability: target ? "available" : "unavailable",
        execution: "interactive",
        resource: target
          ? visualizationBaselineReady
            ? "ready"
            : "loading"
          : "unavailable",
      }}
    />
  );

  if (!target || !stablePanel) {
    return (
      <div className="fm-inspector-panel fm-scientific-inspector" data-inspector-owner={owner.id}>
        <EmptyState
          description={`Select an Explorer node that supports ${owner.targetLabel} visualization.`}
          heading="No visualization target selected"
          icon={<Eye aria-hidden="true" size={20} strokeWidth={1.5} />}
          size="compact"
        />
        {children ? <div className="fm-viz-nav-sections">{children}</div> : null}
        {scientificInspectorContext}
      </div>
    );
  }

  if (visualizationViewContext === "planar") {
    return (
      <div className="fm-inspector-panel fm-scientific-inspector" data-inspector-owner={owner.id}>
        <VisualizationViewSwitch onPlanarActivate={syncSharedQuiverIntent} />
        {artifactInspection ? <FeedbackBanner kind="warning" message="Historical carrier inspection requires the 3D view. No magnetic grid or planar field is substituted." /> : <PlanarVisualizationSection selection={selection} />}
        {artifactInspection && children ? <div className="fm-viz-nav-sections">{children}</div> : null}
        {scientificInspectorContext}
      </div>
    );
  }

  return (
    <div className="fm-inspector-panel fm-scientific-inspector" data-inspector-owner={owner.id}>
      <VisualizationViewSwitch onPlanarActivate={syncSharedQuiverIntent} />
      {children ? <div className="fm-viz-nav-sections">{children}</div> : null}
      <ObjectVisualizationPanelView
        key={visualizationTargetKey(stablePanel.target)}
        ownerId={owner.id}
        panel={stablePanel}
      />
      {scientificInspectorContext}
    </div>
  );
}

export function ObjectVisualizationPanel({
  ownerOverride,
  sceneOverride,
  selection,
}: InspectorPanelProps & {
  ownerOverride?: VisualizationInspectorOwner;
  sceneOverride?: ReturnType<typeof useSceneResource>;
}) {
  const ownScene = useSceneResource({ enabled: !sceneOverride });
  const scene = sceneOverride ?? ownScene;
  if (!scene.data) {
    if (scene.status === "error" || scene.error) {
      return (
        <div className="fm-inspector-panel">
          <FeedbackBanner
            kind="error"
            message={
              scene.error?.message ??
              "Could not load model scene for visualization owner."
            }
          />
        </div>
      );
    }
    return (
      <div className="fm-inspector-panel">
        <p role="status">Resolving visualization owner…</p>
      </div>
    );
  }
  return (
    <VisualizationTargetInspectorPanel
      owner={ownerOverride ?? OBJECT_VISUALIZATION_OWNER}
      selection={selection}
      sceneOverride={scene}
    />
  );
}

function ObjectVisualizationPanelView({
  ownerId,
  panel,
}: {
  ownerId: string;
  panel: ResolvedObjectVisualizationPanelState;
}) {
  const { analysisFieldOverlay } = useKernel();
  const activeAnalysisFieldOverlay = useAnalysisFieldOverlay(analysisFieldOverlay, {
    ignorePhase: true,
  });
  const shownAnalysisField = useRenderableAnalysisFieldOverlay(analysisFieldOverlay, {
    ignorePhase: true,
  });
  // Scene data is needed to resolve whether the target has an authored
  // magnetization texture (without touching useViewport3DSceneModel.ts).
  const scene = useSceneResource({ enabled: !panel.artifactInspection });
  const {
    appliedBaseline: currentAppliedBaseline,
    airboxFieldCarrierIdentity,
    displaySettings,
    childRegionOverrideCount,
    childRegionTargets,
    dataState,
    feedback,
    fdmMultilayerAirboxCarrierMissing,
    fdmNotice,
    fdmTarget,
    lane,
    fieldCatalog,
    quantityCatalog,
    hasTargetOverride,
    onConfigureAirboxExtent,
    onFieldCatalogRequest,
    onTogglePartVectors,
    passControlsDisabled,
    patch,
    patchChildRegions,
    patchColor,
    patchNumber,
    pending,
    pendingFields,
    childRegionPending,
    mutationError,
    mutationStatus,
    renderResolution,
    renderWarning,
    regionCarrier,
    resetChildRegionTargets,
    resetTarget,
    restoreAppliedBaseline,
    revision,
    sectionDisabled,
    settings,
    setPatchChildRegions,
    target,
    targetFieldAvailability,
    primitiveDisplayToggleVisible,
    vectorBudgetRange,
    vectorBudgetRanges,
    vectorCapacity,
    vectorSceneCap,
    visualizationResourceRevision,
    vectorMeshParts,
    vectorTopologyHash,
    artifactFieldBinding,
    artifactQuantity,
    artifactOwnerReady,
  } = panel;
  // While a mode field is the viewport quantity on magnetic targets (ADR 0054),
  // coloring, colorbar and vectors describe the mode rather than the model quantity.
  const analysisFieldShown =
    shownAnalysisField !== null &&
    target.kind !== "airbox" &&
    !isFdmUniverseOutsideSupportTarget(target);
  const presentedSettings = analysisFieldShown && shownAnalysisField
    ? { ...settings, activeQuantityId: shownAnalysisField.fieldId }
    : settings;
  const [appliedBaseline] = useState<ObjectVisualizationAppliedBaseline>(() =>
    structuredClone(currentAppliedBaseline),
  );
  const isFieldPending: IsVisualizationFieldPending = useCallback(
    (...fields: Array<keyof VisualizationTargetPatch>) =>
      fields.some((field) => pendingFields.has(field)),
    [pendingFields],
  );
  const visualizationDirty = !objectVisualizationAppliedBaselineEquals(
    currentAppliedBaseline,
    appliedBaseline,
  );
  const acceptLiveViewportChanges = useCallback(() => true, []);
  const resetLiveViewportChanges = useCallback(
    () => restoreAppliedBaseline(appliedBaseline),
    [appliedBaseline, restoreAppliedBaseline],
  );
  useRegisterInspectorEditSession(
    "liveViewport",
    pending,
    visualizationDirty,
    true,
    undefined,
    acceptLiveViewportChanges,
    resetLiveViewportChanges,
  );
  const enabledPassCount = [
    displaySettings.boundsVisible,
    displaySettings.shaderVisible,
    displaySettings.wireframeVisible,
    displaySettings.vectorsVisible,
    displaySettings.pointsVisible,
  ].filter(Boolean).length;
  const capabilities = visualizationTargetCapabilities(target, panel.artifactInspection);
  const executionRequired = panel.artifactInspection && !panel.artifactExecutionSelected;
  const fieldCatalogError = fieldCatalog.error?.message ?? quantityCatalog.error?.message
    ?? (panel.artifactInspection && panel.artifactExecutionSelected && fieldCatalog.data && !panel.catalogOwnerReady
      ? "Field catalog differs from the selected immutable execution owner." : null)
    ?? (!fieldCatalog.data ? fieldCatalog.refreshError?.message : null)
    ?? (!quantityCatalog.data ? quantityCatalog.refreshError?.message : null) ?? null;
  const fieldCatalogRefreshWarning = !fieldCatalogError
    ? fieldCatalog.refreshError?.message ?? quantityCatalog.refreshError?.message ?? null : null;
  const fieldCatalogLoading = !fieldCatalogError && (
    fieldCatalog.status === "loading" && !fieldCatalog.data ||
    quantityCatalog.status === "loading" && !quantityCatalog.data ||
    (fdmTarget || panel.artifactInspection || target.kind === "airbox") &&
      (fieldCatalog.status === "idle" && !fieldCatalog.data || quantityCatalog.status === "idle" && !quantityCatalog.data)
  );
  const quantityTargetKind = target.kind === "airbox" || isFdmUniverseOutsideSupportTarget(target) ? "airbox" : target.kind;
  // Determine whether the selected object (or region) has a committed authored
  // magnetization texture that is not an external field-file. When true the
  // inspector injects "m" as a selectable quantity so the panel never shows
  // "No compatible field available" for a texture already visible in 3D.
  const authoredMagnetizationAvailable = !panel.artifactInspection && (() => {
    if (target.kind === "object") {
      const objectId = target.id.startsWith("object:") ? target.id.slice("object:".length) : target.id;
      return resolveSceneObjectAuthoredMagnetizationAvailable(scene.data as Parameters<typeof resolveSceneObjectAuthoredMagnetizationAvailable>[0], objectId);
    }
    if (target.kind === "region") {
      const parsed = parseRegionVisualizationTargetId(target.id);
      if (!parsed) return false;
      return resolveSceneRegionAuthoredMagnetizationAvailable(scene.data as Parameters<typeof resolveSceneRegionAuthoredMagnetizationAvailable>[0], parsed.objectId, parsed.regionId);
    }
    return false;
  })();
  const effectiveQuantityId = (() => {
    if (settings.activeQuantityId) return settings.activeQuantityId;
    if (panel.elasticSolidQuantityScope) {
      const availableCatalogIds = quantityCatalog.data?.quantities.map((q) => q.id) ?? [];
      if (availableCatalogIds.length > 0) {
        return resolveDefaultObjectVisualizationQuantityId(
          { role: panel.presentationRole, materialScope: panel.materialScope },
          availableCatalogIds,
        );
      }
      return "";
    }
    if (authoredMagnetizationAvailable) {
      return resolveDefaultObjectVisualizationQuantityId(
        { role: panel.presentationRole, materialScope: panel.materialScope },
      );
    }
    return settings.activeQuantityId;
  })();
  const quantitySectionSettings =
    effectiveQuantityId !== settings.activeQuantityId
      ? { ...settings, activeQuantityId: effectiveQuantityId }
      : settings;
  const surfaceSectionSettings =
    effectiveQuantityId !== presentedSettings.activeQuantityId && !presentedSettings.activeQuantityId
      ? { ...presentedSettings, activeQuantityId: effectiveQuantityId }
      : presentedSettings;
  const acDcModuleActive =
    panel.artifactInspection ||
    hasSessionAcDcAntennaModule({ scene: scene.data });
  const quantitySelection = visualizationQuantitySelectionState({
    activeQuantityId: effectiveQuantityId,
    items: visualizationQuantityItems(
      effectiveQuantityId,
      quantityTargetKind,
      fieldCatalog.data,
      quantityCatalog.data,
      targetFieldAvailability,
      authoredMagnetizationAvailable,
      panel.conductorQuantityScope,
      acDcModuleActive,
      panel.elasticSolidQuantityScope,
    ),
    loading: fieldCatalogLoading,
    error: fieldCatalogError,
    executionRequired,
  });
  const fieldMetaTarget =
    fdmTarget &&
    target.kind !== "airbox" &&
    target.kind !== "fdm-native-layer" &&
    !isFdmUniverseOutsideSupportTarget(target)
      ? { ...target, kind: "fdm-domain" as const }
      : target;
  const meshState = panel.meshState;
  return (
    <div
      className="fm-inspector-panel grid min-w-0 gap-fm-inspector-group"
      data-visualization-revision={revision}
    >
      {fdmMultilayerAirboxCarrierMissing ? (
        <div
          className="fm-inspector-notice"
          data-notice-id="airbox-carrier-missing"
          data-slot="inspector-notice"
          data-tone="warn"
          role="status"
        >
          <TriangleAlert
            aria-hidden="true"
            className="fm-inspector-notice__icon"
            size={16}
          />
          <div className="fm-inspector-notice__body">
            <p className="fm-inspector-notice__title">
              Airbox carrier not computed in FDM Multilayer
            </p>
            <p className="fm-inspector-notice__text">
              FDM Multilayer only computes magnetic layers by default. To display Wireframe and H_demag vectors in the air gap, switch Airbox Extent to Manual Box in Universe &gt; Airbox, then Build Grid and run Compute.
            </p>
            <div className="fm-inspector-notice__actions">
              <Button
                data-testid="configure-airbox-extent-btn"
                size="sm"
                type="button"
                variant="secondary"
                onClick={onConfigureAirboxExtent}
              >
                Configure Airbox Extent →
              </Button>
            </div>
          </div>
        </div>
      ) : null}
      {artifactQuantity && !artifactOwnerReady ? <p role="status" className="fm-artifact-inspection-owner-required">Select the field inspection source and execution in the viewport.</p> : null}
      {activeAnalysisFieldOverlay !== null &&
      target.kind === "object" &&
      !isFdmUniverseOutsideSupportTarget(target) ? (
        <ActiveAnalysisOverlayNotice
          ownerId={ownerId}
          shownAnalysisField={activeAnalysisFieldOverlay}
          target={target}
        />
      ) : null}
      <ObjectVisualizationOverview
            context={target.kind === "airbox" ? (
              acDcModuleActive ? (
                <InspectorGroup title="Universe sampling domain">
                  <FieldRow label="Role" value="Field observation in the space around objects" />
                  <FieldRow label="Oersted field H" value="A/m · sampled in Universe" />
                  <FieldRow label="Current density J" value="A/m² · conductor mesh, under Antenna" />
                  <FieldRow label="Electric potential V" value="V · conductor mesh, under Antenna" />
                  <FieldRow label="Mesh source" value={panel.artifactInspection ? "Selected result’s saved Global mesh, when available" : "Current session’s Universe mesh, when available"} />
                  <p className="fm-universe-sampling-help">The mesh defines where a field is sampled. It does not create current, magnetization, or field values. To inspect the Oersted field, select an antenna execution with a computed field on this domain, then enable Vectors.</p>
                </InspectorGroup>
              ) : (
                <InspectorGroup title="Universe sampling domain">
                  <FieldRow label="Role" value="Stray-field observation in the space around magnetic objects" />
                  <FieldRow label="Stray field" value="H_demag (A/m) · sampled in Airbox / Universe" />
                  <FieldRow label="Mesh source" value="Current session’s Universe mesh, when available" />
                  <p className="fm-universe-sampling-help">The Airbox defines where stray and demagnetizing fields outside magnetic objects are sampled. Enable Vectors or Wireframe to inspect the computed field in the air gap and exterior space.</p>
                </InspectorGroup>
              )
            ) : null}
            advanced={
              <>
                <FieldRow label="Requested extent" value={settings.geometryScope} />
                <FieldRow label="Effective extent" value={displaySettings.geometryScope} />
                <FieldRow label="Requested arrow budget" value={String(settings.vectorBudget)} />
                <FieldRow label="Scene arrow limit" value={String(vectorSceneCap)} />
                <FieldRow label="Rendering constraints" value={renderResolution?.degradedReasons.map(reason => reason.message).join(" ") || "None reported"} />
              </>
            }
            camera={<ViewportCameraControls />}
            clipping={<ViewportClippingControls
              resource={panel.visualizationState}
              ownerKey={`${panel.sessionIdentityKey ?? ""}:${visualizationTargetKey(target)}`}
            />}
            dataState={dataState}
            display={
              <>
                <VisualizationDisplayPassesSection
              artifactInspection={panel.artifactInspection}
              authoredMagnetizationAvailable={authoredMagnetizationAvailable}
              displaySettings={displaySettings}
              boundsControlsDisabled={panel.staleAirboxPreview ? !settings.visible : passControlsDisabled}
              passControlsDisabled={passControlsDisabled}
              patch={patch}
              isFieldPending={isFieldPending}
              renderWarning={renderWarning}
              settings={settings}
              target={target}
              primitiveDisplayToggleVisible={primitiveDisplayToggleVisible}
              presentationRole={panel.presentationRole}
                />
                <VisualizationRenderModeSection
              staleAirboxPreview={panel.staleAirboxPreview}
              artifactInspection={panel.artifactInspection}
              settings={settings}
              displaySettings={displaySettings}
              passControlsDisabled={passControlsDisabled}
              isFieldPending={isFieldPending}
              patch={patch}
              target={target}
                />
                {capabilities.supportsFieldData &&
                (settings.shaderVisible ||
                  settings.vectorsVisible ||
                  target.kind === "airbox" ||
                  isFdmUniverseOutsideSupportTarget(target)) ? (
                  <VisualizationQuantitySection
                    acDcActive={acDcModuleActive}
                    conductor={panel.conductorQuantityScope}
                    elasticSolid={panel.elasticSolidQuantityScope}
                    fieldCatalog={fieldCatalog.data}
                    fieldCatalogLoading={fieldCatalogLoading}
                    fieldCatalogError={fieldCatalogError}
                    fieldCatalogRefreshWarning={fieldCatalogRefreshWarning}
                    executionRequired={executionRequired}
                    quantityCatalog={quantityCatalog.data}
                    targetFieldAvailability={targetFieldAvailability}
                    onFieldCatalogRequest={onFieldCatalogRequest}
                    patch={patch}
                    isFieldPending={isFieldPending}
                    settings={quantitySectionSettings}
                    authoredMagnetizationAvailable={authoredMagnetizationAvailable}
                    targetKind={
                      target.kind === "airbox" ||
                      isFdmUniverseOutsideSupportTarget(target)
                        ? "airbox"
                        : target.kind
                    }
                  />
                ) : null}
              </>
            }
            enabledPassCount={enabledPassCount}
            meshState={meshState}
            meshStateLabel={panel.artifactInspection ? "Carrier readiness" : undefined}
            quantitySource={
              !capabilities.supportsFieldData
                ? "Not available"
                : analysisFieldShown && shownAnalysisField
                  ? `Mode · ${shownAnalysisField.label}`
                  : quantitySelection.summary
            }
            surfaceColoring={!capabilities.supportsFieldData || target.kind === "airbox" && !panel.artifactInspection || isFdmUniverseOutsideSupportTarget(target) ? null : (
              <VisualizationSurfaceColoringSection
              artifactFieldBinding={analysisFieldShown ? undefined : artifactFieldBinding}
              fieldMetaOverride={analysisFieldShown ? undefined : panel.sharedArtifactFieldMeta ?? undefined}
              airboxFieldCarrierIdentity={airboxFieldCarrierIdentity}
              patch={patch}
              patchColor={patchColor}
              isFieldPending={isFieldPending}
              sectionDisabled={sectionDisabled}
              fieldCatalog={fieldCatalog}
              fieldCatalogLoading={fieldCatalogLoading}
              fieldMetaTarget={fieldMetaTarget}
              onFieldCatalogRequest={onFieldCatalogRequest}
              regionCarrier={regionCarrier}
              settings={surfaceSectionSettings}
              target={target}
              authoredMagnetizationAvailable={authoredMagnetizationAvailable}
              />
            )}
            vectors={capabilities.supportsVectors && !isScalarSpatialQuantityId(settings.activeQuantityId) ? (
              <VisualizationVectorsSection
              authoredMagnetizationAvailable={authoredMagnetizationAvailable}
              inspectionPresentation={panel.artifactPresentation}
              artifactFieldBinding={analysisFieldShown ? undefined : artifactFieldBinding}
              fieldMetaOverride={analysisFieldShown ? undefined : panel.sharedArtifactFieldMeta ?? undefined}
              airboxFieldCarrierIdentity={airboxFieldCarrierIdentity}
              fieldCatalog={fieldCatalog}
              fieldCatalogLoading={fieldCatalogLoading}
              fieldMetaTarget={fieldMetaTarget}
              meshParts={vectorMeshParts}
              onTogglePartVectors={onTogglePartVectors}
              patch={patch}
              patchColor={patchColor}
              patchNumber={patchNumber}
              isFieldPending={isFieldPending}
              regionCarrier={regionCarrier}
              sectionDisabled={sectionDisabled}
              settings={presentedSettings}
              target={target}
              targetKind={target.kind}
              vectorBudgetRange={vectorBudgetRange}
              vectorCapacity={vectorCapacity}
              sceneCap={vectorSceneCap}
              visualizationRevision={visualizationResourceRevision}
              vectorTopologyHash={vectorTopologyHash}
              />
            ) : null}
      />

      {capabilities.supportsPoints && settings.pointsVisible ? (
        <VisualizationPointsSection
            patch={patch}
            patchColor={patchColor}
            isFieldPending={isFieldPending}
            sectionDisabled={sectionDisabled}
            settings={settings}
        />
      ) : null}
      {settings.wireframeVisible ? (
        <VisualizationWireframeSection
            patchColor={patchColor}
            patchNumber={patchNumber}
            isFieldPending={isFieldPending}
            sectionDisabled={sectionDisabled}
            settings={settings}
        />
      ) : null}
      {capabilities.showGeometryScopeControl ? <VisualizationGeometryScopeSection
        passControlsDisabled={passControlsDisabled}
        isFieldPending={isFieldPending}
        patch={patch}
        sceneCap={vectorSceneCap}
        settings={settings}
        vectorBudgetRange={vectorBudgetRange}
        vectorBudgetRanges={vectorBudgetRanges}
      /> : null}
      {lane === "fem" && capabilities.showWireframeGeometryScopeControl ? (
        <VisualizationWireframeGeometryScopeSection
          passControlsDisabled={passControlsDisabled}
          isFieldPending={isFieldPending}
          patch={patch}
          settings={settings}
        />
      ) : null}
      {renderWarning ? (
        <div className="fm-inspector__diagnostic-warning">{renderWarning}</div>
      ) : null}
      <VisualizationOverridesSection
        childRegionOverrideCount={childRegionOverrideCount}
        childRegionTargets={Math.max(childRegionTargets.length, childRegionOverrideCount)}
        feedback={feedback}
        mutationError={mutationError}
        mutationStatus={mutationStatus.state}
        onReset={() => void resetTarget()}
        onResetChildRegions={() => void resetChildRegionTargets()}
        onRetry={() => void panel.retryRejectedMutation()}
        childRegionPending={childRegionPending}
        resetLabel={visualizationResetActionLabel(target.kind)}
      />
      <InspectorGroup collapsible defaultOpen={false} title="Target">
        <FieldRow label="Name" value={displayLabelForVisualizationTarget(target)} />
        <FieldRow label="Target ID" value={target.kind === "airbox" ? "airbox" : target.id} />
        <FieldRow label="Kind" value={target.kind} />
        {target.kind === "fdm-domain" ? (
          <FieldRow label="Geometry" value="Structured grid cells" />
        ) : null}
        {target.kind === "fdm-native-layer" ? (
          <FieldRow label="Geometry" value="Native layer grid cells" />
        ) : null}
        <FieldRow
          label="Override"
          value={visualizationOverrideStateLabel({
            hasOverride: hasTargetOverride,
            targetKind: target.kind,
          })}
        />
        {target.kind === "object" && childRegionTargets.length > 0 ? (
          <>
            <FieldRow
              label="Child overrides"
              value={`${childRegionOverrideCount}/${childRegionTargets.length}`}
            />
            <label className="fm-visualization-part-toggle">
              <Checkbox
                checked={patchChildRegions}
                onChange={(event) => setPatchChildRegions(event.target.checked)}
              />
              <span>Apply edits to child regions</span>
            </label>
          </>
        ) : null}
        <FieldRow
          label="Render state"
          value={
            renderResolution?.degradedReasons[0]?.message ??
            (settings.renderMode === "surface+edges"
              ? "Shaded + wireframe"
              : settings.renderMode)
          }
        />
        {fdmNotice ? <FeedbackBanner kind="warning" message={fdmNotice} /> : null}
      </InspectorGroup>
    </div>
  );
}

export { ColorField, VisualizationRadioGroup, VisualizationToggleButton };
