import { useMemo } from "react";
import type { SceneResource } from "@/kernel/api/apiTypes";
import { useMeshSharedDomainReportResource } from "@/kernel/resources/geometryLifecycleResources";
import { resolveFreshAutomaticMeshSettings } from "./automaticMeshPreparationSettings";

export function useFreshAutomaticMeshSettings(
  scene: SceneResource | null | undefined,
  enabled = true,
) {
  const preparation = useMeshSharedDomainReportResource({ enabled });
  const sceneRevision = scene?.scene_revision ?? scene?.revision;
  return useMemo(
    () => enabled ? resolveFreshAutomaticMeshSettings(preparation.data, sceneRevision) : null,
    [enabled, preparation.data, sceneRevision],
  );
}
