import type { JsonObject } from "@/kernel/api/apiTypes";

import {
  CURVILINEAR_FIELD_EXPRESSION_VERSION,
  VECTOR_FUNCTION_FRAME_OPTIONS,
  type VectorFunctionFrame,
} from "./curvilinearNormalField";

export type ScalarFieldMode = "uniform" | "function" | "sampled";

export interface CurvilinearScalarFieldDraft {
  readonly mode: ScalarFieldMode;
  readonly uniform: number;
  readonly expr: string;
  readonly frame: VectorFunctionFrame;
  readonly unit: string;
  readonly preservedFunctionMeta: JsonObject | null;
  readonly preservedSampledField: JsonObject | null;
}

export const SCALAR_FIELD_MODE_OPTIONS = [
  { value: "uniform", label: "Uniform" },
  { value: "function", label: "Spatial fn" },
] as const;

export const SCALAR_FUNCTION_FRAME_OPTIONS = VECTOR_FUNCTION_FRAME_OPTIONS;

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function normalizeFrame(value: unknown): VectorFunctionFrame {
  return value === "world" ? "world" : "object";
}

function readFiniteNumber(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

export function parseCurvilinearScalarField(
  rawField: unknown,
  rawUniformScalar: unknown,
  fallbackScalar: number,
  defaultExpr: string,
  unit: string,
): CurvilinearScalarFieldDraft {
  const safeUniform = readFiniteNumber(rawUniformScalar, fallbackScalar);
  const base: CurvilinearScalarFieldDraft = {
    mode: "uniform",
    uniform: safeUniform,
    expr: defaultExpr,
    frame: "object",
    unit,
    preservedFunctionMeta: null,
    preservedSampledField: null,
  };

  const fieldRec = asRecord(rawField);
  if (!fieldRec) {
    return base;
  }

  const kind =
    typeof fieldRec.kind === "string" ? fieldRec.kind.trim().toLowerCase() : "";

  if (kind === "function") {
    const fnRec = asRecord(fieldRec.function);
    const outputs = Array.isArray(fnRec?.outputs) ? fnRec.outputs : [];
    const expr =
      typeof outputs[0] === "string" && outputs[0].trim().length > 0
        ? outputs[0]
        : defaultExpr;
    const preservedMeta: JsonObject = {};
    if (fnRec) {
      if (typeof fnRec.name === "string" && fnRec.name.trim()) {
        preservedMeta.name = fnRec.name;
      }
      if (Array.isArray(fnRec.parameters) && fnRec.parameters.length > 0) {
        preservedMeta.parameters = structuredClone(
          fnRec.parameters,
        ) as JsonObject[];
      }
      if (Array.isArray(fnRec.locals) && fnRec.locals.length > 0) {
        preservedMeta.locals = structuredClone(fnRec.locals) as JsonObject[];
      }
    }
    return {
      ...base,
      mode: "function",
      expr,
      frame: normalizeFrame(fieldRec.frame),
      unit:
        typeof fieldRec.unit === "string" && fieldRec.unit.trim()
          ? fieldRec.unit.trim()
          : unit,
      preservedFunctionMeta:
        Object.keys(preservedMeta).length > 0 ? preservedMeta : null,
    };
  }

  if (kind === "sampled") {
    return {
      ...base,
      mode: "sampled",
      unit:
        typeof fieldRec.unit === "string" && fieldRec.unit.trim()
          ? fieldRec.unit.trim()
          : unit,
      preservedSampledField: structuredClone(fieldRec) as JsonObject,
    };
  }

  if (kind === "constant") {
    return {
      ...base,
      mode: "uniform",
      uniform: readFiniteNumber(fieldRec.value, safeUniform),
    };
  }

  return base;
}

export function serializeCurvilinearScalarFieldToSceneField(
  draft: CurvilinearScalarFieldDraft,
): JsonObject | null {
  switch (draft.mode) {
    case "uniform":
      return null;
    case "function": {
      const fnPayload: JsonObject = {
        ...(draft.preservedFunctionMeta
          ? (structuredClone(draft.preservedFunctionMeta) as JsonObject)
          : {}),
        expression_version: CURVILINEAR_FIELD_EXPRESSION_VERSION,
        outputs: [draft.expr.trim()],
      };
      return {
        kind: "function",
        function: fnPayload,
        frame: draft.frame,
        unit: draft.unit || null,
      };
    }
    case "sampled":
      return draft.preservedSampledField
        ? (structuredClone(draft.preservedSampledField) as JsonObject)
        : null;
  }
}

export function validateCurvilinearScalarField(
  draft: CurvilinearScalarFieldDraft,
  label: string,
  options?: { strictlyPositive?: boolean; nonNegative?: boolean },
): string | null {
  if (draft.mode === "uniform") {
    if (!Number.isFinite(draft.uniform)) {
      return `${label} must be finite.`;
    }
    if (options?.strictlyPositive && draft.uniform <= 0) {
      return `${label} must be strictly positive (> 0).`;
    }
    if (options?.nonNegative && draft.uniform < 0) {
      return `${label} must be non-negative (>= 0).`;
    }
    return null;
  }
  if (draft.mode === "function") {
    if (!draft.expr.trim()) {
      return `${label} spatial function expression is required.`;
    }
    return null;
  }
  if (draft.mode === "sampled") {
    if (!draft.preservedSampledField) {
      return `${label} sampled field asset metadata is missing; switch mode to Uniform or Spatial fn.`;
    }
    return null;
  }
  return null;
}

export function formatCurvilinearScalarSampledSummary(
  sampled: JsonObject | null,
): string {
  if (!sampled) return "Sampled scalar field";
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

export function curvilinearScalarDraftEquals(
  a: CurvilinearScalarFieldDraft,
  b: CurvilinearScalarFieldDraft,
): boolean {
  if (a.mode !== b.mode) return false;
  switch (a.mode) {
    case "uniform":
      return a.uniform === b.uniform;
    case "function":
      return (
        a.expr === b.expr &&
        a.frame === b.frame &&
        a.unit === b.unit &&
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

export function findObjectMaterialParameterField(
  sceneObj: unknown,
  parameter: "aex_perp" | "tc",
): JsonObject | null {
  const objRec = asRecord(sceneObj);
  const fields = objRec?.material_parameter_fields;
  if (!Array.isArray(fields)) return null;
  for (const entry of fields) {
    const rec = asRecord(entry);
    if (!rec) continue;
    const rawParam = String(rec.parameter ?? "").trim().toLowerCase();
    const matches =
      parameter === "aex_perp"
        ? rawParam === "aex_perp" ||
          rawParam === "a_perp" ||
          rawParam === "exchange_stiffness_perp"
        : rawParam === "tc" ||
          rawParam === "tc_field" ||
          rawParam === "curie_temperature" ||
          rawParam === "curie_temperature_field";
    if (matches && rec.region_id == null) {
      return asRecord(rec.value) as JsonObject | null;
    }
  }
  return null;
}

export function upsertObjectMaterialParameterField(
  existingFields: readonly unknown[] | undefined,
  objectId: string,
  parameter: "aex_perp" | "tc",
  fieldValue: JsonObject | null,
): JsonObject[] {
  const retained: JsonObject[] = [];
  for (const entry of existingFields ?? []) {
    const rec = asRecord(entry);
    if (!rec) continue;
    const rawParam = String(rec.parameter ?? "").trim().toLowerCase();
    const isMatch =
      parameter === "aex_perp"
        ? rawParam === "aex_perp" ||
          rawParam === "a_perp" ||
          rawParam === "exchange_stiffness_perp"
        : rawParam === "tc" ||
          rawParam === "tc_field" ||
          rawParam === "curie_temperature" ||
          rawParam === "curie_temperature_field";
    if (isMatch && rec.region_id == null) {
      continue;
    }
    retained.push(structuredClone(rec) as JsonObject);
  }
  if (fieldValue) {
    retained.push({
      assignment_id: `${objectId}:object:${parameter}`,
      parameter,
      priority: 0,
      conflict_policy: "higher_priority_wins",
      value: fieldValue,
    });
  }
  return retained;
}
