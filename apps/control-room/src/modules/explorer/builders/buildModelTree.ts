import type {
  ExplorerNode,
  ExplorerNodeStatus,
  ExplorerTabId,
  ModelTreeSnapshot,
} from "../explorerTypes";
import { isVisualizationAirboxIdentity } from "@/kernel/selection/selectionTypes";
import { isFdmDomain } from "@/shared/domain/mesh/domainPresentation";

import { buildCrossSectionNodes } from "./crossSectionExplorerNodes";
import type { RuntimeExplorerSnapshot } from "./runtimeExplorerSnapshot";
import { buildRuntimeDiagnosticTree } from "./diagnosticExplorerNodes";
import { buildRuntimeJobTree } from "./jobExplorerNodes";
import { buildRuntimeResourceTree } from "./resourceExplorerNodes";
import { buildStudyNodes } from "./study/studyExplorerNodes";
import { buildModelResultsShortcutsNode } from "./modelResultsShortcuts";
import { buildPhysicsGraphTree, withMaskAntennaModules } from "./physicsGraphTree";
import {
  buildAirboxPresentationNode,
  buildBoundaryFacesNode,
  buildFdmAirboxNode,
  buildFemAirboxNode,
} from "./airboxExplorerNodes";
import {
  compactExplorerNodes,
  type ExplorerTreeResources,
  type ModelTreeResources,
} from "./explorerNodeContract";
import {
  buildFdmMeshPolicyNode,
  buildMeshPolicyNode,
  buildUnresolvedMeshPolicyNode,
  meshFreshnessState,
  resolveExplorerDomainLane,
} from "./meshExplorerNodes";
import {
  buildAcousticDrivesNode,
  buildCouplingsNode,
  buildDefinitionsNode,
  buildElectricBcsNode,
  buildMechanicalBcsNode,
  buildMechanicalInterfacesNode,
  buildObjectsRootNode,
  buildPhysicsGraphUnavailableNode,
  buildSessionRootNode,
  buildUniverseNode,
} from "./modelRootNodes";
import {
  buildPhysicsFirstResultsTree,
  withCatalogAnalysisFamilies,
  withPinnedAnalysisDefinitions,
  physicsFirstResultsSnapshotFromResources,
} from "./resultsExplorerNodes";

export { buildPlanarMonitorNodes } from "./modelRootNodes";
export { visualizationDebugNode } from "./explorerNodeContract";

export function buildModelTree(
  snapshot: ModelTreeSnapshot | null = null,
  resources: ModelTreeResources = {},
): ExplorerNode[] {
  const universe = snapshot?.universe ?? {
    id: "universe",
    label: "Universe",
    size: [2e-6, 1e-6, 5e-8] as const,
  };
  const legacyAirboxObjectPresent = (snapshot?.objects ?? []).some(
    (object) =>
      isVisualizationAirboxIdentity({
        id: object.id,
        role: object.objectRole,
      }),
  );
  const objects = (snapshot?.objects ?? []).filter(
    (object) =>
      !isVisualizationAirboxIdentity({
        id: object.id,
        role: object.objectRole,
      }),
  );
  const domainLane = resolveExplorerDomainLane(snapshot);
  const fdmPresentation = isFdmDomain(snapshot?.domainPresentation)
    ? snapshot.domainPresentation
    : null;
  const universeChildren =
    domainLane === "fdm"
      ? compactExplorerNodes([
          fdmPresentation
            ? buildFdmAirboxNode(
                fdmPresentation,
                snapshot?.domainPresentationStatus,
                snapshot?.fdmMultilayerLayout,
                snapshot?.fdmMultilayerLayoutStatus,
              )
            : null,
        ])
      : domainLane === "fem"
        ? compactExplorerNodes([
            buildFemAirboxNode(snapshot, legacyAirboxObjectPresent),
            buildBoundaryFacesNode(snapshot),
          ])
        : [];
  if (!universeChildren.some((node) => node.kind === "airbox.root")) {
    universeChildren.unshift(buildAirboxPresentationNode());
  }

  const physicsGraphDataPresent =
    snapshot?.physicsGraph !== undefined && snapshot?.physicsGraph !== null;
  const physicsGraphStatus = snapshot?.physicsGraphStatus;
  const physicsGraphMode =
    physicsGraphStatus === "ready" && physicsGraphDataPresent;
  // Mask antennas are not modules of the canonical graph; add them for the tree.
  const physicsGraph = physicsGraphMode
    ? withMaskAntennaModules(snapshot?.physicsGraph, snapshot?.fieldDrives ?? [])
    : null;
  const physicsGraphNodes = physicsGraphMode
    ? buildPhysicsGraphTree({
        currentTransports: resources.currentTransports,
        graph: physicsGraph,
        objects,
      })
    : [];
  const sessionPhysicsGraphNodes = physicsGraphNodes.filter(
    (node) => node.kind !== "object.physics.scope",
  );

  const sharedDomainFreshness =
    domainLane === "fem" ? meshFreshnessState(snapshot?.mesh ?? null) : undefined;

  const sessionChildren: ExplorerNode[] = [
    buildDefinitionsNode(resources),
    buildUniverseNode(universe, universeChildren),
    buildObjectsRootNode(
      objects,
      resources,
      physicsGraph,
      sharedDomainFreshness,
    ),
  ];

  const crossSectionBranch = buildCrossSectionNodes(
    snapshot?.crossSections ?? null,
  );
  if (crossSectionBranch) sessionChildren.push(crossSectionBranch);

  const couplingBranch = buildCouplingsNode(snapshot?.couplings ?? []);
  if (couplingBranch) sessionChildren.push(couplingBranch);

  const mechanicalBcBranch = buildMechanicalBcsNode(snapshot?.mechanicalBcs ?? []);
  if (mechanicalBcBranch) sessionChildren.push(mechanicalBcBranch);

  const acousticDriveBranch = buildAcousticDrivesNode(snapshot?.acousticDrives ?? []);
  if (acousticDriveBranch) sessionChildren.push(acousticDriveBranch);

  const electricBcBranch = buildElectricBcsNode(snapshot?.electricBcs ?? []);
  if (electricBcBranch) sessionChildren.push(electricBcBranch);

  const mechanicalInterfaceBranch = buildMechanicalInterfacesNode(
    snapshot?.mechanicalInterfaces ?? [],
  );
  if (mechanicalInterfaceBranch) sessionChildren.push(mechanicalInterfaceBranch);

  if (physicsGraphMode) {
    sessionChildren.push(...sessionPhysicsGraphNodes);
  } else {
    sessionChildren.push(
      buildPhysicsGraphUnavailableNode(physicsGraphStatus ?? "idle"),
    );
  }

  sessionChildren.push(
    domainLane === "fdm"
      ? buildFdmMeshPolicyNode(
          fdmPresentation,
          snapshot?.domainMeta,
          snapshot?.domainPresentationStatus,
          snapshot?.fdmMultilayerLayout,
          snapshot?.fdmMultilayerLayoutStatus,
        )
      : domainLane === "fem"
        ? buildMeshPolicyNode(snapshot?.mesh ?? null)
        : buildUnresolvedMeshPolicyNode(snapshot?.domainPresentationStatus),
    buildStudyNodes(snapshot?.study ?? null, resources),
    buildModelResultsShortcutsNode(snapshot, resources),
  );

  return [buildSessionRootNode(sessionChildren)];
}

function branch(id: string, label: string, kind: ExplorerNode["kind"], status: ExplorerNodeStatus = "ready"): ExplorerNode {
  return {
    id,
    kind,
    label,
    parentId: null,
    icon: "folder",
    status,
    contextCommands: ["explorer.expand-all", "explorer.collapse-all"],
  };
}

export function buildExplorerTree(
  tabId: ExplorerTabId,
  resources: ExplorerTreeResources = {},
  runtime: RuntimeExplorerSnapshot | null = null,
): ExplorerNode[] {
  if (tabId === "model") return buildModelTree(null, resources);
  if (tabId === "resources") return buildRuntimeResourceTree(runtime?.resources);
  if (tabId === "results") {
    if (!resources.currentRun && resources.resultContextRunId) {
      return buildPhysicsFirstResultsTree({
        contractGaps: resources.resultContextContractGaps,
        entries: [],
        ...(resources.observationFrames
          ? { observationFrames: resources.observationFrames }
          : {}),
        pinnedObservationFrameId: resources.pinnedObservationFrameId,
        resultContextRunId: resources.resultContextRunId,
      });
    }
    if (!resources.currentRun) {
      return [{
        ...branch("results:root", "Results", "results.root", "unavailable"),
        availability: "unavailable",
        executionState: "not_started",
        resourceState: "idle",
      }];
    }
    const adapted = physicsFirstResultsSnapshotFromResources({
      contractGaps: resources.resultContextContractGaps,
      branches: resources.frequencyDomainBranches,
      currentRun: resources.currentRun,
      datasets: resources.analysisDatasets,
      dispersion: resources.frequencyDomainDispersion,
      fieldCatalog: resources.fieldCatalog?.data
        ? {
            quantities: resources.fieldCatalog.data.quantities.map((entry) => ({
              id: entry.quantity_id,
              label: entry.quantity_id,
              unit: entry.unit,
            })),
          }
        : null,
      manifest: resources.frequencyDomainManifest,
      observationFrames: resources.observationFrames,
      pinnedObservationFrameId: resources.pinnedObservationFrameId,
      responseMap: resources.frequencyDomainResponseMap,
      responseSweep: resources.frequencyDomainResponseSweep,
      spectrum: resources.frequencyDomainSpectrum,
      artifacts: resources.artifacts,
      tableCatalog: resources.tableCatalog,
    });
    return withPinnedAnalysisDefinitions(
      withCatalogAnalysisFamilies(
        buildPhysicsFirstResultsTree(adapted.snapshot),
        resources.analysisDatasets ?? [],
        resources.analysisDefinitions ?? [],
      ),
      resources.analysisDefinitions ?? [],
    );
  }
  if (tabId === "jobs") return buildRuntimeJobTree(runtime?.jobs);
  if (
    tabId === "live-charts" ||
    tabId === "helper" ||
    tabId === "errors" ||
    tabId === "script-outline" ||
    tabId === "session-files"
  ) {
    return [];
  }

  return buildRuntimeDiagnosticTree(runtime?.diagnostics);
}

export function flattenExplorerNodes(nodes: readonly ExplorerNode[]): ExplorerNode[] {
  return nodes.flatMap((node) => [
    node,
    ...flattenExplorerNodes(node.children ?? []),
  ]);
}

export function collectExplorerNodeIds(nodes: readonly ExplorerNode[]): string[] {
  return flattenExplorerNodes(nodes).map((node) => node.id);
}

export function findExplorerNodePath(
  nodes: readonly ExplorerNode[],
  nodeId: string,
): string[] | null {
  for (const node of nodes) {
    if (node.id === nodeId) return [node.id];
    const childPath = findExplorerNodePath(node.children ?? [], nodeId);
    if (childPath) return [node.id, ...childPath];
  }
  return null;
}

export function filterExplorerNodes(
  nodes: readonly ExplorerNode[],
  query: string,
  pinnedNodeId?: string | null,
): ExplorerNode[] {
  const normalizedQuery = query.trim().toLowerCase();
  if (!normalizedQuery) return [...nodes];

  return nodes.flatMap((node): ExplorerNode[] => {
    const childMatches = filterExplorerNodes(
      node.children ?? [],
      normalizedQuery,
      pinnedNodeId,
    );
    const selfMatches =
      node.label.toLowerCase().includes(normalizedQuery) ||
      node.antennaResourceId?.toLowerCase().includes(normalizedQuery) ||
      node.kind.toLowerCase().includes(normalizedQuery) ||
      node.badge?.toLowerCase().includes(normalizedQuery);
    const pinned = node.id === pinnedNodeId;

    if (!selfMatches && !pinned && childMatches.length === 0) return [];
    return [{ ...node, children: childMatches.length ? childMatches : node.children }];
  });
}
