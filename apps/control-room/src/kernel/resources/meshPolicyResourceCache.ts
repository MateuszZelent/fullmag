import type { MeshObjectConfigReplaceRequest, MeshObjectConfigResource, ResourceRevision } from "../api/apiTypes";
import type { ControlRoomApi } from "../api/ControlRoomApi";
import { objectMeshPolicyWireRequest } from "../api/objectMeshPolicyWire";
import { resourceRuntimeKeyForClientScope } from "./resourceClientScope";
import type { ResourceInvalidationController } from "./ResourceInvalidationController";
import {
  sharedResourceRuntimeStore,
  type ResourceRuntimeStore,
} from "./ResourceRuntimeStore";

let meshPolicyPublicationSequence = 0;

export function resolveMeshPolicyResourceRevision(
  data:
    | {
        config?: unknown;
        effective_config?: unknown;
        revision?: ResourceRevision | null;
      }
    | null
    | undefined,
): ResourceRevision | null {
  if (!data || typeof data !== "object") return null;
  const record = data as Record<string, unknown>;
  const baseRevision =
    typeof record.revision === "number" || typeof record.revision === "string"
      ? record.revision
      : 0;
  const configFingerprint =
    record.config === undefined || record.config === null
      ? "null"
      : JSON.stringify(record.config);
  return `${baseRevision}:${configFingerprint}`;
}

export function publishCommittedMeshPolicyResource<
  TPolicy extends {
    config?: unknown;
    effective_config?: unknown;
    revision?: number;
  },
>(
  resources: ResourceInvalidationController | null | undefined,
  unscopedResourceKey: string,
  sessionScopeKey: string | null | undefined,
  policyResource: TPolicy,
  resourceCacheScope?: string | null,
  runtimeStore: ResourceRuntimeStore<TPolicy> =
    sharedResourceRuntimeStore as ResourceRuntimeStore<TPolicy>,
): void {
  if (!resources) return;
  const revisionToken: ResourceRevision =
    resolveMeshPolicyResourceRevision(policyResource) ??
    `policy:${policyResource.revision ?? 0}:${++meshPolicyPublicationSequence}`;
  const publish = resourceCacheScope
    ? runtimeStore.updateObservedData.bind(runtimeStore)
    : runtimeStore.updateData.bind(runtimeStore);

  publish(
    resourceRuntimeKeyForClientScope(unscopedResourceKey, resourceCacheScope),
    policyResource,
    revisionToken,
  );
  if (sessionScopeKey) {
    const scopedKey = `${sessionScopeKey}|${unscopedResourceKey}`;
    publish(
      resourceRuntimeKeyForClientScope(scopedKey, resourceCacheScope),
      policyResource,
      revisionToken,
    );
    if (typeof resources.invalidate === "function") {
      resources.invalidate(scopedKey, revisionToken);
    }
  }
  if (typeof resources.invalidate === "function") {
    resources.invalidate(unscopedResourceKey, revisionToken);
  }
}

function comparableObjectPolicy(config: MeshObjectConfigReplaceRequest["config"]): string {
  if (config == null) return "null";
  // Compare the entire replacement, including rule IDs, geometry, provenance
  // and list order. Serde fills defaults and sorts map keys on read-back.
  const normalized = {
    hmax: "", hmin: "", growth_rate: "", build_requested: false,
    size_fields: [], operations: [],
    ...objectMeshPolicyWireRequest({ config }).config,
  };
  return JSON.stringify(normalized, (_, value: unknown) =>
    value && typeof value === "object" && !Array.isArray(value)
      ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0))
      : value);
}

/** A missing PUT response is ambiguous. Read once within the same session.
 * Never repeat the write or assume that a revision bump proves success. */
export async function saveObjectPolicyWithReadback(
  meshing: Pick<ControlRoomApi["meshing"], "replaceObjectPolicy" | "objectPolicy">,
  objectId: string,
  request: MeshObjectConfigReplaceRequest & { expected_revision: number },
  sessionScopeKey: string,
): Promise<MeshObjectConfigResource> {
  const options = { sessionScopeKey };
  try {
    return await meshing.replaceObjectPolicy(objectId, request, options);
  } catch (error) {
    const status = error && typeof error === "object" && "status" in error ? error.status : null;
    if (status !== 0 && status !== 502 && status !== 503 && status !== 504) throw error;
    const saved = await meshing.objectPolicy(objectId, options).catch(() => null);
    if (saved?.object_id === objectId && saved.revision > request.expected_revision &&
        comparableObjectPolicy(saved.config) === comparableObjectPolicy(request.config)) {
      return saved;
    }
    throw new Error("Save unconfirmed. Your draft is retained. Review the saved policy before applying again.", { cause: error });
  }
}
