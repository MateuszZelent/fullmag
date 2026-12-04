import type {
  ScriptCursorSelectionRef,
  Selection,
} from "@/kernel/selection/selectionTypes";
import {
  buildInsertKwargEdit,
  formatPythonValuePreservingStyle,
  utf16OffsetToUtf8ByteOffset,
  utf8ByteOffsetToUtf16Offset,
  type AttributeSpec,
  type ByteRange,
  type CellSection,
  type CommandSpec,
  type ConstDefinition,
  type DslSchema,
  type EditabilityClass,
  type ParamSpec,
  type ParsedCallArg,
  type ParsedCommand,
  type QuantitySchemaEntry,
  type ScriptAnalysis,
  type ScriptEditorState,
  type ScriptMaterialCatalogItem,
  type TextEdit,
} from "@/modules/script-editor/public";

import {
  buildObjectSelection,
  buildRootSelection,
} from "../../panels/model-roots/SpecInspectorHost";
import type {
  InspectorDomain,
  InspectorTone,
  SymbolInfo,
  UnitOption,
} from "../../shared";

export type ScriptInspectorDraft = Record<string, unknown>;

export const UNIT_CATALOG_BY_SI: Readonly<
  Record<string, readonly [UnitOption, ...UnitOption[]]>
> = {
  m: [
    { unit: "nm", toSiFactor: 1e-9 },
    { unit: "\u00b5m", toSiFactor: 1e-6 },
    { unit: "mm", toSiFactor: 1e-3 },
    { unit: "m", toSiFactor: 1 },
  ],
  "A/m": [
    { unit: "kA/m", toSiFactor: 1e3 },
    { unit: "MA/m", toSiFactor: 1e6 },
    { unit: "A/m", toSiFactor: 1 },
  ],
  "J/m": [
    { unit: "pJ/m", toSiFactor: 1e-12 },
    { unit: "fJ/m", toSiFactor: 1e-15 },
    { unit: "J/m", toSiFactor: 1 },
  ],
  "J/m^3": [
    { unit: "kJ/m\u00b3", toSiFactor: 1e3 },
    { unit: "MJ/m\u00b3", toSiFactor: 1e6 },
    { unit: "J/m\u00b3", toSiFactor: 1 },
  ],
  "J/m^2": [
    { unit: "mJ/m\u00b2", toSiFactor: 1e-3 },
    { unit: "\u00b5J/m\u00b2", toSiFactor: 1e-6 },
    { unit: "J/m\u00b2", toSiFactor: 1 },
  ],
  T: [
    { unit: "mT", toSiFactor: 1e-3 },
    { unit: "\u00b5T", toSiFactor: 1e-6 },
    { unit: "T", toSiFactor: 1 },
  ],
  s: [
    { unit: "ns", toSiFactor: 1e-9 },
    { unit: "ps", toSiFactor: 1e-12 },
    { unit: "fs", toSiFactor: 1e-15 },
    { unit: "\u00b5s", toSiFactor: 1e-6 },
    { unit: "s", toSiFactor: 1 },
  ],
  Hz: [
    { unit: "GHz", toSiFactor: 1e9 },
    { unit: "MHz", toSiFactor: 1e6 },
    { unit: "kHz", toSiFactor: 1e3 },
    { unit: "Hz", toSiFactor: 1 },
  ],
  Pa: [
    { unit: "GPa", toSiFactor: 1e9 },
    { unit: "MPa", toSiFactor: 1e6 },
    { unit: "kPa", toSiFactor: 1e3 },
    { unit: "Pa", toSiFactor: 1 },
  ],
  "kg/m^3": [
    { unit: "kg/m\u00b3", toSiFactor: 1 },
    { unit: "g/cm\u00b3", toSiFactor: 1e3 },
  ],
  "S/m": [
    { unit: "MS/m", toSiFactor: 1e6 },
    { unit: "kS/m", toSiFactor: 1e3 },
    { unit: "S/m", toSiFactor: 1 },
  ],
  "Ohm*m": [
    { unit: "\u00b5\u03a9\u00b7m", toSiFactor: 1e-6 },
    { unit: "n\u03a9\u00b7m", toSiFactor: 1e-9 },
    { unit: "\u03a9\u00b7m", toSiFactor: 1 },
  ],
  "rad/m": [
    { unit: "rad/\u00b5m", toSiFactor: 1e6 },
    { unit: "rad/nm", toSiFactor: 1e9 },
    { unit: "rad/m", toSiFactor: 1 },
  ],
  "rad/s": [
    { unit: "Grad/s", toSiFactor: 1e9 },
    { unit: "Mrad/s", toSiFactor: 1e6 },
    { unit: "rad/s", toSiFactor: 1 },
  ],
  K: [{ unit: "K", toSiFactor: 1 }],
  "A/m^2": [
    { unit: "GA/m\u00b2", toSiFactor: 1e9 },
    { unit: "MA/m\u00b2", toSiFactor: 1e6 },
    { unit: "A/m\u00b2", toSiFactor: 1 },
  ],
  A: [
    { unit: "mA", toSiFactor: 1e-3 },
    { unit: "\u00b5A", toSiFactor: 1e-6 },
    { unit: "A", toSiFactor: 1 },
  ],
  V: [
    { unit: "mV", toSiFactor: 1e-3 },
    { unit: "\u00b5V", toSiFactor: 1e-6 },
    { unit: "V", toSiFactor: 1 },
  ],
  deg: [
    { unit: "deg", toSiFactor: 1 },
    { unit: "rad", toSiFactor: 180 / Math.PI },
  ],
  rad: [
    { unit: "rad", toSiFactor: 1 },
    { unit: "deg", toSiFactor: Math.PI / 180 },
  ],
  "m/s": [
    { unit: "m/s", toSiFactor: 1 },
    { unit: "km/s", toSiFactor: 1e3 },
  ],
  "1/s": [
    { unit: "1/s", toSiFactor: 1 },
    { unit: "1/ns", toSiFactor: 1e9 },
  ],
  "W/(m*K)": [{ unit: "W/(m\u00b7K)", toSiFactor: 1 }],
  J: [
    { unit: "aJ", toSiFactor: 1e-18 },
    { unit: "fJ", toSiFactor: 1e-15 },
    { unit: "pJ", toSiFactor: 1e-12 },
    { unit: "J", toSiFactor: 1 },
  ],
};

export interface ResolvedScriptCommandSpec {
  readonly spec: CommandSpec;
  readonly isAttribute: boolean;
}

export interface EnumChoiceOption {
  readonly value: string;
  readonly label: string;
}

const MATERIAL_ATTRIBUTE_NAMES = new Set([
  "Ms",
  "Aex",
  "alpha",
  "Ku1",
  "Ku2",
  "Kc1",
  "Kc2",
  "Kc3",
  "anisU",
  "anisC1",
  "anisC2",
  "Dind",
  "Dbulk",
  "dind",
  "dbulk",
  "dmi_interface_normal",
  "material",
  "elasticity",
  "magnetoelastic",
  "temperature",
  "gamma",
  "lande_g",
]);

const MATERIAL_COMMAND_NAMES = new Set([
  "Material",
  "Ferromagnet",
  "ElasticMaterial",
  "MagnetoelasticMaterial",
  "NonMagneticSolid",
  "ChargeTransportMaterial",
  "SpinTransportMaterial",
]);

const BUILTIN_UNIT_FACTORS: Readonly<Record<string, number>> = {
  NM: 1e-9,
  nm: 1e-9,
  UM: 1e-6,
  um: 1e-6,
  MM: 1e-3,
  mm: 1e-3,
  NS: 1e-9,
  ns: 1e-9,
  PS: 1e-12,
  ps: 1e-12,
  FS: 1e-15,
  fs: 1e-15,
  US: 1e-6,
  us: 1e-6,
  MT: 1e-3,
  mT: 1e-3,
  UT: 1e-6,
  uT: 1e-6,
  GHZ: 1e9,
  GHz: 1e9,
  MHZ: 1e6,
  MHz: 1e6,
  KHZ: 1e3,
  kHz: 1e3,
  GPA: 1e9,
  GPa: 1e9,
  MPA: 1e6,
  MPa: 1e6,
  KA_M: 1e3,
  MA_M: 1e6,
  PJ_M: 1e-12,
};

export function mapScriptDomainToInspectorDomain(
  domain: string | null | undefined,
): InspectorDomain {
  const normalized = (domain ?? "").trim().toLowerCase();
  if (normalized.includes("material")) return "material";
  if (normalized.includes("geometry")) return "geometry";
  if (normalized.includes("mesh")) return "mesh";
  if (
    normalized.includes("visual") ||
    normalized.includes("output") ||
    normalized.includes("monitor")
  ) {
    return "visualization";
  }
  if (
    normalized.includes("study") ||
    normalized.includes("stage") ||
    normalized.includes("runtime") ||
    normalized.includes("solver")
  ) {
    return "study";
  }
  if (normalized.includes("def") || normalized.includes("const")) {
    return "definition";
  }
  return "physics";
}

export function isDirectlyEditable(editability: EditabilityClass): boolean {
  return (
    editability.kind === "literal" ||
    editability.kind === "unit_scaled_literal"
  );
}

export function describeProtectionReason(editability: EditabilityClass): string {
  switch (editability.kind) {
    case "single_const_ref":
      return `Bound to shared constant ${editability.symbol} (${editability.usage_count} usages). Choose whether to edit the constant definition or override locally.`;
    case "complex_expr":
      return "Protected computed Python expression (Option A). Edit directly in the script editor.";
    case "env_read":
      return "Protected environment-variable expression (Option A). Edit directly in the script editor.";
    case "dict_lookup":
      return "Protected dictionary lookup (Option A). Edit directly in the script editor.";
    case "loop_generated":
      return "Protected loop-generated statement (Option A). Edit directly in the script editor.";
    case "unpacked_kwargs":
      return "Protected **kwargs dictionary unpacking (Option A). Edit directly in the script editor.";
    case "branch_bound":
      return "Protected conditional branch expression (Option A). Edit directly in the script editor.";
    case "helper_indirected":
      return "Protected helper-function argument (Option A). Edit directly in the script editor.";
    case "unmapped":
      return "Protected unmapped expression (Option A). Edit directly in the script editor.";
    default:
      return "Directly editable literal.";
  }
}

export function lineNumberForByteOffset(
  source: string,
  byteStart: number,
): number {
  try {
    const utf16 = utf8ByteOffsetToUtf16Offset(source, Math.max(0, byteStart));
    return source.slice(0, utf16).split("\n").length;
  } catch {
    return 1;
  }
}

export function findQuantityEntry(
  schema: DslSchema | null | undefined,
  quantityId: string | null | undefined,
): QuantitySchemaEntry | undefined {
  if (!schema || !quantityId) return undefined;
  return schema.quantities.find((q) => q.id === quantityId);
}

export function resolveParamUnit(
  param: ParamSpec | undefined,
  schema: DslSchema | null | undefined,
): string | null {
  if (param?.unit) return param.unit;
  const qty = findQuantityEntry(schema, param?.quantity_id);
  return qty?.unit ?? null;
}

export function resolveParamSymbolInfo(
  param: ParamSpec | undefined,
  schema: DslSchema | null | undefined,
): SymbolInfo | undefined {
  if (!param) return undefined;
  const qty = findQuantityEntry(schema, param.quantity_id);
  const unit = param.unit ?? qty?.unit ?? "dimensionless";
  const definition = param.meaning || qty?.description || "";
  if (!definition && !qty) return undefined;
  const details = [definition, param.validation].filter(Boolean).join(" ");
  return {
    name: qty?.label ?? param.name,
    definition: details || `Parameter ${param.name}`,
    siUnit: unit || "dimensionless",
  };
}

export function resolveEnumOptions(
  param: ParamSpec | undefined,
  schema: DslSchema | null | undefined,
): readonly EnumChoiceOption[] {
  if (!param) return [];
  const enumSpec = param.choices_ref
    ? schema?.enums[param.choices_ref]
    : undefined;
  const rawValues =
    param.choices && param.choices.length > 0
      ? param.choices
      : (enumSpec?.values ?? []);
  return rawValues.map((val) => {
    const value = String(val);
    const label = enumSpec?.labels?.[value] ?? value;
    return { value, label };
  });
}

function parseSingleScalarToken(
  token: string,
  editability?: EditabilityClass,
): number | null {
  const trimmed = token.trim();
  if (!trimmed) return null;
  const plain = Number(trimmed.replace(/_/g, ""));
  if (Number.isFinite(plain)) return plain;

  const multRight = /^([+-]?(?:\d+(?:_\d+)*(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)\s*\*\s*([A-Za-z_][\w.]*)$/.exec(
    trimmed,
  );
  if (multRight?.[1] && multRight[2]) {
    const base = Number(multRight[1].replace(/_/g, ""));
    const sym = multRight[2];
    const tail = sym.includes(".") ? sym.slice(sym.lastIndexOf(".") + 1) : sym;
    const scale =
      editability?.kind === "unit_scaled_literal" &&
      (editability.factor_symbol === sym || editability.factor_symbol === tail)
        ? editability.scale_si
        : BUILTIN_UNIT_FACTORS[tail];
    if (Number.isFinite(base) && scale !== undefined) return base * scale;
  }

  const multLeft = /^([A-Za-z_][\w.]*)\s*\*\s*([+-]?(?:\d+(?:_\d+)*(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)$/.exec(
    trimmed,
  );
  if (multLeft?.[1] && multLeft[2]) {
    const sym = multLeft[1];
    const base = Number(multLeft[2].replace(/_/g, ""));
    const tail = sym.includes(".") ? sym.slice(sym.lastIndexOf(".") + 1) : sym;
    const scale =
      editability?.kind === "unit_scaled_literal" &&
      (editability.factor_symbol === sym || editability.factor_symbol === tail)
        ? editability.scale_si
        : BUILTIN_UNIT_FACTORS[tail];
    if (Number.isFinite(base) && scale !== undefined) return base * scale;
  }

  return null;
}

export function parseNumericLiteral(
  valueText: string,
  editability: EditabilityClass,
  evaluatedValue?: unknown,
): number | null {
  if (typeof evaluatedValue === "number" && Number.isFinite(evaluatedValue)) {
    return evaluatedValue;
  }
  const trimmed = valueText.trim();
  if (editability.kind === "unit_scaled_literal") {
    const numMatch = /([+-]?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/.exec(trimmed);
    if (numMatch?.[1]) {
      const base = Number.parseFloat(numMatch[1]);
      if (Number.isFinite(base)) return base * editability.scale_si;
    }
  }
  return parseSingleScalarToken(trimmed, editability);
}

function splitPythonSequenceItems(valueText: string): string[] | null {
  const trimmed = valueText.trim();
  if (
    !(
      (trimmed.startsWith("(") && trimmed.endsWith(")")) ||
      (trimmed.startsWith("[") && trimmed.endsWith("]"))
    )
  ) {
    return null;
  }
  const inner = trimmed.slice(1, -1).trim();
  if (inner.length === 0) return [];
  const items: string[] = [];
  let quote: string | null = null;
  let depth = 0;
  let start = 0;
  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i]!;
    if (quote) {
      if (ch === "\\" && i + 1 < inner.length) {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
    } else if (ch === "(" || ch === "[" || ch === "{") {
      depth += 1;
    } else if (ch === ")" || ch === "]" || ch === "}") {
      depth = Math.max(0, depth - 1);
    } else if (ch === "," && depth === 0) {
      const part = inner.slice(start, i).trim();
      if (part.length > 0) items.push(part);
      start = i + 1;
    }
  }
  const tail = inner.slice(start).trim();
  if (tail.length > 0) items.push(tail);
  return items;
}

export function parseVec3Literal(
  arg: ParsedCallArg,
): readonly [number, number, number] | null {
  if (
    Array.isArray(arg.evaluated_value) &&
    arg.evaluated_value.length === 3 &&
    arg.evaluated_value.every((v) => typeof v === "number" && Number.isFinite(v))
  ) {
    return [
      arg.evaluated_value[0] as number,
      arg.evaluated_value[1] as number,
      arg.evaluated_value[2] as number,
    ];
  }
  const parts = splitPythonSequenceItems(arg.value_text);
  if (!parts || parts.length !== 3) return null;
  const nums = parts.map((p) => parseSingleScalarToken(p, arg.editability));
  if (nums.some((n) => n === null)) return null;
  return [nums[0]!, nums[1]!, nums[2]!];
}

export function parseVec2Literal(
  arg: ParsedCallArg,
): readonly [number, number] | null {
  if (
    Array.isArray(arg.evaluated_value) &&
    arg.evaluated_value.length === 2 &&
    arg.evaluated_value.every((v) => typeof v === "number" && Number.isFinite(v))
  ) {
    return [arg.evaluated_value[0] as number, arg.evaluated_value[1] as number];
  }
  const parts = splitPythonSequenceItems(arg.value_text);
  if (!parts || parts.length !== 2) return null;
  const nums = parts.map((p) => parseSingleScalarToken(p, arg.editability));
  if (nums.some((n) => n === null)) return null;
  return [nums[0]!, nums[1]!];
}

export function parseStringListLiteral(arg: ParsedCallArg): string[] | null {
  if (
    Array.isArray(arg.evaluated_value) &&
    arg.evaluated_value.every((v) => typeof v === "string")
  ) {
    return [...(arg.evaluated_value as string[])];
  }
  const parts = splitPythonSequenceItems(arg.value_text);
  if (!parts) return null;
  const result: string[] = [];
  for (const part of parts) {
    if (
      (part.startsWith('"') && part.endsWith('"')) ||
      (part.startsWith("'") && part.endsWith("'"))
    ) {
      result.push(part.slice(1, -1));
    } else {
      return null;
    }
  }
  return result;
}

export function parseLiteralDraftValue(
  arg: ParsedCallArg,
  param?: ParamSpec,
): unknown {
  const control = param?.control?.trim().toLowerCase() ?? "";

  if (control === "vec3" || control === "vector3") {
    const vec3 = parseVec3Literal(arg);
    if (vec3) return vec3;
  }
  if (control === "vec2" || control === "vector2") {
    const vec2 = parseVec2Literal(arg);
    if (vec2) return vec2;
  }
  if (control === "string_list") {
    const list = parseStringListLiteral(arg);
    if (list) return list;
  }

  if (arg.evaluated_value !== undefined && arg.evaluated_value !== null) {
    if (Array.isArray(arg.evaluated_value)) {
      if (
        arg.evaluated_value.length === 3 &&
        arg.evaluated_value.every((v) => typeof v === "number" && Number.isFinite(v))
      ) {
        return [
          arg.evaluated_value[0] as number,
          arg.evaluated_value[1] as number,
          arg.evaluated_value[2] as number,
        ] as readonly [number, number, number];
      }
      if (arg.evaluated_value.every((v) => typeof v === "string")) {
        return [...(arg.evaluated_value as string[])];
      }
      return arg.value_text.trim() || `(${arg.evaluated_value.join(", ")})`;
    }
    return arg.evaluated_value;
  }
  const trimmed = arg.value_text.trim();
  if (trimmed === "True") return true;
  if (trimmed === "False") return false;
  if (
    (trimmed.startsWith('"') && trimmed.endsWith('"')) ||
    (trimmed.startsWith("'") && trimmed.endsWith("'"))
  ) {
    return trimmed.slice(1, -1);
  }
  const maybeVec3 = parseVec3Literal(arg);
  if (maybeVec3) return maybeVec3;
  const maybeStringList = parseStringListLiteral(arg);
  if (maybeStringList && (trimmed.startsWith("(") || trimmed.startsWith("["))) {
    return maybeStringList;
  }
  const num = parseNumericLiteral(trimmed, arg.editability, arg.evaluated_value);
  if (num !== null) return num;
  if (param?.control === "switch") return trimmed === "True";
  return arg.value_text;
}

export function syncStateTone(state: ScriptEditorState["syncState"]): {
  tone: InspectorTone;
  label: string;
} {
  switch (state) {
    case "IN_SYNC":
      return { tone: "ok", label: "In sync" };
    case "BUFFER_AHEAD":
      return { tone: "info", label: "Buffer ahead" };
    case "SCENE_AHEAD":
      return { tone: "info", label: "Scene ahead" };
    case "SCENE_AHEAD_UNPATCHED":
      return { tone: "warn", label: "Unpatched drift" };
    case "DIVERGED":
      return { tone: "err", label: "Diverged" };
  }
}

function attributeToSyntheticCommandSpec(attr: AttributeSpec): CommandSpec {
  return {
    id: attr.id,
    name: attr.name,
    owner: attr.owner,
    domain: attr.domain,
    summary: attr.summary,
    params: [
      {
        name: attr.name,
        kind: "attribute",
        annotation: attr.annotation,
        required: true,
        unit: attr.unit,
        quantity_id: attr.quantity_id,
        min: attr.min,
        max: attr.max,
        exclusive_min: attr.exclusive_min,
        control: attr.control,
        scene_field: attr.scene_field,
        meaning: attr.summary,
      },
    ],
  };
}

function resolveAttributeSpecFromSchema(
  schema: DslSchema,
  commandId: string | null | undefined,
  callee: string | null | undefined,
  attributeName: string | null | undefined,
): AttributeSpec | null {
  if (commandId && schema.attributes[commandId]) {
    return schema.attributes[commandId] ?? null;
  }
  if (callee && schema.attributes[callee]) {
    return schema.attributes[callee] ?? null;
  }
  const attrName =
    attributeName ??
    (callee && callee.includes(".")
      ? callee.slice(callee.lastIndexOf(".") + 1)
      : null);
  if (!attrName) return null;

  for (const owner of [
    "MagnetHandle",
    "SolidHandle",
    "ObjectRegion",
    "ObjectRegionMaterialProxy",
  ]) {
    const key = `${owner}.${attrName}`;
    if (schema.attributes[key]) {
      return schema.attributes[key] ?? null;
    }
  }
  for (const attr of Object.values(schema.attributes)) {
    if (attr.name === attrName) {
      return attr;
    }
  }
  return null;
}

/**
 * Resolves either a `CommandSpec` or an `AttributeSpec` (adapted into a single-param
 * synthetic `CommandSpec`) from `dsl_schema.v1`.
 */
export function findCommandOrAttributeSpecForCursor(
  schema: DslSchema | null,
  commandId: string | null | undefined,
  callee: string | null | undefined,
  studyVar?: string | null,
  attributeName?: string | null,
): ResolvedScriptCommandSpec | null {
  if (!schema) return null;

  if (commandId && schema.commands[commandId]) {
    return { spec: schema.commands[commandId]!, isAttribute: false };
  }
  if (commandId && schema.attributes[commandId]) {
    return {
      spec: attributeToSyntheticCommandSpec(schema.attributes[commandId]!),
      isAttribute: true,
    };
  }
  if (attributeName) {
    const attr = resolveAttributeSpecFromSchema(
      schema,
      commandId,
      callee,
      attributeName,
    );
    if (attr) {
      return { spec: attributeToSyntheticCommandSpec(attr), isAttribute: true };
    }
  }
  if (!callee) return null;

  if (schema.commands[callee]) {
    return { spec: schema.commands[callee]!, isAttribute: false };
  }

  const trimmedStudyVar = studyVar?.trim();
  if (trimmedStudyVar && callee.startsWith(`${trimmedStudyVar}.`)) {
    const normalized = `study.${callee.slice(trimmedStudyVar.length + 1)}`;
    if (schema.commands[normalized]) {
      return { spec: schema.commands[normalized]!, isAttribute: false };
    }
  }

  const parts = callee.split(".");
  const trailing = parts[parts.length - 1] ?? callee;
  const suffix = parts.length >= 2 ? `.${parts.slice(1).join(".")}` : null;

  for (const spec of Object.values(schema.commands)) {
    if (spec.name === callee || spec.aliases?.includes(callee)) {
      return { spec, isAttribute: false };
    }
  }
  if (suffix) {
    for (const spec of Object.values(schema.commands)) {
      if (spec.id.endsWith(suffix)) {
        return { spec, isAttribute: false };
      }
    }
  }
  for (const spec of Object.values(schema.commands)) {
    if (spec.name === trailing || spec.aliases?.includes(trailing)) {
      return { spec, isAttribute: false };
    }
  }

  const fallbackAttr = resolveAttributeSpecFromSchema(
    schema,
    commandId,
    callee,
    attributeName,
  );
  if (fallbackAttr) {
    return {
      spec: attributeToSyntheticCommandSpec(fallbackAttr),
      isAttribute: true,
    };
  }
  return null;
}

/**
 * Resolves a `dsl_schema.v1` `CommandSpec` (or adapted `AttributeSpec`) from an
 * authoritative `command_id` or raw callee.
 */
export function findCommandSpecForCursor(
  schema: DslSchema | null,
  commandId: string | null | undefined,
  callee: string | null | undefined,
  studyVar?: string | null,
  attributeName?: string | null,
): CommandSpec | null {
  return (
    findCommandOrAttributeSpecForCursor(
      schema,
      commandId,
      callee,
      studyVar,
      attributeName,
    )?.spec ?? null
  );
}

export function findActiveCommand(
  state: ScriptEditorState,
  ref: ScriptCursorSelectionRef | null,
): ParsedCommand | null {
  const commands = state.analysis?.commands ?? [];
  if (commands.length === 0 || !ref) return null;
  const exact = commands.find(
    (cmd) => cmd.span.start === ref.byteStart && cmd.span.end === ref.byteEnd,
  );
  if (exact) return exact;
  return (
    commands.find((cmd) => cmd.start.line <= ref.line && cmd.end.line >= ref.line) ??
    null
  );
}

export function findNestedCommandInSpan(
  commands: readonly ParsedCommand[],
  valueSpan: ByteRange,
  parentSpan: ByteRange,
): ParsedCommand | null {
  const candidates = commands.filter(
    (cmd) =>
      cmd.span.start >= valueSpan.start &&
      cmd.span.end <= valueSpan.end &&
      !(cmd.span.start === parentSpan.start && cmd.span.end === parentSpan.end),
  );
  if (candidates.length === 0) return null;
  candidates.sort(
    (a, b) =>
      b.span.end - b.span.start - (a.span.end - a.span.start) ||
      a.span.start - b.span.start,
  );
  return candidates[0] ?? null;
}

export function findActiveConstant(
  state: ScriptEditorState,
  ref: ScriptCursorSelectionRef | null,
): ConstDefinition | null {
  const constants = state.analysis?.constants ?? [];
  if (ref?.constName) {
    const match = constants.find((c) => c.name === ref.constName);
    if (match) return match;
  }
  if (ref) {
    return constants.find((c) => c.line === ref.line) ?? null;
  }
  return null;
}

export function findActiveCell(
  state: ScriptEditorState,
  ref: ScriptCursorSelectionRef | null,
): CellSection | null {
  const cells = state.analysis?.cells ?? [];
  if (ref?.cellIndex !== null && ref?.cellIndex !== undefined) {
    const byIdx = cells.find((c) => c.index === ref.cellIndex);
    if (byIdx) return byIdx;
  }
  if (ref) {
    return (
      cells.find((c) => c.start_line <= ref.line && c.end_line >= ref.line) ?? null
    );
  }
  return null;
}

export function defaultSnippetForParam(
  param: ParamSpec,
  schema?: DslSchema | null,
): string {
  if (param.default_repr && param.default_repr !== "None") {
    return param.default_repr;
  }
  const control = param.control?.trim().toLowerCase() ?? "";
  if (control === "quantity_or_auto" || control === "number_or_auto") {
    return '"auto"';
  }
  const enumOpts = resolveEnumOptions(param, schema);
  if (control === "string_list") {
    if (enumOpts.length > 0) {
      return `("${enumOpts[0]!.value}",)`;
    }
    return '("m",)';
  }
  if (enumOpts.length > 0) {
    const first = enumOpts[0]!.value;
    return Number.isFinite(Number(first)) && first !== "" ? first : `"${first}"`;
  }
  if (control === "vec3" || control === "vector3") return "(0.0, 0.0, 0.0)";
  if (control === "vec2" || control === "vector2") return "(0.0, 0.0)";
  if (control === "switch" || param.annotation?.includes("bool")) return "True";
  if (control === "integer" || param.annotation === "int") return "1";
  if (
    control === "text" ||
    control === "file_path" ||
    param.annotation?.includes("str")
  ) {
    return '""';
  }
  if (param.annotation?.includes("tuple")) return "(0.0, 0.0, 0.0)";
  return "0.0";
}

export function isMaterialScriptContext(
  commandSpec: CommandSpec | null,
  attributeName: string | null | undefined,
  callee: string | null | undefined,
): boolean {
  if (commandSpec?.domain === "material") return true;
  if (attributeName && MATERIAL_ATTRIBUTE_NAMES.has(attributeName)) return true;
  if (callee) {
    const tail = callee.includes(".")
      ? callee.slice(callee.lastIndexOf(".") + 1)
      : callee;
    if (MATERIAL_ATTRIBUTE_NAMES.has(tail) || MATERIAL_COMMAND_NAMES.has(tail)) {
      return true;
    }
  }
  return false;
}

export interface MaterialScriptPatchResult {
  readonly edits: readonly TextEdit[];
  readonly appliedFields: readonly string[];
  readonly skippedProtected: readonly string[];
}

function lineIndentationAtByte(source: string, byteStart: number): string {
  try {
    const utf16 = utf8ByteOffsetToUtf16Offset(source, Math.max(0, byteStart));
    const lineStart = source.lastIndexOf("\n", Math.max(0, utf16 - 1)) + 1;
    const match = /^[ \t]*/.exec(source.slice(lineStart));
    return match?.[0] ?? "";
  } catch {
    return "";
  }
}

function lineEndByteOffset(source: string, byteEnd: number): number {
  try {
    const utf16 = utf8ByteOffsetToUtf16Offset(source, Math.max(0, byteEnd));
    const nextNl = source.indexOf("\n", utf16);
    const endUtf16 = nextNl < 0 ? source.length : nextNl;
    const cleanedEnd =
      endUtf16 > 0 && source[endUtf16 - 1] === "\r" ? endUtf16 - 1 : endUtf16;
    return utf16OffsetToUtf8ByteOffset(source, cleanedEnd);
  } catch {
    return byteEnd;
  }
}

/**
 * Builds atomic, Option-A-safe UTF-8 `TextEdit`s to apply a Material Library entry
 * either as concrete numeric parameters (`values`) or as a versioned library
 * reference (`fm.materials.<family>.<version>` / `fm.materials.builtins.<family>`).
 */
export function buildMaterialLibraryScriptPatch(input: {
  readonly source: string;
  readonly analysis: ScriptAnalysis | null;
  readonly activeCommand: ParsedCommand | null;
  readonly cursorRef: ScriptCursorSelectionRef | null;
  readonly item: ScriptMaterialCatalogItem;
  readonly mode: "values" | "library_ref";
}): MaterialScriptPatchResult {
  const { source, analysis, activeCommand, cursorRef, item, mode } = input;
  const eol = analysis?.style.line_ending === "crlf" ? "\r\n" : "\n";
  const fmAlias = analysis?.style.fm_alias || "fm";
  const handleVar = activeCommand?.handle_var ?? cursorRef?.handleVar ?? null;
  const attrName =
    activeCommand?.attribute_name ?? cursorRef?.attributeName ?? null;
  const span = activeCommand?.span ??
    (cursorRef ? { start: cursorRef.byteStart, end: cursorRef.byteEnd } : null);

  if (!span) {
    return { edits: [], appliedFields: [], skippedProtected: [] };
  }

  if (mode === "library_ref") {
    if (!item.pythonRef) {
      return { edits: [], appliedFields: [], skippedProtected: [] };
    }
    const refExpr = item.pythonRef.replace(/^fm\./, `${fmAlias}.`);
    if (attrName === "material" && activeCommand?.args?.[0]) {
      const arg = activeCommand.args[0];
      return {
        edits: [
          {
            byte_start: arg.value_span.start,
            byte_end: arg.value_span.end,
            replacement: refExpr,
          },
        ],
        appliedFields: ["material"],
        skippedProtected: [],
      };
    }
    if (handleVar && attrName) {
      const existingMatCmd = analysis?.commands.find(
        (cmd) =>
          cmd.handle_var === handleVar && cmd.attribute_name === "material",
      );
      if (existingMatCmd?.args?.[0]) {
        const arg = existingMatCmd.args[0];
        if (!isDirectlyEditable(arg.editability) && arg.editability.kind !== "complex_expr") {
          return { edits: [], appliedFields: [], skippedProtected: ["material"] };
        }
        return {
          edits: [
            {
              byte_start: arg.value_span.start,
              byte_end: arg.value_span.end,
              replacement: refExpr,
            },
          ],
          appliedFields: ["material"],
          skippedProtected: [],
        };
      }
      const indent = lineIndentationAtByte(source, span.start);
      const insertAt = lineEndByteOffset(source, span.end);
      return {
        edits: [
          {
            byte_start: insertAt,
            byte_end: insertAt,
            replacement: `${eol}${indent}${handleVar}.material = ${refExpr}`,
          },
        ],
        appliedFields: ["material"],
        skippedProtected: [],
      };
    }
    // Call site (e.g. `study.geometry(...)` or `fm.Ferromagnet(...)`)
    const existingMatArg = activeCommand?.args?.find((a) => a.name === "material");
    if (existingMatArg) {
      return {
        edits: [
          {
            byte_start: existingMatArg.value_span.start,
            byte_end: existingMatArg.value_span.end,
            replacement: refExpr,
          },
        ],
        appliedFields: ["material"],
        skippedProtected: [],
      };
    }
    const insertEdit = buildInsertKwargEdit(source, span, "material", refExpr);
    return insertEdit
      ? { edits: [insertEdit], appliedFields: ["material"], skippedProtected: [] }
      : { edits: [], appliedFields: [], skippedProtected: [] };
  }

  // `mode === "values"`: extract canonical numeric material parameters
  const props = item.properties ?? {};
  const coreKeys = ["Ms", "Aex", "alpha"] as const;
  const optionalKeys = ["Dind", "Dbulk", "Ku1", "Ku2", "Kc1", "Kc2", "Kc3"] as const;
  const desiredValues = new Map<string, number>();

  for (const key of coreKeys) {
    const val = props[key];
    if (typeof val === "number" && Number.isFinite(val)) {
      desiredValues.set(key, val);
    }
  }
  for (const key of optionalKeys) {
    const val = props[key];
    if (typeof val === "number" && Number.isFinite(val) && Math.abs(val) > 0) {
      desiredValues.set(key, val);
    }
  }
  if (desiredValues.size === 0) {
    return { edits: [], appliedFields: [], skippedProtected: [] };
  }

  const edits: TextEdit[] = [];
  const appliedFields: string[] = [];
  const skippedProtected: string[] = [];

  if (handleVar && attrName) {
    const siblingByAttr = new Map<string, ParsedCommand>();
    let lastSiblingEnd = span.end;
    for (const cmd of analysis?.commands ?? []) {
      if (cmd.handle_var === handleVar && cmd.attribute_name) {
        siblingByAttr.set(cmd.attribute_name, cmd);
        if (MATERIAL_ATTRIBUTE_NAMES.has(cmd.attribute_name) && cmd.span.end > lastSiblingEnd) {
          lastSiblingEnd = cmd.span.end;
        }
      }
    }

    const linesToAppend: string[] = [];
    const indent = lineIndentationAtByte(source, span.start);

    for (const [key, numVal] of desiredValues.entries()) {
      const sibling = siblingByAttr.get(key);
      if (sibling?.args?.[0]) {
        const arg = sibling.args[0];
        if (!isDirectlyEditable(arg.editability)) {
          skippedProtected.push(key);
          continue;
        }
        const replacement = formatPythonValuePreservingStyle(
          arg.value_text,
          numVal,
          arg.editability,
        );
        if (replacement !== arg.value_text) {
          edits.push({
            byte_start: arg.value_span.start,
            byte_end: arg.value_span.end,
            replacement,
          });
        }
        appliedFields.push(key);
      } else {
        const formatted = formatPythonValuePreservingStyle(
          "",
          numVal,
          { kind: "literal" },
        );
        linesToAppend.push(`${indent}${handleVar}.${key} = ${formatted}`);
        appliedFields.push(key);
      }
    }

    if (linesToAppend.length > 0) {
      const insertAt = lineEndByteOffset(source, lastSiblingEnd);
      edits.push({
        byte_start: insertAt,
        byte_end: insertAt,
        replacement: `${eol}${linesToAppend.join(eol)}`,
      });
    }

    return { edits, appliedFields, skippedProtected };
  }

  // Call site (e.g. `fm.Material(Ms=..., Aex=...)`, `fm.Ferromagnet(...)`, `study.geometry(...)`)
  const argByName = new Map<string, ParsedCallArg>();
  for (const arg of activeCommand?.args ?? []) {
    if (arg.name) argByName.set(arg.name, arg);
  }
  const missingKwargs: string[] = [];
  for (const [key, numVal] of desiredValues.entries()) {
    const existing = argByName.get(key);
    if (existing) {
      if (!isDirectlyEditable(existing.editability)) {
        skippedProtected.push(key);
        continue;
      }
      const replacement = formatPythonValuePreservingStyle(
        existing.value_text,
        numVal,
        existing.editability,
      );
      if (replacement !== existing.value_text) {
        edits.push({
          byte_start: existing.value_span.start,
          byte_end: existing.value_span.end,
          replacement,
        });
      }
      appliedFields.push(key);
    } else {
      const formatted = formatPythonValuePreservingStyle("", numVal, {
        kind: "literal",
      });
      missingKwargs.push(`${key}=${formatted}`);
      appliedFields.push(key);
    }
  }
  if (missingKwargs.length > 0) {
    const firstParam = missingKwargs[0]!;
    const eqIdx = firstParam.indexOf("=");
    const combinedValue =
      missingKwargs.length === 1
        ? firstParam.slice(eqIdx + 1)
        : `${firstParam.slice(eqIdx + 1)}, ${missingKwargs.slice(1).join(", ")}`;
    const insertEdit = buildInsertKwargEdit(
      source,
      span,
      firstParam.slice(0, eqIdx),
      combinedValue,
    );
    if (insertEdit) {
      edits.push(insertEdit);
    }
  }
  return { edits, appliedFields, skippedProtected };
}

export function buildDomainSelectionForScriptContext(
  cursorRef: ScriptCursorSelectionRef | null,
  activeCommand: ParsedCommand | null,
  commandSpec: CommandSpec | null,
): { readonly label: string; readonly selection: Omit<Selection, "moduleSource"> } | null {
  const entityId = cursorRef?.entityId ?? activeCommand?.entity_id ?? null;
  const rawDomain = (
    cursorRef?.domain ??
    activeCommand?.domain ??
    commandSpec?.domain ??
    ""
  ).toLowerCase();
  const callee = (cursorRef?.callee ?? activeCommand?.callee ?? "").toLowerCase();

  if (entityId) {
    if (rawDomain.includes("material")) {
      return {
        label: `Open ${entityId} Material`,
        selection: buildObjectSelection(entityId, "object.material", entityId),
      };
    }
    if (rawDomain.includes("mesh")) {
      return {
        label: `Open ${entityId} Mesh`,
        selection: buildObjectSelection(entityId, "object.mesh", entityId),
      };
    }
    if (rawDomain.includes("physics")) {
      return {
        label: `Open ${entityId} Physics`,
        selection: buildObjectSelection(entityId, "object.physics", entityId),
      };
    }
    if (rawDomain.includes("geometry")) {
      return {
        label: `Open ${entityId} Geometry`,
        selection: buildObjectSelection(entityId, "object.geometry", entityId),
      };
    }
    return {
      label: `Open ${entityId}`,
      selection: buildObjectSelection(entityId, "object.root", entityId),
    };
  }

  if (callee.includes("airbox") || callee.includes("universe")) {
    return {
      label: "Open Airbox / Universe",
      selection: buildRootSelection("airbox.root", "model:airbox", "Airbox"),
    };
  }
  if (rawDomain.includes("mesh")) {
    return {
      label: "Open Mesh",
      selection: buildRootSelection("mesh.root", "model:mesh", "Mesh"),
    };
  }
  if (
    rawDomain.includes("study") ||
    rawDomain.includes("runtime") ||
    rawDomain.includes("solver")
  ) {
    return {
      label: "Open Study Execution",
      selection: buildRootSelection(
        "study.execution",
        "model:study:execution",
        "Execution",
      ),
    };
  }
  if (rawDomain.includes("stage")) {
    return {
      label: "Open Study Stages",
      selection: buildRootSelection(
        "study.stages",
        "model:study:stages",
        "Stages",
      ),
    };
  }

  return null;
}

export function resolveCursorRef(
  selection: Selection,
): ScriptCursorSelectionRef | null {
  return selection.ref?.type === "script-cursor" ? selection.ref : null;
}
