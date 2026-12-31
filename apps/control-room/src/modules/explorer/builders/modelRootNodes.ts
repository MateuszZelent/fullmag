import type { PlanarMonitorCollectionResource } from "@/kernel/api/apiTypes";
import type { ResourceStatus } from "@/kernel/resources/resourceTypes";
import type { PlanarMonitorDraft } from "@/kernel/workspace/crossSectionWorkspace";
import type { MeshFreshnessState } from "@/shared/domain/mesh/meshBuildFreshness";

import type {
  ExplorerNode,
  ExplorerNodeStatus,
  ModelTreeAcousticDriveSnapshot,
  ModelTreeCouplingSnapshot,
  ModelTreeElectricBcSnapshot,
  ModelTreeFieldDriveSnapshot,
  ModelTreeMechanicalBcSnapshot,
  ModelTreeMechanicalInterfaceSnapshot,
  ModelTreeObjectSnapshot,
  ModelTreeSnapshot,
} from "../explorerTypes";
import {
  createExplorerNode,
  type ModelTreeResources,
} from "./explorerNodeContract";
import {
  buildObjectExplorerNode,
  frozenSpinsSelectorOwner,
} from "./objectExplorerNodes";

function formatLength(value: number): string {
  const abs = Math.abs(value);
  if (abs >= 1e-3) return `${(value * 1e3).toFixed(1)} mm`;
  if (abs >= 1e-6) return `${(value * 1e6).toFixed(1)} um`;
  return `${(value * 1e9).toFixed(1)} nm`;
}

function formatSize(size: readonly [number, number, number] | null | undefined): string {
  if (!size) return "domain";
  return size.map(formatLength).join(" x ");
}


export function buildPlanarMonitorNodes(
  resource: PlanarMonitorCollectionResource | null | undefined,
  draft: PlanarMonitorDraft | null | undefined = null,
): ExplorerNode {
  const monitors: ExplorerNode[] = (resource?.monitors ?? [])
    .map((monitor) => {
      const id = monitor.id;
      return {
        badge: monitor.operator.kind,
        contextCommands: [
          "field-map.select-monitor",
          "planar-monitor.show-frame-3d",
          "planar-monitor.duplicate",
          "planar-monitor.rename",
          "planar-monitor.delete",
          "field-map.export-data",
        ],
        contextCommandInputs: {
          "field-map.export-data": { monitorId: id },
          "field-map.select-monitor": { monitorId: id },
          "planar-monitor.delete": { monitorId: id },
          "planar-monitor.duplicate": { monitorId: id },
          "planar-monitor.rename": { monitorId: id },
          "planar-monitor.show-frame-3d": { monitorId: id },
        },
        icon: "layers" as const,
        id: `model:definitions:planar-monitors:${id}`,
        kind: "model.planar.monitor" as const,
        label: monitor.name,
        monitorId: id,
        parentId: "model:definitions:planar-monitors",
        status: "ready" as const,
      };
    });
  if (draft) {
    const preset = draft.monitor.frame.preset?.toUpperCase() ?? "ARBITRARY";
    monitors.unshift({
      badge: preset,
      contextCommands: ["workspace.focus-selection"],
      icon: "layers",
      id: "model:definitions:planar-monitors:draft",
      kind: "model.planar.monitor.draft",
      label: draft.monitor.name,
      parentId: "model:definitions:planar-monitors",
      status: "queued",
    });
  }
  return {
    badge: `${monitors.length}`,
    children: monitors,
    icon: "layers",
    id: "model:definitions:planar-monitors",
    kind: "model.planar.monitors",
    label: "Planar Monitors",
    parentId: "model:definitions",
    selectable: true,
    status: "ready",
  };
}

export function buildUnscopedFrozenSpinsNodes(
  resources: ModelTreeResources,
): ExplorerNode | null {
  const unscoped = (resources.frozenSpins?.definitions ?? []).filter((definition) => {
    return frozenSpinsSelectorOwner(definition.selector) === null;
  });
  if (unscoped.length === 0) return null;
  const children: ExplorerNode[] = unscoped.map((definition) => ({
    id: `model:definitions:frozen-spins:${encodeURIComponent(definition.id)}`,
    kind: "object.frozen-spins",
    label: definition.name || "Frozen Spins",
    parentId: "model:definitions:frozen-spins",
    badge: definition.enabled === false ? "disabled" : "unscoped",
    constraintId: definition.id,
    icon: "shield",
    status: definition.enabled === false ? "degraded" : "ready",
    contextCommands: ["workspace.focus-selection"],
  }));
  return {
    badge: `${children.length}`,
    children,
    icon: "shield",
    id: "model:definitions:frozen-spins",
    kind: "model.frozen-spins",
    label: "Frozen Spins (Unscoped)",
    parentId: "model:definitions",
    selectable: true,
    status: "ready",
  };
}

export function buildDefinitionsNode(
  resources: ModelTreeResources,
): ExplorerNode {
  const children: ExplorerNode[] = [
    buildPlanarMonitorNodes(
      resources.planarMonitors,
      resources.planarMonitorDraft,
    ),
  ];
  const unscopedFrozen = buildUnscopedFrozenSpinsNodes(resources);
  if (unscopedFrozen) {
    children.push(unscopedFrozen);
  }
  return createExplorerNode({
    badge: "authoring",
    children,
    icon: "braces",
    id: "model:definitions",
    kind: "definitions.root",
    label: "Definitions",
    parentId: "model:session",
    selectable: true,
    status: "ready",
  });
}

export function buildUniverseNode(
  universe: NonNullable<ModelTreeSnapshot["universe"]>,
  children: ExplorerNode[],
): ExplorerNode {
  return createExplorerNode({
    id: "model:universe",
    kind: "universe.root",
    label: universe.label,
    parentId: "model:session",
    badge: formatSize(universe.size),
    icon: "shield",
    selectable: true,
    status: "ready",
    children,
  });
}

export function buildObjectsRootNode(
  objects: readonly ModelTreeObjectSnapshot[],
  resources: ModelTreeResources,
  physicsGraph: unknown | null,
  sharedDomainFreshness?: MeshFreshnessState,
): ExplorerNode {
  return createExplorerNode({
    id: "model:objects",
    kind: "objects.root",
    label: "Objects",
    parentId: "model:session",
    badge: `${objects.length}`,
    icon: "layers",
    selectable: true,
    status: "ready",
    contextCommands: [
      "geometry.add-box",
      "geometry.add-thin-film",
      "geometry.add-cylinder",
      "geometry.add-sphere",
      "geometry.add-ellipsoid",
      "geometry.add-woodpile",
      "geometry.add-cone",
      "geometry.add-torus",
      "geometry.add-polygon-prism",
      "geometry.import-stl",
      "explorer.expand-all",
      "explorer.collapse-all",
    ],
    children: objects.map((object) =>
      buildObjectExplorerNode(object, resources, physicsGraph, sharedDomainFreshness),
    ),
  });
}

export function buildCouplingsNode(couplings: readonly ModelTreeCouplingSnapshot[]): ExplorerNode | null {
  if (couplings.length === 0) return null;
  return {
    id: "model:physics:couplings",
    kind: "physics.couplings",
    label: "Couplings",
    parentId: "model:session",
    badge: `${couplings.length}`,
    icon: "activity",
    selectable: true,
    status: "ready",
    contextCommands: ["workspace.focus-selection"],
    children: couplings.map((coupling) => ({
      id: `model:physics:couplings:${coupling.id}`,
      kind: "physics.coupling" as const,
      label: coupling.label,
      parentId: "model:physics:couplings",
      badge: coupling.realizationStatus ?? coupling.kind,
      icon: "activity" as const,
      couplingId: coupling.id,
      status: couplingStatus(coupling),
      contextCommands: [
        "workspace.focus-selection",
        "couplings.disable",
        "couplings.delete",
      ],
    })),
  };
}

export function buildFieldDrivesNode(
  fieldDrives: readonly ModelTreeFieldDriveSnapshot[],
): ExplorerNode | null {
  if (fieldDrives.length === 0) return null;
  return {
    id: "model:physics:field-drives",
    kind: "physics.field-drives",
    label: "Field Drives",
    parentId: "model:session",
    badge: `${fieldDrives.length}`,
    icon: "wave",
    selectable: true,
    status: "ready",
    contextCommands: ["workspace.focus-selection"],
    children: fieldDrives.map((drive) => ({
      id: `model:physics:field-drives:${drive.id}`,
      kind: "physics.module" as const,
      label: drive.label,
      parentId: "model:physics:field-drives",
      badge: drive.waveformKind ?? drive.driveKind,
      icon: "wave" as const,
      physicsModuleId: drive.id,
      physicsModuleKind:
        drive.driveKind === "mask" ? "mask_field_drive" : "regional_field_drive",
      physicsScopeKind: "global" as const,
      status: drive.enabled === false ? ("degraded" as const) : ("ready" as const),
      contextCommands: ["workspace.focus-selection"],
    })),
  };
}

export function buildMechanicalBcsNode(
  mechanicalBcs: readonly ModelTreeMechanicalBcSnapshot[],
): ExplorerNode | null {
  if (mechanicalBcs.length === 0) return null;
  return {
    id: "model:physics:mechanical-bcs",
    kind: "physics.mechanical-bcs",
    label: "Mechanical BCs",
    parentId: "model:session",
    badge: `${mechanicalBcs.length}`,
    icon: "shield",
    selectable: true,
    status: "ready",
    contextCommands: ["workspace.focus-selection"],
    children: mechanicalBcs.map((bc) => ({
      id: `model:physics:mechanical-bcs:${bc.index}`,
      kind: "physics.mechanical-bc" as const,
      label: bc.label,
      parentId: "model:physics:mechanical-bcs",
      badge: bc.badge,
      icon: "shield" as const,
      mechanicalBcIndex: bc.index,
      status: "ready" as const,
      contextCommands: ["workspace.focus-selection"],
    })),
  };
}

export function buildAcousticDrivesNode(
  acousticDrives: readonly ModelTreeAcousticDriveSnapshot[],
): ExplorerNode | null {
  if (acousticDrives.length === 0) return null;
  return {
    id: "model:physics:acoustic-drives",
    kind: "physics.acoustic-drives",
    label: "Acoustic Drives",
    parentId: "model:session",
    badge: `${acousticDrives.length}`,
    icon: "wave",
    selectable: true,
    status: "ready",
    contextCommands: ["workspace.focus-selection"],
    children: acousticDrives.map((drive) => ({
      id: `model:physics:acoustic-drives:${drive.driveId}`,
      kind: "physics.acoustic-drive" as const,
      label: drive.label,
      parentId: "model:physics:acoustic-drives",
      badge: drive.badge,
      icon: "wave" as const,
      acousticDriveId: drive.driveId,
      objectId: drive.objectId || undefined,
      status: "ready" as const,
      contextCommands: ["workspace.focus-selection"],
    })),
  };
}

export function buildElectricBcsNode(
  electricBcs: readonly ModelTreeElectricBcSnapshot[],
): ExplorerNode | null {
  if (electricBcs.length === 0) return null;
  return {
    id: "model:physics:electric-bcs",
    kind: "physics.electric-bcs",
    label: "Electric BCs",
    parentId: "model:session",
    badge: `${electricBcs.length}`,
    icon: "sparkles",
    selectable: true,
    status: "ready",
    contextCommands: ["workspace.focus-selection"],
    children: electricBcs.map((bc) => ({
      id: `model:physics:electric-bcs:${bc.index}`,
      kind: "physics.electric-bc" as const,
      label: bc.label,
      parentId: "model:physics:electric-bcs",
      badge: bc.badge,
      icon: "sparkles" as const,
      electricBcIndex: bc.index,
      objectId: bc.objectId || undefined,
      status: "ready" as const,
      contextCommands: ["workspace.focus-selection"],
    })),
  };
}

export function buildMechanicalInterfacesNode(
  mechanicalInterfaces: readonly ModelTreeMechanicalInterfaceSnapshot[],
): ExplorerNode | null {
  if (mechanicalInterfaces.length === 0) return null;
  return {
    id: "model:physics:mechanical-interfaces",
    kind: "physics.mechanical-interfaces",
    label: "Mechanical Interfaces",
    parentId: "model:session",
    badge: `${mechanicalInterfaces.length}`,
    icon: "layers",
    selectable: true,
    status: "ready",
    contextCommands: ["workspace.focus-selection"],
    children: mechanicalInterfaces.map((iface) => ({
      id: `model:physics:mechanical-interfaces:${iface.id}`,
      kind: "physics.mechanical-interface" as const,
      label: iface.label,
      parentId: "model:physics:mechanical-interfaces",
      badge: iface.badge,
      icon: "layers" as const,
      mechanicalInterfaceId: iface.id,
      status: "ready" as const,
      contextCommands: ["workspace.focus-selection"],
    })),
  };
}


function couplingStatus(coupling: ModelTreeCouplingSnapshot): ExplorerNodeStatus {
  if (!coupling.enabled) return "degraded";
  if (coupling.realizationStatus?.includes("requires")) return "unsupported";
  if (coupling.realizationStatus?.includes("pending")) return "warning";
  return "ready";
}

export function buildPhysicsGraphUnavailableNode(
  status: ResourceStatus,
): ExplorerNode {
  const presentation = {
    idle: { label: "Physics graph unavailable", nodeStatus: "unavailable" as const },
    loading: { label: "Loading physics graph", nodeStatus: "queued" as const },
    stale: { label: "Physics graph stale", nodeStatus: "stale" as const },
    ready: { label: "Physics graph unavailable", nodeStatus: "unavailable" as const },
    error: { label: "Physics graph unavailable", nodeStatus: "failed" as const },
  }[status];
  return createExplorerNode({
    id: "model:physics:unresolved",
    kind: "physics.scope.unresolved",
    label: presentation.label,
    parentId: "model:session",
    badge: "graph resource",
    icon: "activity",
    selectable: true,
    status: presentation.nodeStatus,
  });
}

export function buildSessionRootNode(children: ExplorerNode[]): ExplorerNode {
  return createExplorerNode({
    id: "model:session",
    kind: "session.root",
    label: "Session Model",
    parentId: null,
    badge: "ProblemIR",
    icon: "folder",
    selectable: true,
    status: "ready",
    contextCommands: ["explorer.expand-all", "explorer.collapse-all"],
    children,
  });
}
