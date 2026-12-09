import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { Compartment, StateEffect, StateField, type Extension } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { tags } from "@lezer/highlight";

/**
 * Syntax highlighting mapped strictly to Catppuccin Mocha / Latte CSS custom
 * properties declared in `styles/control-room/theme.css` (ported from Control Room).
 */
export const fullmagEditorHighlightStyle = HighlightStyle.define([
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
      tags.standard(tags.variableName),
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
 * CodeMirror 6 structural & visual theme ported from Control Room's ScriptEditorModule.
 * Uses exclusively Fullmag CSS variables so Catppuccin Mocha & Latte switch instantaneously.
 */
export const fullmagEditorBaseTheme = EditorView.theme({
  "&": {
    height: "100%",
    backgroundColor: "var(--fm-editor-bg)",
    color: "var(--fm-text-primary)",
    fontFamily: "var(--fm-font-mono)",
    fontSize: "12.5px",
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
    padding: "8px 0",
    caretColor: "var(--fm-accent)",
  },
  ".cm-line": {
    padding: "0 12px 0 8px",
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
    padding: "0 8px 0 6px",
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
  ".cm-fm-cell-header": {
    color: "var(--fm-syntax-cell)",
    fontWeight: "600",
    borderTop: "1px solid var(--fm-border-subtle)",
  },
  ".cm-matchingBracket, .cm-nonmatchingBracket": {
    backgroundColor: "var(--fm-editor-selection)",
    outline: "1px solid color-mix(in srgb, var(--fm-accent) 45%, transparent)",
    borderRadius: "2px",
  },
  ".cm-selectionMatch": {
    backgroundColor: "color-mix(in srgb, var(--fm-accent) 16%, transparent)",
    borderRadius: "2px",
  },
  ".cm-panels": {
    backgroundColor: "var(--fm-editor-gutter)",
    color: "var(--fm-text-primary)",
    borderTop: "1px solid var(--fm-border-subtle)",
    borderBottom: "1px solid var(--fm-border-subtle)",
  },
  ".cm-search": {
    display: "flex",
    flexWrap: "wrap",
    alignItems: "center",
    gap: "6px",
    padding: "6px 10px",
    fontFamily: "var(--fm-font-ui)",
    fontSize: "12px",
  },
  ".cm-search input, .cm-search button": {
    fontSize: "12px",
    borderRadius: "var(--fm-radius-field)",
  },
  ".cm-textfield": {
    backgroundColor: "var(--fm-field-bg)",
    color: "var(--fm-text-primary)",
    border: "1px solid var(--fm-border-control)",
    padding: "3px 7px",
  },
  ".cm-button": {
    backgroundImage: "none",
    backgroundColor: "var(--fm-section-bg)",
    color: "var(--fm-text-primary)",
    border: "1px solid var(--fm-border-subtle)",
    padding: "3px 8px",
    cursor: "pointer",
  },
  ".cm-button:hover": {
    borderColor: "var(--fm-border-strong)",
  },
  ".cm-tooltip": {
    backgroundColor: "var(--fm-bg-overlay, var(--fm-raised-bg))",
    border: "1px solid var(--fm-border-default)",
    borderRadius: "var(--fm-radius-field)",
    boxShadow: "var(--fm-elevation-md)",
    color: "var(--fm-text-primary)",
    fontFamily: "var(--fm-font-ui)",
    fontSize: "12px",
    zIndex: "60",
  },
  ".cm-tooltip-autocomplete > ul": {
    fontFamily: "var(--fm-font-mono)",
    fontSize: "11.5px",
    maxHeight: "220px",
  },
  ".cm-tooltip-autocomplete ul li": {
    padding: "3px 8px",
  },
  ".cm-tooltip-autocomplete ul li[aria-selected]": {
    backgroundColor: "var(--fm-editor-selection)",
    color: "var(--fm-text-primary)",
  },
  ".cm-fm-hover-tooltip": {
    maxWidth: "360px",
    padding: "8px 10px",
    display: "flex",
    flexDirection: "column",
    gap: "4px",
  },
  ".cm-fm-hover-header": {
    display: "flex",
    alignItems: "baseline",
    justifyContent: "space-between",
    gap: "8px",
  },
  ".cm-fm-hover-title": {
    fontFamily: "var(--fm-font-mono)",
    fontWeight: "600",
    color: "var(--fm-accent-text, var(--fm-accent))",
  },
  ".cm-fm-hover-unit": {
    fontFamily: "var(--fm-font-mono)",
    fontSize: "11px",
    color: "var(--fm-syntax-constant)",
  },
  ".cm-fm-hover-signature": {
    fontFamily: "var(--fm-font-mono)",
    fontSize: "11px",
    color: "var(--fm-text-secondary)",
    whiteSpace: "pre-wrap",
  },
  ".cm-fm-hover-summary": {
    color: "var(--fm-text-primary)",
    lineHeight: "1.4",
    fontSize: "11.5px",
  },
});

export function createFullmagEditorTheme(): Extension {
  return [fullmagEditorBaseTheme, syntaxHighlighting(fullmagEditorHighlightStyle)];
}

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
