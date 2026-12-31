import type { KernelEventMap } from "../events/eventTypes";
import type { KernelApi } from "../types";
import type { MeshBuildHistoryEntry } from "@/shared/domain/mesh/meshBuildHistory";

type HistoryRestorePayload = KernelEventMap["mesh:build-history-restore-requested"];

const pendingSharedDomainDrafts = new WeakMap<
  KernelApi["bus"],
  { scope: string; payload: HistoryRestorePayload }
>();

/** Consume the other half of a combined restore when its editor is opened. */
export function takePendingSharedDomainHistoryDraft(
  kernel: Pick<KernelApi, "bus" | "api">,
): HistoryRestorePayload | null {
  const pending = pendingSharedDomainDrafts.get(kernel.bus);
  if (!pending) return null;
  pendingSharedDomainDrafts.delete(kernel.bus);
  return pending.scope === kernel.api?.resourceCacheScope ? pending.payload : null;
}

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
    if (entry.meshTarget === "shared_domain" && Object.hasOwn(snapshot, "shared_domain")) return "shared_domain";
    if (Object.hasOwn(snapshot, "universe")) return "universe";
    if (Object.hasOwn(snapshot, "shared_domain")) return "shared_domain";
  }
  return null;
}

/** Deliver once after the selected editor mounts and loads its canonical base. */
export function restoreMeshHistoryToDraft(
  kernel: Pick<KernelApi, "bus" | "selection"> &
    Partial<Pick<KernelApi, "api">>,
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

  // A new restore supersedes any pending half of an earlier restore.
  pendingSharedDomainDrafts.delete(kernel.bus);

  let offSelection = () => {};
  const offReady = kernel.bus.on("mesh:build-history-editor-ready", (event) => {
    if (event.target !== target || kernel.selection.get().nodeId !== nodeId) return;
    offReady();
    offSelection();
    const scope = kernel.api?.resourceCacheScope;
    const shared = entry.canonicalPolicySnapshot?.shared_domain;
    if (target === "universe" && scope && shared && typeof shared === "object" && !Array.isArray(shared)) {
      pendingSharedDomainDrafts.set(kernel.bus, { scope, payload });
    }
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
