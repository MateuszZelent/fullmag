import { describe, expect, it } from "vitest";

import {
  buildFemHeroCards,
  buildFemPolicyDiffRows,
  buildLiveMeshBuildProgress,
  buildTechnicalDetails,
  resolveObjectDisplayName,
  resolveSceneObjectMeshConfig,
} from "./meshBuildDialogPresentation";
import { formatPolicyValue } from "./MeshBuildParameterDiff";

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

  it("shows imported mesh topology and sizing as file-owned", () => {
    const cards = buildFemHeroCards({
      currentManifest: null,
      currentQuality: null,
      meshRevision: null,
      objectId: null,
      scene: {
        study: {
          shared_domain_mesh_source: { kind: "explicit" },
          fem_geometry_order: "quadratic",
          fem_magnetization_order: 2,
        },
      },
      sharedPolicy: { config: { hmax: "22e-9", optimize: "Netgen" } },
    });
    expect(cards.find((card) => card.id === "sizing")).toMatchObject({ value: "From file" });
    expect(cards.find((card) => card.id === "topology")).toMatchObject({
      subline: "Preserved from file", value: "Imported topology",
    });
  });

  it.each([
    ["quadratic", 2, "Geometry P2 · Magnetization P2"],
    ["linear", 2, "Geometry P1 · Magnetization P2"],
    ["auto", 1, "Geometry auto · Magnetization P1"],
    [undefined, 2, "Magnetization P2"],
    ["quadratic", undefined, "Geometry P2"],
  ] as const)("separates Tet4 from geometry %s and magnetization %s", (geometry, field, summary) => {
    const cards = buildFemHeroCards({
      currentManifest: null,
      currentQuality: null,
      meshRevision: null,
      objectId: null,
      scene: { study: { fem_geometry_order: geometry, fem_magnetization_order: field } },
      sharedPolicy: { config: { order: 1, optimize: "Netgen" } },
    });
    expect(cards.find((card) => card.id === "topology")).toMatchObject({
      label: "Topology · Optimizer: Netgen",
      subline: summary,
      value: "Tet4 · Free tet",
    });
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

  it("reads object_mesh/mesh_override overrides, summarizes heterogeneous mixed strategies, and formats size_fields cleanly (MO-7a/b)", () => {
    const objHex = {
      id: "bottom-fm",
      name: "bottom_fm",
      object_mesh: { hmax: 6e-9, mesh_strategy: "swept_hex", through_thickness_elements: 2 },
    };
    const objFree = {
      id: "top-fm",
      name: "top_fm",
      mesh_override: { hmax: 16e-9, mesh_strategy: "free_tetrahedral" },
    };
    expect(resolveSceneObjectMeshConfig(objHex)).toEqual(objHex.object_mesh);
    expect(resolveSceneObjectMeshConfig(objFree)).toEqual(objFree.mesh_override);

    const mixedCards = buildFemHeroCards({
      currentManifest: null,
      currentQuality: null,
      meshRevision: null,
      objectId: null,
      objects: [objHex, objFree],
      sharedPolicy: { config: { order: 1 } },
    });
    expect(mixedCards.find((c) => c.id === "topology")?.value).toBe(
      "P1 Mixed · Swept hex + Free tet",
    );

    const prismThinCards = buildFemHeroCards({
      currentManifest: null,
      currentQuality: null,
      meshRevision: null,
      objectId: null,
      objects: [
        { id: "bottom-fm", object_mesh: { mesh_strategy: "swept_prism" } },
        { id: "top-fm", object_mesh: { mesh_strategy: "thin_film_tetrahedral" } },
      ],
      sharedPolicy: { config: { order: 1 } },
    });
    expect(prismThinCards.find((c) => c.id === "topology")?.value).toBe(
      "P1 Mixed · Swept prism + Thin-film tet",
    );

    const diffRows = buildFemPolicyDiffRows({
      objectId: null,
      objectPolicyConfig: null,
      previousSnapshot: null,
      sceneObjects: [objHex, objFree],
      sceneRegions: [],
      sharedPolicyConfig: {
        size_fields: [{ kind: "box", v_in: 3e-9, v_out: 18e-9 }],
      },
      universePolicyConfig: null,
    });
    expect(diffRows.some((r) => r.scope === "object" && r.scopeLabel === "bottom_fm" && r.path === "mesh_strategy")).toBe(true);
    const sizeFieldRow = diffRows.find((r) => r.path === "size_fields");
    expect(sizeFieldRow).toBeDefined();
    expect(sizeFieldRow?.impact).toBe("resolution");
    expect(formatPolicyValue("size_fields", sizeFieldRow!.draftValue)).toBe("1 field (Box)");
    expect(formatPolicyValue("size_fields", "[]")).toBe("None");
  });

  it("diffs backend array-shaped canonical_policy_snapshot.objects and .regions on rebuild without bogus identity or empty-array rows (MO-7b)", () => {
    // Case 1: previous snapshot has empty objects: [] and regions: [] -> adding size_fields & region policy on rebuild
    const addedRows = buildFemPolicyDiffRows({
      objectId: null,
      objectPolicyConfig: null,
      previousSnapshot: {
        objects: [],
        regions: [],
        shared_domain: { hmax: 18e-9, size_fields: [] },
        universe: { mode: "auto" },
      },
      sceneObjects: [
        {
          id: "bottom-fm-1",
          name: "bottom_fm",
          object_mesh: {
            mesh_strategy: "swept_hex",
            size_fields: [{ kind: "box", v_in: 3e-9, v_out: 18e-9 }],
          },
        },
      ],
      sceneRegions: [
        {
          mesh_policy: { maximum_element_size: 2.6e-9 },
          name: "Center Graded",
          realization_policy: "project",
          region_id: "center_graded",
        },
      ],
      sharedPolicyConfig: { hmax: 18e-9 },
      universePolicyConfig: { mode: "auto" },
    });

    expect(
      addedRows.map((r) => [r.scope, r.scopeLabel, r.path, r.state]),
    ).toEqual([
      ["object", "bottom_fm", "mesh_strategy", "added"],
      ["object", "bottom_fm", "size_fields", "added"],
      ["region", "Center Graded", "maximum_element_size", "added"],
      ["region", "Center Graded", "realization_policy", "added"],
    ]);

    // Case 2: previous snapshot has populated per_geometry & object_regions arrays -> strategy change & no bogus geometry/object_id/[] rows
    const changedRows = buildFemPolicyDiffRows({
      objectId: null,
      objectPolicyConfig: null,
      previousSnapshot: {
        objects: [
          {
            geometry: "bottom_fm",
            geometry_name: "bottom_fm",
            mesh_strategy: "free_tetrahedral",
            object_id: "bottom-fm-1",
            object_name: "bottom_fm",
            size_fields: [],
          },
        ],
        regions: [
          {
            mesh_policy: { maximum_element_size: 4e-9 },
            owner_geometry_name: "bottom_fm",
            owner_object: "bottom-fm-1",
            realization_policy: "conformal",
            region_id: "center_graded",
          },
        ],
        shared_domain: { hmax: 18e-9 },
        universe: { mode: "auto" },
      },
      sceneObjects: [
        {
          id: "bottom-fm-1",
          name: "bottom_fm",
          object_mesh: {
            mesh_strategy: "swept_prism",
          },
        },
      ],
      sceneRegions: [
        {
          mesh_policy: { maximum_element_size: 2.6e-9 },
          name: "Center Graded",
          realization_policy: "project",
          region_id: "center_graded",
        },
      ],
      sharedPolicyConfig: { hmax: 18e-9 },
      universePolicyConfig: { mode: "auto" },
    });

    expect(
      changedRows.map((r) => [r.scope, r.scopeLabel, r.path, r.state]),
    ).toEqual([
      ["object", "bottom_fm", "mesh_strategy", "changed"],
      ["region", "Center Graded", "maximum_element_size", "changed"],
      ["region", "Center Graded", "realization_policy", "changed"],
    ]);
  });
});
