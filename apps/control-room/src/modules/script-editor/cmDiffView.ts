import {
  StateEffect,
  StateField,
  type EditorState,
  type Extension,
  type Range,
  type Text,
} from "@codemirror/state";
import {
  Decoration,
  EditorView,
  WidgetType,
  type DecorationSet,
} from "@codemirror/view";

export type ScriptLineDiffKind = "added" | "modified" | "deleted";

export interface ScriptDiffHunk {
  readonly kind: ScriptLineDiffKind;
  /** 1-based start line in the base document (or insertion anchor when added). */
  readonly baseStartLine: number;
  readonly baseLines: readonly string[];
  /** 1-based start line in the current document (or anchor line when deleted). */
  readonly currentStartLine: number;
  readonly currentLines: readonly string[];
}

export interface ScriptDiffSummary {
  readonly lineStatuses: ReadonlyMap<number, ScriptLineDiffKind>;
  readonly hunks: readonly ScriptDiffHunk[];
  readonly addedCount: number;
  readonly modifiedCount: number;
  readonly deletedCount: number;
  readonly hasChanges: boolean;
}

export interface ScriptDiffConfig {
  readonly enabled: boolean;
  readonly baseText: string | null;
  readonly label?: string;
}

export interface ScriptDiffFieldState {
  readonly config: ScriptDiffConfig;
  readonly summary: ScriptDiffSummary;
  readonly decorations: DecorationSet;
}

const EMPTY_SUMMARY: ScriptDiffSummary = Object.freeze({
  lineStatuses: new Map<number, ScriptLineDiffKind>(),
  hunks: Object.freeze([]),
  addedCount: 0,
  modifiedCount: 0,
  deletedCount: 0,
  hasChanges: false,
});

const MAX_LCS_CELLS = 1_000_000;

function splitLines(text: string): string[] {
  if (text.length === 0) return [];
  return text.split(/\r?\n/);
}

interface RawOp {
  readonly type: "equal" | "delete" | "insert";
  readonly baseLine: number;
  readonly currentLine: number;
  readonly text: string;
}

function computeMiddleOps(
  baseMid: readonly string[],
  currMid: readonly string[],
  baseOffset: number,
  currOffset: number,
): RawOp[] {
  const m = baseMid.length;
  const n = currMid.length;
  if (m === 0 && n === 0) return [];
  if (m === 0) {
    return currMid.map((text, j) => ({
      type: "insert",
      baseLine: baseOffset + 1,
      currentLine: currOffset + j + 1,
      text,
    }));
  }
  if (n === 0) {
    return baseMid.map((text, i) => ({
      type: "delete",
      baseLine: baseOffset + i + 1,
      currentLine: currOffset + 1,
      text,
    }));
  }

  // Guard against quadratic memory/CPU on very large files by returning one
  // bounded replacement hunk over the already prefix/suffix-trimmed range.
  if (m * n > MAX_LCS_CELLS) {
    const ops: RawOp[] = [];
    for (let i = 0; i < m; i += 1) {
      ops.push({
        type: "delete",
        baseLine: baseOffset + i + 1,
        currentLine: currOffset + 1,
        text: baseMid[i]!,
      });
    }
    for (let j = 0; j < n; j += 1) {
      ops.push({
        type: "insert",
        baseLine: baseOffset + m + 1,
        currentLine: currOffset + j + 1,
        text: currMid[j]!,
      });
    }
    return ops;
  }

  const stride = n + 1;
  const dp = new Uint32Array((m + 1) * stride);
  for (let i = m - 1; i >= 0; i -= 1) {
    const rowOffset = i * stride;
    const nextRowOffset = (i + 1) * stride;
    const baseLineText = baseMid[i]!;
    for (let j = n - 1; j >= 0; j -= 1) {
      if (baseLineText === currMid[j]!) {
        dp[rowOffset + j] = dp[nextRowOffset + j + 1]! + 1;
      } else {
        const down = dp[nextRowOffset + j]!;
        const right = dp[rowOffset + j + 1]!;
        dp[rowOffset + j] = down >= right ? down : right;
      }
    }
  }

  const ops: RawOp[] = [];
  let i = 0;
  let j = 0;
  while (i < m && j < n) {
    if (baseMid[i] === currMid[j]) {
      ops.push({
        type: "equal",
        baseLine: baseOffset + i + 1,
        currentLine: currOffset + j + 1,
        text: currMid[j]!,
      });
      i += 1;
      j += 1;
    } else if (dp[(i + 1) * stride + j]! >= dp[i * stride + j + 1]!) {
      ops.push({
        type: "delete",
        baseLine: baseOffset + i + 1,
        currentLine: currOffset + j + 1,
        text: baseMid[i]!,
      });
      i += 1;
    } else {
      ops.push({
        type: "insert",
        baseLine: baseOffset + i + 1,
        currentLine: currOffset + j + 1,
        text: currMid[j]!,
      });
      j += 1;
    }
  }

  while (i < m) {
    ops.push({
      type: "delete",
      baseLine: baseOffset + i + 1,
      currentLine: currOffset + j + 1,
      text: baseMid[i]!,
    });
    i += 1;
  }
  while (j < n) {
    ops.push({
      type: "insert",
      baseLine: baseOffset + i + 1,
      currentLine: currOffset + j + 1,
      text: currMid[j]!,
    });
    j += 1;
  }

  return ops;
}

/**
 * Pure LCS line diff comparing a base snapshot (`S2_applied` or `disk_source`)
 * against the live editor buffer, producing gutter statuses and inline diff hunks.
 */
export function computeLineDiff(
  baseText: string,
  currentText: string,
): ScriptDiffSummary {
  if (baseText === currentText) {
    return EMPTY_SUMMARY;
  }

  const baseLines = splitLines(baseText);
  const currLines = splitLines(currentText);

  let prefix = 0;
  const maxPrefix = Math.min(baseLines.length, currLines.length);
  while (prefix < maxPrefix && baseLines[prefix] === currLines[prefix]) {
    prefix += 1;
  }

  let suffix = 0;
  const maxSuffix = Math.min(
    baseLines.length - prefix,
    currLines.length - prefix,
  );
  while (
    suffix < maxSuffix &&
    baseLines[baseLines.length - 1 - suffix] ===
      currLines[currLines.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const baseMid = baseLines.slice(prefix, baseLines.length - suffix);
  const currMid = currLines.slice(prefix, currLines.length - suffix);
  if (baseMid.length === 0 && currMid.length === 0) {
    return EMPTY_SUMMARY;
  }

  const ops = computeMiddleOps(baseMid, currMid, prefix, prefix);
  const hunks: ScriptDiffHunk[] = [];
  const lineStatuses = new Map<number, ScriptLineDiffKind>();
  let addedCount = 0;
  let modifiedCount = 0;
  let deletedCount = 0;

  let index = 0;
  while (index < ops.length) {
    if (ops[index]!.type === "equal") {
      index += 1;
      continue;
    }

    const delLines: string[] = [];
    const insLines: string[] = [];
    let baseStart = ops[index]!.baseLine;
    let currStart = ops[index]!.currentLine;
    let sawDelete = false;
    let sawInsert = false;

    while (index < ops.length && ops[index]!.type !== "equal") {
      const op = ops[index]!;
      if (op.type === "delete") {
        if (!sawDelete) {
          baseStart = op.baseLine;
          sawDelete = true;
        }
        delLines.push(op.text);
      } else {
        if (!sawInsert) {
          currStart = op.currentLine;
          sawInsert = true;
        }
        insLines.push(op.text);
      }
      index += 1;
    }

    if (delLines.length > 0 && insLines.length > 0) {
      hunks.push({
        kind: "modified",
        baseStartLine: baseStart,
        baseLines: delLines,
        currentStartLine: currStart,
        currentLines: insLines,
      });
      for (let k = 0; k < insLines.length; k += 1) {
        lineStatuses.set(currStart + k, "modified");
      }
      modifiedCount += insLines.length;
    } else if (insLines.length > 0) {
      hunks.push({
        kind: "added",
        baseStartLine: baseStart,
        baseLines: [],
        currentStartLine: currStart,
        currentLines: insLines,
      });
      for (let k = 0; k < insLines.length; k += 1) {
        lineStatuses.set(currStart + k, "added");
      }
      addedCount += insLines.length;
    } else if (delLines.length > 0) {
      hunks.push({
        kind: "deleted",
        baseStartLine: baseStart,
        baseLines: delLines,
        currentStartLine: currStart,
        currentLines: [],
      });
      const anchorLine = Math.max(
        1,
        Math.min(currStart, Math.max(1, currLines.length)),
      );
      if (!lineStatuses.has(anchorLine)) {
        lineStatuses.set(anchorLine, "deleted");
      }
      deletedCount += delLines.length;
    }
  }

  return {
    lineStatuses,
    hunks,
    addedCount,
    modifiedCount,
    deletedCount,
    hasChanges: hunks.length > 0,
  };
}

export class DeletedLinesWidget extends WidgetType {
  readonly lines: readonly string[];
  readonly label: string | undefined;

  constructor(lines: readonly string[], label?: string) {
    super();
    this.lines = lines;
    this.label = label;
  }

  eq(other: WidgetType): boolean {
    if (!(other instanceof DeletedLinesWidget)) return false;
    if (other.label !== this.label || other.lines.length !== this.lines.length) {
      return false;
    }
    return other.lines.every((line, idx) => line === this.lines[idx]);
  }

  toDOM(): HTMLElement {
    const container = document.createElement("div");
    container.className = "cm-fm-diff-del-block";
    container.setAttribute("role", "note");
    container.setAttribute(
      "aria-label",
      this.label
        ? `Removed lines from ${this.label}`
        : "Removed lines from base script",
    );
    container.dataset.deletedLineCount = String(this.lines.length);
    container.textContent = this.lines.map((line) => `- ${line}`).join("\n");
    return container;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

const addedLineDecoration = Decoration.line({ class: "cm-fm-diff-add" });
const modifiedLineDecoration = Decoration.line({ class: "cm-fm-diff-mod" });

function buildDiffDecorations(
  doc: Text,
  summary: ScriptDiffSummary,
  label?: string,
): DecorationSet {
  if (!summary.hasChanges) {
    return Decoration.none;
  }

  const ranges: Range<Decoration>[] = [];
  for (const hunk of summary.hunks) {
    if (hunk.kind === "added" || hunk.kind === "modified") {
      const lineDeco =
        hunk.kind === "added" ? addedLineDecoration : modifiedLineDecoration;
      for (let offset = 0; offset < hunk.currentLines.length; offset += 1) {
        const lineNum = hunk.currentStartLine + offset;
        if (lineNum >= 1 && lineNum <= doc.lines) {
          ranges.push(lineDeco.range(doc.line(lineNum).from));
        }
      }
      if (hunk.kind === "modified" && hunk.baseLines.length > 0) {
        const anchorLineNum = Math.max(
          1,
          Math.min(hunk.currentStartLine, doc.lines),
        );
        const anchorPos = doc.line(anchorLineNum).from;
        ranges.push(
          Decoration.widget({
            widget: new DeletedLinesWidget(hunk.baseLines, label),
            block: true,
            side: -1,
          }).range(anchorPos),
        );
      }
    } else if (hunk.kind === "deleted" && hunk.baseLines.length > 0) {
      const isAfterEnd = hunk.currentStartLine > doc.lines;
      const anchorLineNum = Math.max(
        1,
        Math.min(hunk.currentStartLine, doc.lines),
      );
      const anchorLine = doc.line(anchorLineNum);
      ranges.push(
        Decoration.widget({
          widget: new DeletedLinesWidget(hunk.baseLines, label),
          block: true,
          side: isAfterEnd ? 1 : -1,
        }).range(isAfterEnd ? anchorLine.to : anchorLine.from),
      );
    }
  }

  return Decoration.set(ranges, true);
}

function recomputeDiffFieldState(
  doc: Text,
  config: ScriptDiffConfig,
): ScriptDiffFieldState {
  if (!config.enabled || config.baseText === null) {
    return {
      config,
      summary: EMPTY_SUMMARY,
      decorations: Decoration.none,
    };
  }
  const summary = computeLineDiff(config.baseText, doc.toString());
  const decorations = buildDiffDecorations(doc, summary, config.label);
  return { config, summary, decorations };
}

export const setScriptDiffEffect = StateEffect.define<ScriptDiffConfig>();

const DEFAULT_DIFF_CONFIG: ScriptDiffConfig = Object.freeze({
  enabled: false,
  baseText: null,
});

export const scriptDiffField = StateField.define<ScriptDiffFieldState>({
  create: () => ({
    config: DEFAULT_DIFF_CONFIG,
    summary: EMPTY_SUMMARY,
    decorations: Decoration.none,
  }),
  update(value, tr) {
    let nextConfig = value.config;
    let configChanged = false;
    for (const effect of tr.effects) {
      if (effect.is(setScriptDiffEffect)) {
        nextConfig = effect.value;
        configChanged = true;
      }
    }
    if (!configChanged && !tr.docChanged) {
      return value;
    }
    if (!nextConfig.enabled || nextConfig.baseText === null) {
      return configChanged
        ? {
            config: nextConfig,
            summary: EMPTY_SUMMARY,
            decorations: Decoration.none,
          }
        : value;
    }
    return recomputeDiffFieldState(tr.state.doc, nextConfig);
  },
  provide: (field) =>
    EditorView.decorations.from(field, (state) => state.decorations),
});

export function getScriptDiffState(state: EditorState): ScriptDiffFieldState {
  return state.field(scriptDiffField, false) ?? {
    config: DEFAULT_DIFF_CONFIG,
    summary: EMPTY_SUMMARY,
    decorations: Decoration.none,
  };
}

export function createScriptDiffExtension(
  initialConfig: ScriptDiffConfig = DEFAULT_DIFF_CONFIG,
): Extension {
  return scriptDiffField.init((state) =>
    recomputeDiffFieldState(state.doc, initialConfig),
  );
}
