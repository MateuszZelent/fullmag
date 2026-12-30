"use client";

import { useAnalysisResultDatasetCatalogResource } from "@/kernel/resources/analysisResultResources";
import { usePostprocessingDefinitionsResource } from "@/kernel/resources/postprocessingDefinitionResources";
import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import {
  ChevronsDownUp,
  ChevronsUpDown,
  RefreshCw,
  Search,
} from "lucide-react";

import type { LiveStatusResource, SolverProfileResource } from "@/kernel/api/apiTypes";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useLayoutSelector } from "@/kernel/layout/useLayout";
import {
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
  MESHING_BUILDS_CURRENT_PATH,
  MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
} from "@/kernel/api/apiPaths";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import type { EventBus } from "@/kernel/events/EventBus";
import {
  resolveSceneResourceRevision,
  useMeshBuildCurrent,
  useMeshBuildLatestSuccessful,
  useGeometryValidationResource,
  useMeshRegionMembershipsResource,
  useMeshSharedDomainManifestResource,
  useMeshSharedDomainQualityGatesResource,
  useMeshSharedDomainRealizedSizeFieldsResource,
  useMeshSummaryResource,
  useDomainMetaResource,
  useFdmMultilayerLayoutResource,
  useFdmRegionMembershipResource,
  useModelCouplingsResource,
  useModelMaterialFieldsResource,
  useModelRegionsResource,
  useSceneResource,
  useUniverseMeshPolicyResource,
} from "@/kernel/resources/geometryLifecycleResources";
import {
  buildDomainPresentation,
  deriveAuthoredFdmUniverseOutsideMagneticSupport,
} from "@/shared/domain/mesh/domainPresentation";
import {
  shouldLoadRuntimeMeshBuild,
  shouldLoadRuntimeMeshManifest,
  shouldLoadRuntimeMeshSummary,
  shouldLoadRuntimeStageExecution,
  useFrequencyDomainEigenBranchesResource,
  useFrequencyDomainEigenDispersionResource,
  useFrequencyDomainEigenSpectrumResource,
  useFrequencyDomainManifestResource,
  useFrequencyDomainResponseSweepResource,
  useHysteresisExecutionTreeResource,
  useArtifactsResource,
  useFieldCatalogResource,
  useTableListResource,
  useStageExecutionResource,
  useCurrentRunResource,
  useResultContextRunResource,
  useCommandQueueResource,
  useSolverProfileResource,
  useSolverStatusResource,
} from "@/kernel/resources/studyRuntimeResources";
import { projectFlatActiveLaneDiscretization, resolveSessionAuthoringDiscretization, resolveSessionDiscretization, resolveSessionTopologyDiscretization } from "@/kernel/resources/sessionDiscretization";
import { WorkspaceRenderProfiler } from "@/kernel/performance/reactRenderProfiler";
import { usePhysicsGraphResource } from "@/kernel/resources/physicsGraphResources";
import { useObservationFrameResource } from "@/kernel/resources/observationFrameResources";
import { useObservationFrameListPages } from "@/kernel/resources/useObservationFrameListPages";
import { Button } from "@/shared/ui/Button";
import { useCurrentTransportsResource } from "@/kernel/resources/spinAuthoringResources";
import { useSessionResourceIdentity, useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import { matchesAirboxTopologyIdentity } from "@/kernel/resources/meshTopologyIdentity";
import {
  usePlatformCapabilitiesResource,
  usePlatformHealthResource,
  useRuntimeCommandDetailsResource,
} from "@/kernel/resources/runtimeExplorerResources";
import { runtimeExplorerDetailStore } from "@/kernel/resources/runtimeExplorerDetailStore";
import { useSelectionSelector } from "@/kernel/selection/useSelection";
import {
  isVisualizationAirboxIdentity,
  selectionRefEquals,
} from "@/kernel/selection/selectionTypes";
import {
  buildSemanticRenderTargetCatalog,
  isUniverseOuterBoundaryCarrier,
  semanticRenderTargetCarriersFromManifest,
} from "@/kernel/selection/semanticRenderTargetCatalog";
import { useAnalysisFieldOverlayContext } from "@/kernel/visualization/AnalysisFieldOverlayController";
import { AnalysisFieldOverlayContextNotice } from "@/kernel/visualization/AnalysisFieldOverlayContextNotice";
import {
  resolveActiveObjectExtensionExplorerItems,
} from "@/kernel/object-extensions/ObjectExtensionsSectionModel";
import {
  useObjectExtensionActivationSnapshot,
} from "@/kernel/object-extensions/useObjectExtensionActivation";
import type { ModuleProps } from "@/kernel/types";
import { useCrossSectionWorkspaceSelector } from "@/kernel/workspace/useCrossSectionWorkspace";
import { useQuickChartWorkspaceSelector } from "@/kernel/workspace/useQuickChartWorkspace";
import { useObservationSourceWorkspaceSelector } from "@/kernel/workspace/useObservationSourceWorkspace";
import { usePlanarMonitorsResource } from "@/kernel/resources/planarMonitorResources";
import { useFrozenSpinsCollectionResource } from "@/kernel/resources/frozenSpinsResources";
import { LiveChartSignalBrowser } from "@/modules/live-charts/public";
import {
  meshPipelineStatusIsActive,
  normalizeMeshPipelineStatus,
  resolveMeshBuildStatusLabel,
} from "@/shared/domain/mesh/buildPipeline";

import {
  buildExplorerTree,
  buildModelTree,
  collectExplorerNodeIds,
  filterExplorerNodes,
  findExplorerNodePath,
} from "./builders/buildModelTree";
import {
  resolveCurrentExplorerSelectionNode,
  selectionRefFromNode,
  selectExplorerNode,
} from "./explorerSelection";
import {
  runtimeExplorerSnapshotFromResources,
  runtimeResourceSnapshot,
  runtimeResourceSnapshotEquals,
} from "./builders/runtimeExplorerSnapshot";
import {
  modelTreeSnapshotFromScene,
  modelTreeSnapshotWithHysteresisExecutionTree,
  modelTreeSnapshotWithStageExecution,
} from "./builders/sceneModelTreeAdapter";
import {
  explorerResourceLoading,
  useExplorerNavigation,
  useExplorerSelectionNavigation,
} from "./useExplorerNavigation";
import { SessionFilesPanel } from "./session-files/SessionFilesPanel";
import { ExplorerTabBar } from "./ExplorerTabBar";
import { ExplorerErrorsPanel } from "./ExplorerErrorsPanel";
import { ExplorerHelperPanel } from "./ExplorerHelperPanel";
import { ScriptOutlinePanel } from "./ScriptOutlinePanel";
import { explorerFrameId, explorerRunSource, withSelectedExplorerFrame } from "./explorerResultFrames";
import { publishExplorerNodePath } from "./explorerNodePath";
import { resolveCurrentFemAirboxEvidence } from "./femAirboxEvidence";
import {
  explorerCrossSectionsEqual,
  selectExplorerCrossSections,
} from "./explorerCrossSections";
import {
  activateTextureLoadNode,
  collapseExplorerNodes,
  expandExplorerNodes,
  ensureExplorerModelObjectDefaults,
  reconcileResultContextRunId,
  revealExplorerNode,
  setExplorerActiveTab,
  setExplorerFilterText,
  setExplorerResultContextRunId,
  shouldAutoRevealModelTab,
  useExplorerStoreSelector,
} from "./explorerStore";
import type { ModelTreeMeshSnapshot } from "./explorerTypes";
import { ExplorerTreeView } from "./ExplorerTreeView";
import { ResultContextSelector } from "./ResultContextSelector";
import { StudyResultHistory } from "./StudyResultHistory";
import { useAnalysisFieldOverlayResultContext } from "./useAnalysisFieldOverlayResultContext";
import {
  type ExplorerModelRuntimeStatus,
  explorerModelRuntimeStatusEquals,
  publishedExplorerFrequencyResources,
} from "./ExplorerModule.model";

type TextureLoadNodeRequestedEvent =
  KernelEventMap["explorer:texture-load-node-requested"];

function record(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function subscribeExplorerTextureLoadNodeRequested(
  bus: EventBus<KernelEventMap>,
  listener: (event: TextureLoadNodeRequestedEvent) => void,
): () => void {
  return bus.on("explorer:texture-load-node-requested", listener);
}

function stringValue(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function revisionValue(value: unknown): number | string | null {
  return typeof value === "number" || typeof value === "string" ? value : null;
}

function qualityStatus(value: unknown): string | null {
  const status = stringValue(record(value)?.status);
  if (status) return status;
  const checks = record(value)?.checks;
  if (Array.isArray(checks) && checks.some((entry) => record(entry)?.status === "failed")) {
    return "failed";
  }
  if (Array.isArray(checks) && checks.some((entry) => record(entry)?.status === "warning")) {
    return "warning";
  }
  return Array.isArray(checks) && checks.length > 0 ? "pass" : null;
}

function selectExplorerModelRuntimeStatus(status: {
  data: LiveStatusResource | null;
}): ExplorerModelRuntimeStatus | null {
  if (!status.data) return null;
  const sourceCapabilities = status.data.capabilities;
  const flatLane = projectFlatActiveLaneDiscretization(sourceCapabilities);
  const hasActiveLane = Object.prototype.hasOwnProperty.call(
    sourceCapabilities ?? {},
    "active_lane",
  );
  return {
    capabilities: {
      explicit_topology: status.data.capabilities?.explicit_topology ?? false,
      ...(hasActiveLane
        ? { active_lane: sourceCapabilities?.active_lane ?? null }
        : {}),
      ...(flatLane ? { active_lane_discretization: flatLane.value } : {}),
    },
    domain: {
      discretization: status.data.domain.discretization,
      cell_count: status.data.domain.cell_count,
      generation_id: status.data.domain.generation_id,
    },
    resources: {
      artifact_revision: status.data.resources.artifact_revision,
      artifacts_revision: status.data.resources.artifacts_revision,
      domain_generation_id: status.data.resources.domain_generation_id,
      mesh_build_revision: status.data.resources.mesh_build_revision,
      mesh_revision: status.data.resources.mesh_revision,
      region_membership_revision: status.data.resources.region_membership_revision,
      stages_revision: status.data.resources.stages_revision,
      topology_revision: status.data.resources.topology_revision,
    },
  };
}

function planarMonitorTargetCapabilitiesFromResources({
  discretization,
  fdmMembership,
  femTopologyReady,
  regions,
  scene,
}: {
  discretization: string | null | undefined;
  fdmMembership: ReturnType<typeof useFdmRegionMembershipResource>;
  femTopologyReady: boolean;
  regions: ReturnType<typeof useModelRegionsResource>;
  scene: ReturnType<typeof useSceneResource>;
}) {
  const objects: Record<string, { enabled: boolean; reason: string }> = {};
  const regionCapabilities: Record<string, { enabled: boolean; reason: string }> = {};
  const sceneObjectIds = (scene.data?.objects ?? []).map((entry) => entry.id);
  const regionRefs = (regions.data?.regions ?? []).flatMap((entry) =>
    entry.owner_object_id
      ? [{ objectId: entry.owner_object_id, regionId: entry.region_id }]
      : [],
  );
  const lane = discretization?.toLowerCase();
  const fdmReady = lane === "fdm" && fdmMembership.availability.status === "ready";
  const fdmObjectIds = new Set(fdmMembership.data?.object_ids ?? []);
  const fdmRegionRefs = new Set(
    (fdmMembership.data?.region_legend ?? []).map(
      (entry) => `${entry.object_id}\u0000${entry.region_id}`,
    ),
  );
  for (const objectId of sceneObjectIds) {
    const enabled = lane === "fem"
      ? femTopologyReady
      : lane === "fdm"
        ? fdmReady && fdmObjectIds.has(objectId)
        : false;
    objects[objectId] = {
      enabled,
      reason: enabled
        ? "Published by current-session planar target resources."
        : lane === "fdm"
          ? "Current-session FDM object membership is not materialized."
          : lane === "fem"
            ? "Current-session FEM topology and object catalog are not materialized."
            : "Active-session discretization capability is unavailable.",
    };
  }
  for (const { objectId, regionId } of regionRefs) {
    const enabled = lane === "fem"
      ? femTopologyReady
      : lane === "fdm"
        ? fdmReady && fdmRegionRefs.has(`${objectId}\u0000${regionId}`)
        : false;
    regionCapabilities[`${objectId}\u0000${regionId}`] = {
      enabled,
      reason: enabled
        ? "Published by current-session planar target resources."
        : lane === "fdm"
          ? "Current-session FDM region membership is not materialized."
          : lane === "fem"
            ? "Current-session FEM topology and region catalog are not materialized."
            : "Active-session discretization capability is unavailable.",
    };
  }
  return { objects, regions: regionCapabilities };
}

export default function ExplorerModule({ kernel, moduleId }: ModuleProps) {
  const kernelApi = kernel.api;
  const apiBaseUrl = kernelApi?.getBaseUrl?.() ?? null;
  const activeSessionId = useSyncExternalStore(
    useCallback(
      (cb) =>
        kernelApi?.subscribeActiveSessionId
          ? kernelApi.subscribeActiveSessionId(() => cb())
          : () => {},
      [kernelApi],
    ),
    useCallback(() => kernelApi?.getActiveSessionId?.() ?? null, [kernelApi]),
    useCallback(() => null, []),
  );
  const sessionScopeKey = useSyncExternalStore(
    useCallback(
      (cb) =>
        kernelApi?.subscribeSessionScope
          ? kernelApi.subscribeSessionScope(() => cb())
          : () => {},
      [kernelApi],
    ),
    useCallback(() => kernelApi?.getSessionScopeKey?.() ?? null, [kernelApi]),
    useCallback(() => null, []),
  );
  const activeTab = useExplorerStoreSelector((explorer) => explorer.activeTab);
  const navigation = useExplorerNavigation(kernel, activeTab, useSessionResourceIdentity(), sessionScopeKey);
  const { treeTab, pending: restoring, request } = navigation;
  const filterText = useExplorerStoreSelector((explorer) => explorer.filterText);
  const keyboardRow = useExplorerStoreSelector((explorer) => explorer.keyboardRow);
  const expandedIds = useExplorerStoreSelector(
    (explorer) => explorer.expandedIds[activeTab],
  );
  const textureLoadObjectIds = useExplorerStoreSelector(
    (explorer) => explorer.textureLoadObjectIds,
  );
  const objectExtensionActivation = useObjectExtensionActivationSnapshot();
  const pinnedQuickChart = useQuickChartWorkspaceSelector((state) => state.pinned);
  const pinnedObservationSource = useObservationSourceWorkspaceSelector(
    (state) => state.pinned,
  );
  const selectedNodeId = useSelectionSelector((selection) => selection.nodeId);
  const selectedRef = useSelectionSelector((selection) => selection.ref);
  const activeViewportMainModuleId = useLayoutSelector(
    (layout) => layout.activeViewportMainModuleId,
  );
  const resultContextRunId = useExplorerStoreSelector(
    (explorer) => explorer.resultContextRunId,
  );
  const previousSelectedNodeId = useRef<string | null>(null);
  const lastRevealedSelectionPath = useRef<string | null>(null);
  const parentWithoutAbsorbingBoundary = useRef<string | null>(null);
  const previousCurrentRunId = useRef<string | null>(null);
  const crossSections = useCrossSectionWorkspaceSelector(
    selectExplorerCrossSections,
    { isEqual: explorerCrossSectionsEqual },
  );
  const planarMonitorDraft = useCrossSectionWorkspaceSelector(
    (state) => state.planarMonitorDraft,
  );
  const crossSectionExpansionIds = useMemo(() => {
    const ids: string[] = [];
    if (crossSections.draft || crossSections.plots.length > 0) {
      ids.push("model:visualizations-2d");
    }
    if (crossSections.draft) {
      ids.push("model:visualizations-2d:draft");
    }
    for (const plot of crossSections.plots) {
      ids.push(`model:visualizations-2d:${plot.id}`);
    }
    return ids;
  }, [crossSections]);
  const modelTabActive = treeTab === "model";
  const planarMonitors = usePlanarMonitorsResource({ enabled: modelTabActive });
  const frozenSpins = useFrozenSpinsCollectionResource({ enabled: modelTabActive });
  const analysisFieldOverlayContext = useAnalysisFieldOverlayContext(
    kernel.analysisFieldOverlay,
    { ignorePhase: true },
  );
  const activeAnalysisFieldOverlay = analysisFieldOverlayContext.overlay;
  const modeVisualizationResourceActive =
    modelTabActive && Boolean(activeAnalysisFieldOverlay);
  const frequencyDomainTabActive =
    treeTab === "results" ||
    treeTab === "resources" ||
    treeTab === "jobs" ||
    treeTab === "diagnostics";
  const runtimeTabActive =
    treeTab === "resources" ||
    treeTab === "jobs" ||
    treeTab === "diagnostics";
  const resultsResourceActive = runtimeTabActive || treeTab === "results";
  const runtimeSessionStatus = useSessionStatusSelector(
    runtimeResourceSnapshot,
    {
      enabled: runtimeTabActive,
      isEqual: runtimeResourceSnapshotEquals,
    },
  );
  const sessionStatusData = useSessionStatusSelector(
    selectExplorerModelRuntimeStatus,
    { enabled: modelTabActive, isEqual: explorerModelRuntimeStatusEquals },
  );
  const modelDiscretization = resolveSessionAuthoringDiscretization(sessionStatusData);
  const runtimeDiscretization = resolveSessionDiscretization(sessionStatusData);
  const topologyPreviewDiscretization =
    resolveSessionTopologyDiscretization(sessionStatusData);
  const unresolvedRuntimeFemPreview =
    runtimeDiscretization === null && topologyPreviewDiscretization === "fem";
  const modelResource = useSceneResource({ enabled: modelTabActive });
  const domainMeta = useDomainMetaResource({ enabled: modelTabActive });
  const fdmMultilayerLayout = useFdmMultilayerLayoutResource({
    enabled: modelTabActive && modelDiscretization === "fdm",
  });
  const universeMeshPolicy = useUniverseMeshPolicyResource({
    enabled: modelTabActive && modelDiscretization === "fem",
  });
  const fdmRegionMembership = useFdmRegionMembershipResource({
    enabled: modelTabActive && modelDiscretization === "fdm",
  });
  const modelRegions = useModelRegionsResource({ enabled: modelTabActive });
  const regionIds = useMemo(
    () => (modelRegions.data?.regions ?? []).map((region) => region.region_id),
    [modelRegions.data?.regions],
  );
  const regionMemberships = useMeshRegionMembershipsResource(regionIds, {
    enabled: shouldLoadRuntimeMeshManifest(modelTabActive, sessionStatusData),
  });
  const modelMaterialFields = useModelMaterialFieldsResource({
    enabled: modelTabActive,
  });
  const modelCouplings = useModelCouplingsResource({ enabled: modelTabActive });
  const physicsGraph = usePhysicsGraphResource({ enabled: modelTabActive });
  const currentTransports = useCurrentTransportsResource({ enabled: modelTabActive });
  const meshSummary = useMeshSummaryResource({
    enabled: shouldLoadRuntimeMeshSummary(modelTabActive, sessionStatusData),
  });
  const activeBuild = useMeshBuildCurrent({
    enabled: shouldLoadRuntimeMeshBuild(modelTabActive, sessionStatusData),
  });
  const latestSuccessfulBuild = useMeshBuildLatestSuccessful({
    enabled: shouldLoadRuntimeMeshBuild(modelTabActive, sessionStatusData),
  });
  const manifest = useMeshSharedDomainManifestResource({
    enabled: shouldLoadRuntimeMeshManifest(
      modelTabActive || runtimeTabActive,
      modelTabActive ? sessionStatusData : runtimeSessionStatus.data,
    ) || (modelTabActive && unresolvedRuntimeFemPreview),
  });
  const qualityGates = useMeshSharedDomainQualityGatesResource({
    enabled: shouldLoadRuntimeMeshManifest(modelTabActive, sessionStatusData),
  });
  const realizedSizeFields = useMeshSharedDomainRealizedSizeFieldsResource({
    enabled: shouldLoadRuntimeMeshManifest(modelTabActive, sessionStatusData),
  });
  const stageExecution = useStageExecutionResource({
    enabled: shouldLoadRuntimeStageExecution(
      modelTabActive || runtimeTabActive,
      modelTabActive ? sessionStatusData : runtimeSessionStatus.data,
    ),
  });
  const sharedCommandResources = useMemo(() => ({
    [MESHING_BUILDS_CURRENT_PATH]: activeBuild.status === "ready" ? activeBuild.data : null,
    [MESHING_SHARED_DOMAIN_MANIFEST_PATH]: manifest.status === "ready" ? manifest.data : null,
    [SIMULATION_STAGES_EXECUTION_PATH]: stageExecution.status === "ready" ? stageExecution.data : null,
  }), [
    activeBuild.data,
    activeBuild.status,
    manifest.data,
    manifest.status,
    stageExecution.data,
    stageExecution.status,
  ]);
  const activeHysteresisStageId = useMemo(
    () => activeHysteresisStageIdFromExecution(stageExecution.data),
    [stageExecution.data],
  );
  const hysteresisExecutionTree = useHysteresisExecutionTreeResource(
    activeHysteresisStageId,
    {
      after: 3,
      before: 2,
      enabled: modelTabActive && Boolean(activeHysteresisStageId),
    },
  );
  const modelHasArtifacts =
    modelTabActive &&
    ((sessionStatusData?.resources.artifacts_revision ?? 0) > 0 ||
      (sessionStatusData?.resources.artifact_revision ?? 0) > 0);
  // Artifact revisions also change when authoring imports geometry. For the
  // Model tab, only fetch frequency-domain payloads listed in the catalog.
  const modelHasRuntimeResults = modelHasArtifacts;
  const frequencyDomainManifest = useFrequencyDomainManifestResource({
    enabled:
      frequencyDomainTabActive ||
      modelHasRuntimeResults ||
      modeVisualizationResourceActive,
  });
  const currentRun = useCurrentRunResource({
    enabled:
      modelHasRuntimeResults ||
      frequencyDomainTabActive ||
      Boolean(activeAnalysisFieldOverlay),
  });
  const commandQueue = useCommandQueueResource({ enabled: runtimeTabActive });
  const artifacts = useArtifactsResource({
    enabled: resultsResourceActive || modelHasArtifacts,
  });
  const fieldCatalog = useFieldCatalogResource({ enabled: resultsResourceActive });
  const tableCatalog = useTableListResource({ enabled: resultsResourceActive });
  const runtimeCommandIds = useMemo(
    () => (commandQueue.data?.commands ?? []).map((command) => command.command_id),
    [commandQueue.data?.commands],
  );
  const commandDetails = useRuntimeCommandDetailsResource(runtimeCommandIds, {
    enabled: runtimeTabActive,
  });
  const geometryValidation = useGeometryValidationResource({
    enabled: runtimeTabActive,
  });
  const platformCapabilities = usePlatformCapabilitiesResource({
    enabled: runtimeTabActive,
  });
  const platformHealth = usePlatformHealthResource({ enabled: runtimeTabActive });
  const solverProfile = useSolverProfileResource({ enabled: runtimeTabActive });
  const solverStatus = useSolverStatusResource({ enabled: runtimeTabActive });
  const currentRunId = currentRun.data?.run_id ?? null;
  const selectedResultRunId =
    selectedRef?.type === "frequency-domain" ? selectedRef.analysisRunId ?? null : null;
  const reconciledResultContextRunId = reconcileResultContextRunId({
    currentRunId,
    previousCurrentRunId: previousCurrentRunId.current,
    selectedRunId: resultContextRunId,
    selectedResultRunId,
  });
  const resolvedResultContextRunId = request
    ? request.run ?? currentRunId
    : reconciledResultContextRunId;
  const advertisedRunId = useSessionStatusSelector(
    (status) => status.data?.session ? status.data.run?.run_id ?? null : undefined,
    { enabled: resultsResourceActive },
  );
  const runSource = explorerRunSource(resolvedResultContextRunId, currentRunId, advertisedRunId);
  const viewingHistoricalRun = runSource === "historical";
  const effectiveResultsRunId = resolvedResultContextRunId ?? currentRunId;
  const focusFrameId = request
    ? explorerFrameId(request.nodeId, effectiveResultsRunId)
    : selectedRef?.type === "observation-frame" && selectedRef.runId === effectiveResultsRunId
      ? selectedRef.frameId : null;
  const framePages = useObservationFrameListPages({
    enabled:
      resultsResourceActive ||
      (modelHasRuntimeResults && Boolean(effectiveResultsRunId)),
    runId: effectiveResultsRunId,
    selectedFrameId: focusFrameId,
  });
  // An exact lookup avoids walking an unbounded page list on reload.
  const offPage = treeTab === "results" && framePages.hasMore && Boolean(focusFrameId) &&
    !framePages.data?.frames.some((frame) => frame.frame_id === focusFrameId);
  const linkedFrame = useObservationFrameResource(focusFrameId, { enabled: offPage });
  const observationFrames = useMemo(() => offPage ? {
    ...framePages,
    data: withSelectedExplorerFrame(framePages.data, focusFrameId, linkedFrame.data),
  } : framePages, [focusFrameId, framePages, linkedFrame.data, offPage]);
  const resultContextRun = useResultContextRunResource(
    viewingHistoricalRun ? resolvedResultContextRunId : null,
    { enabled: resultsResourceActive },
  );
  // Never substitute the live run while resolving a historical result.
  const resultsRun = viewingHistoricalRun ? resultContextRun : currentRun;
  const resultOwner = resultsRun.data?.run_id === effectiveResultsRunId ? resultsRun.data : null;
  const resultContextContractGaps = useMemo(
    () => viewingHistoricalRun && (resultContextRun.status === "error" ||
      (resultContextRun.status === "ready" && !resultOwner))
      ? ["Selected result run could not be loaded."]
      : [],
    [resultOwner, viewingHistoricalRun, resultContextRun.status],
  );
  const chooseResultRun = useCallback((runId: string | null) => {
    if (request) navigation.nav.cancelRestore(request.id);
    setExplorerResultContextRunId(runId);
  }, [navigation.nav, request]);
  const knownResultContextRunIds = [
    resultContextRunId,
    selectedResultRunId,
  ].filter((runId): runId is string => Boolean(runId));
  const overlayCommandContext = createCommandContext("explorer", kernel, {
    sourceDetail: "active-analysis-overlay-context",
  });
  const rebindCommand = kernel.commands.get(
    "analysis.frequency-domain.rebind-3d-overlay",
  );
  const rebindDisabledReason = rebindCommand
    ? rebindCommand.disabledReason?.(overlayCommandContext) ?? null
    : "Analysis overlay rebind command is unavailable.";
  const publishedModelFrequencyResources = useMemo(
    () => publishedExplorerFrequencyResources(artifacts.data),
    [artifacts.data],
  );
  const frequencyDomainSpectrum = useFrequencyDomainEigenSpectrumResource({
    enabled:
      treeTab === "results" ||
      modeVisualizationResourceActive ||
      (modelHasArtifacts && publishedModelFrequencyResources.has(ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH)),
  });
  const analysisDefinitions = usePostprocessingDefinitionsResource({
    enabled: treeTab === "results",
  });
  const analysisDatasetCatalog = useAnalysisResultDatasetCatalogResource(effectiveResultsRunId, {
    enabled:
      treeTab === "results" ||
      (modelHasRuntimeResults && Boolean(effectiveResultsRunId)),
  });
  const frequencyDomainBranches = useFrequencyDomainEigenBranchesResource({
    enabled: treeTab === "results",
  });
  const frequencyDomainDispersion = useFrequencyDomainEigenDispersionResource({
    enabled: treeTab === "results" ||
      (modelHasArtifacts && publishedModelFrequencyResources.has(ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH)),
  });
  const frequencyDomainResponseSweep = useFrequencyDomainResponseSweepResource({
    enabled:
      treeTab === "results" ||
      modeVisualizationResourceActive ||
      (modelHasArtifacts && publishedModelFrequencyResources.has(ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH)),
  });
  const runtimeSnapshot = useMemo(
    () => runtimeExplorerSnapshotFromResources({
      artifacts: runtimeResourceSnapshot(artifacts),
      commandDetails: runtimeResourceSnapshot(commandDetails),
      commandQueue: runtimeResourceSnapshot(commandQueue),
      currentRun: runtimeResourceSnapshot(currentRun),
      fieldCatalog: runtimeResourceSnapshot(fieldCatalog),
      frequencyDomainManifest: runtimeResourceSnapshot(frequencyDomainManifest),
      geometryValidation: runtimeResourceSnapshot(geometryValidation),
      meshManifest: runtimeResourceSnapshot(manifest),
      platformCapabilities: runtimeResourceSnapshot(platformCapabilities),
      platformHealth: runtimeResourceSnapshot(platformHealth),
      sessionStatus: runtimeSessionStatus,
      solverProfile: runtimeResourceSnapshot<SolverProfileResource>({
        ...solverProfile,
        data: solverProfile.data ?? null,
      }),
      solverStatus: runtimeResourceSnapshot(solverStatus),
      stageExecution: runtimeResourceSnapshot(stageExecution),
      tableCatalog: runtimeResourceSnapshot(tableCatalog),
    }),
    [
      artifacts,
      commandDetails,
      commandQueue,
      currentRun,
      fieldCatalog,
      frequencyDomainManifest,
      geometryValidation,
      manifest,
      platformCapabilities,
      platformHealth,
      runtimeSessionStatus,
      solverProfile,
      solverStatus,
      stageExecution,
      tableCatalog,
    ],
  );
  const planarMonitorTargetCapabilities = useMemo(
    () => planarMonitorTargetCapabilitiesFromResources({
      discretization: modelDiscretization,
      fdmMembership: fdmRegionMembership,
      femTopologyReady: manifest.status === "ready" && manifest.data !== null,
      regions: modelRegions,
      scene: modelResource,
    }),
    [
      fdmRegionMembership,
      manifest.data,
      manifest.status,
      modelRegions,
      modelResource,
      modelDiscretization,
    ],
  );

  useEffect(() => {
    runtimeExplorerDetailStore.publish([
      ...runtimeSnapshot.resources,
      ...runtimeSnapshot.jobs,
      ...runtimeSnapshot.diagnostics,
    ]);
  }, [runtimeSnapshot]);

  useEffect(() => () => runtimeExplorerDetailStore.clear(), []);

  const baseNodes = useMemo(() => {
    let domainPresentation = null as ReturnType<typeof buildDomainPresentation> | null;
    let domainPresentationStatus = domainMeta.status;
    if (domainMeta.data) {
      try {
        const authoredFdmRole =
          domainMeta.data.discretization.toLowerCase() === "fdm"
            ? deriveAuthoredFdmUniverseOutsideMagneticSupport({
                domainBounds: domainMeta.data.bounds,
                objects: modelResource.data?.objects,
              })
            : null;
        domainPresentation = buildDomainPresentation({
          domainMeta: domainMeta.data,
          fdmMembership: fdmRegionMembership.data,
          fdmMembershipStatus: fdmRegionMembership.status,
          universeOutsideMagneticSupport: authoredFdmRole,
        });
      } catch {
        // Keep DomainMeta's discretization visible to the Explorer. A failed
        // derived presentation must never fall through to FEM controls.
        domainPresentationStatus = "error";
      }
    }
    const modelSnapshot = modelTreeSnapshotWithHysteresisExecutionTree(
      modelTreeSnapshotWithStageExecution(
        modelTreeSnapshotFromScene(modelResource.data, {
          couplings: modelCouplings.data,
          materialFields: modelMaterialFields.data,
          regions: modelRegions.data,
          regionMemberships: regionMemberships.data,
          // The graph resource is authoritative for electrical module
          // presence. While it is unresolved, the builder shows one
          // diagnostic node and never falls back to family list rows.
          physicsGraph: physicsGraph.data,
          physicsGraphStatus: physicsGraph.status,
          meshManifest: manifest.data,
          domainMeta: domainMeta.data,
          fdmMultilayerLayout: fdmMultilayerLayout.data,
          fdmMultilayerLayoutStatus: fdmMultilayerLayout.status,
          domainDiscretization: modelDiscretization,
          domainPresentationStatus,
          domainPresentation,
        }),
        stageExecution.data,
      ),
      hysteresisExecutionTree.data,
    );
    const activeBuildStatus = resolveMeshBuildStatusLabel(
      record(activeBuild.data?.active_build),
      normalizeMeshPipelineStatus(activeBuild.data?.mesh_pipeline_status),
    );
    const latestSuccessfulBuildRecord = record(
      latestSuccessfulBuild.data?.last_success,
    );
    const latestBuildProvenance = record(latestSuccessfulBuildRecord?.provenance);
    const modelResourceRecord = record(modelResource.data);
    const semanticTargetCatalog = buildSemanticRenderTargetCatalog({
      parts: semanticRenderTargetCarriersFromManifest(manifest.data),
      sceneObjectIds: new Set(
        (modelSnapshot.objects ?? []).map((object) => object.id),
      ),
    });
    const currentSceneRevision = modelResource.status === "ready"
      ? revisionValue(modelResourceRecord?.revision ?? modelResourceRecord?.scene_revision)
      : null;
    const currentManifestParts = Array.isArray(manifest.data?.mesh_parts)
      ? manifest.data.mesh_parts
      : null;
    const manifestSceneRevision = revisionValue(
      manifest.data?.validated_for_scene_revision ?? manifest.data?.source_scene_revision,
    );
    const sceneRevisionMatches = currentSceneRevision !== null &&
      manifestSceneRevision !== null &&
      String(currentSceneRevision) === String(manifestSceneRevision);
    const topologyIdentityMatches = matchesAirboxTopologyIdentity(
      sessionStatusData,
      manifest.data,
    );
    const outerBoundaryEvidenceStatus: NonNullable<
      ModelTreeMeshSnapshot["outerBoundaryEvidenceStatus"]
    > = manifest.status === "error" || modelResource.status === "error"
      ? "error"
      : manifest.status === "stale" || modelResource.status === "stale"
        ? "stale"
        : manifest.status === "loading" || modelResource.status === "loading"
          ? "loading"
          : manifest.status === "ready" && modelResource.status === "ready"
            ? currentSceneRevision !== null && manifestSceneRevision !== null &&
                !sceneRevisionMatches
              ? "stale"
              : topologyIdentityMatches && sceneRevisionMatches && currentManifestParts !== null
                ? "verified"
                : "unknown"
            : "unknown";
    const outerBoundaryPartCount = outerBoundaryEvidenceStatus === "verified" &&
      currentManifestParts !== null
      ? currentManifestParts.filter(isUniverseOuterBoundaryCarrier).length
      : null;
    const mesh: ModelTreeMeshSnapshot = {
      activeBuildStatus: meshPipelineStatusIsActive(activeBuildStatus)
        ? activeBuildStatus
        : null,
      buildRevision: activeBuild.data?.revision,
      domainMeshMode: manifest.data?.domain_mesh_mode,
      generationId: manifest.data?.generation_id,
      latestBuildSourceSceneRevision:
        revisionValue(
          latestBuildProvenance?.scene_revision ??
            latestSuccessfulBuildRecord?.source_scene_revision,
        ),
      latestBuildStatus: stringValue(latestSuccessfulBuildRecord?.status),
      lastError:
        activeBuild.data?.last_build_error ??
        latestSuccessfulBuild.data?.last_build_error,
      manifestSourceSceneRevision: manifest.data?.source_scene_revision,
      manifestValidatedSceneRevision: manifest.data?.validated_for_scene_revision,
      meshName: manifest.data?.mesh_name,
      meshRevision: meshSummary.data?.revision ?? manifest.data?.revision,
      objectSegmentCount: manifest.data?.object_segments?.length ?? null,
      outerBoundaryEvidenceStatus,
      outerBoundaryPartCount,
      partCount: manifest.data?.mesh_parts?.length ?? null,
      qualityStatus: qualityStatus(qualityGates.data?.gates),
      realizedSizeFieldCount:
        realizedSizeFields.data?.realized_size_fields?.fields?.length ?? null,
      regionCount: manifest.data?.regions?.length ?? null,
      sourceSceneRevision: revisionValue(modelResourceRecord?.revision),
      visualizationPartFallbacks: semanticTargetCatalog.entries
        .flatMap((entry) =>
          entry.targetKind === "part"
            ? entry.carrierIds.slice(0, 1).map((carrierId) => ({
            id: carrierId,
            label: entry.label,
            visualizationTargetId: entry.targetId,
              }))
            : [],
        ),
    };
    const objects = modelSnapshot.objects?.flatMap((object) =>
      isVisualizationAirboxIdentity(object)
        ? []
        : [{
            ...object,
            extensions: resolveActiveObjectExtensionExplorerItems(
              object.id,
              objectExtensionActivation,
            ),
            textureLoadEnabled: textureLoadObjectIds.has(object.id),
          }],
    );
    const femAirbox =
      modelDiscretization === "fem"
        ? resolveCurrentFemAirboxEvidence({
            currentMeshRevision: sessionStatusData?.resources.mesh_revision ?? null,
            manifest: { data: manifest.data, status: manifest.status },
            policy: {
              data: universeMeshPolicy.data,
              status: universeMeshPolicy.status,
            },
            scene: { data: modelResource.data, status: modelResource.status },
            summary: { data: meshSummary.data, status: meshSummary.status },
          })
        : null;
    const baseNodes =
      treeTab === "live-charts" ||
      treeTab === "helper" ||
      treeTab === "errors" ||
      treeTab === "script-outline" ||
      treeTab === "session-files"
        ? []
        : treeTab === "model"
        ? buildModelTree(
            {
              ...modelSnapshot,
              airbox: femAirbox,
              crossSections,
              mesh,
              objects,
              domainPresentation,
            },
            {
              apiBaseUrl,
              activeSessionId,
              sessionScopeKey,
              activeAnalysisFieldOverlay,
              analysisDatasets: analysisDatasetCatalog.data?.items ?? null,
              artifacts: runtimeSnapshot.source.artifacts,
              currentRun: currentRun.data,
              currentTransports: currentTransports.data,
              frozenSpins: frozenSpins.data,
              scene: modelResource.data,
              frequencyDomainDispersion: frequencyDomainDispersion.data,
              frequencyDomainManifest: frequencyDomainManifest.data,
              frequencyDomainResponseSweep: frequencyDomainResponseSweep.data,
              frequencyDomainSpectrum: frequencyDomainSpectrum.data,
              observationFrames: runtimeResourceSnapshot(observationFrames),
              planarMonitorDraft,
              planarMonitors: planarMonitors.data,
              planarMonitorTargetCapabilities,
            },
          )
        : buildExplorerTree(treeTab, {
              apiBaseUrl,
              activeSessionId,
              sessionScopeKey,
              activeAnalysisFieldOverlay,
              analysisDefinitions: analysisDefinitions.data?.definitions ?? null,
              analysisDatasets: analysisDatasetCatalog.data?.items ?? null,
              // Session catalogs do not certify historical ownership.
              artifacts: viewingHistoricalRun ? undefined : runtimeSnapshot.source.artifacts,
              resultContextContractGaps,
              resultContextRunId: effectiveResultsRunId,
              frequencyDomainBranches: frequencyDomainBranches.data,
              frequencyDomainDispersion: frequencyDomainDispersion.data,
              frequencyDomainManifest: frequencyDomainManifest.data,
              frequencyDomainResponseMap: frequencyDomainResponseSweep.data,
              frequencyDomainResponseSweep: frequencyDomainResponseSweep.data,
              frequencyDomainSpectrum: frequencyDomainSpectrum.data,
              fieldCatalog: runtimeSnapshot.source.fieldCatalog,
              observationFrames: runtimeResourceSnapshot(observationFrames),
              pinnedObservationFrameId:
                pinnedObservationSource && pinnedObservationSource.runId === effectiveResultsRunId
                  ? pinnedObservationSource.frameId
                  : null,
              pinnedQuickChart,
              tableCatalog: viewingHistoricalRun ? undefined : runtimeSnapshot.source.tableCatalog,
              currentRun: resultOwner,
          }, runtimeSnapshot);
    return baseNodes;
  }, [
    activeBuild.data,
    latestSuccessfulBuild.data,
    treeTab,
    apiBaseUrl,
    activeSessionId,
    sessionScopeKey,
    analysisDatasetCatalog.data,
    analysisDefinitions.data,
    crossSections,
    currentTransports.data,
    frozenSpins.data,
    manifest.data,
    manifest.status,
    meshSummary.data,
    meshSummary.status,
    modelResource.data,
    modelResource.status,
    domainMeta.data,
    domainMeta.status,
    fdmMultilayerLayout.data,
    fdmMultilayerLayout.status,
    universeMeshPolicy.data,
    universeMeshPolicy.status,
    sessionStatusData,
    modelDiscretization,
    fdmRegionMembership.data,
    fdmRegionMembership.status,
    modelCouplings.data,
    modelMaterialFields.data,
    modelRegions.data,
    planarMonitorDraft,
    planarMonitors.data,
    planarMonitorTargetCapabilities,
    physicsGraph.data,
    physicsGraph.status,
    regionMemberships.data,
    stageExecution.data,
    hysteresisExecutionTree.data,
    textureLoadObjectIds,
    objectExtensionActivation,
    activeAnalysisFieldOverlay,
    qualityGates.data,
    realizedSizeFields.data,
    frequencyDomainBranches.data,
    frequencyDomainDispersion.data,
    frequencyDomainManifest.data,
    frequencyDomainResponseSweep.data,
    frequencyDomainSpectrum.data,
    pinnedQuickChart,
    pinnedObservationSource,
    observationFrames,
    resultContextContractGaps,
    effectiveResultsRunId,
    currentRun.data,
    resultOwner,
    viewingHistoricalRun,
    runtimeSnapshot,
  ]);

  // Only wait on the tree being restored. Hooks disabled by the lane or by
  // missing capabilities stay idle and must not block the rest of the UI.
  const loadingTarget = Boolean(request?.nodeId) && (
    treeTab === "model"
      ? modelResource.sessionScopeKey !== sessionScopeKey || modelResource.status === "idle" ||
        explorerResourceLoading(modelResource) ||
        (request?.nodeId?.startsWith("model:study:") &&
          [stageExecution, hysteresisExecutionTree].some(explorerResourceLoading)) ||
        (request?.nodeId?.startsWith("model:results:") &&
          [stageExecution, currentRun, artifacts, analysisDatasetCatalog].some(explorerResourceLoading)) ||
        [
          modelRegions, modelMaterialFields, modelCouplings, physicsGraph, currentTransports,
          frozenSpins, planarMonitors, domainMeta, fdmMultilayerLayout, universeMeshPolicy,
          fdmRegionMembership, manifest, meshSummary, regionMemberships,
        ].some(explorerResourceLoading)
      : treeTab === "results"
        ? runSource === "pending" ||
          (Boolean(request?.run) && resultsRun.status === "idle") || [
            currentRun, resultsRun, artifacts, tableCatalog, analysisDatasetCatalog, analysisDefinitions,
            frequencyDomainManifest, frequencyDomainBranches, frequencyDomainSpectrum,
            frequencyDomainDispersion, frequencyDomainResponseSweep, observationFrames, linkedFrame,
          ].some(explorerResourceLoading)
        : treeTab === "jobs" &&
          [currentRun, commandQueue, commandDetails, stageExecution].some(explorerResourceLoading)
  );
  const revision = resolveSceneResourceRevision(modelResource.data);
  const rememberRestoredSelection = useCallback((nodeId: string | null, path: string[] | null) => {
    previousSelectedNodeId.current = nodeId;
    // URL navigation has already handled expansion, including explicit collapses.
    lastRevealedSelectionPath.current = path
      ? JSON.stringify([modelResource.sessionScopeKey, activeTab, path])
      : null;
  }, [activeTab, modelResource.sessionScopeKey]);
  useExplorerSelectionNavigation(navigation, {
    baseNodes,
    loading: loadingTarget,
    onSelectionRestored: rememberRestoredSelection,
    resultContextRunId: effectiveResultsRunId,
    resultsRunId: resultOwner?.run_id,
    sceneRevision: revision === null ? null : String(revision),
    selectedNodeId,
  });

  const nodes = useMemo(
    () => treeTab === activeTab ? filterExplorerNodes(baseNodes, filterText, selectedNodeId) : [],
    [activeTab, baseNodes, filterText, selectedNodeId, treeTab],
  );
  // The Inspector shows the selected node's full tree path.
  useEffect(() => {
    if (restoring || (selectedNodeId && !selectedNodeId.startsWith(treeTab + ":"))) return;
    publishExplorerNodePath(baseNodes, selectedNodeId);
  }, [baseNodes, restoring, selectedNodeId, treeTab]);

  useEffect(() => {
    previousCurrentRunId.current = currentRunId;
    if (
      (resolvedResultContextRunId || request) &&
      resultContextRunId !== resolvedResultContextRunId
    ) {
      setExplorerResultContextRunId(resolvedResultContextRunId);
    }
  }, [currentRunId, request, resolvedResultContextRunId, resultContextRunId]);

  useAnalysisFieldOverlayResultContext(
    kernel.analysisFieldOverlay,
    resolvedResultContextRunId,
  );

  useEffect(() => {
    if (activeTab !== "model") return;
    ensureExplorerModelObjectDefaults(
      nodes.flatMap((node) => node.kind === "object.root" ? [node.id] : []),
    );
  }, [activeTab, nodes]);

  useEffect(() => {
    if (restoring) return;
    const previous = previousSelectedNodeId.current;
    previousSelectedNodeId.current = selectedNodeId;
    if (
      shouldAutoRevealModelTab(previous, selectedNodeId, activeTab, {
        activeViewportMainModuleId,
        selectedRefType: selectedRef?.type ?? null,
      })
    ) {
      setExplorerActiveTab("model");
    }
  }, [activeTab, activeViewportMainModuleId, restoring, selectedNodeId, selectedRef?.type]);

  useEffect(() => {
    if (restoring) return;
    const path = selectedNodeId ? findExplorerNodePath(nodes, selectedNodeId) : null;
    if (!selectedNodeId || !path) {
      lastRevealedSelectionPath.current = null;
      return;
    }
    const revealKey = JSON.stringify([modelResource.sessionScopeKey, activeTab, path]);
    // Resource refreshes must not undo an explicit collapse of the selected path.
    if (lastRevealedSelectionPath.current === revealKey) return;
    lastRevealedSelectionPath.current = revealKey;
    revealExplorerNode(activeTab, selectedNodeId, path.slice(0, -1));
  }, [activeTab, modelResource.sessionScopeKey, nodes, restoring, selectedNodeId]);

  useEffect(() => {
    if (restoring || activeTab !== "results" || explorerResourceLoading(linkedFrame)) return;
    const currentNode = resolveCurrentExplorerSelectionNode(
      nodes,
      selectedNodeId,
      selectedRef,
      baseNodes,
    );
    if (!currentNode) {
      if (
        selectedRef?.type === "postprocessing" ||
        selectedRef?.type === "observation-frame"
      ) {
        kernel.selection.clear("explorer");
      }
      return;
    }
    const currentRef = selectionRefFromNode(currentNode);
    if (selectionRefEquals(selectedRef, currentRef)) return;
    selectExplorerNode(kernel, currentNode, "explorer");
  }, [activeTab, baseNodes, kernel, linkedFrame, nodes, restoring, selectedNodeId, selectedRef]);

  useEffect(() => {
    if (restoring || !modelTabActive || selectedRef?.type !== "scene-object" ||
      selectedRef.kind !== "object.root") {
      parentWithoutAbsorbingBoundary.current = null;
      return;
    }
    if (modelResource.status !== "ready") return;
    const parent = resolveCurrentExplorerSelectionNode(baseNodes, selectedRef.nodeId, selectedRef);
    const key = JSON.stringify([modelResource.sessionScopeKey, selectedRef.nodeId]);
    const wasAbsent = parentWithoutAbsorbingBoundary.current === key;
    parentWithoutAbsorbingBoundary.current = null;
    if (!parent) return;
    if (!parent.children?.some((node) => node.kind === "object.absorbing-boundary")) {
      parentWithoutAbsorbingBoundary.current = key;
    } else if (wasAbsent) {
      expandExplorerNodes("model", [parent.id]);
    }
  }, [baseNodes, modelResource.sessionScopeKey, modelResource.status, modelTabActive, restoring, selectedRef]);

  useEffect(() => {
    if (restoring || !modelTabActive || !selectedNodeId) return;
    const boundarySelected = selectedRef?.type === "scene-object" &&
      selectedRef.kind === "object.absorbing-boundary";
    if (boundarySelected && modelResource.status !== "ready") return;
    if (!boundarySelected && selectedRef?.type !== "airbox") return;
    const currentNode = resolveCurrentExplorerSelectionNode(
      baseNodes,
      selectedNodeId,
      selectedRef,
      baseNodes,
    );
    if (!currentNode) {
      if (boundarySelected) kernel.selection.clear("explorer");
      return;
    }
    if (!boundarySelected && !currentNode.kind.startsWith("airbox.")) return;
    const currentRef = selectionRefFromNode(currentNode);
    if (selectionRefEquals(selectedRef, currentRef)) return;
    selectExplorerNode(kernel, currentNode, "explorer");
  }, [baseNodes, kernel, modelResource.status, modelTabActive, restoring, selectedNodeId, selectedRef]);

  useEffect(() => {
    const unsubscribe = subscribeExplorerTextureLoadNodeRequested(
      kernel.bus,
      (event) => {
        activateTextureLoadNode(event.objectId);
        kernel.selection.set(
          {
            kind: "object.magnetic-texture.load",
            label: "Load texture",
            nodeId: `model:object:${event.objectId}:magnetic-texture:load`,
            objectId: event.objectId,
            ref: {
              kind: "object.magnetic-texture.load",
              nodeId: `model:object:${event.objectId}:magnetic-texture:load`,
              objectId: event.objectId,
              type: "scene-object",
              visualizationTargetId: `object:${event.objectId}`,
            },
          },
          event.source,
        );
      },
    );
    return unsubscribe;
  }, [kernel.bus, kernel.selection]);

  useEffect(() => {
    return kernel.bus.subscribe("explorer:tab-requested", ({ tab }) => {
      setExplorerActiveTab(tab);
    });
  }, [kernel.bus]);

  const activeRibbonTab = useLayoutSelector((layout) => layout.activeModuleTab);
  const previousRibbonTabRef = useRef(activeRibbonTab);
  useEffect(() => {
    const previousTab = previousRibbonTabRef.current;
    previousRibbonTabRef.current = activeRibbonTab;
    if (!restoring && activeRibbonTab === "results" && previousTab !== "results") {
      if (kernel.commands.get("explorer.activate-tab")) {
        void kernel.commands.execute(
          "explorer.activate-tab",
          createCommandContext("explorer", kernel, { input: { tab: "results" } }),
        );
      } else {
        setExplorerActiveTab("results");
      }
    }
  }, [activeRibbonTab, kernel, restoring]);

  useEffect(() => {
    if (crossSectionExpansionIds.length === 0) return;
    expandExplorerNodes("model", crossSectionExpansionIds);
  }, [crossSectionExpansionIds]);

  return (
    <WorkspaceRenderProfiler id="ExplorerModule">
      <section className="fm-explorer" aria-label="Explorer">
        <ExplorerTabBar activeTab={activeTab} />
        {activeTab === "helper" ? (
          <ExplorerHelperPanel kernel={kernel} />
        ) : activeTab === "errors" ? (
          <ExplorerErrorsPanel />
        ) : activeTab === "script-outline" ? (
          <ScriptOutlinePanel kernel={kernel} />
        ) : activeTab === "session-files" ? (
          <SessionFilesPanel kernel={kernel} />
        ) : activeTab === "live-charts" ? (
          <LiveChartSignalBrowser
            onOpenLiveCharts={() => {
              if (kernel.commands.get("live-charts.open")) {
                void kernel.commands.execute(
                  "live-charts.open",
                  createCommandContext("explorer", kernel, {
                    sourceDetail: "explorer-live-charts-tab",
                  }),
                );
              } else {
                kernel.layout.setActiveViewportMainModule("live-charts");
                kernel.layout.setFocusedSlot("viewport-main");
              }
            }}
          />
        ) : (
          <>
            {activeTab === "results" ? (
              <>
                <ResultContextSelector
                  currentRunId={currentRunId}
                  knownRunIds={knownResultContextRunIds}
                  onChange={chooseResultRun}
                  selectedRunId={resolvedResultContextRunId}
                />
                <StudyResultHistory runId={viewingHistoricalRun ? resolvedResultContextRunId ?? undefined : undefined}
                  onPreviewRun={chooseResultRun} />
              </>
            ) : null}
            <AnalysisFieldOverlayContextNotice
              context={analysisFieldOverlayContext}
              onClear={() => {
                void kernel.commands.execute(
                  "analysis.frequency-domain.clear-3d-overlay",
                  overlayCommandContext,
                );
              }}
              onRebind={() => {
                void kernel.commands.execute(
                  "analysis.frequency-domain.rebind-3d-overlay",
                  overlayCommandContext,
                );
              }}
              rebindDisabledReason={rebindDisabledReason}
            />
            {/* Tree actions share the filter row instead of a separate footer row. */}
            <div className="fm-explorer-filter-row">
              <label className="fm-explorer-filter">
                <Search size={13} aria-hidden="true" className="fm-explorer-filter__search-icon" />
                <input
                  aria-label="Filter explorer"
                  value={filterText}
                  onChange={(event) => setExplorerFilterText(event.target.value)}
                  placeholder="Filter nodes…"
                  type="search"
                />
              </label>
              <div aria-label="Explorer tree actions" className="fm-explorer-toolbar" role="group">
                <button
                  className="fm-explorer-toolbar__action"
                  aria-label="Expand all explorer nodes"
                  title="Expand All"
                  type="button"
                  onClick={() => {
                    expandExplorerNodes(activeTab, collectExplorerNodeIds(nodes));
                  }}
                >
                  <ChevronsUpDown size={13} aria-hidden="true" />
                </button>
                <button
                  className="fm-explorer-toolbar__action"
                  aria-label="Collapse all explorer nodes"
                  title="Collapse All"
                  type="button"
                  onClick={() => {
                    collapseExplorerNodes(activeTab, collectExplorerNodeIds(nodes));
                  }}
                >
                  <ChevronsDownUp size={13} aria-hidden="true" />
                </button>
                <button
                  className="fm-explorer-toolbar__action"
                  aria-label="Reset explorer filter and expand nodes"
                  title="Reset filter and expand nodes"
                  type="button"
                  onClick={() => {
                    setExplorerFilterText("");
                    expandExplorerNodes(activeTab, collectExplorerNodeIds(nodes));
                  }}
                >
                  <RefreshCw size={13} aria-hidden="true" />
                </button>
              </div>
            </div>
            <ExplorerTreeView
              activeNodeId={selectedNodeId}
              expandedIds={expandedIds}
              keyboardRowId={keyboardRow}
              kernel={kernel}
              moduleId={moduleId}
              nodes={nodes}
              restoring={restoring}
              sceneResourceData={
                modelResource.status === "ready" ? modelResource.data : null
              }
              sessionScopeKey={sessionScopeKey}
              sharedCommandResources={sharedCommandResources}
              tabId={activeTab}
            />
            {activeTab === "results" && observationFrames.status !== "idle" ? (
              <div className="flex flex-wrap items-center gap-2 px-2 py-1" role="group" aria-label="State snapshots" aria-busy={observationFrames.loading}>
                {observationFrames.error || observationFrames.refreshError ? (
                  <p className="m-0 w-full break-words text-fm-help" role="alert">
                    {(observationFrames.error ?? observationFrames.refreshError)?.message}
                  </p>
                ) : observationFrames.loading ? (
                  <p className="m-0 w-full text-fm-help" role="status">Loading state snapshots…</p>
                ) : null}
                <Button disabled={observationFrames.loading} onClick={observationFrames.refetch} size="sm" type="button">
                  Refresh snapshots
                </Button>
                {observationFrames.error || observationFrames.refreshError ? (
                  <Button onClick={observationFrames.retry} size="sm" type="button">Retry snapshots</Button>
                ) : observationFrames.hasMore ? (
                  <Button disabled={observationFrames.loading} onClick={observationFrames.loadMore} size="sm" type="button">
                    Load more snapshots
                  </Button>
                ) : null}
              </div>
            ) : null}
          </>
        )}
      </section>
    </WorkspaceRenderProfiler>
  );
}

function activeHysteresisStageIdFromExecution(
  stageExecution: ReturnType<typeof useStageExecutionResource>["data"],
): string | null {
  if (stageExecution?.active_stage_kind !== "hysteresis") return null;
  const activeIndex = stageExecution.active_stage_index;
  const activeStage = stageExecution.stages.find((stage) =>
    typeof activeIndex === "number" ? stage.index === activeIndex : false,
  ) ?? stageExecution.stages.find((stage) => stage.status === "running");
  return typeof activeStage?.stage_id === "string" ? activeStage.stage_id : null;
}
