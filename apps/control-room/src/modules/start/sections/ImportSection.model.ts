import type { Mx3Translation } from "../model/mx3Import";
import type { ScriptProjectSource } from "../model/scriptProject";

export type ArchiveSummary = {
  manifest: "project" | "workspace" | "session";
  runs: number;
};

export interface SurfaceSummary {
  readonly triangles: number;
  readonly extents?: readonly number[];
}

export type ImportReview =
  | { kind: "python"; source: ScriptProjectSource; origin: string }
  | { kind: "mx3"; fileName: string; text: string; translation: Mx3Translation; origin: string }
  | { kind: "stl"; file: File; summary: SurfaceSummary | null }
  | { kind: "archive"; fileName: string; source: File | string; summary: ArchiveSummary | null };

// Only inspect the ZIP central directory. The project service validates the archive
// on explicit open, including large and legacy archives without a local preview.
export async function inspectArchive(file: File): Promise<ArchiveSummary | null> {
  if (typeof file.slice !== "function") return null;
  const bytes = async (start: number, length: number) =>
    new DataView(await file.slice(start, start + length).arrayBuffer());
  const tailOffset = Math.max(0, file.size - 65_557);
  const tail = await bytes(tailOffset, file.size - tailOffset);
  let end = tail.byteLength - 22;
  while (end >= 0 && (tail.getUint32(end, true) !== 0x06054b50 ||
    end + 22 + tail.getUint16(end + 20, true) !== tail.byteLength)) end--;
  if (end < 0) return null;
  let count = tail.getUint16(end + 10, true);
  let length = tail.getUint32(end + 12, true);
  let offset = tail.getUint32(end + 16, true);
  if (count === 0xffff || length === 0xffffffff || offset === 0xffffffff) {
    if (tailOffset + end < 20) return null;
    const locator = await bytes(tailOffset + end - 20, 20);
    if (locator.byteLength !== 20 || locator.getUint32(0, true) !== 0x07064b50) return null;
    const zip64Offset = Number(locator.getBigUint64(8, true));
    if (zip64Offset > file.size - 56) return null;
    const record = await bytes(zip64Offset, 56);
    if (record.byteLength !== 56 || record.getUint32(0, true) !== 0x06064b50) return null;
    count = Number(record.getBigUint64(32, true));
    length = Number(record.getBigUint64(40, true));
    offset = Number(record.getBigUint64(48, true));
  }
  if (count > 50_000 || length > 8 * 1024 * 1024 || offset + length > file.size) return null;
  const entries = await bytes(offset, length);
  const decoder = new TextDecoder();
  const manifests = new Set<string>();
  const runs = new Set<string>();
  let cursor = 0;
  for (let i = 0; i < count; i++) {
    if (cursor + 46 > entries.byteLength || entries.getUint32(cursor, true) !== 0x02014b50) return null;
    const size = entries.getUint16(cursor + 28, true);
    const next = cursor + 46 + size + entries.getUint16(cursor + 30, true) + entries.getUint16(cursor + 32, true);
    if (next > entries.byteLength) return null;
    const name = decoder.decode(new Uint8Array(entries.buffer, cursor + 46, size));
    if (name.startsWith("manifest/")) manifests.add(name);
    if (/^runs\/[^/]+\/run_manifest\.json$/.test(name)) runs.add(name);
    cursor = next;
  }
  const manifest = (["project", "workspace", "session"] as const)
    .find((kind) => manifests.has("manifest/" + kind + ".json"));
  return manifest ? { manifest, runs: runs.size } : null;
}

// Large surfaces stay on the backend path. Never read a full binary mesh to
// show its triangle count or send an STL to the server before confirmation.
export async function inspectSurface(file: File): Promise<SurfaceSummary | null> {
  if (typeof file.slice !== "function") return null;
  const header = new DataView(await file.slice(0, 84).arrayBuffer());
  const triangles = header.byteLength === 84 ? header.getUint32(80, true) : 0;
  if (triangles && 84 + triangles * 50 === file.size) return { triangles };
  if (file.size > 2 * 1024 * 1024) return null;
  const text = await file.text();
  if (!/^\s*solid\b/i.test(text) || !/\bendsolid\b/i.test(text)) return null;
  const lower = [Infinity, Infinity, Infinity];
  const upper = [-Infinity, -Infinity, -Infinity];
  let count = 0;
  for (const match of text.matchAll(/^[ \t]*vertex[ \t]+(\S+)[ \t]+(\S+)[ \t]+(\S+)[ \t]*\r?$/gmi)) {
    const xyz = match.slice(1).map(Number);
    if (!xyz.every(Number.isFinite)) return null;
    xyz.forEach((v, i) => {
      lower[i] = Math.min(lower[i]!, v);
      upper[i] = Math.max(upper[i]!, v);
    });
    count++;
  }
  if (!count || count % 3) return null;
  return { triangles: count / 3, extents: upper.map((v, i) => v - lower[i]!) };
}

export function scriptError(text: string): string | null {
  return !text.trim() || text.includes("\0") ? "Choose a non-empty text script without binary data." : null;
}
