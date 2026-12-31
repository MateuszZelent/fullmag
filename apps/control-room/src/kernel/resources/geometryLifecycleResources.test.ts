import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";

import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import type { DomainMetaResource, SceneResource } from "../api/apiTypes";
import {
  DATA_MESH_REGION_MEMBERSHIP_PATH,
  DATA_MESH_REGION_MEMBERSHIPS_PATH,
  DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH,
  DATA_FDM_REGION_MEMBERSHIP_SCOPED_PATH,
  DATA_FDM_REGION_MEMBERSHIPS_PATH,
  MESHING_BUILDS_CURRENT_PATH,
  MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
  MESHING_HISTOGRAM_BIN_ELEMENTS_PATH,
  MESHING_SHARED_DOMAIN_REPORT_PATH,
  MESHING_OBJECT_QUALITY_PATH,
  MESHING_OBJECT_POLICY_PATH,
  MESHING_OBJECT_REPORT_PATH,
  MESHING_OBJECT_TOPOLOGY_PATH,
  MESHING_REGION_QUALITY_PATH,
  MESHING_UNIVERSE_POLICY_PATH,
  MODEL_OBJECT_INTERACTION_PATH,
  MODEL_GEOMETRY_CAPABILITIES_PATH,
  MODEL_GEOMETRY_DIAGNOSTICS_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_MAGNETIZATION_ASSET_PATH,
  MODEL_REALIZED_REGIONS_PATH,
  MODEL_REGION_DIAGNOSTICS_PATH,
  MODEL_SCENE_PATH,
  SESSION_CURRENT_PATH,
  VISUALIZATION_STATE_PATH,
} from "../api/apiPaths";
import {
  buildStudyGlobalMergePatch,
  createStudyGlobalDraft,
} from "@/modules/inspector/panels/StudyGlobalAuthoringModel";
import { ResourceInvalidationController } from "./ResourceInvalidationController";
import { SESSION_STATUS_RESOURCE_KEY } from "./useSessionStatus";
import { sessionScopedResourceKey } from "./sessionResourceIdentity";
import { ResourceRuntimeStore } from "./ResourceRuntimeStore";
import { resourceRuntimeKeyForClientScope } from "./resourceClientScope";

import {
  GEOMETRY_DIAGNOSTICS_RESOURCE_KEY,
  GEOMETRY_CAPABILITIES_RESOURCE_KEY,
  GEOMETRY_VALIDATION_RESOURCE_KEY,
  FDM_REGION_MEMBERSHIPS_RESOURCE_KEY,
  FDM_REGION_MEMBERSHIP_BINARY_RESOURCE_KEY,
  MESH_BUILD_CURRENT_RESOURCE_KEY,
  MESH_BUILD_LATEST_SUCCESSFUL_RESOURCE_KEY,
  MESH_SUMMARY_RESOURCE_KEY,
  MESH_SEMANTICS_RESOURCE_KEY,
  MESH_UNIVERSE_POLICY_RESOURCE_KEY,
  MESH_REGION_MEMBERSHIPS_RESOURCE_KEY,
  MODEL_REGION_DIAGNOSTICS_RESOURCE_KEY,
  MODEL_REALIZED_REGIONS_RESOURCE_KEY,
  SCENE_RESOURCE_KEY,
  VISUALIZATION_STATE_RESOURCE_KEY,
  resolveJsonResourceRevision,
  refreshPublishedMesh,
  resolveRegionCoefficientsRevision,
  resolveRegionRealizationRevision,
  resolveFdmRegionMembershipBinaryResourceKey,
  resolveFdmRegionMembershipDescriptorResult,
  resolveFdmRegionMembershipBinaryResult,
  resolveFdmRegionMembershipRevision,
  shouldLoadSingleGridFdmResources,
  resolveDomainPresentationRevision,
  resolveMeshHistogramBinElementsResourceKey,
  meshRegionMembershipResourceKey,
  resolveMeshRegionMembershipRevision,
  resolveMeshRegionMembershipsRevision,
  resolveMeshRegionMembershipsResourceKey,
  resolveMeshRegionMembershipListRevision,
  resolveMeshRegionQualityResourceKey,
  resolveMeshSharedDomainManifestRevision,
  resolveMagnetizationAssetResourceKey,
  resolveMagnetizationAssetResourceRevision,
  resolveObjectMeshQualityResourceKey,
  resolveObjectMeshPolicyResourceKey,
  resolveObjectMeshReportResourceKey,
  resolveObjectInteractionResourceKey,
  resolveObjectTopologyResourceKey,
  resolveSceneResourceRevision,
  resolveVisualizationStateRevision,
  publishCommittedSceneResource,
} from "./geometryLifecycleResources";

function committedScene(revision: number, objectId: string): SceneResource {
  return {
    objects: [{ id: objectId } as never],
    revision,
  } as SceneResource;
}

function deferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
} {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((promiseResolve) => {
    resolve = promiseResolve;
  });
  return { promise, resolve };
}

async function assertPendingSceneRefreshSurvivesAck({
  activeRevision,
  clientScope,
  requestedRevision,
  sessionScopeKey,
}: {
  activeRevision: number | string | null;
  clientScope?: string;
  requestedRevision: number | string | null;
  sessionScopeKey?: string;
}): Promise<void> {
  const resources = new ResourceInvalidationController(
    new EventBus<KernelEventMap>(),
  );
  const runtimeStore = new ResourceRuntimeStore<SceneResource>();
  const resourceKey = sessionScopeKey
    ? `${sessionScopeKey}|${MODEL_SCENE_PATH}`
    : MODEL_SCENE_PATH;
  const runtimeResourceKey = resourceRuntimeKeyForClientScope(
    resourceKey,
    clientScope,
  );
  const previous = committedScene(5, "retained-before-refresh");
  const newest = committedScene(7, "refresh-result");
  const pending = deferred<SceneResource>();
  const signals: AbortSignal[] = [];
  const unsubscribe = runtimeStore.subscribe(runtimeResourceKey, () => {});

  if (requestedRevision !== null) {
    resources.invalidate(resourceKey, requestedRevision);
  }
  runtimeStore.updateData(runtimeResourceKey, previous, 5);
  const refresh = runtimeStore.ensureLoad({
    externalRevision: activeRevision,
    load: ({ signal }) => {
      signals.push(signal);
      return pending.promise;
    },
    resourceKey: runtimeResourceKey,
    resolveRevision: (scene) => scene.revision ?? null,
  });
  expect(runtimeStore.getSnapshot(runtimeResourceKey)).toMatchObject({
    data: previous,
    revision: activeRevision,
    status: "stale",
  });
  expect(resources.getRevision(resourceKey)).toBe(requestedRevision);

  publishCommittedSceneResource(
    resources,
    committedScene(6, "commit-ack"),
    6,
    runtimeStore,
    false,
    sessionScopeKey,
    clientScope,
  );

  expect(signals[0]?.aborted).toBe(false);
  expect(runtimeStore.getSnapshot(runtimeResourceKey).data).toBe(previous);
  pending.resolve(newest);
  await refresh;
  expect(runtimeStore.getSnapshot(runtimeResourceKey)).toMatchObject({
    data: newest,
    revision: 7,
    status: "ready",
  });
  unsubscribe();
}

describe("geometry lifecycle resources", () => {
  it("refreshes stale status and the scoped mesh after returning to a completed build", () => {
    const resources = new ResourceInvalidationController(new EventBus<KernelEventMap>());
    const active = { sessionId: "ni", sessionEpoch: "12", requestScopeEpoch: "4" };
    const other = { ...active, sessionId: "other" };
    const dependents = [
      MESHING_SHARED_DOMAIN_REPORT_PATH,
      MESHING_OBJECT_QUALITY_PATH.replace("{object_id}", "ni"),
      MESHING_OBJECT_REPORT_PATH.replace("{object_id}", "ni"),
      MESH_BUILD_LATEST_SUCCESSFUL_RESOURCE_KEY,
      MESH_SUMMARY_RESOURCE_KEY,
      MESH_SEMANTICS_RESOURCE_KEY,
    ];
    let statusUpdates = 0;
    let reports = 0;
    let unrelated = 0;
    resources.subscribe(SESSION_STATUS_RESOURCE_KEY, () => { statusUpdates++; });
    for (const key of dependents) {
      resources.subscribe(sessionScopedResourceKey(active, key), () => { reports++; });
      resources.subscribe(sessionScopedResourceKey(other, key), () => { unrelated++; });
    }
    for (const key of [MESH_BUILD_CURRENT_RESOURCE_KEY, MESHING_OBJECT_POLICY_PATH]) {
      resources.subscribe(sessionScopedResourceKey(active, key), () => { unrelated++; });
    }
    for (const published of [null, 0, 1, NaN, 1.5]) {
      refreshPublishedMesh(resources, active, 1, published);
    }
    refreshPublishedMesh(resources, null, 1, 3);
    refreshPublishedMesh(resources, active, null, 3);
    expect([statusUpdates, reports, unrelated]).toEqual([0, 0, 0]);
    // The D100K publication advances mesh 1 to 3 while the UI is in another session.
    refreshPublishedMesh(resources, active, 1, 3);
    refreshPublishedMesh(resources, active, 1, 3);
    refreshPublishedMesh(resources, active, 3, 3);
    expect([statusUpdates, reports, unrelated]).toEqual([1, dependents.length, 0]);
    refreshPublishedMesh(resources, active, 3, 4);
    expect([statusUpdates, reports, unrelated]).toEqual([2, 2 * dependents.length, 0]);
  });

  it("session-scopes model and geometry resource hooks", () => {
    const source = readFileSync(
      new URL("./geometryLifecycleResources.ts", import.meta.url),
      "utf8",
    );
    const modelHooks = source.slice(
      source.indexOf("export function useSceneResource"),
      source.indexOf("export function useMeshBuildCurrent"),
    );
    const meshingHooks = source.slice(
      source.indexOf("export function useMeshBuildCurrent"),
      source.indexOf("export function useMeshRegionMembershipResource"),
    );

    expect(source).toContain(
      'import { useSessionScopedResourceKey } from "./useSessionScopedResourceKey"',
    );
    expect(modelHooks).toContain("useSessionScopedResourceKey");
    expect(modelHooks).toContain(
      "enabled: options.enabled !== false && sessionIdentity !== null",
    );
    expect(meshingHooks).toContain("useSessionScopedResourceKey");
    expect(meshingHooks).toContain(
      "enabled: options.enabled !== false && sessionIdentity !== null",
    );
  });

  it("session-scopes membership descriptors and decoded binary caches", () => {
    const source = readFileSync(
      new URL("./geometryLifecycleResources.ts", import.meta.url),
      "utf8",
    );
    const membershipHooks = source.slice(
      source.indexOf("export function useMeshRegionMembershipResource"),
      source.indexOf("export function resolveFdmRegionMembershipDescriptorResult"),
    );
    const binaryHook = source.slice(
      source.indexOf("export function useFdmRegionMembershipBinaryResource"),
      source.indexOf("export function resolveFdmRegionMembershipBinaryResult"),
    );

    expect(membershipHooks).toContain("useSessionScopedResourceKey");
    expect(binaryHook).toContain("useSessionScopedResourceKey");
    // The scoped key comes from the shared hook; the loader forwards the
    // session scope to the binary facade instead of rebuilding the key.
    expect(binaryHook).toContain("const { resourceKey, sessionIdentity }");
    expect(binaryHook).toContain("sessionScopeKey,");
    expect(binaryHook).toContain("fdmRegionMembershipBinaryCache.peek(resourceKey)");
    expect(binaryHook).toContain("sessionIdentity !== null");
  });

  it("does not request single-grid FDM membership while multilayer layout is active or unresolved", () => {
    expect(
      shouldLoadSingleGridFdmResources(true, "loading", null),
    ).toBe(false);
    expect(
      shouldLoadSingleGridFdmResources(true, "ready", {
        available: true,
      }),
    ).toBe(false);
    expect(
      shouldLoadSingleGridFdmResources(true, "ready", {
        available: false,
      }),
    ).toBe(true);
    expect(
      shouldLoadSingleGridFdmResources(true, "error", null),
    ).toBe(true);
    expect(
      shouldLoadSingleGridFdmResources(false, "ready", {
        available: false,
      }),
    ).toBe(false);
  });

  it("allows object FEM resources to be disabled for the explicit FDM lane", () => {
    const source = readFileSync(
      new URL("./geometryLifecycleResources.ts", import.meta.url),
      "utf8",
    ).replace(/\r\n/g, "\n");
    for (const hookName of [
      "useObjectTopologyResource",
      "useObjectMeshReportResource",
      "useObjectMeshQualityResource",
      "useObjectMeshSizeFieldResource",
      "useObjectMeshPolicyResource",
    ]) {
      const hookStart = source.indexOf(`export function ${hookName}`);
      expect(hookStart, hookName).toBeGreaterThanOrEqual(0);
      const hookSource = source.slice(hookStart, source.indexOf("\n}\n", hookStart) + 3);
      expect(hookSource, hookName).toContain("options: ResourceHookOptions = {}");
      expect(hookSource, hookName).toContain("options.enabled !== false");
      expect(hookSource, hookName).toContain("enabled,");
    }
  });

  it("uses canonical v2 resource paths as hook keys", () => {
    expect(SCENE_RESOURCE_KEY).toBe(MODEL_SCENE_PATH);
    expect(GEOMETRY_CAPABILITIES_RESOURCE_KEY).toBe(
      MODEL_GEOMETRY_CAPABILITIES_PATH,
    );
    expect(GEOMETRY_VALIDATION_RESOURCE_KEY).toBe(
      MODEL_GEOMETRY_VALIDATION_PATH,
    );
    expect(GEOMETRY_DIAGNOSTICS_RESOURCE_KEY).toBe(
      MODEL_GEOMETRY_DIAGNOSTICS_PATH,
    );
    expect(MODEL_REGION_DIAGNOSTICS_RESOURCE_KEY).toBe(
      MODEL_REGION_DIAGNOSTICS_PATH,
    );
    expect(resolveMagnetizationAssetResourceKey("mag:free layer")).toBe(
      MODEL_MAGNETIZATION_ASSET_PATH.replace(
        "{asset_id}",
        "mag%3Afree%20layer",
      ),
    );
    expect(MODEL_REALIZED_REGIONS_RESOURCE_KEY).toBe(
      MODEL_REALIZED_REGIONS_PATH,
    );
    expect(MESH_BUILD_CURRENT_RESOURCE_KEY).toBe(MESHING_BUILDS_CURRENT_PATH);
    expect(MESH_BUILD_LATEST_SUCCESSFUL_RESOURCE_KEY).toBe(
      MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
    );
    expect(MESH_UNIVERSE_POLICY_RESOURCE_KEY).toBe(
      MESHING_UNIVERSE_POLICY_PATH,
    );
    expect(MESH_REGION_MEMBERSHIPS_RESOURCE_KEY).toBe(
      DATA_MESH_REGION_MEMBERSHIPS_PATH,
    );
    expect(FDM_REGION_MEMBERSHIPS_RESOURCE_KEY).toBe(
      DATA_FDM_REGION_MEMBERSHIPS_PATH,
    );
    expect(FDM_REGION_MEMBERSHIP_BINARY_RESOURCE_KEY).toBe(
      DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH,
    );
    expect(resolveFdmRegionMembershipBinaryResourceKey("film:core")).toBe(
      `${DATA_FDM_REGION_MEMBERSHIP_SCOPED_PATH}:film%3Acore`,
    );
    expect(resolveFdmRegionMembershipBinaryResourceKey("film:core", "r7")).toBe(
      `${DATA_FDM_REGION_MEMBERSHIP_SCOPED_PATH}:film%3Acore#revision=r7`,
    );
    expect(
      resolveFdmRegionMembershipBinaryResourceKey("film:core", "r7", "film"),
    ).toBe(
      `${DATA_FDM_REGION_MEMBERSHIP_SCOPED_PATH}:owner:film:region:film%3Acore#revision=r7`,
    );
    expect(VISUALIZATION_STATE_RESOURCE_KEY).toBe(VISUALIZATION_STATE_PATH);
    expect(resolveObjectTopologyResourceKey("box 1")).toBe(
      MESHING_OBJECT_TOPOLOGY_PATH.replace("{object_id}", "box%201"),
    );
    expect(resolveObjectMeshReportResourceKey("box 1")).toBe(
      MESHING_OBJECT_REPORT_PATH.replace("{object_id}", "box%201"),
    );
    expect(resolveObjectMeshQualityResourceKey("box 1")).toBe(
      MESHING_OBJECT_QUALITY_PATH.replace("{object_id}", "box%201"),
    );
    expect(resolveMeshRegionQualityResourceKey("film:core")).toBe(
      MESHING_REGION_QUALITY_PATH.replace("{region_id}", "film%3Acore"),
    );
    expect(resolveObjectMeshPolicyResourceKey("box 1")).toBe(
      MESHING_OBJECT_POLICY_PATH.replace("{object_id}", "box%201"),
    );
    expect(resolveObjectInteractionResourceKey("box 1", "interfacial_dmi")).toBe(
      MODEL_OBJECT_INTERACTION_PATH.replace("{object_id}", "box%201").replace(
        "{interaction_kind}",
        "interfacial_dmi",
      ),
    );
    expect(
      resolveMeshHistogramBinElementsResourceKey({
        binIndex: 12,
        meshId: "study domain",
        metric: "characteristic_size",
        partId: "airbox part",
      }),
    ).toBe(
      MESHING_HISTOGRAM_BIN_ELEMENTS_PATH.replace("{mesh_id}", "study%20domain")
        .replace("{part_id}", "airbox%20part")
        .replace("{metric}", "characteristic_size")
        .replace("{bin_index}", "12"),
    );
  });

  it("resolves scene and generic json revisions without schema-specific stores", () => {
    expect(resolveSceneResourceRevision({ revision: 9 })).toBe(9);
    expect(resolveSceneResourceRevision({ scene_revision: 11 })).toBe(11);
    expect(resolveSceneResourceRevision({ objects: [] })).toBeNull();
    expect(resolveJsonResourceRevision({ revision: "mesh-7" })).toBe("mesh-7");
    expect(resolveJsonResourceRevision(null)).toBeNull();
    expect(resolveVisualizationStateRevision({ revision: 15 } as never)).toBe(15);
  });

  it("keys geometry validation by its typed scene revision", () => {
    const source = readFileSync(
      new URL("./geometryLifecycleResources.ts", import.meta.url),
      "utf8",
    ).replace(/\r\n/g, "\n");
    const hookStart = source.indexOf("export function useGeometryValidationResource");
    const hookSource = source.slice(hookStart, source.indexOf("\n}\n", hookStart) + 3);

    expect(hookSource).toContain("resolveRevision: resolveSceneResourceRevision");
    expect(hookSource).not.toContain("resolveRevision: resolveJsonResourceRevision");
  });

  it("keys region-owned resources by independent realization revisions", () => {
    expect(
      resolveRegionRealizationRevision({
        region_topology_revision: 4,
        region_membership_revision: 5,
        region_coefficients_revision: 6,
        region_initial_state_revision: 7,
      }),
    ).toBe("4:5:6:7");
    expect(
      resolveRegionCoefficientsRevision({ region_coefficients_revision: 6 }),
    ).toBe(6);
    expect(
      resolveRegionCoefficientsRevision({ region_coefficients_revision: 7 }),
    ).not.toBe(6);
    expect(resolveRegionCoefficientsRevision({ revision: 99 } as never)).toBeNull();
  });

  it("keys magnetization assets by the initial-state realization lane", () => {
    expect(
      resolveMagnetizationAssetResourceRevision({
        scene_revision: 9,
        region_initial_state_revision: 12,
        asset: { id: "mag:free" },
      } as never),
    ).toBe("9:12");
  });

  it("includes mesh provenance in shared-domain manifest revision signatures", () => {
    expect(
      resolveMeshSharedDomainManifestRevision({
        revision: 4,
        source_scene_revision: 12,
        geometry_realization_revision: 11,
        validated_for_scene_revision: 14,
      } as never),
    ).toBe("4:12:11:14");
    expect(
      resolveMeshSharedDomainManifestRevision({
        revision: 4,
        source_scene_revision: null,
        geometry_realization_revision: null,
      } as never),
    ).toBe("4:unknown:unknown:unknown");
  });

  it("keeps FDM membership revisions tied to grid and legend identity", () => {
    expect(
      resolveFdmRegionMembershipRevision({
        binary_path: "mesh/fdm_region_membership.v1.bin",
        cell_count: 8,
        cell_m: [1, 1, 1],
        counts: [2, 2, 2],
        domain_generation_id: "generation-1",
        encoding: "u32le",
        freshness: "current",
        grid_fingerprint: "grid-1",
        mesh_revision: 7,
        origin_m: [0, 0, 0],
        region_legend: [],
        region_legend_fingerprint: "legend-1",
        region_membership_revision: 9,
        schema_version: "fdm_region_membership.v1",
      }),
    ).toBe("fdm_region_membership.v1:generation-1:7:9:grid-1:legend-1");
  });

  it("preserves the descriptor 204 response as an explicit pending contract state", () => {
    const result = resolveFdmRegionMembershipDescriptorResult({
      data: { data: null, status: "pending" },
      error: null,
      refetch: () => undefined,
      revision: 11,
      status: "ready",
    });

    expect(result).toMatchObject({
      availability: { reason: "not-materialized", status: "pending" },
      data: null,
      revision: 11,
      status: "ready",
    });
  });

  it("does not expose a previous descriptor while its invalidated revision is loading", () => {
    const current = {
      binary_path: "mesh/fdm.v2.bin",
      cell_count: 1,
      cell_m: [1, 1, 1],
      counts: [1, 1, 1],
      encoding: "FMRM:u32_membership_le",
      freshness: "current",
      grid_fingerprint: "grid-old",
      mesh_revision: 1,
      origin_m: [0, 0, 0],
      region_legend: [],
      region_membership_revision: 1,
      schema_version: "fdm_region_membership.v2",
    } as never;

    expect(
      resolveFdmRegionMembershipDescriptorResult({
        data: { data: current, status: "ready" },
        error: null,
        refetch: () => undefined,
        revision: 2,
        status: "loading",
      }),
    ).toMatchObject({
      availability: { reason: "loading", status: "pending" },
      data: null,
    });
  });

  it("keeps a decoded identity mismatch fail-closed as an explicit incompatible state", () => {
    const result = resolveFdmRegionMembershipBinaryResult(
      {
        data: { reason: "legend-count-mismatch", status: "incompatible" },
        error: null,
        refetch: () => undefined,
        revision: "membership-9",
        status: "ready",
      },
      {
        generationId: "generation-9",
        gridFingerprint: "grid-9",
        legendFingerprint: "legend-9",
        status: "ready",
      },
    );

    expect(result).toMatchObject({
      availability: { reason: "legend-count-mismatch", status: "incompatible" },
      data: null,
      revision: "membership-9",
      status: "ready",
    });
  });

  it("anchors domain presentation revisions to the realized FDM resource", () => {
    const domain: DomainMetaResource = {
      bounds: { min: [0, 0, 0], max: [2, 2, 1] },
      coordinate_system: "cartesian",
      counts: { cells: 4 },
      dimension: 3,
      discretization: "fdm",
      domain_id: "domain:fdm",
      generation_id: "generation-4",
      grid: { origin: [0, 0, 0], shape: [2, 2, 1], spacing: [1, 1, 1] },
      units: { length: "m" },
    };
    const membership = {
      binary_path: "mesh/fdm.v2.bin",
      cell_count: 4,
      cell_m: [1, 1, 1],
      counts: [2, 2, 1],
      domain_generation_id: "generation-4",
      encoding: "u32le",
      freshness: "current",
      grid_fingerprint: "grid-4",
      mesh_revision: 7,
      origin_m: [0, 0, 0],
      region_legend: [],
      region_membership_revision: 9,
      schema_version: "fdm_region_membership.v2",
    } as never;

    expect(resolveDomainPresentationRevision(domain)).toBe("generation-4");
    expect(resolveDomainPresentationRevision(domain, { fdmMembership: membership })).toBe(
      "generation-4:fdm_region_membership.v2:generation-4:7:9:grid-4:unknown",
    );
    expect(
      resolveDomainPresentationRevision(
        { ...domain, discretization: "fem", generation_id: "generation-5" },
        {
          femManifest: {
            revision: 4,
            source_scene_revision: 12,
            geometry_realization_revision: 11,
          } as never,
        },
      ),
    ).toBe("generation-5:4:12:11:unknown");
  });

  it("uses a deterministic batch resource key and revision for mesh region memberships", () => {
    expect(meshRegionMembershipResourceKey("film", "film:core")).toBe(
      `${DATA_MESH_REGION_MEMBERSHIP_PATH}:owner:film:region:film%3Acore`,
    );
    expect(
      resolveMeshRegionMembershipsResourceKey(["film:edge", "film:core", "film:core"]),
    ).toBe(
      `${DATA_MESH_REGION_MEMBERSHIP_PATH}:batch:film%3Acore|film%3Aedge`,
    );
    expect(resolveMeshRegionMembershipsResourceKey([])).toBe(
      `${DATA_MESH_REGION_MEMBERSHIP_PATH}:batch:none`,
    );

    expect(
      resolveMeshRegionMembershipsRevision([
        {
          mesh_id: "mesh:shared-domain",
          mesh_revision: 42,
          owner_object_id: "film",
          region_membership_revision: 8,
          region_id: "film:edge",
          source: "geometry_projection",
        },
        {
          mesh_id: "mesh:shared-domain",
          mesh_revision: 41,
          owner_object_id: "film",
          region_membership_revision: 7,
          region_id: "film:core",
          source: "geometry_projection",
        },
      ] as never),
    ).toBe(
      "mesh:shared-domain:41:7:film:film:core:geometry_projection|mesh:shared-domain:42:8:film:film:edge:geometry_projection",
    );
    expect(
      resolveMeshRegionMembershipListRevision({
        memberships: [
          {
            mesh_id: "mesh:shared-domain",
            mesh_revision: 41,
            owner_object_id: "film",
            region_membership_revision: 7,
            region_id: "film:core",
            source: "geometry_projection",
          },
        ],
        mesh_id: "mesh:shared-domain",
        mesh_revision: 41,
        unresolved_regions: [
          { owner_object_id: "film", region_id: "film:csg" },
        ],
      } as never),
    ).toBe(
      "mesh:shared-domain:41:mesh:shared-domain:41:7:film:film:core:geometry_projection:film\u0000film:csg",
    );

    expect(resolveMeshRegionMembershipRevision({
      mesh_id: "mesh:shared-domain",
      mesh_revision: 41,
      owner_object_id: "film-b",
      region_membership_revision: 7,
      region_id: "shared",
      source: "fem_shared_domain",
    } as never)).toBe(
      "mesh:shared-domain:41:7:film-b:shared:fem_shared_domain",
    );
  });

  it.each([
    [false, false],
    [false, true],
    [true, false],
    [true, true],
  ])(
    "preserves execution intent through unrelated study edits (interactive=%s, wait=%s)",
    async (interactive, wait) => {
      const sceneExecutionIntent = {
        interactive_session_requested: interactive,
        wait_for_solve: wait,
      };
      const stages = [
        { id: "first", kind: "run", ...sceneExecutionIntent, wait_for_solve: !wait },
        { id: "last", kind: "run", ...sceneExecutionIntent, interactive_session_requested: !interactive },
      ];
      const initial: SceneResource = {
        objects: [],
        revision: 4,
        study: {
          ...sceneExecutionIntent,
          requested_backend: "fem",
          exchange_enabled: true,
          stages,
        },
      };
      const request = buildStudyGlobalMergePatch(
        { ...createStudyGlobalDraft(initial), exchangeEnabled: false },
        { baseRevision: 4 },
      );
      expect(request.kind).toBe("merge_patch");
      if (request.kind !== "merge_patch") throw new Error("Expected a merge patch");
      expect(request.base_revision).toBe(4);
      expect(Object.keys(request.merge_patch)).toEqual(["study"]);
      expect(request.merge_patch.study).toMatchObject({ exchange_enabled: false });
      expect(request.merge_patch.study).not.toHaveProperty("interactive_session_requested");
      expect(request.merge_patch.study).not.toHaveProperty("wait_for_solve");
      expect(request.merge_patch.study).not.toHaveProperty("stages");

      // The server owns merge semantics; the client must retain its full response.
      const committed: SceneResource = {
        ...initial,
        revision: 5,
        study: { ...initial.study, exchange_enabled: false },
      };
      const resources = new ResourceInvalidationController(new EventBus<KernelEventMap>());
      const runtimeStore = new ResourceRuntimeStore<SceneResource>();
      const sessionScopeKey = "session=session-a&epoch=2&request_scope_epoch=4";
      const resourceKey = sessionScopeKey + "|" + MODEL_SCENE_PATH;
      const clientScope = "api-client-a";
      const runtimeKey = resourceRuntimeKeyForClientScope(resourceKey, clientScope);
      const unsubscribe = runtimeStore.subscribe(runtimeKey, () => {});
      try {
        runtimeStore.updateData(runtimeKey, initial, 4);
        publishCommittedSceneResource(
          resources, committed, 5, runtimeStore, false, sessionScopeKey, clientScope,
        );
        expect(runtimeStore.getSnapshot(runtimeKey).data).toEqual(committed);
        expect(runtimeStore.getSnapshot(runtimeKey).data?.study).toMatchObject({
          ...sceneExecutionIntent,
          stages,
        });

        const pending = deferred<SceneResource>();
        resources.invalidate(resourceKey, 6);
        const refresh = runtimeStore.ensureLoad({
          externalRevision: 6,
          load: () => pending.promise,
          resourceKey: runtimeKey,
          resolveRevision: resolveSceneResourceRevision,
        });
        expect(runtimeStore.getSnapshot(runtimeKey)).toMatchObject({
          data: committed,
          status: "stale",
        });
        pending.resolve({ ...committed, revision: 6 });
        await refresh;
        expect(runtimeStore.getSnapshot(runtimeKey).data?.study).toEqual(committed.study);
      } finally {
        unsubscribe();
      }
    },
  );

  it("seeds committed SceneDocument data even when the scene revision is unchanged", () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore();

    resources.invalidate(MODEL_SCENE_PATH, 4);
    runtimeStore.updateData(MODEL_SCENE_PATH, { objects: [], revision: 4 }, 4);

    publishCommittedSceneResource(
      resources,
      {
        objects: [{ id: "box-1", name: "Box 1" }],
        revision: 4,
      },
      4,
      runtimeStore,
    );

    expect(resources.getRevision(MODEL_SCENE_PATH)).toBe(4);
    expect(runtimeStore.getSnapshot(MODEL_SCENE_PATH)).toMatchObject({
      data: {
        objects: [{ id: "box-1", name: "Box 1" }],
        revision: 4,
      },
      revision: 4,
      status: "ready",
    });
  });

  it("keeps a ready scene when a new opaque invalidation has not started loading", () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore<SceneResource>();
    const sessionScopeKey = "session=session-a&epoch=2&request_scope_epoch=4";
    const resourceKey = `${sessionScopeKey}|${MODEL_SCENE_PATH}`;
    const clientScope = "api-client-a";
    const runtimeResourceKey = resourceRuntimeKeyForClientScope(resourceKey, clientScope);
    const ready = committedScene(5, "ready-before-new-invalidation");
    const unsubscribe = runtimeStore.subscribe(runtimeResourceKey, () => {});
    resources.invalidate(resourceKey, "opaque-old");
    runtimeStore.updateData(runtimeResourceKey, ready, "opaque-old");
    resources.invalidate(resourceKey, "opaque-new");

    publishCommittedSceneResource(
      resources, committedScene(6, "unsettled-ack"), 6,
      runtimeStore, false, sessionScopeKey, clientScope,
    );

    expect(runtimeStore.getSnapshot(runtimeResourceKey)).toMatchObject({
      data: ready,
      revision: "opaque-old",
      settledExternalRevision: "opaque-old",
      status: "ready",
    });
    expect(resources.getRevision(resourceKey)).toBe("opaque-new");
    unsubscribe();
  });

  it("does not replace a newer ready scene with a late commit ACK", () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore<SceneResource>();
    const sessionScopeKey =
      "session=session-a&epoch=2&request_scope_epoch=4";
    const resourceKey = `${sessionScopeKey}|${MODEL_SCENE_PATH}`;
    const clientScope = "api-client-a";
    const runtimeResourceKey = resourceRuntimeKeyForClientScope(
      resourceKey,
      clientScope,
    );
    const newest = committedScene(12, "newest");
    const unsubscribe = runtimeStore.subscribe(runtimeResourceKey, () => {});

    resources.invalidate(resourceKey, 12);
    runtimeStore.updateData(runtimeResourceKey, newest, 12);
    publishCommittedSceneResource(
      resources,
      committedScene(11, "late-ack"),
      11,
      runtimeStore,
      false,
      sessionScopeKey,
      clientScope,
    );

    expect(runtimeStore.getSnapshot(runtimeResourceKey)).toMatchObject({
      data: newest,
      revision: 12,
      status: "ready",
    });
    unsubscribe();
  });

  it("preserves a newer requested load when an older ACK arrives", async () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore<SceneResource>();
    const sessionScopeKey =
      "session=session-a&epoch=2&request_scope_epoch=4";
    const resourceKey = `${sessionScopeKey}|${MODEL_SCENE_PATH}`;
    const clientScope = "api-client-a";
    const runtimeResourceKey = resourceRuntimeKeyForClientScope(
      resourceKey,
      clientScope,
    );
    const previous = committedScene(11, "previous");
    const newest = committedScene(12, "newest");
    const pending = deferred<SceneResource>();
    const signals: AbortSignal[] = [];
    const unsubscribe = runtimeStore.subscribe(runtimeResourceKey, () => {});

    resources.invalidate(resourceKey, 12);
    runtimeStore.updateData(runtimeResourceKey, previous, 11);
    const newestLoad = runtimeStore.ensureLoad({
      externalRevision: resources.getRevision(resourceKey),
      load: ({ signal }) => {
        signals.push(signal);
        return pending.promise;
      },
      resourceKey: runtimeResourceKey,
      resolveRevision: (scene) => scene.revision ?? null,
    });
    expect(signals).toHaveLength(1);

    publishCommittedSceneResource(
      resources,
      previous,
      11,
      runtimeStore,
      false,
      sessionScopeKey,
      clientScope,
    );
    publishCommittedSceneResource(
      resources,
      previous,
      "opaque-ack",
      runtimeStore,
      false,
      sessionScopeKey,
      clientScope,
    );

    expect(signals[0]?.aborted).toBe(false);
    expect(runtimeStore.getSnapshot(runtimeResourceKey).data).toBe(previous);
    pending.resolve(newest);
    await newestLoad;
    expect(runtimeStore.getSnapshot(runtimeResourceKey)).toMatchObject({
      data: newest,
      revision: 12,
      status: "ready",
    });
    unsubscribe();
  });

  it("preserves retained refreshes when the active request revision is unknown", async () => {
    await assertPendingSceneRefreshSurvivesAck({
      activeRevision: "opaque-refresh",
      clientScope: "api-client-a",
      requestedRevision: null,
      sessionScopeKey: "session=session-a&epoch=2&request_scope_epoch=4",
    });
    await assertPendingSceneRefreshSurvivesAck({
      activeRevision: "opaque-refresh",
      clientScope: "api-client-b",
      requestedRevision: 6,
      sessionScopeKey: "session=session-b&epoch=3&request_scope_epoch=5",
    });
    await assertPendingSceneRefreshSurvivesAck({
      activeRevision: null,
      requestedRevision: 6,
    });
  });

  it("keeps a known scene and pending numeric load when a legacy ACK omits its scene revision", async () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore<SceneResource>();
    const previous = committedScene(5, "previous");
    const newest = committedScene(6, "newest");
    const unknownScene = {
      objects: [{ id: "unknown-revision" } as never],
    } as SceneResource;
    const pending = deferred<SceneResource>();
    const signals: AbortSignal[] = [];
    const unsubscribe = runtimeStore.subscribe(MODEL_SCENE_PATH, () => {});

    resources.invalidate(MODEL_SCENE_PATH, 6);
    runtimeStore.updateData(MODEL_SCENE_PATH, previous, 5);
    const newestLoad = runtimeStore.ensureLoad({
      externalRevision: resources.getRevision(MODEL_SCENE_PATH),
      load: ({ signal }) => {
        signals.push(signal);
        return pending.promise;
      },
      resourceKey: MODEL_SCENE_PATH,
      resolveRevision: (scene) => scene.revision ?? null,
    });
    expect(signals).toHaveLength(1);

    publishCommittedSceneResource(
      resources,
      unknownScene,
      "legacy-opaque",
      runtimeStore,
      false,
    );

    expect(signals[0]?.aborted).toBe(false);
    expect(runtimeStore.getSnapshot(MODEL_SCENE_PATH).data).toBe(previous);
    pending.resolve(newest);
    await newestLoad;
    expect(runtimeStore.getSnapshot(MODEL_SCENE_PATH)).toMatchObject({
      data: newest,
      revision: 6,
      status: "ready",
    });
    unsubscribe();
  });

  it("publishes only to the observed session and client owner", () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore<SceneResource>();
    const sessionAScopeKey =
      "session=session-a&epoch=2&request_scope_epoch=4";
    const sessionBScopeKey =
      "session=session-b&epoch=3&request_scope_epoch=5";
    const sessionAResourceKey = `${sessionAScopeKey}|${MODEL_SCENE_PATH}`;
    const sessionBResourceKey = `${sessionBScopeKey}|${MODEL_SCENE_PATH}`;
    const clientASceneKey = resourceRuntimeKeyForClientScope(
      sessionAResourceKey,
      "api-client-a",
    );
    const otherSessionKey = resourceRuntimeKeyForClientScope(
      sessionBResourceKey,
      "api-client-a",
    );
    const otherClientKey = resourceRuntimeKeyForClientScope(
      sessionAResourceKey,
      "api-client-b",
    );
    const otherSessionScene = committedScene(4, "session-b-old");
    const otherClientScene = committedScene(4, "client-b-old");
    const runtimeEntryCount = runtimeStore.stats().entryCount;
    const unsubscribe = runtimeStore.subscribe(clientASceneKey, () => {});
    runtimeStore.updateData(
      clientASceneKey,
      committedScene(4, "session-a-client-a-old"),
      4,
    );
    runtimeStore.updateData(otherSessionKey, otherSessionScene, 4);
    runtimeStore.updateData(otherClientKey, otherClientScene, 4);
    resources.invalidate(sessionAResourceKey, 5);

    publishCommittedSceneResource(
      resources,
      committedScene(5, "session-a-client-a"),
      5,
      runtimeStore,
      false,
      sessionAScopeKey,
      "api-client-a",
    );

    expect(runtimeStore.getSnapshot(clientASceneKey).data).toMatchObject({
      objects: [{ id: "session-a-client-a" }],
      revision: 5,
    });
    expect(runtimeStore.getSnapshot(otherSessionKey)).toMatchObject({
      data: otherSessionScene,
      revision: 4,
    });
    expect(runtimeStore.getSnapshot(otherClientKey)).toMatchObject({
      data: otherClientScene,
      revision: 4,
    });
    expect(
      runtimeStore.getSnapshot(
        resourceRuntimeKeyForClientScope(MODEL_SCENE_PATH, "api-client-a"),
      ).status,
    ).toBe("loading");
    expect(runtimeStore.stats().entryCount).toBe(runtimeEntryCount + 3);
    unsubscribe();
  });

  it("publishes the material revision with a retained prior-session scene prefix", async () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore<SceneResource>();
    const oldSessionScopeKey =
      "session=session-old&epoch=session-old%401&request_scope_epoch=api%3A1";
    const newSessionScopeKey =
      "session=session-new&epoch=session-new%401&request_scope_epoch=api%3A2";
    const oldSceneResourceKey = `${oldSessionScopeKey}|${MODEL_SCENE_PATH}`;
    const newSceneResourceKey = `${newSessionScopeKey}|${MODEL_SCENE_PATH}`;
    const clientScope = "scene-cache-client";
    const runtimeResourceKey = resourceRuntimeKeyForClientScope(
      newSceneResourceKey,
      clientScope,
    );
    const unsubscribe = runtimeStore.subscribe(runtimeResourceKey, () => {});

    resources.invalidate(oldSceneResourceKey, 10);
    resources.invalidatePrefix(MODEL_SCENE_PATH, 10);
    resources.invalidatePrefix(SESSION_CURRENT_PATH, "session:session-new");

    const geometryScene = committedScene(1, "replacement-session-geometry");
    const initialLoad = runtimeStore.ensureLoad({
      externalRevision: resources.getRevision(newSceneResourceKey),
      load: async () => geometryScene,
      resourceKey: runtimeResourceKey,
      resolveRevision: resolveSceneResourceRevision,
    });
    await initialLoad;
    expect(runtimeStore.getSnapshot(runtimeResourceKey).data?.revision).toBe(1);

    publishCommittedSceneResource(
      resources,
      geometryScene,
      1,
      runtimeStore,
      true,
      newSessionScopeKey,
      clientScope,
    );
    expect(runtimeStore.getSnapshot(runtimeResourceKey).data?.revision).toBe(1);

    const materialScene = committedScene(2, "replacement-session-material");
    publishCommittedSceneResource(
      resources,
      materialScene,
      2,
      runtimeStore,
      true,
      newSessionScopeKey,
      clientScope,
    );

    expect(runtimeStore.getSnapshot(runtimeResourceKey)).toMatchObject({
      data: materialScene,
      revision: 2,
      settledExternalRevision: 2,
      status: "ready",
    });
    expect(resources.getRevision(newSceneResourceKey)).toBe(2);
    unsubscribe();
  });

  it("rejects incoherent numeric ACKs without suppressing finite invalidations", async () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore<SceneResource>();
    const sessionScopeKey =
      "session=session-a&epoch=2&request_scope_epoch=4";
    const resourceKey = `${sessionScopeKey}|${MODEL_SCENE_PATH}`;
    const clientScope = "api-client-a";
    const runtimeResourceKey = resourceRuntimeKeyForClientScope(
      resourceKey,
      clientScope,
    );
    const unsubscribe = runtimeStore.subscribe(runtimeResourceKey, () => {});
    const initialSnapshot = runtimeStore.getSnapshot(runtimeResourceKey);

    for (const sceneRevision of [-1, 5.5, Number.NaN]) {
      publishCommittedSceneResource(
        resources,
        committedScene(sceneRevision, `invalid-scene-revision-${sceneRevision}`),
        5,
        runtimeStore,
        true,
        sessionScopeKey,
        clientScope,
      );
      expect(runtimeStore.getSnapshot(runtimeResourceKey)).toBe(initialSnapshot);
    }

    publishCommittedSceneResource(
      resources,
      committedScene(4, "mismatched"),
      5,
      runtimeStore,
      true,
      sessionScopeKey,
      clientScope,
    );
    expect(runtimeStore.getSnapshot(runtimeResourceKey)).toBe(initialSnapshot);
    expect(resources.getRevision(resourceKey)).toBe(5);

    const authoritative = committedScene(5, "authoritative-refresh");
    let fetchCount = 0;
    await runtimeStore.ensureLoad({
      externalRevision: resources.getRevision(resourceKey),
      load: async () => {
        fetchCount += 1;
        return authoritative;
      },
      resourceKey: runtimeResourceKey,
      resolveRevision: (scene) => scene.revision ?? null,
    });
    expect(fetchCount).toBe(1);
    const authoritativeSnapshot = runtimeStore.getSnapshot(runtimeResourceKey);

    publishCommittedSceneResource(
      resources,
      committedScene(5, "non-finite"),
      Number.NaN,
      runtimeStore,
      true,
      sessionScopeKey,
      clientScope,
    );
    publishCommittedSceneResource(
      resources,
      committedScene(-1, "negative-unsigned-revision"),
      -1,
      runtimeStore,
      true,
      sessionScopeKey,
      clientScope,
    );
    publishCommittedSceneResource(
      resources,
      committedScene(5.5, "fractional-revision"),
      5.5,
      runtimeStore,
      true,
      sessionScopeKey,
      clientScope,
    );

    const unsafeRevision = Number.MAX_SAFE_INTEGER + 1;
    publishCommittedSceneResource(
      resources,
      committedScene(unsafeRevision, "unsafe-integer"),
      unsafeRevision,
      runtimeStore,
      true,
      sessionScopeKey,
      clientScope,
    );
    expect(runtimeStore.getSnapshot(runtimeResourceKey)).toBe(authoritativeSnapshot);
    expect(resources.getRevision(resourceKey)).toBe(unsafeRevision);

    const opaqueScene = {
      objects: [{ id: "opaque-revision" } as never],
    } as SceneResource;
    const previousOpaqueScene = {
      objects: [{ id: "previous-opaque-revision" } as never],
    } as SceneResource;
    runtimeStore.updateData(
      MODEL_SCENE_PATH,
      previousOpaqueScene,
      "generation:previous",
    );
    expect(runtimeStore.getSnapshot(MODEL_SCENE_PATH)).toMatchObject({
      data: previousOpaqueScene,
      revision: "generation:previous",
      status: "ready",
    });
    publishCommittedSceneResource(
      resources,
      opaqueScene,
      "generation:opaque",
      runtimeStore,
      false,
    );
    expect(runtimeStore.getSnapshot(MODEL_SCENE_PATH)).toMatchObject({
      data: opaqueScene,
      revision: "generation:opaque",
      status: "ready",
    });
    unsubscribe();
  });

  it("uses SceneResource data revisions to fence opaque commit tokens", () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore<SceneResource>();
    const sessionScopeKey =
      "session=session-a&epoch=2&request_scope_epoch=4";
    const resourceKey = `${sessionScopeKey}|${MODEL_SCENE_PATH}`;
    const clientScope = "api-client-a";
    const runtimeResourceKey = resourceRuntimeKeyForClientScope(
      resourceKey,
      clientScope,
    );
    const current = committedScene(6, "current");
    const unsubscribe = runtimeStore.subscribe(runtimeResourceKey, () => {});

    resources.invalidate(resourceKey, "current-token");
    runtimeStore.updateData(runtimeResourceKey, current, "current-token");
    publishCommittedSceneResource(
      resources,
      committedScene(4, "older-opaque-ack"),
      "older-token",
      runtimeStore,
      false,
      sessionScopeKey,
      clientScope,
    );

    expect(runtimeStore.getSnapshot(runtimeResourceKey)).toMatchObject({
      data: current,
      revision: "current-token",
      status: "ready",
    });
    unsubscribe();
  });

  it("does not replace cached scene data whose revision is unknown", () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore<SceneResource>();
    const cachedWithoutRevision = {
      objects: [{ id: "legacy-scene" } as never],
    } as SceneResource;
    const unsubscribe = runtimeStore.subscribe(MODEL_SCENE_PATH, () => {});

    runtimeStore.updateData(
      MODEL_SCENE_PATH,
      cachedWithoutRevision,
      "legacy-token",
    );
    resources.invalidate(MODEL_SCENE_PATH, 5);
    const cachedSnapshot = runtimeStore.getSnapshot(MODEL_SCENE_PATH);

    publishCommittedSceneResource(
      resources,
      committedScene(6, "numeric-ack"),
      6,
      runtimeStore,
      false,
    );

    expect(runtimeStore.getSnapshot(MODEL_SCENE_PATH)).toBe(cachedSnapshot);
    unsubscribe();
  });

  for (const paused of [false, true]) {
    it(`preserves an unscoped unknown-revision ${paused ? "paused" : "active"} load`, async () => {
      const resources = new ResourceInvalidationController(new EventBus<KernelEventMap>());
      const runtimeStore = new ResourceRuntimeStore<SceneResource>();
      const pending = deferred<SceneResource>();
      const signals: AbortSignal[] = [];
      const releasePause = paused
        ? runtimeStore.beginPauseMatching((key) => key === MODEL_SCENE_PATH)
        : () => {};
      const request = {
        externalRevision: null,
        load: ({ signal }: { signal: AbortSignal }) => {
          signals.push(signal);
          return pending.promise;
        },
        resourceKey: MODEL_SCENE_PATH,
        resolveRevision: (scene: SceneResource) => scene.revision ?? null,
      };
      const load = runtimeStore.ensureLoad(request);
      expect(runtimeStore.hasPendingLoad(MODEL_SCENE_PATH)).toBe(true);
      const before = runtimeStore.getSnapshot(MODEL_SCENE_PATH);
      publishCommittedSceneResource(
        resources, committedScene(5, "ack"), 5, runtimeStore, false,
      );
      expect(runtimeStore.getSnapshot(MODEL_SCENE_PATH)).toBe(before);
      expect(runtimeStore.hasPendingLoad(MODEL_SCENE_PATH)).toBe(true);
      expect(signals).toHaveLength(paused ? 0 : 1);
      releasePause();
      expect(signals).toHaveLength(1);
      expect(signals[0].aborted).toBe(false);
      // Capture the actual resumed promise before resolving its payload. A
      // ready snapshot can precede the in-flight promise's finally cleanup.
      const settledLoad = paused ? runtimeStore.ensureLoad(request) : load;
      pending.resolve(committedScene(6, "loaded"));
      await settledLoad;
      expect(runtimeStore.getSnapshot(MODEL_SCENE_PATH)).toMatchObject({
        data: committedScene(6, "loaded"), revision: 6, status: "ready",
      });
      expect(runtimeStore.hasPendingLoad(MODEL_SCENE_PATH)).toBe(false);
    });
  }

  it("does not seed unrelated session scene caches when the owner is unknown", () => {
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const runtimeStore = new ResourceRuntimeStore();
    const sessionAKey = `session=session-a&epoch=1|${MODEL_SCENE_PATH}`;
    const sessionBKey = `session=session-b&epoch=2|${MODEL_SCENE_PATH}`;
    const sessionAScene = { objects: [{ id: "a-old" }], revision: 4 };
    const sessionBScene = { objects: [{ id: "b-old" }], revision: 4 };
    runtimeStore.updateData(sessionAKey, sessionAScene, 4);
    runtimeStore.updateData(sessionBKey, sessionBScene, 4);

    const invalidations: string[] = [];
    const unsubscribeA = resources.subscribe(sessionAKey, () => {
      invalidations.push("a");
    });
    const unsubscribeB = resources.subscribe(sessionBKey, () => {
      invalidations.push("b");
    });

    publishCommittedSceneResource(
      resources,
      { objects: [{ id: "canonical" }], revision: 5 },
      5,
      runtimeStore,
    );

    expect(runtimeStore.getSnapshot(MODEL_SCENE_PATH)).toMatchObject({
      data: { objects: [{ id: "canonical" }], revision: 5 },
      revision: 5,
    });
    expect(runtimeStore.getSnapshot(sessionAKey)).toMatchObject({
      data: sessionAScene,
      revision: 4,
    });
    expect(runtimeStore.getSnapshot(sessionBKey)).toMatchObject({
      data: sessionBScene,
      revision: 4,
    });
    expect(invalidations).toEqual(["a", "b"]);
    expect(resources.getRevision(sessionAKey)).toBe(5);
    expect(resources.getRevision(sessionBKey)).toBe(5);

    publishCommittedSceneResource(
      resources,
      { objects: [{ id: "canonical-without-invalidation" }], revision: 6 },
      6,
      runtimeStore,
      false,
    );
    expect(invalidations).toEqual(["a", "b"]);
    expect(runtimeStore.getSnapshot(sessionAKey)).toMatchObject({
      data: sessionAScene,
      revision: 4,
    });

    publishCommittedSceneResource(
      resources,
      { objects: [{ id: "a-new" }], revision: 7 },
      7,
      runtimeStore,
      true,
      "session=session-a&epoch=1",
    );
    expect(runtimeStore.getSnapshot(sessionAKey)).toMatchObject({
      data: { objects: [{ id: "a-new" }], revision: 7 },
      revision: 7,
    });
    expect(runtimeStore.getSnapshot(sessionBKey)).toMatchObject({
      data: sessionBScene,
      revision: 4,
    });
    expect(invalidations).toEqual(["a", "b", "a"]);

    unsubscribeA();
    unsubscribeB();
  });
});
