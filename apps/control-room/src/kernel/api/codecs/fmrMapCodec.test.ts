import { describe, expect, it } from "vitest";
import { decodeFmrMap } from "./fmrMapCodec";

function payload() {
  const buffer = new ArrayBuffer(16 + 8 * (2 + 2 + 4) + 4);
  const bytes = new Uint8Array(buffer);
  bytes.set(Array.from("FMFMR001", char => char.charCodeAt(0)));
  const view = new DataView(buffer);
  view.setUint32(8, 2, true);
  view.setUint32(12, 2, true);
  [0, 1000, 1e9, 4e9, 1.5, NaN, NaN, 4.5].forEach((value, i) =>
    view.setFloat64(16 + i * 8, value, true));
  bytes.set([1, 0, 2, 1], 16 + 8 * 8);
  return buffer;
}

describe("FMR map codec", () => {
  it("reads SI axes and field-major power including missing and unconverged cells", () => {
    const map = decodeFmrMap(payload());
    expect(Array.from(map.fieldApm)).toEqual([0, 1000]);
    expect(Array.from(map.frequencyHz)).toEqual([1e9, 4e9]);
    expect(Array.from(map.mask)).toEqual([1, 0, 2, 1]);
    expect(map.powerDensity[0]).toBe(1.5);
    expect(map.powerDensity[3]).toBe(4.5);
    expect(Number.isNaN(map.powerDensity[2])).toBe(true);
  });

  it("rejects malformed, truncated and invalid verified samples", () => {
    expect(() => decodeFmrMap(new ArrayBuffer(3))).toThrow(/header/);
    const magic = payload();
    new Uint8Array(magic)[0] = 0;
    expect(() => decodeFmrMap(magic)).toThrow(/signature/);
    expect(() => decodeFmrMap(payload().slice(0, -1))).toThrow(/length/);
    const invalid = payload();
    new Uint8Array(invalid)[invalid.byteLength - 4] = 2;
    expect(() => decodeFmrMap(invalid)).not.toThrow();
    new Uint8Array(invalid)[invalid.byteLength - 3] = 1;
    expect(() => decodeFmrMap(invalid)).toThrow(/sample/);
    const dimensions = payload();
    new DataView(dimensions).setUint32(8, 0xffffffff, true);
    expect(() => decodeFmrMap(dimensions)).toThrow(/dimensions/);
  });
});
