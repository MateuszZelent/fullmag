import { describe, expect, it } from "vitest";
import { drivenJob, readDrivenEvidence } from "./textureDrivenEvidence";
import type { TextureSourceProof } from "./textureSceneBinding";

const proof: TextureSourceProof = {kind:"saved_study",sha256:"a".repeat(64),scopeSha256:"b".repeat(64),
  discretization:"fdm",execution:"c".repeat(64)};
const binding = {proof,objectId:"film",supportSha256:"d".repeat(64)};
const envelope = (kind: string, parameters: Record<string,unknown>) => ({
  schema:"fullmag.texture_driven_evidence.v1",kind,phasor_convention:"exp_plus_i_omega_t",
  provenance:{producer:"measurement",measurement_id:"sample-1",source_proof:proof,object_id:binding.objectId,support_sha256:binding.supportSha256},parameters,
});
const tensor = {real:[[[1,0],[0,1]]],imag:[[[-1,0],[0,-2]]]};
const probe = {
  schema:"fullmag.magnetic_driven_smoke_measurement.v1",status:"diagnostic_only",drive_amplitude_B_T:0.001,
  sources:Object.fromEntries(["control","drive_x","drive_y"].map((r,i) =>
    [r,{output_run_id:"run-"+i,store_sha256:String(i+1).repeat(64)}])),
  measurement:{phasor:"exp_plus_i_omega_t",susceptibility:"M/H dimensionless SI",
    accepted:[{frequency_hz:1e9,chi_real:[[1,0],[0,1]],chi_imag:[[-1,0],[0,-2]],dichroism:0.2}]},
};

describe("driven evidence", () => {
  it("previews full and half probe reports separately and never binds independent runs to a scene", () => {
    for (const amplitude of [0.001,0.0005]) {
      const evidence = readDrivenEvidence({...probe,drive_amplitude_B_T:amplitude});
      expect(evidence).toMatchObject({kind:"external_probe",amplitudeT:amplitude,samples:[{frequencyHz:1e9}]});
      expect(() => drivenJob(evidence,binding)).toThrow("External probe");
    }
    expect(() => readDrivenEvidence({...probe,sources:{...probe.sources,drive_y:probe.sources.control}}))
      .toThrow("distinct");
    expect(() => readDrivenEvidence({...probe,measurement:{...probe.measurement,susceptibility:"A/m"}}))
      .toThrow("units");
  });

  it("sends a tensor only to the same source and phasor", () => {
    const evidence = readDrivenEvidence(envelope("susceptibility",{driven_response:{
      frequencies_hz:[1e9],susceptibility_tensor:tensor}}));
    expect(drivenJob(evidence,binding)).toMatchObject({operation:"classify_modes",
      phasor:"exp_plus_i_omega_t",expectedSourceProof:proof,
      parameters:{driven_response:{frequencies_hz:[1e9],susceptibility_tensor:tensor}}});
    expect(() => drivenJob(evidence,{...binding,proof:{...proof,scopeSha256:"e".repeat(64)}})).toThrow("does not match");
    expect(() => drivenJob(evidence,null)).toThrow("does not match");
    expect(() => drivenJob(evidence,{...binding,objectId:"other"})).toThrow("does not match");
    expect(() => drivenJob(evidence,{...binding,supportSha256:"e".repeat(64)})).toThrow("does not match");
    expect(() => readDrivenEvidence(envelope("susceptibility",{susceptibility_tensor:tensor,frequencies_hz:[1e9,2e9]})))
      .toThrow("shape");
  });

  it("requires independent paired drives with the same equilibrium and phasor", () => {
    const drive = {frequencies_hz:[1e9],excitation_field_a_per_m:[1,0,0],
      mean_magnetization_complex:{real:[[1,0]],imag:[[0,1]]},equilibrium_sha256:"d".repeat(64)};
    const dx = drive, dy = {...drive,excitation_field_a_per_m:[0,1,0]};
    const make = (y: unknown) => envelope("susceptibility",{driven_response:{drive_x:dx,drive_y:y}});
    expect(drivenJob(readDrivenEvidence(make(dy)),binding).parameters).toHaveProperty("driven_response.drive_y");
    expect(() => readDrivenEvidence(make(dx))).toThrow("independent");
    expect(() => readDrivenEvidence(make({...dy,equilibrium_sha256:"e".repeat(64)}))).toThrow("equilibrium");
    expect(() => readDrivenEvidence(make({...dy,phasor_convention:"exp_minus_i_omega_t"}))).toThrow("phasors");
  });

  it("requires RF fields and diagnostic IDs, and sends FRC without requesting bicoherence", () => {
    const eq = [[[0,0,1],[0,0,1]],[[0,0,1],[0,0,1]]];
    const mode = {mode_id:"m1",frequency_hz:1e9,source_kind:"modal_eigen",real:eq,imag:eq};
    const rf = {equilibrium:eq,x_coords_m:[0,1e-9],y_coords_m:[0,1e-9],modes:[mode],rf_diagnostics:{m1:{alpha:0.01}}};
    expect(drivenJob(readDrivenEvidence(envelope("rf",rf)),binding)).toMatchObject({
      operation:"classify_modes",parameters:rf});
    expect(() => readDrivenEvidence(envelope("rf",{...rf,rf_diagnostics:{missing:{alpha:0.01}}}))).toThrow("mode IDs");
    const frc = {frequencies_hz:[1,2,3,4,5],power_p:[1,2,3,4,5],power_definition:"orbit area"};
    expect(drivenJob(readDrivenEvidence(envelope("frc",{driven_frc:frc})),binding)).toMatchObject({
      operation:"bicoherence_3ms",parameters:{driven_frc:frc,compute_bicoherence:false}});
    expect(() => readDrivenEvidence(envelope("frc",{driven_frc:{...frc,floquet_artifact:{manifest:{}}}})))
      .toThrow("together");
  });
});
