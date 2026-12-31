"use client";

import type { PlanarFieldSource, SceneResource } from "@/kernel/api/apiTypes";
import type { ResourceResult } from "@/kernel/resources/resourceTypes";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";

/** Both the viewport and its Inspector can request the default live slice.
 * Monitors and saved results have their own carriers. A nonempty scene may
 * also provide authored magnetization before the first mesh is built. */
export function usePlanarSamplingState({
  enabled, scene, source, snapshotId, stageId,
}: {
  enabled: boolean;
  scene: ResourceResult<SceneResource>;
  source: PlanarFieldSource;
  snapshotId?: string | null;
  stageId?: string | null;
}): "sample" | "pending" | "empty" {
  const liveDefault = source.kind === "default" && !snapshotId && !stageId;
  const noMesh = useSessionStatusSelector(
    ({ data, error, refreshError }) => !error && !refreshError &&
      data?.domain.cell_count === 0 && data.resources.mesh_revision === 0,
    { enabled: enabled && liveDefault },
  );
  if (!liveDefault || !noMesh || scene.error || scene.refreshError) return "sample";
  if (!scene.data) return scene.status === "ready" ? "sample" : "pending";
  // SceneResource omits the objects array when it is empty.
  return scene.data.objects?.length ? "sample" : "empty";
}
