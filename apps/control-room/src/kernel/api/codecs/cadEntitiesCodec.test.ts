import { describe, expect, it } from "vitest";
import { decodeCadEntities } from "./cadEntitiesCodec";

const edge = { level: "edge", id: "box:E3", object_ids: ["box"], offset: 0, count: 2,
  angle_deg: 90, intersection: false, material: false, ambiguous: false, seam: false };

function fmce(entities: unknown[] = [edge], version = 1) {
  const header = new TextEncoder().encode(JSON.stringify({ revision: 12, version, entities }) + " ");
  const bytes = new Uint8Array(8 + header.length + 48);
  bytes.set(new TextEncoder().encode("FMCE"));
  const view = new DataView(bytes.buffer);
  view.setUint32(4, header.length, true);
  bytes.set(header, 8);
  view.setFloat64(8 + header.length + 24, 3e-9, true);
  return bytes.buffer;
}

describe("CAD entity catalog", () => {
  it("reads unaligned SI positions and the authoring revision", () => {
    const data = decodeCadEntities(fmce());
    expect(data.revision).toBe(12);
    expect(data.entities).toEqual([edge]);
    expect(data.positions).toEqual(new Float64Array([0, 0, 0, 3e-9, 0, 0]));
  });
  it("rejects foreign, truncated and nonfinite binary payloads", () => {
    const invalid = fmce();
    new DataView(invalid).setFloat64(invalid.byteLength - 8, NaN, true);
    for (const bad of [new ArrayBuffer(7), new ArrayBuffer(12), fmce([edge], 2), fmce().slice(0, -1), invalid]) {
      expect(() => decodeCadEntities(bad)).toThrow();
    }
  });
  it("rejects wrong entity dimensions, duplicate IDs and invalid extents", () => {
    for (const fields of [{ level: "domain" }, { level: "boundary" }, { level: "vertex" },
      { level: "triangle" }, { offset: 1 }, { count: -1 }, { angle_deg: 181 }, { object_ids: [] }]) {
      expect(() => decodeCadEntities(fmce([{ ...edge, ...fields }]))).toThrow();
    }
    expect(() => decodeCadEntities(fmce([edge, edge]))).toThrow();
  });
});
