import type {
  DecodedTextureBlockPayload, TextureResultManifestResourceV2,
} from "@/kernel/api/apiTypes";

import { computeBytesSha256Hex } from "../magneticTexturesReportDownload";

type Descriptor = TextureResultManifestResourceV2["blocks"][number];
export const MAX_ZARR_EXPORT_BYTES = 128 * 1024 * 1024;

const encoder = new TextEncoder();
const json = (value: unknown) => encoder.encode(JSON.stringify(value));
const crcTable = Uint32Array.from({length:256}, (_, n) => {
  let c = n;
  for (let k=0;k<8;k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (const byte of bytes) crc = crcTable[(crc ^ byte) & 255]! ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

function header(size: number, signature: number): [Uint8Array, DataView] {
  const bytes = new Uint8Array(size);
  const view = new DataView(bytes.buffer);
  view.setUint32(0, signature, true);
  return [bytes, view];
}

/** ZIP with stored entries. Zarr chunks remain directly readable without a decompressor. */
function zipStored(files: readonly {name: string; bytes: Uint8Array}[]): Blob {
  const local: ArrayBuffer[] = [], central: ArrayBuffer[] = [];
  let offset = 0, centralSize = 0;
  for (const file of files) {
    const name = encoder.encode(file.name), crc = crc32(file.bytes);
    const [lh, lv] = header(30, 0x04034b50);
    lv.setUint16(4,20,true); lv.setUint16(6,0x800,true); lv.setUint16(12,0x21,true);
    lv.setUint32(14,crc,true); lv.setUint32(18,file.bytes.byteLength,true); lv.setUint32(22,file.bytes.byteLength,true);
    lv.setUint16(26,name.length,true);
    const [ch, cv] = header(46, 0x02014b50);
    cv.setUint16(4,20,true); cv.setUint16(6,20,true); cv.setUint16(8,0x800,true); cv.setUint16(14,0x21,true);
    cv.setUint32(16,crc,true); cv.setUint32(20,file.bytes.byteLength,true); cv.setUint32(24,file.bytes.byteLength,true);
    cv.setUint16(28,name.length,true); cv.setUint32(42,offset,true);
    const copy = new Uint8Array(file.bytes.byteLength);
    copy.set(file.bytes);
    local.push(lh.buffer as ArrayBuffer,name.slice().buffer as ArrayBuffer,copy.buffer);
    central.push(ch.buffer as ArrayBuffer,name.slice().buffer as ArrayBuffer);
    offset += lh.length + name.length + file.bytes.length;
    centralSize += ch.length + name.length;
  }
  if (files.length > 65535 || offset + centralSize >= 0xffffffff) throw new Error("ZIP64 export is unavailable.");
  const [end, ev] = header(22, 0x06054b50);
  ev.setUint16(8,files.length,true); ev.setUint16(10,files.length,true);
  ev.setUint32(12,centralSize,true); ev.setUint32(16,offset,true);
  return new Blob([...local,...central,end.buffer as ArrayBuffer], {type:"application/zip"});
}

function littleEndianBytes(block: DecodedTextureBlockPayload): {bytes: Uint8Array; dtype: string} {
  const width = block.dtype === "f64" ? 8 : block.dtype === "u8" ? 1 : 4;
  const bytes = new Uint8Array(block.values.length * width), view = new DataView(bytes.buffer);
  block.values.forEach((value, i) => {
    if (block.dtype === "f64") view.setFloat64(i*width,value,true);
    else if (block.dtype === "f32") view.setFloat32(i*width,value,true);
    else if (block.dtype === "i32") view.setInt32(i*width,value,true);
    else view.setUint8(i,value);
  });
  return {bytes, dtype:block.dtype === "f64" ? "<f8" : block.dtype === "f32" ? "<f4" : block.dtype === "i32" ? "<i4" : "|u1"};
}

function fmtbBytes(block: DecodedTextureBlockPayload, payload: Uint8Array, digest: string): Uint8Array {
  if (!/^[0-9a-f]{64}$/i.test(digest)) throw new Error("Missing FMTB payload checksum.");
  const headerSize = 48 + 8 * block.shape.length;
  const bytes = new Uint8Array(headerSize + payload.length), view = new DataView(bytes.buffer);
  bytes.set(encoder.encode("FMTB.v1\0"));
  view.setUint32(8, {f64:1,f32:2,i32:3,u8:4}[block.dtype], true);
  view.setUint32(12, block.shape.length, true);
  block.shape.forEach((size,i) => view.setBigUint64(16+8*i,BigInt(size),true));
  const digestOffset = 16 + 8 * block.shape.length;
  for (let i=0;i<32;i++) bytes[digestOffset+i] = parseInt(digest.slice(2*i,2*i+2),16);
  bytes.set(payload,headerSize);
  return bytes;
}

/** Export selected immutable result blocks as a Zarr v2 ZIP, preserving SI units and provenance. */
export async function exportTextureBlocksZarr(
  manifest: TextureResultManifestResourceV2, ids: readonly string[],
  load: (id: string) => Promise<DecodedTextureBlockPayload>,
): Promise<Blob> {
  const wanted = new Set(ids);
  const descriptors = manifest.blocks.filter(b => wanted.has(b.block_id));
  if (!wanted.size || descriptors.length !== wanted.size) throw new Error("Select valid result blocks.");
  if (descriptors.some(d => !Number.isSafeInteger(d.byte_length) || d.byte_length < 0) ||
      descriptors.reduce((n,d) => n+d.byte_length,0) > MAX_ZARR_EXPORT_BYTES) {
    throw new Error("Selected blocks exceed the 128 MiB browser limit. Export large maps from Python.");
  }
  const files: {name:string; bytes:Uint8Array}[] = [
    {name:".zgroup",bytes:json({zarr_format:2})},
    {name:".zattrs",bytes:json({schema:"fullmag.magnetic_textures.zarr.v1",result_id:manifest.result_id,
      revision:manifest.revision,source_id:manifest.source_id,spatial_support:manifest.support,
      provenance:manifest.provenance,scope:"full_result_blocks"})},
  ];
  for (let i=0;i<descriptors.length;i++) {
    const d: Descriptor = descriptors[i]!;
    const block = await load(d.block_id);
    const expectedDtype = {f64:"float64_le",f32:"float32_le",i32:"int32_le",u8:"uint8"}[block.dtype];
    if (d.codec !== "FMTB.v1" || block.magic !== "FMTB.v1" || d.dtype !== expectedDtype || block.shape.length !== d.shape.length || block.shape.some((n,k) => n !== d.shape[k]) ||
        block.shape.some(n => !Number.isSafeInteger(n) || n < 0) ||
        block.shape.reduce((n,v) => n*v,1) !== block.values.length ||
        block.byteLength !== d.byte_length) {
      throw new Error(`Block ${d.block_id} has inconsistent dimensions or size.`);
    }
    const {bytes,dtype} = littleEndianBytes(block);
    const digest = await computeBytesSha256Hex(bytes);
    if (!block.payloadSha256 || digest !== block.payloadSha256.toLowerCase()) {
      throw new Error(`Block ${d.block_id} failed its payload checksum.`);
    }
    const encoded = fmtbBytes(block, bytes, digest);
    if (encoded.byteLength !== d.byte_length || await computeBytesSha256Hex(encoded) !== d.sha256.toLowerCase()) {
      throw new Error(`Block ${d.block_id} failed its manifest checksum.`);
    }
    const path = `block_${String(i).padStart(4,"0")}`;
    const chunks = block.shape.map(n => Math.max(1,n));
    files.push({name:`${path}/.zarray`,bytes:json({zarr_format:2,shape:block.shape,chunks,dtype,
      compressor:null,fill_value:null,order:"C",filters:null})},
      {name:`${path}/.zattrs`,bytes:json({block_id:d.block_id,kind:d.kind,units:d.unit,
        source_descriptor_sha256:d.sha256,payload_sha256:block.payloadSha256 ?? null})});
    if (block.values.length) files.push({name:`${path}/${block.shape.length ? block.shape.map(()=>0).join(".") : "0"}`,bytes});
  }
  return zipStored(files);
}
