"use client";

import { Text, type EditorState } from "@codemirror/state";
import { useCallback, useRef, useSyncExternalStore } from "react";

// ============================================================================
// Forward-compatible DTO contracts mirroring crates/fullmag-script-cst &
// crates/fullmag-api (ADR 0091 / OpenAPI v2).
// ============================================================================

export type ScriptSyncState =
  | "IN_SYNC"
  | "BUFFER_AHEAD"
  | "SCENE_AHEAD"
  | "SCENE_AHEAD_UNPATCHED"
  | "DIVERGED";

export type DiskWritePolicy =
  | "direct"
  | "explicit_save_only"
  | "export_copy_only"
  | "host_dialog_required";

export type ScriptOrigin = "user_file" | "generated" | "project" | "none";

export type ScriptDiffMode = "off" | "applied" | "disk";

export interface ByteRange {
  readonly start: number;
  readonly end: number;
}

export interface LineCol {
  readonly line: number;
  readonly column: number;
}

export interface TextEdit {
  readonly byte_start: number;
  readonly byte_end: number;
  readonly replacement: string;
}

export interface Utf16TextEdit {
  readonly from: number;
  readonly to: number;
  readonly insert: string;
}

export type EditabilityClass =
  | { readonly kind: "literal" }
  | {
      readonly kind: "unit_scaled_literal";
      readonly factor_symbol: string;
      readonly scale_si: number;
    }
  | {
      readonly kind: "single_const_ref";
      readonly symbol: string;
      readonly def_span: ByteRange;
      readonly usage_count: number;
    }
  | { readonly kind: "complex_expr" }
  | { readonly kind: "env_read" }
  | { readonly kind: "dict_lookup" }
  | { readonly kind: "loop_generated" }
  | { readonly kind: "unpacked_kwargs" }
  | { readonly kind: "branch_bound" }
  | { readonly kind: "helper_indirected" }
  | { readonly kind: "unmapped" };

export type CursorContextKind =
  | "command"
  | "incomplete"
  | "constant"
  | "cell"
  | "document";

export interface ParsedCallArg {
  readonly name?: string | null;
  readonly positional_index?: number | null;
  readonly span: ByteRange;
  readonly value_span: ByteRange;
  readonly value_text: string;
  readonly is_kwargs_splat: boolean;
  readonly editability: EditabilityClass;
  readonly evaluated_value?: unknown;
}

export interface CursorContext {
  readonly kind: CursorContextKind;
  readonly cursor_byte: number;
  readonly position: LineCol;
  readonly span: ByteRange;
  readonly callee?: string | null;
  readonly command_id?: string | null;
  readonly domain?: string | null;
  readonly entity_id?: string | null;
  readonly handle_var?: string | null;
  readonly attribute_name?: string | null;
  readonly active_param?: string | null;
  readonly parsed_args?: readonly ParsedCallArg[];
  readonly const_name?: string | null;
  readonly cell_index?: number | null;
  readonly cell_title?: string | null;
  readonly editability?: EditabilityClass | null;
}

export interface CellSection {
  readonly index: number;
  readonly title: string;
  readonly header_span: ByteRange;
  readonly body_span: ByteRange;
  readonly start_line: number;
  readonly end_line: number;
  readonly command_count: number;
}

export interface ConstDefinition {
  readonly name: string;
  readonly def_span: ByteRange;
  readonly name_span: ByteRange;
  readonly value_span: ByteRange;
  readonly line: number;
  readonly value_text: string;
  readonly numeric_value_si?: number | null;
  readonly value_editability: EditabilityClass;
  readonly usage_spans: readonly ByteRange[];
  readonly usage_count: number;
}

export type DiagnosticSeverity = "error" | "warning" | "info";

export interface ScriptDiagnostic {
  readonly severity: DiagnosticSeverity;
  readonly code: string;
  readonly message: string;
  readonly span: ByteRange;
  readonly start: LineCol;
  readonly end: LineCol;
}

export interface ParsedCommand {
  readonly callee: string;
  readonly command_id?: string | null;
  readonly domain?: string | null;
  readonly entity_id?: string | null;
  readonly handle_var?: string | null;
  readonly attribute_name?: string | null;
  readonly span: ByteRange;
  readonly start: LineCol;
  readonly end: LineCol;
  readonly func_end_line: number;
  readonly is_incomplete: boolean;
  readonly has_kwargs_splat: boolean;
  readonly args?: readonly ParsedCallArg[];
  readonly editability: EditabilityClass;
}

export interface ScriptEntityBinding {
  readonly scope: string;
  readonly entity_id?: string | null;
  readonly field_path: string;
  readonly span: ByteRange;
  readonly value_span: ByteRange;
  readonly editability: EditabilityClass;
  readonly evaluated_value?: unknown;
}

export type LineEnding = "lf" | "crlf";
export type QuoteStyle = "double" | "single";

export interface DetectedStyle {
  readonly line_ending: LineEnding;
  readonly quote_style: QuoteStyle;
  readonly indent_width: number;
  readonly uses_tabs: boolean;
  readonly trailing_comma: boolean;
  readonly fm_alias: string;
  readonly study_var?: string | null;
  readonly has_bom: boolean;
}

export type ScriptSurface = "study_builder" | "flat_module" | "def_build";

export interface ScriptAnalysis {
  readonly surface: ScriptSurface;
  readonly style: DetectedStyle;
  readonly cells: readonly CellSection[];
  readonly constants: readonly ConstDefinition[];
  readonly commands: readonly ParsedCommand[];
  readonly diagnostics: readonly ScriptDiagnostic[];
  readonly bindings: readonly ScriptEntityBinding[];
  readonly cursor_context: CursorContext;
  readonly has_syntax_errors: boolean;
  readonly line_count: number;
}

export interface UnpatchableItem {
  readonly op_index: number;
  readonly scope: string;
  readonly entity_id?: string | null;
  readonly field_path: string;
  readonly reason: string;
  readonly editability: EditabilityClass;
  readonly span?: ByteRange | null;
  readonly line?: number | null;
}

export interface QuantitySchemaEntry {
  readonly id: string;
  readonly label: string;
  readonly description: string;
  readonly shape: string;
  readonly unit: string;
  readonly location: string;
  readonly domain: string;
  readonly n_comp: number;
  readonly ui_exposed: boolean;
  readonly quick_access_label?: string | null;
  readonly scalar_metric_key?: string | null;
  readonly supports_history: boolean;
  readonly supports_export: boolean;
}

export interface ParamSpec {
  readonly name: string;
  readonly kind?: string;
  readonly annotation?: string | null;
  readonly required?: boolean;
  readonly default?: unknown;
  readonly default_repr?: string | null;
  readonly unit?: string | null;
  readonly quantity_id?: string | null;
  readonly min?: number | null;
  readonly max?: number | null;
  readonly exclusive_min?: boolean;
  readonly control?: string | null;
  readonly group?: string | null;
  readonly alias_of?: string | null;
  readonly choices?: readonly unknown[];
  readonly choices_ref?: string | null;
  readonly scene_field?: string | null;
  readonly problem_ir?: string | null;
  readonly meaning?: string | null;
  readonly validation?: string | null;
}

export interface CommandSpec {
  readonly id: string;
  readonly name: string;
  readonly owner?: string | null;
  readonly domain: string;
  readonly surface?: readonly string[];
  readonly summary: string;
  readonly aliases?: readonly string[];
  readonly params: readonly ParamSpec[];
  readonly param_groups?: readonly string[];
  readonly doc_path?: string | null;
}

export interface AttributeSpec {
  readonly id: string;
  readonly name: string;
  readonly owner: string;
  readonly domain: string;
  readonly annotation?: string | null;
  readonly unit?: string | null;
  readonly quantity_id?: string | null;
  readonly min?: number | null;
  readonly max?: number | null;
  readonly exclusive_min?: boolean;
  readonly control?: string | null;
  readonly scene_field?: string | null;
  readonly summary: string;
}

export interface ParamGroupSpec {
  readonly id: string;
  readonly command?: string | null;
  readonly label: string;
  readonly mode?: string;
  readonly params: readonly string[];
  readonly description?: string | null;
}

export interface EnumSpec {
  readonly id: string;
  readonly values: readonly unknown[];
  readonly labels?: Readonly<Record<string, string>>;
  readonly description?: string | null;
}

export interface DslSchema {
  readonly schema_version: string;
  readonly schema_sha256: string;
  readonly commands: Readonly<Record<string, CommandSpec>>;
  readonly attributes: Readonly<Record<string, AttributeSpec>>;
  readonly enums: Readonly<Record<string, EnumSpec>>;
  readonly param_groups: Readonly<Record<string, readonly ParamGroupSpec[]>>;
  readonly quantities: readonly QuantitySchemaEntry[];
}

export interface ScriptMaterialCatalogItem {
  readonly id: string;
  readonly name: string;
  readonly summary?: string | null;
  readonly kind: "builtin" | "custom" | "modified" | "published";
  readonly materialClass?: string | null;
  readonly family?: string | null;
  readonly version?: string | null;
  readonly pythonRef?: string | null;
  readonly properties: Readonly<Record<string, unknown>>;
}

// ============================================================================
// Exact UTF-16 <-> UTF-8 byte offset conversion & atomic TextEdit application
// (Integration Risk #4: BOM + CRLF + non-BMP emoji + sourceRevision guard)
// ============================================================================

export class ScriptEditRevisionMismatchError extends Error {
  readonly expectedSourceRevision: number;
  readonly currentSourceRevision: number;

  constructor(expectedSourceRevision: number, currentSourceRevision: number) {
    super(
      `Refusing to apply UTF-8 TextEdit batch: expected sourceRevision ${expectedSourceRevision}, current is ${currentSourceRevision}.`,
    );
    this.name = "ScriptEditRevisionMismatchError";
    this.expectedSourceRevision = expectedSourceRevision;
    this.currentSourceRevision = currentSourceRevision;
  }
}

function utf8BytesForCodePoint(codePoint: number): number {
  if (codePoint <= 0x7f) return 1;
  if (codePoint <= 0x7ff) return 2;
  if (codePoint <= 0xffff) return 3;
  return 4;
}

function isHighSurrogate(codeUnit: number): boolean {
  return codeUnit >= 0xd800 && codeUnit <= 0xdbff;
}

function isLowSurrogate(codeUnit: number): boolean {
  return codeUnit >= 0xdc00 && codeUnit <= 0xdfff;
}

/** Returns the exact UTF-8 byte length of a JavaScript UTF-16 string. */
export function utf8ByteLength(text: string): number {
  return utf16OffsetToUtf8ByteOffset(text, text.length);
}

/**
 * Converts a UTF-16 code-unit offset in `text` into the exact UTF-8 byte offset
 * expected by `crates/fullmag-script-cst` (`tree-sitter-python`).
 *
 * Rejects out-of-bounds offsets and offsets landing inside a surrogate pair.
 */
export function utf16OffsetToUtf8ByteOffset(
  text: string,
  utf16Offset: number,
): number {
  if (
    !Number.isInteger(utf16Offset) ||
    utf16Offset < 0 ||
    utf16Offset > text.length
  ) {
    throw new RangeError(
      `UTF-16 offset ${utf16Offset} is out of bounds for length ${text.length}.`,
    );
  }
  if (
    utf16Offset > 0 &&
    utf16Offset < text.length &&
    isHighSurrogate(text.charCodeAt(utf16Offset - 1)) &&
    isLowSurrogate(text.charCodeAt(utf16Offset))
  ) {
    throw new RangeError(
      `UTF-16 offset ${utf16Offset} splits a UTF-16 surrogate pair.`,
    );
  }

  let byteOffset = 0;
  let index = 0;
  while (index < utf16Offset) {
    const first = text.charCodeAt(index);
    if (
      isHighSurrogate(first) &&
      index + 1 < utf16Offset &&
      isLowSurrogate(text.charCodeAt(index + 1))
    ) {
      byteOffset += 4;
      index += 2;
    } else {
      byteOffset += utf8BytesForCodePoint(first);
      index += 1;
    }
  }
  return byteOffset;
}

/**
 * Converts a UTF-8 byte offset produced by `crates/fullmag-script-cst` into the
 * exact UTF-16 code-unit offset used by JavaScript strings and CodeMirror 6.
 *
 * Rejects out-of-bounds offsets and offsets landing inside a multi-byte UTF-8
 * sequence (including inside a UTF-8 BOM or 4-byte non-BMP emoji).
 */
export function utf8ByteOffsetToUtf16Offset(
  text: string,
  byteOffset: number,
): number {
  if (!Number.isInteger(byteOffset) || byteOffset < 0) {
    throw new RangeError(`UTF-8 byte offset ${byteOffset} must be a non-negative integer.`);
  }
  if (byteOffset === 0) return 0;

  let currentByte = 0;
  let utf16Index = 0;
  const length = text.length;

  while (utf16Index < length) {
    const first = text.charCodeAt(utf16Index);
    let charUtf16Len = 1;
    let charUtf8Len: number;
    if (
      isHighSurrogate(first) &&
      utf16Index + 1 < length &&
      isLowSurrogate(text.charCodeAt(utf16Index + 1))
    ) {
      charUtf16Len = 2;
      charUtf8Len = 4;
    } else {
      charUtf8Len = utf8BytesForCodePoint(first);
    }

    currentByte += charUtf8Len;
    utf16Index += charUtf16Len;

    if (currentByte === byteOffset) {
      return utf16Index;
    }
    if (currentByte > byteOffset) {
      throw new RangeError(
        `UTF-8 byte offset ${byteOffset} lands inside a multi-byte character at UTF-16 index ${utf16Index - charUtf16Len}.`,
      );
    }
  }

  throw new RangeError(
    `UTF-8 byte offset ${byteOffset} exceeds document UTF-8 byte length ${currentByte}.`,
  );
}

export function utf8ByteRangeToUtf16Range(
  text: string,
  range: ByteRange,
): { readonly from: number; readonly to: number } {
  if (range.start > range.end) {
    throw new RangeError(
      `Invalid ByteRange [${range.start}, ${range.end}): start exceeds end.`,
    );
  }
  return {
    from: utf8ByteOffsetToUtf16Offset(text, range.start),
    to: utf8ByteOffsetToUtf16Offset(text, range.end),
  };
}

export function utf16RangeToUtf8ByteRange(
  text: string,
  from: number,
  to: number,
): ByteRange {
  if (from > to) {
    throw new RangeError(`Invalid UTF-16 range [${from}, ${to}): from exceeds to.`);
  }
  return {
    start: utf16OffsetToUtf8ByteOffset(text, from),
    end: utf16OffsetToUtf8ByteOffset(text, to),
  };
}

export interface ApplyUtf8ByteTextEditsOptions {
  readonly expectedSourceRevision: number;
  readonly currentSourceRevision: number;
}

export interface ApplyUtf8ByteTextEditsResult {
  readonly text: string;
  readonly utf16Edits: readonly Utf16TextEdit[];
  readonly appliedByteEditCount: number;
}

interface NormalizedByteEdit {
  readonly byteStart: number;
  readonly byteEnd: number;
  readonly from: number;
  readonly to: number;
  readonly insert: string;
}

function byteEditsOverlap(a: NormalizedByteEdit, b: NormalizedByteEdit): boolean {
  const aEmpty = a.byteStart === a.byteEnd;
  const bEmpty = b.byteStart === b.byteEnd;
  if (aEmpty && bEmpty) {
    return a.byteStart === b.byteStart;
  }
  if (aEmpty) {
    return a.byteStart > b.byteStart && a.byteStart < b.byteEnd;
  }
  if (bEmpty) {
    return b.byteStart > a.byteStart && b.byteStart < a.byteEnd;
  }
  return a.byteStart < b.byteEnd && b.byteStart < a.byteEnd;
}

/**
 * Atomically converts and applies a batch of UTF-8 byte-offset `TextEdit`s from
 * Rust CST (`crates/fullmag-script-cst`) to a UTF-16 JS buffer, rejecting stale
 * `sourceRevision`s, mid-codepoint offsets, and overlapping spans.
 */
export function applyUtf8ByteTextEdits(
  text: string,
  edits: readonly TextEdit[],
  options: ApplyUtf8ByteTextEditsOptions,
): ApplyUtf8ByteTextEditsResult {
  if (options.expectedSourceRevision !== options.currentSourceRevision) {
    throw new ScriptEditRevisionMismatchError(
      options.expectedSourceRevision,
      options.currentSourceRevision,
    );
  }
  if (edits.length === 0) {
    return {
      text,
      utf16Edits: [],
      appliedByteEditCount: 0,
    };
  }

  const normalized: NormalizedByteEdit[] = edits.map((edit) => {
    if (edit.byte_start > edit.byte_end) {
      throw new RangeError(
        `Invalid TextEdit [${edit.byte_start}, ${edit.byte_end}): byte_start exceeds byte_end.`,
      );
    }
    const from = utf8ByteOffsetToUtf16Offset(text, edit.byte_start);
    const to = utf8ByteOffsetToUtf16Offset(text, edit.byte_end);
    return {
      byteStart: edit.byte_start,
      byteEnd: edit.byte_end,
      from,
      to,
      insert: edit.replacement,
    };
  });

  normalized.sort((a, b) => a.byteStart - b.byteStart || a.byteEnd - b.byteEnd);

  for (let i = 1; i < normalized.length; i += 1) {
    const prev = normalized[i - 1]!;
    const curr = normalized[i]!;
    if (byteEditsOverlap(prev, curr)) {
      throw new RangeError(
        `Overlapping UTF-8 TextEdit spans [${prev.byteStart}, ${prev.byteEnd}) and [${curr.byteStart}, ${curr.byteEnd}).`,
      );
    }
  }

  const chunks: string[] = [];
  let cursor = 0;
  for (const edit of normalized) {
    chunks.push(text.slice(cursor, edit.from));
    chunks.push(edit.insert);
    cursor = edit.to;
  }
  chunks.push(text.slice(cursor));

  return {
    text: chunks.join(""),
    utf16Edits: normalized.map(({ from, to, insert }) => ({ from, to, insert })),
    appliedByteEditCount: normalized.length,
  };
}

/**
 * Maps a UTF-16 offset in a raw LF or CRLF source string to its corresponding
 * internal CodeMirror 6 document position (CM6 stores `\n` internally even when
 * `EditorState.lineSeparator` is `"\r\n"`).
 */
export function rawUtf16OffsetToCm6Pos(
  rawSource: string,
  utf16Offset: number,
): number {
  const clamped = Math.max(0, Math.min(utf16Offset, rawSource.length));
  let crlfCount = 0;
  for (let i = 0; i < clamped; i += 1) {
    if (rawSource.charCodeAt(i) === 13 && rawSource.charCodeAt(i + 1) === 10) {
      crlfCount += 1;
    }
  }
  return clamped - crlfCount;
}

export function utf8ByteRangeToCm6Range(
  rawSource: string,
  range: ByteRange,
): { readonly from: number; readonly to: number } {
  const { from, to } = utf8ByteRangeToUtf16Range(rawSource, range);
  return {
    from: rawUtf16OffsetToCm6Pos(rawSource, from),
    to: rawUtf16OffsetToCm6Pos(rawSource, to),
  };
}

export interface Cm6TextEdit {
  readonly from: number;
  readonly to: number;
  readonly insert: Text;
}

export function rawUtf16EditsToCm6Edits(
  rawSource: string,
  edits: readonly Utf16TextEdit[],
): readonly Cm6TextEdit[] {
  return edits.map((edit) => ({
    from: rawUtf16OffsetToUtf8SafeCm6Pos(rawSource, edit.from),
    to: rawUtf16OffsetToUtf8SafeCm6Pos(rawSource, edit.to),
    insert: Text.of(edit.insert.split(/\r\n|\n/)),
  }));
}

function rawUtf16OffsetToUtf8SafeCm6Pos(
  rawSource: string,
  utf16Offset: number,
): number {
  return rawUtf16OffsetToCm6Pos(rawSource, utf16Offset);
}

/**
 * Inverse of `rawUtf16OffsetToCm6Pos`: maps an internal CodeMirror 6 document
 * position back to its exact UTF-16 offset in a raw LF or CRLF string.
 */
export function cm6PosToRawUtf16Offset(
  rawSource: string,
  cm6Pos: number,
): number {
  const target = Math.max(0, cm6Pos);
  let cm6Cursor = 0;
  let rawCursor = 0;
  while (rawCursor < rawSource.length && cm6Cursor < target) {
    if (
      rawSource.charCodeAt(rawCursor) === 13 &&
      rawSource.charCodeAt(rawCursor + 1) === 10
    ) {
      rawCursor += 2;
      cm6Cursor += 1;
    } else {
      rawCursor += 1;
      cm6Cursor += 1;
    }
  }
  return rawCursor;
}

export function cm6PosToUtf8ByteOffset(
  rawSource: string,
  cm6Pos: number,
): number {
  return utf16OffsetToUtf8ByteOffset(
    rawSource,
    cm6PosToRawUtf16Offset(rawSource, cm6Pos),
  );
}

// ============================================================================
// Sync-state derivation & R3 consent keying (ADR 0091)
// ============================================================================

export interface DeriveScriptSyncStateInput {
  readonly bufferSource: string;
  readonly appliedSource: string;
  readonly appliedSceneRevision: number | null;
  readonly rebasedSceneRevision?: number | null;
  readonly liveSceneRevision: number | null;
  readonly unpatchedSceneDrift: boolean;
}

export function deriveScriptSyncState(
  input: DeriveScriptSyncStateInput,
): ScriptSyncState {
  const bufferDirty = input.bufferSource !== input.appliedSource;
  const effectiveAppliedSceneRevision =
    bufferDirty &&
    input.rebasedSceneRevision !== undefined &&
    input.rebasedSceneRevision !== null
      ? input.appliedSceneRevision !== null
        ? Math.max(input.appliedSceneRevision, input.rebasedSceneRevision)
        : input.rebasedSceneRevision
      : input.appliedSceneRevision;
  const sceneAhead =
    effectiveAppliedSceneRevision !== null &&
    input.liveSceneRevision !== null &&
    input.liveSceneRevision > effectiveAppliedSceneRevision;

  if (bufferDirty && (sceneAhead || input.unpatchedSceneDrift)) {
    return "DIVERGED";
  }
  if (bufferDirty) {
    return "BUFFER_AHEAD";
  }
  if (input.unpatchedSceneDrift) {
    return "SCENE_AHEAD_UNPATCHED";
  }
  if (sceneAhead) {
    return "SCENE_AHEAD";
  }
  return "IN_SYNC";
}

export interface ScriptConsentTuple {
  readonly scriptBindingId: string;
  readonly bindingRevision: number;
  readonly scriptSha256: string;
}

/**
 * Canonical session-scoped R3 consent key pinned to server-owned binding
 * identity, binding revision, and content SHA-256 (ADR 0091).
 */
export function buildScriptConsentKey(tuple: ScriptConsentTuple): string {
  return `${tuple.scriptBindingId}::${tuple.bindingRevision}::${tuple.scriptSha256}`;
}

// ============================================================================
// Store state & mutation inputs
// ============================================================================

export interface ScriptSourceHydrationPayload {
  readonly sessionId?: string | null;
  readonly script_path: string;
  readonly source: string;
  readonly origin: ScriptOrigin;
  readonly managed_copy_path?: string | null;
  readonly canonical?: boolean;
  readonly script_revision: number;
  readonly scene_revision?: number | null;
  readonly live_scene_revision?: number | null;
  readonly script_binding_id: string;
  readonly binding_revision: number;
  readonly source_sha256: string;
  readonly disk_sha256?: string | null;
  readonly disk_write_policy: DiskWritePolicy;
  readonly unsaved_to_disk?: boolean;
  readonly disk_drift?: boolean;
  readonly bindings?: readonly ScriptEntityBinding[];
  readonly unpatched_scene_drift?: boolean;
  readonly disk_source?: string | null;
  /** When true, explicitly replaces dirty buffer edits and discards saved EditorState (e.g. Reload from Disk). */
  readonly forceReplaceBuffer?: boolean;
  /**
   * When true (e.g. after R2 Save & Bind rebinds the active script without executing Python),
   * preserves unapplied dirty buffer edits that were just saved to disk while still revoking
   * R3 execution consent for the new binding identity.
   */
  readonly preserveDirtyBufferAcrossRebind?: boolean;
}

export interface SurgicalPatchApplicationInput {
  readonly expectedBufferRevision: number;
  readonly edits: readonly TextEdit[];
  readonly newAppliedSourceSha256: string;
  readonly newSceneRevision: number;
  readonly newScriptRevision: number;
  readonly bindings?: readonly ScriptEntityBinding[];
  readonly unpatchedItems?: readonly UnpatchableItem[];
  readonly unsavedToDisk?: boolean;
  readonly flashRanges?: readonly ByteRange[];
}

export interface RebasedBufferPatchInput {
  readonly expectedBufferRevision: number;
  readonly edits: readonly TextEdit[];
  readonly rebasedSceneRevision: number;
  readonly newScriptRevision?: number;
  readonly flashRanges?: readonly ByteRange[];
}

export interface ScriptAppliedConfirmationInput {
  readonly source: string;
  readonly source_sha256: string;
  readonly script_revision: number;
  readonly scene_revision: number;
  readonly script_binding_id?: string;
  readonly binding_revision?: number;
  readonly bindings?: readonly ScriptEntityBinding[];
  readonly disk_sha256?: string | null;
  readonly unsaved_to_disk?: boolean;
  readonly bufferRevisionAtApply?: number;
}

export interface ScriptDiskConflictInput {
  readonly diskSha256: string | null;
  readonly diskSource?: string | null;
}

export type DiskConflictResolution =
  | {
      readonly action: "reload";
      readonly payload: ScriptSourceHydrationPayload;
    }
  | {
      readonly action: "reload_disk_into_buffer";
      readonly diskSource: string;
      readonly diskSha256?: string | null;
      readonly appliedPayload?: ScriptSourceHydrationPayload;
    }
  | {
      readonly action: "keep_buffer";
      readonly diskSha256?: string | null;
      readonly diskSource?: string | null;
    };

export interface ScriptNavigationRequest {
  readonly seq: number;
  readonly byteStart: number;
  readonly byteEnd?: number;
  readonly line?: number;
  /**
   * When true (Outline click, Go to Script, Constant usage jump), move cursor
   * and focus CodeMirror. When false (3D/Explorer passive reveal in Split-Screen),
   * scroll and highlight without focusing or overwriting SelectionController (Review Focus #1).
   */
  readonly focusEditor: boolean;
  readonly source: "outline" | "explorer" | "viewport-3d" | "inspector";
}

export interface ScriptFoldToggleRequest {
  readonly seq: number;
  readonly line: number;
}

export interface ScriptInspectorPatchTransaction {
  readonly seq: number;
  readonly utf16Edits: readonly Utf16TextEdit[];
  readonly coalesce: boolean;
  readonly coalesceKey: string | null;
  readonly timestampMs: number;
}

export interface ScriptInspectorPatchInput {
  readonly edits: readonly TextEdit[];
  readonly coalesceKey?: string;
  readonly timestampMs?: number;
  /** When true (e.g. Option-A Override locally), flips exact matched arg editability to `literal`. */
  readonly overrideArgEditability?: boolean;
  /**
   * Buffer revision the byte offsets in `edits` were derived against.
   * Rejects stale offsets with `ScriptEditRevisionMismatchError`.
   */
  readonly expectedBufferRevision?: number;
  /**
   * When true, requires `state.analyzedBufferRevision === state.bufferRevision`
   * so CST-derived byte spans from an earlier edit cannot corrupt a newer buffer.
   */
  readonly requireFreshAnalysis?: boolean;
}

export interface ScriptEditorState {
  readonly hydrated: boolean;
  readonly sessionId: string | null;
  readonly scriptPath: string;
  readonly origin: ScriptOrigin;
  readonly managedCopyPath: string | null;
  readonly canonical: boolean;

  /** Live editor buffer text (`S2`). */
  readonly bufferSource: string;
  /** Monotonic local edit revision of `bufferSource` (guards UTF-8 `TextEdit` application). */
  readonly bufferRevision: number;
  /** Last server-applied script text (`S2_applied`). */
  readonly appliedSource: string;
  readonly appliedSourceSha256: string;
  readonly scriptRevision: number;
  readonly appliedSceneRevision: number | null;
  /**
   * Highest scene revision already incorporated into dirty `bufferSource` via an
   * approved Disjoint-Span Rebase while `appliedSource` (`S2_applied`) remains at
   * `appliedSceneRevision`. Cleared whenever buffer/applied resynchronize or discard.
   */
  readonly rebasedSceneRevision: number | null;
  readonly liveSceneRevision: number | null;

  /** Server-owned R3 file binding identity and monotonic rebind revision. */
  readonly scriptBindingId: string;
  readonly bindingRevision: number;

  /** Disk backing state (`S1`). */
  readonly diskSha256: string | null;
  readonly diskSource: string | null;
  readonly diskWritePolicy: DiskWritePolicy;
  readonly unsavedToDisk: boolean;

  /** 4-state sync machine (`S2` vs `S3`). */
  readonly syncState: ScriptSyncState;
  readonly unpatchedSceneDrift: boolean;
  readonly unpatchedItems: readonly UnpatchableItem[];

  /** Orthogonal flags that never overwrite `syncState`. */
  readonly diskConflict: boolean;
  readonly runLocked: boolean;
  readonly runLockedReason: string | null;

  /** Session-scoped R3 execution consent memory keyed by `(binding_id, binding_rev, sha256)`. */
  readonly consentedBindings: ReadonlySet<string>;

  /** Latest static CST analysis, bindings, and `dsl_schema.v1`. */
  readonly bindings: readonly ScriptEntityBinding[];
  readonly analysis: ScriptAnalysis | null;
  /** Buffer revision that `analysis` byte spans were computed against (`null` when unanalyzed). */
  readonly analyzedBufferRevision: number | null;
  readonly dslSchema: DslSchema | null;
  readonly materialLibraryEntries: readonly ScriptMaterialCatalogItem[];
  readonly cursorByteOffset: number;

  /** Editor presentation preferences and transient flash/navigation markers. */
  readonly lineWrap: boolean;
  readonly diffMode: ScriptDiffMode;
  readonly flashRanges: readonly ByteRange[];
  readonly flashSequence: number;
  readonly passiveHighlightRange: ByteRange | null;
  readonly navigationRequest: ScriptNavigationRequest | null;
  readonly foldToggleRequest: ScriptFoldToggleRequest | null;
  readonly lastInspectorPatch: ScriptInspectorPatchTransaction | null;
  readonly pendingInspectorPatches: readonly ScriptInspectorPatchTransaction[];
  readonly hasSavedEditorState: boolean;
}

const EMPTY_STRING_SET: ReadonlySet<string> = Object.freeze(new Set<string>());
const EMPTY_BINDINGS: readonly ScriptEntityBinding[] = Object.freeze([]);
const EMPTY_UNPATCHED: readonly UnpatchableItem[] = Object.freeze([]);
const EMPTY_FLASH_RANGES: readonly ByteRange[] = Object.freeze([]);
const EMPTY_INSPECTOR_PATCHES: readonly ScriptInspectorPatchTransaction[] = Object.freeze([]);
const EMPTY_MATERIAL_LIBRARY: readonly ScriptMaterialCatalogItem[] = Object.freeze([]);

export const INITIAL_SCRIPT_EDITOR_STATE: ScriptEditorState = Object.freeze({
  hydrated: false,
  sessionId: null,
  scriptPath: "",
  origin: "none",
  managedCopyPath: null,
  canonical: false,
  bufferSource: "",
  bufferRevision: 0,
  appliedSource: "",
  appliedSourceSha256: "",
  scriptRevision: 0,
  appliedSceneRevision: null,
  rebasedSceneRevision: null,
  liveSceneRevision: null,
  scriptBindingId: "",
  bindingRevision: 0,
  diskSha256: null,
  diskSource: null,
  diskWritePolicy: "explicit_save_only",
  unsavedToDisk: false,
  syncState: "IN_SYNC",
  unpatchedSceneDrift: false,
  unpatchedItems: EMPTY_UNPATCHED,
  diskConflict: false,
  runLocked: false,
  runLockedReason: null,
  consentedBindings: EMPTY_STRING_SET,
  bindings: EMPTY_BINDINGS,
  analysis: null,
  analyzedBufferRevision: null,
  dslSchema: null,
  materialLibraryEntries: EMPTY_MATERIAL_LIBRARY,
  cursorByteOffset: 0,
  lineWrap: false,
  diffMode: "off",
  flashRanges: EMPTY_FLASH_RANGES,
  flashSequence: 0,
  passiveHighlightRange: null,
  navigationRequest: null,
  foldToggleRequest: null,
  lastInspectorPatch: null,
  pendingInspectorPatches: EMPTY_INSPECTOR_PATCHES,
  hasSavedEditorState: false,
});

type ScriptEditorListener = () => void;

function computePostEditFlashRanges(
  edits: readonly TextEdit[],
): readonly ByteRange[] {
  if (edits.length === 0) return EMPTY_FLASH_RANGES;
  const sorted = [...edits].sort(
    (a, b) => a.byte_start - b.byte_start || a.byte_end - b.byte_end,
  );
  const ranges: ByteRange[] = [];
  let byteDelta = 0;
  for (const edit of sorted) {
    const start = edit.byte_start + byteDelta;
    const replacementBytes = utf8ByteLength(edit.replacement);
    ranges.push({ start, end: start + replacementBytes });
    byteDelta += replacementBytes - (edit.byte_end - edit.byte_start);
  }
  return ranges;
}

function remapByteRangeForEdit(
  range: ByteRange,
  editStart: number,
  editEnd: number,
  repLen: number,
): ByteRange {
  const delta = repLen - (editEnd - editStart);
  if (range.start === editStart && range.end === editEnd) {
    return { start: range.start, end: range.start + repLen };
  }
  if (range.end <= editStart) {
    return range;
  }
  if (range.start >= editEnd) {
    return { start: range.start + delta, end: range.end + delta };
  }
  if (range.start <= editStart && range.end >= editEnd) {
    return { start: range.start, end: Math.max(range.start, range.end + delta) };
  }
  const nextStart = range.start < editStart ? range.start : editStart + repLen;
  const nextEnd = range.end <= editEnd ? editStart + repLen : range.end + delta;
  return { start: nextStart, end: Math.max(nextStart, nextEnd) };
}

function remapEditabilityForEdit(
  editability: EditabilityClass,
  editStart: number,
  editEnd: number,
  repLen: number,
): EditabilityClass {
  if (editability.kind === "single_const_ref") {
    return {
      ...editability,
      def_span: remapByteRangeForEdit(editability.def_span, editStart, editEnd, repLen),
    };
  }
  return editability;
}

function remapParsedArgForEdit(
  arg: ParsedCallArg,
  editStart: number,
  editEnd: number,
  repLen: number,
  replacement: string,
  overrideArgEditability = false,
): ParsedCallArg {
  const exactValueMatch =
    arg.value_span.start === editStart && arg.value_span.end === editEnd;
  return {
    ...arg,
    span: remapByteRangeForEdit(arg.span, editStart, editEnd, repLen),
    value_span: remapByteRangeForEdit(arg.value_span, editStart, editEnd, repLen),
    value_text: exactValueMatch ? replacement : arg.value_text,
    evaluated_value: exactValueMatch ? undefined : arg.evaluated_value,
    editability:
      exactValueMatch && overrideArgEditability
        ? { kind: "literal" }
        : remapEditabilityForEdit(arg.editability, editStart, editEnd, repLen),
  };
}

function remapBindingsForEdits(
  bindings: readonly ScriptEntityBinding[],
  edits: readonly TextEdit[],
): readonly ScriptEntityBinding[] {
  if (bindings.length === 0 || edits.length === 0) return bindings;
  const descending = [...edits].sort((a, b) => b.byte_start - a.byte_start);
  let next = bindings;
  for (const edit of descending) {
    const repLen = utf8ByteLength(edit.replacement);
    next = next.map((binding) => {
      const exactValueMatch =
        binding.value_span.start === edit.byte_start &&
        binding.value_span.end === edit.byte_end;
      return {
        ...binding,
        span: remapByteRangeForEdit(binding.span, edit.byte_start, edit.byte_end, repLen),
        value_span: remapByteRangeForEdit(
          binding.value_span,
          edit.byte_start,
          edit.byte_end,
          repLen,
        ),
        evaluated_value: exactValueMatch ? undefined : binding.evaluated_value,
        editability: remapEditabilityForEdit(
          binding.editability,
          edit.byte_start,
          edit.byte_end,
          repLen,
        ),
      };
    });
  }
  return next;
}

function remapAnalysisForEdits(
  analysis: ScriptAnalysis | null,
  edits: readonly TextEdit[],
  overrideArgEditability = false,
): ScriptAnalysis | null {
  if (!analysis || edits.length === 0) return analysis;
  const descending = [...edits].sort((a, b) => b.byte_start - a.byte_start);
  let next = analysis;
  for (const edit of descending) {
    const repLen = utf8ByteLength(edit.replacement);
    const { byte_start: editStart, byte_end: editEnd, replacement } = edit;
    next = {
      ...next,
      cells: next.cells.map((cell) => {
        const exactHeader =
          cell.header_span.start === editStart && cell.header_span.end === editEnd;
        return {
          ...cell,
          title: exactHeader
            ? replacement.replace(/^\s*#\s*%%/, "").trim()
            : cell.title,
          header_span: remapByteRangeForEdit(cell.header_span, editStart, editEnd, repLen),
          body_span: remapByteRangeForEdit(cell.body_span, editStart, editEnd, repLen),
        };
      }),
      constants: next.constants.map((c) => {
        const exactVal =
          c.value_span.start === editStart && c.value_span.end === editEnd;
        return {
          ...c,
          def_span: remapByteRangeForEdit(c.def_span, editStart, editEnd, repLen),
          name_span: remapByteRangeForEdit(c.name_span, editStart, editEnd, repLen),
          value_span: remapByteRangeForEdit(c.value_span, editStart, editEnd, repLen),
          value_text: exactVal ? replacement : c.value_text,
          numeric_value_si: exactVal ? undefined : c.numeric_value_si,
          value_editability: remapEditabilityForEdit(
            c.value_editability,
            editStart,
            editEnd,
            repLen,
          ),
          usage_spans: c.usage_spans.map((u) =>
            remapByteRangeForEdit(u, editStart, editEnd, repLen),
          ),
        };
      }),
      commands: next.commands.map((cmd) => ({
        ...cmd,
        span: remapByteRangeForEdit(cmd.span, editStart, editEnd, repLen),
        args: cmd.args?.map((arg) =>
          remapParsedArgForEdit(
            arg,
            editStart,
            editEnd,
            repLen,
            replacement,
            overrideArgEditability,
          ),
        ),
        editability: remapEditabilityForEdit(
          cmd.editability,
          editStart,
          editEnd,
          repLen,
        ),
      })),
      diagnostics: next.diagnostics.map((diag) => ({
        ...diag,
        span: remapByteRangeForEdit(diag.span, editStart, editEnd, repLen),
      })),
      bindings: remapBindingsForEdits(next.bindings, [edit]),
      cursor_context: {
        ...next.cursor_context,
        span: remapByteRangeForEdit(
          next.cursor_context.span,
          editStart,
          editEnd,
          repLen,
        ),
        parsed_args: next.cursor_context.parsed_args?.map((arg) =>
          remapParsedArgForEdit(
            arg,
            editStart,
            editEnd,
            repLen,
            replacement,
            overrideArgEditability,
          ),
        ),
      },
    };
  }
  return next;
}

export class ScriptEditorStore {
  private listeners = new Set<ScriptEditorListener>();
  private state: ScriptEditorState = INITIAL_SCRIPT_EDITOR_STATE;
  private savedEditorState: EditorState | null = null;
  private navigationSeq = 0;
  private foldToggleSeq = 0;
  private inspectorPatchSeq = 0;

  getSnapshot = (): ScriptEditorState => this.state;

  /**
   * Stable, zero-DOM, zero-`window` snapshot used by React SSR (`renderToStaticMarkup` /
   * Next.js static export hydration).
   */
  getServerSnapshot = (): ScriptEditorState => INITIAL_SCRIPT_EDITOR_STATE;

  subscribe = (listener: ScriptEditorListener): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /**
   * Preserves the live CodeMirror 6 `EditorState` (cursor, folds, undo stack)
   * across center-tab unmount/remount cycles (ADR 0070).
   */
  saveEditorState(editorState: EditorState | null): void {
    this.savedEditorState = editorState;
    const hasSavedEditorState = editorState !== null;
    if (this.state.hasSavedEditorState !== hasSavedEditorState) {
      this.commit({ ...this.state, hasSavedEditorState });
    }
  }

  getSavedEditorState(): EditorState | null {
    return this.savedEditorState;
  }

  hydrateFromServer(payload: ScriptSourceHydrationPayload): void {
    const prev = this.state;
    const sessionChanged =
      payload.sessionId !== undefined &&
      prev.sessionId !== null &&
      payload.sessionId !== prev.sessionId;
    const bindingChanged =
      prev.hydrated &&
      (prev.scriptBindingId !== payload.script_binding_id ||
        prev.bindingRevision !== payload.binding_revision);

    const nextConsentedBindings =
      sessionChanged || bindingChanged || payload.disk_drift
        ? EMPTY_STRING_SET
        : prev.consentedBindings;

    const appliedSceneRevision = payload.scene_revision ?? null;
    const liveSceneRevision =
      payload.live_scene_revision !== undefined
        ? payload.live_scene_revision
        : sessionChanged || !prev.hydrated
          ? appliedSceneRevision
          : prev.liveSceneRevision !== null && appliedSceneRevision !== null
            ? Math.max(prev.liveSceneRevision, appliedSceneRevision)
            : (appliedSceneRevision ?? prev.liveSceneRevision);

    const unpatchedSceneDrift = Boolean(payload.unpatched_scene_drift);
    const preserveBuffer =
      !payload.forceReplaceBuffer &&
      !sessionChanged &&
      (!bindingChanged || Boolean(payload.preserveDirtyBufferAcrossRebind)) &&
      prev.hydrated &&
      prev.bufferSource !== prev.appliedSource;
    const nextBufferSource = preserveBuffer ? prev.bufferSource : payload.source;
    const nextBufferRevision =
      nextBufferSource === prev.bufferSource
        ? prev.bufferRevision
        : prev.bufferRevision + 1;

    if (
      payload.forceReplaceBuffer ||
      sessionChanged ||
      !preserveBuffer
    ) {
      this.savedEditorState = null;
    }

    const nextSyncState = deriveScriptSyncState({
      bufferSource: nextBufferSource,
      appliedSource: payload.source,
      appliedSceneRevision,
      rebasedSceneRevision: null,
      liveSceneRevision,
      unpatchedSceneDrift,
    });

    this.commit({
      ...prev,
      hydrated: true,
      sessionId: payload.sessionId ?? prev.sessionId,
      scriptPath: payload.script_path,
      origin: payload.origin,
      managedCopyPath:
        payload.managed_copy_path !== undefined &&
        payload.managed_copy_path !== null
          ? payload.managed_copy_path
          : sessionChanged || bindingChanged
            ? null
            : prev.managedCopyPath,
      canonical: Boolean(payload.canonical),
      bufferSource: nextBufferSource,
      bufferRevision: nextBufferRevision,
      appliedSource: payload.source,
      appliedSourceSha256: payload.source_sha256,
      scriptRevision: payload.script_revision,
      appliedSceneRevision,
      rebasedSceneRevision: null,
      liveSceneRevision,
      scriptBindingId: payload.script_binding_id,
      bindingRevision: payload.binding_revision,
      diskSha256: payload.disk_sha256 ?? null,
      diskSource:
        payload.disk_source !== undefined
          ? payload.disk_source
          : sessionChanged || bindingChanged
            ? null
            : prev.diskSource,
      diskWritePolicy: payload.disk_write_policy,
      unsavedToDisk: Boolean(payload.unsaved_to_disk),
      syncState: nextSyncState,
      unpatchedSceneDrift,
      unpatchedItems: unpatchedSceneDrift ? prev.unpatchedItems : EMPTY_UNPATCHED,
      diskConflict: Boolean(payload.disk_drift),
      consentedBindings: nextConsentedBindings,
      bindings: payload.bindings ? [...payload.bindings] : EMPTY_BINDINGS,
      analyzedBufferRevision:
        nextBufferSource === prev.bufferSource ? prev.analyzedBufferRevision : null,
      pendingInspectorPatches:
        nextBufferSource === prev.bufferSource
          ? prev.pendingInspectorPatches
          : EMPTY_INSPECTOR_PATCHES,
      hasSavedEditorState: this.savedEditorState !== null,
    });
  }

  dispatchBufferEdit(
    nextSource: string,
    options?: { readonly cursorByteOffset?: number },
  ): void {
    const prev = this.state;
    const textChanged = nextSource !== prev.bufferSource;
    const nextCursor = options?.cursorByteOffset ?? prev.cursorByteOffset;
    if (!textChanged && nextCursor === prev.cursorByteOffset) {
      return;
    }

    const nextSyncState = deriveScriptSyncState({
      bufferSource: nextSource,
      appliedSource: prev.appliedSource,
      appliedSceneRevision: prev.appliedSceneRevision,
      rebasedSceneRevision: prev.rebasedSceneRevision,
      liveSceneRevision: prev.liveSceneRevision,
      unpatchedSceneDrift: prev.unpatchedSceneDrift,
    });

    this.commit({
      ...prev,
      bufferSource: nextSource,
      bufferRevision: textChanged ? prev.bufferRevision + 1 : prev.bufferRevision,
      cursorByteOffset: nextCursor,
      pendingInspectorPatches: textChanged
        ? EMPTY_INSPECTOR_PATCHES
        : prev.pendingInspectorPatches,
      syncState: nextSyncState,
    });
  }

  noteLiveSceneRevision(liveSceneRevision: number | null): void {
    const prev = this.state;
    if (liveSceneRevision === prev.liveSceneRevision) {
      return;
    }

    const nextSyncState = deriveScriptSyncState({
      bufferSource: prev.bufferSource,
      appliedSource: prev.appliedSource,
      appliedSceneRevision: prev.appliedSceneRevision,
      rebasedSceneRevision: prev.rebasedSceneRevision,
      liveSceneRevision,
      unpatchedSceneDrift: prev.unpatchedSceneDrift,
    });

    this.commit({
      ...prev,
      liveSceneRevision,
      syncState: nextSyncState,
    });
  }

  /**
   * Applies a server-computed surgical patch (`S3 -> S2` + `S2_applied`) bound
   * strictly to `expectedBufferRevision` (Integration Risk #4).
   */
  applySurgicalPatchFromServer(
    input: SurgicalPatchApplicationInput,
  ): ApplyUtf8ByteTextEditsResult | null {
    const prev = this.state;
    const unpatchedItems = input.unpatchedItems ?? EMPTY_UNPATCHED;
    if (unpatchedItems.length > 0) {
      const nextLiveSceneRev =
        prev.liveSceneRevision !== null
          ? Math.max(prev.liveSceneRevision, input.newSceneRevision)
          : input.newSceneRevision;
      const nextSyncState = deriveScriptSyncState({
        bufferSource: prev.bufferSource,
        appliedSource: prev.appliedSource,
        appliedSceneRevision: prev.appliedSceneRevision,
        rebasedSceneRevision: prev.rebasedSceneRevision,
        liveSceneRevision: nextLiveSceneRev,
        unpatchedSceneDrift: true,
      });
      this.commit({
        ...prev,
        liveSceneRevision: nextLiveSceneRev,
        unpatchedSceneDrift: true,
        unpatchedItems: [...unpatchedItems],
        syncState: nextSyncState,
      });
      return null;
    }

    const patchResult = applyUtf8ByteTextEdits(prev.bufferSource, input.edits, {
      expectedSourceRevision: input.expectedBufferRevision,
      currentSourceRevision: prev.bufferRevision,
    });

    // Keep preserved CM6 EditorState synchronized when patched while unmounted (ADR 0070).
    if (this.savedEditorState !== null) {
      if (this.savedEditorState.sliceDoc() === prev.bufferSource) {
        this.savedEditorState = this.savedEditorState.update({
          changes: rawUtf16EditsToCm6Edits(
            prev.bufferSource,
            patchResult.utf16Edits,
          ),
        }).state;
      } else {
        this.savedEditorState = null;
      }
    }

    const nextLiveSceneRev =
      prev.liveSceneRevision !== null
        ? Math.max(prev.liveSceneRevision, input.newSceneRevision)
        : input.newSceneRevision;
    const nextFlashRanges =
      input.flashRanges ?? computePostEditFlashRanges(input.edits);

    const nextSyncState = deriveScriptSyncState({
      bufferSource: patchResult.text,
      appliedSource: patchResult.text,
      appliedSceneRevision: input.newSceneRevision,
      rebasedSceneRevision: null,
      liveSceneRevision: nextLiveSceneRev,
      unpatchedSceneDrift: false,
    });

    this.commit({
      ...prev,
      bufferSource: patchResult.text,
      bufferRevision: prev.bufferRevision + 1,
      appliedSource: patchResult.text,
      appliedSourceSha256: input.newAppliedSourceSha256,
      scriptRevision: input.newScriptRevision,
      appliedSceneRevision: input.newSceneRevision,
      rebasedSceneRevision: null,
      liveSceneRevision: nextLiveSceneRev,
      bindings: input.bindings ? [...input.bindings] : prev.bindings,
      analyzedBufferRevision: null,
      unsavedToDisk: input.unsavedToDisk ?? true,
      unpatchedSceneDrift: false,
      unpatchedItems: EMPTY_UNPATCHED,
      flashRanges: nextFlashRanges,
      flashSequence:
        nextFlashRanges.length > 0 ? prev.flashSequence + 1 : prev.flashSequence,
      pendingInspectorPatches: EMPTY_INSPECTOR_PATCHES,
      hasSavedEditorState: this.savedEditorState !== null,
      syncState: nextSyncState,
    });

    return patchResult;
  }

  /**
   * Applies an approved Disjoint-Span Rebase patch directly into the dirty
   * editor buffer (`S2`) and records `rebasedSceneRevision` so `syncState`
   * reconciles to `BUFFER_AHEAD` (not `DIVERGED`) while keeping
   * `appliedSceneRevision` strictly bound to `appliedSource` (`S2_applied`).
   */
  applyRebasedBufferPatch(
    input: RebasedBufferPatchInput,
  ): ApplyUtf8ByteTextEditsResult {
    const prev = this.state;
    const patchResult = applyUtf8ByteTextEdits(prev.bufferSource, input.edits, {
      expectedSourceRevision: input.expectedBufferRevision,
      currentSourceRevision: prev.bufferRevision,
    });

    const hasEdits = patchResult.utf16Edits.length > 0;
    if (hasEdits && this.savedEditorState !== null) {
      if (this.savedEditorState.sliceDoc() === prev.bufferSource) {
        this.savedEditorState = this.savedEditorState.update({
          changes: rawUtf16EditsToCm6Edits(
            prev.bufferSource,
            patchResult.utf16Edits,
          ),
          userEvent: "input.type.inspector.patch",
        }).state;
      } else {
        this.savedEditorState = null;
      }
    }

    const nextLiveSceneRev =
      prev.liveSceneRevision !== null
        ? Math.max(prev.liveSceneRevision, input.rebasedSceneRevision)
        : input.rebasedSceneRevision;
    const nextRebasedSceneRev =
      prev.rebasedSceneRevision !== null
        ? Math.max(prev.rebasedSceneRevision, input.rebasedSceneRevision)
        : input.rebasedSceneRevision;
    const nextSyncState = deriveScriptSyncState({
      bufferSource: patchResult.text,
      appliedSource: prev.appliedSource,
      appliedSceneRevision: prev.appliedSceneRevision,
      rebasedSceneRevision: nextRebasedSceneRev,
      liveSceneRevision: nextLiveSceneRev,
      unpatchedSceneDrift: false,
    });

    const nextFlashRanges =
      input.flashRanges ?? computePostEditFlashRanges(input.edits);
    const nextAnalysis = hasEdits
      ? remapAnalysisForEdits(prev.analysis, input.edits, false)
      : prev.analysis;
    const nextBindings = hasEdits
      ? remapBindingsForEdits(prev.bindings, input.edits)
      : prev.bindings;

    let nextLastPatch = prev.lastInspectorPatch;
    let nextPendingPatches = prev.pendingInspectorPatches;
    if (hasEdits) {
      const nextPatchSeq = ++this.inspectorPatchSeq;
      nextLastPatch = {
        seq: nextPatchSeq,
        utf16Edits: patchResult.utf16Edits,
        coalesce: false,
        coalesceKey: null,
        timestampMs: Date.now(),
      };
      nextPendingPatches = [...prev.pendingInspectorPatches, nextLastPatch];
    }

    const nextBufferRevision = hasEdits
      ? prev.bufferRevision + 1
      : prev.bufferRevision;
    const nextAnalyzedBufferRevision =
      prev.analyzedBufferRevision === prev.bufferRevision
        ? nextBufferRevision
        : prev.analyzedBufferRevision;

    this.commit({
      ...prev,
      bufferSource: patchResult.text,
      bufferRevision: nextBufferRevision,
      scriptRevision:
        input.newScriptRevision !== undefined
          ? Math.max(prev.scriptRevision, input.newScriptRevision)
          : prev.scriptRevision,
      rebasedSceneRevision: nextRebasedSceneRev,
      liveSceneRevision: nextLiveSceneRev,
      unsavedToDisk: hasEdits ? true : prev.unsavedToDisk,
      unpatchedSceneDrift: false,
      unpatchedItems: EMPTY_UNPATCHED,
      analysis: nextAnalysis,
      analyzedBufferRevision: nextAnalyzedBufferRevision,
      bindings: nextBindings,
      flashRanges: nextFlashRanges,
      flashSequence:
        nextFlashRanges.length > 0 ? prev.flashSequence + 1 : prev.flashSequence,
      lastInspectorPatch: nextLastPatch,
      pendingInspectorPatches: nextPendingPatches,
      hasSavedEditorState: this.savedEditorState !== null,
      syncState: nextSyncState,
    });

    return patchResult;
  }

  markApplied(input: ScriptAppliedConfirmationInput): void {
    const prev = this.state;
    const typedDuringApply =
      input.bufferRevisionAtApply !== undefined &&
      input.bufferRevisionAtApply !== prev.bufferRevision;
    const nextBufferSource = typedDuringApply ? prev.bufferSource : input.source;
    const nextBufferRevision =
      nextBufferSource === prev.bufferSource
        ? prev.bufferRevision
        : prev.bufferRevision + 1;

    const nextBindingId = input.script_binding_id ?? prev.scriptBindingId;
    const nextBindingRevision = input.binding_revision ?? prev.bindingRevision;
    const nextLiveSceneRev =
      prev.liveSceneRevision !== null
        ? Math.max(prev.liveSceneRevision, input.scene_revision)
        : input.scene_revision;

    if (
      this.savedEditorState !== null &&
      this.savedEditorState.sliceDoc() !== nextBufferSource
    ) {
      this.savedEditorState = null;
    }

    const nextSyncState = deriveScriptSyncState({
      bufferSource: nextBufferSource,
      appliedSource: input.source,
      appliedSceneRevision: input.scene_revision,
      rebasedSceneRevision: null,
      liveSceneRevision: nextLiveSceneRev,
      unpatchedSceneDrift: false,
    });

    this.commit({
      ...prev,
      hydrated: true,
      bufferSource: nextBufferSource,
      bufferRevision: nextBufferRevision,
      appliedSource: input.source,
      appliedSourceSha256: input.source_sha256,
      scriptRevision: input.script_revision,
      appliedSceneRevision: input.scene_revision,
      rebasedSceneRevision: null,
      liveSceneRevision: nextLiveSceneRev,
      scriptBindingId: nextBindingId,
      bindingRevision: nextBindingRevision,
      bindings: input.bindings ? [...input.bindings] : prev.bindings,
      analyzedBufferRevision:
        nextBufferSource === prev.bufferSource ? prev.analyzedBufferRevision : null,
      diskSha256:
        input.disk_sha256 !== undefined ? input.disk_sha256 : prev.diskSha256,
      unsavedToDisk:
        input.unsaved_to_disk !== undefined
          ? input.unsaved_to_disk
          : prev.unsavedToDisk,
      unpatchedSceneDrift: false,
      unpatchedItems: EMPTY_UNPATCHED,
      pendingInspectorPatches:
        nextBufferSource === prev.bufferSource
          ? prev.pendingInspectorPatches
          : EMPTY_INSPECTOR_PATCHES,
      hasSavedEditorState: this.savedEditorState !== null,
      syncState: nextSyncState,
    });
  }

  markUnpatchedSceneDrift(
    items: readonly UnpatchableItem[],
    scriptRevision?: number,
  ): void {
    const prev = this.state;
    const nextScriptRevision =
      scriptRevision !== undefined && Number.isFinite(scriptRevision)
        ? Math.max(prev.scriptRevision, scriptRevision)
        : prev.scriptRevision;
    const nextSyncState = deriveScriptSyncState({
      bufferSource: prev.bufferSource,
      appliedSource: prev.appliedSource,
      appliedSceneRevision: prev.appliedSceneRevision,
      rebasedSceneRevision: prev.rebasedSceneRevision,
      liveSceneRevision: prev.liveSceneRevision,
      unpatchedSceneDrift: true,
    });

    this.commit({
      ...prev,
      scriptRevision: nextScriptRevision,
      unpatchedSceneDrift: true,
      unpatchedItems: [...items],
      syncState: nextSyncState,
    });
  }

  /**
   * Marks an orthogonal `DISK_CONFLICT` without mutating `syncState`, and
   * immediately revokes R3 execution consent for the conflicted binding.
   */
  markDiskConflict(input: ScriptDiskConflictInput): void {
    const prev = this.state;
    const nextConsented = new Set(prev.consentedBindings);
    if (prev.scriptBindingId) {
      const prefix = `${prev.scriptBindingId}::`;
      for (const key of nextConsented) {
        if (key.startsWith(prefix)) {
          nextConsented.delete(key);
        }
      }
    }

    this.commit({
      ...prev,
      diskConflict: true,
      diskSha256: input.diskSha256,
      diskSource:
        input.diskSource !== undefined ? input.diskSource : prev.diskSource,
      consentedBindings: nextConsented,
    });
  }

  resolveDiskConflict(resolution: DiskConflictResolution): void {
    if (resolution.action === "reload") {
      this.hydrateFromServer({
        ...resolution.payload,
        disk_drift: false,
        forceReplaceBuffer: true,
      });
      return;
    }

    if (resolution.action === "reload_disk_into_buffer") {
      if (resolution.appliedPayload) {
        this.hydrateFromServer({
          ...resolution.appliedPayload,
          disk_drift: false,
          forceReplaceBuffer: false,
        });
      }
      const prev = this.state;
      this.savedEditorState = null;
      const nextBufferSource = resolution.diskSource;
      const nextBufferRevision =
        nextBufferSource === prev.bufferSource
          ? prev.bufferRevision
          : prev.bufferRevision + 1;
      const nextSyncState = deriveScriptSyncState({
        bufferSource: nextBufferSource,
        appliedSource: prev.appliedSource,
        appliedSceneRevision: prev.appliedSceneRevision,
        rebasedSceneRevision: null,
        liveSceneRevision: prev.liveSceneRevision,
        unpatchedSceneDrift: prev.unpatchedSceneDrift,
      });
      this.commit({
        ...prev,
        bufferSource: nextBufferSource,
        bufferRevision: nextBufferRevision,
        rebasedSceneRevision: null,
        analyzedBufferRevision:
          nextBufferSource === prev.bufferSource
            ? prev.analyzedBufferRevision
            : null,
        diskConflict: false,
        diskSha256:
          resolution.diskSha256 !== undefined
            ? resolution.diskSha256
            : prev.diskSha256,
        diskSource: nextBufferSource,
        unsavedToDisk: false,
        pendingInspectorPatches: EMPTY_INSPECTOR_PATCHES,
        hasSavedEditorState: false,
        syncState: nextSyncState,
      });
      return;
    }

    const prev = this.state;
    this.commit({
      ...prev,
      diskConflict: false,
      diskSha256:
        resolution.diskSha256 !== undefined
          ? resolution.diskSha256
          : prev.diskSha256,
      diskSource:
        resolution.diskSource !== undefined
          ? resolution.diskSource
          : prev.diskSource,
    });
  }

  /** Reverts unapplied local buffer edits back to `appliedSource` (`S2_applied`). */
  discardBufferEdits(): void {
    const prev = this.state;
    if (
      prev.bufferSource === prev.appliedSource &&
      prev.rebasedSceneRevision === null
    ) {
      return;
    }
    this.savedEditorState = null;
    const nextSyncState = deriveScriptSyncState({
      bufferSource: prev.appliedSource,
      appliedSource: prev.appliedSource,
      appliedSceneRevision: prev.appliedSceneRevision,
      rebasedSceneRevision: null,
      liveSceneRevision: prev.liveSceneRevision,
      unpatchedSceneDrift: prev.unpatchedSceneDrift,
    });
    this.commit({
      ...prev,
      bufferSource: prev.appliedSource,
      bufferRevision: prev.bufferRevision + 1,
      rebasedSceneRevision: null,
      analyzedBufferRevision: null,
      pendingInspectorPatches: EMPTY_INSPECTOR_PATCHES,
      hasSavedEditorState: false,
      syncState: nextSyncState,
    });
  }

  /** Records a confirmed disk write (`POST /v2/sessions/current/model/script/save`). */
  markSavedToDisk(input: {
    readonly target?: "session_script" | "managed_copy";
    readonly savedPath?: string | null;
    readonly diskSha256: string;
    readonly diskSource?: string | null;
    readonly scriptRevision?: number;
    readonly unsavedToDisk?: boolean;
    readonly diskDrift?: boolean;
  }): void {
    const prev = this.state;
    if (input.target === "managed_copy") {
      this.commit({
        ...prev,
        managedCopyPath:
          input.savedPath !== undefined ? input.savedPath : prev.managedCopyPath,
        scriptRevision:
          input.scriptRevision !== undefined
            ? input.scriptRevision
            : prev.scriptRevision,
        unsavedToDisk:
          input.unsavedToDisk !== undefined
            ? input.unsavedToDisk
            : prev.unsavedToDisk,
        diskConflict:
          input.diskDrift !== undefined ? input.diskDrift : prev.diskConflict,
      });
      return;
    }

    this.commit({
      ...prev,
      diskSha256: input.diskSha256,
      diskSource:
        input.diskSource !== undefined ? input.diskSource : prev.diskSource,
      scriptRevision:
        input.scriptRevision !== undefined
          ? input.scriptRevision
          : prev.scriptRevision,
      unsavedToDisk:
        input.unsavedToDisk !== undefined ? input.unsavedToDisk : false,
      diskConflict: input.diskDrift !== undefined ? input.diskDrift : false,
    });
  }

  setRunLocked(locked: boolean, reason: string | null = null): void {
    const prev = this.state;
    const nextReason = locked ? reason : null;
    if (prev.runLocked === locked && prev.runLockedReason === nextReason) {
      return;
    }
    this.commit({
      ...prev,
      runLocked: locked,
      runLockedReason: nextReason,
    });
  }

  hasExecutionConsent(tuple?: Partial<ScriptConsentTuple>): boolean {
    const state = this.state;
    const scriptBindingId = tuple?.scriptBindingId ?? state.scriptBindingId;
    const bindingRevision = tuple?.bindingRevision ?? state.bindingRevision;
    const scriptSha256 = tuple?.scriptSha256 ?? state.appliedSourceSha256;
    if (!scriptBindingId || !scriptSha256) {
      return false;
    }
    return state.consentedBindings.has(
      buildScriptConsentKey({ scriptBindingId, bindingRevision, scriptSha256 }),
    );
  }

  requiresExecutionConsent(scriptSha256?: string): boolean {
    const state = this.state;
    if (state.diskConflict) {
      return true;
    }
    const targetSha = scriptSha256 ?? state.appliedSourceSha256;
    if (!state.scriptBindingId || !targetSha) {
      return true;
    }
    return !this.hasExecutionConsent({
      scriptBindingId: state.scriptBindingId,
      bindingRevision: state.bindingRevision,
      scriptSha256: targetSha,
    });
  }

  recordExecutionConsent(tuple?: Partial<ScriptConsentTuple>): void {
    const prev = this.state;
    const scriptBindingId = tuple?.scriptBindingId ?? prev.scriptBindingId;
    const bindingRevision = tuple?.bindingRevision ?? prev.bindingRevision;
    const scriptSha256 = tuple?.scriptSha256 ?? prev.appliedSourceSha256;
    if (!scriptBindingId || !scriptSha256) {
      return;
    }
    const key = buildScriptConsentKey({
      scriptBindingId,
      bindingRevision,
      scriptSha256,
    });
    if (prev.consentedBindings.has(key)) {
      return;
    }
    const nextConsented = new Set(prev.consentedBindings);
    nextConsented.add(key);
    this.commit({
      ...prev,
      consentedBindings: nextConsented,
    });
  }

  revokeExecutionConsent(scriptBindingId?: string): void {
    const prev = this.state;
    if (prev.consentedBindings.size === 0) {
      return;
    }
    if (!scriptBindingId) {
      this.commit({
        ...prev,
        consentedBindings: EMPTY_STRING_SET,
      });
      return;
    }
    const prefix = `${scriptBindingId}::`;
    const nextConsented = new Set<string>();
    for (const key of prev.consentedBindings) {
      if (!key.startsWith(prefix)) {
        nextConsented.add(key);
      }
    }
    if (nextConsented.size === prev.consentedBindings.size) {
      return;
    }
    this.commit({
      ...prev,
      consentedBindings: nextConsented,
    });
  }

  setAnalysis(
    analysis: ScriptAnalysis | null,
    options?: { readonly bufferRevision?: number },
  ): void {
    const prev = this.state;
    const nextAnalyzedRevision =
      analysis === null ? null : (options?.bufferRevision ?? prev.bufferRevision);
    if (
      prev.analysis === analysis &&
      prev.analyzedBufferRevision === nextAnalyzedRevision
    ) {
      return;
    }
    this.commit({
      ...prev,
      analysis,
      analyzedBufferRevision: nextAnalyzedRevision,
      bindings: analysis ? analysis.bindings : prev.bindings,
    });
  }

  setBindings(bindings: readonly ScriptEntityBinding[]): void {
    const prev = this.state;
    this.commit({
      ...prev,
      bindings: [...bindings],
    });
  }

  setDslSchema(dslSchema: DslSchema | null): void {
    const prev = this.state;
    if (prev.dslSchema === dslSchema) {
      return;
    }
    this.commit({
      ...prev,
      dslSchema,
    });
  }

  setMaterialLibraryEntries(entries: readonly ScriptMaterialCatalogItem[]): void {
    const prev = this.state;
    if (prev.materialLibraryEntries === entries) {
      return;
    }
    this.commit({
      ...prev,
      materialLibraryEntries: entries.length === 0 ? EMPTY_MATERIAL_LIBRARY : [...entries],
    });
  }

  setCursorByteOffset(cursorByteOffset: number): void {
    const prev = this.state;
    if (prev.cursorByteOffset === cursorByteOffset) {
      return;
    }
    this.commit({
      ...prev,
      cursorByteOffset,
    });
  }

  setDiffMode(diffMode: ScriptDiffMode): void {
    const prev = this.state;
    if (prev.diffMode === diffMode) {
      return;
    }
    this.commit({
      ...prev,
      diffMode,
    });
  }

  setLineWrap(lineWrap: boolean): void {
    const prev = this.state;
    if (prev.lineWrap === lineWrap) {
      return;
    }
    this.commit({
      ...prev,
      lineWrap,
    });
  }

  toggleLineWrap(): boolean {
    const next = !this.state.lineWrap;
    this.setLineWrap(next);
    return next;
  }

  setFlashRanges(ranges: readonly ByteRange[]): void {
    const prev = this.state;
    this.commit({
      ...prev,
      flashRanges: [...ranges],
      flashSequence: prev.flashSequence + 1,
    });
  }

  clearFlashRanges(): void {
    const prev = this.state;
    if (prev.flashRanges.length === 0) {
      return;
    }
    this.commit({
      ...prev,
      flashRanges: EMPTY_FLASH_RANGES,
    });
  }

  /**
   * Requests navigation or passive Split-Screen reveal in `ScriptEditorModule`.
   * Setting `focusEditor: false` highlights passively without focusing the
   * editor or firing a selection loop back to `SelectionController` (Review Focus #1).
   */
  requestJumpToLocation(input: Omit<ScriptNavigationRequest, "seq">): void {
    const prev = this.state;
    const nextSeq = ++this.navigationSeq;
    const passiveHighlightRange = input.focusEditor
      ? null
      : {
          start: input.byteStart,
          end: input.byteEnd ?? input.byteStart,
        };
    this.commit({
      ...prev,
      passiveHighlightRange,
      navigationRequest: {
        ...input,
        seq: nextSeq,
      },
    });
  }

  /** Clears a handled navigation request by seq so remounting never replays it. */
  consumeNavigationRequest(seq: number): void {
    const prev = this.state;
    if (prev.navigationRequest?.seq !== seq) return;
    this.commit({
      ...prev,
      navigationRequest: null,
    });
  }

  setPassiveHighlightRange(range: ByteRange | null): void {
    const prev = this.state;
    if (
      prev.passiveHighlightRange?.start === range?.start &&
      prev.passiveHighlightRange?.end === range?.end
    ) {
      return;
    }
    this.commit({
      ...prev,
      passiveHighlightRange: range,
    });
  }

  requestToggleFoldAtLine(line: number): void {
    const prev = this.state;
    const nextSeq = ++this.foldToggleSeq;
    this.commit({
      ...prev,
      foldToggleRequest: { seq: nextSeq, line },
    });
  }

  /** Clears a handled fold toggle request by seq so remounting never re-toggles it. */
  consumeFoldToggleRequest(seq: number): void {
    const prev = this.state;
    if (prev.foldToggleRequest?.seq !== seq) return;
    this.commit({
      ...prev,
      foldToggleRequest: null,
    });
  }

  /** Trims queued inspector patches up through `seq` once applied to CodeMirror. */
  acknowledgeInspectorPatchesUpTo(seq: number): void {
    const prev = this.state;
    if (prev.pendingInspectorPatches.length === 0) return;
    const remaining = prev.pendingInspectorPatches.filter((p) => p.seq > seq);
    if (remaining.length === prev.pendingInspectorPatches.length) return;
    this.commit({
      ...prev,
      pendingInspectorPatches:
        remaining.length === 0 ? EMPTY_INSPECTOR_PATCHES : remaining,
    });
  }

  /**
   * Applies an atomic Dynamic Command Inspector edit (`userEvent: "inspector.patch"`)
   * directly into the live script buffer with ~300 ms slider coalescing.
   */
  applyInspectorTextPatch(
    input: ScriptInspectorPatchInput,
  ): ApplyUtf8ByteTextEditsResult {
    const prev = this.state;
    if (input.requireFreshAnalysis) {
      if (
        prev.analyzedBufferRevision === null ||
        prev.analyzedBufferRevision !== prev.bufferRevision
      ) {
        throw new ScriptEditRevisionMismatchError(
          prev.analyzedBufferRevision ?? -1,
          prev.bufferRevision,
        );
      }
    }
    const expectedSourceRevision =
      input.expectedBufferRevision ??
      (input.requireFreshAnalysis
        ? (prev.analyzedBufferRevision ?? -1)
        : prev.bufferRevision);
    const patchResult = applyUtf8ByteTextEdits(prev.bufferSource, input.edits, {
      expectedSourceRevision,
      currentSourceRevision: prev.bufferRevision,
    });

    const now = input.timestampMs ?? Date.now();
    const prevPatch = prev.lastInspectorPatch;
    const coalesceKey = input.coalesceKey ?? null;
    const coalesce = Boolean(
      coalesceKey &&
        prevPatch &&
        prevPatch.coalesceKey === coalesceKey &&
        now - prevPatch.timestampMs <= 300,
    );

    if (this.savedEditorState !== null) {
      if (this.savedEditorState.sliceDoc() === prev.bufferSource) {
        this.savedEditorState = this.savedEditorState.update({
          changes: rawUtf16EditsToCm6Edits(
            prev.bufferSource,
            patchResult.utf16Edits,
          ),
          userEvent: "input.type.inspector.patch",
        }).state;
      } else {
        this.savedEditorState = null;
      }
    }

    const nextSyncState = deriveScriptSyncState({
      bufferSource: patchResult.text,
      appliedSource: prev.appliedSource,
      appliedSceneRevision: prev.appliedSceneRevision,
      rebasedSceneRevision: prev.rebasedSceneRevision,
      liveSceneRevision: prev.liveSceneRevision,
      unpatchedSceneDrift: prev.unpatchedSceneDrift,
    });

    const nextPatchSeq = ++this.inspectorPatchSeq;
    const nextPatch: ScriptInspectorPatchTransaction = {
      seq: nextPatchSeq,
      utf16Edits: patchResult.utf16Edits,
      coalesce,
      coalesceKey,
      timestampMs: now,
    };
    const nextFlashRanges = computePostEditFlashRanges(input.edits);
    const nextAnalysis = remapAnalysisForEdits(
      prev.analysis,
      input.edits,
      Boolean(input.overrideArgEditability),
    );
    const nextBindings = remapBindingsForEdits(prev.bindings, input.edits);
    const nextBufferRevision = prev.bufferRevision + 1;
    const nextAnalyzedBufferRevision =
      prev.analyzedBufferRevision === prev.bufferRevision
        ? nextBufferRevision
        : prev.analyzedBufferRevision;

    this.commit({
      ...prev,
      bufferSource: patchResult.text,
      bufferRevision: nextBufferRevision,
      syncState: nextSyncState,
      analysis: nextAnalysis,
      analyzedBufferRevision: nextAnalyzedBufferRevision,
      bindings: nextBindings,
      flashRanges: nextFlashRanges,
      flashSequence:
        nextFlashRanges.length > 0 ? prev.flashSequence + 1 : prev.flashSequence,
      lastInspectorPatch: nextPatch,
      pendingInspectorPatches: [...prev.pendingInspectorPatches, nextPatch],
      hasSavedEditorState: this.savedEditorState !== null,
    });

    return patchResult;
  }

  /**
   * Clears all session-scoped script state, R3 consent memory, and live
   * CodeMirror `EditorState` upon session switch / New Problem / Open Project.
   * Preserves local editor presentation preference `lineWrap` unless
   * `resetPreferences` is explicitly requested.
   */
  resetForSessionChange(
    nextSessionId: string | null = null,
    options?: { readonly resetPreferences?: boolean },
  ): void {
    const prevLineWrap = options?.resetPreferences ? false : this.state.lineWrap;
    const prevDslSchema = options?.resetPreferences ? null : this.state.dslSchema;
    const prevMaterialLibrary = options?.resetPreferences
      ? EMPTY_MATERIAL_LIBRARY
      : this.state.materialLibraryEntries;
    this.savedEditorState = null;
    this.commit({
      ...INITIAL_SCRIPT_EDITOR_STATE,
      sessionId: nextSessionId,
      lineWrap: prevLineWrap,
      dslSchema: prevDslSchema,
      materialLibraryEntries: prevMaterialLibrary,
    });
  }

  private commit(next: ScriptEditorState): void {
    this.state = next;
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export const scriptEditorStore = new ScriptEditorStore();

/**
 * Returns the exact synced `S2_applied` script text when the live script store
 * matches the exact `scene_revision` of `sceneDocument` with zero unpatched
 * scene drift, so `.fms` `authoring_update` preserves comments/loops/custom code
 * instead of clobbering `project/source.py` with canonical regeneration.
 */
export function resolveSyncedAppliedScriptSource(
  sceneDocument: Record<string, unknown> | null | undefined,
): string | null {
  if (!sceneDocument) return null;
  const rawRev = sceneDocument.scene_revision ?? sceneDocument.revision;
  const sceneRevision =
    typeof rawRev === "number" && Number.isFinite(rawRev) ? rawRev : null;
  if (sceneRevision === null) return null;

  const snap = scriptEditorStore.getSnapshot();
  if (
    !snap.hydrated ||
    snap.unpatchedSceneDrift ||
    snap.appliedSceneRevision === null ||
    snap.appliedSceneRevision !== sceneRevision ||
    snap.appliedSource.length === 0
  ) {
    return null;
  }
  return snap.appliedSource;
}

/**
 * SSR-safe selector hook backed by `useSyncExternalStore`.
 * Server renders read the frozen `INITIAL_SCRIPT_EDITOR_STATE` snapshot with
 * zero `window`/`document` access.
 */
export function useScriptEditorState<T>(
  selector: (state: ScriptEditorState) => T,
  options: { readonly isEqual?: (previous: T, next: T) => boolean } = {},
): T {
  const { isEqual = Object.is } = options;
  const clientSelectedRef = useRef<{ selected: T } | null>(null);
  const serverSelectedRef = useRef<{ selected: T } | null>(null);

  const getClientSnapshot = useCallback(() => {
    const selected = selector(scriptEditorStore.getSnapshot());
    const previous = clientSelectedRef.current;
    if (previous && isEqual(previous.selected, selected)) {
      return previous.selected;
    }
    clientSelectedRef.current = { selected };
    return selected;
  }, [isEqual, selector]);

  const getServerSnapshot = useCallback(() => {
    const selected = selector(scriptEditorStore.getServerSnapshot());
    const previous = serverSelectedRef.current;
    if (previous && isEqual(previous.selected, selected)) {
      return previous.selected;
    }
    serverSelectedRef.current = { selected };
    return selected;
  }, [isEqual, selector]);

  return useSyncExternalStore(
    scriptEditorStore.subscribe,
    getClientSnapshot,
    getServerSnapshot,
  );
}
