import { describe, expect, it } from "vitest";

import {
  bicoherenceEvidenceParameters, branchMeasurementParameters, collectiveMeasurementParameters,
  coreEnergyMeasurementParameters, measurementNumber,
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
