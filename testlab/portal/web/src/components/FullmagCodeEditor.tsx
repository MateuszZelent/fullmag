import { completionKeymap } from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  bracketMatching,
  foldGutter,
  foldKeymap,
  indentOnInput,
} from "@codemirror/language";
import { highlightSelectionMatches, openSearchPanel, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, Transaction } from "@codemirror/state";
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
  shouldEnableFullmagPythonDsl,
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
      return "Python · Fullmag DSL";
    case "typescript":
      return "TypeScript";
    case "tsx":
      return "TypeScript · JSX";
    case "javascript":
      return "JavaScript";
    case "jsx":
      return "JavaScript · JSX";
    case "text":
      return "Tekst";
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
  const preserveCrlf = useRef(value.includes("\r\n"));

  const languageCompartment = useMemo(() => new Compartment(), []);
  const readOnlyCompartment = useMemo(() => new Compartment(), []);
  const tabKeymapCompartment = useMemo(() => new Compartment(), []);
  const dslCompartment = useMemo(() => new Compartment(), []);
  const ariaCompartment = useMemo(() => new Compartment(), []);
  const [languageError, setLanguageError] = useState(false);
  const [lineWrap, setLineWrap] = useState(defaultLineWrap);
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const copied = copyState === "copied";
  useEffect(() => {
    if (copyState === "idle") return;
    const timer = setTimeout(() => setCopyState("idle"), copied ? 1600 : 6500);
    return () => clearTimeout(timer);
  }, [copied, copyState]);
  const contentAttributes = useMemo(() => EditorView.contentAttributes.of({
    "aria-label": ariaLabel ?? fileLabel ?? "Kod scenariusza",
    "aria-readonly": String(readOnly),
    "aria-multiline": "true",
    ...(id ? { id } : {}),
    tabindex: "0",
    spellcheck: "false",
  }), [ariaLabel, fileLabel, id, readOnly]);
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
        wrapController.extension,
        languageCompartment.of([]),
        dslCompartment.of([]),
        readOnlyCompartment.of([
          EditorState.readOnly.of(readOnly),
          EditorView.editable.of(!readOnly),
        ]),
        tabKeymapCompartment.of(readOnly ? [] : keymap.of([indentWithTab])),
        ariaCompartment.of(contentAttributes),
        keymap.of([
          ...defaultKeymap,
          ...historyKeymap,
          ...foldKeymap,
          ...completionKeymap,
          ...searchKeymap,
          {
            key: "Escape",
            run: (view) => {
              view.contentDOM.blur();
              return true;
            },
          },
        ]),
        EditorView.updateListener.of((update) => {
          if (applyingExternalRef.current || !update.docChanged) return;
          const text = update.state.sliceDoc();
          onChangeRef.current?.(preserveCrlf.current ? text.replaceAll("\n", "\r\n") : text);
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
    if (value.includes("\n")) preserveCrlf.current = value.includes("\r\n");
    if (view.state.sliceDoc() === value.replace(/\r\n?/g, "\n")) return;
    applyingExternalRef.current = true;
    try {
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: value },
        annotations: Transaction.addToHistory.of(false),
      });
    } finally {
      applyingExternalRef.current = false;
    }
  }, [value]);

  // A slow grammar import cannot override a newer file selection. The document,
  // focus, undo history and copy/save controls remain available while loading.
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    let active = true;
    setLanguageError(false);
    view.dispatch({ effects: languageCompartment.reconfigure([]) });
    void createLanguageExtension(language).then(extension => {
      if (active) view.dispatch({ effects: languageCompartment.reconfigure(extension) });
    }).catch(() => {
      if (active) setLanguageError(true);
    });
    return () => { active = false; };
  }, [language, languageCompartment]);

  const enablePythonDsl = useMemo(
    () =>
      shouldEnableFullmagPythonDsl(language) &&
      (!fileLabel || shouldEnableFullmagPythonDsl(fileLabel)),
    [fileLabel, language],
  );

  useEffect(() => {
    viewRef.current?.dispatch({
      effects: dslCompartment.reconfigure(enablePythonDsl
        ? [createCellsFoldExtension(), readOnly ? [] : createFullmagDslExtension()] : []),
    });
  }, [enablePythonDsl, readOnly, dslCompartment]);

  // Sync readOnly & Tab indentation compartments (keeps Tab free in readOnly mode)
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: [
        readOnlyCompartment.reconfigure([
          EditorState.readOnly.of(readOnly),
          EditorView.editable.of(!readOnly),
        ]),
        tabKeymapCompartment.reconfigure(readOnly ? [] : keymap.of([indentWithTab])),
      ],
    });
  }, [readOnly, readOnlyCompartment, tabKeymapCompartment]);

  // Sync aria attributes
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: ariaCompartment.reconfigure(contentAttributes),
    });
  }, [contentAttributes, ariaCompartment]);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setCopyState("copied");
    } catch {
      setCopyState("failed");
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
            <span aria-live="polite">{copied ? "Skopiowano" : "Kopiuj"}</span>
          </button>
        </div>
      </div>
      {languageError && (
        <div role="status" className="tl-cm-copy-error">Nie udało się wczytać kolorowania składni. Edycja tekstu nadal działa.</div>
      )}
      {copyState === "failed" && (
        <div className="tl-cm-copy-error" role="status">Brak dostępu do schowka. Zaznacz kod i skopiuj go ręcznie.</div>
      )}
      <div
        ref={hostRef}
        className="tl-cm-host"
        style={{ minHeight: `min(${minHeight}px, 43dvh)`, maxHeight: `min(${maxHeight}px, 65dvh)` }}
      />
    </div>
  );
}
