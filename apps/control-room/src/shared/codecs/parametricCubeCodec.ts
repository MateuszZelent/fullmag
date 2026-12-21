/**
 * Fail-closed `FMPC01` binary tensor codec for Fullmag Parametric Study Cubes
 * (`docs/specs/parametric-study-loops-v1.md` §4.1–§4.5).
 *
 * All multi-byte integers and IEEE-754 floats are little-endian.
 * TypedArray views are zero-copy on little-endian hosts (every column offset is
 * verified to be 8-byte aligned) with an explicit DataView fallback for
 * big-endian hosts.
 */

export const FMPC01_MAGIC = "FMPC01" as const;
export const FMPC01_VERSION = 1 as const;
export const FMPC01_HEADER_BYTES = 64 as const;
export const FMPC01_COLUMN_DESCRIPTOR_BYTES = 32 as const;

export const FMPC01_FLAG_HAS_K_AXIS = 1 << 0;
export const FMPC01_FLAG_HAS_TRACKING = 1 << 1;
export const FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES = 1 << 2;
export const FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY = 1 << 3;
export const FMPC01_FLAG_IS_PARTIAL = 1 << 4;
export const FMPC01_KNOWN_FLAGS_MASK =
  FMPC01_FLAG_HAS_K_AXIS |
  FMPC01_FLAG_HAS_TRACKING |
  FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES |
  FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY |
  FMPC01_FLAG_IS_PARTIAL;

export const FMPC01_DTYPE = {
  F64: 1,
  F32: 2,
  I32: 3,
  U32: 4,
  U8: 5,
} as const;

export type Fmpc01DtypeCode = (typeof FMPC01_DTYPE)[keyof typeof FMPC01_DTYPE];

export const FMPC01_RANK_SCOPE = {
  AXIS: 0,
  CASE: 1,
  CASE_K: 2,
  CASE_K_MODE: 3,
  EDGE_AXIS0: 4,
  EDGE_K: 5,
  K_ONLY: 6,
} as const;

export type Fmpc01RankScopeCode =
  (typeof FMPC01_RANK_SCOPE)[keyof typeof FMPC01_RANK_SCOPE];

export const FMPC01_SEMANTIC_ID = {
  AXIS_VALUES: 1,
  K_VEC: 2,
  K_PATH_S: 3,
  M_AVG: 10,
  E_TOTAL_J: 11,
  MAX_TORQUE_A_PER_M: 12,
  FREQ_HZ: 20,
  LINEWIDTH_HZ: 21,
  ETA_FMR: 22,
  BLS_INTENSITY: 23,
  IPR: 24,
  V_GROUP_M_PER_S: 25,
  ELLIPTICITY: 26,
  BRANCH_ID: 30,
  OVERLAP_PREV_AXIS0: 31,
  OVERLAP_PREV_K: 32,
  FIELD_RETAINED_MASK: 33,
} as const;

export type ParametricCubeStatus =
  | "complete"
  | "partial"
  | "failed"
  | "in_progress";

export interface Fmpc01RetentionPolicyMeta {
  readonly policy: "all" | "top_modes" | "stride" | "spectrum_only" | string;
  readonly top_k?: number | null;
  readonly stride?: number | null;
  readonly store_equilibrium_m?: boolean;
}

export interface Fmpc01SwitchingBoundaryMeta {
  readonly axis_index: number;
  readonly between_samples: readonly [number, number];
  readonly max_delta_m: number;
  readonly antiparallel_triggered: boolean;
}

export interface Fmpc01PlaquetteHolonomyMeta {
  readonly axis0_index: number;
  readonly k_index: number;
  readonly kind: string;
  readonly detail: string;
}

export interface Fmpc01AxisMeta {
  readonly name: string;
  readonly si_unit: string;
  readonly display_unit: string;
  readonly shape: readonly number[];
}

export interface Fmpc01ColumnMeta {
  readonly index: number;
  readonly name: string;
  readonly semantic_id: number;
  readonly si_unit: string;
}

export interface DecodedFmpc01Header {
  readonly version: 1;
  readonly flags: number;
  readonly hasKAxis: boolean;
  readonly hasTracking: boolean;
  readonly hasSwitchingBoundaries: boolean;
  readonly hasPlaquetteHolonomy: boolean;
  readonly isPartial: boolean;
  readonly axisCount: number;
  readonly columnCount: number;
  readonly caseCount: number;
  readonly kCount: number;
  readonly modeCount: number;
  readonly axis0Len: number;
  readonly metadataJsonLen: number;
  readonly metadataPaddedLen: number;
  readonly columnTableOffset: number;
  readonly dataOffset: number;
  readonly totalPayloadBytes: number;
}

export interface DecodedFmpc01ColumnDescriptor {
  readonly index: number;
  readonly name: string;
  readonly siUnit: string;
  readonly semanticId: number;
  readonly dtype: Fmpc01DtypeCode;
  readonly rankScope: Fmpc01RankScopeCode;
  readonly componentsPerEntry: number;
  readonly byteOffset: number;
  readonly byteLength: number;
  readonly elementCount: number;
}

export type Fmpc01TypedArray =
  | Float64Array
  | Float32Array
  | Int32Array
  | Uint32Array
  | Uint8Array;

export interface DecodedFmpc01Column {
  readonly descriptor: DecodedFmpc01ColumnDescriptor;
  readonly data: Fmpc01TypedArray;
}

export interface DecodedParametricAxis {
  readonly index: number;
  readonly name: string;
  readonly siUnit: string;
  readonly displayUnit: string;
  readonly shape: readonly number[];
  readonly componentsPerEntry: number;
  readonly values: Float64Array;
}

export interface DecodedParametricCube {
  readonly header: DecodedFmpc01Header;
  readonly datasetId: string;
  readonly revision: number;
  readonly status: ParametricCubeStatus;
  readonly topologyFingerprint: string | null;
  readonly invalidationScope: string;
  readonly fieldRetention: Fmpc01RetentionPolicyMeta;
  readonly axes: readonly DecodedParametricAxis[];
  readonly switchingBoundaries: readonly Fmpc01SwitchingBoundaryMeta[];
  readonly plaquetteHolonomy: readonly Fmpc01PlaquetteHolonomyMeta[];
  readonly columns: readonly DecodedFmpc01Column[];
  readonly kVec: Float64Array | null;
  readonly kPathS: Float64Array | null;
  readonly mAvg: Float64Array | null;
  readonly eTotalJ: Float64Array | null;
  readonly maxTorqueAPerM: Float64Array | null;
  readonly freqHz: Float64Array | null;
  readonly linewidthHz: Float64Array | null;
  readonly etaFmr: Float32Array | null;
  readonly blsIntensity: Float32Array | null;
  readonly ipr: Float32Array | null;
  readonly vGroupMPerS: Float32Array | null;
  readonly ellipticity: Float32Array | null;
  readonly branchId: Int32Array | null;
  readonly overlapPrevAxis0: Float32Array | null;
  readonly overlapPrevK: Float32Array | null;
  readonly fieldRetainedMask: Uint8Array | null;
}

const IS_LITTLE_ENDIAN =
  new Uint16Array(new Uint8Array([1, 0]).buffer)[0] === 1;
const BIGINT_ZERO = BigInt(0);
const BIGINT_EIGHT = BigInt(8);

const VALID_STATUSES = new Set<string>([
  "complete",
  "partial",
  "failed",
  "in_progress",
]);

function dtypeByteSize(dtype: number): number | null {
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
      return null;
  }
}

function toSafeNumber(value: bigint, label: string): number {
  if (value < BIGINT_ZERO || value > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw new Error(`FMPC01 ${label} exceeds JS safe integer range: ${value.toString()}`);
  }
  return Number(value);
}

function assertAllZeroBytes(
  bytes: Uint8Array,
  start: number,
  end: number,
  label: string,
): void {
  for (let i = start; i < end; i += 1) {
    if (bytes[i] !== 0) {
      throw new Error(
        `FMPC01 non-zero ${label} byte at offset ${i}: 0x${bytes[i]!.toString(16).padStart(2, "0")}`,
      );
    }
  }
}

function expectedElementCountForRankScope(
  rankScope: Fmpc01RankScopeCode,
  caseCount: number,
  kCount: number,
  modeCount: number,
  axis0Len: number,
): bigint {
  const c = BigInt(caseCount);
  const k = BigInt(kCount);
  const m = BigInt(modeCount);
  switch (rankScope) {
    case FMPC01_RANK_SCOPE.AXIS:
    case FMPC01_RANK_SCOPE.CASE:
      return c;
    case FMPC01_RANK_SCOPE.CASE_K:
      return c * k;
    case FMPC01_RANK_SCOPE.CASE_K_MODE:
      return c * k * m;
    case FMPC01_RANK_SCOPE.EDGE_AXIS0: {
      if (axis0Len <= 1) {
        return BIGINT_ZERO;
      }
      const innerLen = BigInt(caseCount / axis0Len);
      return innerLen * BigInt(axis0Len - 1) * k * m;
    }
    case FMPC01_RANK_SCOPE.EDGE_K:
      return kCount <= 1 ? BIGINT_ZERO : c * BigInt(kCount - 1) * m;
    case FMPC01_RANK_SCOPE.K_ONLY:
      return k;
  }
}

function validateCanonicalSemanticColumn(
  semanticId: number,
  dtype: Fmpc01DtypeCode,
  rankScope: Fmpc01RankScopeCode,
  componentsPerEntry: number,
): void {
  switch (semanticId) {
    case FMPC01_SEMANTIC_ID.AXIS_VALUES:
      if (dtype !== FMPC01_DTYPE.F64 || rankScope !== FMPC01_RANK_SCOPE.AXIS) {
        throw new Error(
          `FMPC01 column semantic_id=1 (axis_values) requires dtype=f64 and rank_scope=0 (axis)`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.K_VEC:
      if (
        dtype !== FMPC01_DTYPE.F64 ||
        rankScope !== FMPC01_RANK_SCOPE.K_ONLY ||
        componentsPerEntry !== 3
      ) {
        throw new Error(
          `FMPC01 column semantic_id=2 (k_vec) requires dtype=f64, rank_scope=6 (k_only), components=3`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.K_PATH_S:
      if (
        dtype !== FMPC01_DTYPE.F64 ||
        rankScope !== FMPC01_RANK_SCOPE.K_ONLY ||
        componentsPerEntry !== 1
      ) {
        throw new Error(
          `FMPC01 column semantic_id=3 (k_path_s) requires dtype=f64, rank_scope=6 (k_only), components=1`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.M_AVG:
      if (
        dtype !== FMPC01_DTYPE.F64 ||
        rankScope !== FMPC01_RANK_SCOPE.CASE ||
        componentsPerEntry !== 3
      ) {
        throw new Error(
          `FMPC01 column semantic_id=10 (m_avg) requires dtype=f64, rank_scope=1 (case), components=3`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.E_TOTAL_J:
    case FMPC01_SEMANTIC_ID.MAX_TORQUE_A_PER_M:
      if (
        dtype !== FMPC01_DTYPE.F64 ||
        rankScope !== FMPC01_RANK_SCOPE.CASE ||
        componentsPerEntry !== 1
      ) {
        throw new Error(
          `FMPC01 column semantic_id=${semanticId} requires dtype=f64, rank_scope=1 (case), components=1`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.FREQ_HZ:
    case FMPC01_SEMANTIC_ID.LINEWIDTH_HZ:
      if (
        dtype !== FMPC01_DTYPE.F64 ||
        rankScope !== FMPC01_RANK_SCOPE.CASE_K_MODE ||
        componentsPerEntry !== 1
      ) {
        throw new Error(
          `FMPC01 column semantic_id=${semanticId} requires dtype=f64, rank_scope=3 (case_k_mode), components=1`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.ETA_FMR:
    case FMPC01_SEMANTIC_ID.BLS_INTENSITY:
    case FMPC01_SEMANTIC_ID.IPR:
    case FMPC01_SEMANTIC_ID.V_GROUP_M_PER_S:
    case FMPC01_SEMANTIC_ID.ELLIPTICITY:
      if (
        dtype !== FMPC01_DTYPE.F32 ||
        rankScope !== FMPC01_RANK_SCOPE.CASE_K_MODE ||
        componentsPerEntry !== 1
      ) {
        throw new Error(
          `FMPC01 column semantic_id=${semanticId} requires dtype=f32, rank_scope=3 (case_k_mode), components=1`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.BRANCH_ID:
      if (
        dtype !== FMPC01_DTYPE.I32 ||
        rankScope !== FMPC01_RANK_SCOPE.CASE_K_MODE ||
        componentsPerEntry !== 1
      ) {
        throw new Error(
          `FMPC01 column semantic_id=30 (branch_id) requires dtype=i32, rank_scope=3 (case_k_mode), components=1`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.OVERLAP_PREV_AXIS0:
      if (
        dtype !== FMPC01_DTYPE.F32 ||
        rankScope !== FMPC01_RANK_SCOPE.EDGE_AXIS0 ||
        componentsPerEntry !== 1
      ) {
        throw new Error(
          `FMPC01 column semantic_id=31 (overlap_prev_axis0) requires dtype=f32, rank_scope=4 (edge_axis0), components=1`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.OVERLAP_PREV_K:
      if (
        dtype !== FMPC01_DTYPE.F32 ||
        rankScope !== FMPC01_RANK_SCOPE.EDGE_K ||
        componentsPerEntry !== 1
      ) {
        throw new Error(
          `FMPC01 column semantic_id=32 (overlap_prev_k) requires dtype=f32, rank_scope=5 (edge_k), components=1`,
        );
      }
      return;
    case FMPC01_SEMANTIC_ID.FIELD_RETAINED_MASK:
      if (
        dtype !== FMPC01_DTYPE.U8 ||
        rankScope !== FMPC01_RANK_SCOPE.CASE_K_MODE ||
        componentsPerEntry !== 1
      ) {
        throw new Error(
          `FMPC01 column semantic_id=33 (field_retained_mask) requires dtype=u8, rank_scope=3 (case_k_mode), components=1`,
        );
      }
      return;
    default:
      throw new Error(
        `FMPC01 unknown column semantic_id=${semanticId} (not in canonical v1 registry §4.4)`,
      );
  }
}

function readTypedColumn(
  buffer: ArrayBuffer,
  view: DataView,
  absByteOffset: number,
  dtype: Fmpc01DtypeCode,
  scalarCount: number,
): Fmpc01TypedArray {
  if (dtype === FMPC01_DTYPE.U8) {
    return new Uint8Array(buffer, absByteOffset, scalarCount);
  }
  if (IS_LITTLE_ENDIAN) {
    switch (dtype) {
      case FMPC01_DTYPE.F64:
        return new Float64Array(buffer, absByteOffset, scalarCount);
      case FMPC01_DTYPE.F32:
        return new Float32Array(buffer, absByteOffset, scalarCount);
      case FMPC01_DTYPE.I32:
        return new Int32Array(buffer, absByteOffset, scalarCount);
      case FMPC01_DTYPE.U32:
        return new Uint32Array(buffer, absByteOffset, scalarCount);
    }
  }
  switch (dtype) {
    case FMPC01_DTYPE.F64: {
      const out = new Float64Array(scalarCount);
      for (let i = 0; i < scalarCount; i += 1) {
        out[i] = view.getFloat64(absByteOffset + i * 8, true);
      }
      return out;
    }
    case FMPC01_DTYPE.F32: {
      const out = new Float32Array(scalarCount);
      for (let i = 0; i < scalarCount; i += 1) {
        out[i] = view.getFloat32(absByteOffset + i * 4, true);
      }
      return out;
    }
    case FMPC01_DTYPE.I32: {
      const out = new Int32Array(scalarCount);
      for (let i = 0; i < scalarCount; i += 1) {
        out[i] = view.getInt32(absByteOffset + i * 4, true);
      }
      return out;
    }
    case FMPC01_DTYPE.U32: {
      const out = new Uint32Array(scalarCount);
      for (let i = 0; i < scalarCount; i += 1) {
        out[i] = view.getUint32(absByteOffset + i * 4, true);
      }
      return out;
    }
  }
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

interface ParsedMetadataJson {
  datasetId: string;
  revision: number;
  status: ParametricCubeStatus;
  topologyFingerprint: string | null;
  invalidationScope: string;
  fieldRetention: Fmpc01RetentionPolicyMeta;
  axes: Fmpc01AxisMeta[];
  columns: Fmpc01ColumnMeta[];
  switchingBoundaries: Fmpc01SwitchingBoundaryMeta[];
  plaquetteHolonomy: Fmpc01PlaquetteHolonomyMeta[];
}

function parseMetadataJson(
  rawBytes: Uint8Array,
  axisCount: number,
  columnCount: number,
  caseCount: number,
): ParsedMetadataJson {
  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(rawBytes);
  } catch (error) {
    throw new Error(
      `FMPC01 metadata JSON is not valid UTF-8: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (error) {
    throw new Error(
      `FMPC01 metadata block is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (!isPlainObject(parsed)) {
    throw new Error("FMPC01 metadata JSON root must be an object");
  }
  const datasetId = parsed.dataset_id;
  if (typeof datasetId !== "string" || datasetId.trim().length === 0) {
    throw new Error("FMPC01 metadata dataset_id must be a non-empty string");
  }
  const revision = parsed.revision;
  if (typeof revision !== "number" || !Number.isSafeInteger(revision) || revision < 0) {
    throw new Error("FMPC01 metadata revision must be a non-negative integer");
  }
  const status = parsed.status;
  if (typeof status !== "string" || !VALID_STATUSES.has(status)) {
    throw new Error(`FMPC01 metadata status is invalid: ${String(status)}`);
  }
  const topologyRaw = parsed.topology_fingerprint;
  if (
    topologyRaw !== undefined &&
    topologyRaw !== null &&
    typeof topologyRaw !== "string"
  ) {
    throw new Error("FMPC01 metadata topology_fingerprint must be string or null");
  }
  const invalidationScope = parsed.invalidation_scope;
  if (typeof invalidationScope !== "string" || invalidationScope.trim().length === 0) {
    throw new Error("FMPC01 metadata invalidation_scope must be a non-empty string");
  }
  const fieldRetention = parsed.field_retention;
  if (!isPlainObject(fieldRetention) || typeof fieldRetention.policy !== "string") {
    throw new Error("FMPC01 metadata field_retention must be an object with policy");
  }

  const axesRaw = parsed.axes;
  if (!Array.isArray(axesRaw) || axesRaw.length !== axisCount) {
    throw new Error(
      `FMPC01 metadata axes length mismatch: expected ${axisCount}, got ${Array.isArray(axesRaw) ? axesRaw.length : "non-array"}`,
    );
  }
  const axes: Fmpc01AxisMeta[] = [];
  for (let i = 0; i < axesRaw.length; i += 1) {
    const entry = axesRaw[i];
    if (!isPlainObject(entry)) {
      throw new Error(`FMPC01 metadata axes[${i}] must be an object`);
    }
    const { name, si_unit, display_unit, shape } = entry;
    if (
      typeof name !== "string" ||
      name.trim().length === 0 ||
      typeof si_unit !== "string" ||
      typeof display_unit !== "string" ||
      !Array.isArray(shape) ||
      shape.length === 0
    ) {
      throw new Error(`FMPC01 metadata axes[${i}] is malformed`);
    }
    const parsedShape: number[] = [];
    for (let d = 0; d < shape.length; d += 1) {
      const dim = shape[d];
      if (typeof dim !== "number" || !Number.isSafeInteger(dim) || dim < 1) {
        throw new Error(`FMPC01 metadata axes[${i}].shape[${d}] must be a positive integer`);
      }
      parsedShape.push(dim);
    }
    if (caseCount % parsedShape[0]! !== 0) {
      throw new Error(
        `FMPC01 metadata axes[${i}].shape[0] (${parsedShape[0]}) must divide case_count (${caseCount})`,
      );
    }
    axes.push({
      name,
      si_unit,
      display_unit,
      shape: parsedShape,
    });
  }

  const columnsRaw = parsed.columns;
  if (!Array.isArray(columnsRaw) || columnsRaw.length !== columnCount) {
    throw new Error(
      `FMPC01 metadata columns length mismatch: expected ${columnCount}, got ${Array.isArray(columnsRaw) ? columnsRaw.length : "non-array"}`,
    );
  }
  const columns: Fmpc01ColumnMeta[] = [];
  for (let i = 0; i < columnsRaw.length; i += 1) {
    const entry = columnsRaw[i];
    if (!isPlainObject(entry)) {
      throw new Error(`FMPC01 metadata columns[${i}] must be an object`);
    }
    const { index, name, semantic_id, si_unit } = entry;
    if (
      index !== i ||
      typeof name !== "string" ||
      typeof semantic_id !== "number" ||
      !Number.isSafeInteger(semantic_id) ||
      semantic_id < 0 ||
      semantic_id > 0xffff ||
      typeof si_unit !== "string"
    ) {
      throw new Error(`FMPC01 metadata columns[${i}] is malformed`);
    }
    columns.push({ index, name, semantic_id, si_unit });
  }

  const boundariesRaw = parsed.switching_boundaries;
  if (!Array.isArray(boundariesRaw)) {
    throw new Error("FMPC01 metadata switching_boundaries must be an array");
  }
  const switchingBoundaries: Fmpc01SwitchingBoundaryMeta[] = [];
  for (let i = 0; i < boundariesRaw.length; i += 1) {
    const entry = boundariesRaw[i];
    if (!isPlainObject(entry)) {
      throw new Error(`FMPC01 metadata switching_boundaries[${i}] must be an object`);
    }
    const between = entry.between_samples;
    if (
      typeof entry.axis_index !== "number" ||
      !Array.isArray(between) ||
      between.length !== 2 ||
      typeof between[0] !== "number" ||
      typeof between[1] !== "number" ||
      typeof entry.max_delta_m !== "number" ||
      typeof entry.antiparallel_triggered !== "boolean"
    ) {
      throw new Error(`FMPC01 metadata switching_boundaries[${i}] is malformed`);
    }
    switchingBoundaries.push({
      axis_index: entry.axis_index,
      between_samples: [between[0], between[1]],
      max_delta_m: entry.max_delta_m,
      antiparallel_triggered: entry.antiparallel_triggered,
    });
  }

  const holonomyRaw = parsed.plaquette_holonomy;
  if (!Array.isArray(holonomyRaw)) {
    throw new Error("FMPC01 metadata plaquette_holonomy must be an array");
  }
  const plaquetteHolonomy: Fmpc01PlaquetteHolonomyMeta[] = [];
  for (let i = 0; i < holonomyRaw.length; i += 1) {
    const entry = holonomyRaw[i];
    if (
      !isPlainObject(entry) ||
      typeof entry.axis0_index !== "number" ||
      typeof entry.k_index !== "number" ||
      typeof entry.kind !== "string" ||
      typeof entry.detail !== "string"
    ) {
      throw new Error(`FMPC01 metadata plaquette_holonomy[${i}] is malformed`);
    }
    plaquetteHolonomy.push({
      axis0_index: entry.axis0_index,
      k_index: entry.k_index,
      kind: entry.kind,
      detail: entry.detail,
    });
  }

  return {
    datasetId,
    revision,
    status: status as ParametricCubeStatus,
    topologyFingerprint: topologyRaw ?? null,
    invalidationScope,
    fieldRetention: {
      policy: fieldRetention.policy,
      top_k:
        typeof fieldRetention.top_k === "number" ? fieldRetention.top_k : null,
      stride:
        typeof fieldRetention.stride === "number" ? fieldRetention.stride : null,
      store_equilibrium_m:
        typeof fieldRetention.store_equilibrium_m === "boolean"
          ? fieldRetention.store_equilibrium_m
          : true,
    },
    axes,
    columns,
    switchingBoundaries,
    plaquetteHolonomy,
  };
}

/**
 * Decode and strictly validate a complete `FMPC01` binary tensor payload.
 * Fails closed on every violation enumerated in spec §4.5.
 */
export function decodeParametricCubeFmpc01(
  buffer: ArrayBuffer,
): DecodedParametricCube {
  if (!(buffer instanceof ArrayBuffer)) {
    throw new Error("FMPC01 payload must be an ArrayBuffer");
  }
  if (buffer.byteLength < FMPC01_HEADER_BYTES) {
    throw new Error(
      `FMPC01 buffer too short: ${buffer.byteLength} bytes, minimum header is ${FMPC01_HEADER_BYTES} bytes`,
    );
  }

  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);

  const magic = String.fromCharCode(
    bytes[0]!,
    bytes[1]!,
    bytes[2]!,
    bytes[3]!,
    bytes[4]!,
    bytes[5]!,
  );
  if (magic !== FMPC01_MAGIC) {
    throw new Error(
      `Invalid FMPC01 magic: expected "${FMPC01_MAGIC}", got "${magic}"`,
    );
  }

  const version = view.getUint16(6, true);
  if (version !== FMPC01_VERSION) {
    throw new Error(
      `Unsupported FMPC01 version: expected ${FMPC01_VERSION}, got ${version}`,
    );
  }

  const flags = view.getUint16(8, true);
  if ((flags & ~FMPC01_KNOWN_FLAGS_MASK) !== 0) {
    throw new Error(
      `FMPC01 header contains unknown flag bits: 0x${flags.toString(16).padStart(4, "0")}`,
    );
  }

  assertAllZeroBytes(bytes, 56, 64, "header reserved");

  const axisCount = view.getUint16(10, true);
  const columnCount = view.getUint32(12, true);
  const caseCount = view.getUint32(16, true);
  const kCount = view.getUint32(20, true);
  const modeCount = view.getUint32(24, true);
  const metadataJsonLen = view.getUint32(28, true);
  const metadataPaddedLen = view.getUint32(32, true);
  const columnTableOffset = view.getUint32(36, true);
  const dataOffsetBig = view.getBigUint64(40, true);
  const totalPayloadBytesBig = view.getBigUint64(48, true);

  if (axisCount < 1) {
    throw new Error(`FMPC01 axis_count must be >= 1, got ${axisCount}`);
  }
  if (columnCount < 1) {
    throw new Error(`FMPC01 column_count must be >= 1, got ${columnCount}`);
  }
  if (caseCount < 1) {
    throw new Error(`FMPC01 case_count must be >= 1, got ${caseCount}`);
  }
  if (kCount < 1) {
    throw new Error(`FMPC01 k_count must be >= 1, got ${kCount}`);
  }

  if (totalPayloadBytesBig !== BigInt(buffer.byteLength)) {
    throw new Error(
      `FMPC01 total_payload_bytes mismatch: header declares ${totalPayloadBytesBig.toString()}, buffer length is ${buffer.byteLength}`,
    );
  }

  if (metadataJsonLen === 0) {
    throw new Error("FMPC01 metadata_json_len must be > 0");
  }
  if (metadataPaddedLen < metadataJsonLen) {
    throw new Error(
      `FMPC01 metadata_padded_len (${metadataPaddedLen}) < metadata_json_len (${metadataJsonLen})`,
    );
  }
  if (metadataPaddedLen % 8 !== 0) {
    throw new Error(
      `FMPC01 metadata_padded_len (${metadataPaddedLen}) is not 8-byte aligned`,
    );
  }

  const expectedColumnTableOffset = BigInt(FMPC01_HEADER_BYTES) + BigInt(metadataPaddedLen);
  if (BigInt(columnTableOffset) !== expectedColumnTableOffset) {
    throw new Error(
      `FMPC01 column_table_offset mismatch: expected ${expectedColumnTableOffset.toString()}, got ${columnTableOffset}`,
    );
  }

  const expectedDataOffset =
    expectedColumnTableOffset +
    BigInt(FMPC01_COLUMN_DESCRIPTOR_BYTES) * BigInt(columnCount);
  if (dataOffsetBig !== expectedDataOffset) {
    throw new Error(
      `FMPC01 data_offset mismatch: expected ${expectedDataOffset.toString()}, got ${dataOffsetBig.toString()}`,
    );
  }
  if (dataOffsetBig % BIGINT_EIGHT !== BIGINT_ZERO) {
    throw new Error(
      `FMPC01 data_offset (${dataOffsetBig.toString()}) is not 8-byte aligned`,
    );
  }
  if (dataOffsetBig > totalPayloadBytesBig) {
    throw new Error(
      `FMPC01 data_offset (${dataOffsetBig.toString()}) exceeds total_payload_bytes (${totalPayloadBytesBig.toString()})`,
    );
  }

  const dataOffset = toSafeNumber(dataOffsetBig, "data_offset");
  const totalPayloadBytes = buffer.byteLength;
  const payloadDataLen = totalPayloadBytes - dataOffset;

  assertAllZeroBytes(
    bytes,
    FMPC01_HEADER_BYTES + metadataJsonLen,
    FMPC01_HEADER_BYTES + metadataPaddedLen,
    "metadata padding",
  );

  const metadata = parseMetadataJson(
    bytes.subarray(FMPC01_HEADER_BYTES, FMPC01_HEADER_BYTES + metadataJsonLen),
    axisCount,
    columnCount,
    caseCount,
  );
  const axis0Len = metadata.axes[0]!.shape[0]!;

  const descriptors: DecodedFmpc01ColumnDescriptor[] = [];
  const ranges: Array<{ index: number; start: number; end: number }> = [];
  const seenNonAxisSemantics = new Set<number>();

  for (let i = 0; i < columnCount; i += 1) {
    const descOff = columnTableOffset + i * FMPC01_COLUMN_DESCRIPTOR_BYTES;
    const semanticId = view.getUint16(descOff + 0, true);
    const dtypeRaw = view.getUint8(descOff + 2);
    const rankScopeRaw = view.getUint8(descOff + 3);
    const componentsPerEntry = view.getUint32(descOff + 4, true);
    const byteOffsetBig = view.getBigUint64(descOff + 8, true);
    const byteLengthBig = view.getBigUint64(descOff + 16, true);
    const elementCountBig = view.getBigUint64(descOff + 24, true);

    const colMeta = metadata.columns[i]!;
    if (colMeta.semantic_id !== semanticId) {
      throw new Error(
        `FMPC01 column[${i}] semantic_id mismatch: descriptor=${semanticId}, metadata=${colMeta.semantic_id}`,
      );
    }

    const elemSize = dtypeByteSize(dtypeRaw);
    if (elemSize === null) {
      throw new Error(`FMPC01 column[${i}] has unknown dtype ${dtypeRaw}`);
    }
    const dtype = dtypeRaw as Fmpc01DtypeCode;

    if (rankScopeRaw > FMPC01_RANK_SCOPE.K_ONLY) {
      throw new Error(
        `FMPC01 column[${i}] has unknown rank_scope ${rankScopeRaw} (max supported is ${FMPC01_RANK_SCOPE.K_ONLY})`,
      );
    }
    const rankScope = rankScopeRaw as Fmpc01RankScopeCode;

    if (componentsPerEntry < 1) {
      throw new Error(
        `FMPC01 column[${i}] components_per_entry must be >= 1, got ${componentsPerEntry}`,
      );
    }

    validateCanonicalSemanticColumn(
      semanticId,
      dtype,
      rankScope,
      componentsPerEntry,
    );
    if (semanticId !== FMPC01_SEMANTIC_ID.AXIS_VALUES) {
      if (seenNonAxisSemantics.has(semanticId)) {
        throw new Error(
          `FMPC01 duplicate non-axis column semantic_id=${semanticId} at column[${i}]`,
        );
      }
      seenNonAxisSemantics.add(semanticId);
    }

    const expectedElements = expectedElementCountForRankScope(
      rankScope,
      caseCount,
      kCount,
      modeCount,
      axis0Len,
    );
    if (elementCountBig !== expectedElements) {
      throw new Error(
        `FMPC01 column[${i}] (${colMeta.name}) element_count mismatch for rank_scope=${rankScope}: expected ${expectedElements.toString()}, got ${elementCountBig.toString()}`,
      );
    }

    const expectedByteLength =
      elementCountBig * BigInt(componentsPerEntry) * BigInt(elemSize);
    if (byteLengthBig !== expectedByteLength) {
      throw new Error(
        `FMPC01 column[${i}] (${colMeta.name}) byte_length mismatch: expected ${expectedByteLength.toString()}, got ${byteLengthBig.toString()}`,
      );
    }

    if (byteOffsetBig % BIGINT_EIGHT !== BIGINT_ZERO) {
      throw new Error(
        `FMPC01 column[${i}] (${colMeta.name}) byte_offset (${byteOffsetBig.toString()}) is not 8-byte aligned`,
      );
    }

    const endRelBig = byteOffsetBig + byteLengthBig;
    if (endRelBig > BigInt(payloadDataLen)) {
      throw new Error(
        `FMPC01 column[${i}] (${colMeta.name}) range [${byteOffsetBig.toString()}, ${endRelBig.toString()}) exceeds data payload length ${payloadDataLen}`,
      );
    }

    const byteOffset = toSafeNumber(byteOffsetBig, `column[${i}].byte_offset`);
    const byteLength = toSafeNumber(byteLengthBig, `column[${i}].byte_length`);
    const elementCount = toSafeNumber(elementCountBig, `column[${i}].element_count`);

    descriptors.push({
      index: i,
      name: colMeta.name,
      siUnit: colMeta.si_unit,
      semanticId,
      dtype,
      rankScope,
      componentsPerEntry,
      byteOffset,
      byteLength,
      elementCount,
    });
    ranges.push({
      index: i,
      start: byteOffset,
      end: byteOffset + byteLength,
    });
  }

  // Verify non-overlapping ranges, zero inter-column alignment padding, and no trailing bytes.
  ranges.sort((a, b) => (a.start !== b.start ? a.start - b.start : a.end - b.end));
  let coveredEnd = 0;
  for (let i = 0; i < ranges.length; i += 1) {
    const range = ranges[i]!;
    if (range.start < coveredEnd) {
      throw new Error(
        `FMPC01 column[${range.index}] byte range [${range.start}, ${range.end}) overlaps previous column ending at ${coveredEnd}`,
      );
    }
    if (range.start > coveredEnd) {
      assertAllZeroBytes(
        bytes,
        dataOffset + coveredEnd,
        dataOffset + range.start,
        "inter-column padding",
      );
    }
    coveredEnd = range.end;
  }
  if (coveredEnd !== payloadDataLen) {
    throw new Error(
      `FMPC01 payload contains ${payloadDataLen - coveredEnd} trailing bytes after final column`,
    );
  }

  const columns: DecodedFmpc01Column[] = [];
  const axisColumns: DecodedFmpc01Column[] = [];
  let kVec: Float64Array | null = null;
  let kPathS: Float64Array | null = null;
  let mAvg: Float64Array | null = null;
  let eTotalJ: Float64Array | null = null;
  let maxTorqueAPerM: Float64Array | null = null;
  let freqHz: Float64Array | null = null;
  let linewidthHz: Float64Array | null = null;
  let etaFmr: Float32Array | null = null;
  let blsIntensity: Float32Array | null = null;
  let ipr: Float32Array | null = null;
  let vGroupMPerS: Float32Array | null = null;
  let ellipticity: Float32Array | null = null;
  let branchId: Int32Array | null = null;
  let overlapPrevAxis0: Float32Array | null = null;
  let overlapPrevK: Float32Array | null = null;
  let fieldRetainedMask: Uint8Array | null = null;

  for (let i = 0; i < descriptors.length; i += 1) {
    const descriptor = descriptors[i]!;
    const scalarCount = descriptor.elementCount * descriptor.componentsPerEntry;
    const data = readTypedColumn(
      buffer,
      view,
      dataOffset + descriptor.byteOffset,
      descriptor.dtype,
      scalarCount,
    );
    const decodedCol: DecodedFmpc01Column = { descriptor, data };
    columns.push(decodedCol);

    switch (descriptor.semanticId) {
      case FMPC01_SEMANTIC_ID.AXIS_VALUES:
        axisColumns.push(decodedCol);
        break;
      case FMPC01_SEMANTIC_ID.K_VEC:
        kVec = data as Float64Array;
        break;
      case FMPC01_SEMANTIC_ID.K_PATH_S:
        kPathS = data as Float64Array;
        break;
      case FMPC01_SEMANTIC_ID.M_AVG:
        mAvg = data as Float64Array;
        break;
      case FMPC01_SEMANTIC_ID.E_TOTAL_J:
        eTotalJ = data as Float64Array;
        break;
      case FMPC01_SEMANTIC_ID.MAX_TORQUE_A_PER_M:
        maxTorqueAPerM = data as Float64Array;
        break;
      case FMPC01_SEMANTIC_ID.FREQ_HZ:
        freqHz = data as Float64Array;
        break;
      case FMPC01_SEMANTIC_ID.LINEWIDTH_HZ:
        linewidthHz = data as Float64Array;
        break;
      case FMPC01_SEMANTIC_ID.ETA_FMR:
        etaFmr = data as Float32Array;
        break;
      case FMPC01_SEMANTIC_ID.BLS_INTENSITY:
        blsIntensity = data as Float32Array;
        break;
      case FMPC01_SEMANTIC_ID.IPR:
        ipr = data as Float32Array;
        break;
      case FMPC01_SEMANTIC_ID.V_GROUP_M_PER_S:
        vGroupMPerS = data as Float32Array;
        break;
      case FMPC01_SEMANTIC_ID.ELLIPTICITY:
        ellipticity = data as Float32Array;
        break;
      case FMPC01_SEMANTIC_ID.BRANCH_ID:
        branchId = data as Int32Array;
        break;
      case FMPC01_SEMANTIC_ID.OVERLAP_PREV_AXIS0:
        overlapPrevAxis0 = data as Float32Array;
        break;
      case FMPC01_SEMANTIC_ID.OVERLAP_PREV_K:
        overlapPrevK = data as Float32Array;
        break;
      case FMPC01_SEMANTIC_ID.FIELD_RETAINED_MASK:
        fieldRetainedMask = data as Uint8Array;
        break;
    }
  }

  if (axisColumns.length !== axisCount) {
    throw new Error(
      `FMPC01 axis column count mismatch: header declares axis_count=${axisCount}, found ${axisColumns.length} columns with semantic_id=1`,
    );
  }

  const axes: DecodedParametricAxis[] = metadata.axes.map((meta, index) => ({
    index,
    name: meta.name,
    siUnit: meta.si_unit,
    displayUnit: meta.display_unit,
    shape: meta.shape,
    componentsPerEntry: axisColumns[index]!.descriptor.componentsPerEntry,
    values: axisColumns[index]!.data as Float64Array,
  }));

  const header: DecodedFmpc01Header = {
    version: FMPC01_VERSION,
    flags,
    hasKAxis: (flags & FMPC01_FLAG_HAS_K_AXIS) !== 0,
    hasTracking: (flags & FMPC01_FLAG_HAS_TRACKING) !== 0,
    hasSwitchingBoundaries: (flags & FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES) !== 0,
    hasPlaquetteHolonomy: (flags & FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY) !== 0,
    isPartial: (flags & FMPC01_FLAG_IS_PARTIAL) !== 0,
    axisCount,
    columnCount,
    caseCount,
    kCount,
    modeCount,
    axis0Len,
    metadataJsonLen,
    metadataPaddedLen,
    columnTableOffset,
    dataOffset,
    totalPayloadBytes,
  };

  return {
    header,
    datasetId: metadata.datasetId,
    revision: metadata.revision,
    status: metadata.status,
    topologyFingerprint: metadata.topologyFingerprint,
    invalidationScope: metadata.invalidationScope,
    fieldRetention: metadata.fieldRetention,
    axes,
    switchingBoundaries: metadata.switchingBoundaries,
    plaquetteHolonomy: metadata.plaquetteHolonomy,
    columns,
    kVec,
    kPathS,
    mAvg,
    eTotalJ,
    maxTorqueAPerM,
    freqHz,
    linewidthHz,
    etaFmr,
    blsIntensity,
    ipr,
    vGroupMPerS,
    ellipticity,
    branchId,
    overlapPrevAxis0,
    overlapPrevK,
    fieldRetainedMask,
  };
}

export function flatModalIndex(
  cube: DecodedParametricCube,
  caseIndex: number,
  kIndex: number,
  modeIndex: number,
): number {
  if (
    !Number.isInteger(caseIndex) ||
    !Number.isInteger(kIndex) ||
    !Number.isInteger(modeIndex)
  ) {
    return -1;
  }
  const { caseCount, kCount, modeCount } = cube.header;
  if (
    caseIndex < 0 ||
    caseIndex >= caseCount ||
    kIndex < 0 ||
    kIndex >= kCount ||
    modeIndex < 0 ||
    modeIndex >= modeCount
  ) {
    return -1;
  }
  return (caseIndex * kCount + kIndex) * modeCount + modeIndex;
}

export function flatEdgeAxis0Index(
  cube: DecodedParametricCube,
  outerEdge: number,
  innerIndex: number,
  kIndex: number,
  modeIndex: number,
): number {
  if (
    !Number.isInteger(outerEdge) ||
    !Number.isInteger(innerIndex) ||
    !Number.isInteger(kIndex) ||
    !Number.isInteger(modeIndex)
  ) {
    return -1;
  }
  const { axis0Len, caseCount, kCount, modeCount } = cube.header;
  if (axis0Len <= 1 || modeCount === 0 || caseCount % axis0Len !== 0) {
    return -1;
  }
  const innerLen = caseCount / axis0Len;
  if (
    outerEdge < 0 ||
    outerEdge >= axis0Len - 1 ||
    innerIndex < 0 ||
    innerIndex >= innerLen ||
    kIndex < 0 ||
    kIndex >= kCount ||
    modeIndex < 0 ||
    modeIndex >= modeCount
  ) {
    return -1;
  }
  const stepIdx = outerEdge * innerLen + innerIndex;
  return (stepIdx * kCount + kIndex) * modeCount + modeIndex;
}

export function flatEdgeKIndex(
  cube: DecodedParametricCube,
  caseIndex: number,
  kEdge: number,
  modeIndex: number,
): number {
  if (
    !Number.isInteger(caseIndex) ||
    !Number.isInteger(kEdge) ||
    !Number.isInteger(modeIndex)
  ) {
    return -1;
  }
  const { caseCount, kCount, modeCount } = cube.header;
  if (kCount <= 1 || modeCount === 0) {
    return -1;
  }
  const kEdges = kCount - 1;
  if (
    caseIndex < 0 ||
    caseIndex >= caseCount ||
    kEdge < 0 ||
    kEdge >= kEdges ||
    modeIndex < 0 ||
    modeIndex >= modeCount
  ) {
    return -1;
  }
  return (caseIndex * kEdges + kEdge) * modeCount + modeIndex;
}

export function getModeFrequencyHz(
  cube: DecodedParametricCube,
  caseIndex: number,
  kIndex: number,
  modeIndex: number,
): number {
  const idx = flatModalIndex(cube, caseIndex, kIndex, modeIndex);
  if (idx < 0 || cube.freqHz === null || idx >= cube.freqHz.length) {
    return Number.NaN;
  }
  return cube.freqHz[idx]!;
}

export function getModeLinewidthHz(
  cube: DecodedParametricCube,
  caseIndex: number,
  kIndex: number,
  modeIndex: number,
): number {
  const idx = flatModalIndex(cube, caseIndex, kIndex, modeIndex);
  if (idx < 0 || cube.linewidthHz === null || idx >= cube.linewidthHz.length) {
    return Number.NaN;
  }
  return cube.linewidthHz[idx]!;
}

export function getBranchId(
  cube: DecodedParametricCube,
  caseIndex: number,
  kIndex: number,
  modeIndex: number,
): number {
  const idx = flatModalIndex(cube, caseIndex, kIndex, modeIndex);
  if (idx < 0 || cube.branchId === null || idx >= cube.branchId.length) {
    return -1;
  }
  return cube.branchId[idx]!;
}

export function isModeFieldRetained(
  cube: DecodedParametricCube,
  caseIndex: number,
  kIndex: number,
  modeIndex: number,
): boolean {
  const idx = flatModalIndex(cube, caseIndex, kIndex, modeIndex);
  if (
    idx < 0 ||
    cube.fieldRetainedMask === null ||
    idx >= cube.fieldRetainedMask.length
  ) {
    return false;
  }
  return cube.fieldRetainedMask[idx] === 1;
}

export function getEdgeOverlapAxis0(
  cube: DecodedParametricCube,
  outerEdge: number,
  innerIndex: number,
  kIndex: number,
  modeIndex: number,
): number {
  const idx = flatEdgeAxis0Index(cube, outerEdge, innerIndex, kIndex, modeIndex);
  if (
    idx < 0 ||
    cube.overlapPrevAxis0 === null ||
    idx >= cube.overlapPrevAxis0.length
  ) {
    return Number.NaN;
  }
  return cube.overlapPrevAxis0[idx]!;
}

export function getEdgeOverlapK(
  cube: DecodedParametricCube,
  caseIndex: number,
  kEdge: number,
  modeIndex: number,
): number {
  const idx = flatEdgeKIndex(cube, caseIndex, kEdge, modeIndex);
  if (idx < 0 || cube.overlapPrevK === null || idx >= cube.overlapPrevK.length) {
    return Number.NaN;
  }
  return cube.overlapPrevK[idx]!;
}

/**
 * Iterative finite min/max reduction safe for large TypedArrays (never uses
 * `Math.min(...arr)` / `Math.max(...arr)` argument spreads).
 */
export function computeFiniteMinMax(
  values: ArrayLike<number>,
): { readonly min: number; readonly max: number } | null {
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  let found = false;
  for (let i = 0; i < values.length; i += 1) {
    const v = values[i]!;
    if (!Number.isFinite(v)) {
      continue;
    }
    if (v < min) {
      min = v;
    }
    if (v > max) {
      max = v;
    }
    found = true;
  }
  return found ? { min, max } : null;
}
