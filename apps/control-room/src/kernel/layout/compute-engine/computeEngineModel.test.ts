import { describe, expect, it } from "vitest";

import {
  applyGroupRouting,
  applyRoutingPreset,
  createDefaultRemoteEnginePolicy,
  describeHandoff,
  detectActivePreset,
  extractStudyDagStages,
  FALLBACK_STAGE_CATALOG,
  formatMinutesAsLabel,
  groupCatalogStages,
  RESERVED_DURATION_PRESETS,
  resolveEffectiveTarget,
  summarizeActiveComputeChip,
  validateGpuPartitionChoice,
} from "./computeEngineModel";

describe("computeEngineModel", () => {
  it("exposes all 19 canonical compute stage types and 14 pipeline config nodes", () => {
    expect(FALLBACK_STAGE_CATALOG.compute_stages).toHaveLength(19);
    expect(FALLBACK_STAGE_CATALOG.pipeline_input_nodes).toHaveLength(14);
    expect(FALLBACK_STAGE_CATALOG.groups).toHaveLength(4);
    const kinds = new Set(FALLBACK_STAGE_CATALOG.compute_stages.map((s) => s.stage_kind));
    expect(kinds.size).toBe(19);
  });

  it("applies presets, group bulk updates, and per-stage overrides cleanly", () => {
    const initial = createDefaultRemoteEnginePolicy();
    expect(detectActivePreset(initial, FALLBACK_STAGE_CATALOG)).toBe("all-local");

    const hybrid = applyRoutingPreset(initial, "hybrid-spectral", FALLBACK_STAGE_CATALOG);
    expect(detectActivePreset(hybrid, FALLBACK_STAGE_CATALOG)).toBe("hybrid-spectral");
    expect(hybrid.stage_kind_routes.mesh).toBe("local");
    expect(hybrid.stage_kind_routes.relax).toBe("local");
    expect(hybrid.stage_kind_routes.run).toBe("pcss_reserved");
    expect(hybrid.stage_kind_routes.eigenmodes).toBe("pcss_per_compute");

    const groupUpdated = applyGroupRouting(
      initial,
      "spectral_modal_nonlinear",
      "pcss_reserved",
      FALLBACK_STAGE_CATALOG,
    );
    expect(groupUpdated.stage_kind_routes.eigenmodes).toBe("pcss_reserved");
    expect(groupUpdated.stage_kind_routes.floquet_stability).toBe("pcss_reserved");
    expect(groupUpdated.stage_kind_routes.mesh).toBe("local");

    const overridden = {
      ...hybrid,
      stage_overrides: { "stage-eig-1": "local" as const },
    };
    expect(resolveEffectiveTarget(overridden, "stage-eig-1", "eigenmodes")).toEqual({
      target: "local",
      overridden: true,
    });
    expect(resolveEffectiveTarget(overridden, "stage-eig-2", "eigenmodes")).toEqual({
      target: "pcss_per_compute",
      overridden: false,
    });
  });

  it("enforces forced GPU fail-closed partition rule", () => {
    expect(validateGpuPartitionChoice("gpu", "proxima")).toBeNull();
    expect(validateGpuPartitionChoice("gpu", "proxima-cpu")).toMatch(/proxima/i);
    expect(validateGpuPartitionChoice("gpu", "standard")).toMatch(/proxima/i);
    expect(validateGpuPartitionChoice("cpu", "standard")).toBeNull();
    expect(validateGpuPartitionChoice("auto", "proxima-cpu")).toBeNull();
  });

  it("covers 30m to 7d (168:00:00) reserved duration presets", () => {
    expect(RESERVED_DURATION_PRESETS[0]?.minutes).toBe(30);
    expect(RESERVED_DURATION_PRESETS[RESERVED_DURATION_PRESETS.length - 1]?.minutes).toBe(10080);
    expect(formatMinutesAsLabel(30)).toBe("30m (00:30:00)");
    expect(formatMinutesAsLabel(10080)).toBe("7d (168:00:00)");
  });

  it("computes zero-home-bounce handoffs between consecutive PCSS stages", () => {
    const meshToRemote = describeHandoff("local", "pcss_reserved", "mesh", "smart_sync");
    expect(meshToRemote.direction).toBe("local_to_remote");
    expect(meshToRemote.label).toContain("node_indexing_sha256");

    const warmToWarm = describeHandoff("pcss_reserved", "pcss_reserved", "run", "smart_sync");
    expect(warmToWarm.zeroBounce).toBe(true);
    expect(warmToWarm.direction).toBe("remote_to_remote_same_worker");

    const remoteToPool = describeHandoff("pcss_reserved", "pcss_per_compute", "run", "smart_sync");
    expect(remoteToPool.zeroBounce).toBe(true);
    expect(remoteToPool.direction).toBe("remote_to_remote_lustre_cas");
  });

  it("extracts compute stages from scene study_pipeline and filters out pipeline input config nodes", () => {
    const stages = extractStudyDagStages({
      study_pipeline: {
        nodes: [
          { id: "set-b", stage_kind: "set_field", label: "Set B_ext" },
          { id: "rel-1", stage_kind: "relax", label: "Relax 1" },
          { id: "eig-1", stage_kind: "eigenmodes", label: "Eigenmodes" },
        ],
      },
    });
    expect(stages.map((s) => s.stage_kind)).toEqual(["relax", "eigenmodes"]);
  });

  it("keeps header chip purely local when MicroLab is disabled", () => {
    const hybrid = applyRoutingPreset(
      createDefaultRemoteEnginePolicy(),
      "hybrid-spectral",
      FALLBACK_STAGE_CATALOG,
    );
    expect(summarizeActiveComputeChip(false, false, hybrid, null)).toEqual({
      label: "Local · Auto",
      tone: "local",
    });
    expect(summarizeActiveComputeChip(true, false, hybrid, null)).toEqual({
      label: "PCSS · Sign in",
      tone: "warn",
    });
    expect(summarizeActiveComputeChip(true, true, hybrid, "PCSS 4h")).toEqual({
      label: "Hybrid · PCSS 4h",
      tone: "hybrid",
    });
  });

  it("filters canonical catalog across all 4 stage families", () => {
    const filtered = groupCatalogStages(FALLBACK_STAGE_CATALOG, "floquet");
    const matching = filtered.flatMap((g) => g.stages.map((s) => s.stage_kind));
    expect(matching).toEqual(["floquet_stability"]);
  });
});
