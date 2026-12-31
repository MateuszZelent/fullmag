import { describe, expect, it } from "vitest";

import {
  createDefaultTargetScopeFromCatalog,
  extractWireIndexRoi,
  formatAnalysisTelemetryProvenance,
  formatSimulationProvenanceSummary,
  formatTargetScopeSummary,
  fromWireTargetScope,
  toWireTargetScope,
  validateTargetScope,
  type TrajectoryTargetCatalogWire,
} from "./targetScopeModel";

const FDM_MULTILAYER_CATALOG: TrajectoryTargetCatalogWire = {
  discretization: "fdm_multilayer",
  domain_source: "target_domains.json",
  has_verified_magnetic_domain: true,
  topology_fingerprint: "sha256:fdm-topo-1234",
  region_legend_fingerprint: "sha256:reg-1234",
  coordinate_frame: "world_cartesian_m",
  origin_m: [0, 0, 0],
  bounds_min_m: [0, 0, 0],
  bounds_max_m: [200e-9, 200e-9, 20e-9],
  total_sample_count: 1600,
  magnetic_sample_count: 1200,
  default_target_kind: "entire_magnetic_domain",
  allowed_target_kinds: [
    "entire_magnetic_domain",
    "all_recorded_samples",
    "ferromagnet",
    "region",
    "custom_selection",
  ],
  supports_index_roi: true,
  supports_physical_roi: true,
  supports_z_slice: true,
  objects: [
    {
      object_id: "obj_free_layer",
      name: "Free Layer",
      layer_id: "layer_0",
      active_sample_count: 600,
      bounds_min_m: [0, 0, 0],
      bounds_max_m: [200e-9, 200e-9, 10e-9],
    },
    {
      object_id: "obj_fixed_layer",
      name: "Fixed Layer",
      layer_id: "layer_1",
      active_sample_count: 600,
      bounds_min_m: [0, 0, 10e-9],
      bounds_max_m: [200e-9, 200e-9, 20e-9],
    },
  ],
  regions: [
    {
      region_id: "reg_center",
      object_id: "obj_free_layer",
      name: "Center Disk",
      active_sample_count: 200,
      bounds_min_m: [50e-9, 50e-9, 0],
      bounds_max_m: [150e-9, 150e-9, 10e-9],
    },
  ],
  method_support: [
    {
      operation: "temporal_fft",
      allowed_target_kinds: [
        "entire_magnetic_domain",
        "all_recorded_samples",
        "ferromagnet",
        "region",
        "custom_selection",
      ],
      supports_index_roi: true,
      supports_physical_roi: true,
      supports_z_slice: true,
    },
  ],
  warnings: [],
};

const FEM_NODAL_CATALOG: TrajectoryTargetCatalogWire = {
  ...FDM_MULTILAYER_CATALOG,
  discretization: "fem_nodal",
  domain_source: "fem_mesh.json",
  topology_fingerprint: "sha256:fem-mesh-9999",
  supports_index_roi: false,
  supports_physical_roi: true,
  supports_z_slice: false,
  method_support: [
    {
      operation: "temporal_fft",
      allowed_target_kinds: [
        "entire_magnetic_domain",
        "all_recorded_samples",
        "ferromagnet",
        "region",
        "custom_selection",
      ],
      supports_index_roi: false,
      supports_physical_roi: true,
      supports_z_slice: false,
    },
  ],
};

describe("targetScopeModel", () => {
  it("rejects index roi_box and z_range on fem_nodal trajectories fail-closed", () => {
    const res = validateTargetScope(
      { kind: "spatial_roi", roiBox: [0, 8, 0, 8], zRange: [0, 1] },
      FEM_NODAL_CATALOG,
      "temporal_fft",
      "fem_nodal",
    );
    expect(res.valid).toBe(false);
    expect(res.issues.map((i) => i.code)).toContain("fem_index_roi_unsupported");
    expect(res.issues.map((i) => i.code)).toContain("fem_z_slice_unsupported");

    const wireRoi = extractWireIndexRoi(
      { kind: "spatial_roi", roiBox: [0, 8, 0, 8], zRange: [0, 1] },
      FEM_NODAL_CATALOG,
      "fem_nodal",
    );
    expect(wireRoi).toEqual({ roi_box: null, z_range: null });
  });

  it("allows physical_roi_m on fem_nodal and rejects empty physical intersections", () => {
    const validFem = validateTargetScope(
      {
        kind: "ferromagnet",
        objectId: "obj_free_layer",
        physicalRoiM: {
          minM: [20e-9, 20e-9, 0],
          maxM: [100e-9, 100e-9, 10e-9],
          coordinateFrame: "world_cartesian_m",
        },
        weightRule: "fem_p1_lumped_volume_clipped",
      },
      FEM_NODAL_CATALOG,
      "temporal_fft",
    );
    expect(validFem.valid).toBe(true);

    const emptyIntersection = validateTargetScope(
      {
        kind: "ferromagnet",
        objectId: "obj_free_layer",
        physicalRoiM: {
          minM: [500e-9, 500e-9, 0],
          maxM: [600e-9, 600e-9, 10e-9],
          coordinateFrame: "world_cartesian_m",
        },
      },
      FEM_NODAL_CATALOG,
      "temporal_fft",
    );
    expect(emptyIntersection.valid).toBe(false);
    expect(emptyIntersection.issues.map((i) => i.code)).toContain(
      "empty_target_intersection",
    );
  });

  it("blocks entire_magnetic_domain when archive lacks verified magnetic-domain map", () => {
    const sampleOnlyCatalog: TrajectoryTargetCatalogWire = {
      ...FDM_MULTILAYER_CATALOG,
      discretization: "sample_only",
      has_verified_magnetic_domain: false,
      default_target_kind: "all_recorded_samples",
      allowed_target_kinds: ["all_recorded_samples"],
      method_support: [],
    };
    const def = createDefaultTargetScopeFromCatalog(sampleOnlyCatalog);
    expect(def.kind).toBe("all_recorded_samples");

    const invalid = validateTargetScope(
      { kind: "entire_magnetic_domain" },
      sampleOnlyCatalog,
    );
    expect(invalid.valid).toBe(false);
    expect(invalid.issues.map((i) => i.code)).toContain("unverified_magnetic_domain");
  });

  it("requires matching topology_fingerprint on custom_selection and maps wire <-> TS losslessly", () => {
    const mismatch = validateTargetScope(
      {
        kind: "custom_selection",
        topologyFingerprint: "sha256:stale-mesh",
        customIndices: [0, 1, 2],
      },
      FEM_NODAL_CATALOG,
    );
    expect(mismatch.valid).toBe(false);
    expect(mismatch.issues.map((i) => i.code)).toContain("topology_fingerprint_mismatch");

    const wire = toWireTargetScope(
      {
        kind: "region",
        regionId: "reg_center",
        objectId: "obj_free_layer",
        physicalRoiM: {
          minM: [60e-9, 60e-9, 0],
          maxM: [120e-9, 120e-9, 10e-9],
          coordinateFrame: "world_cartesian_m",
        },
        weightRule: "fdm_uniform_active_mask",
      },
      FDM_MULTILAYER_CATALOG,
    );
    expect(wire.kind).toBe("region");
    expect(wire.region_id).toBe("reg_center");
    expect(wire.object_id).toBe("obj_free_layer");
    expect(wire.topology_fingerprint).toBe("sha256:fdm-topo-1234");
    expect(wire.physical_roi_m?.min_m).toEqual([60e-9, 60e-9, 0]);

    const restored = fromWireTargetScope(wire, FDM_MULTILAYER_CATALOG);
    expect(restored.kind).toBe("region");
    if (restored.kind === "region") {
      expect(restored.regionId).toBe("reg_center");
      expect(restored.regionLabel).toBe("Center Disk");
      expect(restored.objectId).toBe("obj_free_layer");
    }
  });

  it("formats simulation provenance separately from analysis compute provenance", () => {
    expect(
      formatSimulationProvenanceSummary({
        discretization: "fem",
        requested_device: "gpu",
        resolved_device: "gpu",
        resolved_backend: "mfem-cuda",
        precision: "fp64",
      }),
    ).toBe("FEM · GPU · mfem-cuda · fp64");

    expect(
      formatAnalysisTelemetryProvenance({
        requested_device: "auto",
        resolved_device: "cpu",
        executed_mode: "cpu",
        backend_label: "rust-fftw",
        estimated_vram_bytes: 0,
        free_vram_bytes: 0,
        usable_vram_bytes: 0,
        tile_count: 1,
        elapsed_ms: 14.2,
      }),
    ).toBe("auto → cpu · rust-fftw · 14.2 ms");
  });

  it("handles sparse Rust serde skip_serializing_if catalogs with omitted empty Vec fields without throwing", () => {
    const sparseCatalog = {
      discretization: "fdm_multilayer",
      domain_source: "target_domains.json",
      has_verified_magnetic_domain: true,
      coordinate_frame: "world_cartesian_m",
      total_sample_count: 32,
      magnetic_sample_count: 32,
      default_target_kind: "entire_magnetic_domain",
      supports_index_roi: true,
      supports_physical_roi: true,
      supports_z_slice: true,
    } as unknown as TrajectoryTargetCatalogWire;

    const validation = validateTargetScope(
      { kind: "entire_magnetic_domain" },
      sparseCatalog,
      "temporal_fft",
    );
    expect(validation.valid).toBe(true);
    expect(validation.warnings).toEqual([]);
    expect(createDefaultTargetScopeFromCatalog(sparseCatalog).kind).toBe(
      "entire_magnetic_domain",
    );
    expect(
      formatTargetScopeSummary(
        { kind: "ferromagnet", objectId: "ferromagnet-free" },
        sparseCatalog,
      ),
    ).toBe("Ferromagnet: ferromagnet-free");
  });
});
