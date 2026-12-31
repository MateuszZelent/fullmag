import { createHash } from "node:crypto";
import { describe, expect, it, vi } from "vitest";

import type { DecodedTextureBlockPayload, TextureResultManifestResourceV2 } from "@/kernel/api/apiTypes";

import { computeBytesSha256Hex } from "../magneticTexturesReportDownload";
import { exportTextureBlocksZarr, MAX_ZARR_EXPORT_BYTES } from "./textureZarrExport";

const descriptor = {block_id:"matrix/unsafe",kind:"bicoherence_sq",codec:"FMTB.v1",
  dtype:"float64_le",shape:[2,2],unit:"1",byte_length:96,sha256:"a".repeat(64)};
const manifest = {result_id:"r",revision:"7",source_id:"s",support:{plane:"xy"},
  provenance:{analysis_device:"cpu"},blocks:[descriptor]} as unknown as TextureResultManifestResourceV2;

function manifestFor(raw: Uint8Array): TextureResultManifestResourceV2 {
  const sha = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest();
  const header = Buffer.alloc(64);
  header.write("FMTB.v1\0",0,"ascii"); header.writeUInt32LE(1,8); header.writeUInt32LE(2,12);
  header.writeBigUInt64LE(2n,16); header.writeBigUInt64LE(2n,24); sha(raw).copy(header,32);
  return {...manifest,blocks:[{...descriptor,sha256:sha(Buffer.concat([header,raw])).toString("hex")}]};
}

function entries(bytes: Uint8Array) {
  const view = new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength);
  const out = new Map<string, Uint8Array>();
  let pos = 0;
  while (view.getUint32(pos,true) === 0x04034b50) {
    const length = view.getUint32(pos+18,true), nameLength = view.getUint16(pos+26,true);
    const name = new TextDecoder().decode(bytes.slice(pos+30,pos+30+nameLength));
    const start = pos+30+nameLength+view.getUint16(pos+28,true);
    out.set(name,bytes.slice(start,start+length));
    pos = start+length;
  }
  expect(view.getUint32(pos,true)).toBe(0x02014b50);
  return out;
}

describe("texture Zarr export", () => {
  it("writes a Zarr v2 group with SI metadata and actual little-endian data", async () => {
    const raw = new Uint8Array(32);
    const view = new DataView(raw.buffer);
    [0.1,0.2,0.3,0.4].forEach((value,i) => view.setFloat64(i*8,value,true));
    const payloadSha256 = await computeBytesSha256Hex(raw);
    const block: DecodedTextureBlockPayload = {magic:"FMTB.v1",version:1,dtype:"f64",
      shape:[2,2],values:new Float64Array(raw.buffer),byteLength:96,payloadSha256};
    const load = vi.fn(async () => block);
    const archive = await exportTextureBlocksZarr(manifestFor(raw),["matrix/unsafe"],load);
    const files = entries(new Uint8Array(await archive.arrayBuffer()));
    const json = (name:string) => JSON.parse(new TextDecoder().decode(files.get(name)));
    expect(json(".zgroup")).toEqual({zarr_format:2});
    expect(json(".zattrs")).toMatchObject({result_id:"r",revision:"7",scope:"full_result_blocks"});
    expect(json("block_0000/.zarray")).toMatchObject({shape:[2,2],chunks:[2,2],dtype:"<f8",order:"C"});
    expect(json("block_0000/.zattrs")).toMatchObject({block_id:"matrix/unsafe",units:"1",payload_sha256:payloadSha256});
    expect(files.get("block_0000/0.0")).toEqual(raw);
    expect(load).toHaveBeenCalledWith("matrix/unsafe");
  });

  it("rejects unknown, oversized, malformed or corrupted blocks", async () => {
    const load = vi.fn();
    await expect(exportTextureBlocksZarr(manifest,["absent"],load)).rejects.toThrow("valid");
    const large = {...manifest,blocks:[{...descriptor,byte_length:MAX_ZARR_EXPORT_BYTES+1}]};
    await expect(exportTextureBlocksZarr(large,[descriptor.block_id],load)).rejects.toThrow("128 MiB");
    expect(load).not.toHaveBeenCalled();
    const block: DecodedTextureBlockPayload = {magic:"FMTB.v1",version:1,dtype:"f64",
      shape:[2,2],values:new Float64Array(4),byteLength:96,payloadSha256:"0".repeat(64)};
    await expect(exportTextureBlocksZarr(manifest,[descriptor.block_id],async()=>block)).rejects.toThrow("checksum");
    await expect(exportTextureBlocksZarr(manifest,[descriptor.block_id],async()=>({...block,shape:[4]}))).rejects.toThrow("dimensions");
    const validPayload = {...block,payloadSha256:await computeBytesSha256Hex(new Uint8Array(32))};
    await expect(exportTextureBlocksZarr(manifest,[descriptor.block_id],async()=>validPayload)).rejects.toThrow("manifest checksum");
  });
});
