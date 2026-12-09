import { foldService, syntaxTree } from "@codemirror/language";
import type { EditorState, Extension, Range, Text } from "@codemirror/state";
import {
  Decoration,
  EditorView,
  ViewPlugin,
  type DecorationSet,
  type PluginValue,
  type ViewUpdate,
} from "@codemirror/view";

const PERCENT_CELL_PATTERN = /^\s*#\s*%%(?:\s+(.*))?$/;

export function isPercentCellHeaderLine(lineText: string): boolean {
  return PERCENT_CELL_PATTERN.test(lineText);
}

function findPercentCellFoldRange(
  state: EditorState,
  lineStart: number,
): { from: number; to: number } | null {
  const headerLine = state.doc.lineAt(lineStart);
  if (!isPercentCellHeaderLine(headerLine.text)) {
    return null;
  }

  let endLineNumber = state.doc.lines;
  for (let lineNumber = headerLine.number + 1; lineNumber <= state.doc.lines; lineNumber += 1) {
    if (isPercentCellHeaderLine(state.doc.line(lineNumber).text)) {
      endLineNumber = lineNumber - 1;
      break;
    }
  }

  if (endLineNumber <= headerLine.number) {
    return null;
  }

  const endLine = state.doc.line(endLineNumber);
  if (endLine.to <= headerLine.to) {
    return null;
  }
  return { from: headerLine.to, to: endLine.to };
}

function findMultilineArgListFoldRange(
  state: EditorState,
  lineStart: number,
  lineEnd: number,
): { from: number; to: number } | null {
  const tree = syntaxTree(state);
  let foldRange: { from: number; to: number } | null = null;

  tree.iterate({
    from: lineStart,
    to: lineEnd,
    enter(nodeRef) {
      if (foldRange !== null) return false;
      if (nodeRef.name === "ArgList") {
        const openPos = nodeRef.from;
        const closePos = nodeRef.to;
        if (openPos >= lineStart && openPos <= lineEnd && closePos > lineEnd + 1) {
          const openChar = state.doc.sliceString(openPos, openPos + 1);
          const closeChar = state.doc.sliceString(closePos - 1, closePos);
          if (openChar === "(" && closeChar === ")") {
            foldRange = { from: openPos + 1, to: closePos - 1 };
            return false;
          }
        }
      }
      return undefined;
    },
  });

  return foldRange;
}

export const percentCellsFoldService = foldService.of((state, lineStart, lineEnd) => {
  const cellRange = findPercentCellFoldRange(state, lineStart);
  if (cellRange !== null) {
    return cellRange;
  }
  return findMultilineArgListFoldRange(state, lineStart, lineEnd);
});

const cellHeaderLineDecoration = Decoration.line({
  class: "cm-fm-cell-header",
});

function buildCellHeaderDecorations(doc: Text): DecorationSet {
  const ranges: Range<Decoration>[] = [];
  for (let lineNumber = 1; lineNumber <= doc.lines; lineNumber += 1) {
    const line = doc.line(lineNumber);
    if (isPercentCellHeaderLine(line.text)) {
      ranges.push(cellHeaderLineDecoration.range(line.from));
    }
  }
  return Decoration.set(ranges, true);
}

class PercentCellHeaderPlugin implements PluginValue {
  decorations: DecorationSet;

  constructor(view: EditorView) {
    this.decorations = buildCellHeaderDecorations(view.state.doc);
  }

  update(update: ViewUpdate): void {
    if (update.docChanged) {
      this.decorations = buildCellHeaderDecorations(update.state.doc);
    }
  }
}

export const percentCellHeaderDecorationExtension = ViewPlugin.fromClass(PercentCellHeaderPlugin, {
  decorations: (plugin) => plugin.decorations,
});

export function createCellsFoldExtension(): Extension {
  return [percentCellsFoldService, percentCellHeaderDecorationExtension];
}
