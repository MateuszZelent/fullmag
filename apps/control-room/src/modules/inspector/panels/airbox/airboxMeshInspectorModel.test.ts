import { describe, expect, it } from "vitest";

import type {
  MeshSharedDomainManifestResource,
  MeshUniverseQualityResource,
  MeshUniverseReportResource,
} from "@/kernel/api/apiTypes";

import {
  aggregateAirboxBounds,
  buildAirboxMeshBuildModel,
  buildAirboxMeshInspectorModel,
  aggregateAirboxMeshParts,
  airboxSizeDistributionPresentation,
  currentAirboxQualityEvidence,
  currentAirboxReportEvidence,
  findCanonicalAirboxPart,
  isDegradedBuildStatus,
} from "./airboxMeshInspectorModel";

type MeshPart = NonNullable<MeshSharedDomainManifestResource["mesh_parts"]>[number];

const part = (
  overrides: Partial<
    NonNullable<MeshSharedDomainManifestResource["mesh_parts"]>[number]
  > = {},
): MeshPart => ({
  boundary_face_count: 12,
  boundary_face_start: 0,
  element_count: 24,
  element_start: 0,
  id: "part:__air__",
  label: "Airbox",
  node_count: 16,
  node_start: 0,
  role: "air",
  ...overrides,
});

describe("airboxMeshInspectorModel", () => {
  it("labels equivalent tetrahedral size and SI length/volume units", () => {
    expect(airboxSizeDistributionPresentation({
      id: "tetra_size",
      label: "Characteristic size",
    })).toEqual({ label: "Equivalent tetrahedral size", unit: "m" });
    expect(airboxSizeDistributionPresentation({
      id: "edge_length",
      label: "Edge length",
    })).toEqual({ label: "Edge length", unit: "m" });
    expect(airboxSizeDistributionPresentation({
      id: "volume",
      label: "Element volume",
    })).toEqual({ label: "Element volume", unit: "m³" });
  });

  it.each(["idle", "loading", "stale", "error"] as const)(
    "withholds retained quality data while its resource is %s",
    (status) => {
      const cached = {
        quality: { airbox_quality_gates: { status: "pass" } },
        revision: 12,
      } as unknown as MeshUniverseQualityResource;
      const evidence = currentAirboxQualityEvidence(
        { data: cached, error: status === "error" ? new Error("offline") : null, refreshError: null, status },
        true,
        12,
      );

      expect(evidence).toBeNull();
    },
  );

  it("requires ready quality evidence and a matching topology identity", () => {
    const cached = {
      quality: { airbox_quality_gates: { status: "pass" } },
      revision: 12,
    } as unknown as MeshUniverseQualityResource;

    expect(currentAirboxQualityEvidence({
      data: cached,
      error: null,
      refreshError: null,
      status: "ready",
    }, true, 12)).toBe(cached);
    expect(currentAirboxQualityEvidence({
      data: cached,
      error: null,
      refreshError: null,
      status: "ready",
    }, false, 12)).toBeNull();
    expect(currentAirboxQualityEvidence({
      data: cached,
      error: null,
      refreshError: new Error("refresh failed"),
      status: "ready",
    }, true, 12)).toBeNull();
  });

  it("withholds ready quality and report resources from the previous mesh revision", () => {
    const quality = {
      quality: { airbox_quality_gates: { status: "pass" } },
      revision: 12,
    } as unknown as MeshUniverseQualityResource;
    const report = {
      report: { shared_interface_node_count: 7, status: "complete" },
      revision: 12,
    } as unknown as MeshUniverseReportResource;

    const qualityResource = {
      data: quality,
      error: null,
      refreshError: null,
      status: "ready" as const,
    };
    const reportResource = {
      data: report,
      error: null,
      refreshError: null,
      status: "ready" as const,
    };

    // The manifest and live status agree on mesh revision 13, but cached
    // statistics and report still describe revision 12.
    expect(currentAirboxQualityEvidence(qualityResource, true, 13)).toBeNull();
    expect(currentAirboxReportEvidence(reportResource, true, 13)).toBeNull();
    expect(currentAirboxQualityEvidence(qualityResource, true, 12)).toBe(quality);
    expect(currentAirboxReportEvidence(reportResource, true, 12)).toBe(report);

    const staleModel = buildAirboxMeshInspectorModel({
      manifest: {
        mesh_id: "mesh-13",
        mesh_name: "Shared mesh",
        mesh_parts: [part()],
        revision: 13,
        topology_fingerprint: "topology-13",
      },
      policy: { config: null, effective_config: null, revision: 13 },
      quality: currentAirboxQualityEvidence(qualityResource, true, 13),
      report: currentAirboxReportEvidence(reportResource, true, 13),
      summary: null,
    });
    expect(staleModel.qualityGates.status).toBe("unknown");
    expect(staleModel.topology.sharedInterfaceNodes.count).toBeNull();

    const matchingReport = { ...report, revision: 13 };
    const matchingModel = buildAirboxMeshInspectorModel({
      manifest: {
        mesh_id: "mesh-13",
        mesh_name: "Shared mesh",
        mesh_parts: [part()],
        revision: 13,
        topology_fingerprint: "topology-13",
      },
      policy: { config: null, effective_config: null, revision: 13 },
      quality: null,
      report: currentAirboxReportEvidence({
        ...reportResource,
        data: matchingReport,
      }, true, 13),
      summary: null,
    });
    expect(matchingModel.topology.sharedInterfaceNodes.count).toBe(7);
  });

  it("unions the complete Airbox extent across every published carrier", () => {
    const first = part({
      bounds_max: [0, 1, 2],
      bounds_min: [-2, -1, -3],
      id: "part:air-a",
    });
    const second = part({
      bounds_max: [4, 3, 1],
      bounds_min: [0, -4, -1],
      id: "part:air-b",
    });

    expect(aggregateAirboxBounds([first, second])).toEqual({
      max: [4, 3, 2],
      min: [-2, -4, -3],
    });

    const model = buildAirboxMeshInspectorModel({
      manifest: {
        mesh_id: "mesh-airbox-extent",
        mesh_name: "Shared mesh",
        mesh_parts: [first, second],
        revision: 4,
        topology_fingerprint: "topology-airbox-extent",
      },
      policy: { config: {}, effective_config: {}, revision: 4 },
      quality: null,
      report: null,
      summary: null,
    });

    expect(model.topology.bounds).toEqual({
      max: [4, 3, 2],
      min: [-2, -4, -3],
    });
  });

  it("marks a build stale when its ACK source scene revision lags the current scene", () => {
    const model = buildAirboxMeshBuildModel({
      current: ({
        provenance: { source_scene_revision: 6 },
        revision: 12,
        source_scene_revision: 6,
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["current"],
      currentSceneRevision: 7,
      latest: null,
      report: null,
    });

    expect(model).toMatchObject({
      freshness: "stale",
      sceneRevision: 7,
      sourceSceneRevision: 6,
    });
  });

  it("keeps build history resource revision separate from successful artifact availability", () => {
    const model = buildAirboxMeshBuildModel({
      current: null,
      currentSceneRevision: 10,
      latest: ({
        geometry_realization_revision: 8,
        last_success: null,
        revision: 17,
        source_scene_revision: 9,
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["latest"],
      report: null,
    });

    expect(model.latestSuccess).toMatchObject({
      artifactPublished: false,
      geometryRealizationRevision: null,
      lastSuccess: null,
      resourceRevision: 17,
      sourceSceneRevision: null,
    });
  });

  it("reads successful build revisions from its artifact instead of resource provenance", () => {
    const model = buildAirboxMeshBuildModel({
      current: null,
      latest: ({
        geometry_realization_revision: 81,
        last_success: {
          geometry_realization: {
            realization_revision: 8,
            source_scene_revision: 7,
          },
          realization_revision: 8,
          source_scene_revision: 7,
        },
        revision: 17,
        source_scene_revision: 71,
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["latest"],
      report: null,
    });

    expect(model.latestSuccess).toMatchObject({
      artifactPublished: true,
      geometryRealizationRevision: 8,
      resourceRevision: 17,
      sourceSceneRevision: 7,
    });
  });

  it("uses published report and last-build summary targets when current targets are absent", () => {
    const fromSummary = buildAirboxMeshBuildModel({
      current: ({
        last_build_summary: {
          effective_airbox_target: { maximum_element_size: 2e-8 },
        },
        revision: 4,
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["current"],
      report: null,
    });
    const fromReport = buildAirboxMeshBuildModel({
      current: null,
      report: ({
        report: {
          effective_airbox_target: { maximum_element_size: 3e-8 },
        },
        revision: 5,
      } as unknown) as MeshUniverseReportResource,
    });

    expect(fromSummary.effectiveAirboxTarget).toEqual({ maximum_element_size: 2e-8 });
    expect(fromReport.effectiveAirboxTarget).toEqual({ maximum_element_size: 3e-8 });
  });

  it("withholds a passing Airbox quality gate when the realized mesh predates the scene", () => {
    const model = buildAirboxMeshInspectorModel({
      currentSceneRevision: 11,
      manifest: {
        mesh_id: "mesh-stale-quality",
        mesh_name: "Shared mesh",
        mesh_parts: [part()],
        revision: 12,
        source_scene_revision: 10,
        topology_fingerprint: "topology-stale-quality",
      },
      policy: { config: {}, effective_config: {}, revision: 12 },
      quality: ({
        quality: {
          airbox_quality_gates: {
            marker: 0,
            scope: "airbox",
            source: "airbox_quality_gates.v1",
            status: "pass",
          },
        },
        revision: 12,
      } as unknown) as MeshUniverseQualityResource,
      report: null,
      summary: null,
    });

    expect(model.qualityGates).toMatchObject({
      reason: "Airbox quality gates are stale for the current source scene.",
      status: "unknown",
    });
  });

  it("distinguishes missing fallback evidence from an explicit strict empty list", () => {
    const missing = buildAirboxMeshBuildModel({
      current: ({
        revision: 1,
        shared_domain_build_report: { build_mode: "shared_domain" },
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["current"],
      report: null,
    });
    const explicit = buildAirboxMeshBuildModel({
      current: ({
        revision: 1,
        shared_domain_build_report: {
          build_mode: "shared_domain",
          fallbacks_triggered: [],
        },
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["current"],
      report: null,
    });

    expect(missing.fallbacksPublished).toBe(false);
    expect(explicit.fallbacksPublished).toBe(true);
  });

  it.each([
    "FAILED",
    "failure",
    "Error",
    "degraded",
    "rejected",
    "fallback",
    "warning",
    "unavailable",
    "invalid",
    "aborted",
    "canceled",
    "cancelled",
    " FAILED ",
    "bootstrap_failed",
    "error_during_meshing",
  ])("normalizes backend failure status %s as degraded", (status) => {
    expect(isDegradedBuildStatus(status)).toBe(true);
  });

  it.each(["active", "done", "idle", "ignored", "queued", "skipped", " SKIPPED ", "bootstrap_done"])(
    "does not classify non-failure status %s as degraded",
    (status) => {
      expect(isDegradedBuildStatus(status)).toBe(false);
    },
  );

  it.each([
    "not_failed",
    "error_free",
    "recovered_failed",
    "recovered_error",
  ])("keeps negated or recovered status %s non-degraded", (status) => {
    expect(isDegradedBuildStatus(status)).toBe(false);
  });

  it("does not infer degradation from a documented healthy OCC fallback", () => {
    const model = buildAirboxMeshBuildModel({
      current: ({
        revision: 12,
        shared_domain_build_report: {
          degraded: false,
          fallbacks_triggered: ["conformal_occ_hxt_degenerate_retry_delaunay"],
          operation_statuses: [{ kind: "retry", scope: "occ", status: "recovered_failed" }],
        },
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["current"],
      report: null,
    });

    expect(model.status).toBe("current");
  });

  it("derives degraded build lifecycle from the current build direct error", () => {
    expect(
      buildAirboxMeshBuildModel({
        current: ({
          last_build_error: "tetrahedralization failed",
          revision: 9,
        } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["current"],
        report: null,
      }),
    ).toMatchObject({
      reason: "tetrahedralization failed",
      revision: 9,
      status: "degraded",
    });
  });

  it("models typed build phases, report, policies, operations, fallbacks, and bounded raw details", () => {
    const model = buildAirboxMeshBuildModel({
      current: ({
        active_build: { payload: "x".repeat(5_000) },
        effective_airbox_target: { maximum_element_size: 2e-8 },
        last_build_summary: { state: "failed" },
        mesh_pipeline_status: [
          {
            detail: "Netgen rejected the volume",
            id: "tetrahedralize",
            label: "Tetrahedralize",
            status: "failed",
          },
        ],
        policy_diff: [
          {
            effect: "clamped",
            path: "airbox_hmax",
            scope: "airbox",
          },
        ],
        provenance: {
          build_id: "build-11",
          command_id: "command-10",
          completed_at_unix_ms: 1_720_000_000_000,
          duration_ms: 1250,
          geometry_realization_revision: 8,
          mesh_revision: 9,
          requested_policy_revision: 7,
          source_scene_revision: 6,
        },
        published_resources: {
          manifest: "meshing/manifest/11",
          mesh_build_revision: 11,
          mesh_revision: 9,
          quality: "meshing/quality/11",
          realized_size_fields: "meshing/size-fields/11",
        },
        resolved_policy: { airbox_grading: "geometric" },
        revision: 11,
        shared_domain_build_report: {
          build_mode: "shared_domain_mesh_with_air",
          degraded: true,
          fallbacks_triggered: ["fallback-tetrahedralizer"],
          operation_statuses: [
            {
              kind: "tetrahedralize",
              reason: "primary operation failed",
              requested: true,
              scope: "shared-domain",
              status: "degraded",
            },
          ],
        },
        source_scene_revision: 10,
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["current"],
      latest: ({
        geometry_realization_revision: 8,
        last_success: {
          build_id: "build-9",
          artifact: "mesh-9",
          realization_revision: 3,
          source_scene_revision: 2,
        },
        revision: 9,
        source_scene_revision: 6,
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["latest"],
      report: null,
    });

    expect(model).toMatchObject({
      buildMode: "shared_domain_mesh_with_air",
      effectiveAirboxTarget: { maximum_element_size: 2e-8 },
      fallbacks: ["fallback-tetrahedralizer"],
      operationStatuses: [
        {
          kind: "tetrahedralize",
          reason: "primary operation failed",
          status: "degraded",
        },
      ],
      phases: [
        {
          detail: "Netgen rejected the volume",
          id: "tetrahedralize",
          status: "failed",
        },
      ],
      policyDiff: [{ effect: "clamped", path: "airbox_hmax", scope: "airbox" }],
      provenance: {
        buildId: "build-11",
        commandId: "command-10",
        completedAtUnixMs: 1_720_000_000_000,
        durationMs: 1250,
        geometryRealizationRevision: 8,
        meshRevision: 9,
        requestedPolicyRevision: 7,
        sourceSceneRevision: 6,
      },
      publishedResources: {
        manifest: "meshing/manifest/11",
        mesh_build_revision: 11,
        mesh_revision: 9,
        quality: "meshing/quality/11",
        realized_size_fields: "meshing/size-fields/11",
      },
      reason: "Netgen rejected the volume",
      resolvedPolicy: { airbox_grading: "geometric" },
      sourceSceneRevision: 10,
      status: "degraded",
    });
    expect(model.latestSuccess).toMatchObject({
      artifactPublished: true,
      geometryRealizationRevision: 3,
      lastSuccess: null,
      resourceRevision: 9,
      sourceSceneRevision: 2,
    });
    expect(new TextEncoder().encode(model.rawDetails.serialized).byteLength).toBeLessThanOrEqual(4_096);
    expect(model.rawDetails.serialized).toContain("activeBuild");
    expect(model.rawDetails.serialized).toContain("lastBuildSummary");
  });

  it("bounds an oversized universe report before exposing it to the panel", () => {
    const model = buildAirboxMeshBuildModel({
      current: null,
      latest: null,
      report: ({
        report: { payload: "x".repeat(5_000), status: "FAILED" },
        revision: 20,
      } as unknown) as MeshUniverseReportResource,
    });

    expect(model.status).toBe("degraded");
    expect(model.rawDetails.truncated).toBe(true);
    expect(model.rawDetails.serialized).toContain("universeReport");
    expect(new TextEncoder().encode(model.rawDetails.serialized).byteLength).toBeLessThanOrEqual(4_096);
  });

  it("enforces one aggregate raw JSON budget across every former Build-panel bypass", () => {
    const huge = "ż".repeat(5_000);
    const model = buildAirboxMeshBuildModel({
      current: ({
        active_build: { huge },
        effective_airbox_target: { huge },
        last_build_summary: { huge },
        policy_diff: [{ path: "raw", previous: { huge }, realized: { huge }, requested: { huge }, scope: "airbox" }],
        resolved_policy: { huge },
        revision: 30,
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["current"],
      latest: ({
        effective_airbox_target: { huge },
        last_success: { huge },
        revision: 29,
      } as unknown) as Parameters<typeof buildAirboxMeshBuildModel>[0]["latest"],
      report: ({ report: { huge }, revision: 30 } as unknown) as MeshUniverseReportResource,
    });

    const bytes = new TextEncoder().encode(model.rawDetails.serialized).byteLength;
    expect(bytes).toBeLessThanOrEqual(4_096);
    expect(model.rawDetails.truncated).toBe(true);
    for (const key of [
      "activeBuild",
      "currentEffectiveAirboxTarget",
      "lastBuildSummary",
      "latestEffectiveAirboxTarget",
      "latestSuccess",
      "policyDiff",
      "resolvedPolicy",
      "universeReport",
    ]) {
      expect(model.rawDetails.serialized).toContain(key);
    }
    expect(model.rawDetails.serialized).not.toContain(huge);
  });

  it("bounds a long lifecycle reason before rendering", () => {
    const reason = "backend failure ".repeat(400);
    const model = buildAirboxMeshBuildModel({
      current: ({ last_build_error: reason, revision: 31 } as unknown) as Parameters<
        typeof buildAirboxMeshBuildModel
      >[0]["current"],
      report: null,
    });

    expect(model.reason).not.toBe(reason);
    expect(new TextEncoder().encode(model.reason).byteLength).toBeLessThanOrEqual(512);
  });

  it.each([
    {
      current: {
        mesh_pipeline_status: [{ detail: "phase failed", status: "failed" }],
        revision: 12,
      },
      reason: "phase failed",
    },
    {
      current: {
        revision: 13,
        shared_domain_build_report: {
          build_mode: "shared_domain_mesh_with_air",
          degraded: true,
        },
      },
      reason: "Backend reported degraded mesh build evidence.",
    },
  ])("never reports current for failed/degraded typed build evidence", ({ current, reason }) => {
    const model = buildAirboxMeshBuildModel({
      current: (current as unknown) as Parameters<
        typeof buildAirboxMeshBuildModel
      >[0]["current"],
      report: null,
    });

    expect(model.status).toBe("degraded");
    expect(model.reason).toBe(reason);
  });

  it("keeps canonical authored policy separate from backend-effective values", () => {
    const model = buildAirboxMeshInspectorModel({
      manifest: null,
      policy: {
        config: { airbox_hmax: 8e-9, mode: "manual" },
        effective_config: { airbox_hmax: 9e-9, curvature_factor: 0.3 },
        revision: 7,
      },
      quality: null,
      report: null,
      summary: { effective_airbox_target: { maximum_element_size: 1e-8 }, revision: 8 },
    });

    expect(model.parameters.authored).toEqual({
      airbox_hmax: 8e-9,
      mode: "manual",
    });
    expect(model.parameters.effective).toMatchObject({
      airbox_hmax: 9e-9,
      curvature_factor: 0.3,
    });
    expect(model.parameters.resolvedTarget).toEqual({
      maximum_element_size: 1e-8,
    });
  });

  it("does not compare shared resource revisions with policy revisions for freshness", () => {
    const missing = buildAirboxMeshInspectorModel({
      manifest: null,
      policy: { config: null, effective_config: null, revision: 4 },
      quality: null,
      report: null,
      summary: null,
    });
    expect(missing.qualityGates).toMatchObject({
      evidence: "backend",
      reason: "Airbox-scoped quality gates are not published by the backend.",
      status: "unknown",
    });
    expect(missing.build).toMatchObject({ status: "missing" });

    const stale = buildAirboxMeshInspectorModel({
      manifest: {
        mesh_id: "mesh-4",
        mesh_name: "Shared mesh",
        mesh_parts: [part()],
        revision: 4,
        topology_fingerprint: "topology-4",
      },
      policy: { config: {}, effective_config: {}, revision: 6 },
      quality: ({ quality: { status: "pass" }, revision: 4 } as unknown) as MeshUniverseQualityResource,
      report: ({ report: { status: "complete" }, revision: 4 } as unknown) as MeshUniverseReportResource,
      summary: { revision: 4 },
    });
    expect(stale.lifecycle).toMatchObject({
      reason: "Source scene provenance is unavailable; mesh freshness cannot be verified.",
      status: "missing",
    });
  });

  it("keeps Airbox marker-zero mixed-family quality and individual gate checks scoped", () => {
    const model = buildAirboxMeshInspectorModel({
      currentSceneRevision: 21,
      manifest: {
        mesh_id: "mesh-mixed-airbox",
        mesh_name: "Shared mesh",
        mesh_parts: [part()],
        revision: 12,
        source_scene_revision: 21,
        topology_fingerprint: "topology-mixed-airbox",
      },
      policy: { config: {}, effective_config: {}, revision: 12 },
      quality: ({
        quality: {
          airbox_quality_gates: {
            checks: [
              {
                comparison: ">",
                id: "sicn_min",
                status: "pass",
                threshold: 0,
                unit: null,
                value: 0.22,
              },
              {
                comparison: ">=",
                id: "gamma_min",
                status: "unknown",
                threshold: 0.08,
                unit: null,
                value: null,
              },
            ],
            marker: 0,
            reason: "Gamma is unavailable for one element family.",
            scope: "airbox",
            source: "airbox_quality_gates.v1",
            status: "unknown",
          },
          global: {
            label: "Airbox",
            marker: 0,
            quality_by_family: {
              hex8: {
                cell_count: 3,
                gamma: {
                  reason: "Gmsh does not define gamma for hex8.",
                  status: "unavailable",
                },
                mixed_topology_scaled_jacobian: {
                  certificate_fingerprint: "sha256:certificate-hex8",
                  metric: "mixed_topology_scaled_jacobian.v1",
                  min: 0.31,
                  p05: 0.35,
                  source: "mixed_layer_topology_certificate.v1",
                },
                sicn: {
                  max: 0.91,
                  mean: 0.62,
                  min: 0.22,
                  p05: 0.24,
                  source: "gmsh",
                  status: "available",
                  threshold: 0.1,
                },
                source: "gmsh",
              },
            },
          },
        },
        revision: 12,
      } as unknown) as MeshUniverseQualityResource,
      report: null,
      summary: null,
    });

    expect(model.statistics.qualityScope).toEqual({ label: "Airbox", marker: 0 });
    expect(model.statistics.qualityByFamily[0]).toMatchObject({
      cellCount: 3,
      family: "hex8",
      gamma: {
        reason: "Gmsh does not define gamma for hex8.",
        status: "unavailable",
      },
      mixedTopologyScaledJacobian: {
        certificateFingerprint: "sha256:certificate-hex8",
        min: 0.31,
        status: "available",
      },
      sicn: { min: 0.22, p05: 0.24, status: "available" },
    });
    expect(model.qualityGates).toMatchObject({
      marker: 0,
      scope: "airbox",
      source: "airbox_quality_gates.v1",
      status: "unknown",
      checks: [
        { id: "sicn_min", status: "pass", value: 0.22 },
        { id: "gamma_min", status: "unknown", value: null },
      ],
    });
  });

  it("uses source scene provenance to mark published mesh evidence stale", () => {
    const model = buildAirboxMeshInspectorModel({
      currentSceneRevision: 7,
      manifest: {
        mesh_id: "mesh-4",
        mesh_name: "Shared mesh",
        mesh_parts: [part()],
        revision: 4,
        source_scene_revision: 6,
        topology_fingerprint: "topology-4",
      },
      policy: { config: {}, effective_config: {}, revision: 6 },
      quality: null,
      report: ({ report: { status: "complete" }, revision: 6 } as unknown) as MeshUniverseReportResource,
      summary: null,
    });

    expect(model.lifecycle.status).toBe("stale");
    expect(model.lifecycle.reason).toContain("source scene revision 6");
  });

  it("prefers manifest role and canonical carrier over marker zero heuristics", () => {
    const markerZero = part({
      id: "part:marker-zero",
      label: "Marker zero",
      role: "object",
    }) as ReturnType<typeof part> & { marker: number };
    markerZero.marker = 0;
    const canonicalCarrier = part({ id: "part:__air__", role: "carrier" });
    const roleAir = part({ id: "part:air-role", role: "air" });

    expect(findCanonicalAirboxPart([markerZero, canonicalCarrier, roleAir])?.id).toBe(
      "part:air-role",
    );
    expect(findCanonicalAirboxPart([markerZero, canonicalCarrier])?.id).toBe(
      "part:__air__",
    );
  });

  it("aggregates multiple Airbox carriers with unique node coverage", () => {
    const aggregate = aggregateAirboxMeshParts([
      part({
        boundary_face_count: 5,
        element_count: 8,
        id: "part:air-a",
        node_count: 4,
        node_start: 10,
        surface_faces: [[0, 1, 2]],
      }),
      part({
        boundary_face_count: 2,
        element_count: 4,
        id: "part:air-b",
        node_count: 4,
        node_start: 12,
        surface_faces: [[3, 4, 5], [6, 7, 8]],
      }),
      part({ id: "part:film", role: "magnetic_object" }),
    ]);

    expect(aggregate).toMatchObject({
      boundaryFaceCount: 7,
      carrierCount: 2,
      elementCount: 12,
      nodeCount: 6,
      nodeCountExact: true,
      partIds: ["part:air-a", "part:air-b"],
      surfaceFaceCount: 3,
    });
  });
  it("aggregates typed element families across Airbox carriers", () => {
    const first = part({ id: "part:air-a", element_count: 8 });
    const second = part({ id: "part:air-b", element_count: 4 });
    (first as unknown as Record<string, unknown>).element_counts_by_type = {
      pyramid5: 2,
      tet4: 6,
    };
    (second as unknown as Record<string, unknown>).element_counts_by_type = {
      pyramid5: 1,
      tet4: 3,
    };

    const model = buildAirboxMeshInspectorModel({
      manifest: {
        mesh_id: "mesh-airbox-families",
        mesh_name: "Shared mesh",
        mesh_parts: [first, second],
        revision: 10,
        topology_fingerprint: "topology-airbox-families",
      },
      policy: { config: {}, effective_config: {}, revision: 10 },
      quality: null,
      report: null,
      summary: null,
    });

    expect(model.statistics).toMatchObject({
      elementCount: 12,
      volumeElementCountScope: "airbox-parts",
    });
    expect(model.statistics.volumeElementsByType).toEqual(
      expect.arrayContaining([
        { count: 3, family: "pyramid5" },
        { count: 9, family: "tet4" },
      ]),
    );
  });
  it("exposes counts, bounds, and shared interface nodes with honest ownership", () => {
    const airboxPart = part({
      bounds_max: [2, 3, 4],
      bounds_min: [-2, -3, -4],
      boundary_face_indices: [1, 2],
      node_count: 16,
      node_indices: [0, 1, 2],
      surface_faces: [[0, 1, 2]],
    });
    (airboxPart as unknown as Record<string, unknown>).element_counts_by_type = {
      pyramid5: 4,
      tet4: 20,
    };
    const model = buildAirboxMeshInspectorModel({
      manifest: {
        mesh_id: "mesh-8",
        mesh_name: "Shared mesh",
        mesh_parts: [
          airboxPart,
        ],
        revision: 8,
        topology_fingerprint: "topology-8",
      },
      policy: { config: {}, effective_config: {}, revision: 8 },
      quality: null,
      report: ({
        report: { shared_interface_node_count: 5 },
        revision: 8,
      } as unknown) as MeshUniverseReportResource,
      summary: null,
    });

    expect(model.statistics).toMatchObject({
      boundaryFaceCount: 12,
      elementCount: 24,
      nodeCount: 16,
      pyramid5Count: 4,
      surfaceFaceCount: 1,
      tet4Count: 20,
    });
    expect(model.topology.bounds).toEqual({ max: [2, 3, 4], min: [-2, -3, -4] });
    expect(model.topology.sharedInterfaceNodes).toEqual({
      count: 5,
      label: "Shared interface nodes",
      ownership: "shared",
    });
  });

  it("uses typed shared-domain family counts as a labeled fallback when part counts are absent", () => {
    const manifest: MeshSharedDomainManifestResource = {
      mesh_id: "mesh-mixed",
      mesh_name: "Mixed mesh",
      mesh_parts: [part()],
      revision: 9,
      topology_fingerprint: "topology-mixed",
    };
    (manifest as unknown as Record<string, unknown>).element_counts_by_type = {
      pyramid5: 8,
      tet4: 40,
    };

    const model = buildAirboxMeshInspectorModel({
      manifest,
      policy: { config: {}, effective_config: {}, revision: 9 },
      quality: null,
      report: null,
      summary: null,
    });

    expect(model.statistics).toMatchObject({
      pyramid5Count: 8,
      tet4Count: 40,
      volumeElementCountScope: "shared-domain",
    });
  });

  it("marks failed build reports as degraded and preserves the direct reason", () => {
    const model = buildAirboxMeshInspectorModel({
      manifest: null,
      policy: { config: {}, effective_config: {}, revision: 2 },
      quality: null,
      report: ({
        report: { reason: "tetrahedralization failed", status: "failed" },
        revision: 2,
      } as unknown) as MeshUniverseReportResource,
      summary: null,
    });

    expect(model.build).toEqual({
      reason: "tetrahedralization failed",
      revision: 2,
      status: "degraded",
    });
  });

  it("treats airbox mesh evidence as current when validated_for_scene_revision matches currentSceneRevision (MO-11a)", () => {
    const manifest: MeshSharedDomainManifestResource = {
      mesh_id: "mesh-auto-25",
      mesh_name: "study_domain",
      mesh_parts: [part()],
      revision: 12,
      source_scene_revision: 25,
      topology_fingerprint: "fp-auto-25",
      validated_for_scene_revision: 28,
    };

    const model = buildAirboxMeshInspectorModel({
      currentSceneRevision: 28,
      manifest,
      policy: { config: {}, effective_config: {}, revision: 12 },
      quality: null,
      report: null,
      summary: null,
    });

    expect(model.lifecycle.status).toBe("current");
  });
});
