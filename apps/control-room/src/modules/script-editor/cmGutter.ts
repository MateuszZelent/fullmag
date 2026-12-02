import { foldGutter } from "@codemirror/language";
import {
  RangeSet,
  RangeSetBuilder,
  StateEffect,
  StateField,
  type Extension,
  type Text,
} from "@codemirror/state";
import { gutter, GutterMarker, lineNumbers } from "@codemirror/view";

import type { ScriptLineDiffKind } from "./cmDiffView";
import {
  utf8ByteRangeToCm6Range,
  type EditabilityClass,
  type ParsedCommand,
  type ScriptDiagnostic,
  type ScriptEntityBinding,
} from "./scriptEditorStore";

export type GutterStatusKind =
  | "error"
  | "warning"
  | "option_a"
  | "domain"
  | "info";

export type GutterDiffStripeKind = ScriptLineDiffKind | "patched";

export interface GutterStatusEntry {
  readonly kind: GutterStatusKind;
  readonly colorVar: string;
  readonly label: string;
  readonly domain?: string;
}

export interface ScriptGutterLineInput {
  readonly diagnostics?: readonly ScriptDiagnostic[];
  readonly commands?: readonly ParsedCommand[];
  readonly bindings?: readonly ScriptEntityBinding[];
  readonly diffLines?: ReadonlyMap<number, ScriptLineDiffKind>;
  readonly patchedLines?: ReadonlySet<number>;
}

export interface ScriptGutterLineMap {
  readonly statusByLine: ReadonlyMap<number, GutterStatusEntry>;
  readonly diffByLine: ReadonlyMap<number, GutterDiffStripeKind>;
}

const STATUS_PRIORITY: Readonly<Record<GutterStatusKind, number>> = {
  error: 5,
  warning: 4,
  option_a: 3,
  domain: 2,
  info: 1,
};

export function isOptionAProtected(editability: EditabilityClass): boolean {
  return (
    editability.kind !== "literal" &&
    editability.kind !== "unit_scaled_literal"
  );
}

export function resolveDomainHueVar(domain: string | null | undefined): string {
  const normalized = (domain ?? "").trim().toLowerCase();
  if (normalized.includes("material")) return "var(--fm-hue-material)";
  if (normalized.includes("geometry") || normalized.includes("shape")) {
    return "var(--fm-hue-geometry)";
  }
  if (normalized.includes("mesh")) return "var(--fm-hue-mesh)";
  if (normalized.includes("visual") || normalized.includes("output") || normalized.includes("monitor")) {
    return "var(--fm-hue-visualization)";
  }
  if (normalized.includes("study") || normalized.includes("stage") || normalized.includes("runtime") || normalized.includes("solver")) {
    return "var(--fm-hue-study)";
  }
  if (normalized.includes("def") || normalized.includes("const")) {
    return "var(--fm-hue-definition)";
  }
  if (
    normalized.includes("physics") ||
    normalized.includes("coupling") ||
    normalized.includes("transport") ||
    normalized.includes("antenna") ||
    normalized.includes("field") ||
    normalized.includes("mechanic")
  ) {
    return "var(--fm-hue-physics)";
  }
  return "var(--fm-accent)";
}

function setStatusIfHigherPriority(
  map: Map<number, GutterStatusEntry>,
  line: number,
  candidate: GutterStatusEntry,
): void {
  const existing = map.get(line);
  if (
    !existing ||
    STATUS_PRIORITY[candidate.kind] > STATUS_PRIORITY[existing.kind]
  ) {
    map.set(line, candidate);
  }
}

function describeOptionAKind(kind: EditabilityClass["kind"]): string {
  switch (kind) {
    case "single_const_ref":
      return "Option A: shared constant reference";
    case "complex_expr":
      return "Option A: protected computed expression";
    case "env_read":
      return "Option A: protected environment read";
    case "dict_lookup":
      return "Option A: protected dictionary lookup";
    case "loop_generated":
      return "Option A: protected loop-generated statement";
    case "unpacked_kwargs":
      return "Option A: protected **kwargs unpacking";
    case "branch_bound":
      return "Option A: protected conditional branch";
    case "helper_indirected":
      return "Option A: protected helper function call";
    case "unmapped":
      return "Option A: unmapped expression";
    default:
      return "Directly editable";
  }
}

/**
 * Resolves 1-based line status markers (Column 1) and diff/patch stripes
 * (Column 2) for the 4-column CodeMirror gutter.
 */
export function buildGutterLineEntries(
  input: ScriptGutterLineInput,
  lineCount: number,
  doc?: Text,
  rawDocText?: string,
): ScriptGutterLineMap {
  const statusByLine = new Map<number, GutterStatusEntry>();
  const diffByLine = new Map<number, GutterDiffStripeKind>();

  const inBounds = (line: number): boolean => line >= 1 && line <= lineCount;

  if (input.commands) {
    for (const cmd of input.commands) {
      const line = cmd.start.line;
      if (!inBounds(line)) continue;
      if (isOptionAProtected(cmd.editability)) {
        setStatusIfHigherPriority(statusByLine, line, {
          kind: "option_a",
          colorVar: "var(--fm-warning)",
          label: describeOptionAKind(cmd.editability.kind),
          domain: cmd.domain ?? undefined,
        });
      } else if (cmd.domain) {
        setStatusIfHigherPriority(statusByLine, line, {
          kind: "domain",
          colorVar: resolveDomainHueVar(cmd.domain),
          label: `${cmd.domain}: ${cmd.callee}`,
          domain: cmd.domain,
        });
      }
    }
  }

  if (input.bindings && doc) {
    const docText = rawDocText ?? doc.toString();
    for (const binding of input.bindings) {
      if (!isOptionAProtected(binding.editability)) continue;
      try {
        const cm6Pos = utf8ByteRangeToCm6Range(docText, {
          start: binding.span.start,
          end: binding.span.start,
        }).from;
        const line = doc.lineAt(Math.max(0, Math.min(cm6Pos, doc.length))).number;
        if (!inBounds(line)) continue;
        setStatusIfHigherPriority(statusByLine, line, {
          kind: "option_a",
          colorVar: "var(--fm-warning)",
          label: `${describeOptionAKind(binding.editability.kind)} (${binding.field_path})`,
        });
      } catch {
        // Skip bindings whose byte offsets fall outside the current live buffer.
      }
    }
  }

  if (input.diagnostics) {
    for (const diag of input.diagnostics) {
      const line = diag.start.line;
      if (!inBounds(line)) continue;
      if (diag.severity === "error") {
        setStatusIfHigherPriority(statusByLine, line, {
          kind: "error",
          colorVar: "var(--fm-danger)",
          label: `${diag.code}: ${diag.message}`,
        });
      } else if (diag.severity === "warning") {
        setStatusIfHigherPriority(statusByLine, line, {
          kind: "warning",
          colorVar: "var(--fm-warning)",
          label: `${diag.code}: ${diag.message}`,
        });
      } else {
        setStatusIfHigherPriority(statusByLine, line, {
          kind: "info",
          colorVar: "var(--fm-info)",
          label: `${diag.code}: ${diag.message}`,
        });
      }
    }
  }

  if (input.diffLines) {
    for (const [line, diffKind] of input.diffLines.entries()) {
      if (inBounds(line)) {
        diffByLine.set(line, diffKind);
      }
    }
  }

  if (input.patchedLines) {
    for (const line of input.patchedLines) {
      if (inBounds(line) && !diffByLine.has(line)) {
        diffByLine.set(line, "patched");
      }
    }
  }

  return { statusByLine, diffByLine };
}

class StatusGutterMarker extends GutterMarker {
  readonly entry: GutterStatusEntry;

  constructor(entry: GutterStatusEntry) {
    super();
    this.entry = entry;
  }

  eq(other: GutterMarker): boolean {
    return (
      other instanceof StatusGutterMarker &&
      other.entry.kind === this.entry.kind &&
      other.entry.colorVar === this.entry.colorVar &&
      other.entry.label === this.entry.label
    );
  }

  toDOM(): HTMLElement {
    const el = document.createElement("span");
    el.className = "cm-fm-status-marker";
    el.dataset.statusKind = this.entry.kind;
    if (this.entry.domain) {
      el.dataset.domain = this.entry.domain;
    }
    el.title = this.entry.label;
    el.setAttribute("aria-label", this.entry.label);

    if (this.entry.kind === "error") {
      el.textContent = "!";
      el.style.color = this.entry.colorVar;
      el.style.fontWeight = "700";
      el.style.fontSize = "11px";
      el.style.lineHeight = "1";
    } else if (this.entry.kind === "warning") {
      el.textContent = "▲";
      el.style.color = this.entry.colorVar;
      el.style.fontSize = "9px";
      el.style.lineHeight = "1";
    } else if (this.entry.kind === "option_a") {
      el.style.display = "inline-block";
      el.style.width = "7px";
      el.style.height = "7px";
      el.style.borderRadius = "9999px";
      el.style.border = `1.5px solid ${this.entry.colorVar}`;
      el.style.boxSizing = "border-box";
    } else {
      el.style.display = "inline-block";
      el.style.width = "6px";
      el.style.height = "6px";
      el.style.borderRadius = "9999px";
      el.style.backgroundColor = this.entry.colorVar;
    }

    return el;
  }
}

function diffStripeColorVar(kind: GutterDiffStripeKind): string {
  switch (kind) {
    case "added":
      return "var(--fm-success)";
    case "modified":
      return "var(--fm-warning)";
    case "deleted":
      return "var(--fm-danger)";
    case "patched":
      return "var(--fm-accent)";
  }
}

class DiffStripeGutterMarker extends GutterMarker {
  readonly kind: GutterDiffStripeKind;

  constructor(kind: GutterDiffStripeKind) {
    super();
    this.kind = kind;
  }

  eq(other: GutterMarker): boolean {
    return other instanceof DiffStripeGutterMarker && other.kind === this.kind;
  }

  toDOM(): HTMLElement {
    const el = document.createElement("span");
    el.className = "cm-fm-diff-stripe";
    el.dataset.diffKind = this.kind;
    el.title = `Line ${this.kind}`;
    el.style.display = "block";
    el.style.width = "3px";
    el.style.height = "100%";
    el.style.backgroundColor = diffStripeColorVar(this.kind);
    return el;
  }
}

interface GutterFieldState {
  readonly input: ScriptGutterLineInput;
  readonly entries: ScriptGutterLineMap;
  readonly statusMarkers: RangeSet<GutterMarker>;
  readonly diffMarkers: RangeSet<GutterMarker>;
}

function buildMarkerSets(
  doc: Text,
  input: ScriptGutterLineInput,
  rawDocText?: string,
): GutterFieldState {
  const entries = buildGutterLineEntries(input, doc.lines, doc, rawDocText);
  const statusBuilder = new RangeSetBuilder<GutterMarker>();
  const diffBuilder = new RangeSetBuilder<GutterMarker>();

  for (let lineNumber = 1; lineNumber <= doc.lines; lineNumber += 1) {
    const line = doc.line(lineNumber);
    const status = entries.statusByLine.get(lineNumber);
    if (status) {
      statusBuilder.add(line.from, line.from, new StatusGutterMarker(status));
    }
    const diffKind = entries.diffByLine.get(lineNumber);
    if (diffKind) {
      diffBuilder.add(line.from, line.from, new DiffStripeGutterMarker(diffKind));
    }
  }

  return {
    input,
    entries,
    statusMarkers: statusBuilder.finish(),
    diffMarkers: diffBuilder.finish(),
  };
}

export const setScriptGutterMarkersEffect =
  StateEffect.define<ScriptGutterLineInput>();

const EMPTY_GUTTER_INPUT: ScriptGutterLineInput = Object.freeze({});

export const scriptGutterStateField = StateField.define<GutterFieldState>({
  create: (state) => buildMarkerSets(state.doc, EMPTY_GUTTER_INPUT, state.sliceDoc()),
  update(value, tr) {
    let nextInput = value.input;
    let updated = false;
    for (const effect of tr.effects) {
      if (effect.is(setScriptGutterMarkersEffect)) {
        nextInput = effect.value;
        updated = true;
      }
    }
    if (updated) {
      return buildMarkerSets(tr.state.doc, nextInput, tr.state.sliceDoc());
    }
    if (tr.docChanged) {
      return {
        ...value,
        statusMarkers: value.statusMarkers.map(tr.changes),
        diffMarkers: value.diffMarkers.map(tr.changes),
      };
    }
    return value;
  },
});

const statusGutterExtension = gutter({
  class: "cm-fm-gutter-status",
  renderEmptyElements: false,
  markers: (view) => view.state.field(scriptGutterStateField).statusMarkers,
});

const diffStripeGutterExtension = gutter({
  class: "cm-fm-gutter-diff",
  renderEmptyElements: false,
  markers: (view) => view.state.field(scriptGutterStateField).diffMarkers,
});

const foldGutterExtension = foldGutter({
  markerDOM(open) {
    const el = document.createElement("span");
    el.className = "cm-fm-fold-chevron";
    el.textContent = open ? "▾" : "▸";
    el.title = open ? "Fold section" : "Unfold section";
    el.setAttribute("aria-label", open ? "Fold section" : "Unfold section");
    return el;
  },
});

/**
 * 4-column CodeMirror gutter matching ADR 0090 §5.2:
 *  1. Status column (`16px`): domain dot / Option-A protection ring / CST diagnostic
 *  2. Diff stripe (`3px`): added / modified / deleted / patched indicator
 *  3. Line numbers (`tabular-nums`)
 *  4. Fold chevron (`14px`)
 */
export function createScriptGutterExtension(
  initial: ScriptGutterLineInput = EMPTY_GUTTER_INPUT,
): Extension {
  return [
    scriptGutterStateField.init((state) =>
      buildMarkerSets(state.doc, initial, state.sliceDoc()),
    ),
    statusGutterExtension,
    diffStripeGutterExtension,
    lineNumbers(),
    foldGutterExtension,
  ];
}
