import { describe, expect, it } from "vitest";
import {
  automaticAirboxDraftPatch,
  automaticBodyDraftPatch,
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

const measured = preparedResource.report.automatic_mesh;
const bodyWithoutFloor = { ...measured.effective_settings.bodies["body-a"], minimum_element_size: null };
const forcedResource = {
  report: {
    ...preparedResource.report,
    automatic_mesh: {
      ...measured,
      force: { airbox: true, body_object_ids: ["body-a"] },
      effective_settings: {
        ...measured.effective_settings,
        airbox: { ...measured.effective_settings.airbox, airbox_curvature_factor: null },
        bodies: { "body-a": bodyWithoutFloor, "body-b": bodyWithoutFloor },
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
    const prepared = resolveFreshAutomaticMeshSettings(preparedResource, 7)!;
    expect(automaticAirboxDraftPatch({
      ...prepared,
      settings: { ...prepared.settings, airbox: { ...airbox, airbox_narrow_region_resolution: null } },
    })).toMatchObject({
      hasNarrowGapResolution: true,
      narrowGapResolution: 4,
      curvatureFactor: 0.15,
      airboxHmaxM: 4.8e-9,
      growthRate: 1.5,
    });
  });

  it("shows a removed floor only on the partitions the current report actually forced", () => {
    const prepared = resolveFreshAutomaticMeshSettings(forcedResource, 7)!;
    const floor = { minimumElementSize: 14e-9 };
    expect({ ...floor, ...automaticBodyDraftPatch(prepared, "body-a") }).toMatchObject({
      minimumElementSize: null, maximumElementSize: 4e-9,
    });
    expect({ ...floor, ...automaticBodyDraftPatch(prepared, "body-b") }).toMatchObject(floor);
    expect(automaticAirboxDraftPatch(prepared)).toMatchObject({ hasAirboxHmin: false, airboxHmaxM: 4.8e-9 });
    const constrained = resolveFreshAutomaticMeshSettings(preparedResource, 7);
    expect({ hasAirboxHmin: true, ...automaticAirboxDraftPatch(constrained) }.hasAirboxHmin).toBe(true);
    const stale = resolveFreshAutomaticMeshSettings(forcedResource, 8);
    expect(automaticBodyDraftPatch(stale, "body-a")).toBeNull();
    expect(buildAutomaticMeshToggleMergePatch({ scene: automaticScene, enabled: false, prepared: stale }).universe)
      .toBeUndefined();
  });

  it("hides authored curvature and narrow-region controls only for a body with current forced sizing", () => {
    const authored = { curvatureFactor: "0.99", sizeFromCurvature: "44", narrowRegions: "12", narrowRegionResolution: "17" };
    const prepared = resolveFreshAutomaticMeshSettings(forcedResource, 7);
    expect({ ...authored, ...automaticBodyDraftPatch(prepared, "body-a") }).toMatchObject({
      curvatureFactor: "", sizeFromCurvature: "", narrowRegions: "", narrowRegionResolution: "",
    });
    expect({ ...authored, ...automaticBodyDraftPatch(prepared, "body-b") }).toMatchObject(authored);
    expect({ ...authored, ...automaticBodyDraftPatch(null, "body-a") }).toMatchObject(authored);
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

  it("releases ignored limits and their aliases in both mirrors when switching forced air to manual", () => {
    const config = {
      ...automaticScene.universe,
      airbox_hmin: 14e-9, minimum_element_size: 14e-9, hmin: 14e-9,
      maximum_element_size: 18e-9, hmax: 18e-9,
      curvature_factor: 0.4,
    };
    const scene = {
      ...automaticScene, universe: config,
      study: { ...automaticScene.study, automatic_mesh: { airbox: { force: true } }, universe_mesh: config },
    };
    const prepared = resolveFreshAutomaticMeshSettings(forcedResource, 7);
    const patch = buildAutomaticMeshToggleMergePatch({ scene, enabled: false, prepared });
    expect(patch.universe).toEqual(patch.study.universe_mesh);
    expect(patch.universe).toMatchObject({
      mode: "manual", size: [36e-9, 24e-9, 24e-9],
      airbox_hmin: null, minimum_element_size: null, hmin: null,
      airbox_hmax: 4.8e-9, maximum_element_size: null, hmax: null,
      airbox_curvature_factor: null, curvature_factor: null,
      custom: "preserved",
    });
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

  it("seeds custom object_mesh targets when switching a prepared body back to manual editing", () => {
    const prepared = resolveFreshAutomaticMeshSettings(preparedResource, 7);
    const sceneWithObjects = {
      ...automaticScene,
      objects: [
        {
          id: "body-a",
          name: "Film",
          role: "magnet",
          object_mesh: null,
        },
        {
          id: "body-b",
          name: "Cap",
          role: "magnet",
          object_mesh: { mode: "custom", hmax: "9e-9", maximum_element_size: "9e-9" },
        },
      ],
    };
    const patch = buildAutomaticMeshToggleMergePatch({
      bodyId: "body-a",
      enabled: false,
      scene: sceneWithObjects,
      prepared,
    });
    expect(patch.study).toEqual({
      automatic_mesh: { body_object_ids: ["body-b"] },
    });
    const patchedObjects = patch.objects as Array<Record<string, unknown>>;
    expect(Array.isArray(patchedObjects)).toBe(true);
    expect(patchedObjects[0]?.object_mesh).toMatchObject({
      mode: "custom",
      hmax: "",
      maximum_element_size: String(4e-9),
      hmin: "",
      minimum_element_size: String(0.78e-9),
      growth_rate: "",
      maximum_element_growth_rate: "1.5",
      algorithm_3d: 1,
      optimize: "Netgen",
      optimize_iterations: 1,
    });
    expect(patchedObjects[0]?.mesh_override).toEqual(patchedObjects[0]?.object_mesh);
    expect(patchedObjects[1]).toEqual(sceneWithObjects.objects[1]);
  });

  it.each([false, true])("keeps local fields and regions on their owners when freezing automatic sizing (all=%s)", allToManual => {
    const prepared = resolveFreshAutomaticMeshSettings(forcedResource, 7);
    const sizeFields = [
      { kind: "Box", params: { VIn: 1e-9, VOut: 4e-9, XMin: -2e-9, XMax: 2e-9 } },
      { kind: "Ball", params: { VIn: 2e-9, VOut: 4e-9, Radius: 5e-9 } },
    ];
    const regions = [{ region_id: "body-a:core", owner_object: "body-a", mesh_policy: { maximum_element_size: 2e-9 } }];
    const siblingFields = [{ kind: "Ball", params: { VIn: 3e-9, VOut: 4e-9, Radius: 2e-9 } }];
    const objects = [
      { id: "body-b", mesh_override: { mode: "custom", size_fields: siblingFields } },
      { id: "body-a", regions, object_mesh: { mode: "custom", size_fields: sizeFields } },
    ];
    const patch = buildAutomaticMeshToggleMergePatch({
      allToManual, bodyId: "body-a", enabled: false, scene: { ...automaticScene, objects }, prepared,
    });
    const updated = patch.objects as Array<Record<string, unknown>>;
    expect(updated[1]).toMatchObject({
      id: "body-a", regions,
      object_mesh: { size_fields: sizeFields, maximum_element_size: String(4e-9) },
      mesh_override: { size_fields: sizeFields },
    });
    if (allToManual) {
      expect(updated[0]).toMatchObject({ id: "body-b", object_mesh: { size_fields: siblingFields } });
    } else {
      expect(updated[0]).toEqual(objects[0]);
    }
  });

  it("clears ignored floor and curvature overrides when switching a forced body to manual editing", () => {
    const prepared = resolveFreshAutomaticMeshSettings(forcedResource, 7);
    const sceneWithForcedBody = {
      ...automaticScene,
      study: {
        ...automaticScene.study,
        automatic_mesh: {
          airbox: { force: true },
          body_object_ids: ["body-a", "body-b"],
          forced_body_object_ids: ["body-a"],
        },
      },
      objects: [
        {
          id: "body-a",
          name: "Film",
          role: "magnet",
          object_mesh: {
            mode: "custom",
            hmax: "14e-9",
            hmin: "14e-9",
            minimum_element_size: "14e-9",
            curvature_factor: "0.4",
            size_from_curvature: 12,
            narrow_regions: 1,
            narrow_region_resolution: "3",
          },
        },
      ],
    };
    const patch = buildAutomaticMeshToggleMergePatch({
      bodyId: "body-a",
      enabled: false,
      scene: sceneWithForcedBody,
      prepared,
    });
    const patchedObjects = patch.objects as Array<Record<string, unknown>>;
    expect(patchedObjects[0]?.object_mesh).toMatchObject({
      mode: "custom",
      hmax: "",
      maximum_element_size: String(4e-9),
      hmin: "",
      minimum_element_size: null,
      growth_rate: "",
      curvature_factor: null,
      size_from_curvature: null,
      narrow_regions: null,
      narrow_region_resolution: null,
    });
    expect(patchedObjects[0]?.mesh_override).toEqual(patchedObjects[0]?.object_mesh);
  });

  it("preserves realized automatic Airbox and Body targets when switching to manual even if tolerance_unmet", () => {
    const unmetPrepared = resolveFreshAutomaticMeshSettings(
      {
        report: {
          ...preparedResource.report,
          automatic_mesh: {
            ...preparedResource.report.automatic_mesh,
            status: "tolerance_unmet",
            effective_settings: {
              ...preparedResource.report.automatic_mesh.effective_settings,
              airbox: {
                ...preparedResource.report.automatic_mesh.effective_settings.airbox,
                airbox_narrow_region_resolution: null,
                gap_cells: 4,
              },
            },
          },
        },
      },
      7,
    );
    expect(automaticMeshTargetsMet(unmetPrepared)).toBe(false);
    const sceneWithBody = {
      ...automaticScene,
      objects: [{ id: "body-a", name: "Film", role: "magnet", object_mesh: null }],
    };

    const airboxPatch = buildAutomaticMeshToggleMergePatch({
      bodyId: undefined,
      enabled: false,
      scene: sceneWithBody,
      prepared: unmetPrepared,
    });
    expect(airboxPatch.universe).toMatchObject({
      mode: "manual",
      size: [36e-9, 24e-9, 24e-9],
      center: [0, 0, 0],
      airbox_hmax: 4.8e-9,
      airbox_growth_rate: 1.5,
      airbox_grading: "auto",
      airbox_curvature_factor: 0.15,
      airbox_narrow_region_resolution: 4,
    });

    const allManualPatch = buildAutomaticMeshToggleMergePatch({
      allToManual: true,
      enabled: false,
      scene: sceneWithBody,
      prepared: unmetPrepared,
    });
    expect(allManualPatch.study).toMatchObject({
      automatic_mesh: null,
      universe_mesh: airboxPatch.universe,
    });
    expect(allManualPatch.universe).toEqual(airboxPatch.universe);
    const patchedObjects = allManualPatch.objects as Array<Record<string, unknown>>;
    expect(patchedObjects[0]?.object_mesh).toMatchObject({
      mode: "custom",
      hmax: "",
      maximum_element_size: String(4e-9),
      maximum_element_growth_rate: "1.5",
      algorithm_3d: 1,
      optimize: "Netgen",
      optimize_iterations: 1,
    });
    expect(patchedObjects[0]?.mesh_override).toEqual(patchedObjects[0]?.object_mesh);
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

  it("clears stale manual study.mesh_defaults and study.shared_domain_mesh sizing overrides when enabling automatic mesh (MO-4)", () => {
    const scene = {
      ...manualScene,
      study: {
        ...manualScene.study,
        mesh_defaults: {
          hmax: 18e-9,
          maximum_element_size: 18e-9,
          growth_rate: 1.4,
        },
        shared_domain_mesh: {
          hmax: "18e-9",
          maximum_element_size: 18e-9,
          order: 1,
        },
      },
    };
    const patch = buildAutomaticMeshToggleMergePatch({
      approvedExtent: { size: [36e-9, 24e-9, 24e-9], center: [0, 0, 0] },
      bodyId: undefined,
      enabled: true,
      scene,
      prepared: null,
    });
    expect(patch.study).toMatchObject({
      mesh_defaults: {
        growth_rate: 1.4,
        hmax: null,
        maximum_element_size: null,
      },
      shared_domain_mesh: {
        hmax: null,
        maximum_element_size: null,
        order: 1,
      },
    });
  });
});
