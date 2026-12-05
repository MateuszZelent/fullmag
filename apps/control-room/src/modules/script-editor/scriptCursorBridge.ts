import type {
  ScriptCursorSelectionKind,
  ScriptCursorSelectionRef,
  Selection,
} from "@/kernel/selection/selectionTypes";

import {
  utf16OffsetToUtf8ByteOffset,
  utf8ByteLength,
  utf8ByteOffsetToUtf16Offset,
  type ByteRange,
  type DetectedStyle,
  type EditabilityClass,
  type ParamSpec,
  type ScriptEditorState,
  type TextEdit,
} from "./scriptEditorStore";

export type ScriptQuickInsertKind =
  | "geometry"
  | "material"
  | "relax_stage"
  | "field"
  | "cell";

function formatCleanNumeric(value: number, preferScientific: boolean): string {
  if (!Number.isFinite(value)) return "0";
  if (Object.is(value, -0)) return "0";
  if (preferScientific && value !== 0) {
    const exp = value.toExponential(6).replace(/\.?0+e/, "e").replace("e+", "e");
    return exp;
  }
  const rounded = Number(value.toPrecision(10));
  return String(rounded);
}

const SEQUENCE_CONTROL_KINDS = new Set([
  "tuple",
  "vector",
  "vector2",
  "vector3",
  "vec2",
  "vec3",
  "sequence",
  "list",
  "string_list",
]);

const NUMERIC_TOKEN_RE = /^[+-]?(?:\d+(?:_\d+)*(?:\.\d*(?:_\d+)*)?|\.\d+(?:_\d+)*)(?:[eE][+-]?\d+(?:_\d+)*)?$/;
const UNIT_SCALED_TOKEN_RE =
  /^(?:[+-]?(?:\d+(?:_\d+)*(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?\s*\*\s*[A-Za-z_][\w.]*|[A-Za-z_][\w.]*\s*\*\s*[+-]?(?:\d+(?:_\d+)*(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)$/;
const QUOTED_STRING_TOKEN_RE = /^(?:"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')$/;

function quotePythonString(value: string, quote: "'" | '"'): string {
  const escaped = value
    .replace(/\\/g, "\\\\")
    .replace(new RegExp(quote, "g"), `\\${quote}`);
  return `${quote}${escaped}${quote}`;
}

function splitTopLevelCsv(inner: string): string[] {
  const parts: string[] = [];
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
      parts.push(inner.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(inner.slice(start));
  return parts;
}

function isSequenceOrTupleField(
  currentValueText: string,
  paramSpec?: Pick<ParamSpec, "annotation" | "control" | "default" | "default_repr">,
): boolean {
  const trimmed = currentValueText.trim();
  if (
    (trimmed.startsWith("(") && trimmed.endsWith(")")) ||
    (trimmed.startsWith("[") && trimmed.endsWith("]"))
  ) {
    return true;
  }
  const control = paramSpec?.control?.trim().toLowerCase() ?? "";
  if (SEQUENCE_CONTROL_KINDS.has(control)) {
    return true;
  }
  const annotation = paramSpec?.annotation?.toLowerCase() ?? "";
  if (
    /\b(?:tuple|sequence|list|vec2|vec3|vector)\b/.test(annotation)
  ) {
    return true;
  }
  if (Array.isArray(paramSpec?.default)) {
    return true;
  }
  const defaultRepr = paramSpec?.default_repr?.trim() ?? "";
  if (
    (defaultRepr.startsWith("(") && defaultRepr.endsWith(")")) ||
    (defaultRepr.startsWith("[") && defaultRepr.endsWith("]"))
  ) {
    return true;
  }
  return false;
}

function formatTupleOrSequenceString(
  currentValueText: string,
  rawInput: string,
): string | null {
  const currentTrimmed = currentValueText.trim();
  const useBrackets = currentTrimmed.startsWith("[");

  const trimmed = rawInput.trim();
  if (!trimmed) return null;

  let inner = trimmed;
  let hadExplicitParens = false;
  if (
    (trimmed.startsWith("(") && trimmed.endsWith(")")) ||
    (trimmed.startsWith("[") && trimmed.endsWith("]"))
  ) {
    inner = trimmed.slice(1, -1).trim();
    hadExplicitParens = true;
  }

  if (inner.length === 0) {
    return hadExplicitParens ? (useBrackets ? "[]" : "()") : null;
  }

  const rawParts = splitTopLevelCsv(inner);
  // Allow optional trailing comma (e.g. `(10e-9,)` or `(1, 2, 3,)`).
  const trailingComma = rawParts.length > 1 && rawParts[rawParts.length - 1]?.trim() === "";
  const parts = (trailingComma ? rawParts.slice(0, -1) : rawParts).map((p) => p.trim());
  if (parts.length === 0 || parts.some((p) => p.length === 0)) {
    return null;
  }
  if (!hadExplicitParens && parts.length === 1 && !trailingComma) {
    return null;
  }

  const formattedItems: string[] = [];
  for (const part of parts) {
    if (NUMERIC_TOKEN_RE.test(part)) {
      const parsed = Number(part.replace(/_/g, ""));
      if (!Number.isFinite(parsed)) return null;
      // Preserve the author's exact numeric literal spelling (e.g. `200e-9`, `100_000`).
      formattedItems.push(part);
      continue;
    }
    if (UNIT_SCALED_TOKEN_RE.test(part)) {
      formattedItems.push(part);
      continue;
    }
    if (QUOTED_STRING_TOKEN_RE.test(part)) {
      formattedItems.push(part);
      continue;
    }
    if (part === "True" || part === "False" || part === "None") {
      formattedItems.push(part);
      continue;
    }
    return null;
  }

  const body =
    formattedItems.length === 1 && !useBrackets
      ? `${formattedItems[0]},`
      : formattedItems.join(", ");
  return useBrackets ? `[${body}]` : `(${body})`;
}

/**
 * Formats an edited Inspector value while preserving the script author's
 * literal / unit-scaled notation (e.g. `20 * NM` -> `25 * NM`, `800e3` -> `900e3`)
 * and keeping tuple/vector/sequence literals as Python tuples/lists (never
 * quoting them into strings).
 */
export function formatPythonValuePreservingStyle(
  currentValueText: string,
  nextValue: unknown,
  editability: EditabilityClass,
  paramSpec?: Pick<ParamSpec, "annotation" | "control" | "default" | "default_repr">,
): string {
  const trimmed = currentValueText.trim();
  const isSequence = isSequenceOrTupleField(currentValueText, paramSpec);

  if (typeof nextValue === "boolean") {
    return nextValue ? "True" : "False";
  }

  if (Array.isArray(nextValue)) {
    const useBrackets = trimmed.startsWith("[");
    const quote: "'" | '"' = trimmed.includes("'") && !trimmed.includes('"') ? "'" : '"';
    const preferSci = /[eE][+-]?\d/.test(trimmed);
    const useUnitFactor =
      editability.kind === "unit_scaled_literal" &&
      editability.scale_si > 0 &&
      Number.isFinite(editability.scale_si);
    const items = nextValue.map((item) => {
      if (typeof item === "number") {
        if (useUnitFactor && editability.kind === "unit_scaled_literal") {
          const scaled = item / editability.scale_si;
          if (scaled === 0) return "0.0";
          const numText = formatCleanNumeric(scaled, false);
          return `${numText} * ${editability.factor_symbol}`;
        }
        const sci =
          preferSci ||
          (item !== 0 && (Math.abs(item) >= 1e5 || Math.abs(item) < 1e-3));
        return formatCleanNumeric(item, sci);
      }
      if (typeof item === "boolean") {
        return item ? "True" : "False";
      }
      if (typeof item === "string") {
        return quotePythonString(item, quote);
      }
      return String(item);
    });
    if (items.length === 0) {
      return useBrackets ? "[]" : "()";
    }
    const inner =
      items.length === 1 && !useBrackets ? `${items[0]},` : items.join(", ");
    return useBrackets ? `[${inner}]` : `(${inner})`;
  }

  if (typeof nextValue === "string") {
    const control = paramSpec?.control?.trim().toLowerCase() ?? "";
    if (
      (control === "quantity_or_auto" || control === "number_or_auto") &&
      nextValue.trim() === "auto"
    ) {
      const quote: "'" | '"' = trimmed.startsWith("'") ? "'" : '"';
      return quotePythonString("auto", quote);
    }
    if (isSequence) {
      const formattedTuple = formatTupleOrSequenceString(
        currentValueText,
        nextValue,
      );
      return formattedTuple ?? currentValueText;
    }
    const quote: "'" | '"' = trimmed.startsWith("'") ? "'" : '"';
    return quotePythonString(nextValue, quote);
  }

  if (typeof nextValue === "number") {
    if (
      editability.kind === "unit_scaled_literal" &&
      editability.scale_si > 0 &&
      Number.isFinite(editability.scale_si)
    ) {
      const scaled = nextValue / editability.scale_si;
      const numText = formatCleanNumeric(scaled, false);
      const factorFirst = trimmed.startsWith(editability.factor_symbol);
      return factorFirst
        ? `${editability.factor_symbol} * ${numText}`
        : `${numText} * ${editability.factor_symbol}`;
    }

    const preferScientific =
      /[eE][+-]?\d/.test(trimmed) ||
      (nextValue !== 0 && (Math.abs(nextValue) >= 1e5 || Math.abs(nextValue) < 1e-3));
    return formatCleanNumeric(nextValue, preferScientific);
  }

  return String(nextValue);
}

/**
 * Builds a lossless UTF-8 `TextEdit` inserting an optional keyword argument
 * before the closing parenthesis of a bound DSL call.
 */
export function buildInsertKwargEdit(
  source: string,
  commandSpan: ByteRange,
  paramName: string,
  defaultValueRepr: string,
): TextEdit | null {
  try {
    const from = utf8ByteOffsetToUtf16Offset(source, commandSpan.start);
    const to = utf8ByteOffsetToUtf16Offset(source, commandSpan.end);
    const slice = source.slice(from, to);
    const openIdx = slice.indexOf("(");
    if (openIdx < 0) return null;
    const closeIdx = slice.lastIndexOf(")");
    const insertUtf16 = closeIdx > openIdx ? from + closeIdx : to;
    const inside =
      closeIdx > openIdx
        ? slice.slice(openIdx + 1, closeIdx)
        : slice.slice(openIdx + 1);
    const trimmedInside = inside.trim();
    const needsComma =
      trimmedInside.length > 0 && !trimmedInside.endsWith(",");
    const prefix = needsComma ? ", " : trimmedInside.length > 0 ? " " : "";
    const suffix = closeIdx > openIdx ? "" : ")";
    const replacement = `${prefix}${paramName}=${defaultValueRepr}${suffix}`;
    const bytePos = utf16OffsetToUtf8ByteOffset(source, insertUtf16);
    return {
      byte_start: bytePos,
      byte_end: bytePos,
      replacement,
    };
  } catch {
    return null;
  }
}

/**
 * Builds a lossless UTF-8 `TextEdit` removing a keyword argument (plus its
 * adjacent comma and separating whitespace) from a DSL call.
 */
export function buildRemoveKwargEdit(
  source: string,
  argSpan: ByteRange,
): TextEdit | null {
  try {
    let from = utf8ByteOffsetToUtf16Offset(source, argSpan.start);
    let to = utf8ByteOffsetToUtf16Offset(source, argSpan.end);

    // Prefer consuming a trailing comma + spaces; otherwise consume leading comma.
    let probeEnd = to;
    while (probeEnd < source.length && (source[probeEnd] === " " || source[probeEnd] === "\t")) {
      probeEnd += 1;
    }
    if (source[probeEnd] === ",") {
      to = probeEnd + 1;
      while (to < source.length && (source[to] === " " || source[to] === "\t")) {
        to += 1;
      }
    } else {
      let probeStart = from - 1;
      while (probeStart >= 0 && (source[probeStart] === " " || source[probeStart] === "\t")) {
        probeStart -= 1;
      }
      if (probeStart >= 0 && source[probeStart] === ",") {
        from = probeStart;
      }
    }

    return {
      byte_start: utf16OffsetToUtf8ByteOffset(source, from),
      byte_end: utf16OffsetToUtf8ByteOffset(source, to),
      replacement: "",
    };
  } catch {
    return null;
  }
}

/**
 * Generates a style-matched Python Quick-Insert `TextEdit` appended cleanly to
 * the script buffer (respecting detected `fm_alias`, `study_var`, quotes, and CRLF/LF).
 */
export function buildQuickInsertEdit(
  source: string,
  kind: ScriptQuickInsertKind,
  style?: DetectedStyle | null,
): TextEdit {
  const eol = style?.line_ending === "crlf" ? "\r\n" : "\n";
  const fm = style?.fm_alias || "fm";
  const studyVar = style?.study_var || "study";
  const q = style?.quote_style === "single" ? "'" : '"';

  let snippet: string;
  switch (kind) {
    case "geometry":
      snippet = `film = ${studyVar}.geometry(${fm}.Box(size=(100e-9, 100e-9, 10e-9)), name=${q}film${q})${eol}`;
      break;
    case "material":
      snippet = `film.Ms = 800e3${eol}film.Aex = 13e-12${eol}film.alpha = 0.01${eol}`;
      break;
    case "relax_stage":
      snippet = `${studyVar}.stages.add_relax(name=${q}relax${q}, tolT=1e-4)${eol}`;
      break;
    case "field":
      snippet = `${studyVar}.b_ext((0.0, 0.0, 10e-3))${eol}`;
      break;
    case "cell":
      snippet = `# %% Section${eol}`;
      break;
  }

  const needsLeadingEol =
    source.length > 0 && !source.endsWith("\n") && !source.endsWith("\r");
  const endByte = utf8ByteLength(source);
  return {
    byte_start: endByte,
    byte_end: endByte,
    replacement: `${needsLeadingEol ? eol : ""}${snippet}`,
  };
}

/**
 * Resolves the primary script byte span bound to a scene entity / handle ID
 * (used for passive Split-Screen reveal and Explorer `Go to Script`).
 */
export function resolveEntityScriptSpan(
  state: ScriptEditorState,
  entityId: string | null | undefined,
): ByteRange | null {
  if (!entityId) return null;

  const matchingBinding = state.bindings.find(
    (b) => b.entity_id === entityId,
  );
  if (matchingBinding) {
    return matchingBinding.span;
  }

  const matchingCommand = state.analysis?.commands.find(
    (cmd) => cmd.entity_id === entityId || cmd.handle_var === entityId,
  );
  if (matchingCommand) {
    return matchingCommand.span;
  }

  return null;
}

function lineColAtUtf16(
  text: string,
  utf16Pos: number,
): { readonly line: number; readonly column: number; readonly lineStart: number; readonly lineEnd: number; readonly lineText: string } {
  const clamped = Math.max(0, Math.min(utf16Pos, text.length));
  const before = text.slice(0, clamped);
  const lastNewline = before.lastIndexOf("\n");
  const lineStart = lastNewline + 1;
  const nextNewline = text.indexOf("\n", clamped);
  const lineEnd = nextNewline < 0 ? text.length : nextNewline;
  const rawLine = text.slice(lineStart, lineEnd);
  const lineText = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
  const line = before.split("\n").length;
  const column = clamped - lineStart + 1;
  return { line, column, lineStart, lineEnd, lineText };
}

function mapContextKindToSelectionKind(
  kind: "command" | "incomplete" | "constant" | "cell" | "document",
): ScriptCursorSelectionKind {
  return `script.${kind}`;
}

/**
 * Builds the canonical `ScriptCursorSelectionRef` selection for the Dynamic
 * Command Inspector from either authoritative CST `ScriptAnalysis` or a fast
 * non-executing local line classifier fallback.
 */
export function buildScriptCursorSelection(
  state: ScriptEditorState,
  cursorByteOffset: number,
): Omit<Selection, "moduleSource"> {
  const analysis = state.analysis;
  const freshAnalysis =
    analysis !== null &&
    (state.analyzedBufferRevision === null ||
      state.analyzedBufferRevision === state.bufferRevision);
  const ctx = freshAnalysis ? analysis.cursor_context : null;

  // Use authoritative CST cursor_context ONLY when its cursor_byte matches the
  // requested cursor position (eliminates the one-click-behind stale selection bug).
  if (ctx && ctx.cursor_byte === cursorByteOffset) {
    const kind = mapContextKindToSelectionKind(ctx.kind);
    const label =
      ctx.callee ??
      ctx.const_name ??
      ctx.cell_title ??
      (ctx.kind === "document" ? "Script Document" : "Script");
    const nodeId = `script:${ctx.kind}:${ctx.position.line}:${ctx.span.start}`;
    const ref: ScriptCursorSelectionRef = {
      type: "script-cursor",
      kind,
      nodeId,
      line: ctx.position.line,
      column: ctx.position.column,
      byteStart: ctx.span.start,
      byteEnd: ctx.span.end,
      callee: ctx.callee ?? null,
      commandId: ctx.command_id ?? null,
      domain: ctx.domain ?? null,
      entityId: ctx.entity_id ?? null,
      handleVar: ctx.handle_var ?? null,
      attributeName: ctx.attribute_name ?? null,
      constName: ctx.const_name ?? null,
      cellIndex: ctx.cell_index ?? null,
      cellTitle: ctx.cell_title ?? null,
    };
    return {
      kind,
      label,
      nodeId,
      objectId: ctx.entity_id ?? null,
      ref,
    };
  }

  // Instant CST span lookup on fresh analysis while `/analyze` for the new
  // cursor byte is in-flight: resolves commands, attributes, constants, and
  // cells immediately with zero one-click lag.
  if (freshAnalysis && analysis) {
    const containingCommands = analysis.commands.filter(
      (cmd) =>
        cursorByteOffset >= cmd.span.start && cursorByteOffset <= cmd.span.end,
    );
    if (containingCommands.length > 0) {
      containingCommands.sort(
        (a, b) =>
          a.span.end - a.span.start - (b.span.end - b.span.start) ||
          b.span.start - a.span.start,
      );
      const best = containingCommands[0]!;
      const kind: ScriptCursorSelectionKind = best.is_incomplete
        ? "script.incomplete"
        : "script.command";
      const nodeId = `script:${best.is_incomplete ? "incomplete" : "command"}:${best.start.line}:${best.span.start}`;
      return {
        kind,
        label: best.callee,
        nodeId,
        objectId: best.entity_id ?? null,
        ref: {
          type: "script-cursor",
          kind,
          nodeId,
          line: best.start.line,
          column: best.start.column,
          byteStart: best.span.start,
          byteEnd: best.span.end,
          callee: best.callee,
          commandId: best.command_id ?? null,
          domain: best.domain ?? null,
          entityId: best.entity_id ?? null,
          handleVar: best.handle_var ?? null,
          attributeName: best.attribute_name ?? null,
        },
      };
    }

    const matchingConst = analysis.constants.find(
      (c) =>
        cursorByteOffset >= c.def_span.start &&
        cursorByteOffset <= c.def_span.end,
    );
    if (matchingConst) {
      const nodeId = `script:constant:${matchingConst.line}:${matchingConst.def_span.start}`;
      return {
        kind: "script.constant",
        label: matchingConst.name,
        nodeId,
        objectId: null,
        ref: {
          type: "script-cursor",
          kind: "script.constant",
          nodeId,
          line: matchingConst.line,
          column: 1,
          byteStart: matchingConst.def_span.start,
          byteEnd: matchingConst.def_span.end,
          constName: matchingConst.name,
        },
      };
    }

    const matchingCell = analysis.cells.find(
      (cell) =>
        cursorByteOffset >= cell.header_span.start &&
        cursorByteOffset <= cell.header_span.end,
    );
    if (matchingCell) {
      const nodeId = `script:cell:${matchingCell.start_line}:${matchingCell.header_span.start}`;
      return {
        kind: "script.cell",
        label: matchingCell.title,
        nodeId,
        objectId: null,
        ref: {
          type: "script-cursor",
          kind: "script.cell",
          nodeId,
          line: matchingCell.start_line,
          column: 1,
          byteStart: matchingCell.header_span.start,
          byteEnd: matchingCell.header_span.end,
          cellIndex: matchingCell.index,
          cellTitle: matchingCell.title,
        },
      };
    }
  }

  // Lightweight local fallback when Rust `/analyze` has not run yet.
  const source = state.bufferSource;
  let utf16Pos = 0;
  try {
    utf16Pos = utf8ByteOffsetToUtf16Offset(source, Math.max(0, cursorByteOffset));
  } catch {
    utf16Pos = Math.min(source.length, Math.max(0, cursorByteOffset));
  }

  const { line, column, lineStart, lineEnd, lineText } = lineColAtUtf16(
    source,
    utf16Pos,
  );
  const spanStart = utf16OffsetToUtf8ByteOffset(source, lineStart);
  const spanEnd = utf16OffsetToUtf8ByteOffset(source, lineEnd);

  const cellMatch = /^\s*#\s*%%(?:\s+(.*))?$/.exec(lineText);
  if (cellMatch) {
    const cellTitle = cellMatch[1]?.trim() || "Section";
    const nodeId = `script:cell:${line}:${spanStart}`;
    return {
      kind: "script.cell",
      label: cellTitle,
      nodeId,
      objectId: null,
      ref: {
        type: "script-cursor",
        kind: "script.cell",
        nodeId,
        line,
        column,
        byteStart: spanStart,
        byteEnd: spanEnd,
        cellIndex: 0,
        cellTitle,
      },
    };
  }

  const constMatch = /^([A-Z][A-Z0-9_]*)\s*=\s*(.+)$/.exec(lineText.trim());
  if (constMatch?.[1]) {
    const constName = constMatch[1];
    const nodeId = `script:constant:${line}:${spanStart}`;
    return {
      kind: "script.constant",
      label: constName,
      nodeId,
      objectId: null,
      ref: {
        type: "script-cursor",
        kind: "script.constant",
        nodeId,
        line,
        column,
        byteStart: spanStart,
        byteEnd: spanEnd,
        constName,
      },
    };
  }

  const attrAssignMatch = /^\s*([A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*)\.([A-Za-z_]\w*)\s*=(?!=)/.exec(
    lineText,
  );
  if (attrAssignMatch?.[1] && attrAssignMatch[2]) {
    const handleVar = attrAssignMatch[1];
    const attributeName = attrAssignMatch[2];
    const callee = `${handleVar}.${attributeName}`;
    const nodeId = `script:command:${line}:${spanStart}`;
    return {
      kind: "script.command",
      label: callee,
      nodeId,
      objectId: null,
      ref: {
        type: "script-cursor",
        kind: "script.command",
        nodeId,
        line,
        column,
        byteStart: spanStart,
        byteEnd: spanEnd,
        callee,
        handleVar,
        attributeName,
      },
    };
  }

  const callMatch = /([A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*)\s*\(/.exec(lineText);
  if (callMatch?.[1]) {
    const openCount = (lineText.match(/\(/g) ?? []).length;
    const closeCount = (lineText.match(/\)/g) ?? []).length;
    const isIncomplete = openCount > closeCount;
    const kind: ScriptCursorSelectionKind = isIncomplete
      ? "script.incomplete"
      : "script.command";
    const nodeId = `script:${isIncomplete ? "incomplete" : "command"}:${line}:${spanStart}`;
    return {
      kind,
      label: callMatch[1],
      nodeId,
      objectId: null,
      ref: {
        type: "script-cursor",
        kind,
        nodeId,
        line,
        column,
        byteStart: spanStart,
        byteEnd: spanEnd,
        callee: callMatch[1],
      },
    };
  }

  const nodeId = `script:document:${line}:${spanStart}`;
  return {
    kind: "script.document",
    label: "Script Document",
    nodeId,
    objectId: null,
    ref: {
      type: "script-cursor",
      kind: "script.document",
      nodeId,
      line,
      column,
      byteStart: spanStart,
      byteEnd: spanEnd,
    },
  };
}
