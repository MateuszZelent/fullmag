import { describe, expect, it } from "vitest";

import {
  computeFiniteMinMax,
  decodeParametricCubeFmpc01,
  flatEdgeAxis0Index,
  flatEdgeKIndex,
  flatModalIndex,
  FMPC01_DTYPE,
  FMPC01_FLAG_HAS_K_AXIS,
  FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY,
  FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES,
  FMPC01_FLAG_HAS_TRACKING,
  FMPC01_FLAG_IS_PARTIAL,
  FMPC01_HEADER_BYTES,
  FMPC01_RANK_SCOPE,
  FMPC01_SEMANTIC_ID,
  getBranchId,
  getEdgeOverlapAxis0,
  getEdgeOverlapK,
  getModeFrequencyHz,
  getModeLinewidthHz,
  isModeFieldRetained,
} from "./parametricCubeCodec";

interface SyntheticColumnInput {
  semanticId: number;
  name: string;
  siUnit: string;
  dtype: number;
  rankScope: number;
  componentsPerEntry: number;
  elementCount: number;
  writeValues: (view: DataView, byteOffset: number) => void;
}

function dtypeByteSize(dtype: number): number {
  switch (dtype) {
    case FMPC01_DTYPE.F64:
      return 8;
    case FMPC01_DTYPE.F32:
    case FMPC01_DTYPE.I32:
    case FMPC01_DTYPE.U32:
      return 4;
    case FMPC01_DTYPE.U8:
      return 1;
    default:
      throw new Error(`unexpected dtype ${dtype}`);
  }
}

function buildSyntheticFmpc01(options?: {
  caseCount?: number;
  kCount?: number;
  modeCount?: number;
  axis0Len?: number;
  flags?: number;
}): ArrayBuffer {
  const caseCount = options?.caseCount ?? 4;
  const kCount = options?.kCount ?? 3;
  const modeCount = options?.modeCount ?? 2;
  const axis0Len = options?.axis0Len ?? 2;
  const innerLen = caseCount / axis0Len;
  const edgeAxis0Count =
    axis0Len <= 1 ? 0 : innerLen * (axis0Len - 1) * kCount * modeCount;
  const edgeKCount = kCount <= 1 ? 0 : caseCount * (kCount - 1) * modeCount;
  const modalCount = caseCount * kCount * modeCount;
  const flags =
    options?.flags ??
    (FMPC01_FLAG_HAS_K_AXIS |
      FMPC01_FLAG_HAS_TRACKING |
      FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES |
      FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY |
      FMPC01_FLAG_IS_PARTIAL);

  const axesMeta =
    innerLen > 1
      ? [
          {
            name: "B_ext_x",
            si_unit: "A/m",
            display_unit: "T",
            shape: [axis0Len],
          },
          {
            name: "phi_ext",
            si_unit: "rad",
            display_unit: "deg",
            shape: [innerLen],
          },
        ]
      : [
          {
            name: "B_ext_x",
            si_unit: "A/m",
            display_unit: "T",
            shape: [axis0Len],
          },
        ];

  const columns: SyntheticColumnInput[] = [];
  for (let axisIdx = 0; axisIdx < axesMeta.length; axisIdx += 1) {
    const axis = axesMeta[axisIdx]!;
    columns.push({
      semanticId: FMPC01_SEMANTIC_ID.AXIS_VALUES,
      name: axis.name,
      siUnit: axis.si_unit,
      dtype: FMPC01_DTYPE.F64,
      rankScope: FMPC01_RANK_SCOPE.AXIS,
      componentsPerEntry: 1,
      elementCount: caseCount,
      writeValues: (view, off) => {
        for (let i = 0; i < caseCount; i += 1) {
          view.setFloat64(off + i * 8, (axisIdx + 1) * 1000 + i * 10, true);
        }
      },
    });
  }

  columns.push(
    {
      semanticId: FMPC01_SEMANTIC_ID.K_VEC,
      name: "k_vec",
      siUnit: "rad/m",
      dtype: FMPC01_DTYPE.F64,
      rankScope: FMPC01_RANK_SCOPE.K_ONLY,
      componentsPerEntry: 3,
      elementCount: kCount,
      writeValues: (view, off) => {
        for (let k = 0; k < kCount; k += 1) {
          view.setFloat64(off + (k * 3 + 0) * 8, k * 1e7, true);
          view.setFloat64(off + (k * 3 + 1) * 8, 0, true);
          view.setFloat64(off + (k * 3 + 2) * 8, 0, true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.K_PATH_S,
      name: "k_path_s",
      siUnit: "rad/m",
      dtype: FMPC01_DTYPE.F64,
      rankScope: FMPC01_RANK_SCOPE.K_ONLY,
      componentsPerEntry: 1,
      elementCount: kCount,
      writeValues: (view, off) => {
        for (let k = 0; k < kCount; k += 1) {
          view.setFloat64(off + k * 8, k * 1e7, true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.M_AVG,
      name: "m_avg",
      siUnit: "1",
      dtype: FMPC01_DTYPE.F64,
      rankScope: FMPC01_RANK_SCOPE.CASE,
      componentsPerEntry: 3,
      elementCount: caseCount,
      writeValues: (view, off) => {
        for (let c = 0; c < caseCount; c += 1) {
          view.setFloat64(off + (c * 3 + 0) * 8, 1 - 0.1 * c, true);
          view.setFloat64(off + (c * 3 + 1) * 8, 0.05 * c, true);
          view.setFloat64(off + (c * 3 + 2) * 8, 0, true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.E_TOTAL_J,
      name: "e_total_j",
      siUnit: "J",
      dtype: FMPC01_DTYPE.F64,
      rankScope: FMPC01_RANK_SCOPE.CASE,
      componentsPerEntry: 1,
      elementCount: caseCount,
      writeValues: (view, off) => {
        for (let c = 0; c < caseCount; c += 1) {
          view.setFloat64(off + c * 8, -1e-16 * (c + 1), true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.MAX_TORQUE_A_PER_M,
      name: "max_torque_a_per_m",
      siUnit: "A/m",
      dtype: FMPC01_DTYPE.F64,
      rankScope: FMPC01_RANK_SCOPE.CASE,
      componentsPerEntry: 1,
      elementCount: caseCount,
      writeValues: (view, off) => {
        for (let c = 0; c < caseCount; c += 1) {
          view.setFloat64(off + c * 8, 1e-5 * (c + 1), true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.FREQ_HZ,
      name: "freq_hz",
      siUnit: "Hz",
      dtype: FMPC01_DTYPE.F64,
      rankScope: FMPC01_RANK_SCOPE.CASE_K_MODE,
      componentsPerEntry: 1,
      elementCount: modalCount,
      writeValues: (view, off) => {
        for (let i = 0; i < modalCount; i += 1) {
          view.setFloat64(off + i * 8, 5e9 + i * 1e8 + 0.123456789, true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.LINEWIDTH_HZ,
      name: "linewidth_hz",
      siUnit: "Hz",
      dtype: FMPC01_DTYPE.F64,
      rankScope: FMPC01_RANK_SCOPE.CASE_K_MODE,
      componentsPerEntry: 1,
      elementCount: modalCount,
      writeValues: (view, off) => {
        for (let i = 0; i < modalCount; i += 1) {
          view.setFloat64(off + i * 8, 2e7 + i * 1e5, true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.ETA_FMR,
      name: "eta_fmr",
      siUnit: "1",
      dtype: FMPC01_DTYPE.F32,
      rankScope: FMPC01_RANK_SCOPE.CASE_K_MODE,
      componentsPerEntry: 1,
      elementCount: modalCount,
      writeValues: (view, off) => {
        for (let i = 0; i < modalCount; i += 1) {
          view.setFloat32(off + i * 4, 0.75 - 0.01 * i, true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.FIELD_RETAINED_MASK,
      name: "field_retained_mask",
      siUnit: "1",
      dtype: FMPC01_DTYPE.U8,
      rankScope: FMPC01_RANK_SCOPE.CASE_K_MODE,
      componentsPerEntry: 1,
      elementCount: modalCount,
      writeValues: (view, off) => {
        for (let i = 0; i < modalCount; i += 1) {
          view.setUint8(off + i, i % 2 === 0 ? 1 : 0);
        }
      },
    },
    // Place branch_id AFTER u8 mask to force non-zero-length inter-column alignment padding!
    {
      semanticId: FMPC01_SEMANTIC_ID.BRANCH_ID,
      name: "branch_id",
      siUnit: "1",
      dtype: FMPC01_DTYPE.I32,
      rankScope: FMPC01_RANK_SCOPE.CASE_K_MODE,
      componentsPerEntry: 1,
      elementCount: modalCount,
      writeValues: (view, off) => {
        for (let i = 0; i < modalCount; i += 1) {
          view.setInt32(off + i * 4, (i % Math.max(1, modeCount)) + 10, true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.OVERLAP_PREV_AXIS0,
      name: "overlap_prev_axis0",
      siUnit: "1",
      dtype: FMPC01_DTYPE.F32,
      rankScope: FMPC01_RANK_SCOPE.EDGE_AXIS0,
      componentsPerEntry: 1,
      elementCount: edgeAxis0Count,
      writeValues: (view, off) => {
        for (let i = 0; i < edgeAxis0Count; i += 1) {
          view.setFloat32(off + i * 4, 0.99 - 0.01 * i, true);
        }
      },
    },
    {
      semanticId: FMPC01_SEMANTIC_ID.OVERLAP_PREV_K,
      name: "overlap_prev_k",
      siUnit: "1",
      dtype: FMPC01_DTYPE.F32,
      rankScope: FMPC01_RANK_SCOPE.EDGE_K,
      componentsPerEntry: 1,
      elementCount: edgeKCount,
      writeValues: (view, off) => {
        for (let i = 0; i < edgeKCount; i += 1) {
          view.setFloat32(off + i * 4, 0.95 - 0.005 * i, true);
        }
      },
    },
  );

  const metadata = {
    dataset_id: "ds_ts_test_01",
    revision: 7,
    status: (flags & FMPC01_FLAG_IS_PARTIAL) !== 0 ? "partial" : "complete",
    topology_fingerprint:
      "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    invalidation_scope: "equilibrium_fixed_mesh",
    field_retention: { policy: "top_modes", top_k: 2, store_equilibrium_m: true },
    axes: axesMeta,
    columns: columns.map((col, index) => ({
      index,
      name: col.name,
      semantic_id: col.semanticId,
      si_unit: col.siUnit,
    })),
    switching_boundaries: [
      {
        axis_index: 0,
        between_samples: [0, 2],
        max_delta_m: 1.4,
        antiparallel_triggered: false,
      },
    ],
    plaquette_holonomy: [
      {
        axis0_index: 0,
        k_index: 1,
        kind: "nontrivial_permutation_holonomy",
        detail: "2-cycle",
      },
    ],
  };

  const metaBytes = new TextEncoder().encode(JSON.stringify(metadata));
  const metaPaddedLen = Math.ceil(metaBytes.length / 8) * 8;
  const colTableOffset = FMPC01_HEADER_BYTES + metaPaddedLen;
  const dataOffset = colTableOffset + columns.length * 32;

  const relOffsets: number[] = [];
  const byteLengths: number[] = [];
  let cursor = 0;
  for (const col of columns) {
    cursor = Math.ceil(cursor / 8) * 8;
    const len = col.elementCount * col.componentsPerEntry * dtypeByteSize(col.dtype);
    relOffsets.push(cursor);
    byteLengths.push(len);
    cursor += len;
  }

  const totalBytes = dataOffset + cursor;
  const buffer = new ArrayBuffer(totalBytes);
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);

  // Header
  bytes.set(new TextEncoder().encode("FMPC01"), 0);
  view.setUint16(6, 1, true);
  view.setUint16(8, flags, true);
  view.setUint16(10, axesMeta.length, true);
  view.setUint32(12, columns.length, true);
  view.setUint32(16, caseCount, true);
  view.setUint32(20, kCount, true);
  view.setUint32(24, modeCount, true);
  view.setUint32(28, metaBytes.length, true);
  view.setUint32(32, metaPaddedLen, true);
  view.setUint32(36, colTableOffset, true);
  view.setBigUint64(40, BigInt(dataOffset), true);
  view.setBigUint64(48, BigInt(totalBytes), true);
  // reserved[56..64] stays 0

  bytes.set(metaBytes, FMPC01_HEADER_BYTES);

  for (let i = 0; i < columns.length; i += 1) {
    const col = columns[i]!;
    const off = colTableOffset + i * 32;
    view.setUint16(off + 0, col.semanticId, true);
    view.setUint8(off + 2, col.dtype);
    view.setUint8(off + 3, col.rankScope);
    view.setUint32(off + 4, col.componentsPerEntry, true);
    view.setBigUint64(off + 8, BigInt(relOffsets[i]!), true);
    view.setBigUint64(off + 16, BigInt(byteLengths[i]!), true);
    view.setBigUint64(off + 24, BigInt(col.elementCount), true);
    col.writeValues(view, dataOffset + relOffsets[i]!);
  }

  return buffer;
}

describe("parametricCubeCodec (FMPC01)", () => {
  it("decodes canonical 2D FMPC01 buffer including rank_scope=6 k_only, f64/f32/i32/u8, and indexing helpers", () => {
    const buffer = buildSyntheticFmpc01({
      caseCount: 4,
      kCount: 3,
      modeCount: 2,
      axis0Len: 2,
    });
    const cube = decodeParametricCubeFmpc01(buffer);

    expect(cube.datasetId).toBe("ds_ts_test_01");
    expect(cube.revision).toBe(7);
    expect(cube.status).toBe("partial");
    expect(cube.header.hasKAxis).toBe(true);
    expect(cube.header.hasTracking).toBe(true);
    expect(cube.header.hasSwitchingBoundaries).toBe(true);
    expect(cube.header.hasPlaquetteHolonomy).toBe(true);
    expect(cube.header.isPartial).toBe(true);
    expect(cube.axes).toHaveLength(2);
    expect(cube.axes[0]!.values).toBeInstanceOf(Float64Array);
    expect(cube.kVec).toBeInstanceOf(Float64Array);
    expect(cube.kVec!.length).toBe(9);
    expect(cube.kVec![3]).toBe(1e7);
    expect(cube.kPathS).toBeInstanceOf(Float64Array);
    expect(cube.kPathS![2]).toBe(2e7);
    expect(cube.freqHz).toBeInstanceOf(Float64Array);
    expect(cube.etaFmr).toBeInstanceOf(Float32Array);
    expect(cube.branchId).toBeInstanceOf(Int32Array);
    expect(cube.fieldRetainedMask).toBeInstanceOf(Uint8Array);
    expect(cube.overlapPrevAxis0).toBeInstanceOf(Float32Array);
    expect(cube.overlapPrevAxis0!.length).toBe(12);
    expect(cube.overlapPrevK).toBeInstanceOf(Float32Array);
    expect(cube.overlapPrevK!.length).toBe(16);

    expect(getModeFrequencyHz(cube, 1, 2, 1)).toBeCloseTo(
      5e9 + (1 * 6 + 2 * 2 + 1) * 1e8 + 0.123456789,
      6,
    );
    expect(getBranchId(cube, 1, 2, 1)).toBe(11);
    expect(isModeFieldRetained(cube, 0, 0, 0)).toBe(true);
    expect(isModeFieldRetained(cube, 0, 0, 1)).toBe(false);
    expect(getEdgeOverlapAxis0(cube, 0, 1, 2, 1)).toBeCloseTo(0.99 - 0.01 * 11, 5);
    expect(getEdgeOverlapK(cube, 2, 1, 0)).toBeCloseTo(0.95 - 0.005 * 10, 5);
    expect(Number.isNaN(getModeFrequencyHz(cube, 99, 0, 0))).toBe(true);
    expect(getBranchId(cube, 99, 0, 0)).toBe(-1);
    expect(isModeFieldRetained(cube, 99, 0, 0)).toBe(false);
  });

  it("handles degenerate k_count=1, axis0_len=1, and mode_count=0 bounds cleanly", () => {
    const k0 = decodeParametricCubeFmpc01(
      buildSyntheticFmpc01({ caseCount: 1, kCount: 1, modeCount: 2, axis0Len: 1 }),
    );
    expect(k0.overlapPrevAxis0!.length).toBe(0);
    expect(k0.overlapPrevK!.length).toBe(0);
    expect(Number.isNaN(getEdgeOverlapAxis0(k0, 0, 0, 0, 0))).toBe(true);
    expect(Number.isNaN(getEdgeOverlapK(k0, 0, 0, 0))).toBe(true);

    const eqOnly = decodeParametricCubeFmpc01(
      buildSyntheticFmpc01({ caseCount: 3, kCount: 1, modeCount: 0, axis0Len: 3 }),
    );
    expect(eqOnly.freqHz!.length).toBe(0);
    expect(eqOnly.overlapPrevAxis0!.length).toBe(0);
    expect(eqOnly.overlapPrevK!.length).toBe(0);
  });

  it("fails closed on every §4.5 header, padding, alignment, overlap, rank_scope, and element_count violation", () => {
    // Use caseCount=3, kCount=1, modeCount=1 -> field_retained_mask has 3 bytes => 5 bytes inter-column padding before branch_id!
    const valid = buildSyntheticFmpc01({
      caseCount: 3,
      kCount: 1,
      modeCount: 1,
      axis0Len: 3,
    });
    expect(() => decodeParametricCubeFmpc01(valid)).not.toThrow();

    const clone = () => valid.slice(0);
    const viewOf = (buf: ArrayBuffer) => new DataView(buf);
    const colTableOff = new DataView(valid).getUint32(36, true);
    const dataOff = Number(new DataView(valid).getBigUint64(40, true));

    // Wrong magic
    const badMagic = clone();
    new Uint8Array(badMagic)[5] = 0x32;
    expect(() => decodeParametricCubeFmpc01(badMagic)).toThrow(/magic/i);

    // Unsupported version
    const badVer = clone();
    viewOf(badVer).setUint16(6, 2, true);
    expect(() => decodeParametricCubeFmpc01(badVer)).toThrow(/version/i);

    // Unknown flag bits
    const badFlags = clone();
    viewOf(badFlags).setUint16(8, 0x0020, true);
    expect(() => decodeParametricCubeFmpc01(badFlags)).toThrow(/flag/i);

    // Non-zero reserved byte
    const badReserved = clone();
    new Uint8Array(badReserved)[63] = 1;
    expect(() => decodeParametricCubeFmpc01(badReserved)).toThrow(/reserved/i);

    // Truncated buffer / trailing byte
    expect(() => decodeParametricCubeFmpc01(valid.slice(0, valid.byteLength - 1))).toThrow(
      /total_payload_bytes|length/i,
    );
    const withTrailing = new ArrayBuffer(valid.byteLength + 1);
    new Uint8Array(withTrailing).set(new Uint8Array(valid), 0);
    expect(() => decodeParametricCubeFmpc01(withTrailing)).toThrow(/total_payload_bytes|length/i);

    // Non-zero metadata padding byte
    const metaLen = viewOf(valid).getUint32(28, true);
    const metaPadded = viewOf(valid).getUint32(32, true);
    if (metaPadded > metaLen) {
      const badMetaPad = clone();
      new Uint8Array(badMetaPad)[FMPC01_HEADER_BYTES + metaLen] = 0xab;
      expect(() => decodeParametricCubeFmpc01(badMetaPad)).toThrow(/padding/i);
    }

    // Non-zero inter-column padding byte (after field_retained_mask of length 3)
    const colCount = viewOf(valid).getUint32(12, true);
    let maskColIdx = -1;
    for (let i = 0; i < colCount; i += 1) {
      if (viewOf(valid).getUint16(colTableOff + i * 32, true) === FMPC01_SEMANTIC_ID.FIELD_RETAINED_MASK) {
        maskColIdx = i;
        break;
      }
    }
    expect(maskColIdx).toBeGreaterThan(-1);
    const maskRelOff = Number(viewOf(valid).getBigUint64(colTableOff + maskColIdx * 32 + 8, true));
    const maskByteLen = Number(viewOf(valid).getBigUint64(colTableOff + maskColIdx * 32 + 16, true));
    expect(maskByteLen % 8).not.toBe(0);
    const badInterPad = clone();
    new Uint8Array(badInterPad)[dataOff + maskRelOff + maskByteLen] = 0x55;
    expect(() => decodeParametricCubeFmpc01(badInterPad)).toThrow(/padding/i);

    // Misaligned column offset
    const badAlign = clone();
    const col1Off = viewOf(badAlign).getBigUint64(colTableOff + 32 + 8, true);
    viewOf(badAlign).setBigUint64(colTableOff + 32 + 8, col1Off + BigInt(4), true);
    expect(() => decodeParametricCubeFmpc01(badAlign)).toThrow(/align/i);

    // Overlapping column ranges
    const badOverlap = clone();
    viewOf(badOverlap).setBigUint64(colTableOff + 32 + 8, BigInt(0), true);
    expect(() => decodeParametricCubeFmpc01(badOverlap)).toThrow(/overlap/i);

    // Unknown rank_scope = 7
    const badScope = clone();
    viewOf(badScope).setUint8(colTableOff + 3, 7);
    expect(() => decodeParametricCubeFmpc01(badScope)).toThrow(/rank_scope/i);

    // Wrong element_count on degenerate overlap_prev_k (k_count=1 must have element_count=0)
    let ovKIdx = -1;
    for (let i = 0; i < colCount; i += 1) {
      if (viewOf(valid).getUint16(colTableOff + i * 32, true) === FMPC01_SEMANTIC_ID.OVERLAP_PREV_K) {
        ovKIdx = i;
        break;
      }
    }
    expect(ovKIdx).toBeGreaterThan(-1);
    const badElemCount = clone();
    viewOf(badElemCount).setBigUint64(colTableOff + ovKIdx * 32 + 24, BigInt(1), true);
    expect(() => decodeParametricCubeFmpc01(badElemCount)).toThrow(/element_count/i);
  });

  it("computeFiniteMinMax handles 200k-element typed arrays without stack overflow and ignores NaN/Infinity", () => {
    const arr = new Float64Array(200_000);
    for (let i = 0; i < arr.length; i += 1) {
      arr[i] = i - 50_000;
    }
    arr[0] = Number.NaN;
    arr[1] = Number.POSITIVE_INFINITY;
    arr[2] = Number.NEGATIVE_INFINITY;
    const stats = computeFiniteMinMax(arr);
    expect(stats).toEqual({ min: -49_997, max: 149_999 });
    expect(computeFiniteMinMax(new Float32Array([Number.NaN]))).toBeNull();
  });

  it("decodes exact cross-language FMPC01 bytes emitted by Rust encode_parametric_cube_fmpc01", () => {
    // Generated directly by `crates/fullmag-api/tests/parametric_cube_routes.rs::cross_language_rust_fmpc01_vector_round_trips_deterministically`
    const rustFmpc01Base64 =
      "Rk1QQzAxAQAPAAEAEQAAAAIAAAACAAAAAgAAAKUGAACoBgAA6AYAAAgJAAAAAAAAEAsAAAAAAAAAAAAAAAAAAHsiZGF0YXNldF9pZCI6ImRzX3hsYW5nXzAxIiwicmV2aXNpb24iOjMsInN0YXR1cyI6ImNvbXBsZXRlIiwidG9wb2xvZ3lfZmluZ2VycHJpbnQiOiJzaGEyNTY6YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OSIsImludmFsaWRhdGlvbl9zY29wZSI6ImVxdWlsaWJyaXVtX2ZpeGVkX21lc2giLCJmaWVsZF9yZXRlbnRpb24iOnsicG9saWN5IjoidG9wX21vZGVzIiwidG9wX2siOjEsInN0b3JlX2VxdWlsaWJyaXVtX20iOnRydWV9LCJheGVzIjpbeyJuYW1lIjoiQl9leHRfeCIsInNpX3VuaXQiOiJBL20iLCJkaXNwbGF5X3VuaXQiOiJUIiwic2hhcGUiOlsyXX1dLCJjb2x1bW5zIjpbeyJpbmRleCI6MCwibmFtZSI6IkJfZXh0X3giLCJzZW1hbnRpY19pZCI6MSwic2lfdW5pdCI6IkEvbSJ9LHsiaW5kZXgiOjEsIm5hbWUiOiJrX3ZlYyIsInNlbWFudGljX2lkIjoyLCJzaV91bml0IjoicmFkL20ifSx7ImluZGV4IjoyLCJuYW1lIjoia19wYXRoX3MiLCJzZW1hbnRpY19pZCI6Mywic2lfdW5pdCI6InJhZC9tIn0seyJpbmRleCI6MywibmFtZSI6Im1fYXZnIiwic2VtYW50aWNfaWQiOjEwLCJzaV91bml0IjoiMSJ9LHsiaW5kZXgiOjQsIm5hbWUiOiJlX3RvdGFsX2oiLCJzZW1hbnRpY19pZCI6MTEsInNpX3VuaXQiOiJKIn0seyJpbmRleCI6NSwibmFtZSI6Im1heF90b3JxdWVfYV9wZXJfbSIsInNlbWFudGljX2lkIjoxMiwic2lfdW5pdCI6IkEvbSJ9LHsiaW5kZXgiOjYsIm5hbWUiOiJmcmVxX2h6Iiwic2VtYW50aWNfaWQiOjIwLCJzaV91bml0IjoiSHoifSx7ImluZGV4Ijo3LCJuYW1lIjoibGluZXdpZHRoX2h6Iiwic2VtYW50aWNfaWQiOjIxLCJzaV91bml0IjoiSHoifSx7ImluZGV4Ijo4LCJuYW1lIjoiZXRhX2ZtciIsInNlbWFudGljX2lkIjoyMiwic2lfdW5pdCI6IjEifSx7ImluZGV4Ijo5LCJuYW1lIjoiYmxzX2ludGVuc2l0eSIsInNlbWFudGljX2lkIjoyMywic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxMCwibmFtZSI6ImlwciIsInNlbWFudGljX2lkIjoyNCwic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxMSwibmFtZSI6InZfZ3JvdXBfbV9wZXJfcyIsInNlbWFudGljX2lkIjoyNSwic2lfdW5pdCI6Im0vcyJ9LHsiaW5kZXgiOjEyLCJuYW1lIjoiZWxsaXB0aWNpdHkiLCJzZW1hbnRpY19pZCI6MjYsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTMsIm5hbWUiOiJicmFuY2hfaWQiLCJzZW1hbnRpY19pZCI6MzAsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTQsIm5hbWUiOiJvdmVybGFwX3ByZXZfYXhpczAiLCJzZW1hbnRpY19pZCI6MzEsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTUsIm5hbWUiOiJvdmVybGFwX3ByZXZfayIsInNlbWFudGljX2lkIjozMiwic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxNiwibmFtZSI6ImZpZWxkX3JldGFpbmVkX21hc2siLCJzZW1hbnRpY19pZCI6MzMsInNpX3VuaXQiOiIxIn1dLCJzd2l0Y2hpbmdfYm91bmRhcmllcyI6W3siYXhpc19pbmRleCI6MCwiYmV0d2Vlbl9zYW1wbGVzIjpbMCwxXSwibWF4X2RlbHRhX20iOjAuNzUsImFudGlwYXJhbGxlbF90cmlnZ2VyZWQiOmZhbHNlfV0sInBsYXF1ZXR0ZV9ob2xvbm9teSI6W3siYXhpczBfaW5kZXgiOjAsImtfaW5kZXgiOjAsImtpbmQiOiJub250cml2aWFsX3Blcm11dGF0aW9uX2hvbG9ub215IiwiZGV0YWlsIjoic3dhcCgwLDEpIn1dfQAAAAEAAQABAAAAAAAAAAAAAAAQAAAAAAAAAAIAAAAAAAAAAgABBgMAAAAQAAAAAAAAADAAAAAAAAAAAgAAAAAAAAADAAEGAQAAAEAAAAAAAAAAEAAAAAAAAAACAAAAAAAAAAoAAQEDAAAAUAAAAAAAAAAwAAAAAAAAAAIAAAAAAAAACwABAQEAAACAAAAAAAAAABAAAAAAAAAAAgAAAAAAAAAMAAEBAQAAAJAAAAAAAAAAEAAAAAAAAAACAAAAAAAAABQAAQMBAAAAoAAAAAAAAABAAAAAAAAAAAgAAAAAAAAAFQABAwEAAADgAAAAAAAAAEAAAAAAAAAACAAAAAAAAAAWAAIDAQAAACABAAAAAAAAIAAAAAAAAAAIAAAAAAAAABcAAgMBAAAAQAEAAAAAAAAgAAAAAAAAAAgAAAAAAAAAGAACAwEAAABgAQAAAAAAACAAAAAAAAAACAAAAAAAAAAZAAIDAQAAAIABAAAAAAAAIAAAAAAAAAAIAAAAAAAAABoAAgMBAAAAoAEAAAAAAAAgAAAAAAAAAAgAAAAAAAAAHgADAwEAAADAAQAAAAAAACAAAAAAAAAACAAAAAAAAAAfAAIEAQAAAOABAAAAAAAAEAAAAAAAAAAEAAAAAAAAACAAAgUBAAAA8AEAAAAAAAAQAAAAAAAAAAQAAAAAAAAAIQAFAwEAAAAAAgAAAAAAAAgAAAAAAAAACAAAAAAAAAAAAAAAAECPQAAAAAAAQJ9AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADicbEEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAOJxsQWZmZmZmZu4/AAAAAAAAAAAAAAAAAAAAADMzMzMzM+s/mpmZmZmZqT8AAAAAAAAAAH/3r2fAyqG8f/evZ8DKsbwtQxzr4jbqPi1DHOviNvo+rvkBIF+g8kGu+QG0lBfzQa75Aeh2SPdBrvkBfKy/90FrfgA8U0wQQmt+AKEgahBCa34ALll2EUJrfgCTJpQRQjzdmh84nGxBPN2aHwzNbEE83ZofgIRuQTzdmh9UtW5Bnm7ND4TXd0Gebs0P7u93QZ5uzQ+oy3hBnm7NDxLkeEGamVk/zcxMP5qZWT/NzEw/mplZP83MTD+amVk/zcxMPz0K1z49Ctc+ZmbmPmZm5j49Ctc+PQrXPmZm5j5mZuY+AAAAPnE9Cj4AAAA+cT0KPgAAAD5xPQo+AAAAPnE9Cj4AEJZEABCWRAA4mUQAOJlEABCWRAAQlkQAOJlEADiZRDMzsz6kcL0+MzOzPqRwvT4zM7M+pHC9PjMzsz6kcL0+CgAAAAsAAAAKAAAACwAAAAoAAAALAAAACgAAAAsAAABI4Xo/w/VoP4/CdT8K12M/MzNzP2ZmZj/Xo3A/rkdhPwEAAQABAAEA";
    const binary = Buffer.from(rustFmpc01Base64, "base64");
    const arrayBuffer = binary.buffer.slice(
      binary.byteOffset,
      binary.byteOffset + binary.byteLength,
    );

    const cube = decodeParametricCubeFmpc01(arrayBuffer);
    expect(cube.datasetId).toBe("ds_xlang_01");
    expect(cube.revision).toBe(3);
    expect(cube.status).toBe("complete");
    expect(cube.topologyFingerprint).toBe(
      "sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789",
    );
    expect(cube.header.hasKAxis).toBe(true);
    expect(cube.header.hasTracking).toBe(true);
    expect(cube.header.hasSwitchingBoundaries).toBe(true);
    expect(cube.header.hasPlaquetteHolonomy).toBe(true);
    expect(cube.header.isPartial).toBe(false);
    expect(cube.header.caseCount).toBe(2);
    expect(cube.header.kCount).toBe(2);
    expect(cube.header.modeCount).toBe(2);
    expect(cube.header.columnCount).toBe(17);

    expect(Array.from(cube.axes[0]!.values)).toEqual([1000, 2000]);
    expect(Array.from(cube.kPathS!)).toEqual([0, 1.5e7]);
    expect(cube.kVec![3]).toBe(1.5e7);
    expect(getModeFrequencyHz(cube, 0, 0, 0)).toBe(5.0e9 + 0.123456789012345);
    expect(getModeFrequencyHz(cube, 1, 1, 1)).toBe(5.0e9 + 111 * 1.25e8 + 0.123456789012345);
    expect(cube.etaFmr![0]).toBeCloseTo(0.85, 6);
    expect(cube.etaFmr![1]).toBeCloseTo(0.8, 6);
    expect(getBranchId(cube, 0, 0, 0)).toBe(10);
    expect(getBranchId(cube, 1, 1, 1)).toBe(11);
    expect(isModeFieldRetained(cube, 0, 0, 0)).toBe(true);
    expect(isModeFieldRetained(cube, 0, 0, 1)).toBe(false);
    expect(getEdgeOverlapAxis0(cube, 0, 0, 0, 0)).toBeCloseTo(0.98, 5);
    expect(getEdgeOverlapAxis0(cube, 0, 0, 1, 1)).toBeCloseTo(0.89, 5);
    expect(getEdgeOverlapK(cube, 0, 0, 0)).toBeCloseTo(0.95, 5);
    expect(getEdgeOverlapK(cube, 1, 0, 1)).toBeCloseTo(0.88, 5);
    expect(cube.switchingBoundaries).toHaveLength(1);
    expect(cube.plaquetteHolonomy).toHaveLength(1);
  });

  it("fails closed on duplicate non-axis semantic_id and unknown semantic_id", () => {
    const valid = buildSyntheticFmpc01({
      caseCount: 2,
      kCount: 2,
      modeCount: 2,
      axis0Len: 2,
    });

    function patchColumnSemanticId(
      base: ArrayBuffer,
      colIndex: number,
      newSemanticId: number,
    ): ArrayBuffer {
      const baseBytes = new Uint8Array(base);
      const baseView = new DataView(base);
      const metaLen = baseView.getUint32(28, true);
      const colTableOff = baseView.getUint32(36, true);
      const dataOff = Number(baseView.getBigUint64(40, true));

      const metaObj = JSON.parse(
        new TextDecoder("utf-8").decode(
          baseBytes.subarray(FMPC01_HEADER_BYTES, FMPC01_HEADER_BYTES + metaLen),
        ),
      ) as { columns: Array<{ semantic_id: number }> };
      metaObj.columns[colIndex]!.semantic_id = newSemanticId;

      const newMetaBytes = new TextEncoder().encode(JSON.stringify(metaObj));
      const newMetaPadded = Math.ceil(newMetaBytes.length / 8) * 8;
      const newColTableOff = FMPC01_HEADER_BYTES + newMetaPadded;
      const colTableLen = dataOff - colTableOff;
      const newDataOff = newColTableOff + colTableLen;
      const payloadTail = baseBytes.subarray(dataOff);
      const newTotal = newDataOff + payloadTail.length;

      const out = new ArrayBuffer(newTotal);
      const outBytes = new Uint8Array(out);
      const outView = new DataView(out);
      outBytes.set(baseBytes.subarray(0, FMPC01_HEADER_BYTES), 0);
      outView.setUint32(28, newMetaBytes.length, true);
      outView.setUint32(32, newMetaPadded, true);
      outView.setUint32(36, newColTableOff, true);
      outView.setBigUint64(40, BigInt(newDataOff), true);
      outView.setBigUint64(48, BigInt(newTotal), true);
      outBytes.set(newMetaBytes, FMPC01_HEADER_BYTES);
      outBytes.set(baseBytes.subarray(colTableOff, dataOff), newColTableOff);
      outView.setUint16(newColTableOff + colIndex * 32, newSemanticId, true);
      outBytes.set(payloadTail, newDataOff);
      return out;
    }

    const decoded = decodeParametricCubeFmpc01(valid);
    const lwColIndex = decoded.columns.findIndex(
      (col) => col.descriptor.semanticId === FMPC01_SEMANTIC_ID.LINEWIDTH_HZ,
    );
    expect(lwColIndex).toBeGreaterThan(-1);

    // Duplicate non-axis semantic_id: turn linewidth_hz (21) into a second freq_hz (20)
    const duplicateBuf = patchColumnSemanticId(
      valid,
      lwColIndex,
      FMPC01_SEMANTIC_ID.FREQ_HZ,
    );
    expect(() => decodeParametricCubeFmpc01(duplicateBuf)).toThrow(/duplicate/i);

    // Unknown semantic_id (999) not in canonical §4.4 registry
    const unknownBuf = patchColumnSemanticId(valid, lwColIndex, 999);
    expect(() => decodeParametricCubeFmpc01(unknownBuf)).toThrow(/unknown/i);
  });

  it("guards NaN, Infinity, -Infinity, and fractional indices in flat index and accessor helpers", () => {
    const cube = decodeParametricCubeFmpc01(
      buildSyntheticFmpc01({
        caseCount: 4,
        kCount: 3,
        modeCount: 2,
        axis0Len: 2,
      }),
    );

    const invalidNumbers = [
      Number.NaN,
      Number.POSITIVE_INFINITY,
      Number.NEGATIVE_INFINITY,
      0.5,
      -0.5,
    ];

    for (const bad of invalidNumbers) {
      expect(flatModalIndex(cube, bad, 0, 0)).toBe(-1);
      expect(flatModalIndex(cube, 0, bad, 0)).toBe(-1);
      expect(flatModalIndex(cube, 0, 0, bad)).toBe(-1);

      expect(flatEdgeAxis0Index(cube, bad, 0, 0, 0)).toBe(-1);
      expect(flatEdgeAxis0Index(cube, 0, bad, 0, 0)).toBe(-1);
      expect(flatEdgeAxis0Index(cube, 0, 0, bad, 0)).toBe(-1);
      expect(flatEdgeAxis0Index(cube, 0, 0, 0, bad)).toBe(-1);

      expect(flatEdgeKIndex(cube, bad, 0, 0)).toBe(-1);
      expect(flatEdgeKIndex(cube, 0, bad, 0)).toBe(-1);
      expect(flatEdgeKIndex(cube, 0, 0, bad)).toBe(-1);

      expect(Number.isNaN(getModeFrequencyHz(cube, bad, 0, 0))).toBe(true);
      expect(Number.isNaN(getModeLinewidthHz(cube, 0, bad, 0))).toBe(true);
      expect(getBranchId(cube, 0, 0, bad)).toBe(-1);
      expect(isModeFieldRetained(cube, bad, 0, 0)).toBe(false);
      expect(Number.isNaN(getEdgeOverlapAxis0(cube, bad, 0, 0, 0))).toBe(true);
      expect(Number.isNaN(getEdgeOverlapK(cube, 0, bad, 0))).toBe(true);
    }
  });
});
