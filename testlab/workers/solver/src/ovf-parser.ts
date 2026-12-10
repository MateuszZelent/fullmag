import { createHash } from "node:crypto";
import { existsSync, lstatSync, readdirSync, realpathSync, type Stats } from "node:fs";
import path from "node:path";

import type { OvfSummaryRecord } from "@testlab/contracts";

export interface ParsedOvf2Summary {
  readonly sha256: string;
  readonly format: "Binary 4" | "Binary 8" | "Text";
  readonly endianness: "little" | "big" | "text";
  readonly valuedim: number;
  readonly grid_nodes: readonly [number, number, number];
  readonly cell_size_m: readonly [number, number, number];
  readonly total_cells: number;
  readonly active_cells: number;
  readonly active_fraction: number;
  readonly ovf_masked_geometry: boolean;
  readonly ovf_mx_final: number;
  readonly ovf_my_final: number;
  readonly ovf_mz_final: number;
  readonly ovf_m_norm_final: number;
  readonly ovf_grid_mx_final: number;
  readonly ovf_grid_my_final: number;
  readonly ovf_grid_mz_final: number;
  readonly ovf_m_rms_x: number;
  readonly ovf_m_rms_y: number;
  readonly ovf_m_rms_z: number;
  readonly ovf_m_norm_max_err: number;
}

const MAX_OVF_CELLS = 50_000_000;
const OVF_BIN4_MAGIC = 1234567.0;
const OVF_BIN8_MAGIC = 123456789012345.0;
const ACTIVE_NORM_EPS = 1e-12;

function findLineOffset(buf: Buffer, needle: string, from = 0): { lineStart: number; lineEnd: number; text: string } | null {
  let cursor = from;
  const targetLower = needle.toLowerCase();
  while (cursor < buf.length) {
    let nl = buf.indexOf(0x0a, cursor);
    if (nl === -1) nl = buf.length;
    const rawEnd = nl > cursor && buf[nl - 1] === 0x0d ? nl - 1 : nl;
    const lineText = buf.subarray(cursor, rawEnd).toString("latin1").trim();
    if (lineText.toLowerCase().startsWith(targetLower)) {
      return { lineStart: cursor, lineEnd: nl < buf.length ? nl + 1 : nl, text: lineText };
    }
    cursor = nl + 1;
  }
  return null;
}

export function parseOvf2Buffer(buf: Buffer): ParsedOvf2Summary {
  if (!Buffer.isBuffer(buf) || buf.length < 32) {
    throw new Error("OVF buffer is empty or truncated.");
  }

  const dataBegin = findLineOffset(buf, "# Begin: Data");
  if (!dataBegin) {
    throw new Error("Invalid OVF 2.0 file: missing '# Begin: Data' marker.");
  }

  const headerText = buf.subarray(0, dataBegin.lineStart).toString("latin1");
  const headerLines = headerText.split(/\r?\n/);
  const firstLine = headerLines.find((l) => l.trim().length > 0)?.trim() ?? "";
  if (!/^#\s*OOMMF\s+OVF\s+2\.0\b/i.test(firstLine)) {
    throw new Error(`Unsupported OVF header (expected OOMMF OVF 2.0, got '${firstLine.slice(0, 60)}').`);
  }

  const meta = new Map<string, string>();
  for (const line of headerLines) {
    const m = line.match(/^#\s*([A-Za-z0-9_ ]+?)\s*:\s*(.*)$/);
    if (!m) continue;
    meta.set(m[1]!.trim().toLowerCase(), m[2]!.trim());
  }

  const parsePosInt = (key: string): number => {
    const raw = meta.get(key);
    const val = raw !== undefined ? Number(raw) : NaN;
    if (!Number.isInteger(val) || val <= 0) {
      throw new Error(`Invalid OVF 2.0 header field '${key}': ${String(raw)}`);
    }
    return val;
  };
  const parsePosFloat = (key: string, fallback = 0): number => {
    const raw = meta.get(key);
    if (raw === undefined) return fallback;
    const val = Number(raw);
    if (!Number.isFinite(val) || val < 0) {
      throw new Error(`Invalid OVF 2.0 header field '${key}': ${String(raw)}`);
    }
    return val;
  };

  const valuedim = parsePosInt("valuedim");
  if (valuedim !== 3) {
    throw new Error(`Expected 3-component vector OVF (valuedim=3), got valuedim=${valuedim}.`);
  }
  const nx = parsePosInt("xnodes");
  const ny = parsePosInt("ynodes");
  const nz = parsePosInt("znodes");
  const totalCells = nx * ny * nz;
  if (!Number.isSafeInteger(totalCells) || totalCells <= 0 || totalCells > MAX_OVF_CELLS) {
    throw new Error(`Invalid OVF cell count ${totalCells} (${nx}x${ny}x${nz}).`);
  }

  const dx = parsePosFloat("xstepsize", 0);
  const dy = parsePosFloat("ystepsize", 0);
  const dz = parsePosFloat("zstepsize", 0);

  const fmtMatch = dataBegin.text.match(/^#\s*Begin:\s*Data\s+(Binary\s+4|Binary\s+8|Text)\s*$/i);
  if (!fmtMatch) {
    throw new Error(`Unsupported OVF data format marker: '${dataBegin.text}'.`);
  }
  const rawFmt = fmtMatch[1]!.replace(/\s+/g, " ").toLowerCase();
  const format: ParsedOvf2Summary["format"] =
    rawFmt === "binary 4" ? "Binary 4" : rawFmt === "binary 8" ? "Binary 8" : "Text";

  let endianness: ParsedOvf2Summary["endianness"] = "text";
  let sumX = 0;
  let sumY = 0;
  let sumZ = 0;
  let sumX2 = 0;
  let sumY2 = 0;
  let sumZ2 = 0;
  let activeCells = 0;
  let maxNormErr = 0;

  const accumulate = (vx: number, vy: number, vz: number, idx: number): void => {
    if (!Number.isFinite(vx) || !Number.isFinite(vy) || !Number.isFinite(vz)) {
      throw new Error(`OVF contains non-finite vector component at cell index ${idx}.`);
    }
    const norm = Math.hypot(vx, vy, vz);
    if (norm > ACTIVE_NORM_EPS) {
      activeCells += 1;
      sumX += vx;
      sumY += vy;
      sumZ += vz;
      sumX2 += vx * vx;
      sumY2 += vy * vy;
      sumZ2 += vz * vz;
      const err = Math.abs(norm - 1.0);
      if (err > maxNormErr) maxNormErr = err;
    }
  };

  if (format === "Binary 4" || format === "Binary 8") {
    const stride = format === "Binary 4" ? 4 : 8;
    const dataOffset = dataBegin.lineEnd;
    const expectedBytes = stride * (1 + totalCells * 3);
    if (buf.length - dataOffset < expectedBytes) {
      throw new Error(
        `OVF ${format} payload truncated: expected at least ${expectedBytes} bytes, found ${buf.length - dataOffset}.`,
      );
    }

    if (format === "Binary 4") {
      const leMagic = buf.readFloatLE(dataOffset);
      const beMagic = buf.readFloatBE(dataOffset);
      if (Math.abs(leMagic - OVF_BIN4_MAGIC) <= 1e-2) {
        endianness = "little";
      } else if (Math.abs(beMagic - OVF_BIN4_MAGIC) <= 1e-2) {
        endianness = "big";
      } else {
        throw new Error(
          `OVF Binary 4 check value mismatch (LE=${leMagic}, BE=${beMagic}, expected ${OVF_BIN4_MAGIC}).`,
        );
      }
      let pos = dataOffset + 4;
      if (endianness === "little") {
        for (let i = 0; i < totalCells; i += 1) {
          const vx = buf.readFloatLE(pos);
          const vy = buf.readFloatLE(pos + 4);
          const vz = buf.readFloatLE(pos + 8);
          pos += 12;
          accumulate(vx, vy, vz, i);
        }
      } else {
        for (let i = 0; i < totalCells; i += 1) {
          const vx = buf.readFloatBE(pos);
          const vy = buf.readFloatBE(pos + 4);
          const vz = buf.readFloatBE(pos + 8);
          pos += 12;
          accumulate(vx, vy, vz, i);
        }
      }
    } else {
      const leMagic = buf.readDoubleLE(dataOffset);
      const beMagic = buf.readDoubleBE(dataOffset);
      if (Math.abs(leMagic - OVF_BIN8_MAGIC) <= 1.0) {
        endianness = "little";
      } else if (Math.abs(beMagic - OVF_BIN8_MAGIC) <= 1.0) {
        endianness = "big";
      } else {
        throw new Error(
          `OVF Binary 8 check value mismatch (LE=${leMagic}, BE=${beMagic}, expected ${OVF_BIN8_MAGIC}).`,
        );
      }
      let pos = dataOffset + 8;
      if (endianness === "little") {
        for (let i = 0; i < totalCells; i += 1) {
          const vx = buf.readDoubleLE(pos);
          const vy = buf.readDoubleLE(pos + 8);
          const vz = buf.readDoubleLE(pos + 16);
          pos += 24;
          accumulate(vx, vy, vz, i);
        }
      } else {
        for (let i = 0; i < totalCells; i += 1) {
          const vx = buf.readDoubleBE(pos);
          const vy = buf.readDoubleBE(pos + 8);
          const vz = buf.readDoubleBE(pos + 16);
          pos += 24;
          accumulate(vx, vy, vz, i);
        }
      }
    }
  } else {
    const endMarker = findLineOffset(buf, "# End: Data", dataBegin.lineEnd);
    const sliceEnd = endMarker ? endMarker.lineStart : buf.length;
    const textBody = buf.subarray(dataBegin.lineEnd, sliceEnd).toString("utf8");
    const tokens = textBody.trim().length > 0 ? textBody.trim().split(/\s+/) : [];
    const expectedValues = totalCells * 3;
    if (tokens.length < expectedValues) {
      throw new Error(
        `OVF Text payload truncated: expected ${expectedValues} values, found ${tokens.length}.`,
      );
    }
    for (let i = 0; i < totalCells; i += 1) {
      const base = i * 3;
      const vx = Number(tokens[base]);
      const vy = Number(tokens[base + 1]);
      const vz = Number(tokens[base + 2]);
      accumulate(vx, vy, vz, i);
    }
  }

  const denomActive = activeCells > 0 ? activeCells : 1;
  const ovfMx = activeCells > 0 ? sumX / denomActive : 0;
  const ovfMy = activeCells > 0 ? sumY / denomActive : 0;
  const ovfMz = activeCells > 0 ? sumZ / denomActive : 0;
  const ovfMNorm = Math.hypot(ovfMx, ovfMy, ovfMz);

  return {
    sha256: createHash("sha256").update(buf).digest("hex"),
    format,
    endianness,
    valuedim,
    grid_nodes: [nx, ny, nz],
    cell_size_m: [dx, dy, dz],
    total_cells: totalCells,
    active_cells: activeCells,
    active_fraction: totalCells > 0 ? activeCells / totalCells : 0,
    ovf_masked_geometry: activeCells > 0 && activeCells < totalCells,
    ovf_mx_final: ovfMx,
    ovf_my_final: ovfMy,
    ovf_mz_final: ovfMz,
    ovf_m_norm_final: ovfMNorm,
    ovf_grid_mx_final: sumX / totalCells,
    ovf_grid_my_final: sumY / totalCells,
    ovf_grid_mz_final: sumZ / totalCells,
    ovf_m_rms_x: activeCells > 0 ? Math.sqrt(sumX2 / denomActive) : 0,
    ovf_m_rms_y: activeCells > 0 ? Math.sqrt(sumY2 / denomActive) : 0,
    ovf_m_rms_z: activeCells > 0 ? Math.sqrt(sumZ2 / denomActive) : 0,
    ovf_m_norm_max_err: activeCells > 0 ? maxNormErr : 0,
  };
}

export function toOvfSummaryRecord(
  parsed: ParsedOvf2Summary,
  meta: {
    readonly file: string;
    readonly sourcePath?: string;
    readonly ovfUploaded: boolean;
    readonly ovfUploadSkippedReason?: string | null;
  },
): OvfSummaryRecord {
  return {
    file: meta.file,
    ...(meta.sourcePath ? { source_path: meta.sourcePath } : {}),
    sha256: parsed.sha256,
    format: parsed.format,
    endianness: parsed.endianness,
    valuedim: parsed.valuedim,
    grid_nodes: parsed.grid_nodes,
    cell_size_m: parsed.cell_size_m,
    total_cells: parsed.total_cells,
    active_cells: parsed.active_cells,
    active_fraction: parsed.active_fraction,
    ovf_masked_geometry: parsed.ovf_masked_geometry,
    ovf_mx_final: parsed.ovf_mx_final,
    ovf_my_final: parsed.ovf_my_final,
    ovf_mz_final: parsed.ovf_mz_final,
    ovf_m_norm_final: parsed.ovf_m_norm_final,
    ovf_grid_mx_final: parsed.ovf_grid_mx_final,
    ovf_grid_my_final: parsed.ovf_grid_my_final,
    ovf_grid_mz_final: parsed.ovf_grid_mz_final,
    ovf_m_rms_x: parsed.ovf_m_rms_x,
    ovf_m_rms_y: parsed.ovf_m_rms_y,
    ovf_m_rms_z: parsed.ovf_m_rms_z,
    ovf_m_norm_max_err: parsed.ovf_m_norm_max_err,
    ovf_uploaded: meta.ovfUploaded,
    ovf_upload_skipped_reason: meta.ovfUploadSkippedReason ?? null,
  };
}

const AUXILIARY_OVF_RE =
  /^(?:b_|h_|e_|edens|regions|geom|msat|aex|alpha|ku|kc|dind|dbulk|m_full|torque|j_|spin|temp|phi|u_)/i;
const EPILOGUE_OVF_RE = /^__fmv_final_m(?:[_0-9].*)?\.ovf$/i;
const MAGNETIZATION_OVF_RE = /^m(?:\d+|_(?:final|relax\w*|end|out|state|step\w*|init|\d+))?\.ovf$/i;

function naturalFrameOrder(a: string, b: string): number {
  const baseA = path.basename(a);
  const baseB = path.basename(b);
  const numA = baseA.match(/(\d+)\.ovf$/i);
  const numB = baseB.match(/(\d+)\.ovf$/i);
  if (numA && numB) {
    const diff = Number(numA[1]) - Number(numB[1]);
    if (diff !== 0) return diff;
  }
  return baseA.localeCompare(baseB, "en", { numeric: true, sensitivity: "base" });
}

function collectOvfFilesRecursive(
  rootDir: string,
  currentDir: string,
  rootPrefix: string,
  out: string[],
): void {
  if (!existsSync(currentDir)) return;
  for (const entry of readdirSync(currentDir)) {
    const full = path.join(currentDir, entry);
    let st: Stats;
    try {
      st = lstatSync(full);
    } catch {
      continue;
    }
    if (st.isSymbolicLink()) continue;
    let resolvedFull: string;
    try {
      resolvedFull = realpathSync(full);
    } catch {
      continue;
    }
    if (!resolvedFull.startsWith(rootPrefix)) continue;
    if (st.isFile() && entry.toLowerCase().endsWith(".ovf")) {
      out.push(full);
    } else if (st.isDirectory()) {
      collectOvfFilesRecursive(rootDir, full, rootPrefix, out);
    }
  }
}

export function findFinalMagnetizationOvf(rootDir: string): string | null {
  if (!existsSync(rootDir)) return null;
  let resolvedRoot: string;
  try {
    resolvedRoot = realpathSync(rootDir);
  } catch {
    return null;
  }
  const rootPrefix = resolvedRoot.endsWith(path.sep) ? resolvedRoot : `${resolvedRoot}${path.sep}`;
  const allOvfs: string[] = [];
  collectOvfFilesRecursive(rootDir, rootDir, rootPrefix, allOvfs);
  if (allOvfs.length === 0) return null;

  const epilogueMatches = allOvfs.filter((p) => EPILOGUE_OVF_RE.test(path.basename(p)));
  if (epilogueMatches.length > 0) {
    epilogueMatches.sort(naturalFrameOrder);
    return epilogueMatches[epilogueMatches.length - 1]!;
  }

  const mMatches = allOvfs.filter((p) => {
    const base = path.basename(p);
    return !AUXILIARY_OVF_RE.test(base) && MAGNETIZATION_OVF_RE.test(base);
  });
  if (mMatches.length > 0) {
    mMatches.sort(naturalFrameOrder);
    return mMatches[mMatches.length - 1]!;
  }

  // Fallback for custom SaveAs(m, "custom_name") when no standard m*.ovf exists:
  const nonAux = allOvfs.filter((p) => !AUXILIARY_OVF_RE.test(path.basename(p)));
  if (nonAux.length === 0) return null;
  nonAux.sort(naturalFrameOrder);
  return nonAux[nonAux.length - 1]!;
}
