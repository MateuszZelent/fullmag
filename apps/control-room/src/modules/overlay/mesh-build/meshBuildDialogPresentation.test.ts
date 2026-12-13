import { describe, expect, it } from "vitest";

import {
  buildFemHeroCards,
  buildFemPolicyDiffRows,
  buildLiveMeshBuildProgress,
  buildTechnicalDetails,
  resolveObjectDisplayName,
} from "./meshBuildDialogPresentation";

describe("meshBuildDialogPresentation", () => {
  it("resolves human object display names instead of raw slugs", () => {
    const objects = [
      { id: "mini-buckyball-csg-mxluwmxe", name: "mini_buckyball_csg" },
    ];
    expect(resolveObjectDisplayName("mini-buckyball-csg-mxluwmxe", objects)).toBe(
      "mini_buckyball_csg",
    );
    expect(resolveObjectDisplayName(null, objects)).toBe("Selected object");
  });

  it("builds 4 high-signal Hero KPI cards without fake change counts in Effective Sizing", () => {
    const cards = buildFemHeroCards({
      currentManifest: {
        element_count: 10399,
        mesh_id: "mesh_1",
        node_count: 2085,
      },
      currentQuality: {
        quality: { gamma_min: 0.1432, sicn_p5: 0.4391 },
      },
      meshRevision: 8,
      objectDisplayName: "mini_buckyball_csg",
      objectId: "mini-buckyball-csg-mxluwmxe",
      objectPolicy: {
        config: {
          build_requested: true,
          hmax: "22e-9",
          hmin: "6e-9",
          mesh_strategy: "free_tetrahedral",
          optimize: "Netgen",
          order: 1,
        },
      },
      objects: [
        { id: "mini-buckyball-csg-mxluwmxe", name: "mini_buckyball_csg" },
      ],
      regions: [{ id: "inner_core", owner_object_id: "mini-buckyball-csg-mxluwmxe" }],
      scene: { study: { demag_enabled: true } },
      sharedPolicy: {
        config: { hmax: "25e-9", order: 1 },
      },
      universePolicy: {
        config: { airbox_hmax: "60e-9", mode: "auto", padding: [1.2e-7, 1.2e-7, 1.2e-7] },
      },
    });

    const byId = Object.fromEntries(cards.map((c) => [c.id, c]));
    expect(byId.scope).toMatchObject({
      label: "Scope",
      subline: "Single object · +1 region",
      value: "mini_buckyball_csg",
    });
    expect(byId.sizing).toMatchObject({
      label: "Effective Sizing",
      subline: "Airbox max: 60 nm",
      value: "6 nm → 22 nm",
    });
    expect(byId.sizing?.value).not.toMatch(/change/i);
    expect(byId.topology).toMatchObject({
      label: "Topology & Optimizer",
      subline: "Optimizer: Netgen",
      value: "P1 Tet4 · Free tet",
    });
    expect(byId.current).toMatchObject({
      label: "Current Mesh",
      subline: "SICN p05 0.439 · Gamma 0.143",
      value: "10,399 elems · 2,085 nodes",
    });

    // Real backend schema stores optimize as "none" | "Netgen" | "HighOrder" | "Relocate3D"
    const disabledCards = buildFemHeroCards({
      currentManifest: null,
      currentQuality: null,
      meshRevision: null,
      objectId: null,
      sharedPolicy: { config: { optimize: "none" } },
    });
    expect(
      disabledCards.find((c) => c.id === "topology")?.subline,
    ).toBe("Optimizer: Disabled");

    const highOrderCards = buildFemHeroCards({
      currentManifest: null,
      currentQuality: null,
      meshRevision: null,
      objectId: null,
      sharedPolicy: { config: { optimize: "HighOrder", order: 2 } },
    });
    expect(highOrderCards.find((c) => c.id === "topology")).toMatchObject({
      subline: "Optimizer: HighOrder",
      value: "P2 Tet10 · Free tet",
    });
  });

  it("includes shared-domain, airbox, object, and region diffs while filtering plumbing keys", () => {
    const rows = buildFemPolicyDiffRows({
      objectId: null,
      objectPolicyConfig: null,
      previousSnapshot: {
        objects: {
          slab: { hmax: "20e-9", mesh_strategy: "free_tetrahedral" },
        },
        regions: {
          inner_core: { realization_policy: "project" },
        },
        shared_domain: { build_requested: false, hmax: "22e-9" },
        universe: { mode: "auto", padding: [1e-7, 1e-7, 1e-7] },
      },
      sceneObjects: [
        {
          id: "slab",
          mesh_config: { hmax: "12e-9", mesh_strategy: "swept_hex" },
          name: "Thin Slab",
        },
      ],
      sceneRegions: [
        {
          name: "Inner Core",
          realization_policy: "conformal",
          region_id: "inner_core",
        },
      ],
      sharedPolicyConfig: { build_requested: true, hmax: "18e-9" },
      universePolicyConfig: { mode: "auto", padding: [1e-7, 1e-7, 1e-7] },
    });

    expect(
      rows.map((r) => [r.scope, r.scopeLabel, r.path, r.impact]),
    ).toEqual([
      ["shared-domain", "Shared domain", "hmax", "resolution"],
      ["object", "Thin Slab", "hmax", "resolution"],
      ["object", "Thin Slab", "mesh_strategy", "topology"],
      ["region", "Inner Core", "realization_policy", "region"],
    ]);
  });

  it("summarizes live build progress and technical details without unknown placeholders", () => {
    const progress = buildLiveMeshBuildProgress({
      mesh_pipeline_status: [
        { id: "queued", status: "completed" },
        { id: "scene_snapshot", status: "completed" },
        {
          detail: "Meshing volume cells",
          id: "gmsh_meshing",
          progress_percent: 55,
          status: "running",
        },
      ],
    });
    expect(progress).toMatchObject({
      activePhaseLabel: "Gmsh Meshing",
      completedCount: 2,
      detail: "Meshing volume cells",
      percent: 55,
      totalCount: 10,
    });

    const details = buildTechnicalDetails({
      commandId: "mesh.build-selected",
      hasBaselinePolicy: false,
      manifest: { mesh_id: "mesh_99" },
      meshRevision: 4,
      objectId: "mini-buckyball-csg-mxluwmxe",
      sceneRevision: 15,
    });
    expect(details).toEqual([
      { label: "Command", value: "mesh.build-selected" },
      { label: "Target", value: "object:mini-buckyball-csg-mxluwmxe" },
      { label: "Mesh ID", value: "mesh_99" },
      { label: "Mesh revision", value: "Rev 4" },
      { label: "Scene revision", value: "Rev 15" },
      { label: "Policy baseline", value: "No prior build baseline" },
    ]);
  });
});
