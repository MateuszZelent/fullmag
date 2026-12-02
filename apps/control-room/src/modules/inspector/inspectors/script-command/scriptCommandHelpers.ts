import type {
  ScriptCursorSelectionRef,
  Selection,
} from "@/kernel/selection/selectionTypes";
import {
  utf8ByteOffsetToUtf16Offset,
  type CellSection,
  type CommandSpec,
  type ConstDefinition,
  type DslSchema,
  type EditabilityClass,
  type ParamSpec,
  type ParsedCallArg,
  type ParsedCommand,
  type ScriptEditorState,
} from "@/modules/script-editor/public";

import type { InspectorDomain, InspectorTone, UnitOption } from "../../shared";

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
    { unit: "\u00b5s", toSiFactor: 1e-6 },
    { unit: "s", toSiFactor: 1 },
  ],
  Hz: [
    { unit: "GHz", toSiFactor: 1e9 },
    { unit: "MHz", toSiFactor: 1e6 },
    { unit: "Hz", toSiFactor: 1 },
  ],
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
  const plain = Number(trimmed.replace(/_/g, ""));
  return Number.isFinite(plain) ? plain : null;
}

export function parseLiteralDraftValue(
  arg: ParsedCallArg,
  param?: ParamSpec,
): unknown {
  if (arg.evaluated_value !== undefined && arg.evaluated_value !== null) {
    // Preserve tuple/list literal syntax (e.g. `(100e-9, 50e-9, 10e-9)`) for
    // expression text controls instead of flattening JS arrays into `1e-7,5e-8`.
    if (Array.isArray(arg.evaluated_value)) {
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

/**
 * Resolves a `dsl_schema.v1` `CommandSpec` from an authoritative `command_id`
 * or raw callee, normalizing receiver aliases (e.g. `s.stages.add_relax` with
 * `study_var === "s"` -> `study.stages.add_relax`) and falling back cleanly to
 * the trailing method name segment when pre-`/analyze` heuristics run.
 */
export function findCommandSpecForCursor(
  schema: DslSchema | null,
  commandId: string | null | undefined,
  callee: string | null | undefined,
  studyVar?: string | null,
): CommandSpec | null {
  if (!schema) return null;
  if (commandId && schema.commands[commandId]) {
    return schema.commands[commandId] ?? null;
  }
  if (!callee) return null;

  if (schema.commands[callee]) return schema.commands[callee] ?? null;

  const trimmedStudyVar = studyVar?.trim();
  if (trimmedStudyVar && callee.startsWith(`${trimmedStudyVar}.`)) {
    const normalized = `study.${callee.slice(trimmedStudyVar.length + 1)}`;
    if (schema.commands[normalized]) return schema.commands[normalized] ?? null;
  }

  const parts = callee.split(".");
  const trailing = parts[parts.length - 1] ?? callee;
  const suffix = parts.length >= 2 ? `.${parts.slice(1).join(".")}` : null;

  for (const spec of Object.values(schema.commands)) {
    if (spec.name === callee || spec.aliases?.includes(callee)) {
      return spec;
    }
  }
  if (suffix) {
    for (const spec of Object.values(schema.commands)) {
      if (spec.id.endsWith(suffix)) {
        return spec;
      }
    }
  }
  for (const spec of Object.values(schema.commands)) {
    if (spec.name === trailing || spec.aliases?.includes(trailing)) {
      return spec;
    }
  }
  return null;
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

export function defaultSnippetForParam(param: ParamSpec): string {
  if (param.default_repr && param.default_repr !== "None") {
    return param.default_repr;
  }
  if (param.choices && param.choices.length > 0) {
    const first = param.choices[0];
    return typeof first === "string" ? `"${first}"` : String(first);
  }
  if (param.annotation?.includes("bool")) return "True";
  if (param.annotation?.includes("str")) return '""';
  if (param.annotation?.includes("tuple")) return "(0.0, 0.0, 0.0)";
  return "0.0";
}

export function resolveCursorRef(
  selection: Selection,
): ScriptCursorSelectionRef | null {
  return selection.ref?.type === "script-cursor" ? selection.ref : null;
}
