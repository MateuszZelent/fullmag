import { completionKeymap } from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  bracketMatching,
  foldGutter,
  foldKeymap,
  indentOnInput,
} from "@codemirror/language";
import { highlightSelectionMatches, openSearchPanel, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState } from "@codemirror/state";
import {
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import { Check, Copy, Search, WrapText } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { createCellsFoldExtension } from "../editor/cmCellsFold";
import { createFullmagDslExtension } from "../editor/cmFullmagDsl";
import {
  createLanguageExtension,
  type FullmagEditorLanguage,
} from "../editor/cmLanguages";
import { createFullmagEditorTheme, createLineWrapController } from "../editor/cmTheme";

export interface FullmagCodeEditorProps {
  readonly id?: string;
  readonly value: string;
  readonly onChange?: (nextValue: string) => void;
  readonly language: FullmagEditorLanguage;
  readonly readOnly?: boolean;
  readonly minHeight?: number;
  readonly maxHeight?: number;
  readonly ariaLabel?: string;
  readonly fileLabel?: string;
  readonly statusBadge?: string | null;
  readonly defaultLineWrap?: boolean;
  readonly testId?: string;
}

function languageDisplayLabel(language: FullmagEditorLanguage): string {
  switch (language) {
    case "mx3":
      return "MuMax3 (.mx3)";
    case "yaml":
      return "YAML";
    case "python":
    default:
      return "Python · Fullmag DSL";
  }
}

export function FullmagCodeEditor(props: FullmagCodeEditorProps) {
  const {
    id,
    value,
    onChange,
    language,
    readOnly = false,
    minHeight = 320,
    maxHeight = 560,
    ariaLabel,
    fileLabel,
    statusBadge,
    defaultLineWrap = true,
    testId,
  } = props;

  const hostRef = useRef<HTMLDivElement | null>(null);
  const viewRef = useRef<EditorView | null>(null);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const applyingExternalRef = useRef(false);

  const languageCompartment = useMemo(() => new Compartment(), []);
  const readOnlyCompartment = useMemo(() => new Compartment(), []);
  const dslCompartment = useMemo(() => new Compartment(), []);
  const ariaCompartment = useMemo(() => new Compartment(), []);
  const [lineWrap, setLineWrap] = useState(defaultLineWrap);
  const [copied, setCopied] = useState(false);
  const wrapController = useMemo(
    () => createLineWrapController(defaultLineWrap, (wrapped) => setLineWrap(wrapped)),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  );

  const lineCount = useMemo(() => (value ? value.split("\n").length : 1), [value]);

  // Mount CodeMirror 6 view once; reconfigure compartments dynamically.
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    const state = EditorState.create({
      doc: value,
      extensions: [
        lineNumbers(),
        highlightActiveLineGutter(),
        foldGutter(),
        history(),
        indentOnInput(),
        bracketMatching(),
        highlightActiveLine(),
        highlightSelectionMatches(),
        createFullmagEditorTheme(),
        createCellsFoldExtension(),
        wrapController.extension,
        languageCompartment.of(createLanguageExtension(language)),
        dslCompartment.of(language === "python" && !readOnly ? createFullmagDslExtension() : []),
        readOnlyCompartment.of([
          EditorState.readOnly.of(readOnly),
          EditorView.editable.of(!readOnly),
        ]),
        ariaCompartment.of(
          EditorView.contentAttributes.of({
            ...(ariaLabel ? { "aria-label": ariaLabel } : {}),
            ...(id ? { id } : {}),
            spellcheck: "false",
          }),
        ),
        keymap.of([
          indentWithTab,
          ...defaultKeymap,
          ...historyKeymap,
          ...foldKeymap,
          ...completionKeymap,
          ...searchKeymap,
        ]),
        EditorView.updateListener.of((update) => {
          if (applyingExternalRef.current || !update.docChanged) return;
          onChangeRef.current?.(update.state.sliceDoc());
        }),
      ],
    });

    const view = new EditorView({ state, parent: host });
    viewRef.current = view;

    return () => {
      view.destroy();
      viewRef.current = null;
    };
    // Intentionally mount once; all prop changes sync through compartments & targeted dispatches below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Sync external value changes without breaking user cursor/undo when text already matches.
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const current = view.state.sliceDoc();
    if (current === value) return;
    applyingExternalRef.current = true;
    try {
      view.dispatch({
        changes: { from: 0, to: current.length, insert: value },
      });
    } finally {
      applyingExternalRef.current = false;
    }
  }, [value]);

  // Sync language + Fullmag DSL autocomplete compartment
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: [
        languageCompartment.reconfigure(createLanguageExtension(language)),
        dslCompartment.reconfigure(language === "python" && !readOnly ? createFullmagDslExtension() : []),
      ],
    });
  }, [language, readOnly, languageCompartment, dslCompartment]);

  // Sync readOnly compartment
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: readOnlyCompartment.reconfigure([
        EditorState.readOnly.of(readOnly),
        EditorView.editable.of(!readOnly),
      ]),
    });
  }, [readOnly, readOnlyCompartment]);

  // Sync aria attributes
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: ariaCompartment.reconfigure(
        EditorView.contentAttributes.of({
          ...(ariaLabel ? { "aria-label": ariaLabel } : {}),
          ...(id ? { id } : {}),
          spellcheck: "false",
        }),
      ),
    });
  }, [ariaLabel, id, ariaCompartment]);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    } catch {
      // Clipboard API unavailable in restricted contexts.
    }
  };

  return (
    <div
      className={`tl-cm-shell ${readOnly ? "tl-cm-shell--readonly" : ""}`}
      data-testid={testId}
      data-editor-language={language}
      role="region"
      aria-label={ariaLabel ?? fileLabel ?? "Edytor kodu Fullmag"}
    >
      <div className="tl-cm-toolbar">
        <div className="tl-cm-toolbar__left">
          <span className="tl-cm-lang-badge">{languageDisplayLabel(language)}</span>
          {fileLabel ? <code className="tl-cm-file-label">{fileLabel}</code> : null}
          {statusBadge ? <span className="tl-pill tl-pill--warn">{statusBadge}</span> : null}
          {readOnly ? <span className="tl-pill tl-pill--muted">tylko do odczytu</span> : null}
        </div>
        <div className="tl-cm-toolbar__right">
          <span className="tl-cm-meta">{lineCount} lin.</span>
          <button
            type="button"
            className="tl-cm-tool-btn"
            title="Szukaj w kodzie (Ctrl+F)"
            onClick={() => {
              const view = viewRef.current;
              if (view) {
                view.focus();
                openSearchPanel(view);
              }
            }}
          >
            <Search size={12} aria-hidden="true" />
            <span>Szukaj</span>
          </button>
          <button
            type="button"
            className={`tl-cm-tool-btn ${lineWrap ? "tl-cm-tool-btn--active" : ""}`}
            aria-pressed={lineWrap}
            title="Przełącz zawijanie wierszy (Alt+Z)"
            onClick={() => {
              const view = viewRef.current;
              if (view) wrapController.toggleWrapped(view);
            }}
          >
            <WrapText size={12} aria-hidden="true" />
            <span>Zawijaj</span>
          </button>
          <button
            type="button"
            className="tl-cm-tool-btn"
            title="Kopiuj kod do schowka"
            onClick={() => void handleCopy()}
          >
            {copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
            <span>{copied ? "Skopiowano" : "Kopiuj"}</span>
          </button>
        </div>
      </div>
      <div
        ref={hostRef}
        className="tl-cm-host"
        style={{ minHeight, maxHeight }}
      />
    </div>
  );
}
