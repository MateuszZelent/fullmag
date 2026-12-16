import type { JsonObject } from "@/kernel/api/apiTypes";

import {
  normalizeVector3,
  vectorNorm,
} from "../../panels/model-roots/SpecInspectorHost";

export const CURVILINEAR_FIELD_EXPRESSION_VERSION = "field_expr.v1";

export type CurvilinearNormalMode =
  | "uniform"
  | "surface_normal"
  | "vector_function"
  | "sampled";

export type SurfaceNormalPolarity = "outward" | "inward";

export type SurfaceNormalSource =
  | "auto"
  | "analytic_sdf"
  | "cad_brep"
  | "mesh_harmonic";

export type VectorFunctionFrame = "object" | "world";

export interface CurvilinearVectorFieldDraft {
  readonly mode: CurvilinearNormalMode;
  readonly uniform: readonly [number, number, number];
  readonly polarity: SurfaceNormalPolarity;
  readonly source: SurfaceNormalSource;
  readonly exprX: string;
  readonly exprY: string;
  readonly exprZ: string;
  readonly frame: VectorFunctionFrame;
  readonly preservedFunctionMeta: JsonObject | null;
  readonly preservedSampledField: JsonObject | null;
}

export const CURVILINEAR_MODE_OPTIONS = [
  { value: "uniform", label: "Uniform" },
  { value: "surface_normal", label: "Surface normal" },
  { value: "vector_function", label: "Vector fn" },
] as const;

export const SURFACE_NORMAL_POLARITY_OPTIONS = [
  { value: "outward", label: "Outward (+n̂)" },
  { value: "inward", label: "Inward (−n̂)" },
] as const;

export const SURFACE_NORMAL_SOURCE_OPTIONS = [
  { value: "auto", label: "Auto (Analytic SDF → CAD → Mesh)" },
  { value: "analytic_sdf", label: "Analytic SDF (exact primitives & shells)" },
  { value: "cad_brep", label: "CAD B-Rep surface normal" },
  { value: "mesh_harmonic", label: "Mesh harmonic extension" },
] as const;

export const VECTOR_FUNCTION_FRAME_OPTIONS = [
  { value: "object", label: "Object local" },
  { value: "world", label: "World" },
] as const;

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function readFiniteVec3(
  value: unknown,
  fallback: readonly [number, number, number],
): [number, number, number] {
  if (
    Array.isArray(value) &&
    value.length >= 3 &&
    value.slice(0, 3).every((c) => typeof c === "number" && Number.isFinite(c))
  ) {
    return [value[0] as number, value[1] as number, value[2] as number];
  }
  return [fallback[0], fallback[1], fallback[2]];
}

function normalizePolarity(value: unknown): SurfaceNormalPolarity {
  return value === "inward" ? "inward" : "outward";
}

function normalizeSource(value: unknown): SurfaceNormalSource {
  if (
    value === "analytic_sdf" ||
    value === "cad_brep" ||
    value === "mesh_harmonic"
  ) {
    return value;
  }
  return "auto";
}

function normalizeFrame(value: unknown): VectorFunctionFrame {
  return value === "world" ? "world" : "object";
}

export function parseCurvilinearVectorField(
  rawField: unknown,
  rawUniformVec: unknown,
  fallbackVec: readonly [number, number, number] = [0, 0, 1],
): CurvilinearVectorFieldDraft {
  const uniformFallback = readFiniteVec3(rawUniformVec, fallbackVec);
  const safeUniform: [number, number, number] =
    vectorNorm(uniformFallback) > 1e-12
      ? uniformFallback
      : [fallbackVec[0], fallbackVec[1], fallbackVec[2]];

  const base: CurvilinearVectorFieldDraft = {
    mode: "uniform",
    uniform: safeUniform,
    polarity: "outward",
    source: "auto",
    exprX: "x",
    exprY: "y",
    exprZ: "z",
    frame: "object",
    preservedFunctionMeta: null,
    preservedSampledField: null,
  };

  const fieldRec = asRecord(rawField);
  if (!fieldRec) {
    return base;
  }

  const kind = typeof fieldRec.kind === "string" ? fieldRec.kind.trim().toLowerCase() : "";
  if (kind === "surface_normal") {
    return {
      ...base,
      mode: "surface_normal",
      polarity: normalizePolarity(fieldRec.polarity),
      source: normalizeSource(fieldRec.source),
    };
  }

  if (kind === "vector_function") {
    const fnRec = asRecord(fieldRec.function);
    const outputs = Array.isArray(fnRec?.outputs) ? fnRec.outputs : [];
    const exprX = typeof outputs[0] === "string" ? outputs[0] : "x";
    const exprY = typeof outputs[1] === "string" ? outputs[1] : "y";
    const exprZ = typeof outputs[2] === "string" ? outputs[2] : "z";
    const preservedMeta: JsonObject = {};
    if (fnRec) {
      if (typeof fnRec.name === "string" && fnRec.name.trim()) {
        preservedMeta.name = fnRec.name;
      }
      if (Array.isArray(fnRec.parameters) && fnRec.parameters.length > 0) {
        preservedMeta.parameters = structuredClone(fnRec.parameters) as JsonObject[];
      }
      if (Array.isArray(fnRec.locals) && fnRec.locals.length > 0) {
        preservedMeta.locals = structuredClone(fnRec.locals) as JsonObject[];
      }
    }
    return {
      ...base,
      mode: "vector_function",
      exprX,
      exprY,
      exprZ,
      frame: normalizeFrame(fieldRec.frame),
      preservedFunctionMeta:
        Object.keys(preservedMeta).length > 0 ? preservedMeta : null,
    };
  }

  if (kind === "sampled") {
    return {
      ...base,
      mode: "sampled",
      preservedSampledField: structuredClone(fieldRec) as JsonObject,
    };
  }

  if (kind === "constant") {
    const constantVec = readFiniteVec3(
      fieldRec.value ?? fieldRec.direction,
      safeUniform,
    );
    return {
      ...base,
      mode: "uniform",
      uniform:
        vectorNorm(constantVec) > 1e-12 ? constantVec : safeUniform,
    };
  }

  return base;
}

export function serializeCurvilinearVectorFieldToSceneField(
  draft: CurvilinearVectorFieldDraft,
): JsonObject | null {
  switch (draft.mode) {
    case "uniform":
      return null;
    case "surface_normal":
      return {
        kind: "surface_normal",
        polarity: draft.polarity,
        source: draft.source,
      };
    case "vector_function": {
      const fnPayload: JsonObject = {
        ...(draft.preservedFunctionMeta
          ? (structuredClone(draft.preservedFunctionMeta) as JsonObject)
          : {}),
        expression_version: CURVILINEAR_FIELD_EXPRESSION_VERSION,
        outputs: [
          draft.exprX.trim(),
          draft.exprY.trim(),
          draft.exprZ.trim(),
        ],
      };
      return {
        kind: "vector_function",
        function: fnPayload,
        frame: draft.frame,
      };
    }
    case "sampled":
      return draft.preservedSampledField
        ? (structuredClone(draft.preservedSampledField) as JsonObject)
        : null;
  }
}

export function serializeCurvilinearMaterialParameterField(
  draft: CurvilinearVectorFieldDraft,
  fallbackVec: readonly [number, number, number] = [0, 0, 1],
): JsonObject {
  const nonUniform = serializeCurvilinearVectorFieldToSceneField(draft);
  if (nonUniform) {
    return nonUniform;
  }
  return {
    kind: "constant",
    unit: null,
    value: normalizeVector3(draft.uniform, fallbackVec),
  };
}

export function validateCurvilinearVectorField(
  draft: CurvilinearVectorFieldDraft,
  label: string,
): string | null {
  if (draft.mode === "uniform") {
    if (vectorNorm(draft.uniform) < 1e-12) {
      return `${label} must be non-zero.`;
    }
    return null;
  }
  if (draft.mode === "vector_function") {
    if (
      !draft.exprX.trim() ||
      !draft.exprY.trim() ||
      !draft.exprZ.trim()
    ) {
      return `${label} vector function requires non-empty x, y, and z component expressions.`;
    }
    return null;
  }
  if (draft.mode === "sampled") {
    if (!draft.preservedSampledField) {
      return `${label} sampled field asset metadata is missing; switch mode to Uniform, Surface normal, or Vector fn.`;
    }
    return null;
  }
  return null;
}

export function formatCurvilinearSampledSummary(
  sampled: JsonObject | null,
): string {
  if (!sampled) return "Sampled vector field";
  const assetId =
    typeof sampled.asset_id === "string" && sampled.asset_id.trim()
      ? sampled.asset_id.trim()
      : "unnamed asset";
  const location =
    typeof sampled.location === "string" && sampled.location.trim()
      ? sampled.location.trim()
      : "field";
  return `Sampled (${assetId} · ${location})`;
}

export function formatCurvilinearVectorSummary(
  draft: CurvilinearVectorFieldDraft,
): string {
  switch (draft.mode) {
    case "surface_normal": {
      const sourceLabel =
        draft.source === "analytic_sdf"
          ? "analytic SDF"
          : draft.source === "cad_brep"
            ? "CAD B-Rep"
            : draft.source === "mesh_harmonic"
              ? "mesh harmonic"
              : "auto";
      return `Surface normal (${draft.polarity} · ${sourceLabel})`;
    }
    case "vector_function":
      return `Vector fn (${draft.exprX.trim() || "?"}, ${draft.exprY.trim() || "?"}, ${draft.exprZ.trim() || "?"}) [${draft.frame}]`;
    case "sampled":
      return formatCurvilinearSampledSummary(draft.preservedSampledField);
    case "uniform": {
      const [x, y, z] = normalizeVector3(draft.uniform, [0, 0, 1]);
      return `(${Number(x.toFixed(3))}, ${Number(y.toFixed(3))}, ${Number(z.toFixed(3))})`;
    }
  }
}

export function curvilinearVectorDraftEquals(
  a: CurvilinearVectorFieldDraft,
  b: CurvilinearVectorFieldDraft,
): boolean {
  if (a.mode !== b.mode) return false;
  switch (a.mode) {
    case "uniform":
      return (
        a.uniform[0] === b.uniform[0] &&
        a.uniform[1] === b.uniform[1] &&
        a.uniform[2] === b.uniform[2]
      );
    case "surface_normal":
      return a.polarity === b.polarity && a.source === b.source;
    case "vector_function":
      return (
        a.exprX === b.exprX &&
        a.exprY === b.exprY &&
        a.exprZ === b.exprZ &&
        a.frame === b.frame &&
        JSON.stringify(a.preservedFunctionMeta) ===
          JSON.stringify(b.preservedFunctionMeta)
      );
    case "sampled":
      return (
        JSON.stringify(a.preservedSampledField) ===
        JSON.stringify(b.preservedSampledField)
      );
  }
}
