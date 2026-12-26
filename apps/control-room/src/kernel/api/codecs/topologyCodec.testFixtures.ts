/** Same little-endian fixture as fem_mesh_topology_v3_preserves_corner_numbering_and_rejects_geometry_loss. */
export function makeQuadraticBuffer(nodeCount = 4): ArrayBuffer {
  const extra = (nodeCount - 4) * 24;
  const buffer = new ArrayBuffer(456 + extra);
  new Uint8Array(buffer).set([70, 77, 77, 84, 3, 1]);
  new Uint32Array(buffer, 8, 11).set([nodeCount, 1, 1, 4, 3, 1, 1, 64, 1, 1, 6]);
  new Float64Array(buffer, 64, 12).set([0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1]);
  new Uint32Array(buffer, 160 + extra, 22).set([
    1, 0, 0, 4, 0, 1, 2, 3,
    1, 0, 1, 0, 0, 3, 0, 1, 2, 0,
    10, 0, 20, 0,
  ]);
  new BigUint64Array(buffer, 248 + extra, 2).set([
    BigInt("18446744073709551615"), BigInt("9007199254740995"),
  ]);
  new Uint32Array(buffer, 264 + extra, 12).set([0, 1, 0, 2, 0, 3, 1, 2, 1, 3, 2, 3]);
  new Float64Array(buffer, 312 + extra, 18).set([
    0.5, 0, -0.125, 0, 0.5, 0, 0, 0, 0.5,
    0.5, 0.5, 0, 0.5, 0, 0.5, 0, 0.5, 0.5,
  ]);
  return buffer;
}
