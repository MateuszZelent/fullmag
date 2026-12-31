"use client";

import { restoreMeshHistoryToDraft } from "@/kernel/authoring/meshBuildHistoryRestore";

import { useCallback, useEffect, useMemo } from "react";

import type { JsonObject, LiveStatusResource, MeshSharedDomainManifestResource } from "@/kernel/api/apiTypes";
import { createCommandContext } from "@/kernel/commands/commandContext";
import {
  MESH_CAPABILITIES_RESOURCE_KEY,
  useMeshBuildCurrent,
  useMeshBuildHistoryResource,
  useMeshBuildLatestSuccessful,
  useMeshCapabilitiesResource,
  useMeshSemanticsResource,
  useMeshSharedDomainManifestResource,
  useMeshSharedDomainQualityGatesResource,
  useMeshSharedDomainQualityResource,
  useMeshSharedDomainRealizedSizeFieldsResource,
  useMeshSharedDomainReportResource,
  useMeshSummaryResource,
  useMeshUniverseQualityResource,
  useMeshUniverseReportResource,
  useSceneResource,
} from "@/kernel/resources/geometryLifecycleResources";
import {
  shouldLoadRuntimeMeshBuild,
  shouldLoadRuntimeMeshManifest,
  shouldLoadRuntimeMeshSummary,
} from "@/kernel/resources/studyRuntimeResources";
import {
  projectFlatActiveLaneDiscretization,
  resolveSessionDiscretization,
} from "@/kernel/resources/sessionDiscretization";
import { useKernel } from "@/kernel/KernelContext";
import type { SessionDiscretizationCapabilitiesProjection } from "@/kernel/resources/sessionDiscretization";
import {
  SESSION_STATUS_RESOURCE_KEY,
  useSessionStatusSelector,
} from "@/kernel/resources/useSessionStatus";
import type { ResourceStatus } from "@/kernel/resources/resourceTypes";
import {
  normalizeMeshPipelineStatus,
  resolveMeshBuildStatusLabel,
} from "@/shared/domain/mesh/buildPipeline";
import {
  normalizeMeshBuildHistory,
  type MeshBuildHistoryEntry,
} from "@/shared/domain/mesh/meshBuildHistory";
import { resolveMeshBuildFreshness } from "@/shared/domain/mesh/meshBuildFreshness";
import {
  type MeshPolicyDiffRow,
  diffMeshPolicies,
} from "@/shared/domain/mesh/meshPolicyDiff";
import {
  resolveMeshEditorCapabilities,
  type MeshEditorCapabilityModel,
} from "@/shared/domain/mesh/meshEditorCapabilityModel";
import { currentQualityGeneration, resolveMeshQualityRefinementState } from "@/shared/domain/mesh/meshQualityRefinement";
import { MESHING_SHARED_DOMAIN_MANIFEST_PATH } from "@/kernel/api/apiPaths";
import {
  type MeshQualityHeatmapMetricId,
  normalizeMeshQualityStatistics,
  type MeshWorstElement,
} from "@/shared/domain/mesh/qualityStatistics";

import type { InspectorPanelProps } from "../../inspectorTypes";
import {
  resolveMeshInspectorLane,
  type MeshInspectorLane,
} from "../fdmMeshInspectorModel";
import {
  asRecord,
  firstRecord,
  formatValue,
  nestedRecord,
  recordField,
} from "../MeshResourceView";
import type { MeshSizeDistributionHoverBin } from "../MeshQualityChart";
import { emitMeshSizeHistogramHover } from "../meshSizeHistogramHover";
import { resolveMixedCertificateQualityPresentation, type MixedCertificateQualityPresentation } from "./MeshQualityGatesSection.model";
import { resolveMixedTopologyPresentation, type MixedTopologyPresentation } from "./MixedTopologyProvenanceSection.model";

export type MeshDetailsLane = MeshInspectorLane;

export const resolveMeshDetailsLane = resolveMeshInspectorLane;

export function shouldLoadMeshDetailsFemResources(
  lane: MeshDetailsLane,
  enabled: boolean,
): boolean {
  return lane === "fem" && enabled;
}

type MeshDetailsRuntimeStatus = {
  capabilities: Pick<LiveStatusResource["capabilities"], "explicit_topology"> &
    SessionDiscretizationCapabilitiesProjection;
  domain: Pick<LiveStatusResource["domain"], "discretization" | "generation_id">;
  resources: Pick<
    LiveStatusResource["resources"],
    "domain_generation_id" | "mesh_build_revision" | "mesh_revision"
  >;
};

export interface MeshDetailsModel {
  activeBuildRevision: unknown;
  activeBuildStatus: string;
  buildHistoryEntries: ReturnType<typeof normalizeMeshBuildHistory>;
  buildMode: unknown;
  buildStatus: string;
  sharedDomainBuildDisabledReason: string | null;
  capabilitiesData: unknown;
  editorCapabilities: MeshEditorCapabilityModel;
  capabilitiesStatus: string;
  fallbacks: readonly string[] | null | undefined;
  gateRows: Array<{ id: string; status: string; value: string }>;
  latestBuildJson: unknown;
  meshBuildReport: unknown;
  latestSuccessAvailable: boolean;
  lane: MeshDetailsLane;
  lastBuildError: unknown;
  manifest: MeshSharedDomainManifestResource | null | undefined;
  manifestStatus: string;
  meshFreshness: string;
  meshIsStale: boolean;
  meshRevision: unknown;
  meshSourceSceneRevision: number | null;
  meshStatistics: unknown;
  meshSummary: Record<string, unknown> | null;
  mixedTopology: MixedTopologyPresentation;
  mixedCertificateQuality: MixedCertificateQualityPresentation;
  objectPolicyCount: number;
  operationStatuses: readonly unknown[];
  policyDiffRows: MeshPolicyDiffRow[];
  qualityRefinementState: ReturnType<typeof resolveMeshQualityRefinementState>;
  qualityStatistics: ReturnType<typeof normalizeMeshQualityStatistics>;
  retainedArtifact: RetainedMeshArtifactPresentation | null;
  sceneRevision: number | null;
  semanticLayers: string;
  semanticsData: unknown;
  sharedQualityData: unknown;
  sharedQualityStatus: string;
  sharedReportData: unknown;
  sizeFieldKinds: readonly string[] | null | undefined;
  sizeFields: readonly unknown[];
  summaryStatus: string;
  targetCount: number;
  thinFilmDiagnostics: readonly unknown[];
  title: string;
  universeQualityData: unknown;
  universeReportData: unknown;
  onBuildSharedDomain: () => void;
  onHoverSizeDistributionBin: (bin: MeshSizeDistributionHoverBin | null) => void;
  onOpenBuildDetails: () => void;
  onRefineWorstElement: () => void;
  onRestoreBuildToDraft: (entry: MeshBuildHistoryEntry) => void;
  onSelectMetric: (metric: MeshQualityHeatmapMetricId) => void;
  onSelectWorstElement: (element: MeshWorstElement) => void;
}

export interface RetainedMeshArtifactPresentation {
  buildId: string | null;
  generationId: string | null;
  meshId: string | null;
  meshName: string | null;
  meshRevision: number | null;
  sourceSceneRevision: number | null;
  state: "identity-unavailable" | "retained";
}

function selectMeshDetailsRuntimeStatus(status: {
  data: LiveStatusResource | null;
}): MeshDetailsRuntimeStatus | null {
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
      generation_id: status.data.domain.generation_id,
    },
    resources: {
      domain_generation_id: status.data.resources.domain_generation_id,
      mesh_build_revision: status.data.resources.mesh_build_revision,
      mesh_revision: status.data.resources.mesh_revision,
    },
  };
}

function meshDetailsRuntimeStatusEquals(
  previous: MeshDetailsRuntimeStatus | null,
  next: MeshDetailsRuntimeStatus | null,
): boolean {
  if (previous === next) return true;
  if (!previous || !next) return previous === next;
  return (
    Object.prototype.hasOwnProperty.call(
      previous.capabilities,
      "active_lane",
    ) === Object.prototype.hasOwnProperty.call(next.capabilities, "active_lane") &&
    previous.capabilities.active_lane?.resolved?.discretization ===
      next.capabilities.active_lane?.resolved?.discretization &&
    Object.prototype.hasOwnProperty.call(
      previous.capabilities,
      "active_lane_discretization",
    ) ===
      Object.prototype.hasOwnProperty.call(
        next.capabilities,
        "active_lane_discretization",
      ) &&
    previous.capabilities.active_lane_discretization ===
      next.capabilities.active_lane_discretization &&
    previous.capabilities.explicit_topology ===
      next.capabilities.explicit_topology &&
    previous.domain.discretization === next.domain.discretization &&
    previous.domain.generation_id === next.domain.generation_id &&
    previous.resources.domain_generation_id === next.resources.domain_generation_id &&
    previous.resources.mesh_build_revision ===
      next.resources.mesh_build_revision &&
    previous.resources.mesh_revision === next.resources.mesh_revision
  );
}

function selectedSectionTitle(kind: string | null): string {
  if (kind === "mesh.shared-domain") return "Shared-Domain Mesh";
  if (kind === "mesh.builds") return "Mesh Build Pipeline";
  if (kind === "mesh.quality") return "Mesh Quality";
  if (kind === "mesh.size-fields") return "Realized Size Fields";
  if (kind === "mesh.regions") return "Regions And Parts";
  return "Mesh Overview";
}

function qualityGateRows(gates: unknown): Array<{ id: string; status: string; value: string }> {
  const checks = asRecord(gates)?.checks;
  if (!Array.isArray(checks)) return [];
  const rows: Array<{ id: string; status: string; value: string }> = [];
  for (const entry of checks) {
    const record = asRecord(entry);
    if (!record) continue;
    rows.push({
      id: formatValue(record.id),
      status: formatValue(record.status),
      value: formatValue(record.value),
    });
  }
  return rows;
}

function numericRevision(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim().length > 0) {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function firstNumericRevision(...values: unknown[]): number | null {
  for (const value of values) {
    const revision = numericRevision(value);
    if (revision !== null) return revision;
  }
  return null;
}

function nonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0
    ? value.trim()
    : null;
}

export function resolveRetainedMeshArtifact({
  lastBuildError,
  latestSuccess,
  manifest,
  meshRevision,
}: {
  lastBuildError: unknown;
  latestSuccess: unknown;
  manifest: unknown;
  meshRevision: unknown;
}): RetainedMeshArtifactPresentation | null {
  if (!nonEmptyString(lastBuildError)) return null;

  const success = asRecord(latestSuccess);
  if (!success) return null;

  const published = asRecord(manifest);
  const presentation: RetainedMeshArtifactPresentation = {
    buildId: nonEmptyString(success.build_id),
    generationId: nonEmptyString(published?.generation_id),
    meshId: nonEmptyString(published?.mesh_id),
    meshName:
      nonEmptyString(published?.mesh_name) ?? nonEmptyString(success.mesh_name),
    meshRevision: numericRevision(meshRevision),
    sourceSceneRevision: firstNumericRevision(
      published?.source_scene_revision,
      success.source_scene_revision,
    ),
    state: "identity-unavailable",
  };
  const expectedGeneration = nonEmptyString(success.mesh_generation_id) ?? nonEmptyString(success.generation_id);
  const successfulScene = numericRevision(success.source_scene_revision);
  const publishedRevision = numericRevision(published?.revision);
  const hasPublishedIdentity =
    presentation.meshRevision !== null && presentation.generationId !== null &&
    (expectedGeneration === null || expectedGeneration === presentation.generationId) &&
    (publishedRevision === null || publishedRevision === presentation.meshRevision) &&
    (successfulScene === null || successfulScene === presentation.sourceSceneRevision);
  return {
    ...presentation,
    state: hasPublishedIdentity ? "retained" : "identity-unavailable",
  };
}

function jsonObject(value: unknown): JsonObject | null {
  const record = asRecord(value);
  return record ? (record as JsonObject) : null;
}

function firstPolicyObject(...values: unknown[]): JsonObject | null {
  for (const value of values) {
    const record = jsonObject(value);
    if (record) return record;
  }
  return null;
}

export function buildSharedDomainPolicyDiffRows({
  activeBuild,
  latestBuild,
  semantics,
}: {
  activeBuild: unknown;
  latestBuild: unknown;
  semantics: unknown;
}): MeshPolicyDiffRow[] {
  const active = asRecord(activeBuild);
  const latest = asRecord(latestBuild);
  const semanticRecord = asRecord(semantics);
  const current = firstPolicyObject(
    semanticRecord?.shared_domain_policy,
    semanticRecord?.shared_domain,
    semanticRecord?.mesh_policy,
  );
  const draft = firstPolicyObject(
    active?.requested_policy,
    active?.draft_policy,
    active?.mesh_policy,
    current,
  );
  const realized = firstPolicyObject(
    active?.realized_policy,
    active?.effective_policy,
    active?.resolved_policy,
    latest?.realized_policy,
    latest?.effective_policy,
    latest?.resolved_policy,
  );

  if (!current && !draft && !realized) return [];
  return diffMeshPolicies({
    current,
    draft,
    realized,
    scope: "shared-domain",
  });
}

export function resolveCurrentMixedCertificateQualityPresentation({
  currentMeshRevision,
  data,
  resourceStatus,
}: {
  currentMeshRevision: unknown;
  data: unknown;
  resourceStatus: ResourceStatus;
}): MixedCertificateQualityPresentation {
  const resource = asRecord(data);
  const sidecar = asRecord(resource?.mixed_certificate);
  const enclosingRevision = numericRevision(resource?.revision);
  const sidecarRevision = numericRevision(sidecar?.mesh_revision);
  const currentRevision = numericRevision(currentMeshRevision);
  const revisionsAgree =
    enclosingRevision !== null &&
    sidecarRevision !== null &&
    currentRevision !== null &&
    enclosingRevision === currentRevision &&
    sidecarRevision === currentRevision;

  if (resourceStatus === "ready" && revisionsAgree) {
    return resolveMixedCertificateQualityPresentation(sidecar);
  }

  const reason =
    resourceStatus === "ready"
      ? "quality-gates resource, certificate evidence, and current mesh revisions do not agree"
      : `quality-gates resource is ${resourceStatus}`;
  return resolveMixedCertificateQualityPresentation({
    ...(sidecar ?? {}),
    family_gates: [],
    reason,
    status: sidecar ? "stale" : "unavailable",
  });
}

export function useMeshDetailsRuntimeStatus() {
  return useSessionStatusSelector(
    selectMeshDetailsRuntimeStatus,
    { isEqual: meshDetailsRuntimeStatusEquals },
  );
}

export function useMeshDetailsModel(
  selection: InspectorPanelProps["selection"],
): MeshDetailsModel {
  const kernel = useKernel();
  const runtimeStatus = useMeshDetailsRuntimeStatus();
  const lane = resolveMeshDetailsLane(resolveSessionDiscretization(runtimeStatus));
  const femLane = lane === "fem";
  const loadMeshSummary = shouldLoadMeshDetailsFemResources(
    lane,
    shouldLoadRuntimeMeshSummary(true, runtimeStatus),
  );
  const loadMeshBuild = shouldLoadMeshDetailsFemResources(
    lane,
    shouldLoadRuntimeMeshBuild(true, runtimeStatus),
  );
  const loadMeshManifest = shouldLoadMeshDetailsFemResources(
    lane,
    shouldLoadRuntimeMeshManifest(true, runtimeStatus),
  );
  const scene = useSceneResource({ enabled: femLane });
  const summary = useMeshSummaryResource({
    enabled: loadMeshSummary,
  });
  const capabilities = useMeshCapabilitiesResource({
    enabled: loadMeshSummary,
  });
  const semantics = useMeshSemanticsResource({ enabled: femLane });
  const activeBuild = useMeshBuildCurrent({
    enabled: loadMeshBuild,
  });
  const buildHistory = useMeshBuildHistoryResource({
    enabled: loadMeshBuild,
  });
  const latestBuild = useMeshBuildLatestSuccessful({
    enabled: loadMeshBuild,
  });
  const manifest = useMeshSharedDomainManifestResource({
    enabled: loadMeshManifest,
  });
  const sharedReport = useMeshSharedDomainReportResource({
    enabled: loadMeshManifest,
  });
  const sharedQuality = useMeshSharedDomainQualityResource({
    enabled: loadMeshManifest,
  });
  const qualityGates = useMeshSharedDomainQualityGatesResource({
    enabled: loadMeshManifest,
  });
  const realizedSizeFields = useMeshSharedDomainRealizedSizeFieldsResource({
    enabled: loadMeshManifest,
  });
  const universeReport = useMeshUniverseReportResource({
    enabled: loadMeshSummary,
  });
  const universeQuality = useMeshUniverseQualityResource({
    enabled: loadMeshSummary,
  });

  const meshSummary = asRecord(summary.data?.mesh_summary);
  const meshStatistics =
    nestedRecord(semantics.data?.mesh_build_diagnostics, "mesh_statistics") ??
    nestedRecord(sharedReport.data?.report, "mesh_statistics");
  const qualityStatistics = normalizeMeshQualityStatistics(meshStatistics);
  const currentManifest = manifest.status === "ready" && !manifest.refreshError ? manifest.data : null;
  const currentGeneration = currentQualityGeneration(runtimeStatus, currentManifest);
  const qualityRefinementState = useMemo(
    () => resolveMeshQualityRefinementState(qualityStatistics, currentGeneration),
    [qualityStatistics, currentGeneration],
  );
  const lastBuildSummary = firstRecord(
    activeBuild.data?.last_build_summary,
    latestBuild.data?.last_success,
  );
  const sceneRecord = asRecord(scene.data);
  const activeBuildRecord = asRecord(activeBuild.data?.active_build);
  const pipelinePhases = normalizeMeshPipelineStatus(activeBuild.data?.mesh_pipeline_status);
  const buildHistoryEntries = useMemo(
    () => normalizeMeshBuildHistory(buildHistory.data?.history),
    [buildHistory.data?.history],
  );
  const lastBuildGeometryRealization = nestedRecord(
    lastBuildSummary,
    "geometry_realization",
  );
  const gates = asRecord(qualityGates.data?.gates);
  const sizeFields = realizedSizeFields.data?.realized_size_fields?.fields ?? [];
  const objectConfigs = semantics.data?.object_configs ?? [];
  const operationStatuses =
    activeBuild.data?.shared_domain_build_report?.operation_statuses ?? [];
  const thinFilmDiagnostics =
    activeBuild.data?.shared_domain_build_report?.thin_film_diagnostics ?? [];
  const buildStatus = resolveMeshBuildStatusLabel(activeBuildRecord, pipelinePhases);
  const sceneRevision = firstNumericRevision(
    recordField(sceneRecord, "revision"),
    recordField(sceneRecord, "scene_revision"),
  );
  const meshSourceSceneRevision = firstNumericRevision(
    manifest.data?.source_scene_revision,
    recordField(lastBuildSummary, "source_scene_revision"),
    recordField(lastBuildGeometryRealization, "source_scene_revision"),
    recordField(activeBuildRecord, "source_scene_revision"),
  );
  const freshnessResult = resolveMeshBuildFreshness({
    activeBuild: activeBuildRecord,
    latestBuild: asRecord(lastBuildSummary),
    manifest: manifest.data as Record<string, unknown> | null | undefined,
    sceneRevision,
    statusMeshRevision: summary.data?.revision,
  });
  const meshFreshness = freshnessResult.state;
  const meshIsStale = meshFreshness === "stale";
  const targetCount = Object.keys(
    asRecord(activeBuild.data?.effective_per_object_targets) ?? {},
  ).length;
  const buildContext = useMemo(
    () =>
      createCommandContext("inspector", kernel, {
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: runtimeStatus,
          [MESH_CAPABILITIES_RESOURCE_KEY]: capabilities.data,
          [MESHING_SHARED_DOMAIN_MANIFEST_PATH]: currentManifest,
        },
        sourceDetail: "mesh-details",
      }),
    [capabilities.data, currentManifest, kernel, runtimeStatus],
  );
  const lastBuildError =
    activeBuild.data?.last_build_error ?? latestBuild.data?.last_build_error;
  const retainedArtifact = resolveRetainedMeshArtifact({
    lastBuildError,
    latestSuccess: latestBuild.data?.last_success,
    manifest: currentGeneration ? currentManifest : null,
    meshRevision: runtimeStatus?.resources.mesh_revision ?? summary.data?.revision,
  });
  const sharedDomainBuildDisabledReason = useMemo(() => {
    const commandId = "mesh.build-shared-domain";
    if (kernel.commands.isEnabled(commandId, buildContext)) return null;
    return (
      kernel.commands.get(commandId)?.disabledReason?.(buildContext) ??
      "Command is unavailable."
    );
  }, [buildContext, kernel.commands]);
  const selectWorstElement = useCallback(
    (element: MeshWorstElement) => {
      const nodeId = `model:mesh:quality:element:${element.elementIndex}`;
      kernel.selection.set(
        {
          kind: "mesh.quality",
          label: `Worst mesh element ${element.elementIndex}`,
          nodeId,
          objectId: null,
          ref: {
            artifactId: manifest.data?.mesh_id ?? null,
            centroid: element.centroid,
            elementIndex: element.elementIndex,
            generationId: qualityStatistics?.generationId ?? null,
            kind: "mesh.quality.element",
            meshRevision: numericRevision(summary.data?.revision),
            metric: "gamma",
            nodeId,
            type: "mesh-quality-element",
            visualizationTargetId: `mesh:quality:element:${element.elementIndex}`,
          },
        },
        "mesh",
      );
      kernel.layout.setActiveTab("mesh");
    },
    [kernel, qualityStatistics?.generationId, manifest.data?.mesh_id, summary.data?.revision],
  );
  const selectQualityMetric = useCallback(
    (metric: MeshQualityHeatmapMetricId) => {
      const nodeId = `model:mesh:quality:${metric}`;
      kernel.selection.set(
        {
          kind: "mesh.quality",
          label: `Mesh quality ${metric.toUpperCase()}`,
          nodeId,
          objectId: null,
          ref: {
            kind: "mesh.quality.metric",
            metric,
            nodeId,
            type: "mesh-quality-metric",
            visualizationTargetId: `mesh:quality:metric:${metric}`,
          },
        },
        "mesh",
      );
      kernel.layout.setActiveTab("mesh");
    },
    [kernel],
  );
  const refineWorstQualityElement = useCallback(() => {
    if (!qualityRefinementState.plan) return;
    void kernel.commands.execute(
      "mesh.refine-worst-quality-element",
      buildContext,
      {
        elementIndex: qualityRefinementState.plan.elementIndex,
        meshOptions: qualityRefinementState.plan.meshOptions,
      },
    );
  }, [buildContext, kernel.commands, qualityRefinementState.plan]);
  const hoverSizeDistributionBin = useCallback(
    (bin: MeshSizeDistributionHoverBin | null) => {
      emitMeshSizeHistogramHover({
        bin,
        kernel,
        scope: { kind: "all" },
      });
    },
    [kernel],
  );
  const buildSharedDomain = useCallback(() => {
    if (!femLane) return;
    void kernel.commands.execute("mesh.build-shared-domain", buildContext);
  }, [buildContext, femLane, kernel.commands]);
  const restoreBuildToDraft = useCallback(
    (entry: MeshBuildHistoryEntry) => {
      restoreMeshHistoryToDraft(kernel, entry);
    },
    [kernel],
  );

  useEffect(() => {
    const currentGenerationId = manifest.data?.generation_id;
    const currentSelection = kernel.selection.get();
    if (
      currentSelection.ref?.type === "mesh-quality-element" &&
      currentSelection.ref.generationId &&
      currentGenerationId &&
      currentSelection.ref.generationId !== currentGenerationId
    ) {
      kernel.selection.clear("mesh");
    }
  }, [kernel.selection, manifest.data?.generation_id]);

  return {
    activeBuildRevision: activeBuild.data?.revision,
    activeBuildStatus: activeBuild.status,
    buildHistoryEntries,
    buildMode: activeBuild.data?.shared_domain_build_report?.build_mode,
    buildStatus,
    sharedDomainBuildDisabledReason,
    capabilitiesData: capabilities.data,
    editorCapabilities: resolveMeshEditorCapabilities(capabilities.data),
    capabilitiesStatus: capabilities.status,
    fallbacks: activeBuild.data?.shared_domain_build_report?.fallbacks_triggered,
    gateRows: qualityGateRows(gates),
    latestBuildJson: lastBuildSummary,
    lane,
    meshBuildReport: semantics.data?.solver_mesh?.build_report,
    latestSuccessAvailable: Boolean(latestBuild.data?.last_success),
    lastBuildError,
    manifest: manifest.data,
    manifestStatus: manifest.status,
    meshFreshness,
    meshIsStale,
    meshRevision: summary.data?.revision,
    meshSourceSceneRevision,
    meshStatistics,
    meshSummary,
    mixedTopology: resolveMixedTopologyPresentation({
      buildReport:
        activeBuild.data?.shared_domain_build_report ??
        semantics.data?.solver_mesh?.build_report ??
        sharedReport.data?.report,
      manifest: manifest.data,
      rejectionEvidence: activeBuild.data?.mixed_layer_topology_rejection,
    }),
    mixedCertificateQuality: resolveCurrentMixedCertificateQualityPresentation({
      currentMeshRevision: runtimeStatus?.resources.mesh_revision,
      data: qualityGates.data,
      resourceStatus: qualityGates.status,
    }),
    objectPolicyCount: objectConfigs.length,
    operationStatuses,
    policyDiffRows: buildSharedDomainPolicyDiffRows({
      activeBuild: activeBuild.data?.active_build,
      latestBuild: latestBuild.data?.last_success,
      semantics: semantics.data,
    }),
    qualityRefinementState,
    qualityStatistics,
    retainedArtifact,
    sceneRevision,
    semanticLayers: semantics.data?.render_only_controls_do_not_change_solver_domain
      ? "universe / object / shared-domain"
      : "unknown",
    semanticsData: semantics.data,
    sharedQualityData: sharedQuality.data,
    sharedQualityStatus: sharedQuality.status,
    sharedReportData: sharedReport.data,
    sizeFieldKinds:
      activeBuild.data?.shared_domain_build_report?.used_size_field_kinds,
    sizeFields,
    summaryStatus: summary.status,
    targetCount,
    thinFilmDiagnostics,
    title: selectedSectionTitle(selection.kind),
    universeQualityData: universeQuality.data,
    universeReportData: universeReport.data,
    onBuildSharedDomain: buildSharedDomain,
    onHoverSizeDistributionBin: hoverSizeDistributionBin,
    onOpenBuildDetails: () =>
      kernel.selection.set(
        {
          kind: "mesh.builds",
          label: "Mesh Build Pipeline",
          nodeId: "model:mesh:builds",
          objectId: null,
          ref: null,
        },
        "mesh",
      ),
    onRefineWorstElement: refineWorstQualityElement,
    onRestoreBuildToDraft: restoreBuildToDraft,
    onSelectMetric: selectQualityMetric,
    onSelectWorstElement: selectWorstElement,
  };
}
