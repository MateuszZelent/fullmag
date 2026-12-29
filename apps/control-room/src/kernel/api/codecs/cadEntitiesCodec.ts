import type { CadCatalog, CadEntity } from "@/shared/domain/mesh/cadSelection";

function validEntity(e: CadEntity, pointCount: number): boolean {
  if (!e || typeof e !== "object" || typeof e.id !== "string" || !e.id.trim() ||
      (e.unavailable_reason != null && typeof e.unavailable_reason !== "string") ||
      !Array.isArray(e.object_ids) || !e.object_ids.length ||
      !e.object_ids.every(id => typeof id === "string" && id.trim()) ||
      ![e.intersection, e.material, e.ambiguous, e.seam].every(flag => typeof flag === "boolean") ||
      !(e.angle_deg === null || typeof e.angle_deg === "number" && e.angle_deg >= 0 && e.angle_deg <= 180) ||
      !Number.isSafeInteger(e.offset) || !Number.isSafeInteger(e.count) || e.offset < 0 ||
      e.count < 1 || e.offset + e.count > pointCount) return false;
  switch (e.level) {
    case "edge": return e.count >= 2;
    case "vertex": return e.count === 1;
    case "domain": case "boundary": return e.count % 3 === 0;
    default: return false;
  }
}

/** FMCE v1 uses point offsets into a packed, potentially unaligned f64 buffer. */
export function decodeCadEntities(buffer: ArrayBuffer): CadCatalog {
  const view = new DataView(buffer);
  if (buffer.byteLength < 8 || view.getUint32(0, false) !== 0x464d4345) throw Error("Invalid FMCE header.");
  const length = view.getUint32(4, true);
  const start = 8 + length;
  if (start > buffer.byteLength || (buffer.byteLength - start) % 24) throw Error("Invalid FMCE length.");
  const header = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array(buffer, 8, length)));
  if (header?.version !== 1 || !Number.isSafeInteger(header.revision) || header.revision < 0 ||
      !Array.isArray(header.entities)) throw Error("Invalid FMCE catalog.");
  const pointCount = (buffer.byteLength - start) / 24;
  const seen = new Set<string>();
  for (const entity of header.entities) {
    if (!validEntity(entity, pointCount) || seen.has(entity.id)) throw Error("Invalid or duplicate FMCE entity.");
    seen.add(entity.id);
  }
  const positions = new Float64Array(3 * pointCount);
  for (let i = 0; i < positions.length; i++) {
    positions[i] = view.getFloat64(start + 8 * i, true);
    if (!Number.isFinite(positions[i])) throw Error("Nonfinite FMCE coordinate.");
  }
  return { revision: header.revision, entities: header.entities, positions };
}
