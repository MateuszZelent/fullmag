import type { DecodedFieldVector } from "./codecs/types";

export type TensorProjectionToken =
  | "c0" | "c1" | "c2" | "c3" | "c4" | "c5" | "c6" | "c7" | "c8"
  | "frobenius" | "spin_flow_x" | "spin_flow_y" | "spin_flow_z"
  | "xx" | "yy" | "zz" | "yz" | "xz" | "xy" | "trace" | "von_mises";

export interface TensorFieldDescriptor {
  rank: number;
  shape: readonly number[];
  layout: string;
  axes: readonly string[];
  component_labels: readonly string[];
}

export function isFlowMajorTensorDescriptor(
  value: TensorFieldDescriptor | null | undefined,
): value is TensorFieldDescriptor {
  return value?.rank === 2 && Array.isArray(value.shape) && value.shape.length === 2 &&
    value.shape[0] === 3 && value.shape[1] === 3 &&
    value.layout === "flow_major" && Array.isArray(value.axes) && value.axes.length === 2 &&
    value.axes[0] === "flow" && value.axes[1] === "spin" &&
    Array.isArray(value.component_labels) && value.component_labels.length === 9 &&
    value.component_labels.every((label) => typeof label === "string" && label.trim().length > 0);
}

export function isSymmetricVoigt6TensorDescriptor(
  value: TensorFieldDescriptor | null | undefined,
): boolean {
  return value?.rank === 2 && Array.isArray(value.shape) && value.shape.length === 2 &&
    value.shape[0] === 3 && value.shape[1] === 3 &&
    value.layout === "symmetric_voigt_6" && Array.isArray(value.axes) && value.axes.length === 2 &&
    (value.axes[0] === "spatial" || value.axes[0] === "material") && value.axes[0] === value.axes[1] &&
    Array.isArray(value.component_labels) && value.component_labels.length === 6 &&
    value.component_labels.every((label) => typeof label === "string" && label.trim().length > 0);
}

const VOIGT6_COMPONENT_TOKENS = ["xx", "yy", "zz", "yz", "xz", "xy"] as const;

export function normalizeTensorProjection(value: unknown): TensorProjectionToken | null {
  return typeof value === "string" &&
    (/^c[0-8]$/.test(value) ||
      value === "frobenius" ||
      /^spin_flow_[xyz]$/.test(value) ||
      value === "xx" ||
      value === "yy" ||
      value === "zz" ||
      value === "yz" ||
      value === "xz" ||
      value === "xy" ||
      value === "trace" ||
      value === "von_mises")
    ? value as TensorProjectionToken : null;
}

export function tensorProjectionOutputKind(value: unknown): "scalar" | "vector" | null {
  const token = normalizeTensorProjection(value);
  return token ? token.startsWith("spin_flow_") ? "vector" : "scalar" : null;
}

export function tensorProjectionOptions(descriptor: TensorFieldDescriptor | null | undefined):
  { value: TensorProjectionToken; label: string }[] {
  if (descriptor && isSymmetricVoigt6TensorDescriptor(descriptor)) {
    return [
      ...VOIGT6_COMPONENT_TOKENS.map((token, index) => ({
        value: token as TensorProjectionToken,
        label: descriptor.component_labels[index] ?? token,
      })),
      { value: "trace" as const, label: "Trace (xx + yy + zz)" },
      { value: "von_mises" as const, label: "von Mises equivalent" },
    ];
  }
  if (!isFlowMajorTensorDescriptor(descriptor)) return [];
  return [
    ...descriptor.component_labels.map((label, index) => ({ value: `c${index}` as TensorProjectionToken, label })),
    { value: "frobenius" as const, label: "Frobenius norm" },
    ...(["x", "y", "z"] as const).map((axis) => ({
      value: `spin_flow_${axis}` as TensorProjectionToken,
      label: `Flow vector, spin ${axis.toUpperCase()}`,
    })),
  ];
}

export function tensorProjectionComponentLabels(
  descriptor: TensorFieldDescriptor | null | undefined,
  projection: string | null | undefined,
  componentCount: number,
): readonly string[] | null {
  if (descriptor && isSymmetricVoigt6TensorDescriptor(descriptor)) {
    if (projection === "full" && componentCount === 6) return descriptor.component_labels;
    const token = normalizeTensorProjection(projection);
    if (!token || componentCount !== 1) return null;
    const voigtIdx = (VOIGT6_COMPONENT_TOKENS as readonly string[]).indexOf(token);
    if (voigtIdx >= 0) return [descriptor.component_labels[voigtIdx] ?? token];
    if (token.startsWith("c")) {
      const idx = Number(token.slice(1));
      if (idx >= 0 && idx < 6) return [descriptor.component_labels[idx] ?? token];
    }
    if (token === "trace") return ["Trace"];
    if (token === "von_mises") return ["von Mises"];
    return null;
  }
  if (!isFlowMajorTensorDescriptor(descriptor)) return null;
  if (projection === "full" && componentCount === 9) return descriptor.component_labels;
  const token = normalizeTensorProjection(projection);
  if (!token) return null;
  if (token.startsWith("c") && componentCount === 1) return [descriptor.component_labels[Number(token.slice(1))]];
  if (token === "frobenius" && componentCount === 1) return ["Frobenius norm"];
  if (token.startsWith("spin_flow_") && componentCount === 3) {
    const spin = "xyz".indexOf(token.at(-1)!);
    return [0, 1, 2].map((flow) => descriptor.component_labels[3 * flow + spin]);
  }
  return null;
}

const projections = new WeakMap<DecodedFieldVector, Map<TensorProjectionToken, DecodedFieldVector>>();

/** Project a nodal carrier without changing its scope, indexing, or physical identity. */
export function projectTensorField(
  field: DecodedFieldVector,
  descriptor: TensorFieldDescriptor | null | undefined,
  value: unknown,
): DecodedFieldVector {
  const token = normalizeTensorProjection(value);
  if (isSymmetricVoigt6TensorDescriptor(descriptor)) {
    if (!token || field.nComp !== 6 || field.valueCount !== field.pointCount * 6 || field.values.length !== field.valueCount) {
      throw new Error("SymmetricVoigt6 projection requires a complete 6-component descriptor and carrier");
    }
    let cache = projections.get(field);
    const cached = cache?.get(token);
    if (cached) return cached;
    const projected: DecodedFieldVector = field.dtype === "float32"
      ? { ...field, dtype: "float32", nComp: 1, valueCount: field.pointCount, values: projectVoigt6Values(field.values, field.pointCount, token), projectionToken: token }
      : { ...field, dtype: "float64", nComp: 1, valueCount: field.pointCount, values: projectVoigt6Values(field.values, field.pointCount, token), projectionToken: token };
    if (!cache) { cache = new Map(); projections.set(field, cache); }
    cache.set(token, projected);
    return projected;
  }
  if (!isFlowMajorTensorDescriptor(descriptor) || !token || field.nComp !== 9 ||
    field.valueCount !== field.pointCount * 9 || field.values.length !== field.valueCount) {
    throw new Error("Tensor projection requires a complete flow-major 3x3 descriptor and carrier");
  }
  let cache = projections.get(field);
  const cached = cache?.get(token);
  if (cached) return cached;
  const nComp = tensorProjectionOutputKind(token) === "vector" ? 3 : 1;
  let projected: DecodedFieldVector;
  if (field.dtype === "float32") {
    const values = projectTensorValues(field.values, field.pointCount, nComp, token);
    projected = { ...field, dtype: "float32", nComp, valueCount: values.length, values, projectionToken: token };
  } else {
    const values = projectTensorValues(field.values, field.pointCount, nComp, token);
    projected = { ...field, dtype: "float64", nComp, valueCount: values.length, values, projectionToken: token };
  }
  if (!cache) { cache = new Map(); projections.set(field, cache); }
  cache.set(token, projected);
  return projected;
}

function projectVoigt6Values(source: Float32Array, pointCount: number, token: TensorProjectionToken): Float32Array;
function projectVoigt6Values(source: Float64Array, pointCount: number, token: TensorProjectionToken): Float64Array;
function projectVoigt6Values(
  source: Float32Array | Float64Array,
  pointCount: number,
  token: TensorProjectionToken,
): Float32Array | Float64Array {
  const values = source instanceof Float32Array
    ? new Float32Array(pointCount)
    : new Float64Array(pointCount);
  const voigtIdx = (VOIGT6_COMPONENT_TOKENS as readonly string[]).indexOf(token);
  const componentIdx = voigtIdx >= 0 ? voigtIdx : token.startsWith("c") ? Number(token.slice(1)) : -1;
  for (let point = 0; point < pointCount; point += 1) {
    const base = point * 6;
    if (token === "trace") {
      values[point] = source[base]! + source[base + 1]! + source[base + 2]!;
    } else if (token === "von_mises") {
      const sxx = source[base]!;
      const syy = source[base + 1]!;
      const szz = source[base + 2]!;
      const syz = source[base + 3]!;
      const sxz = source[base + 4]!;
      const sxy = source[base + 5]!;
      const d01 = sxx - syy;
      const d12 = syy - szz;
      const d20 = szz - sxx;
      values[point] = Math.sqrt(
        Math.max(0, 0.5 * (d01 * d01 + d12 * d12 + d20 * d20 + 6 * (syz * syz + sxz * sxz + sxy * sxy))),
      );
    } else if (componentIdx >= 0 && componentIdx < 6) {
      values[point] = source[base + componentIdx]!;
    } else {
      throw new Error(`Unsupported SymmetricVoigt6 projection token: ${token}`);
    }
  }
  if (values instanceof Float32Array && values.some((value) => !Number.isFinite(value))) {
    throw new Error("SymmetricVoigt6 projection produced non-finite float32 display values");
  }
  return values;
}

function projectTensorValues(
  source: Float32Array,
  pointCount: number,
  nComp: number,
  token: TensorProjectionToken,
): Float32Array;
function projectTensorValues(
  source: Float64Array,
  pointCount: number,
  nComp: number,
  token: TensorProjectionToken,
): Float64Array;
function projectTensorValues(
  source: Float32Array | Float64Array,
  pointCount: number,
  nComp: number,
  token: TensorProjectionToken,
): Float32Array | Float64Array {
  const vector = tensorProjectionOutputKind(token) === "vector";
  const values = source instanceof Float32Array
    ? new Float32Array(pointCount * nComp)
    : new Float64Array(pointCount * nComp);
  const spin = vector ? "xyz".indexOf(token.at(-1)!) : 0;
  const component = token.startsWith("c") ? Number(token.slice(1)) : 0;
  for (let point = 0; point < pointCount; point += 1) {
    const start = point * 9;
    if (vector) {
      for (let flow = 0; flow < 3; flow += 1) {
        values[point * 3 + flow] = source[start + flow * 3 + spin];
      }
    } else if (token === "frobenius") {
      let norm = 0;
      for (let index = 0; index < 9; index += 1) norm = Math.hypot(norm, source[start + index]);
      values[point] = norm;
    } else {
      values[point] = source[start + component];
    }
  }
  if (values instanceof Float32Array && values.some((value) => !Number.isFinite(value))) {
    throw new Error("Tensor projection produced non-finite float32 display values");
  }
  return values;
}

export interface TensorSurfaceField {
  nComp: number;
  pointCount: number;
  valueCount: number;
  values: Float32Array | Float64Array;
  projectionToken: "frobenius";
  tensorSurfaceDescriptor: TensorFieldDescriptor;
}

export function isTensorFrobeniusSurfaceField<T extends { nComp: number }>(field: T): field is T & TensorSurfaceField {
  const tensor: Partial<TensorSurfaceField> = field;
  return tensor.projectionToken === "frobenius" && isFlowMajorTensorDescriptor(tensor.tensorSurfaceDescriptor) &&
    tensor.nComp === 9 && typeof tensor.pointCount === "number" && tensor.valueCount === tensor.pointCount * 9 &&
    (tensor.values instanceof Float32Array || tensor.values instanceof Float64Array) && tensor.values.length === tensor.valueCount;
}

const surfaceFields = new WeakMap<DecodedFieldVector, Map<TensorFieldDescriptor, DecodedFieldVector>>();
export function retainTensorSurfaceField(field: DecodedFieldVector, descriptor: TensorFieldDescriptor | null | undefined): DecodedFieldVector {
  if (!isFlowMajorTensorDescriptor(descriptor) || field.nComp !== 9 || field.valueCount !== field.pointCount * 9 || field.values.length !== field.valueCount) {
    throw new Error("Tensor surface requires a complete flow-major 3x3 descriptor and carrier");
  }
  let cache = surfaceFields.get(field);
  const previous = cache?.get(descriptor);
  if (previous) return previous;
  const retained = { ...field, projectionToken: "frobenius", tensorSurfaceDescriptor: descriptor };
  if (!cache) { cache = new Map(); surfaceFields.set(field, cache); }
  cache.clear();
  cache.set(descriptor, retained);
  return retained;
}

/** Interpolate all components before taking a norm; weights belong to the actual carrier. */
export function interpolatedTensorFrobenius(values: ArrayLike<number>, indices: readonly number[], weights: readonly number[]): number {
  if (indices.length !== weights.length || indices.length === 0) throw new Error("Invalid tensor interpolation weights");
  let norm = 0;
  for (let component = 0; component < 9; component++) {
    let value = 0;
    for (let point = 0; point < indices.length; point++) value += values[indices[point] * 9 + component] * weights[point];
    norm = Math.hypot(norm, value);
  }
  return norm;
}
