import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import {
  Compartment,
  StateEffect,
  StateField,
  type Extension,
  type Range,
} from "@codemirror/state";
import {
  Decoration,
  EditorView,
  keymap,
  type DecorationSet,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";

import {
  utf8ByteRangeToCm6Range,
  type ByteRange,
} from "./scriptEditorStore";

/**
 * Syntax highlighting mapped strictly to Catppuccin Mocha / Latte CSS custom
 * properties declared in `src/design/styles/theme.css`. Zero raw hex colors.
 */
export const scriptEditorHighlightStyle = HighlightStyle.define([
  {
    tag: [
      tags.keyword,
      tags.controlKeyword,
      tags.operatorKeyword,
      tags.definitionKeyword,
      tags.moduleKeyword,
    ],
    color: "var(--fm-syntax-keyword)",
    fontWeight: "var(--fm-font-weight-medium)",
  },
  {
    tag: [
      tags.function(tags.variableName),
      tags.function(tags.propertyName),
      tags.definition(tags.function(tags.variableName)),
    ],
    color: "var(--fm-syntax-function)",
  },
  {
    tag: [tags.string, tags.docString, tags.special(tags.string)],
    color: "var(--fm-syntax-string)",
  },
  {
    tag: [tags.number, tags.integer, tags.float],
    color: "var(--fm-syntax-number)",
  },
  {
    tag: [
      tags.bool,
      tags.null,
      tags.atom,
      tags.constant(tags.variableName),
      tags.className,
      tags.typeName,
    ],
    color: "var(--fm-syntax-constant)",
  },
  {
    tag: [tags.propertyName, tags.attributeName],
    color: "var(--fm-syntax-property)",
  },
  {
    tag: [tags.comment, tags.lineComment, tags.blockComment, tags.docComment],
    color: "var(--fm-syntax-comment)",
    fontStyle: "italic",
  },
  {
    tag: [
      tags.operator,
      tags.arithmeticOperator,
      tags.compareOperator,
      tags.logicOperator,
      tags.bitwiseOperator,
      tags.updateOperator,
      tags.derefOperator,
    ],
    color: "var(--fm-syntax-operator)",
  },
  {
    tag: [tags.meta, tags.annotation, tags.macroName],
    color: "var(--fm-syntax-decorator)",
  },
  {
    tag: [tags.self],
    color: "var(--fm-syntax-decorator)",
    fontStyle: "italic",
  },
  {
    tag: [tags.variableName],
    color: "var(--fm-text-primary)",
  },
  {
    tag: [tags.punctuation, tags.bracket, tags.paren, tags.squareBracket, tags.brace],
    color: "var(--fm-text-secondary)",
  },
]);

/**
 * CodeMirror 6 structural & visual theme using exclusively Fullmag CSS custom
 * properties. Deliberately omits glass blur filters on scrolling code surfaces
 * (`.cm-scroller`, `.cm-content`, `.cm-line`, `.cm-gutters`) and respects
 * `prefers-reduced-motion`.
 */
export const scriptEditorBaseTheme = EditorView.theme({
  "&": {
    height: "100%",
    backgroundColor: "var(--fm-editor-bg)",
    color: "var(--fm-text-primary)",
    fontFamily: "var(--fm-font-mono)",
    fontSize: "var(--fm-font-size-sm)",
    lineHeight: "1.55",
  },
  "&.cm-focused": {
    outline: "none",
  },
  ".cm-scroller": {
    fontFamily: "var(--fm-font-mono)",
    overflow: "auto",
  },
  ".cm-content": {
    padding: "var(--fm-space-2) 0",
    caretColor: "var(--fm-accent)",
  },
  ".cm-line": {
    padding: "0 var(--fm-space-3) 0 var(--fm-space-2)",
  },
  ".cm-cursor, .cm-dropCursor": {
    borderLeftColor: "var(--fm-accent)",
    borderLeftWidth: "2px",
  },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection":
    {
      backgroundColor: "var(--fm-editor-selection)",
    },
  ".cm-activeLine": {
    backgroundColor: "var(--fm-editor-active-line)",
  },
  ".cm-gutters": {
    backgroundColor: "var(--fm-editor-gutter)",
    color: "var(--fm-editor-gutter-text)",
    borderRight: "1px solid var(--fm-border-subtle)",
    userSelect: "none",
  },
  ".cm-activeLineGutter": {
    backgroundColor: "var(--fm-editor-active-line)",
    color: "var(--fm-text-primary)",
  },
  ".cm-lineNumbers .cm-gutterElement": {
    fontVariantNumeric: "tabular-nums",
    minWidth: "36px",
    padding: "0 var(--fm-space-2) 0 var(--fm-space-1)",
    textAlign: "right",
    color: "var(--fm-editor-gutter-text)",
  },
  ".cm-foldGutter .cm-gutterElement": {
    width: "14px",
    padding: "0",
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    cursor: "pointer",
    color: "var(--fm-editor-gutter-text)",
  },
  ".cm-foldGutter .cm-gutterElement:hover": {
    color: "var(--fm-text-primary)",
  },
  ".cm-fm-gutter-status": {
    width: "16px",
    minWidth: "16px",
  },
  ".cm-fm-gutter-status .cm-gutterElement": {
    padding: "0",
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
  },
  ".cm-fm-gutter-diff": {
    width: "3px",
    minWidth: "3px",
  },
  ".cm-fm-gutter-diff .cm-gutterElement": {
    padding: "0",
    display: "flex",
    alignItems: "stretch",
    justifyContent: "center",
  },
  ".cm-fm-cell-header": {
    color: "var(--fm-syntax-cell)",
    fontWeight: "var(--fm-font-weight-semibold)",
    borderTop: "1px solid var(--fm-border-subtle)",
  },
  ".cm-fm-diff-add": {
    backgroundColor: "var(--fm-editor-diff-add)",
  },
  ".cm-fm-diff-mod": {
    backgroundColor: "var(--fm-editor-diff-mod)",
  },
  ".cm-fm-diff-del-block": {
    backgroundColor: "var(--fm-editor-diff-del)",
    borderLeft: "2px solid var(--fm-danger)",
    color: "var(--fm-text-secondary)",
    fontFamily: "var(--fm-font-mono)",
    fontSize: "var(--fm-font-size-sm)",
    padding: "2px var(--fm-space-3)",
    whiteSpace: "pre",
    opacity: "0.9",
  },
  ".cm-fm-flash-range": {
    backgroundColor: "var(--fm-editor-flash)",
    borderRadius: "var(--fm-radius-xs)",
    transition: "background-color var(--fm-transition-normal)",
  },
  ".cm-tooltip": {
    backgroundColor: "var(--fm-bg-overlay)",
    border: "1px solid var(--fm-border-default)",
    borderRadius: "var(--fm-radius-md)",
    boxShadow: "var(--fm-shadow-md)",
    color: "var(--fm-text-primary)",
    fontFamily: "var(--fm-font-ui)",
    fontSize: "var(--fm-font-size-xs)",
  },
  ".cm-tooltip-autocomplete > ul": {
    fontFamily: "var(--fm-font-mono)",
    fontSize: "var(--fm-font-size-xs)",
  },
  ".cm-tooltip-autocomplete ul li[aria-selected]": {
    backgroundColor: "var(--fm-bg-selected)",
    color: "var(--fm-text-primary)",
  },
  ".cm-fm-hover-tooltip": {
    maxWidth: "360px",
    padding: "var(--fm-space-2) var(--fm-space-3)",
    display: "flex",
    flexDirection: "column",
    gap: "var(--fm-space-1)",
  },
  ".cm-fm-hover-header": {
    display: "flex",
    alignItems: "baseline",
    justifyContent: "space-between",
    gap: "var(--fm-space-2)",
  },
  ".cm-fm-hover-title": {
    fontFamily: "var(--fm-font-mono)",
    fontWeight: "var(--fm-font-weight-semibold)",
    color: "var(--fm-accent-text)",
  },
  ".cm-fm-hover-unit": {
    fontFamily: "var(--fm-font-mono)",
    fontSize: "var(--fm-font-size-xs)",
    color: "var(--fm-syntax-constant)",
  },
  ".cm-fm-hover-signature": {
    fontFamily: "var(--fm-font-mono)",
    fontSize: "var(--fm-font-size-xs)",
    color: "var(--fm-text-secondary)",
    whiteSpace: "pre-wrap",
  },
  ".cm-fm-hover-summary": {
    color: "var(--fm-text-primary)",
    lineHeight: "1.4",
  },
  "@media (prefers-reduced-motion: reduce)": {
    ".cm-fm-flash-range": {
      animation: "none",
      transition: "none",
    },
  },
});

export function createScriptEditorTheme(): Extension {
  return [
    scriptEditorBaseTheme,
    syntaxHighlighting(scriptEditorHighlightStyle),
  ];
}

// ============================================================================
// Line wrapping compartment (`Wrap: OFF` by default, `Alt+Z` toggle)
// ============================================================================

export const setLineWrapEffect = StateEffect.define<boolean>();

export const lineWrapEnabledField = StateField.define<boolean>({
  create: () => false,
  update(value, tr) {
    let next = value;
    for (const effect of tr.effects) {
      if (effect.is(setLineWrapEffect)) {
        next = effect.value;
      }
    }
    return next;
  },
});

export interface LineWrapController {
  readonly extension: Extension;
  readonly setWrapped: (view: EditorView, wrapped: boolean) => void;
  readonly toggleWrapped: (view: EditorView) => boolean;
}

export function createLineWrapController(
  initialWrap = false,
  onToggle?: (wrapped: boolean) => void,
): LineWrapController {
  const wrapCompartment = new Compartment();

  const setWrapped = (view: EditorView, wrapped: boolean): void => {
    view.dispatch({
      effects: [
        setLineWrapEffect.of(wrapped),
        wrapCompartment.reconfigure(wrapped ? EditorView.lineWrapping : []),
      ],
    });
    onToggle?.(wrapped);
  };

  const toggleWrapped = (view: EditorView): boolean => {
    const next = !view.state.field(lineWrapEnabledField);
    setWrapped(view, next);
    return next;
  };

  const extension: Extension = [
    lineWrapEnabledField.init(() => initialWrap),
    wrapCompartment.of(initialWrap ? EditorView.lineWrapping : []),
    keymap.of([
      {
        key: "Alt-z",
        preventDefault: true,
        run: (view) => {
          toggleWrapped(view);
          return true;
        },
      },
    ]),
  ];

  return { extension, setWrapped, toggleWrapped };
}

// ============================================================================
// Surgical-patch flash highlight decorations (respects reduced motion)
// ============================================================================

export const setFlashByteRangesEffect = StateEffect.define<readonly ByteRange[]>();

const flashMarkDecoration = Decoration.mark({ class: "cm-fm-flash-range" });

export const flashHighlightField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(decorations, tr) {
    let next = decorations.map(tr.changes);
    for (const effect of tr.effects) {
      if (effect.is(setFlashByteRangesEffect)) {
        const ranges = effect.value;
        if (ranges.length === 0) {
          next = Decoration.none;
          continue;
        }
        const docText = tr.state.sliceDoc();
        const marks: Range<Decoration>[] = [];
        for (const byteRange of ranges) {
          try {
            const { from, to } = utf8ByteRangeToCm6Range(docText, byteRange);
            if (from < to && to <= tr.state.doc.length) {
              marks.push(flashMarkDecoration.range(from, to));
            }
          } catch {
            // Ignore out-of-bounds or stale flash ranges cleanly.
          }
        }
        next = Decoration.set(marks, true);
      }
    }
    return next;
  },
  provide: (field) => EditorView.decorations.from(field),
});
