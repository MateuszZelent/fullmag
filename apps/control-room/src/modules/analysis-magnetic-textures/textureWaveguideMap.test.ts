import { createHash } from "node:crypto";
import { describe, expect, it, vi } from "vitest";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { TextureResultManifestResourceV2 } from "@/kernel/api/apiTypes";
import { loadWaveguideMap, nearestWaveguideAxisIndex, waveguideAxisIndex, waveguideMapDefinition,
  waveguideSpectrum, waveguideWindowAt } from "./textureWaveguideMap";

const sha = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex");

function fixture(t = 6, s = 2, win = 4) {
  const nf = Math.floor(win/2)+1;
  const windows = Array.from({length:Math.floor((t-win)/(win/2))+1}, (_,i)=>{
    const start_index=i*win/2;
    return {start_index,end_index_exclusive:start_index+win,center_time_s:(start_index+(win-1)/2)*1e-12};
  });
  const arrays = [
    ["t","s",[t],Array.from({length:t},(_,i)=>i*1e-12)],
    ["s","m",[s],Array.from({length:s},(_,i)=>i/(s-1)*1e-9)],
    ["f","Hz",[nf],Array.from({length:nf},(_,i)=>i*1e9)],
    ["map","1",[t,s],Array.from({length:t*s},(_,i)=>i*0.01)],
    ["valid","1",[t,s],Array(t*s).fill(1)],
    ["spectra","1",[windows.length,s,nf],Array.from({length:windows.length*s*nf},(_,i)=>i*0.01)],
    ["spectra_valid","1",[windows.length,s,nf],Array.from({length:windows.length*s*nf},(_,i)=>i===1?0:1)],
  ] as const;
  const payloads = new Map<string, {magic:string;dtype:"f64";shape:readonly number[];values:Float64Array;
    byteLength:number;payloadSha256:string}>();
  const blocks = arrays.map(([id,unit,shape,raw])=>{
    const values = Float64Array.from(raw);
    const payload = Buffer.alloc(values.length*8);
    values.forEach((v,i)=>payload.writeDoubleLE(v,i*8));
    const hash = sha(payload);
    const encoded = Buffer.alloc(48+shape.length*8+payload.length);
    encoded.write("FMTB.v1"); encoded.writeUInt32LE(1,8); encoded.writeUInt32LE(shape.length,12);
    shape.forEach((n,i)=>encoded.writeBigUInt64LE(BigInt(n),16+i*8));
    Buffer.from(hash,"hex").copy(encoded,16+shape.length*8);
    payload.copy(encoded,48+shape.length*8);
    payloads.set(id,{magic:"FMTB.v1",dtype:"f64",shape,values,byteLength:encoded.length,payloadSha256:hash});
    return {block_id:id,kind:id,codec:"FMTB.v1",dtype:"float64_le",shape,unit,
      byte_length:encoded.length,sha256:sha(encoded)};
  });
  const manifest = {schema_version:"fullmag.magnetic_textures.v1",result_id:"result",
    revision:"r",source_id:"source",frame_count:t,track_count:0,event_count:0,gap_count:0,
    summary:{operation:"waveguide",waveguide_map:{schema:"waveguide_map.v1",times_block_id:"t",s_block_id:"s",
      frequencies_block_id:"f",map_block_id:"map",map_valid_block_id:"valid",spectra_block_id:"spectra",
      spectra_valid_block_id:"spectra_valid",windows,component:"z",units:"1",s_unit:"m",time_unit:"s",
      frequency_unit:"Hz",s_range_m:[0,1e-9],source_id:"source",propagation_direction:null,
      direction_evidence:null,spectral_normalization:"one_sided_mean_square_per_bin",window_function:"hann"}},
    blocks} as unknown as TextureResultManifestResourceV2;
  const block = vi.fn(async (_id:string, key:string)=>({status:"ready",data:payloads.get(key)}));
  const api = {analysis:{textures:{block}}} as unknown as ControlRoomApi;
  return {manifest,api,block,payloads};
}

describe("measured waveguide maps",()=>{
  it("loads verified blocks and keeps masks, physical axes, windows and direction",async()=>{
    const f=fixture(), definition=waveguideMapDefinition(f.manifest)!;
    const data=await loadWaveguideMap(f.api,"result",definition,new AbortController().signal);
    expect(f.block).toHaveBeenCalledTimes(7);
    expect(f.block.mock.calls.every(([id])=>id==="result")).toBe(true);
    expect(definition.direction).toBeNull();
    expect(data.positions[1]).toBe(1e-9);
    expect(waveguideWindowAt(data,1e-12)).toBe(0);
    expect(waveguideWindowAt(data,4e-12)).toBe(1);
    expect(waveguideWindowAt(data,20e-12)).toBeNull();
    expect(waveguideSpectrum(data,0,0)).toEqual([0,null,0.02]);
    expect(waveguideSpectrum(data,1,1)).toEqual([0.09,0.1,0.11]);
    expect(waveguideSpectrum(data,2,0)).toBeNull();
  });
  it("rejects altered payloads and invalid masks",async()=>{
    const f=fixture(), definition=waveguideMapDefinition(f.manifest)!;
    f.payloads.get("map")!.values[0]=4;
    await expect(loadWaveguideMap(f.api,"result",definition,new AbortController().signal)).rejects.toThrow("SHA-256");
    const g=fixture();
    const mask=g.payloads.get("valid")!;
    // An authentic block can still contain invalid mask values.
    const original=g.manifest.blocks.find(b=>b.block_id==="valid")!;
    const changed=Float64Array.from(mask.values); changed[0]=2;
    const raw=Buffer.alloc(changed.length*8); changed.forEach((v,i)=>raw.writeDoubleLE(v,i*8));
    const hash=sha(raw); mask.values[0]=2; mask.payloadSha256=hash;
    const encoded=Buffer.alloc(original.byte_length);
    encoded.write("FMTB.v1"); encoded.writeUInt32LE(1,8); encoded.writeUInt32LE(2,12);
    original.shape.forEach((n,i)=>encoded.writeBigUInt64LE(BigInt(n),16+i*8));
    Buffer.from(hash,"hex").copy(encoded,32); raw.copy(encoded,64);
    (original as {sha256:string}).sha256=sha(encoded);
    await expect(loadWaveguideMap(g.api,"result",waveguideMapDefinition(g.manifest)!,new AbortController().signal))
      .rejects.toThrow("invalid coordinates, values or masks");
  });
  it("rejects missing data, mismatched units and oversized descriptors before fetch",()=>{
    const f=fixture();
    expect(waveguideMapDefinition({...f.manifest,summary:{}})).toBeNull();
    const altered=(patch:Record<string,unknown>)=>({...f.manifest,blocks:f.manifest.blocks.map(b=>b.block_id==="map"?{...b,...patch}:b)});
    expect(()=>waveguideMapDefinition(altered({unit:"m"}))).toThrow();
    expect(()=>waveguideMapDefinition(altered({byte_length:9_000_000}))).toThrow();
    expect(()=>waveguideMapDefinition(altered({shape:[1,1]}))).toThrow();
    expect(f.block).not.toHaveBeenCalled();
  });
  it("resolves nonuniform axes in physical coordinates",()=>{
    const axis=Float64Array.from([0,1,2,10]);
    expect(waveguideAxisIndex(axis,0.5)).toBe(2);
    expect(nearestWaveguideAxisIndex(axis,6)).toBe(2);
    expect(nearestWaveguideAxisIndex(axis,9)).toBe(3);
    expect(waveguideAxisIndex(axis,NaN)).toBeNull();
  });
  it("accepts a bounded 801-frame inspection manifest without loading blocks",()=>{
    const f=fixture(801,128,64);
    expect(waveguideMapDefinition(f.manifest)?.blocks).toHaveLength(7);
    expect((f.manifest.summary.waveguide_map as {windows:unknown[]}).windows).toHaveLength(24);
    expect(f.block).not.toHaveBeenCalled();
  });
});
