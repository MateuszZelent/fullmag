import { describe, expect, it } from "vitest";
import type { DecodedTextureBlockPayload, TextureResultManifestResourceV2 } from "@/kernel/api/apiTypes";
import { hydrateRecordedModeProfiles } from "./magneticTexturesData";

function fixture() {
  const r = Array.from({length:16}, (_,i)=>i*1e-9);
  const phi = Array.from({length:32}, (_,i)=>-Math.PI + 2*Math.PI*i/32);
  const mask = Float64Array.from({length:16*32}, (_,i)=>i%16 === 0 ? 0 : 1);
  const blocks: Record<string, {shape:number[]; values:Float64Array}> = {
    mask:{shape:[32,16], values:mask},
    polar:{shape:[32,16,3],values:Float64Array.from({length:32*16*3}, (_,i)=>[1,2,3][i%3])},
    radial:{shape:[16,2],values:Float64Array.from({length:32}, (_,i)=>[4,5][i%2])},
  };
  const descriptors = Object.entries(blocks).map(([id,b])=>({block_id:id, shape:b.shape})) as
    unknown as TextureResultManifestResourceV2["blocks"];
  const load = async (id:string): Promise<DecodedTextureBlockPayload> => ({
    magic:"FMTB",version:1,dtype:"f64",shape:blocks[id].shape,values:blocks[id].values,
    byteLength:blocks[id].values.byteLength,
  });
  const summary = {mode_profiles:{schema:"recorded_mode_profiles.v1",center_xy_m:[0,0],
    r_m:r,phi_rad:phi,coverage_block:"mask",projection:"tangent_psi",
    phasor_convention:"exp_plus_i_omega_t",polar_columns:["psi_real","psi_imag","vector_amplitude"],
    min_ring_coverage:0.75,modes:[{mode_id:"recorded_0",polar_block:"polar",radial_block:"radial",radial_m:1}]}};
  return {summary,descriptors,load,blocks};
}
describe("recorded mode profile blocks", ()=>{
  it("hydrates the selected mode and preserves mask and missing radial rings", async ()=>{
    const {summary,descriptors,load} = fixture();
    const result = await hydrateRecordedModeProfiles(summary,descriptors,["recorded_0"],load);
    expect(result?.maps.recorded_0.psiRe[1]).toBe(1);
    expect(result?.maps.recorded_0.vectorAmplitude[1]).toBe(3);
    expect(result?.maps.recorded_0.sampleMask[0]).toBe(0);
    expect(result?.maps.recorded_0.stokesS3.every(Number.isNaN)).toBe(true);
    expect(result?.radial.recorded_0.abs[0]).toBeNaN();
    expect(result?.radial.recorded_0.abs[1]).toBeCloseTo(Math.hypot(4,5));
  });
  it("rejects mismatched identities and malformed blocks", async ()=>{
    const {summary,descriptors,load,blocks} = fixture();
    await expect(hydrateRecordedModeProfiles(summary,descriptors,["other"],load)).rejects.toThrow("identity");
    await expect(hydrateRecordedModeProfiles(summary,descriptors.filter(d=>d.block_id!=="polar"),
      ["recorded_0"],load)).rejects.toThrow("dimensions");
    blocks.mask.values[0]=0.5;
    await expect(hydrateRecordedModeProfiles(summary,descriptors,["recorded_0"],load)).rejects.toThrow("mask");
  });
});
