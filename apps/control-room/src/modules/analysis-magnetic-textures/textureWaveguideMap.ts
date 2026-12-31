import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { DecodedTextureBlockPayload, TextureResultManifestResourceV2 } from "@/kernel/api/apiTypes";

import { computeBytesSha256Hex } from "./magneticTexturesReportDownload";

const MAX_BLOCK_BYTES = 8 * 1024 * 1024 + 72;
const MAX_TOTAL_BYTES = 16 * 1024 * 1024 + 1024;

type Descriptor = TextureResultManifestResourceV2["blocks"][number];
type Window = { readonly start_index: number; readonly end_index_exclusive: number; readonly center_time_s: number };

export interface WaveguideMapDefinition {
  readonly sourceId: string;
  readonly component: string;
  readonly direction: -1 | 1 | null;
  readonly directionEvidence: string | null;
  readonly spatialRange: readonly [number, number];
  readonly windows: readonly Window[];
  readonly windowFunction: string;
  readonly normalization: string;
  readonly blocks: readonly Descriptor[];
}

export interface WaveguideMapData {
  readonly definition: WaveguideMapDefinition;
  readonly times: Float64Array;
  readonly positions: Float64Array;
  readonly frequencies: Float64Array;
  readonly map: Float64Array;
  readonly mapValid: Float64Array;
  readonly spectra: Float64Array;
  readonly spectraValid: Float64Array;
}

const record = (v: unknown): Record<string, unknown> =>
  v && typeof v === "object" && !Array.isArray(v) ? v as Record<string, unknown> : {};
const finite = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
const integer = (v: unknown): v is number => finite(v) && Number.isSafeInteger(v) && v >= 0;
const sameShape = (a: readonly number[], b: readonly number[]) =>
  a.length === b.length && a.every((n, i) => n === b[i]);

/** Validate the public manifest before requesting any binary data. */
export function waveguideMapDefinition(manifest: TextureResultManifestResourceV2): WaveguideMapDefinition | null {
  const m = record(manifest.summary.waveguide_map);
  if (!Object.keys(m).length) return null;
  if (m.schema !== "waveguide_map.v1" || m.s_unit !== "m" || m.time_unit !== "s" || m.frequency_unit !== "Hz" ||
      m.units !== "1" || typeof m.source_id !== "string" || !m.source_id ||
      typeof m.component !== "string" || !m.component ||
      typeof m.window_function !== "string" || !m.window_function ||
      typeof m.spectral_normalization !== "string" || !m.spectral_normalization ||
      !Array.isArray(m.s_range_m) || m.s_range_m.length !== 2 ||
      !m.s_range_m.every(finite) || m.s_range_m[0] >= m.s_range_m[1] ||
      !Array.isArray(m.windows) || !m.windows.length || m.windows.length > 128 ||
      !(m.propagation_direction == null || m.propagation_direction === -1 || m.propagation_direction === 1) ||
      (m.propagation_direction != null && m.direction_evidence !== "declared")) {
    throw new Error("Waveguide map metadata is incomplete or has unsupported units.");
  }
  const ids = [m.times_block_id, m.s_block_id, m.frequencies_block_id, m.map_block_id,
    m.map_valid_block_id, m.spectra_block_id, m.spectra_valid_block_id];
  if (!ids.every((id): id is string => typeof id === "string" && !!id) || new Set(ids).size !== ids.length)
    throw new Error("Waveguide map block identities are invalid.");
  const blocks = ids.map(id => {
    const b = manifest.blocks.find(item => item.block_id === id);
    if (!b || b.codec !== "FMTB.v1" || b.dtype !== "float64_le" || !b.shape.length ||
        b.shape.some(d => !integer(d) || d === 0) || !integer(b.byte_length) || b.byte_length > MAX_BLOCK_BYTES ||
        !/^[0-9a-f]{64}$/i.test(b.sha256)) throw new Error("Waveguide map block descriptor is invalid.");
    const cells = b.shape.reduce((a, n) => a * n, 1);
    if (!Number.isSafeInteger(cells) || 48 + b.shape.length * 8 + cells * 8 !== b.byte_length)
      throw new Error("Waveguide map block size does not match its shape.");
    return b;
  });
  if (blocks.reduce((sum, b) => sum + b.byte_length, 0) > MAX_TOTAL_BYTES)
    throw new Error("Waveguide map exceeds the 16 MiB inspection limit.");
  const [t, s, f, map, mask, spectra, spectraMask] = blocks as [Descriptor, Descriptor, Descriptor, Descriptor, Descriptor, Descriptor, Descriptor];
  const windows: Window[] = m.windows.map((raw: unknown) => {
    const w = record(raw);
    if (!integer(w.start_index) || !integer(w.end_index_exclusive) ||
        w.start_index >= w.end_index_exclusive || !finite(w.center_time_s))
      throw new Error("Waveguide spectral window is invalid.");
    return {start_index:w.start_index, end_index_exclusive:w.end_index_exclusive, center_time_s:w.center_time_s};
  });
  if (t.shape.length !== 1 || s.shape.length !== 1 || f.shape.length !== 1 ||
      !sameShape(map.shape, [t.shape[0]!, s.shape[0]!]) || !sameShape(mask.shape, map.shape) ||
      !sameShape(spectra.shape, [windows.length, s.shape[0]!, f.shape[0]!]) ||
      !sameShape(spectraMask.shape, spectra.shape) ||
      t.shape[0]! < 4 || t.shape[0]! > 4096 || s.shape[0]! < 2 || s.shape[0]! > 2048 ||
      t.unit !== "s" || s.unit !== "m" || f.unit !== "Hz" ||
      [map, mask, spectra, spectraMask].some(b => b.unit !== "1") ||
      windows.some((w, i) => w.end_index_exclusive > t.shape[0]! || (i > 0 && w.center_time_s <= windows[i-1]!.center_time_s)))
    throw new Error("Waveguide map axes, units or window dimensions do not match.");
  return {sourceId:m.source_id, component:m.component, direction:(m.propagation_direction ?? null) as -1 | 1 | null,
    directionEvidence:typeof m.direction_evidence === "string" ? m.direction_evidence : null,
    spatialRange:m.s_range_m as [number, number], windows, windowFunction:m.window_function,
    normalization:m.spectral_normalization, blocks};
}

async function verifiedValues(api: ControlRoomApi, resultId: string, descriptor: Descriptor,
    signal: AbortSignal): Promise<Float64Array> {
  const response = await api.analysis.textures.block(resultId, descriptor.block_id, {
    signal, maxResponseBytes:descriptor.byte_length,
  });
  if (response.status !== "ready") throw new Error("Measured waveguide block is unavailable.");
  const b: DecodedTextureBlockPayload = response.data;
  if (b.magic !== "FMTB.v1" || b.dtype !== "f64" || !(b.values instanceof Float64Array) ||
      !sameShape(b.shape, descriptor.shape) || b.byteLength !== descriptor.byte_length ||
      b.values.length !== descriptor.shape.reduce((a, n) => a*n, 1) ||
      !b.payloadSha256 || !/^[0-9a-f]{64}$/i.test(b.payloadSha256))
    throw new Error("Measured waveguide block does not match its descriptor.");

  // FMTB.v1 descriptor hashes the complete encoded block.
  const header = 48 + b.shape.length * 8;
  const encoded = new Uint8Array(header + b.values.byteLength);
  const view = new DataView(encoded.buffer);
  encoded.set([70,77,84,66,46,118,49,0]);
  view.setUint32(8, 1, true); view.setUint32(12, b.shape.length, true);
  b.shape.forEach((n, i) => view.setBigUint64(16 + i*8, BigInt(n), true));
  for (let i=0; i<32; i++) encoded[16 + b.shape.length*8 + i] = parseInt(b.payloadSha256.slice(i*2, i*2+2),16);
  const littleEndian = new Uint8Array(new Uint16Array([1]).buffer)[0] === 1;
  if (littleEndian) encoded.set(new Uint8Array(b.values.buffer, b.values.byteOffset, b.values.byteLength), header);
  else b.values.forEach((n, i) => view.setFloat64(header + i*8, n, true));
  if (await computeBytesSha256Hex(encoded) !== descriptor.sha256.toLowerCase())
    throw new Error("Measured waveguide block SHA-256 differs from the manifest.");
  return b.values;
}

export async function loadWaveguideMap(api: ControlRoomApi, resultId: string,
    definition: WaveguideMapDefinition, signal: AbortSignal): Promise<WaveguideMapData> {
  const [times, positions, frequencies, map, mapValid, spectra, spectraValid] =
    await Promise.all(definition.blocks.map(b => verifiedValues(api, resultId, b, signal)));
  if (!times || !positions || !frequencies || !map || !mapValid || !spectra || !spectraValid)
    throw new Error("Waveguide map blocks are incomplete.");
  const increasing = (a: Float64Array) => a.every((v, i) => Number.isFinite(v) && (i === 0 || v > a[i-1]!));
  const [sMin, sMax] = definition.spatialRange;
  const close = (a: number, b: number) => Math.abs(a-b) <= Math.max(1e-18, Math.abs(b)*1e-10);
  if (!increasing(times) || !increasing(positions) || !increasing(frequencies) ||
      !close(positions[0]!,sMin) || !close(positions[positions.length-1]!,sMax) ||
      frequencies[0]! < 0 || !map.every(Number.isFinite) || !spectra.every(Number.isFinite) ||
      !mapValid.every(v=>v === 0 || v === 1) || !spectraValid.every(v=>v === 0 || v === 1) ||
      definition.windows.some(w => w.center_time_s < times[w.start_index]! ||
        w.center_time_s > times[w.end_index_exclusive-1]!))
    throw new Error("Waveguide map contains invalid coordinates, values or masks.");
  return {definition, times, positions, frequencies, map, mapValid, spectra, spectraValid};
}

/** Choose the closest measured window containing the cursor. Overlaps use the nearest center. */
export function waveguideWindowAt(data: WaveguideMapData, timeS: number): number | null {
  if (!Number.isFinite(timeS)) return null;
  let best: number | null = null, distance = Infinity;
  data.definition.windows.forEach((w, i) => {
    if (timeS < data.times[w.start_index]! || timeS > data.times[w.end_index_exclusive-1]!) return;
    const d = Math.abs(timeS - w.center_time_s);
    if (d < distance) {best = i; distance = d;}
  });
  return best;
}

export function waveguideSpectrum(data: WaveguideMapData, windowIndex: number, positionIndex: number):
    readonly (number | null)[] | null {
  const s = data.positions.length, f = data.frequencies.length;
  if (!integer(windowIndex) || windowIndex >= data.definition.windows.length || !integer(positionIndex) || positionIndex >= s) return null;
  const start = (windowIndex*s + positionIndex)*f;
  return Array.from({length:f}, (_, i) => data.spectraValid[start+i] === 1 ? data.spectra[start+i]! : null);
}

/** Convert a physical coordinate to the nearest recorded sample, without assuming uniform spacing. */
export function waveguideAxisIndex(axis: Float64Array, fraction: number): number | null {
  if (!axis.length || !Number.isFinite(fraction)) return null;
  const value = axis[0]! + Math.max(0, Math.min(1, fraction)) * (axis[axis.length-1]! - axis[0]!);
  return nearestWaveguideAxisIndex(axis, value);
}

export function nearestWaveguideAxisIndex(axis: Float64Array, value: number): number | null {
  if (!axis.length || !Number.isFinite(value)) return null;
  let lo = 0, hi = axis.length - 1;
  while (lo < hi) {
    const mid = Math.floor((lo+hi)/2);
    if (axis[mid]! < value) lo = mid + 1;
    else hi = mid;
  }
  return lo > 0 && value - axis[lo-1]! <= axis[lo]! - value ? lo-1 : lo;
}
