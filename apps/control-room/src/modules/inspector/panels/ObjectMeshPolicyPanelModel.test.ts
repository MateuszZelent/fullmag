import { describe, expect, it } from "vitest";

import type { MeshObjectConfigResource } from "@/kernel/api/apiTypes";
import { shellExtent, shellZones } from "@/shared/domain/mesh/woodpileShell";

import {
  buildObjectMeshPolicyReplaceRequest,
  clearObjectMeshStrategyFromConfig,
  defaultObjectMeshPolicyResource,
  draftFromObjectMeshPolicyResource,
  draftIdentityKeyForObjectMeshPolicyResource,
  draftKeyForObjectMeshPolicyResource,
  formatObjectMeshPolicyConfig,
  objectMeshPolicyDraftDirty,
  objectMeshPolicyJsonError,
  updateObjectMeshPolicyDraft,
  resolveObjectMeshTopologyCapabilities,
  validateObjectMeshTopologyCapabilities,
} from "./ObjectMeshPolicyPanelModel";

function objectMeshPolicyDraft(
  patch: Partial<ReturnType<typeof draftFromObjectMeshPolicyResource>>,
) {
  return updateObjectMeshPolicyDraft(
    draftFromObjectMeshPolicyResource(defaultObjectMeshPolicyResource("free-layer")),
    patch,
  );
}

describe("ObjectMeshPolicyPanelModel", () => {
  const shell = {
    kind: "woodpile_shell",
    params: {
      cap_start: 1.9e-6, cap_maximum_element_size: 78e-9, transition_distance: 160e-9,
      grading_half_size: [2155e-9, 2155e-9, 1616e-9], interface_tolerance: 4e-9,
    },
  };
  const sizes = { minimum_element_size: "2.5e-8", maximum_element_size: "1e-7" };
  it.each([
    [{ splits: 0, outside_xy: 2e-6 }, "splits"],
    [{ splits: 1.5, outside_xy: 2e-6 }, "splits"],
    [{ splits: 1, outside_xy: 0 }, "outside_xy"],
    [{ splits: 1, bounds: [[2, 0, 0], [1, 0, 0]] }, "bounds"],
    [{ splits: 1, outside_xy: 2e-6, bounds: [[0, 0, 0], [1, 0, 0]] }, "exactly one"],
    [{ splits: 1, outside_xy: 2e-6, priority_ramp: [2, 1] }, "priority_ramp"],
    [{ splits: 1, outside_xy: 2e-6, new_option: 1 }, "new_option"],
  ])("rejects an invalid shell region in the same JSON and Apply path (%j)", (params, error) => {
    const configText = JSON.stringify({ ...sizes, operations: [shell, { kind: "refine_region", params }] });
    const draft = objectMeshPolicyDraft({ present: true, configText });
    expect(buildObjectMeshPolicyReplaceRequest(draft)).toMatchObject({ error: expect.stringContaining(error) });
  });

  it("reads transformed layers in a Difference and clips the preview to the actual extents", () => {
    const rod = { geometry_kind: "Woodpile", geometry_params: {
      layers: 1, rods_per_layer: 1, radius: 155e-9, half_height: 380e-9, pitch: 1e-6, length: 2e-6,
    } };
    const stack = { geometry_kind: "Union", geometry_params: {
      a: { geometry_kind: "Translate", geometry_params: { base: rod, by: [2e-6, 0, 0] } },
      b: { geometry_kind: "Transform", geometry_params: { child: rod, translation: [2e-6, 0, 350e-9],
        rotation_quat: [0, 0, Math.SQRT1_2, Math.SQRT1_2] } },
    } };
    const box = shellExtent({ geometry_kind: "Difference", geometry_params: { base: stack, tool: stack } });
    expect(box).toBeTruthy();
    const zones = shellZones({ profile: { ...shell.params, grading_half_size: [3e-6, 1e-6, 1e-6] },
      regions: [{ outside_xy: 2e-6, splits: 2 }] }, box!, 1);
    expect(zones.boxes).toHaveLength(1);
    expect(zones.boxes[0].center[0]).toBeCloseTo(2.5e-6, 15);
    expect(zones.boxes[0].center[2]).toBeCloseTo(175e-9, 15);
    expect(zones.boxes[0].size[0]).toBeCloseTo(1e-6, 15);
  });

  it("preserves a shell override on an inherited policy without injecting mesh defaults", () => {
    const configText = JSON.stringify({ ...sizes, mode: "custom", operations: [shell] });
    const draft = objectMeshPolicyDraft({ present: true, configText });
    expect(JSON.parse(draft.configText)).toEqual(JSON.parse(configText));
    expect(buildObjectMeshPolicyReplaceRequest(draft)).toMatchObject({ request: { config: JSON.parse(configText) } });
  });

  it("guards shell limits, shape and sequence without intercepting legacy operations", () => {
    const issue = (operations: unknown[], options = {}) =>
      objectMeshPolicyJsonError(JSON.stringify({ ...sizes, operations, ...options }));
    expect(issue([{ kind: "refine" }])).toBeNull();
    expect(issue([shell])).toBeNull();
    expect(issue([shell, shell])).toContain("refine_region");
    expect(issue([{ kind: "refine_region" }])).toContain("woodpile_shell");
    expect(issue([{ ...shell, enabled: false }])).toContain("enabled");
    expect(issue([{ ...shell, params: { ...shell.params, grading_half_size: [1, 2] } }])).toContain("grading_half_size");
    expect(issue([shell], { maximum_element_size: "4e-8" })).toContain("cap_maximum_element_size");
    expect(issue([shell], { size_fields: [{ kind: "Box" }] })).toContain("size_fields");
    expect(issue([shell], { growth_rate: "", size_fields: [], build_requested: false })).toBeNull();
  });

  it("enables exact layered prism only when every canonical capability is executable", () => {
    const enabled = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "validated" },
        "mesh.exact_layer_count": {
          status: "production_executable",
          supported_layer_counts: [1, 2, 3],
        },
        "mesh.swept.prism": { status: "production_executable" },
        "mesh.transition.pyramid_tet": { status: "validated" },
      },
    });

    expect(enabled.layeredPrism).toMatchObject({
      enabled: true,
      status: "production_executable",
    });
    expect(enabled.sweptHex).toMatchObject({ enabled: false, status: "unsupported" });

    const semanticOnly = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "semantic_only" },
        "mesh.swept.prism": { status: "validated" },
        "mesh.transition.pyramid_tet": { status: "validated" },
        "mesh.exact_layer_count": { status: "validated" },
      },
    });
    expect(semanticOnly.layeredPrism).toMatchObject({
      enabled: false,
      status: "semantic_only",
    });
  });

  it("fails closed when executable exact-layer capability omits machine-readable layer counts", () => {
    const capabilities = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "validated" },
        "mesh.swept.prism": { status: "validated" },
        "mesh.transition.pyramid_tet": { status: "validated" },
        "mesh.exact_layer_count": { status: "validated" },
      },
    });

    expect(capabilities.layeredPrism).toMatchObject({
      enabled: false,
      status: "invalid_scope",
    });
    expect(capabilities.layeredPrism.reason).toContain("supported_layer_counts");
  });

  it("preserves production-executable status when every layered-prism input is production-executable", () => {
    const capabilities = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "production_executable" },
        "mesh.swept.prism": { status: "production_executable" },
        "mesh.transition.pyramid_tet": { status: "production_executable" },
        "mesh.exact_layer_count": {
          status: "production_executable",
          supported_layer_counts: [1, 2, 3],
        },
      },
    });

    expect(capabilities.layeredPrism).toMatchObject({
      enabled: true,
      status: "production_executable",
    });
  });

  it("reports validated only when every layered-prism input is validated", () => {
    const capabilities = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "validated" },
        "mesh.swept.prism": { status: "validated" },
        "mesh.transition.pyramid_tet": { status: "validated" },
        "mesh.exact_layer_count": {
          status: "validated",
          supported_layer_counts: [1, 2, 3],
        },
      },
    });

    expect(capabilities.layeredPrism).toMatchObject({
      enabled: true,
      status: "validated",
    });
  });

  it("rejects a persisted exact prism draft when current capabilities are not executable", () => {
    const capabilities = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "semantic_only" },
        "mesh.swept.prism": { status: "validated" },
        "mesh.transition.pyramid_tet": { status: "validated" },
        "mesh.exact_layer_count": { status: "validated" },
      },
    });
    const draft = objectMeshPolicyDraft({
      exactLayerCount: "true",
      meshStrategy: "swept_prism",
      present: true,
      topology: "prismatic",
      transitionPolicy: "pyramid_to_tetrahedra",
    });

    expect(validateObjectMeshTopologyCapabilities(draft, capabilities)).toContain(
      "mesh.topology.mixed_p1",
    );
  });

  it("rejects exact prism intent injected only through Advanced JSON", () => {
    const capabilities = resolveObjectMeshTopologyCapabilities(null);
    const draft = objectMeshPolicyDraft({
      configText: JSON.stringify({
        exact_layer_count: true,
        mesh_strategy: "swept_prism",
        topology: "prismatic",
      }),
      exactLayerCount: "",
      meshStrategy: "",
      present: true,
      topology: "",
    });

    expect(validateObjectMeshTopologyCapabilities(draft, capabilities)).toContain(
      "not advertised",
    );
  });

  it("rejects an Advanced JSON prism layer count outside capability scope", () => {
    const capabilities = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "validated" },
        "mesh.swept.prism": { status: "validated" },
        "mesh.transition.pyramid_tet": { status: "validated" },
        "mesh.exact_layer_count": {
          status: "validated",
          supported_layer_counts: [1, 2, 3],
        },
      },
    });
    const draft = objectMeshPolicyDraft({
      configText: JSON.stringify({
        element_family: "prism",
        exact_layer_count: true,
        mesh_strategy: "swept_prism",
        through_thickness_elements: 4,
        topology: "prismatic",
      }),
      exactLayerCount: "",
      meshStrategy: "",
      present: true,
      throughThicknessElements: "",
      topology: "",
    });

    expect(validateObjectMeshTopologyCapabilities(draft, capabilities)).toBe(
      "Exact layered prism supports 1, 2, 3 through-thickness elements.",
    );
  });

  it("validates the effective layer count after structured controls override Advanced JSON", () => {
    const capabilities = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "validated" },
        "mesh.swept.prism": { status: "validated" },
        "mesh.transition.pyramid_tet": { status: "validated" },
        "mesh.exact_layer_count": {
          status: "validated",
          supported_layer_counts: [1, 2, 3],
        },
      },
    });
    const draft = objectMeshPolicyDraft({
      configText: JSON.stringify({
        mesh_strategy: "swept_prism",
        through_thickness_elements: 4,
      }),
      meshStrategy: "swept_prism",
      throughThicknessElements: "2",
    });

    expect(validateObjectMeshTopologyCapabilities(draft, capabilities)).toBeNull();
  });

  it("ignores stale Advanced JSON layers after switching to free tetrahedral", () => {
    const capabilities = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "validated" },
        "mesh.swept.prism": { status: "validated" },
        "mesh.transition.pyramid_tet": { status: "validated" },
        "mesh.exact_layer_count": {
          status: "validated",
          supported_layer_counts: [1, 2, 3],
        },
      },
    });
    const draft = objectMeshPolicyDraft({
      configText: JSON.stringify({
        mesh_strategy: "swept_prism",
        through_thickness_elements: 4,
      }),
      meshStrategy: "free_tetrahedral",
      present: true,
      throughThicknessElements: "",
    });

    expect(validateObjectMeshTopologyCapabilities(draft, capabilities)).toBeNull();
  });

  it("formats nullable backend config as an editable object draft", () => {
    expect(formatObjectMeshPolicyConfig(null)).toBe("{}");
    expect(
      formatObjectMeshPolicyConfig({
        curvature_factor: 0.3,
        maximum_element_size: 5e-9,
      }),
    ).toContain("\"maximum_element_size\": 5e-9");
  });

  it("creates drafts and stable keys from the backend object policy resource", () => {
    const absent = defaultObjectMeshPolicyResource("free-layer");
    const present = {
      config: {
        algorithm_2d: 6,
        algorithm_3d: 10,
        boundary_layer_count: 3,
        boundary_layer_stretching: 1.2,
        boundary_layer_target_curve_selectors: [
          { geometry: "free-layer", mode: "all_boundary_curves" },
        ],
        boundary_layer_target_curve_tags: [11, 12],
        boundary_layer_target_surface_selectors: [
          { geometry: "free-layer", mode: "all_boundary_surfaces" },
        ],
        boundary_layer_target_surface_tags: [7, 8],
        boundary_layer_thickness: 2e-9,
        corner_transition_distance: "airbox_boundary",
        compute_quality: true,
        edge_transition_distance: "airbox_boundary",
        maximum_element_size: 5e-9,
        minimum_element_size: 1e-9,
        mesh_strategy: "swept_prism",
        topology: "prismatic",
        exact_layer_count: true,
        transition_policy: "pyramid_to_tetrahedra",
        optimize: "Netgen",
        optimize_iterations: 2,
        per_element_quality: false,
        source: "mesh.msh",
        smoothing_steps: 4,
        sweep_face_meshing: "triangular",
        through_thickness_distribution: "fixed",
        through_thickness_elements: 1,
        transition_distance: "airbox_boundary",
      },
      object_id: "free-layer",
      revision: 7,
    };

    expect(draftFromObjectMeshPolicyResource(absent)).toMatchObject({
      configText: "{}",
      present: false,
    });
    expect(draftFromObjectMeshPolicyResource(present)).toMatchObject({
      algorithm2d: "6",
      algorithm3d: "10",
      boundaryLayerCount: "3",
      boundaryLayerStretching: "1.2",
      boundaryLayerTargetCurveSelectors:
        '[\n  {\n    "geometry": "free-layer",\n    "mode": "all_boundary_curves"\n  }\n]',
      boundaryLayerTargetCurveTags: "11, 12",
      boundaryLayerTargetSurfaceSelectors:
        '[\n  {\n    "geometry": "free-layer",\n    "mode": "all_boundary_surfaces"\n  }\n]',
      boundaryLayerTargetSurfaceTags: "7, 8",
      boundaryLayerThickness: "2e-9",
      cornerTransitionDistance: "airbox_boundary",
      computeQuality: "true",
      edgeTransitionDistance: "airbox_boundary",
      meshStrategy: "swept_prism",
      topology: "prismatic",
      exactLayerCount: "true",
      transitionPolicy: "pyramid_to_tetrahedra",
      minimumElementSize: "1e-9",
      optimize: "Netgen",
      optimizeIterations: "2",
      perElementQuality: "false",
      present: true,
      source: "mesh.msh",
      smoothingSteps: "4",
      sweepFaceMeshing: "triangular",
      throughThicknessDistribution: "fixed",
      throughThicknessElements: "1",
      transitionDistance: "airbox_boundary",
    });
    expect(draftKeyForObjectMeshPolicyResource("free-layer", present)).toContain(
      "free-layer:7:",
    );
    expect(draftIdentityKeyForObjectMeshPolicyResource("free-layer")).toBe(
      "free-layer",
    );
  });

  it("exports the complete canonical exact layered prism preset", () => {
    const result = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText: "{}",
      present: true,
      maximumElementSize: "3e-9",
      minimumElementSize: "1e-9",
      meshStrategy: "swept_prism",
      throughThicknessElements: "1",
    }));

    expect(result).toMatchObject({
      request: {
        config: {
          maximum_element_size: 3e-9,
          minimum_element_size: 1e-9,
          mesh_strategy: "swept_prism",
          topology: "prismatic",
          element_family: "prism",
          exact_layer_count: true,
          order: 1,
          sweep_direction: "auto",
          sweep_face_meshing: "triangular",
          through_thickness_distribution: "fixed",
          through_thickness_element_ratio: 1,
          transition_policy: "pyramid_to_tetrahedra",
          through_thickness_elements: 1,
          through_thickness_symmetric: false,
        },
      },
    });
  });

  it("rejects exact layered prism exports outside the qualified 1..3 layer scope", () => {
    const result = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText: "{}",
      meshStrategy: "swept_prism",
      present: true,
      throughThicknessElements: "4",
    }));

    expect(result).toEqual({
      error: "Exact layered prism supports 1, 2, or 3 through-thickness elements.",
    });
  });

  it("preserves a complete raw prism tuple when structured controls are blank", () => {
    const rawConfig = {
      mesh_strategy: "swept_prism",
      topology: "prismatic",
      element_family: "prism",
      order: 1,
      sweep_direction: "y",
      sweep_face_meshing: "triangular",
      through_thickness_distribution: "geometric",
      through_thickness_element_ratio: 1.25,
      through_thickness_elements: 2,
      through_thickness_symmetric: true,
      transition_policy: "pyramid_to_tetrahedra",
      exact_layer_count: true,
    };

    const result = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText: JSON.stringify(rawConfig),
      exactLayerCount: "",
      meshStrategy: "",
      order: "",
      sweepFaceMeshing: "",
      throughThicknessDistribution: "",
      throughThicknessElementRatio: "",
      throughThicknessElements: "",
      throughThicknessSymmetric: "",
      topology: "",
      transitionPolicy: "",
      present: true,
    }));

    expect(result).toMatchObject({ request: { config: rawConfig } });
  });

  it("removes the raw layered strategy after selecting inherited", () => {
    const configText = clearObjectMeshStrategyFromConfig(
      JSON.stringify({
        maximum_element_size: 5e-9,
        mesh_strategy: "swept_prism",
        topology: "prismatic",
        exact_layer_count: true,
      }),
    );

    const result = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText,
      meshStrategy: "",
      present: true,
    }));

    expect(result).toMatchObject({ request: { config: {} } });
    expect(result).not.toHaveProperty("request.config.mesh_strategy");
    expect(result).not.toHaveProperty("request.config.topology");
    expect(result).not.toHaveProperty("request.config.exact_layer_count");
  });

  it("rejects per-object imported mesh sources from structured and Advanced JSON input", () => {
    const expected = {
      error:
        "Per-object mesh source is unavailable; use the study-level imported mesh route.",
    };
    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        configText: "{}",
        present: true,
        source: "object.mesh",
      })),
    ).toEqual(expected);
    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        configText: JSON.stringify({ source: "object.mesh" }),
        present: true,
      })),
    ).toEqual(expected);
  });

  it("normalizes contradictory exact prism controls to the approved preset", () => {
    const result = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText: "{}",
      exactLayerCount: "false",
      meshStrategy: "swept_prism",
      order: "2",
      present: true,
      sweepFaceMeshing: "quadrilateral",
      throughThicknessDistribution: "exponential",
      throughThicknessElementRatio: "2",
      throughThicknessElements: "3",
      throughThicknessSymmetric: "true",
      topology: "tetrahedral",
      transitionPolicy: "reject",
    }));

    expect(result).toMatchObject({
      request: {
        config: {
          element_family: "prism",
          exact_layer_count: true,
          mesh_strategy: "swept_prism",
          order: 1,
          sweep_direction: "auto",
          sweep_face_meshing: "triangular",
          through_thickness_distribution: "fixed",
          through_thickness_element_ratio: 2,
          through_thickness_elements: 3,
          through_thickness_symmetric: true,
          topology: "prismatic",
          transition_policy: "pyramid_to_tetrahedra",
        },
      },
    });

    const hexResult = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText: "{}",
      exactLayerCount: "false",
      meshStrategy: "swept_hex",
      order: "2",
      present: true,
      sweepFaceMeshing: "triangular",
      throughThicknessDistribution: "exponential",
      throughThicknessElementRatio: "1.5",
      throughThicknessElements: "2",
      throughThicknessSymmetric: "true",
      topology: "tetrahedral",
      transitionPolicy: "reject",
    }));
    expect(hexResult).toMatchObject({
      request: {
        config: {
          element_family: "hex",
          exact_layer_count: true,
          mesh_strategy: "swept_hex",
          order: 1,
          sweep_direction: "auto",
          sweep_face_meshing: "quadrilateral",
          through_thickness_distribution: "exponential",
          through_thickness_element_ratio: 1.5,
          through_thickness_elements: 2,
          through_thickness_symmetric: true,
          topology: "hexahedral",
          transition_policy: "pure_hex",
        },
      },
    });
  });

  it("exports free tetrahedral without topology or stale layered policy fields", () => {
    const result = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText: JSON.stringify({
        element_family: "prism",
        exact_layer_count: true,
        sweep_direction: "auto",
        topology: "prismatic",
        transition_policy: "pyramid_to_tetrahedra",
      }),
      exactLayerCount: "true",
      meshStrategy: "free_tetrahedral",
      order: "1",
      present: true,
      sweepFaceMeshing: "triangular",
      throughThicknessDistribution: "fixed",
      throughThicknessElementRatio: "1",
      throughThicknessElements: "1",
      throughThicknessSymmetric: "false",
      topology: "tetrahedral",
      transitionPolicy: "pyramid_to_tetrahedra",
    }));

    expect(result).toMatchObject({
      request: {
        config: {
          mesh_strategy: "free_tetrahedral",
          order: 1,
        },
      },
    });
    expect(result).not.toHaveProperty("request.config.topology");
    expect(result).not.toHaveProperty("request.config.through_thickness_elements");
    expect(result).not.toHaveProperty("request.config.through_thickness_distribution");
    expect(result).not.toHaveProperty("request.config.through_thickness_element_ratio");
    expect(result).not.toHaveProperty("request.config.through_thickness_symmetric");
    expect(result).not.toHaveProperty("request.config.sweep_face_meshing");
    expect(result).not.toHaveProperty("request.config.sweep_direction");
    expect(result).not.toHaveProperty("request.config.element_family");
    expect(result).not.toHaveProperty("request.config.transition_policy");
    expect(result).not.toHaveProperty("request.config.exact_layer_count");
  });

  it("detects object mesh policy draft changes without JSON or numeric formatting false positives", () => {
    const base = objectMeshPolicyDraft({
      configText: "{\n  \"maximum_element_size\": 1e-8\n}",
      maximumElementSize: "1e-8",
    });

    expect(
      objectMeshPolicyDraftDirty(base, {
        ...base,
        configText: "{\"maximum_element_size\":0.00000001}",
        maximumElementSize: "10e-9",
      }),
    ).toBe(false);

    expect(
      objectMeshPolicyDraftDirty(base, {
        ...base,
        maximumElementSize: "2e-8",
      }),
    ).toBe(true);
  });

  it("shows effective object defaults without copying them into raw policy JSON", () => {
    const resource: MeshObjectConfigResource = {
      config: null,
      effective_config: {
        algorithm_2d: 6,
        algorithm_3d: 1,
        compute_quality: true,
        narrow_regions: 0,
        optimize_iterations: 1,
        per_element_quality: true,
        size_factor: 1,
        size_from_curvature: 0,
        smoothing_steps: 1,
      },
      object_id: "free-layer",
      revision: 9,
    };

    expect(
      draftFromObjectMeshPolicyResource(resource, {
        effectiveTarget: {
          maximum_element_size: 4e-8,
          minimum_element_size: 1e-8,
        },
      }),
    ).toMatchObject({
      algorithm2d: "6",
      algorithm3d: "1",
      computeQuality: "true",
      configText: "{}",
      maximumElementSize: "4e-8",
      minimumElementSize: "1e-8",
      narrowRegions: "0",
      optimizeIterations: "1",
      perElementQuality: "true",
      present: false,
      sizeFactor: "1",
      sizeFromCurvature: "0",
      smoothingSteps: "1",
    });
  });

  it("hydrates structured fields from script-exported numeric strings", () => {
    const resource = {
      config: {
        curvature_factor: "0.35",
        interface_hmax: "2e-9",
        maximum_element_growth_rate: "1.22",
        maximum_element_size: "6e-09",
        minimum_element_size: "1.8e-09",
        narrow_regions: 2,
        narrow_region_resolution: "1",
        order: 1,
        size_from_curvature: 16,
        transition_distance: "8e-08",
        transition_growth: 1.18,
      },
      object_id: "arch_waveguide",
      revision: 3,
    };

    expect(draftFromObjectMeshPolicyResource(resource)).toMatchObject({
      curvatureFactor: "0.35",
      interfaceMaximumElementSize: "2e-9",
      maximumElementGrowthRate: "1.22",
      maximumElementSize: "6e-09",
      minimumElementSize: "1.8e-09",
      narrowRegions: "2",
      narrowRegionResolution: "1",
      order: "1",
      sizeFromCurvature: "16",
      transitionDistance: "8e-08",
      transitionGrowth: "1.18",
    });
  });

  it("hydrates the script ObjectCoreRelaxation size field as structured controls", () => {
    const resource: MeshObjectConfigResource = {
      config: {
        size_fields: [
          {
            kind: "ObjectCoreRelaxation",
            params: {
              GeometryName: "arch_waveguide",
              core_maximum_element_size: 6e-9,
              edge_distance: 50e-9,
              edge_maximum_element_size: 1.8e-9,
              sampling_edge: 40,
              sampling_surface: 20,
              surface_distance: 80e-9,
              surface_maximum_element_size: 2e-9,
            },
          },
        ],
      },
      object_id: "arch_waveguide",
      revision: 8,
    };

    expect(draftFromObjectMeshPolicyResource(resource)).toMatchObject({
      coreRelaxationEnabled: true,
      coreRelaxationEdgeDistance: "5e-8",
      coreRelaxationEdgeMaximumElementSize: "1.8e-9",
      coreRelaxationGeometryName: "arch_waveguide",
      coreRelaxationMaximumElementSize: "6e-9",
      coreRelaxationSamplingEdge: "40",
      coreRelaxationSamplingSurface: "20",
      coreRelaxationSurfaceDistance: "8e-8",
      coreRelaxationSurfaceMaximumElementSize: "2e-9",
    });
  });

  it("edits only the first of two identically marked legacy boxes, in place", () => {
    const box = {
      kind: "Box", source: "object_policy_manual_box",
      params: { VIn: 1e-9, VOut: 1e22, XMin: -1, XMax: 1, YMin: -1, YMax: 1, ZMin: -1, ZMax: 1 },
    };
    const between = { kind: "Other", params: { extra: true } };
    const initial = draftFromObjectMeshPolicyResource({
      object_id: "bars", config: { size_fields: [box, between, box] }, revision: 3,
    });
    const updated = updateObjectMeshPolicyDraft(initial, { manualBoxSizeFieldVIn: "2e-9" });
    expect(buildObjectMeshPolicyReplaceRequest(updated)).toMatchObject({
      request: { config: { size_fields: [
        { ...box, params: { ...box.params, VIn: 2e-9 } }, between, box,
      ] } },
    });
    const removed = updateObjectMeshPolicyDraft(initial, { manualBoxSizeFieldEnabled: false });
    expect(buildObjectMeshPolicyReplaceRequest(removed)).toMatchObject({
      request: { config: { size_fields: [between, box] } },
    });
  });

  it("rejects duplicated local rule identities in advanced policy JSON", () => {
    const field = { kind: "LocalRule", params: {
      id: "rule-1", name: "Rim", frame: "world", enabled: true, hmax: 2e-9,
      transition: 5e-9, target: { kind: "object" },
    } };
    const draft = draftFromObjectMeshPolicyResource({
      object_id: "bars", config: { size_fields: [field, field] }, revision: 3,
    });
    expect(buildObjectMeshPolicyReplaceRequest(draft)).toMatchObject({
      error: expect.stringContaining("Duplicate local rule ID"),
    });
  });

  it("hydrates a structured manual Box size field from object policy config", () => {
    const resource: MeshObjectConfigResource = {
      config: {
        size_fields: [
          {
            kind: "SurfaceDistanceThreshold",
            params: {
              DistMax: 4e-9,
              DistMin: 0,
              GeometryName: "free-layer",
              SizeMax: 8e-9,
              SizeMin: 2e-9,
            },
          },
          {
            kind: "Box",
            source: "object_policy_manual_box",
            params: {
              VIn: 1e-9,
              VOut: 1e22,
              XMax: 5e-8,
              XMin: -5e-8,
              YMax: 2e-8,
              YMin: -2e-8,
              ZMax: 3e-9,
              ZMin: -3e-9,
            },
          },
        ],
      },
      object_id: "free-layer",
      revision: 4,
    };

    expect(draftFromObjectMeshPolicyResource(resource)).toMatchObject({
      manualBoxSizeFieldEnabled: true,
      manualBoxSizeFieldVIn: "1e-9",
      manualBoxSizeFieldVOut: "1e+22",
      manualBoxSizeFieldXMax: "5e-8",
      manualBoxSizeFieldXMin: "-5e-8",
      manualBoxSizeFieldYMax: "2e-8",
      manualBoxSizeFieldYMin: "-2e-8",
      manualBoxSizeFieldZMax: "3e-9",
      manualBoxSizeFieldZMin: "-3e-9",
    });
  });

  it("builds a replace request for enabled and disabled object mesh policies", () => {
    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        configText: "{}",
        algorithm2d: "6",
        algorithm3d: "10",
        boundaryLayerCount: "2",
        boundaryLayerStretching: "1.3",
        boundaryLayerTargetCurveSelectors:
          '[{"geometry":"body","mode":"all_boundary_curves"}]',
        boundaryLayerTargetCurveTags: "11, 12",
        boundaryLayerTargetSurfaceSelectors:
          '[{"geometry":"body","mode":"all_boundary_surfaces"}]',
        boundaryLayerTargetSurfaceTags: "7, 8",
        boundaryLayerThickness: "2e-9",
        computeQuality: "true",
        interfaceMaximumElementSize: "2e-9",
        transitionDistance: "airbox_boundary",
        edgeMaximumElementSize: "1e-8",
        edgeThickness: "2e-8",
        edgeTransitionDistance: "airbox_boundary",
        cornerMaximumElementSize: "8e-9",
        cornerExtent: "1.5e-8",
        cornerTransitionDistance: "120e-9",
        maximumElementSize: "5e-9",
        meshStrategy: "swept_prism",
        narrowRegions: "2",
        optimize: "Netgen",
        optimizeIterations: "3",
        perElementQuality: "true",
        present: true,
        sizeFromCurvature: "16",
        smoothingSteps: "2",
        sweepFaceMeshing: "triangular",
        throughThicknessDistribution: "fixed",
        throughThicknessElements: "1",
      })),
    ).toEqual({
      request: {
        config: {
          algorithm_2d: 6,
          algorithm_3d: 10,
          boundary_layer_count: 2,
          boundary_layer_stretching: 1.3,
          boundary_layer_target_curve_selectors: [
            { geometry: "body", mode: "all_boundary_curves" },
          ],
          boundary_layer_target_curve_tags: [11, 12],
          boundary_layer_target_surface_selectors: [
            { geometry: "body", mode: "all_boundary_surfaces" },
          ],
          boundary_layer_target_surface_tags: [7, 8],
          boundary_layer_thickness: 2e-9,
          compute_quality: true,
          interface_hmax: 2e-9,
          transition_distance: "airbox_boundary",
          edge_maximum_element_size: 1e-8,
          edge_thickness: 2e-8,
          edge_transition_distance: "airbox_boundary",
          element_family: "prism",
          exact_layer_count: true,
          corner_maximum_element_size: 8e-9,
          corner_extent: 1.5e-8,
          corner_transition_distance: 120e-9,
          maximum_element_size: 5e-9,
          mesh_strategy: "swept_prism",
          narrow_regions: 2,
          optimize: "Netgen",
          optimize_iterations: 3,
          order: 1,
          per_element_quality: true,
          size_factor: 1,
          size_from_curvature: 16,
          smoothing_steps: 2,
          sweep_face_meshing: "triangular",
          sweep_direction: "auto",
          through_thickness_distribution: "fixed",
          through_thickness_element_ratio: 1,
          through_thickness_elements: 1,
          through_thickness_symmetric: false,
          topology: "prismatic",
          transition_policy: "pyramid_to_tetrahedra",
        },
      },
    });

    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        configText: "{ \"maximum_element_size\": 5e-9 }",
        present: false,
      })),
    ).toEqual({
      request: { config: null },
    });
  });

  it("does not persist unsupported sweep source and destination selectors", () => {
    const result = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText: JSON.stringify({
        mesh_strategy: "swept_prism",
        sweep_destination: "top",
        sweep_source: "bottom",
      }),
      meshStrategy: "swept_prism",
      present: true,
      throughThicknessElements: "1",
    }));

    expect(result).toMatchObject({
      request: {
        config: {
          mesh_strategy: "swept_prism",
        },
      },
    });
    expect(result).not.toHaveProperty("request.config.sweep_source");
    expect(result).not.toHaveProperty("request.config.sweep_destination");
  });

  it("builds a structured ObjectCoreRelaxation size field without dropping other fields", () => {
    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        configText: JSON.stringify({
          size_fields: [
            {
              kind: "Box",
              params: {
                VIn: 4e-9,
                VOut: 1e22,
                XMax: 1,
                XMin: 0,
                YMax: 1,
                YMin: 0,
                ZMax: 1,
                ZMin: 0,
              },
            },
          ],
        }),
        coreRelaxationEdgeDistance: "50e-9",
        coreRelaxationEdgeMaximumElementSize: "1.8e-9",
        coreRelaxationEnabled: true,
        coreRelaxationGeometryName: "arch_waveguide",
        coreRelaxationMaximumElementSize: "6e-9",
        coreRelaxationSamplingEdge: "40",
        coreRelaxationSamplingSurface: "20",
        coreRelaxationSurfaceDistance: "80e-9",
        coreRelaxationSurfaceMaximumElementSize: "2e-9",
        present: true,
      })),
    ).toEqual({
      request: {
        config: {
          algorithm_2d: 6,
          algorithm_3d: 1,
          compute_quality: true,
          narrow_regions: 0,
          optimize_iterations: 1,
          per_element_quality: true,
          size_factor: 1,
          size_from_curvature: 0,
          size_fields: [
            {
              kind: "Box",
              params: {
                VIn: 4e-9,
                VOut: 1e22,
                XMax: 1,
                XMin: 0,
                YMax: 1,
                YMin: 0,
                ZMax: 1,
                ZMin: 0,
              },
            },
            {
              kind: "ObjectCoreRelaxation",
              params: {
                GeometryName: "arch_waveguide",
                core_maximum_element_size: 6e-9,
                edge_distance: 50e-9,
                edge_maximum_element_size: 1.8e-9,
                sampling_edge: 40,
                sampling_surface: 20,
                surface_distance: 80e-9,
                surface_maximum_element_size: 2e-9,
              },
            },
          ],
          smoothing_steps: 1,
          through_thickness_symmetric: false,
        },
      },
    });
  });

  it("builds a structured manual Box size field without passing metadata as Gmsh params", () => {
    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        configText: JSON.stringify({
          size_fields: [
            {
              kind: "SurfaceDistanceThreshold",
              params: {
                DistMax: 4e-9,
                DistMin: 0,
                GeometryName: "free-layer",
                SizeMax: 8e-9,
                SizeMin: 2e-9,
              },
            },
            {
              kind: "Box",
              params: {
                Source: "object_policy_manual_box",
                VIn: 4e-9,
                VOut: 1e22,
                XMax: 1,
                XMin: 0,
                YMax: 1,
                YMin: 0,
                ZMax: 1,
                ZMin: 0,
              },
            },
          ],
        }),
        manualBoxSizeFieldEnabled: true,
        manualBoxSizeFieldSource: "object_policy_manual_box",
        manualBoxSizeFieldVIn: "2e-9",
        manualBoxSizeFieldVOut: "1e22",
        manualBoxSizeFieldXMax: "2e-8",
        manualBoxSizeFieldXMin: "-2e-8",
        manualBoxSizeFieldYMax: "3e-8",
        manualBoxSizeFieldYMin: "-3e-8",
        manualBoxSizeFieldZMax: "4e-9",
        manualBoxSizeFieldZMin: "-4e-9",
        present: true,
      })),
    ).toEqual({
      request: {
        config: {
          algorithm_2d: 6,
          algorithm_3d: 1,
          compute_quality: true,
          narrow_regions: 0,
          optimize_iterations: 1,
          per_element_quality: true,
          size_factor: 1,
          size_from_curvature: 0,
          size_fields: [
            {
              kind: "SurfaceDistanceThreshold",
              params: {
                DistMax: 4e-9,
                DistMin: 0,
                GeometryName: "free-layer",
                SizeMax: 8e-9,
                SizeMin: 2e-9,
              },
            },
            {
              kind: "Box",
              source: "object_policy_manual_box",
              params: {
                VIn: 2e-9,
                VOut: 1e22,
                XMax: 2e-8,
                XMin: -2e-8,
                YMax: 3e-8,
                YMin: -3e-8,
                ZMax: 4e-9,
                ZMin: -4e-9,
              },
            },
          ],
          smoothing_steps: 1,
          through_thickness_symmetric: false,
        },
      },
    });
  });

  it("rejects malformed and non-object mesh policy config drafts", () => {
    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        configText: "[1, 2, 3]",
        present: true,
      })),
    ).toEqual({
      error: "Object mesh policy config must be a JSON object.",
    });

    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        configText: "{",
        present: true,
      })),
    ).toEqual({
      error: "Object mesh policy config must be a JSON object.",
    });
  });

  it("rejects malformed boundary-layer target tag lists", () => {
    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        boundaryLayerTargetSurfaceTags: "1, bad",
        configText: "{}",
        present: true,
      })),
    ).toEqual({
      error: "Boundary-layer surface tags must be a comma-separated list of positive integers.",
    });
  });

  it("rejects invalid manual Box size-field bounds", () => {
    expect(
      buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
        configText: "{}",
        manualBoxSizeFieldEnabled: true,
        manualBoxSizeFieldVIn: "2e-9",
        manualBoxSizeFieldVOut: "1e22",
        manualBoxSizeFieldXMax: "0",
        manualBoxSizeFieldXMin: "1e-9",
        manualBoxSizeFieldYMax: "1e-8",
        manualBoxSizeFieldYMin: "0",
        manualBoxSizeFieldZMax: "1e-9",
        manualBoxSizeFieldZMin: "0",
        present: true,
      })),
    ).toEqual({
      error: "Box X max must be greater than Box X min.",
    });
  });
});


describe("mesh policy JSON edits", () => {
  it("submits a JSON edit instead of the stale form value", () => {
    const draft = draftFromObjectMeshPolicyResource({ object_id: "film", config: { maximum_element_size: 1e-8 }, revision: 1 });
    const result = buildObjectMeshPolicyReplaceRequest({ ...draft, configText: '{"maximum_element_size":2e-8,"extension":{"keep":true}}' });
    expect(result).toMatchObject({ request: { config: { maximum_element_size: 2e-8, extension: { keep: true } } } });
  });

  it("preserves deletion of an authored JSON parameter", () => {
    const draft = draftFromObjectMeshPolicyResource({ object_id: "film", config: { maximum_element_size: 1e-8 }, revision: 1 });
    const result = buildObjectMeshPolicyReplaceRequest({ ...draft, configText: '{}' });
    expect("request" in result).toBe(true);
    if ("request" in result) expect(result.request?.config).not.toHaveProperty("maximum_element_size");
  });

  it("rejects invalid authored JSON parameter values without erasing them", () => {
    const draft = draftFromObjectMeshPolicyResource({ object_id: "film", config: { maximum_element_size: 1e-8 }, revision: 1 });
    const result = buildObjectMeshPolicyReplaceRequest({ ...draft, configText: '{"maximum_element_size":"wrong"}' });
    expect(result).toHaveProperty("error");
  });
});


describe("synchronized mesh parameter editing", () => {
  it("keeps JSON and form edits coherent through a complete round trip", () => {
    const initial = draftFromObjectMeshPolicyResource({ object_id: "film", config: { maximum_element_size: 1e-8, extension: { keep: true } }, revision: 1 });
    const json = updateObjectMeshPolicyDraft(initial, { configText: '{"maximum_element_size":2e-8,"extension":{"keep":true}}' });
    expect(json.maximumElementSize).toBe("2e-8");
    const form = updateObjectMeshPolicyDraft(json, { maximumElementSize: "3e-8" });
    expect(JSON.parse(form.configText)).toMatchObject({ maximum_element_size: 3e-8, extension: { keep: true } });
    expect(buildObjectMeshPolicyReplaceRequest(form)).toMatchObject({ request: { config: { maximum_element_size: 3e-8 } } });
    const removed = updateObjectMeshPolicyDraft(form, { maximumElementSize: "" });
    expect(JSON.parse(removed.configText)).not.toHaveProperty("maximum_element_size");
  });

  it("preserves incomplete JSON and recovers the structured editor when corrected", () => {
    const initial = draftFromObjectMeshPolicyResource({ object_id: "film", config: { maximum_element_size: 1e-8, extension: { keep: true } }, revision: 1 });
    const invalid = updateObjectMeshPolicyDraft(initial, { configText: '{"maximum_element_size":' });
    expect(invalid.configText).toBe('{"maximum_element_size":');
    expect(buildObjectMeshPolicyReplaceRequest(invalid)).toHaveProperty("error");
    const fixed = updateObjectMeshPolicyDraft(invalid, { configText: '{"maximum_element_size":4e-8}' });
    expect(fixed.maximumElementSize).toBe("4e-8");
    expect(buildObjectMeshPolicyReplaceRequest(fixed)).toMatchObject({ request: { config: { maximum_element_size: 4e-8 } } });
  });

  it("preserves invalid structured text and prevents submission until corrected", () => {
    const initial = draftFromObjectMeshPolicyResource({ object_id: "film", config: { maximum_element_size: 1e-8, extension: { keep: true } }, revision: 1 });
    const invalid = updateObjectMeshPolicyDraft(initial, { maximumElementSize: "2e-" });
    expect(invalid.maximumElementSize).toBe("2e-");
    expect(buildObjectMeshPolicyReplaceRequest(invalid)).toHaveProperty("error");
    const fixed = updateObjectMeshPolicyDraft(invalid, { maximumElementSize: "2e-8" });
    expect(buildObjectMeshPolicyReplaceRequest(fixed)).toMatchObject({ request: { config: { maximum_element_size: 2e-8 } } });
  });
});


it("does not rewrite an unrelated authored size field when editing a size parameter", () => {
  const sizeFields = [{kind: "Box", extension: {keep: true}, params: { VIn: 1, VOut: 2, XMin: 0, XMax: 1, YMin: 0, YMax: 1, ZMin: 0, ZMax: 1, extra: 9 }}];
  const initial = draftFromObjectMeshPolicyResource({ object_id: "film", config: { maximum_element_size: 1e-8, size_fields: sizeFields }, revision: 1 });
  expect(buildObjectMeshPolicyReplaceRequest(initial)).toMatchObject({ request: { config: { size_fields: sizeFields } } });
  const next = updateObjectMeshPolicyDraft(initial, { maximumElementSize: "2e-8" });
  expect(buildObjectMeshPolicyReplaceRequest(next)).toMatchObject({ request: { config: { size_fields: sizeFields, maximum_element_size: 2e-8 } } });
});


it("clears dirty after an authored deletion is acknowledged even when inherited targets are present", () => {
  const options = { effectiveTarget: { maximum_element_size: 1e-8 } };
  const initial = draftFromObjectMeshPolicyResource({ object_id: "film", config: { maximum_element_size: 1e-8 }, effective_config: { maximum_element_size: 1e-8 }, revision: 1 }, options);
  const removed = updateObjectMeshPolicyDraft(initial, { configText: "{}" });
  const acknowledged = draftFromObjectMeshPolicyResource({ object_id: "film", config: {}, effective_config: { maximum_element_size: 1e-8 }, revision: 2 }, options);
  expect(objectMeshPolicyDraftDirty(removed, acknowledged)).toBe(false);
  expect(acknowledged.maximumElementSize).toBe("");
});

it("drops legacy hmax, hmin, and growth_rate aliases when replacing maximum_element_size from the form", () => {
  const initial = draftFromObjectMeshPolicyResource({
    object_id: "sphere",
    config: {
      hmax: "5.6858e-9",
      hmin: "1e-9",
      growth_rate: "1.3",
      maximum_element_size: 5.6858e-9,
      minimum_element_size: 1e-9,
      maximum_element_growth_rate: 1.3,
    },
    revision: 1,
  });
  const edited = updateObjectMeshPolicyDraft(initial, { maximumElementSize: "4.5e-9" });
  const built = buildObjectMeshPolicyReplaceRequest(edited);
  expect(built).toMatchObject({
    request: {
      config: {
        maximum_element_size: 4.5e-9,
        minimum_element_size: 1e-9,
        maximum_element_growth_rate: 1.3,
      },
    },
  });
  const cfg = "request" in built ? built.request.config : null;
  expect(cfg).not.toHaveProperty("hmax");
  expect(cfg).not.toHaveProperty("hmin");
  expect(cfg).not.toHaveProperty("growth_rate");
});

describe("mixed topologies, swept_hex, P2, and boundary-layer validation (remediation)", () => {
  it("unlocks swept_prism and swept_hex when capabilities advertise implemented status", () => {
    const capabilities = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.topology.mixed_p1": { status: "implemented" },
        "mesh.swept.prism": { status: "implemented" },
        "mesh.transition.pyramid_tet": { status: "implemented" },
        "mesh.exact_layer_count": {
          status: "implemented",
          supported_layer_counts: [1, 2, 3],
        },
        "mesh.swept.hex": {
          status: "implemented",
          supported_layer_counts: [1, 2, 3],
        },
      },
    });

    expect(capabilities.layeredPrism.enabled).toBe(true);
    expect(capabilities.layeredPrism.supportedLayerCounts).toEqual([1, 2, 3]);
    expect(capabilities.sweptHex.enabled).toBe(true);
    expect(capabilities.sweptHex.supportedLayerCounts).toEqual([1, 2, 3]);
  });

  it("serializes supported mesh strategies and rejects quadratic connectivity", () => {
    const thinFilm = buildObjectMeshPolicyReplaceRequest(
      objectMeshPolicyDraft({
        configText: "{}",
        meshStrategy: "thin_film_tetrahedral",
        present: true,
        throughThicknessElements: "3",
      }),
    );
    expect(thinFilm).toMatchObject({
      request: {
        config: {
          mesh_strategy: "thin_film_tetrahedral",
          through_thickness_elements: 3,
        },
      },
    });
    if ("request" in thinFilm && thinFilm.request.config) {
      expect(thinFilm.request.config).not.toHaveProperty("topology");
      expect(thinFilm.request.config).not.toHaveProperty("element_family");
    }

    const sweptPrism = buildObjectMeshPolicyReplaceRequest(
      objectMeshPolicyDraft({
        configText: "{}",
        meshStrategy: "swept_prism",
        present: true,
        sweepDirection: "z",
        throughThicknessDistribution: "exponential",
        throughThicknessElementRatio: "1.5",
        throughThicknessElements: "2",
        throughThicknessSymmetric: "true",
        transitionPolicy: "pure_prism",
      }),
    );
    expect(sweptPrism).toMatchObject({
      request: {
        config: {
          mesh_strategy: "swept_prism",
          topology: "prismatic",
          element_family: "prism",
          sweep_direction: "z",
          sweep_face_meshing: "triangular",
          through_thickness_distribution: "fixed",
          through_thickness_element_ratio: 1.5,
          through_thickness_elements: 2,
          through_thickness_symmetric: true,
          transition_policy: "pure_prism",
          exact_layer_count: true,
          order: 1,
        },
      },
    });

    const sweptHex = buildObjectMeshPolicyReplaceRequest(
      objectMeshPolicyDraft({
        configText: "{}",
        meshStrategy: "swept_hex",
        present: true,
        sweepDirection: "z",
        throughThicknessDistribution: "linear",
        throughThicknessElementRatio: "1.2",
        throughThicknessElements: "2",
        throughThicknessSymmetric: "false",
        transitionPolicy: "pure_hex",
      }),
    );
    expect(sweptHex).toMatchObject({
      request: {
        config: {
          mesh_strategy: "swept_hex",
          topology: "hexahedral",
          element_family: "hex",
          sweep_direction: "z",
          sweep_face_meshing: "quadrilateral",
          through_thickness_distribution: "linear",
          through_thickness_element_ratio: 1.2,
          through_thickness_elements: 2,
          through_thickness_symmetric: false,
          transition_policy: "pure_hex",
          exact_layer_count: true,
          order: 1,
        },
      },
    });

    const p2 = buildObjectMeshPolicyReplaceRequest(
      objectMeshPolicyDraft({
        configText: "{}",
        meshStrategy: "free_tetrahedral",
        order: "2",
        present: true,
      }),
    );
    expect(p2).toMatchObject({
      error: expect.stringMatching(/connectivity order must be 1/i),
    });
  });

  it("validates swept_hex against capability matrix", () => {
    const unsupported = resolveObjectMeshTopologyCapabilities(null);
    const hexDraft = objectMeshPolicyDraft({
      configText: "{}",
      meshStrategy: "swept_hex",
      present: true,
      throughThicknessElements: "2",
    });
    expect(validateObjectMeshTopologyCapabilities(hexDraft, unsupported)).toMatch(/swept hex/i);

    const supported = resolveObjectMeshTopologyCapabilities({
      mesh_capabilities: {
        "mesh.swept.hex": {
          status: "implemented",
          supported_layer_counts: [1, 2, 3],
        },
      },
    });
    expect(validateObjectMeshTopologyCapabilities(hexDraft, supported)).toBeNull();
  });

  it("rejects the quadratic-connectivity optimizer for P1 meshes", () => {
    const result = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText: "{}",
      optimize: "HighOrder",
      present: true,
    }));
    expect(result).toMatchObject({ error: expect.stringMatching(/HighOrder requires quadratic connectivity/i) });
  });

  it.each([
    { boundaryLayerCount: "3" },
    { boundaryLayerThickness: "4e-9" },
  ])("requires both boundary-layer count and thickness: %s", (partial) => {
    const result = buildObjectMeshPolicyReplaceRequest(objectMeshPolicyDraft({
      configText: "{}",
      present: true,
      boundaryLayerTargetSurfaceTags: "1",
      ...partial,
    }));
    expect(result).toMatchObject({ error: expect.stringMatching(/count and thickness/i) });
  });

  it("rejects boundaryLayerCount or boundaryLayerThickness without target tags or selectors", () => {
    const missingTargets = buildObjectMeshPolicyReplaceRequest(
      objectMeshPolicyDraft({
        boundaryLayerCount: "3",
        boundaryLayerThickness: "4e-9",
        configText: "{}",
        present: true,
      }),
    );
    expect(missingTargets).toHaveProperty("error");
    if ("error" in missingTargets) {
      expect(missingTargets.error).toMatch(/target surface\/curve tag or selector/i);
    }
  });
});
