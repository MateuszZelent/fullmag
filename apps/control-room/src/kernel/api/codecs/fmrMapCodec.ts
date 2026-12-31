/** Field-major FMR power density map, in SI units. */
export interface DecodedFmrMap {
  readonly fieldApm: Float64Array;
  readonly frequencyHz: Float64Array;
  readonly powerDensity: Float64Array;
  /** 0 missing, 1 verified, 2 unconverged */
  readonly mask: Uint8Array;
}

export function decodeFmrMap(buffer: ArrayBuffer): DecodedFmrMap {
  const view = new DataView(buffer);
  if (buffer.byteLength < 16) throw new Error("FMR map header is incomplete.");
  const magic = String.fromCharCode(...new Uint8Array(buffer, 0, 8));
  if (magic !== "FMFMR001") throw new Error("Invalid FMR map signature.");
  const rows = view.getUint32(8, true);
  const cols = view.getUint32(12, true);
  const cells = rows * cols;
  const expected = 16 + 8 * (rows + cols + cells) + cells;
  if (!rows || !cols || !Number.isSafeInteger(expected) || expected !== buffer.byteLength) {
    throw new Error("Invalid FMR map dimensions or length.");
  }
  let offset = 16;
  const readFloats = (count: number) => {
    const data = new Float64Array(count);
    for (let i = 0; i < count; i++, offset += 8) data[i] = view.getFloat64(offset, true);
    return data;
  };
  const fieldApm = readFloats(rows);
  const frequencyHz = readFloats(cols);
  const powerDensity = readFloats(cells);
  const mask = new Uint8Array(buffer.slice(offset));
  if (fieldApm.some(value => !Number.isFinite(value)) ||
      frequencyHz.some(value => !Number.isFinite(value) || value <= 0)) {
    throw new Error("Invalid FMR map axes.");
  }
  for (let i = 0; i < cells; i++) {
    if (mask[i] > 2 || (mask[i] === 1 && !Number.isFinite(powerDensity[i]))) {
      throw new Error("Invalid FMR map sample.");
    }
  }
  return { fieldApm, frequencyHz, powerDensity, mask };
}
