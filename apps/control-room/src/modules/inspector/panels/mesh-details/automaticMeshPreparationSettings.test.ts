import { describe, expect, it } from "vitest";
import {
  automaticAirboxDraftPatch,
  buildAutomaticMeshToggleMergePatch,
  automaticMeshTargetsMet,
  resolveFreshAutomaticMeshSettings,
} from "./automaticMeshPreparationSettings";

const preparedResource = {
  report: {
    source_scene_revision: 7,
    status: "complete",
    automatic_mesh: {
      status: "measured",
      bounds_m: [[-18e-9, -12e-9, -12e-9], [18e-9, 12e-9, 12e-9]],
      effective_settings: {
        airbox: {
          airbox_hmax: 4.8e-9,
          airbox_hmin: null,
          airbox_growth_rate: 1.5,
          airbox_grading: "auto",
          airbox_curvature_factor: 0.15,
          airbox_narrow_region_resolution: 4,
          gap_cells: 4,
          minimum_local_size_m: 0.59e-9,
          refinement_count: 13,
          maximum_transition_distance_m: 8.42e-9,
          refinements_by_source: { air_gap: 13 },
        },
        bodies: {
          "body-a": {
            geometry_name: "film",
            maximum_element_size: 4e-9,
            minimum_element_size: 0.78e-9,
            maximum_element_growth_rate: 1.5,
            layer_cells: 3,
            refinement_count: 48,
            minimum_local_size_m: 0.78e-9,
            maximum_transition_distance_m: 14.16e-9,
            refinements_by_source: { ferromagnet: 48 },
          },
        },
        algorithm_3d: 1,
        optimize: "Netgen",
        optimize_iterations: 1,
      },
    },
  },
};

const manualScene = {
  revision: 7,
  scene_revision: 7,
  universe: {
    mode: "manual",
    size: [80e-9, 60e-9, 40e-9],
    center: [4e-9, 1e-9, 0],
    padding: [6e-9, 6e-9, 6e-9],
    airbox_hmax: 20e-9,
    airbox_hmin: 0.8e-9,
    maximum_element_size: 20e-9,
    airbox_growth_rate: 1.2,
    growth_rate: 1.2,
    airbox_grading: "linear",
    airbox_curvature_factor: 0.4,
    airbox_narrow_region_resolution: 4,
    custom: "preserved",
  },
  study: {
    automatic_mesh: { body_object_ids: ["body-a", "body-b"] },
    universe_mesh: {
      mode: "manual",
      size: [80e-9, 60e-9, 40e-9],
      center: [4e-9, 1e-9, 0],
      padding: [6e-9, 6e-9, 6e-9],
      airbox_hmax: 20e-9,
      airbox_hmin: 0.8e-9,
      maximum_element_size: 20e-9,
      airbox_growth_rate: 1.2,
      growth_rate: 1.2,
      airbox_grading: "linear",
      airbox_curvature_factor: 0.4,
      airbox_narrow_region_resolution: 4,
      custom: "preserved",
    },
  },
};

const automaticScene = {
  ...manualScene,
  universe: {
    ...manualScene.universe,
    mode: "auto",
    size: null,
    center: null,
    airbox_hmax: null,
    maximum_element_size: null,
    hmax: null,
    airbox_growth_rate: null,
    growth_rate: null,
    airbox_grading: null,
    airbox_curvature_factor: null,
    curvature_factor: null,
    airbox_narrow_region_resolution: null,
    narrow_region_resolution: null,
  },
  study: {
    ...manualScene.study,
    automatic_mesh: { airbox: {}, body_object_ids: ["body-a", "body-b"] },
    universe_mesh: {
      ...manualScene.universe,
      mode: "auto",
      size: null,
      center: null,
      airbox_hmax: null,
      maximum_element_size: null,
      hmax: null,
      airbox_growth_rate: null,
      growth_rate: null,
      airbox_grading: null,
      airbox_curvature_factor: null,
      curvature_factor: null,
      airbox_narrow_region_resolution: null,
      narrow_region_resolution: null,
    },
  },
};

describe("automatic mesh preparation report", () => {
  it("rejects reports whose source scene revision is absent or stale", () => {
    expect(resolveFreshAutomaticMeshSettings(preparedResource, 8)).toBeNull();
    expect(
      resolveFreshAutomaticMeshSettings(
        { report: { ...preparedResource.report, source_scene_revision: null } },
        7,
      ),
    ).toBeNull();
    expect(
      resolveFreshAutomaticMeshSettings(
        { report: { ...preparedResource.report, source_scene_revision: undefined } },
        7,
      ),
    ).toBeNull();
  });

  it("accepts measured effective settings only for the current scene revision", () => {
    const resolved = resolveFreshAutomaticMeshSettings(preparedResource, 7);
    expect(resolved?.settings.airbox).toMatchObject({
      airbox_hmax: 4.8e-9,
      gap_cells: 4,
    });
    expect(resolved?.automaticMesh.bounds_m).toEqual([
      [-18e-9, -12e-9, -12e-9],
      [18e-9, 12e-9, 12e-9],
    ]);
  });

  it("shows Auto before preparation and does not invent an airbox minimum", () => {
    expect(automaticAirboxDraftPatch(null)).toEqual({
      hasAirboxHmax: false,
      hasGrowthRate: false,
      hasCurvatureFactor: false,
      hasNarrowGapResolution: false,
      gradingChoice: "auto",
    });
  });

  it("shows the generated gap target even when the global narrow-region field is unset", () => {
    const { airbox } = preparedResource.report.automatic_mesh.effective_settings;
    expect(automaticAirboxDraftPatch({
      airbox: { ...airbox, airbox_narrow_region_resolution: null },
    })).toMatchObject({
      hasNarrowGapResolution: true,
      narrowGapResolution: 4,
      curvatureFactor: 0.15,
      airboxHmaxM: 4.8e-9,
      growthRate: 1.5,
    });
  });

  it("does not treat an unmet tolerance as a successful prepared target", () => {
    const prepared = resolveFreshAutomaticMeshSettings({
      report: {
        ...preparedResource.report,
        status: "tolerance_unmet",
      },
    }, 7);
    expect(automaticMeshTargetsMet(prepared)).toBe(false);
  });
});

describe("automatic mesh toggle scene patch", () => {
  it("requires approved bounds before enabling automatic airbox sizing", () => {
    expect(() => buildAutomaticMeshToggleMergePatch({
      scene: manualScene, enabled: true, prepared: null,
    })).toThrow(/Universe/);
  });

  it("pins the approved Universe while releasing mesh overrides and keeping floors", () => {
    const approvedExtent = { size: [36e-9, 24e-9, 24e-9], center: [1e-9, 0, 0] };
    const patch = buildAutomaticMeshToggleMergePatch({
      approvedExtent,
      bodyId: undefined,
      enabled: true,
      scene: manualScene,
      prepared: null,
    });
    expect(patch.universe).toMatchObject({
      mode: "manual",
      size: approvedExtent.size,
      center: approvedExtent.center,
      airbox_hmax: null,
      maximum_element_size: null,
      airbox_growth_rate: null,
      growth_rate: null,
      airbox_grading: null,
      airbox_curvature_factor: null,
      curvature_factor: null,
      airbox_narrow_region_resolution: null,
      narrow_region_resolution: null,
    });
    expect(patch.study).toMatchObject({
      automatic_mesh: { airbox: {} , body_object_ids: ["body-a", "body-b"] },
      universe_mesh: {
        airbox_hmax: null,
        airbox_growth_rate: null,
        airbox_grading: null,
      },
    });
    expect(patch.universe).toMatchObject({
      padding: [6e-9, 6e-9, 6e-9],
      airbox_hmin: 0.8e-9,
      custom: "preserved",
    });
    expect(patch.universe).toEqual(patch.study.universe_mesh);
  });

  it("returns a current prepared box and effective mesh targets to manual mode", () => {
    const prepared = resolveFreshAutomaticMeshSettings(preparedResource, 7);
    const patch = buildAutomaticMeshToggleMergePatch({
      bodyId: undefined,
      enabled: false,
      scene: automaticScene,
      prepared,
    });
    expect(patch.universe).toMatchObject({
      mode: "manual",
      size: [36e-9, 24e-9, 24e-9],
      center: [0, 0, 0],
      airbox_hmax: 4.8e-9,
      airbox_growth_rate: 1.5,
      airbox_grading: "auto",
      airbox_curvature_factor: 0.15,
      airbox_narrow_region_resolution: 4,
    });
    expect(patch.study).toMatchObject({
      automatic_mesh: { airbox: null, body_object_ids: ["body-a", "body-b"] },
      universe_mesh: {
        airbox_hmax: 4.8e-9,
        airbox_growth_rate: 1.5,
        airbox_grading: "auto",
        airbox_curvature_factor: 0.15,
        airbox_narrow_region_resolution: 4,
      },
    });
    expect(patch.universe).toMatchObject({
      padding: [6e-9, 6e-9, 6e-9],
      airbox_hmin: 0.8e-9,
      custom: "preserved",
    });
    expect(patch.universe).toEqual(patch.study.universe_mesh);
  });

  it("does not synthesize manual targets when no current report is available", () => {
    const patch = buildAutomaticMeshToggleMergePatch({
      bodyId: undefined,
      enabled: false,
      scene: {
        ...automaticScene,
        study: {
          ...automaticScene.study,
          automatic_mesh: { airbox: {}, body_object_ids: ["body-a"] },
        },
      },
      prepared: null,
    });
    expect(patch).toEqual({
      study: {
        automatic_mesh: { airbox: null, body_object_ids: ["body-a"] },
      },
    });
  });

  it("keeps independent airbox intent and policies when toggling one body", () => {
    const patch = buildAutomaticMeshToggleMergePatch({
      bodyId: "body-a",
      enabled: false,
      scene: automaticScene,
      prepared: null,
    });
    expect(patch).toEqual({
      study: {
        automatic_mesh: { body_object_ids: ["body-b"] },
      },
    });
  });

  it("removes the disabled body from the forced sizing subset", () => {
    const patch = buildAutomaticMeshToggleMergePatch({
      bodyId: "body-a",
      enabled: false,
      scene: {
        ...automaticScene,
        study: { automatic_mesh: { body_object_ids: ["body-a", "body-b"], forced_body_object_ids: ["body-a"] } },
      },
      prepared: null,
    });
    expect(patch).toEqual({
      study: { automatic_mesh: { body_object_ids: ["body-b"], forced_body_object_ids: null } },
    });
  });

  it("copies the complete existing mirror when only one mirror is present", () => {
    const scene = {
      revision: 7,
      study: { automatic_mesh: {} },
      universe: manualScene.universe,
    };
    const patch = buildAutomaticMeshToggleMergePatch({
      bodyId: undefined,
      enabled: true,
      approvedExtent: { size: [36e-9, 24e-9, 24e-9], center: [0, 0, 0] },
      scene,
      prepared: null,
    });
    expect(patch.universe).toEqual(patch.study.universe_mesh);
    expect(patch.universe).toMatchObject({
      padding: [6e-9, 6e-9, 6e-9],
      airbox_hmin: 0.8e-9,
      custom: "preserved",
    });
  });
});
