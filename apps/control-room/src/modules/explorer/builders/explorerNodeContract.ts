import type { AnalysisSourceCapabilities } from "@/kernel/analysis";
import type {
  AnalysisResultDatasetSummaryResource,
  PostprocessingDefinition,
} from "@/kernel/api/apiTypes";
import type {
  ArtifactResource,
  CurrentRunResource,
  CurrentTransportListResource,
  FieldCatalogResource,
  FrozenSpinsCollectionResource,
  FrequencyDomainJsonArtifactResource,
  FrequencyDomainManifestResource,
  FrequencyDomainTextArtifactResource,
  ObservationFrameListResource,
  PlanarMonitorCollectionResource,
  SceneResource,
  TableListResource,
} from "@/kernel/api/apiTypes";
import type { AnalysisFieldOverlayState } from "@/kernel/visualization/AnalysisFieldOverlayController";
import type { PlanarMonitorDraft } from "@/kernel/workspace/crossSectionWorkspace";
import type { PinnedQuickChart } from "@/kernel/workspace/quickChartWorkspace";

import type { ExplorerNode, ExplorerNodeStatus } from "../explorerTypes";
import type { RuntimeResourceSnapshot } from "./runtimeExplorerSnapshot";
export interface ExplorerTreeResources {
  /** Optional API base URL of the owning ControlRoomApi for session-scoped Analyze sources. */
  apiBaseUrl?: string | null;
  /** Optional active session ID of the owning ControlRoomApi when currentRun omits session_id. */
  activeSessionId?: string | null;
  /** Optional confirmed session scope key of the owning ControlRoomApi for generation-scoped Analyze sources. */
  sessionScopeKey?: string | null;
  /** Optional pre-inspected Analyze source capabilities for living shortcuts. */
  analysisCapabilities?: AnalysisSourceCapabilities | null;
  /** User-created Results nodes saved with the project (ADR 0054). */
  analysisDefinitions?: readonly PostprocessingDefinition[] | null;
  /** Typed results catalog of the current run; drives catalog-only families. */
  analysisDatasets?: readonly AnalysisResultDatasetSummaryResource[] | null;
  resultContextContractGaps?: readonly string[];
  resultContextRunId?: string | null;
  activeAnalysisFieldOverlay?: AnalysisFieldOverlayState | null;
  artifacts?: RuntimeResourceSnapshot<ArtifactResource[]>;
  currentRun?: CurrentRunResource | null;
  fieldCatalog?: RuntimeResourceSnapshot<FieldCatalogResource>;
  frequencyDomainBranches?: FrequencyDomainJsonArtifactResource | null;
  frequencyDomainDispersion?: FrequencyDomainTextArtifactResource | null;
  frequencyDomainManifest?: FrequencyDomainManifestResource | null;
  frequencyDomainResponseMap?: FrequencyDomainJsonArtifactResource | null;
  frequencyDomainResponseSweep?: FrequencyDomainJsonArtifactResource | null;
  frequencyDomainSpectrum?: FrequencyDomainJsonArtifactResource | null;
  observationFrames?: RuntimeResourceSnapshot<ObservationFrameListResource>;
  pinnedObservationFrameId?: string | null;
  pinnedQuickChart?: PinnedQuickChart | null;
  tableCatalog?: RuntimeResourceSnapshot<TableListResource>;
}

export type ModelTreeResources = ExplorerTreeResources & {
  scene?: SceneResource | null;
  currentTransports?: CurrentTransportListResource | null;
  frozenSpins?: FrozenSpinsCollectionResource | null;
  planarMonitorDraft?: PlanarMonitorDraft | null;
  planarMonitors?: PlanarMonitorCollectionResource | null;
  planarMonitorTargetCapabilities?: {
    objects: Readonly<Record<string, { enabled: boolean; reason: string }>>;
    regions: Readonly<Record<string, { enabled: boolean; reason: string }>>;
  };
};

export function createExplorerNode(input: ExplorerNode): ExplorerNode {
  if (input.id.trim().length === 0) {
    throw new Error("Explorer node requires a non-empty id");
  }
  return input;
}

export function compactExplorerNodes(
  nodes: Array<ExplorerNode | null | undefined>,
): ExplorerNode[] {
  return nodes.filter((node): node is ExplorerNode => Boolean(node));
}

export function meshStatusBadge(status: ExplorerNodeStatus): string {
  if (status === "primitive-only") return "primitive";
  if (status === "mesh-stale") return "mesh stale";
  if (status === "mesh-building") return "building";
  if (status === "mesh-ready") return "mesh ready";
  if (status === "mesh-failed") return "failed";
  if (status === "validation-blocked") return "blocked";
  if (status === "stale") return "out of date";
  return "default";
}

export function visualizationDebugNode({
  kind,
  parentId,
  objectId,
  regionId,
}: {
  kind:
    | "airbox.visualization.debug"
    | "object.visualization.debug"
    | "object.region.visualization.debug";
  parentId: string;
  objectId?: string;
  regionId?: string;
}): ExplorerNode {
  return createExplorerNode({
    id: `${parentId}:debug`,
    kind,
    label: "Debug",
    parentId,
    badge: "debug",
    icon: "gauge",
    ...(objectId ? { objectId } : {}),
    ...(regionId ? { regionId } : {}),
    status: "ready",
  });
}
