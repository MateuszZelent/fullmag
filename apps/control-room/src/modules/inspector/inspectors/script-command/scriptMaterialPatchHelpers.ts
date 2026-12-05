import type {
  ScriptCursorSelectionRef,
  Selection,
} from "@/kernel/selection/selectionTypes";
import {
  buildInsertKwargEdit,
  formatPythonValuePreservingStyle,
  utf16OffsetToUtf8ByteOffset,
  utf8ByteOffsetToUtf16Offset,
  type CommandSpec,
  type EditabilityClass,
  type ParsedCallArg,
  type ParsedCommand,
  type ScriptAnalysis,
  type ScriptMaterialCatalogItem,
  type TextEdit,
} from "@/modules/script-editor/public";

import {
  buildObjectSelection,
  buildRootSelection,
} from "../../panels/model-roots/SpecInspectorHost";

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

function isDirectlyEditableArg(editability: EditabilityClass): boolean {
  return (
    editability.kind === "literal" ||
    editability.kind === "unit_scaled_literal"
  );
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
  const span =
    activeCommand?.span ??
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
        if (
          !isDirectlyEditableArg(arg.editability) &&
          arg.editability.kind !== "complex_expr"
        ) {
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
  const optionalKeys = [
    "Dind",
    "Dbulk",
    "Ku1",
    "Ku2",
    "Kc1",
    "Kc2",
    "Kc3",
  ] as const;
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
        if (
          MATERIAL_ATTRIBUTE_NAMES.has(cmd.attribute_name) &&
          cmd.span.end > lastSiblingEnd
        ) {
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
        if (!isDirectlyEditableArg(arg.editability)) {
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
        const formatted = formatPythonValuePreservingStyle("", numVal, {
          kind: "literal",
        });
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
      if (!isDirectlyEditableArg(existing.editability)) {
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
): {
  readonly label: string;
  readonly selection: Omit<Selection, "moduleSource">;
} | null {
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
