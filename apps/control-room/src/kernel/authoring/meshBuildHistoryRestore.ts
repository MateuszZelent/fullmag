import {
  MESH_SEMANTICS_RESOURCE_KEY,
  MESH_SHARED_DOMAIN_POLICY_RESOURCE_KEY,
  MESH_UNIVERSE_POLICY_RESOURCE_KEY,
  SCENE_RESOURCE_KEY,
} from "../resources/geometryLifecycleResources";
import type { KernelApi } from "../types";
import type { MeshBuildHistoryEntry } from "@/shared/domain/mesh/meshBuildHistory";

export function meshHistoryRestoreTarget(entry: MeshBuildHistoryEntry): string | null {
  const snapshot = entry.canonicalPolicySnapshot;
  if (!snapshot) return null;
  const objectId = entry.meshTarget?.match(/^(?:object_mesh|object):(.+)$/)?.[1];
  if (
    objectId &&
    snapshot.objects &&
    typeof snapshot.objects === "object" &&
    Object.hasOwn(snapshot.objects, objectId)
  ) {
    return `object:${objectId}`;
  }
  if (
    entry.meshTarget &&
    /^(study_domain|shared_domain|universe|airbox)$/.test(entry.meshTarget)
  ) {
    if (Object.hasOwn(snapshot, "universe")) return "universe";
    if (Object.hasOwn(snapshot, "shared_domain")) return "shared_domain";
  }
  return null;
}

/** Deliver once after the selected editor mounts and loads its canonical base. */
export function restoreMeshHistoryToDraft(
  kernel: Pick<KernelApi, "bus" | "selection"> &
    Partial<Pick<KernelApi, "api" | "resources">>,
  entry: MeshBuildHistoryEntry,
): void {
  const target = meshHistoryRestoreTarget(entry);
  if (!target || !entry.canonicalPolicySnapshot) return;
  const objectId = target.startsWith("object:") ? target.slice("object:".length) : null;
  const isSharedDomainOnly = target === "shared_domain";
  const nodeId = objectId
    ? `model:object:${objectId}:mesh`
    : isSharedDomainOnly
      ? "model:mesh:shared-domain"
      : "model:airbox:mesh:parameters";
  const payload = {
    buildId: entry.buildId ?? undefined,
    commandId: entry.commandId ?? undefined,
    entryId: entry.id,
    meshTarget: entry.meshTarget,
    snapshot: structuredClone(entry.canonicalPolicySnapshot),
  };

  // When restoring a combined study_domain build that includes both `universe`
  // and `shared_domain`, also persist the `shared_domain` policy so neither half
  // of the study_domain snapshot is dropped.
  if (
    target === "universe" &&
    Object.hasOwn(entry.canonicalPolicySnapshot, "shared_domain") &&
    entry.canonicalPolicySnapshot.shared_domain &&
    typeof entry.canonicalPolicySnapshot.shared_domain === "object" &&
    !Array.isArray(entry.canonicalPolicySnapshot.shared_domain) &&
    typeof kernel.api?.meshing?.sharedDomain?.replacePolicy === "function"
  ) {
    const sharedConfig = structuredClone(
      entry.canonicalPolicySnapshot.shared_domain as Record<string, unknown>,
    );
    void Promise.resolve(
      kernel.api.meshing.sharedDomain.replacePolicy({ config: sharedConfig as never }),
    )
      .then((next) => {
        const rev =
          next && typeof (next as { revision?: unknown }).revision === "number"
            ? (next as { revision: number }).revision
            : `history-restore:${Date.now()}`;
        kernel.resources?.invalidate?.(MESH_SHARED_DOMAIN_POLICY_RESOURCE_KEY, rev);
        kernel.resources?.invalidate?.(MESH_UNIVERSE_POLICY_RESOURCE_KEY, rev);
        kernel.resources?.invalidate?.(MESH_SEMANTICS_RESOURCE_KEY, rev);
        kernel.resources?.invalidate?.(SCENE_RESOURCE_KEY, rev);
      })
      .catch(() => {
        // Non-fatal: the Airbox draft restore still proceeds cleanly.
      });
  }

  let offSelection = () => {};
  const offReady = kernel.bus.on("mesh:build-history-editor-ready", (event) => {
    if (event.target !== target || kernel.selection.get().nodeId !== nodeId) return;
    offReady();
    offSelection();
    kernel.bus.emit("mesh:build-history-restore-requested", payload);
  });
  offSelection = kernel.selection.subscribe((selection) => {
    if (selection.nodeId === nodeId) return;
    offReady();
    offSelection();
  });
  kernel.selection.set(
    objectId
      ? {
          kind: "object.mesh",
          nodeId,
          objectId,
          label: objectId,
          ref: {
            kind: "object.mesh",
            nodeId,
            objectId,
            type: "scene-object",
            visualizationTargetId: `object:${objectId}`,
          },
        }
      : isSharedDomainOnly
        ? {
            kind: "mesh.shared-domain",
            nodeId,
            objectId: null,
            label: "Shared Domain",
            ref: null,
          }
        : {
            kind: "airbox.mesh.parameters",
            nodeId,
            objectId: null,
            label: "Airbox Parameters",
            ref: {
              kind: "airbox.mesh.parameters",
              nodeId,
              type: "airbox",
              visualizationTargetId: "airbox",
            },
          },
    "mesh",
  );
  if (kernel.selection.get().nodeId !== nodeId) {
    offReady();
    offSelection();
  }
}
