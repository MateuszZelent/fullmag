import { describe, expect, it, vi } from "vitest";

import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import {
  canonicalFieldVectorQuery,
  serializeCanonicalFieldVectorResourceKey,
} from "../api/fieldQueryIdentity";
import {
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DIAGNOSTICS_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_DIAGNOSTICS_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH,
} from "../api/apiPaths";
import { frequencyDomainModeFieldMetaResourceKey } from "../resources/frequencyDomainResourceKeys";
import {
  ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH,
  DATA_ANTENNA_FIELD_SOLUTION_PATH,
  DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PATH,
  DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PAYLOAD_PATH,
  DATA_ANTENNA_STAGE_OUTPUT_CATALOG_PATH,
  DATA_ANTENNA_SOURCE_SPECTRUM_PATH,
  DATA_ARTIFACTS_PATH,
  DATA_DOMAIN_TOPOLOGY_PATH,
  SESSIONS_PATH,
  DATA_FIELD_AVAILABILITY_PATH,
  DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH,
  DATA_FDM_REGION_MEMBERSHIPS_PATH,
  DATA_FIELDS_PATH,
  DATA_QUANTITIES_PATH,
  DATA_FIELD_META_PATH,
  DATA_FIELD_VECTOR_PATH,
  DATA_MESH_REGION_MEMBERSHIP_PATH,
  DATA_MESH_REGION_MEMBERSHIPS_PATH,
  DATA_PLANAR_FIELD_META_PATH,
  DATA_SCALARS_PATH,
  DATA_TABLE_ROWS_PATH,
  DIAGNOSTICS_CPU_PATH,
  DIAGNOSTICS_GPU_PATH,
  ANALYSIS_HYSTERESIS_BRANCHES_PATH,
  ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH,
  ANALYSIS_HYSTERESIS_BOOKMARKS_PATH,
  ANALYSIS_HYSTERESIS_FAMILY_PATH,
  ANALYSIS_HYSTERESIS_FAMILY_VARIANT_POINTS_PATH,
  ANALYSIS_HYSTERESIS_METRICS_PATH,
  ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH,
  ANALYSIS_HYSTERESIS_POINT_PATH,
  ANALYSIS_HYSTERESIS_POINTS_PATH,
  ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH,
  ANALYSIS_HYSTERESIS_SATURATION_PATH,
  ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH,
  ANALYSIS_HYSTERESIS_SETTLE_TRACE_PATH,
  MESHING_BUILDS_CURRENT_PATH,
  MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
  MESHING_SEMANTICS_PATH,
  MESHING_OBJECT_QUALITY_PATH,
  MESHING_OBJECT_REPORT_PATH,
  MESHING_OBJECT_SIZE_FIELD_PATH,
  MESHING_OBJECT_TOPOLOGY_PATH,
  MESHING_PERIODIC_PAIRS_PATH,
  MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH,
  MESHING_SHARED_DOMAIN_QUALITY_PATH,
  MESHING_SHARED_DOMAIN_REALIZED_SIZE_FIELDS_PATH,
  MESHING_SHARED_DOMAIN_REPORT_PATH,
  MESHING_UNIVERSE_QUALITY_PATH,
  MESHING_UNIVERSE_REPORT_PATH,
  MESHING_SUMMARY_PATH,
  MODEL_MATERIAL_FIELDS_PATH,
  MODEL_READINESS_PATH,
  MODEL_REALIZED_REGIONS_PATH,
  MODEL_REGION_DIAGNOSTICS_PATH,
  MODEL_REGIONS_PATH,
  MODEL_SCENE_PATH,
  SESSION_CURRENT_PATH,
  SESSION_TEXTURES_STATUS_PATH,
  SIMULATION_COMMANDS_PATH,
  SIMULATION_OBJECT_METRICS_PATH,
  SIMULATION_PREPARATION_PATH,
  SIMULATION_SOLVER_ENERGIES_CURRENT_PATH,
  SIMULATION_SOLVER_ENERGIES_HISTORY_PATH,
  SIMULATION_RUN_CURRENT_PATH,
  SIMULATION_SOLVER_STATUS_PATH,
  SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH,
  SIMULATION_STAGE_HYSTERESIS_ORIENTATION_PATH,
  SIMULATION_STAGE_HYSTERESIS_PLAN_PATH,
  SIMULATION_STAGE_HYSTERESIS_PROGRESS_PATH,
  SIMULATION_STAGE_HYSTERESIS_PROTOCOL_PATH,
  SIMULATION_STAGE_HYSTERESIS_SATURATION_PATH,
  SIMULATION_STAGE_HYSTERESIS_SETTLE_PIPELINE_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
  SESSION_STATUS_PATH,
  VISUALIZATION_CLIENT_ACKS_PATH,
  VISUALIZATION_STATE_PATH,
} from "../api/apiPaths";
import { ResourceInvalidationController } from "../resources/ResourceInvalidationController";
import { resolveFdmRegionMembershipBinaryResourceKey } from "../resources/geometryLifecycleResources";
import { PHYSICS_GRAPH_RESOURCE_KEY } from "../resources/physicsGraphResources";
import { sessionScopedResourceKey } from "../resources/sessionResourceIdentity";

import { RealtimeInvalidationBridge } from "./RealtimeInvalidationBridge";

function dependentRevision(resourceKey: string, revision: string | number): string {
  return `dependent:${resourceKey}:${revision}`;
}

describe("RealtimeInvalidationBridge", () => {
  it("forces HTTP session resources to refetch after a socket reconnect", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    bridge.handleReconnect();

    expect(resources.getRevision("session:status")).toEqual(
      expect.stringMatching(/^realtime:reconnect:/),
    );
    expect(resources.getRevision(SESSION_STATUS_PATH)).toEqual(
      expect.stringMatching(/^realtime:reconnect:/),
    );
  });

  it("reconciles active-run resources through the session prefix after reconnect", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const activeRunResources = [
      SIMULATION_RUN_CURRENT_PATH,
      SIMULATION_STAGES_EXECUTION_PATH,
      SIMULATION_SOLVER_STATUS_PATH,
      SIMULATION_COMMANDS_PATH,
    ];
    const listeners = activeRunResources.map(() => vi.fn());

    activeRunResources.forEach((resourceKey, index) => {
      resources.subscribe(resourceKey, listeners[index]!);
    });

    bridge.handleReconnect();

    const revisions = activeRunResources.map((resourceKey) =>
      resources.getRevision(resourceKey),
    );
    expect(revisions).toHaveLength(activeRunResources.length);
    expect(revisions.every((revision) =>
      typeof revision === "string" && revision.startsWith("realtime:reconnect:"),
    )).toBe(true);
    listeners.forEach((listener) => {
      expect(listener).toHaveBeenCalledTimes(1);
      expect(listener.mock.calls[0]?.[0]).toEqual(revisions[0]);
    });
    expect(resources.getRevision(SESSION_CURRENT_PATH)).toBeNull();
  });

  it("replays live texture notices only for the owning session without refreshing old frames", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const key = (session: string) => "session=" + session + "&epoch=e1&request_scope_epoch=i%3A1|" +
      SESSION_TEXTURES_STATUS_PATH;
    const owner = vi.fn();
    const other = vi.fn();
    const historical = vi.fn();
    resources.subscribe(key("owner"), owner);
    resources.subscribe(key("other"), other);
    resources.subscribe(key("owner") + "/a/frames/a-f000003", historical);
    const send = (revision: number) => bridge.handleEvent({
      session_id: "owner", run_id: "finished", type: "resource.batch_changed",
      payload: { changes: [{ resource: "live_textures", resource_id: "collection",
        recommended_fetch: SESSION_TEXTURES_STATUS_PATH, revision, broad: false }] },
    });
    expect(send(7)).toBe(true);
    send(6);
    send(7);
    expect(owner).toHaveBeenCalledExactlyOnceWith(7);
    expect(other).not.toHaveBeenCalled();
    expect(historical).not.toHaveBeenCalled();
    expect(resources.getRevision(SESSION_TEXTURES_STATUS_PATH)).toBe(7);
    expect(resources.getRevision(key("owner").replace("e1", "e2"))).toBe(7);
    expect(resources.getRevision(key("other"))).toBeNull();
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBeNull();
  });

  it("invalidates CPU and GPU diagnostic resources exactly", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const invalidatePrefix = vi.spyOn(resources, "invalidatePrefix");
    const bridge = new RealtimeInvalidationBridge(resources);

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: DIAGNOSTICS_CPU_PATH,
            resource: "diagnostics",
            resource_id: "cpu",
            revision: 42,
          },
          {
            recommended_fetch: DIAGNOSTICS_GPU_PATH,
            resource: "diagnostics",
            resource_id: "gpu",
            revision: 42,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(DIAGNOSTICS_CPU_PATH)).toBe(42);
    expect(resources.getRevision(DIAGNOSTICS_GPU_PATH)).toBe(42);
    expect(invalidatePrefix).not.toHaveBeenCalledWith(
      DIAGNOSTICS_CPU_PATH,
      42,
    );
    expect(invalidatePrefix).not.toHaveBeenCalledWith(
      DIAGNOSTICS_GPU_PATH,
      42,
    );
  });

  it.each([
    [
      "field sweep",
      ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH,
    ],
    ["eigen branches", ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH],
    ["eigen dispersion", ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH],
    ["eigen diagnostics", ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DIAGNOSTICS_V2_PATH],
    [
      "response magnetic sweep",
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
    ],
    ["response progress", ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH],
    [
      "response cancellation",
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH,
    ],
    [
      "response diagnostics",
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_DIAGNOSTICS_V1_PATH,
    ],
    [
      "response frequency point",
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH.replace(
        "{frequency_index}",
        "7",
      ),
    ],
    [
      "response field metadata",
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH.replace(
        "{frequency_index}",
        "8",
      ),
    ],
    ["FMR peaks", ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH],
    [
      "FMR resonance fits",
      ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH,
    ],
    ["FMR Kittel fit", ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH],
    [
      "mode metadata",
      frequencyDomainModeFieldMetaResourceKey(3, 7),
    ],
  ])(
    "invalidates only the named frequency-domain %s resource by content digest",
    (_label, resourceKey) => {
      const bus = new EventBus<KernelEventMap>();
      const resources = new ResourceInvalidationController(bus);
      const bridge = new RealtimeInvalidationBridge(resources);
      const siblingKeys = [
        ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DIAGNOSTICS_V2_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_DIAGNOSTICS_V1_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH.replace(
          "{frequency_index}",
          "7",
        ),
        ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH.replace(
          "{frequency_index}",
          "8",
        ),
        ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH,
        ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH,
        frequencyDomainModeFieldMetaResourceKey(3, 7),
      ];
      for (const key of siblingKeys) resources.subscribe(key, () => {});

      const digest = "sha256:frequency-domain-test";
      expect(
        bridge.handleEvent({
          payload: {
            changes: [
              {
                content_digest: digest,
                resource_key: resourceKey,
              },
            ],
          },
          type: "resource.batch_changed",
        }),
      ).toBe(true);

      expect(resources.getRevision(resourceKey)).toBe(digest);
      for (const siblingKey of siblingKeys) {
        if (siblingKey !== resourceKey) {
          expect(resources.getRevision(siblingKey)).toBeNull();
        }
      }
    },
  );

  it("normalizes a direct artifact update to the canonical FMR resource key", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const digest = "sha256:fmr-peaks-update";

    expect(
      bridge.handleEvent({
        artifact_path: "fmr/peaks.v1.json",
        content_digest: digest,
        type: "resource.updated",
      }),
    ).toBe(true);

    expect(resources.getRevision(ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH)).toBe(
      digest,
    );
  });

  it("invalidates only antenna result resources when the artifact catalog changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const fieldSolutionKey = DATA_ANTENNA_FIELD_SOLUTION_PATH.replace(
      "{solution_id}",
      "solution-1",
    );
    const sourceSpectrumKey = DATA_ANTENNA_SOURCE_SPECTRUM_PATH.replace(
      "{output_id}",
      "spectrum-1",
    );
    const stageOutputCatalogKey = DATA_ANTENNA_STAGE_OUTPUT_CATALOG_PATH.replace(
      "{stage_id}",
      "solve-1",
    );
    const inspectionKey = "session=session-1&epoch=epoch-1&request_scope_epoch=instance-1%3A7|" +
      DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PATH.replace("{stage_id}", "solve-1");
    const inspectionPayloadKey = inspectionKey + "/payloads/magnetic_field?content_digest=sha256%3Aselected#4:record@bytes=0-23";
    resources.subscribe(fieldSolutionKey, () => {});
    resources.subscribe(stageOutputCatalogKey, () => {});
    resources.subscribe(sourceSpectrumKey, () => {});
    resources.subscribe(inspectionKey, () => {});
    resources.subscribe(inspectionPayloadKey, () => {});
    resources.subscribe(DATA_ARTIFACTS_PATH, () => {});
    resources.subscribe(DATA_DOMAIN_TOPOLOGY_PATH, () => {});

    expect(
      bridge.handleEvent({
        payload: {
          changes: [
            {
              recommended_fetch: DATA_ARTIFACTS_PATH,
              resource: "artifacts",
              revision: 17,
            },
          ],
        },
        type: "resource.batch_changed",
      }),
    ).toBe(true);

    expect(resources.getRevision(fieldSolutionKey)).toBe(17);
    expect(resources.getRevision(stageOutputCatalogKey)).toBe(17);
    expect(resources.getRevision(sourceSpectrumKey)).toBe(17);
    expect(resources.getRevision(inspectionKey)).toBe(17);
    expect(resources.getRevision(inspectionPayloadKey)).toBe(17);
    expect(resources.getRevision(DATA_ARTIFACTS_PATH)).toBe(17);
    expect(resources.getRevision(DATA_DOMAIN_TOPOLOGY_PATH)).toBeNull();
  });

  it("invalidates scoped antenna catalogs and inspection payloads when stage execution changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const scope = "session=session-1&epoch=epoch-1&request_scope_epoch=instance-1%3A7|";
    const keys = [
      DATA_ANTENNA_STAGE_OUTPUT_CATALOG_PATH.replace("{stage_id}", "solve-1"),
      DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PATH.replace("{stage_id}", "solve-1"),
      DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PAYLOAD_PATH.replace("{stage_id}", "solve-1")
        .replace("{payload_kind}", "magnetic_field") + "?content_digest=sha256%3Aselected#4:record",
    ].map((key) => scope + key);
    keys.forEach((key) => resources.subscribe(key, () => {}));
    resources.subscribe(DATA_DOMAIN_TOPOLOGY_PATH, () => {});
    bridge.handleEvent({
      payload: { changes: [{ recommended_fetch: SIMULATION_STAGES_EXECUTION_PATH, resource: "stages", revision: 44 }] },
      type: "resource.batch_changed",
    });
    keys.forEach((key) => expect(resources.getRevision(key)).toBe(dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44)));
    expect(resources.getRevision(DATA_DOMAIN_TOPOLOGY_PATH)).toBeNull();
  });

  it.each([
    [
      "eigen branches",
      "eigen/branches.v2.json",
      ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH,
    ],
    [
      "eigen diagnostics",
      "eigen/diagnostics.v2.json",
      ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DIAGNOSTICS_V2_PATH,
    ],
    [
      "response sweep",
      "response/magnetic_response_sweep.v2.json",
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
    ],
    [
      "response frequency point",
      "response/frequency_points/frequency_0007.json",
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH.replace(
        "{frequency_index}",
        "7",
      ),
    ],
    [
      "response field metadata",
      "response/field_payloads/frequency_0008/vector.bin",
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH.replace(
        "{frequency_index}",
        "8",
      ),
    ],
  ])(
    "normalizes a direct %s artifact update to the resource hook key",
    (_label, artifactPath, resourceKey) => {
      const bus = new EventBus<KernelEventMap>();
      const resources = new ResourceInvalidationController(bus);
      const bridge = new RealtimeInvalidationBridge(resources);
      const digest = `sha256:${_label}`;

      expect(
        bridge.handleEvent({
          artifact_path: artifactPath,
          content_digest: digest,
          type: "resource.updated",
        }),
      ).toBe(true);

      expect(resources.getRevision(resourceKey)).toBe(digest);
    },
  );

  it("refreshes Compute on a solver transition without a queued command", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    expect(
      bridge.handleEvent({
        type: "resource.batch_changed",
        payload: {
          changes: [
            {
              resource: "simulation",
              resource_id: "solver-status",
              recommended_fetch: SIMULATION_SOLVER_STATUS_PATH,
              revision: 20,
            },
          ],
        },
      }),
    ).toBe(true);
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(20);
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe(
      dependentRevision(SIMULATION_SOLVER_STATUS_PATH, 20),
    );
    expect(resources.getRevision("session:status")).toBe(
      dependentRevision(SIMULATION_SOLVER_STATUS_PATH, 20),
    );
  });

  it("invalidates preparation from the exact backend revision-only change", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const change = {
      recommended_fetch: SIMULATION_PREPARATION_PATH,
      resource: "simulation",
      resource_id: "preparation",
      revision: 8,
    } as const;

    expect(Object.keys(change).sort()).toEqual([
      "recommended_fetch",
      "resource",
      "resource_id",
      "revision",
    ]);

    const handled = bridge.handleEvent({
      payload: { changes: [change] },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(SIMULATION_PREPARATION_PATH)).toBe(8);
  });

  it("maps backend resource batch events to resource invalidation", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: SIMULATION_COMMANDS_PATH,
            resource: "commands",
            revision: 5,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision("session:status")).toBe(
      dependentRevision(SIMULATION_COMMANDS_PATH, 5),
    );
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe(5);
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      dependentRevision(SIMULATION_COMMANDS_PATH, 5),
    );
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(
      dependentRevision(SIMULATION_COMMANDS_PATH, 5),
    );
  });

  it("invalidates subscribed planar resources without a heavy recommended fetch", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const mKey = DATA_PLANAR_FIELD_META_PATH.replace("{quantity_id}", "m")
      .replace("{monitor_id}", "monitor-1");
    const hKey = DATA_PLANAR_FIELD_META_PATH.replace("{quantity_id}", "H_eff")
      .replace("{monitor_id}", "monitor-1");
    resources.subscribe(mKey, () => {});
    resources.subscribe(hKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            broad: true,
            domain_generation_id: "17",
            quantity_ids: ["m"],
            resource: "planar_fields",
            resource_id: "field",
            revision: 23,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(mKey)).toBe("generation:17:revision:23");
    expect(resources.getRevision(hKey)).toBeNull();
    expect(resources.getRevision("session:status")).toBeNull();
  });

  it("keeps planar field buffers valid for visualization-only profile changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const planarKey = DATA_PLANAR_FIELD_META_PATH.replace("{quantity_id}", "m")
      .replace("{monitor_id}", "monitor-1");
    resources.subscribe(planarKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: VISUALIZATION_STATE_PATH,
            resource: "visualization",
            revision: 24,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(VISUALIZATION_STATE_PATH)).toBe(24);
    expect(resources.getRevision(planarKey)).toBeNull();
    expect(resources.getRevision("session:status")).toBeNull();
  });

  it("refreshes runtime lifecycle resources when command queue changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: SIMULATION_COMMANDS_PATH,
            resource: "commands",
            revision: 8,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe(8);
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      dependentRevision(SIMULATION_COMMANDS_PATH, 8),
    );
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(
      dependentRevision(SIMULATION_COMMANDS_PATH, 8),
    );
    expect(resources.getRevision("session:status")).toBe(
      dependentRevision(SIMULATION_COMMANDS_PATH, 8),
    );
  });

  it("refreshes scene-derived region resources when scene document changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: MODEL_SCENE_PATH,
            resource: "scene_document",
            revision: 12,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(MODEL_SCENE_PATH)).toBe(12);
    expect(resources.getRevision(PHYSICS_GRAPH_RESOURCE_KEY)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MODEL_REGIONS_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MODEL_REALIZED_REGIONS_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MODEL_REGION_DIAGNOSTICS_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MODEL_MATERIAL_FIELDS_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MODEL_READINESS_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MESHING_SHARED_DOMAIN_MANIFEST_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MESHING_SHARED_DOMAIN_QUALITY_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MESHING_SHARED_DOMAIN_REPORT_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MESHING_SUMMARY_PATH)).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision("session:status")).toBe(
      dependentRevision(MODEL_SCENE_PATH, 12),
    );
    expect(resources.getRevision(MESHING_BUILDS_CURRENT_PATH)).toBeNull();
    expect(
      resources.getRevision(MESHING_BUILDS_LATEST_SUCCESSFUL_PATH),
    ).toBeNull();
    expect(resources.getRevision(DATA_DOMAIN_TOPOLOGY_PATH)).toBeNull();
  });

  it("refreshes scene-derived hysteresis stage resources when scene document changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const stageId = "hysteresis-1";
    const stageKeys = [
      SIMULATION_STAGE_HYSTERESIS_PLAN_PATH,
      SIMULATION_STAGE_HYSTERESIS_PROTOCOL_PATH,
      SIMULATION_STAGE_HYSTERESIS_SATURATION_PATH,
      SIMULATION_STAGE_HYSTERESIS_ORIENTATION_PATH,
      SIMULATION_STAGE_HYSTERESIS_SETTLE_PIPELINE_PATH,
      SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH,
    ].map((path) => path.replace("{stage_id}", stageId));

    for (const key of stageKeys) {
      resources.subscribe(key, () => {});
    }

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: MODEL_SCENE_PATH,
            resource: "scene_document",
            revision: 13,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    for (const key of stageKeys) {
      expect(resources.getRevision(key)).toBe(
        dependentRevision(MODEL_SCENE_PATH, 13),
      );
    }
    expect(
      resources.getRevision(
        SIMULATION_STAGE_HYSTERESIS_PROGRESS_PATH.replace(
          "{stage_id}",
          stageId,
        ),
      ),
    ).toBeNull();
  });

  it("uses dependency revisions that cannot be dropped by older numeric resource namespaces", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    resources.invalidate(SIMULATION_SOLVER_STATUS_PATH, 26);
    resources.invalidate(SIMULATION_STAGES_EXECUTION_PATH, 26);

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: SIMULATION_COMMANDS_PATH,
            resource: "commands",
            revision: 4,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe(4);
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).not.toBe(26);
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).not.toBe(26);
  });

  it("invalidates session-scoped resources when realtime switches sessions", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const invalidated: Array<{ resourceKey: string; revision: string | number }> = [];

    resources.subscribe(SIMULATION_COMMANDS_PATH, () => {});
    resources.subscribe(SIMULATION_SOLVER_STATUS_PATH, () => {});
    resources.subscribe(SIMULATION_STAGES_EXECUTION_PATH, () => {});
    bus.on("resource:invalidated", (event) => invalidated.push(event));

    expect(
      bridge.handleEvent({
        payload: { resource_revisions: {} },
        seq: 1,
        session_id: "session-old",
        type: "hello",
      }),
    ).toBe(true);
    resources.invalidate(SIMULATION_SOLVER_STATUS_PATH, 99);

    expect(
      bridge.handleEvent({
        payload: { resource_revisions: {} },
        seq: 2,
        session_id: "session-new",
        type: "hello",
      }),
    ).toBe(true);

    expect(resources.getRevision("session:status")).toBe("session:session-new:2");
    expect(resources.getRevision(SESSIONS_PATH)).toBe("session:session-new:2");
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe(
      "session:session-new:2",
    );
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      "session:session-new:2",
    );
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(
      "session:session-new:2",
    );
    expect(invalidated).toEqual(
      expect.arrayContaining([
        { resourceKey: "session:status", revision: "session:session-new:2" },
        {
          resourceKey: SIMULATION_SOLVER_STATUS_PATH,
          revision: "session:session-new:2",
        },
      ]),
    );
  });

  it("invalidates session-scoped runtime resources when realtime switches runs", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    resources.subscribe(SIMULATION_RUN_CURRENT_PATH, () => {});
    resources.subscribe(SIMULATION_SOLVER_STATUS_PATH, () => {});
    resources.subscribe(SIMULATION_STAGES_EXECUTION_PATH, () => {});

    expect(
      bridge.handleEvent({
        payload: { resource_revisions: {} },
        run_id: "run-old",
        seq: 1,
        session_id: "session-1",
        type: "hello",
      }),
    ).toBe(true);

    expect(
      bridge.handleEvent({
        payload: {
          changes: [
            {
              recommended_fetch: DATA_FIELDS_PATH,
              resource: "fields",
              revision: 7,
            },
          ],
        },
        run_id: "run-new",
        seq: 2,
        session_id: "session-1",
        type: "resource.batch_changed",
      }),
    ).toBe(true);

    expect(resources.getRevision("session:status")).toBe("session:session-1:2");
    expect(resources.getRevision(SIMULATION_RUN_CURRENT_PATH)).toBe(
      "session:session-1:2",
    );
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      "session:session-1:2",
    );
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(
      "session:session-1:2",
    );
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBe(7);
  });

  it("refreshes the quantity capability catalog with the field catalog", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    resources.subscribe(DATA_QUANTITIES_PATH, () => {});

    expect(
      bridge.handleEvent({
        payload: {
          changes: [
            {
              recommended_fetch: DATA_FIELDS_PATH,
              resource: "fields",
              resource_id: "catalog",
              revision: 11,
            },
          ],
        },
        seq: 11,
        session_id: "session-1",
        type: "resource.batch_changed",
      }),
    ).toBe(true);

    expect(resources.getRevision(DATA_FIELDS_PATH)).toBe(11);
    expect(resources.getRevision(DATA_QUANTITIES_PATH)).toBe(11);
  });

  it("does not fan a field catalog revision out to field payload resources", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const availabilityKey = DATA_FIELD_AVAILABILITY_PATH.replace(
      "{quantity_id}",
      "m",
    );
    const vectorKey = serializeCanonicalFieldVectorResourceKey(
      canonicalFieldVectorQuery("m", { component: "full" }),
    );

    resources.subscribe(availabilityKey, () => {});
    resources.subscribe(vectorKey, () => {});

    expect(
      bridge.handleEvent({
        payload: {
          changes: [
            {
              recommended_fetch: DATA_FIELDS_PATH,
              resource: "fields",
              resource_id: "catalog",
              revision: 12,
            },
          ],
        },
        seq: 12,
        session_id: "session-1",
        type: "resource.batch_changed",
      }),
    ).toBe(true);

    expect(resources.getRevision(DATA_FIELDS_PATH)).toBe(12);
    expect(resources.getRevision(DATA_QUANTITIES_PATH)).toBe(12);
    expect(resources.getRevision(availabilityKey)).toBeNull();
    expect(resources.getRevision(vectorKey)).toBeNull();
  });

  it("invalidates session-scoped runtime resources when a run appears in the current session", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    resources.subscribe(SIMULATION_RUN_CURRENT_PATH, () => {});
    resources.subscribe(SIMULATION_SOLVER_STATUS_PATH, () => {});

    bridge.handleEvent({
      payload: { resource_revisions: {} },
      seq: 1,
      session_id: "session-1",
      type: "hello",
    });

    expect(
      bridge.handleEvent({
        payload: {
          changes: [
            {
              recommended_fetch: DATA_FIELDS_PATH,
              resource: "fields",
              revision: 7,
            },
          ],
        },
        run_id: "run-started",
        seq: 2,
        session_id: "session-1",
        type: "resource.batch_changed",
      }),
    ).toBe(true);

    expect(resources.getRevision(SIMULATION_RUN_CURRENT_PATH)).toBe(
      "session:session-1:2",
    );
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      "session:session-1:2",
    );
  });

  it("does not treat heartbeat run ids as runtime identity changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    let statusInvalidations = 0;

    bus.on("resource:invalidated", ({ resourceKey }) => {
      if (resourceKey === "session:status") {
        statusInvalidations += 1;
      }
    });

    bridge.handleEvent({
      payload: { resource_revisions: {} },
      run_id: "run-old",
      seq: 1,
      session_id: "session-1",
      type: "hello",
    });
    bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: DATA_FIELDS_PATH,
            resource: "fields",
            revision: 7,
          },
        ],
      },
      run_id: "run-new",
      seq: 2,
      session_id: "session-1",
      type: "resource.batch_changed",
    });

    expect(
      bridge.handleEvent({
        payload: { current_seq: 2 },
        run_id: "run-old",
        seq: 2,
        session_id: "session-1",
        type: "heartbeat",
      }),
    ).toBe(false);
    expect(statusInvalidations).toBe(2);
    expect(resources.getRevision("session:status")).toBe("session:session-1:2");
  });

  it("batches backend invalidations until the scheduled frame and keeps the latest revision", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const scheduled: Array<() => void> = [];
    const bridge = new RealtimeInvalidationBridge(resources, {
      scheduleFlush: (callback) => {
        scheduled.push(callback);
        return () => {};
      },
    });
    let commandInvalidations = 0;

    bus.on("resource:invalidated", ({ resourceKey }) => {
      if (resourceKey === SIMULATION_COMMANDS_PATH) {
        commandInvalidations += 1;
      }
    });

    bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: SIMULATION_COMMANDS_PATH,
            resource: "commands",
            revision: 5,
          },
        ],
      },
      type: "resource.batch_changed",
    });
    bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: SIMULATION_COMMANDS_PATH,
            resource: "commands",
            revision: 6,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(scheduled).toHaveLength(1);
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBeNull();

    scheduled[0]();

    expect(commandInvalidations).toBe(1);
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe(6);
  });

  it("coalesces session status invalidation once for status-affecting backend batches", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    let statusInvalidations = 0;

    bus.on("resource:invalidated", ({ resourceKey }) => {
      if (resourceKey === "session:status") {
        statusInvalidations += 1;
      }
    });

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: SIMULATION_COMMANDS_PATH,
            resource: "commands",
            revision: 5,
          },
          {
            recommended_fetch: SIMULATION_SOLVER_STATUS_PATH,
            resource: "solver_status",
            revision: 6,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(statusInvalidations).toBe(1);
    expect(resources.getRevision("session:status")).toBe(
      dependentRevision(SIMULATION_SOLVER_STATUS_PATH, 6),
    );
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe(
      dependentRevision(SIMULATION_SOLVER_STATUS_PATH, 6),
    );
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(6);
  });

  it("does not refresh session status for visualization client ack batches", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: VISUALIZATION_CLIENT_ACKS_PATH,
            resource: "visualization_client_acks",
            revision: 9,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision("session:status")).toBeNull();
    expect(resources.getRevision(VISUALIZATION_CLIENT_ACKS_PATH)).toBe(9);
  });

  it("suppresses invalidations that were already satisfied locally", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources, {
      shouldSuppressInvalidation: (resourceKey, revision) =>
        resourceKey === VISUALIZATION_STATE_PATH && revision === 44,
    });

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: VISUALIZATION_STATE_PATH,
            resource: "visualization",
            revision: 44,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision("session:status")).toBeNull();
    expect(resources.getRevision(VISUALIZATION_STATE_PATH)).toBeNull();
  });

  it("maps resource family changes to subscribed child resources", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const fieldKey = `${DATA_FIELD_VECTOR_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=full&scope_kind=part&scope_id=body`;

    resources.subscribe(fieldKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: DATA_FIELDS_PATH,
            resource: "fields",
            revision: 8,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision("session:status")).toBeNull();
    expect(resources.getRevision(fieldKey)).toBe(8);
  });

  it("refreshes table row windows for scalar result batches without runtime or field fanout", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const tableRowsPath = DATA_TABLE_ROWS_PATH.replace("{table_id}", "default");
    const tableWindowKey = `${tableRowsPath}?columns=time%2Ce_total&cursor=10&limit=100`;
    const objectMetricsKey = SIMULATION_OBJECT_METRICS_PATH.replace(
      "{object_id}",
      "film",
    );
    const scalarWindowKey = `${DATA_SCALARS_PATH}?columns=step%2Ctime%2Cmx%2Cmy%2Cmz&limit=1&since_revision=9`;
    const energyHistoryKey = `${SIMULATION_SOLVER_ENERGIES_HISTORY_PATH}?limit=120`;

    resources.subscribe(tableWindowKey, () => {});
    resources.subscribe(scalarWindowKey, () => {});
    resources.subscribe(energyHistoryKey, () => {});
    resources.subscribe(objectMetricsKey, () => {});
    resources.invalidate(objectMetricsKey, 99);

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: tableRowsPath,
            resource_id: "table:default:rows",
            resource: "scalars",
            revision: 10,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision("session:status")).toBeNull();
    expect(resources.getRevision(tableRowsPath)).toBe(10);
    expect(resources.getRevision(tableWindowKey)).toBe(10);
    expect(resources.getRevision(scalarWindowKey)).toBe(10);
    expect(resources.getRevision(objectMetricsKey)).toBe(
      dependentRevision(tableRowsPath, 10),
    );
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBeNull();
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBeNull();
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBeNull();
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBeNull();
    expect(resources.getRevision(energyHistoryKey)).toBeNull();
  });

  it("coalesces current-energy changes into active history limits only", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const scheduled: Array<() => void> = [];
    const bridge = new RealtimeInvalidationBridge(resources, {
      scheduleFlush: (callback) => {
        scheduled.push(callback);
        return () => {};
      },
    });
    const sessionIdentity = {
      requestScopeEpoch: "api-instance:7",
      sessionEpoch: "session-1@7",
      sessionId: "session-1",
    };
    const historyKeys = [120, 800].map((limit) =>
      sessionScopedResourceKey(
        sessionIdentity,
        `${SIMULATION_SOLVER_ENERGIES_HISTORY_PATH}?limit=${limit}`,
      ),
    );
    const historyRequests = historyKeys.map(() => vi.fn());
    historyKeys.forEach((key, index) => resources.subscribe(key, historyRequests[index]!));

    const inactiveHistoryRequest = vi.fn();
    const unsubscribeInactive = resources.subscribe(
      sessionScopedResourceKey(
        sessionIdentity,
        `${SIMULATION_SOLVER_ENERGIES_HISTORY_PATH}?limit=1600`,
      ),
      inactiveHistoryRequest,
    );
    unsubscribeInactive();
    const unrelatedFieldRequest = vi.fn();
    resources.subscribe(
      sessionScopedResourceKey(sessionIdentity, DATA_FIELDS_PATH),
      unrelatedFieldRequest,
    );

    for (const revision of [10, 11, 12]) {
      expect(
        bridge.handleEvent({
          payload: {
            changes: [
              {
                recommended_fetch: SIMULATION_SOLVER_ENERGIES_CURRENT_PATH,
                resource: "simulation",
                resource_id: "energies-current",
                revision,
              },
            ],
          },
          run_id: "run-1",
          session_id: "session-1",
          type: "resource.batch_changed",
        }),
      ).toBe(true);
    }

    expect(scheduled).toHaveLength(1);
    expect(historyRequests.map((request) => request.mock.calls)).toEqual([[], []]);
    scheduled[0]!();

    expect(historyRequests.map((request) => request.mock.calls)).toEqual([
      [[12]],
      [[12]],
    ]);
    expect(inactiveHistoryRequest).not.toHaveBeenCalled();
    expect(unrelatedFieldRequest).not.toHaveBeenCalled();
  });

  it("emits scalar sample payload events without invalidating resources", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const samples: KernelEventMap["telemetry:scalar-sample"][] = [];
    bus.on("telemetry:scalar-sample", (sample) => samples.push(sample));
    const bridge = new RealtimeInvalidationBridge(resources, { bus });

    const handled = bridge.handleEvent({
      payload: { revision: 12, row: { e_total: 0.3, step: 7, time: 0.2 } },
      run_id: "run-1",
      session_id: "session-1",
      type: "scalar.sample",
    }, "api-instance:2");

    expect(handled).toBe(true);
    expect(samples).toEqual([
      {
        requestScopeEpoch: "api-instance:2",
        revision: 12,
        row: { e_total: 0.3, step: 7, time: 0.2 },
        runId: "run-1",
        sessionId: "session-1",
        step: 7,
        time: 0.2,
      },
    ]);
    expect(resources.getRevision("session:status")).toBeNull();
    expect(resources.getRevision(DATA_TABLE_ROWS_PATH)).toBeNull();
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBeNull();
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBeNull();
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBeNull();
  });

  it("maps semantic field sample invalidations to subscribed field resources without invalidating the catalog", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const fieldKey = `${DATA_FIELD_VECTOR_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=magnitude`;

    resources.subscribe(fieldKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            resource: "fields",
            resource_id: "samples",
            revision: 11,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBeNull();
    expect(resources.getRevision(fieldKey)).toBe(11);
  });

  it("refreshes subscribed field resources when only domain generation changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const fieldKey = `${DATA_FIELD_VECTOR_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=full`;

    resources.subscribe(fieldKey, () => {});

    for (const domainGenerationId of ["7", "8"]) {
      expect(
        bridge.handleEvent({
          payload: {
            changes: [
              {
                domain_generation_id: domainGenerationId,
                resource: "fields",
                resource_id: "samples",
                revision: 11,
              },
            ],
          },
          type: "resource.batch_changed",
        }),
      ).toBe(true);
    }

    expect(resources.getRevision(fieldKey)).toBe("generation:8:revision:11");
  });

  it("treats unsafe numeric domain generation IDs as unknown", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const fieldKey = `${DATA_FIELD_VECTOR_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=full`;

    resources.subscribe(fieldKey, () => {});

    expect(
      bridge.handleEvent({
        payload: {
          changes: [
            {
              domain_generation_id: Number.MAX_SAFE_INTEGER + 2,
              resource: "fields",
              resource_id: "samples",
              revision: 11,
            },
          ],
        },
        type: "resource.batch_changed",
      }),
    ).toBe(true);

    expect(resources.getRevision(fieldKey)).toBe(11);
  });

  it("maps quantity-scoped field sample invalidations only to matching field resources", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const mFieldKey = `${DATA_FIELD_VECTOR_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=full&scope_kind=full`;
    const hEffFieldKey = `${DATA_FIELD_VECTOR_PATH.replace(
      "{quantity_id}",
      "H_eff",
    )}?component=full&scope_kind=airbox&max_samples=1200`;
    const mCollectionKey = `${DATA_FIELDS_PATH}#viewport-3d:quantity-field-vectors:${mFieldKey}`;
    const hEffCollectionKey = `${DATA_FIELDS_PATH}#viewport-3d:airbox-field-vectors:${hEffFieldKey}`;

    resources.subscribe(mFieldKey, () => {});
    resources.subscribe(hEffFieldKey, () => {});
    resources.subscribe(mCollectionKey, () => {});
    resources.subscribe(hEffCollectionKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: DATA_FIELDS_PATH,
            quantity_ids: ["m"],
            resource: "fields",
            resource_id: "samples",
            revision: 12,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBeNull();
    expect(resources.getRevision(mFieldKey)).toBe(12);
    expect(resources.getRevision(mCollectionKey)).toBe(12);
    expect(resources.getRevision(hEffFieldKey)).toBeNull();
    expect(resources.getRevision(hEffCollectionKey)).toBeNull();
    expect(bridge.getFieldInvalidationTelemetry()).toEqual({
      broadInvalidations: 1,
      exactInvalidations: 0,
      invalidatedResourceKeys: 2,
    });
  });

  it("counts every subscribed field resource for broad sample invalidation", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const keys = [
      `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?component=full`,
      `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "H_eff")}?component=x`,
      `${DATA_FIELDS_PATH}#viewport-3d:field-collection`,
    ];
    for (const key of keys) resources.subscribe(key, () => {});

    bridge.handleEvent({
      payload: {
        changes: [
          { resource: "fields", resource_id: "samples", revision: 13 },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(bridge.getFieldInvalidationTelemetry()).toEqual({
      broadInvalidations: 1,
      exactInvalidations: 0,
      invalidatedResourceKeys: keys.length,
    });
  });

  it("uses an exact recommended field fetch before the quantity fallback", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const exactKey = serializeCanonicalFieldVectorResourceKey(
      canonicalFieldVectorQuery("H_eff", {
        component: "x",
        max_samples: 1200,
        phase_rad: 1.5,
        scope_id: "film",
        scope_kind: "object",
        snapshot_id: "snapshot-1",
        stage_id: "stage-1",
        view: "phase_rotated_real",
      }),
    );
    const otherObjectKey = serializeCanonicalFieldVectorResourceKey(
      canonicalFieldVectorQuery("H_eff", {
        component: "x",
        scope_id: "bar",
        scope_kind: "object",
      }),
    );
    const otherComponentKey = serializeCanonicalFieldVectorResourceKey(
      canonicalFieldVectorQuery("H_eff", {
        component: "y",
        scope_id: "film",
        scope_kind: "object",
      }),
    );
    const exactCollectionKey = `${DATA_FIELDS_PATH}#viewport-3d:quantity-field-vectors:${exactKey}`;
    const aggregateCollectionKey = `${DATA_FIELDS_PATH}#viewport-3d:quantity-field-vectors:${otherObjectKey}|${exactKey}|${otherComponentKey}`;

    resources.subscribe(exactKey, () => {});
    resources.subscribe(otherObjectKey, () => {});
    resources.subscribe(otherComponentKey, () => {});
    resources.subscribe(exactCollectionKey, () => {});
    resources.subscribe(aggregateCollectionKey, () => {});

    bridge.handleEvent({
      payload: {
        changes: [
          {
            quantity_ids: ["H_eff"],
            recommended_fetch: serializeCanonicalFieldVectorResourceKey(
              canonicalFieldVectorQuery("H_eff", {
                component: "x",
                max_samples: 1200,
                phase_rad: 1.5,
                scope_id: "object:film",
                scope_kind: "object",
                snapshot_id: "snapshot-1",
                stage_id: "stage-1",
                view: "phase_rotated_real",
              }),
            ),
            resource: "fields",
            resource_id: "samples",
            revision: 14,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(resources.getRevision(exactKey)).toBe(14);
    expect(resources.getRevision(exactCollectionKey)).toBe(14);
    expect(resources.getRevision(aggregateCollectionKey)).toBe(14);
    expect(resources.getRevision(otherObjectKey)).toBeNull();
    expect(resources.getRevision(otherComponentKey)).toBeNull();
    expect(bridge.getFieldInvalidationTelemetry()).toEqual({
      broadInvalidations: 0,
      exactInvalidations: 1,
      invalidatedResourceKeys: 3,
    });
  });

  it("keeps prepared-preview metadata and topological charge current for exact magnetization events", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const topologicalChargeKey = ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH.replace(
      "{object_id}",
      "film",
    );
    const metaKey = DATA_FIELD_META_PATH.replace("{quantity_id}", "m");
    const currentMeta = `session=A&epoch=1|${metaKey}`;
    const historicalMeta = `session=A&epoch=1|${metaKey}?snapshot_id=saved`;
    resources.subscribe(topologicalChargeKey, () => {});
    resources.subscribe(currentMeta, () => {});
    resources.subscribe(historicalMeta, () => {});

    bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: serializeCanonicalFieldVectorResourceKey(
              canonicalFieldVectorQuery("m", {
                component: "full",
                scope_kind: "full",
              }),
            ),
            resource: "fields",
            resource_id: "samples",
            revision: 15,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(resources.getRevision(topologicalChargeKey)).toBe(15);
    expect(resources.getRevision(currentMeta)).toBe(15);
    expect(resources.getRevision(historicalMeta)).toBeNull();
  });

  it("refreshes component field metadata when matching quantity samples change", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const hEffMetaKey = `${DATA_FIELD_META_PATH.replace(
      "{quantity_id}",
      "H_eff",
    )}?component=y&scope_id=object%3Apermalloy_layer&scope_kind=object`;
    const hEffRawObjectMetaKey = `${DATA_FIELD_META_PATH.replace(
      "{quantity_id}",
      "H_eff",
    )}?component=y&scope_id=permalloy_layer&scope_kind=object`;
    const mMetaKey = `${DATA_FIELD_META_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=y&scope_id=object%3Apermalloy_layer&scope_kind=object`;

    resources.subscribe(hEffMetaKey, () => {});
    resources.subscribe(hEffRawObjectMetaKey, () => {});
    resources.subscribe(mMetaKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: DATA_FIELDS_PATH,
            quantity_ids: ["H_eff"],
            resource: "fields",
            resource_id: "samples",
            revision: 13,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(hEffMetaKey)).toBe(13);
    expect(resources.getRevision(hEffRawObjectMetaKey)).toBe(13);
    expect(resources.getRevision(mMetaKey)).toBeNull();
  });

  it("refreshes object topological charge when magnetization samples change", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const topologicalChargeKey =
      ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH.replace("{object_id}", "body");
    const hEffMetaKey = `${DATA_FIELD_META_PATH.replace(
      "{quantity_id}",
      "H_eff",
    )}?component=y&scope_id=body&scope_kind=object`;

    resources.subscribe(topologicalChargeKey, () => {});
    resources.subscribe(hEffMetaKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: DATA_FIELDS_PATH,
            quantity_ids: ["m"],
            resource: "fields",
            resource_id: "samples",
            revision: 17,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(topologicalChargeKey)).toBe(17);
    expect(resources.getRevision(hEffMetaKey)).toBeNull();
  });

  it("refreshes object topological charge after a broad field sample change", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const topologicalChargeKey =
      ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH.replace("{object_id}", "body");

    resources.subscribe(topologicalChargeKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            broad: true,
            resource: "fields",
            resource_id: "samples",
            revision: 18,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(topologicalChargeKey)).toBe(18);
  });

  it("does not refresh topological charge for a broad non-m field change", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const topologicalChargeKey =
      ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH.replace("{object_id}", "body");

    resources.subscribe(topologicalChargeKey, () => {});

    bridge.handleEvent({
      payload: {
        changes: [
          {
            broad: true,
            quantity_ids: ["H_eff"],
            resource: "fields",
            resource_id: "samples",
            revision: 19,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(resources.getRevision(topologicalChargeKey)).toBeNull();
  });

  it("refreshes viewport 3D part scalar range collections when matching quantity samples change", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const hEffMetaKey = `${DATA_FIELD_META_PATH.replace(
      "{quantity_id}",
      "H_eff",
    )}?component=x&scope_id=cofeb_top_ring&scope_kind=object`;
    const hEffPartScalarRangesKey = `${DATA_FIELDS_PATH}#viewport-3d:part-scalar-ranges:${hEffMetaKey}`;
    const mMetaKey = `${DATA_FIELD_META_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=x&scope_id=cofeb_top_ring&scope_kind=object`;
    const mPartScalarRangesKey = `${DATA_FIELDS_PATH}#viewport-3d:part-scalar-ranges:${mMetaKey}`;

    resources.subscribe(hEffPartScalarRangesKey, () => {});
    resources.subscribe(mPartScalarRangesKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: DATA_FIELDS_PATH,
            quantity_ids: ["H_eff"],
            resource: "fields",
            resource_id: "samples",
            revision: 14,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(hEffPartScalarRangesKey)).toBe(14);
    expect(resources.getRevision(mPartScalarRangesKey)).toBeNull();
  });

  it("refreshes mesh build dependents after latest successful build changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const objectTopologyKey = MESHING_OBJECT_TOPOLOGY_PATH.replace(
      "{object_id}",
      "box",
    );
    const objectReportKey = MESHING_OBJECT_REPORT_PATH.replace(
      "{object_id}",
      "box",
    );
    const objectQualityKey = MESHING_OBJECT_QUALITY_PATH.replace(
      "{object_id}",
      "box",
    );
    const objectSizeFieldKey = MESHING_OBJECT_SIZE_FIELD_PATH.replace(
      "{object_id}",
      "box",
    );
    const topologicalChargeKey =
      ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH.replace("{object_id}", "box");
    const scopedFdmMembershipKey =
      resolveFdmRegionMembershipBinaryResourceKey("body:core");
    const revisionScopedFdmMembershipKey =
      resolveFdmRegionMembershipBinaryResourceKey("body:core", "membership-8");

    for (const resourceKey of [
      objectTopologyKey,
      objectReportKey,
      objectQualityKey,
      objectSizeFieldKey,
      topologicalChargeKey,
      DATA_FDM_REGION_MEMBERSHIPS_PATH,
      DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH,
      scopedFdmMembershipKey,
      revisionScopedFdmMembershipKey,
      MESHING_UNIVERSE_QUALITY_PATH,
      MESHING_UNIVERSE_REPORT_PATH,
      DATA_MESH_REGION_MEMBERSHIP_PATH,
  DATA_MESH_REGION_MEMBERSHIPS_PATH,
    ]) {
      resources.subscribe(resourceKey, () => {});
    }

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
            resource: "mesh-builds",
            revision: "mesh-build-9",
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(MESHING_BUILDS_LATEST_SUCCESSFUL_PATH)).toBe(
      "mesh-build-9",
    );
    expect(resources.getRevision(MODEL_SCENE_PATH)).toBe("mesh-build-9");
    expect(resources.getRevision(MODEL_READINESS_PATH)).toBe("mesh-build-9");
    expect(resources.getRevision(MESHING_BUILDS_CURRENT_PATH)).toBe(
      "mesh-build-9",
    );
    expect(resources.getRevision(MESHING_SUMMARY_PATH)).toBe("mesh-build-9");
    expect(resources.getRevision(MESHING_SEMANTICS_PATH)).toBe("mesh-build-9");
    expect(resources.getRevision(MESHING_SHARED_DOMAIN_MANIFEST_PATH)).toBe(
      "mesh-build-9",
    );
    expect(resources.getRevision(MESHING_PERIODIC_PAIRS_PATH)).toBe(
      "mesh-build-9",
    );
    expect(resources.getRevision(MESHING_SHARED_DOMAIN_QUALITY_PATH)).toBe(
      "mesh-build-9",
    );
    expect(resources.getRevision(MESHING_UNIVERSE_QUALITY_PATH)).toBe(
      "mesh-build-9",
    );
    expect(resources.getRevision(MESHING_UNIVERSE_REPORT_PATH)).toBe(
      "mesh-build-9",
    );
    expect(
      resources.getRevision(MESHING_SHARED_DOMAIN_REALIZED_SIZE_FIELDS_PATH),
    ).toBe("mesh-build-9");
    expect(resources.getRevision(VISUALIZATION_STATE_PATH)).toBe("mesh-build-9");
    expect(resources.getRevision(objectTopologyKey)).toBe("mesh-build-9");
    expect(resources.getRevision(objectReportKey)).toBe("mesh-build-9");
    expect(resources.getRevision(objectQualityKey)).toBe("mesh-build-9");
    expect(resources.getRevision(objectSizeFieldKey)).toBe("mesh-build-9");
    expect(resources.getRevision(topologicalChargeKey)).toBe("mesh-build-9");
    expect(resources.getRevision(DATA_FDM_REGION_MEMBERSHIPS_PATH)).toBe(
      "mesh-build-9",
    );
    expect(resources.getRevision(DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH)).toBe(
      "mesh-build-9",
    );
    expect(resources.getRevision(scopedFdmMembershipKey)).toBe("mesh-build-9");
    expect(resources.getRevision(revisionScopedFdmMembershipKey)).toBe(
      "mesh-build-9",
    );
    expect(resources.getRevision(DATA_MESH_REGION_MEMBERSHIPS_PATH)).toBeNull();
  });

  it("refreshes FDM membership binaries when the descriptor revision changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const scopedKey = resolveFdmRegionMembershipBinaryResourceKey("body:core");
    const revisionScopedKey = resolveFdmRegionMembershipBinaryResourceKey(
      "body:core",
      "membership-32",
    );

    for (const resourceKey of [
      DATA_FDM_REGION_MEMBERSHIPS_PATH,
      DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH,
      scopedKey,
      revisionScopedKey,
    ]) {
      resources.subscribe(resourceKey, () => {});
    }

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: DATA_FDM_REGION_MEMBERSHIPS_PATH,
            resource: "fdm-region-memberships",
            revision: "membership-32",
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(DATA_FDM_REGION_MEMBERSHIPS_PATH)).toBe(
      "membership-32",
    );
    expect(resources.getRevision(DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH)).toBe(
      "membership-32",
    );
    expect(resources.getRevision(scopedKey)).toBe("membership-32");
    expect(resources.getRevision(revisionScopedKey)).toBe("membership-32");
  });

  it("ignores realtime lifecycle events without resource changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    expect(bridge.handleEvent({ type: "heartbeat" })).toBe(false);
  });

  it("maps resync-required events to status invalidation", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);

    const handled = bridge.handleEvent({
      payload: {
        reason: "sequence_gap",
        replay_available_after_seq: 12,
      },
      type: "resync.required",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision("session:status")).toBe(12);
  });

  it("invalidates runtime lifecycle resources when realtime recommends the stage resource", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const hysteresisProgressKey =
      SIMULATION_STAGE_HYSTERESIS_PROGRESS_PATH.replace("{stage_id}", "stage-000");
    const hysteresisTreeKey = `${SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH.replace(
      "{stage_id}",
      "stage-000",
    )}:window=active:before=2:after=3`;
    const hysteresisPointsKey = ANALYSIS_HYSTERESIS_POINTS_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const hysteresisMetricsKey = ANALYSIS_HYSTERESIS_METRICS_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const hysteresisPointKey = ANALYSIS_HYSTERESIS_POINT_PATH.replace(
      "{stage_id}",
      "stage-000",
    ).replace("{point_id}", "12");
    const hysteresisSettleTraceKey = ANALYSIS_HYSTERESIS_SETTLE_TRACE_PATH.replace(
      "{stage_id}",
      "stage-000",
    ).replace("{point_id}", "12");
    const hysteresisStageSettleTraceKey =
      ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH.replace(
        "{stage_id}",
        "stage-000",
      );

    resources.subscribe(hysteresisProgressKey, () => {});
    resources.subscribe(hysteresisTreeKey, () => {});
    resources.subscribe(hysteresisPointsKey, () => {});
    resources.subscribe(hysteresisMetricsKey, () => {});
    resources.subscribe(hysteresisPointKey, () => {});
    resources.subscribe(hysteresisSettleTraceKey, () => {});
    resources.subscribe(hysteresisStageSettleTraceKey, () => {});

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: SIMULATION_STAGES_EXECUTION_PATH,
            resource: "stages",
            revision: 44,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision("session:status")).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(44);
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
    expect(resources.getRevision(hysteresisProgressKey)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
    expect(resources.getRevision(hysteresisTreeKey)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
    expect(resources.getRevision(hysteresisPointsKey)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
    expect(resources.getRevision(hysteresisMetricsKey)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
    expect(resources.getRevision(hysteresisPointKey)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
    expect(resources.getRevision(hysteresisSettleTraceKey)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
    expect(resources.getRevision(hysteresisStageSettleTraceKey)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 44),
    );
  });

  it("refreshes stage hysteresis analysis dependents when points update", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const pointsKey = ANALYSIS_HYSTERESIS_POINTS_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const branchesKey = ANALYSIS_HYSTERESIS_BRANCHES_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const metricsKey = ANALYSIS_HYSTERESIS_METRICS_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const saturationKey = ANALYSIS_HYSTERESIS_SATURATION_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const adaptiveRefinementKey =
      ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH.replace(
        "{stage_id}",
        "stage-000",
      );
    const bookmarksKey = ANALYSIS_HYSTERESIS_BOOKMARKS_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const familyKey = ANALYSIS_HYSTERESIS_FAMILY_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const familyVariantPointsKey =
      ANALYSIS_HYSTERESIS_FAMILY_VARIANT_POINTS_PATH.replace(
        "{stage_id}",
        "stage-000",
      ).replace("{variant_id}", "oop");
    const minorLoopsKey = ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const reversalFieldsKey = ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH.replace(
      "{stage_id}",
      "stage-000",
    );
    const pointKey = ANALYSIS_HYSTERESIS_POINT_PATH.replace(
      "{stage_id}",
      "stage-000",
    ).replace("{point_id}", "12");
    const settleTraceKey = ANALYSIS_HYSTERESIS_SETTLE_TRACE_PATH.replace(
      "{stage_id}",
      "stage-000",
    ).replace("{point_id}", "12");
    const stageSettleTraceKey =
      ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH.replace(
        "{stage_id}",
        "stage-000",
      );
    const otherStagePointKey = ANALYSIS_HYSTERESIS_POINT_PATH.replace(
      "{stage_id}",
      "stage-999",
    ).replace("{point_id}", "12");

    for (const resourceKey of [
      pointsKey,
      branchesKey,
      metricsKey,
      saturationKey,
      adaptiveRefinementKey,
      bookmarksKey,
      familyKey,
      familyVariantPointsKey,
      minorLoopsKey,
      reversalFieldsKey,
      pointKey,
      settleTraceKey,
      stageSettleTraceKey,
      otherStagePointKey,
    ]) {
      resources.subscribe(resourceKey, () => {});
    }

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: pointsKey,
            resource: "analysis.hysteresis.points",
            revision: 51,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(pointsKey)).toBe(51);
    expect(resources.getRevision(branchesKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(metricsKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(saturationKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(adaptiveRefinementKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(bookmarksKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(familyKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(familyVariantPointsKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(minorLoopsKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(reversalFieldsKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(pointKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(settleTraceKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(stageSettleTraceKey)).toBe(
      dependentRevision(pointsKey, 51),
    );
    expect(resources.getRevision(otherStagePointKey)).toBeNull();
  });

  it("invalidates scoped FEM region membership keys on mesh build completion and current run on stage execution updates (H7/H8)", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const scopedRegionKey = `${DATA_MESH_REGION_MEMBERSHIP_PATH}:batch:inner_core`;
    const singleRegionKey = `${DATA_MESH_REGION_MEMBERSHIP_PATH}:inner_core`;

    resources.subscribe(scopedRegionKey, () => {});
    resources.subscribe(singleRegionKey, () => {});
    resources.subscribe(SIMULATION_RUN_CURRENT_PATH, () => {});

    bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
            resource: "mesh.builds.latest",
            revision: 71,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(resources.getRevision(scopedRegionKey)).toBe(
      dependentRevision(MESHING_BUILDS_LATEST_SUCCESSFUL_PATH, 71),
    );
    expect(resources.getRevision(singleRegionKey)).toBe(
      dependentRevision(MESHING_BUILDS_LATEST_SUCCESSFUL_PATH, 71),
    );

    bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: SIMULATION_STAGES_EXECUTION_PATH,
            resource: "stages",
            revision: 88,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    expect(resources.getRevision(SIMULATION_RUN_CURRENT_PATH)).toBe(
      dependentRevision(SIMULATION_STAGES_EXECUTION_PATH, 88),
    );
  });

  it("isolates mesh_build_revision from mesh_revision so quality-gates never gets dropped or collides with cached data.revision (MO-6b)", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources);
    const seenRevisions: Array<string | number> = [];

    resources.subscribe(MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH, (rev) => {
      seenRevisions.push(rev);
    });

    // Build #4 completion delivers high numeric mesh_build_revision (42) on latest-successful
    bridge.handleEvent({
      payload: {
        changes: [
          {
            recommended_fetch: MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
            resource: "mesh-builds",
            revision: 42,
          },
        ],
      },
      type: "resource.batch_changed",
    });

    const firstRev = resources.getRevision(MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH);
    expect(firstRev).toBe(dependentRevision(MESHING_BUILDS_LATEST_SUCCESSFUL_PATH, 42));
    // Must NOT be raw numeric 42 (prevents colliding with cached snapshot.revision === 42
    // or dropping subsequent mesh_revision = 22 invalidations).
    expect(typeof firstRev).toBe("string");

    // Subsequent lower numeric mesh_revision (22) AND opaque completionToken must both advance cleanly
    resources.invalidate(MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH, "mesh-completion:cmd-4:22");
    expect(resources.getRevision(MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH)).toBe(
      "mesh-completion:cmd-4:22",
    );
    expect(seenRevisions).toEqual([firstRev, "mesh-completion:cmd-4:22"]);
  });
});
