import { describe, expect, it } from "vitest";

import {
  bicoherenceEvidenceParameters, bicoherenceSourceParameters, branchMeasurementParameters, collectiveMeasurementParameters,
  coreEnergyMeasurementParameters, deltaMMeasurementParameters, measurementNumber, parseTextureWavevectors,
} from "./textureDomainMeasurements";

describe("source-bound texture measurement controls", () => {
  it("preserves explicit spatial and drive provenance without asserting symmetry", () => {
    const evidence = {mode_evidence:{source_id:"run-1", mesh_id:"mesh-1", symmetry:"periodic"},
      drive_evidence:{source_id:"drive-1", kind:"verified_off"}, drive_signal:[0, 0]};
    expect(bicoherenceEvidenceParameters(JSON.stringify(evidence))).toEqual(evidence);
    expect(bicoherenceEvidenceParameters("")).toEqual({});
    expect(() => bicoherenceEvidenceParameters('{"mode_evidence":{"source_id":"run"}}')).toThrow("mesh_id");
    expect(() => bicoherenceEvidenceParameters('{"drive_evidence":{"source_id":"d","kind":"measured"}}')).toThrow("drive_signal");
    expect(() => bicoherenceEvidenceParameters('{"axisymmetric_symmetry_verified":"true"}')).toThrow("boolean");
    expect(() => bicoherenceEvidenceParameters('{"source_path":"/tmp/data"}')).toThrow("Unsupported");
  });

  it("distinguishes a selected coordinate from samples of the measured field", () => {
    expect(bicoherenceSourceParameters("track_y", "")).toEqual({coordinate:"y"});
    const sample = {cell_indices_yx:[[16,63]], readout_weights:[[1,0,0]]};
    const request = JSON.stringify(sample);
    expect(bicoherenceSourceParameters("recorded_readout", request)).toEqual({recorded_readout:sample});
    expect(() => bicoherenceSourceParameters("track_x", request)).toThrow("Unsupported");
    expect(() => bicoherenceSourceParameters("recorded_3ms", request)).toThrow("4");
    expect(() => bicoherenceSourceParameters("recorded_readout", JSON.stringify({...sample, drive_signal:[0]})))
      .toThrow("Unsupported");
    for (const cell_indices_yx of [[[-1,0]], [[0,0.5]], [[0,0],[0,0]], [[0,"0"]]]) {
      expect(() => bicoherenceSourceParameters("recorded_readout", JSON.stringify({...sample, cell_indices_yx})))
        .toThrow("cell");
    }
    for (const readout_weights of [[[0,0,0]], [[1,0]], [[true,0,0]], [[1,0,0],[0,0,0]]]) {
      expect(() => bicoherenceSourceParameters("recorded_readout", JSON.stringify({...sample, readout_weights})))
        .toThrow("readout_weights");
    }
  });

  it("keeps angular templates separate from evidence supplied for a trajectory", () => {
    const real = [[1,0,0],[0,1,0],[-1,0,0],[0,-1,0]];
    const mode = {frequency_hz:1e9, m:-1, real, imag:real.map(() => [0,0,0])};
    const request = {cell_indices_yx:[[1,2],[2,1],[1,0],[0,1]], readout_weights:real,
      equilibrium_frame_index:2, helicity:-1, modes:[mode]};
    expect(bicoherenceSourceParameters("recorded_3ms", JSON.stringify(request))).toEqual({recorded_3ms:request});
    for (const change of [{axisymmetric_symmetry_verified:true}, {helicity:0}, {equilibrium_frame_index:-1},
      {modes:[]}, {modes:[mode,mode]}, {modes:[{...mode,m:9}]}, {modes:[{...mode,imag:[]}]}]) {
      expect(() => bicoherenceSourceParameters("recorded_3ms", JSON.stringify({...request,...change}))).toThrow();
    }
  });

  it("keeps diffusion qualification and orbit evidence explicit", () => {
    const orbit = {disk_centers_m:{a:[1e-8, 2e-8]}, polarities:{a:-1}};
    expect(collectiveMeasurementParameters("rigid", 0.25, JSON.stringify(orbit), '{"min_r_squared":0.95}'))
      .toEqual({msd_analysis:{dimension:2, max_lag_fraction:0.25, removal_method:"rigid",
        gate:{min_r_squared:0.95}}, orbit_phases:orbit});
    expect(collectiveMeasurementParameters("none", 0.5, "", ""))
      .toEqual({msd_analysis:{dimension:2, max_lag_fraction:0.5, removal_method:"none"}});
    expect(() => collectiveMeasurementParameters("drift", 0, "", "")).toThrow("lag");
    expect(() => collectiveMeasurementParameters("drift", 0.25, '{"polarities":{}}', "")).toThrow("disk_centers");
    expect(() => collectiveMeasurementParameters("drift", 0.25, "[]", "")).toThrow("JSON object");
  });

  it("requests only source-labelled local energy for the selected track", () => {
    expect(coreEnergyMeasurementParameters("track-1", " core_energy "))
      .toEqual({track_id:"track-1", compute_bicoherence:false,
        core_energy_polarity:{group:"core_energy", use_reference:false}});
    expect(() => coreEnergyMeasurementParameters(null, "core_energy")).toThrow("track");
    expect(() => coreEnergyMeasurementParameters("track-1", "")).toThrow("group");
  });

  it("requires a real source group and finite exchange threshold", () => {
    expect(branchMeasurementParameters(" sweep ", 0.45))
      .toEqual({branch_tracking:{group:"sweep", min_subspace_exchange:0.45, use_reference:false}});
    expect(branchMeasurementParameters("sweep", 0.45, {kind:"saved_run", id:"run-1", stage:"stage"}))
      .toEqual({branch_tracking:{group:"sweep", min_subspace_exchange:0.45, use_reference:true},
        reference_source:{kind:"saved_run", run_id:"run-1", stage_id:"stage", dataset_id:null}});
    expect(() => branchMeasurementParameters("sweep", 0.45, {kind:"artifact_path", id:""})).toThrow("identity");
    expect(() => branchMeasurementParameters("", 0.45)).toThrow("group");
    expect(() => branchMeasurementParameters("sweep", NaN)).toThrow("exchange");
    expect(measurementNumber(null)).toBe("Unavailable");
    expect(measurementNumber(0)).toBe("0");
  });
});


describe("explicit texture wave vectors", () => {
  it("passes SI wave vectors to the collective analysis", () => {
    expect(parseTextureWavevectors("")).toEqual([]);
    expect(parseTextureWavevectors("[[1e7,0],[0,-2e7]]")).toEqual([[1e7,0],[0,-2e7]]);
    expect(collectiveMeasurementParameters("drift", 0.25, "", "", "[[1e7,0]]"))
      .toEqual({msd_analysis:{dimension:2, max_lag_fraction:0.25, removal_method:"drift"}, k_vectors_rad_m:[[1e7,0]]});
    expect(() => parseTextureWavevectors("[[1,2,3]]")).toThrow("pairs");
    expect(() => parseTextureWavevectors('[[1,"2"]]')).toThrow("pairs");
    expect(() => collectiveMeasurementParameters("drift", 0.75, "", "")).toThrow("lag");
  });
});


describe("measured magnetization and crystal evidence", () => {
  it("requires a declared baseline and a bounded region", () => {
    const roi = {baseline:"first_frame", region:{kind:"roi", bounds_uv_m:[0,1e-8,0,1e-8]}};
    expect(deltaMMeasurementParameters(JSON.stringify(roi))).toEqual({delta_m_measurement:roi});
    const ref = {...roi, baseline:"reference"};
    expect(() => deltaMMeasurementParameters(JSON.stringify(ref))).toThrow("reference");
    expect(deltaMMeasurementParameters(JSON.stringify(ref), {kind:"saved_run", id:"r1"}))
      .toEqual({delta_m_measurement:ref, reference_source:{kind:"saved_run", run_id:"r1", stage_id:null, dataset_id:null}});
    expect(() => deltaMMeasurementParameters('{"baseline":"first_frame","region":{"kind":"cores","track_ids":["a"],"radius_m":0}}'))
      .toThrow("radius");
    expect(() => deltaMMeasurementParameters('{"baseline":"first_frame","region":{"kind":"roi","bounds_uv_m":[1,0,0,1]}}'))
      .toThrow("ROI");
  });
  it("requires k vectors for a primitive lattice declaration", () => {
    expect(collectiveMeasurementParameters("drift", .25, "", "", "[[1e7,0]]", "[[4e-8,0]]"))
      .toMatchObject({crystal_primitive_vectors_m:[[4e-8,0]]});
    expect(() => collectiveMeasurementParameters("drift", .25, "", "", "", "[[4e-8,0]]")).toThrow("requires");
  });
});
