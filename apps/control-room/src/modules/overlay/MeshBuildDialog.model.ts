import { UNKNOWN_MESH_COMMAND_LANE_REASON, resolveMeshCommandLane, type MeshCommandLane } from "@/kernel/authoring/geometryLifecycleCommandContributions";

export function resolveMeshBuildDialogLane(
  discretization: unknown,
): MeshCommandLane {
  return resolveMeshCommandLane(discretization);
}

export function shouldLoadMeshBuildDialogFemResources(
  open: boolean,
  lane: MeshCommandLane,
): boolean {
  return open && lane === "fem";
}

export function meshBuildDialogUnavailableMessage(
  lane: MeshCommandLane,
  fdmGridRefreshReason?: string,
): string | null {
  if (lane === "fdm") {
    return (
      fdmGridRefreshReason ??
      "FDM grid and membership masks are rebuilt by an atomic execution-plan replan. Use Mesh → Build Grid."
    );
  }
  if (lane === "unknown") return UNKNOWN_MESH_COMMAND_LANE_REASON;
  return null;
}

export function fdmGridPreflightState(
  requestedRevision: number | null,
  sceneRevision: number | null,
  statusRevision: number | null | undefined,
): "pending" | "current" | "stale" {
  if (requestedRevision === null) return "pending";
  if ((sceneRevision ?? -1) > requestedRevision || (statusRevision ?? -1) > requestedRevision) {
    return "stale";
  }
  return sceneRevision === requestedRevision && statusRevision === requestedRevision
    ? "current"
    : "pending";
}


export function resolveMeshBuildSceneRevision(
  resourceRevision: number | null,
  statusRevision: number | null | undefined,
): number | null {
  return resourceRevision !== null && resourceRevision === statusRevision
    ? resourceRevision
    : null;
}

export interface FdmGridExtentMismatch {
  axis: "X" | "Y" | "Z";
  cellCount: number;
  cellSizeM: number;
  extentM: number;
  realizedExtentM: number;
}

export interface FdmGeometryBounds {
  min: readonly number[];
  max: readonly number[];
}

export function unionFdmMagneticObjectBounds(
  bounds: readonly (FdmGeometryBounds | null)[],
): { min: [number, number, number]; max: [number, number, number] } | null {
  const valid = bounds.flatMap((entry) => {
    if (!entry || entry.min.length < 3 || entry.max.length < 3) return [];
    const min = entry.min.slice(0, 3);
    const max = entry.max.slice(0, 3);
    if (
      !min.every((value) => Number.isFinite(value)) ||
      !max.every((value) => Number.isFinite(value)) ||
      min.some((value, axis) => max[axis]! < value) ||
      !min.some((value, axis) => max[axis]! > value)
    ) return [];
    return [{ min, max }];
  });
  if (valid.length === 0) return null;
  return {
    min: [0, 1, 2].map((axis) => Math.min(...valid.map((entry) => entry.min[axis]!))) as [number, number, number],
    max: [0, 1, 2].map((axis) => Math.max(...valid.map((entry) => entry.max[axis]!))) as [number, number, number],
  };
}

export function resolveFdmCellSpacingFromShape(
  bounds: { min: readonly number[]; max: readonly number[] } | null,
  shape: readonly number[] | null,
): [number, number, number] | null {
  if (!bounds || !shape || shape.length < 3) return null;
  const spacing = [0, 1, 2].map((axis) => {
    const extent = bounds.max[axis] - bounds.min[axis];
    const count = shape[axis];
    return Number.isFinite(extent) && extent > 0 && Number.isInteger(count) && count > 0
      ? extent / count
      : NaN;
  });
  return spacing.every((value) => Number.isFinite(value) && value > 0)
    ? (spacing as [number, number, number])
    : null;
}

export function fdmGridExtentMismatch(
  bounds: { min: readonly number[]; max: readonly number[] } | null,
  spacing: readonly number[] | null,
  tolerance = 1e-6,
): FdmGridExtentMismatch | null {
  if (!bounds || !spacing || spacing.length < 3) return null;
  const axes = ["X", "Y", "Z"] as const;
  for (const axis of [0, 1, 2]) {
    const extent = bounds.max[axis] - bounds.min[axis];
    const cellSizeM = spacing[axis];
    if (!Number.isFinite(extent) || extent <= 0 || !Number.isFinite(cellSizeM) || cellSizeM <= 0) continue;
    const cellCount = Math.max(1, Math.round(extent / cellSizeM));
    const realizedExtentM = cellCount * cellSizeM;
    if (Math.abs(realizedExtentM - extent) / extent > tolerance) {
      return { axis: axes[axis]!, cellCount, cellSizeM, extentM: extent, realizedExtentM };
    }
  }
  return null;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

function hasFinitePositiveVector(value: unknown, requireAllPositive: boolean): boolean {
  if (!Array.isArray(value) || value.length < 3) return false;
  const values = value.slice(0, 3);
  if (!values.every((component) => typeof component === "number" && Number.isFinite(component))) {
    return false;
  }
  return requireAllPositive
    ? values.every((component) => (component as number) > 0)
    : values.some((component) => (component as number) > 0);
}

export function femMeshAirboxBlockReason(
  scene: unknown,
  universePolicy: unknown,
): string | null {
  const study = asRecord(asRecord(scene)?.study);
  if (study?.demag_enabled !== true) return null;
  const policy = asRecord(universePolicy);
  const config = asRecord(policy?.config) ?? {};
  const effective = asRecord(policy?.effective_config) ?? {};
  const mode = typeof config.mode === "string"
    ? config.mode
    : typeof effective.mode === "string"
      ? effective.mode
      : "auto";
  const padding = config.padding ?? effective.padding;
  const size = config.size ?? effective.size;
  if (mode === "manual" && hasFinitePositiveVector(size, true)) return null;
  if (mode === "auto" && hasFinitePositiveVector(padding, false)) return null;
  return "Demagnetization needs a surrounding Airbox. Set positive Auto padding or define a positive Manual box in Airbox → Mesh Parameters.";
}
