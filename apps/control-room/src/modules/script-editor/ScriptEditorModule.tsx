"use client";

import { completionKeymap } from "@codemirror/autocomplete";
import {
  defaultKeymap,
  history,
  historyKeymap,
  isolateHistory,
} from "@codemirror/commands";
import { python } from "@codemirror/lang-python";
import {
  bracketMatching,
  foldable,
  foldedRanges,
  foldEffect,
  foldKeymap,
  indentOnInput,
  unfoldEffect,
} from "@codemirror/language";
import { highlightSelectionMatches, searchKeymap } from "@codemirror/search";
import {
  Compartment,
  EditorState,
  Prec,
  StateEffect,
  StateField,
  Text,
  Transaction,
  type Range,
} from "@codemirror/state";
import {
  Decoration,
  EditorView,
  keymap,
  type DecorationSet,
} from "@codemirror/view";
import {
  AlertTriangle,
  Check,
  FileCode2,
  GitCompare,
  Lock,
  Play,
  Save,
  WrapText,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import { isScriptCursorSelectionKind } from "@/kernel/selection/selectionTypes";
import { registerTestHookCodeMirrorView } from "@/kernel/testing/installFullmagTestHooks";
import type { ModuleProps } from "@/kernel/types";
import { Button } from "@/shared/ui/Button";
import { cn } from "@/shared/utils/className";

import { createCellsFoldExtension } from "./cmCellsFold";
import {
  createScriptDiffExtension,
  getScriptDiffState,
  setScriptDiffEffect,
} from "./cmDiffView";
import { createDslAutocompleteExtension } from "./cmDslAutocomplete";
import {
  createScriptGutterExtension,
  setScriptGutterMarkersEffect,
  type ScriptGutterLineInput,
} from "./cmGutter";
import {
  createLineWrapController,
  createScriptEditorTheme,
  flashHighlightField,
  lineWrapEnabledField,
  setFlashByteRangesEffect,
} from "./cmTheme";
import { ScriptEditorBannerStack } from "./ScriptEditorBannerStack";
import {
  buildScriptCursorSelection,
  resolveEntityScriptSpan,
} from "./scriptCursorBridge";
import {
  invokeScriptApplyToScene,
  invokeScriptKeepBuffer,
  invokeScriptReloadFromDisk,
  invokeScriptReviewUnpatched,
  invokeScriptSaveToDisk,
  invokeScriptSyncUnpatched,
  type ScriptEditorActionResult,
  type ScriptEditorHostActions,
} from "./scriptEditorHostActions";
import {
  cm6PosToUtf8ByteOffset,
  rawUtf16EditsToCm6Edits,
  scriptEditorStore,
  useScriptEditorState,
  utf8ByteRangeToCm6Range,
  type ByteRange,
  type ScriptDiffMode,
  type ScriptMaterialCatalogItem,
  type ScriptOrigin,
  type ScriptSyncState,
} from "./scriptEditorStore";

export interface ScriptEditorModuleProps extends Partial<ModuleProps> {
  readonly hostActions?: ScriptEditorHostActions;
  readonly onCursorChange?: (cursorByteOffset: number) => void;
  readonly className?: string;
}

interface ActiveEditorDelegate {
  applyToScene: () => Promise<ScriptEditorActionResult>;
  saveToDisk: () => Promise<ScriptEditorActionResult>;
  onCursorChange: ((cursorByteOffset: number) => void) | undefined;
  publishCursorSelection: (cursorByteOffset: number, immediate: boolean) => void;
  isApplyingExternalSync: () => boolean;
}

const defaultEditorDelegate: ActiveEditorDelegate = {
  applyToScene: () => invokeScriptApplyToScene(),
  saveToDisk: () => invokeScriptSaveToDisk("session_script"),
  onCursorChange: undefined,
  publishCursorSelection: () => undefined,
  isApplyingExternalSync: () => false,
};

let activeEditorDelegate: ActiveEditorDelegate = defaultEditorDelegate;

const setPassiveHighlightEffect = StateEffect.define<ByteRange | null>();
const passiveHighlightLineDeco = Decoration.line({
  class: "cm-fm-passive-highlight",
});

const passiveHighlightField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(decorations, tr) {
    let next = decorations.map(tr.changes);
    for (const effect of tr.effects) {
      if (effect.is(setPassiveHighlightEffect)) {
        const range = effect.value;
        if (!range) {
          next = Decoration.none;
          continue;
        }
        const docText = tr.state.sliceDoc();
        try {
          const { from, to } = utf8ByteRangeToCm6Range(docText, range);
          const startLine = tr.state.doc.lineAt(
            Math.max(0, Math.min(from, tr.state.doc.length)),
          ).number;
          const endLine = tr.state.doc.lineAt(
            Math.max(0, Math.min(Math.max(from, to), tr.state.doc.length)),
          ).number;
          const lineDecos: Range<Decoration>[] = [];
          for (let ln = startLine; ln <= endLine; ln += 1) {
            lineDecos.push(passiveHighlightLineDeco.range(tr.state.doc.line(ln).from));
          }
          next = Decoration.set(lineDecos, true);
        } catch {
          next = Decoration.none;
        }
      }
    }
    return next;
  },
  provide: (field) => EditorView.decorations.from(field),
});

/**
 * Stateless Compartment-backed wrap controller shared across remounts so
 * restored `EditorState` instances keep `Alt+Z` and toolbar wrap controls bound
 * to the exact same Compartment identity (ADR 0070).
 */
const editorWrapController = createLineWrapController(false, (wrapped) => {
  scriptEditorStore.setLineWrap(wrapped);
});

/**
 * Shared Compartment for `EditorState.lineSeparator` so hydrating a CRLF file
 * into an already-mounted editor (or across ADR 0070 remounts) preserves exact
 * `\r\n` vs `\n` line endings without losing CodeMirror state.
 */
const editorLineSeparatorCompartment = new Compartment();

function scriptDisplayName(scriptPath: string): string {
  const trimmed = scriptPath.trim();
  if (!trimmed) return "Untitled script";
  const normalized = trimmed.replace(/\\/g, "/");
  const lastSlash = normalized.lastIndexOf("/");
  return lastSlash >= 0 ? normalized.slice(lastSlash + 1) : normalized;
}

function originBadgeLabel(origin: ScriptOrigin): string {
  switch (origin) {
    case "user_file":
      return "User file";
    case "generated":
      return "Generated";
    case "project":
      return "Project";
    case "none":
      return "Scratch";
  }
}

function syncStateLabel(syncState: ScriptSyncState): string {
  switch (syncState) {
    case "IN_SYNC":
      return "In sync";
    case "BUFFER_AHEAD":
      return "Buffer ahead";
    case "SCENE_AHEAD":
      return "Scene ahead";
    case "SCENE_AHEAD_UNPATCHED":
      return "Unpatched drift";
    case "DIVERGED":
      return "Diverged";
  }
}

function resolveDiffBase(
  diffMode: ScriptDiffMode,
  appliedSource: string,
  diskSource: string | null,
): { readonly enabled: boolean; readonly baseText: string | null; readonly label?: string } {
  if (diffMode === "applied") {
    return { enabled: true, baseText: appliedSource, label: "S2_applied" };
  }
  if (diffMode === "disk") {
    return {
      enabled: diskSource !== null,
      baseText: diskSource,
      label: "disk",
    };
  }
  return { enabled: false, baseText: null };
}

function buildEditorExtensions(
  initialGutter: ScriptGutterLineInput,
  initialDiff: { readonly enabled: boolean; readonly baseText: string | null; readonly label?: string },
  useCrlf: boolean,
) {
  return [
    editorLineSeparatorCompartment.of(
      useCrlf ? EditorState.lineSeparator.of("\r\n") : [],
    ),
    python(),
    history({
      joinToEvent: (tr, isAdjacent) =>
        isAdjacent || tr.isUserEvent("input.type.inspector.patch"),
    }),
    indentOnInput(),
    bracketMatching(),
    highlightSelectionMatches(),
    createScriptEditorTheme(),
    editorWrapController.extension,
    flashHighlightField,
    passiveHighlightField,
    createCellsFoldExtension(),
    createScriptGutterExtension(initialGutter),
    createScriptDiffExtension(initialDiff),
    createDslAutocompleteExtension(
      () => scriptEditorStore.getSnapshot().dslSchema,
      () => scriptEditorStore.getSnapshot().materialLibraryEntries,
    ),
    Prec.high(
      keymap.of([
        {
          key: "Mod-Enter",
          preventDefault: true,
          run: () => {
            void activeEditorDelegate.applyToScene();
            return true;
          },
        },
        {
          key: "Mod-s",
          preventDefault: true,
          run: () => {
            void activeEditorDelegate.saveToDisk();
            return true;
          },
        },
      ]),
    ),
    keymap.of([
      ...defaultKeymap,
      ...historyKeymap,
      ...foldKeymap,
      ...completionKeymap,
      ...searchKeymap,
    ]),
    EditorView.updateListener.of((update) => {
      if (activeEditorDelegate.isApplyingExternalSync()) return;
      const isPointerSelect = update.transactions.some((tr) =>
        tr.isUserEvent("select.pointer"),
      );
      if (update.docChanged) {
        const nextText = update.state.sliceDoc();
        const cursorByteOffset = cm6PosToUtf8ByteOffset(
          nextText,
          update.state.selection.main.head,
        );
        scriptEditorStore.dispatchBufferEdit(nextText, { cursorByteOffset });
        activeEditorDelegate.onCursorChange?.(cursorByteOffset);
        if (update.view.hasFocus) {
          activeEditorDelegate.publishCursorSelection(cursorByteOffset, false);
        }
      } else if (update.selectionSet) {
        const docText = update.state.sliceDoc();
        const cursorByteOffset = cm6PosToUtf8ByteOffset(
          docText,
          update.state.selection.main.head,
        );
        scriptEditorStore.setCursorByteOffset(cursorByteOffset);
        activeEditorDelegate.onCursorChange?.(cursorByteOffset);
        // Review Focus #1: only publish ScriptCursorSelectionRef when CodeMirror
        // itself owns focus — passive 3D/Explorer reveals never echo back.
        if (update.view.hasFocus) {
          activeEditorDelegate.publishCursorSelection(
            cursorByteOffset,
            isPointerSelect,
          );
        }
      }
    }),
  ];
}

export function ScriptEditorModule({
  kernel,
  moduleId,
  slotId,
  hostActions,
  onCursorChange,
  className,
}: ScriptEditorModuleProps) {
  const editorContainerRef = useRef<HTMLDivElement | null>(null);
  const editorViewRef = useRef<EditorView | null>(null);
  const applyingExternalSyncRef = useRef(false);
  const cursorPublishTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const lastAppliedInspectorPatchSeqRef = useRef(0);
  const lastHandledNavSeqRef = useRef(0);
  const lastHandledFoldSeqRef = useRef(0);
  const prevDiffModeRef = useRef<ScriptDiffMode>("off");

  const scriptPath = useScriptEditorState((state) => state.scriptPath);
  const origin = useScriptEditorState((state) => state.origin);
  const bufferSource = useScriptEditorState((state) => state.bufferSource);
  const appliedSource = useScriptEditorState((state) => state.appliedSource);
  const diskSource = useScriptEditorState((state) => state.diskSource);
  const syncState = useScriptEditorState((state) => state.syncState);
  const diskWritePolicy = useScriptEditorState((state) => state.diskWritePolicy);
  const diskConflict = useScriptEditorState((state) => state.diskConflict);
  const diskSha256 = useScriptEditorState((state) => state.diskSha256);
  const appliedSourceSha256 = useScriptEditorState((state) => state.appliedSourceSha256);
  const unpatchedItems = useScriptEditorState((state) => state.unpatchedItems);
  const runLocked = useScriptEditorState((state) => state.runLocked);
  const runLockedReason = useScriptEditorState((state) => state.runLockedReason);
  const unsavedToDisk = useScriptEditorState((state) => state.unsavedToDisk);
  const lineWrap = useScriptEditorState((state) => state.lineWrap);
  const diffMode = useScriptEditorState((state) => state.diffMode);
  const analysis = useScriptEditorState((state) => state.analysis);
  const bindings = useScriptEditorState((state) => state.bindings);
  const flashRanges = useScriptEditorState((state) => state.flashRanges);
  const flashSequence = useScriptEditorState((state) => state.flashSequence);
  const navigationRequest = useScriptEditorState((state) => state.navigationRequest);
  const foldToggleRequest = useScriptEditorState((state) => state.foldToggleRequest);
  const pendingInspectorPatches = useScriptEditorState(
    (state) => state.pendingInspectorPatches,
  );

  const [isApplying, setIsApplying] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [isResolvingConflict, setIsResolvingConflict] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  // Lazily hydrate Material Library ONLY when the Script Editor panel is mounted,
  // avoiding extra GET requests on non-script views while powering `fm.materials.*`
  // autocomplete and the Script Command Inspector Material Library picker.
  useEffect(() => {
    const workspaceApi = kernel?.api?.workspace;
    if (
      !workspaceApi ||
      typeof workspaceApi.listMaterials !== "function" ||
      scriptEditorStore.getSnapshot().materialLibraryEntries.length > 0
    ) {
      return;
    }
    const controller = new AbortController();
    void workspaceApi
      .listMaterials({ signal: controller.signal })
      .then((data) => {
        if (controller.signal.aborted || !data || typeof data !== "object") {
          return;
        }
        const projected: ScriptMaterialCatalogItem[] = [];
        for (const entry of data.entries ?? []) {
          const builtinFamily = entry.id.startsWith("builtin:")
            ? entry.id.slice("builtin:".length)
            : null;
          projected.push({
            id: entry.id,
            name: entry.name,
            summary: entry.summary ?? null,
            kind: entry.kind,
            materialClass: entry.material_class ?? null,
            family: builtinFamily,
            version: builtinFamily ? "v1" : null,
            pythonRef: builtinFamily
              ? `fm.materials.builtins.${builtinFamily}`
              : null,
            properties: (entry.properties ?? {}) as Record<string, unknown>,
          });
        }
        for (const published of data.versions ?? []) {
          if (published.archived) continue;
          const ver = published.source?.version;
          const family = ver?.family ?? null;
          const version = ver?.version ?? null;
          projected.push({
            id: published.source.catalog_id,
            name: published.display_name || published.source.name,
            summary: null,
            kind: "published",
            materialClass: published.source.material_class ?? null,
            family,
            version,
            pythonRef:
              family && version ? `fm.materials.${family}.${version}` : null,
            properties: (published.source.properties ?? {}) as Record<
              string,
              unknown
            >,
          });
        }
        scriptEditorStore.setMaterialLibraryEntries(projected);
      })
      .catch(() => {
        // Non-fatal: editor continues cleanly if workspace catalog is unavailable.
      });
    return () => {
      controller.abort();
    };
  }, [kernel?.api]);

  const publishCursorSelection = useCallback(
    (cursorByteOffset: number, immediate: boolean) => {
      if (!kernel?.selection) return;
      if (cursorPublishTimerRef.current !== null) {
        clearTimeout(cursorPublishTimerRef.current);
        cursorPublishTimerRef.current = null;
      }
      const emit = () => {
        const snapshot = scriptEditorStore.getSnapshot();
        const nextSelection = buildScriptCursorSelection(
          snapshot,
          cursorByteOffset,
        );
        kernel.selection.set(nextSelection, "script-editor");
      };
      if (immediate) {
        emit();
      } else {
        cursorPublishTimerRef.current = setTimeout(() => {
          cursorPublishTimerRef.current = null;
          emit();
        }, 30);
      }
    },
    [kernel],
  );

  const handleApplyToScene = useCallback(async (): Promise<ScriptEditorActionResult> => {
    setIsApplying(true);
    setActionError(null);
    try {
      const result = await invokeScriptApplyToScene(hostActions?.applyToScene);
      if (result.status === "failed" && result.message) {
        setActionError(result.message);
      }
      return result;
    } finally {
      setIsApplying(false);
    }
  }, [hostActions?.applyToScene]);

  const handleSaveToDisk = useCallback(
    async (
      target: "session_script" | "managed_copy" = "session_script",
    ): Promise<ScriptEditorActionResult> => {
      setIsSaving(true);
      setActionError(null);
      try {
        const result = await invokeScriptSaveToDisk(target, hostActions?.saveToDisk);
        if (result.status === "failed" && result.message) {
          setActionError(result.message);
        }
        return result;
      } finally {
        setIsSaving(false);
      }
    },
    [hostActions?.saveToDisk],
  );

  const handleCompareDiskDiff = useCallback(() => {
    scriptEditorStore.setDiffMode("disk");
  }, []);

  const handleReloadFromDisk = useCallback(async () => {
    setIsResolvingConflict(true);
    setActionError(null);
    try {
      const result = await invokeScriptReloadFromDisk(hostActions?.reloadFromDisk);
      if (result.status === "failed" && result.message) {
        setActionError(result.message);
      }
    } finally {
      setIsResolvingConflict(false);
    }
  }, [hostActions?.reloadFromDisk]);

  const handleKeepBuffer = useCallback(async () => {
    setIsResolvingConflict(true);
    setActionError(null);
    try {
      const result = await invokeScriptKeepBuffer(hostActions?.keepBuffer);
      if (result.status === "failed" && result.message) {
        setActionError(result.message);
      }
    } finally {
      setIsResolvingConflict(false);
    }
  }, [hostActions?.keepBuffer]);

  const handleReviewUnpatched = useCallback(() => {
    invokeScriptReviewUnpatched(hostActions?.reviewUnpatchedInScript);
  }, [hostActions?.reviewUnpatchedInScript]);

  const handleSyncUnpatched = useCallback(async () => {
    setIsApplying(true);
    setActionError(null);
    try {
      const result = await invokeScriptSyncUnpatched(hostActions?.syncUnpatchedScript);
      if (result.status === "failed" && result.message) {
        setActionError(result.message);
      }
    } finally {
      setIsApplying(false);
    }
  }, [hostActions?.syncUnpatchedScript]);

  const handleToggleWrap = useCallback(() => {
    const view = editorViewRef.current;
    if (view) {
      editorWrapController.toggleWrapped(view);
      return;
    }
    scriptEditorStore.toggleLineWrap();
  }, []);

  const handleToggleDiff = useCallback(() => {
    const current = scriptEditorStore.getSnapshot();
    if (current.diffMode !== "off") {
      scriptEditorStore.setDiffMode("off");
    } else if (current.diskConflict && current.diskSource !== null) {
      scriptEditorStore.setDiffMode("disk");
    } else {
      scriptEditorStore.setDiffMode("applied");
    }
  }, []);

  // Keep the module-level delegate pointing to the current mounted callbacks.
  useEffect(() => {
    const delegate: ActiveEditorDelegate = {
      applyToScene: handleApplyToScene,
      saveToDisk: handleSaveToDisk,
      onCursorChange,
      publishCursorSelection,
      isApplyingExternalSync: () => applyingExternalSyncRef.current,
    };
    activeEditorDelegate = delegate;
    return () => {
      if (cursorPublishTimerRef.current !== null) {
        clearTimeout(cursorPublishTimerRef.current);
        cursorPublishTimerRef.current = null;
      }
      if (activeEditorDelegate === delegate) {
        activeEditorDelegate = defaultEditorDelegate;
      }
    };
  }, [handleApplyToScene, handleSaveToDisk, onCursorChange, publishCursorSelection]);

  // Mount CodeMirror 6 on client only (SSR-safe) and preserve EditorState across
  // center-tab unmount/remount cycles (ADR 0070).
  useEffect(() => {
    const container = editorContainerRef.current;
    if (!container) return;

    const initial = scriptEditorStore.getSnapshot();
    const savedState = scriptEditorStore.getSavedEditorState();
    const canRestoreSaved =
      savedState !== null && savedState.sliceDoc() === initial.bufferSource;

    const initialDiff = resolveDiffBase(
      initial.diffMode,
      initial.appliedSource,
      initial.diskSource,
    );
    const initialGutter: ScriptGutterLineInput = {
      diagnostics: initial.analysis?.diagnostics,
      commands: initial.analysis?.commands,
      bindings: initial.bindings,
    };

    const useCrlf = initial.bufferSource.includes("\r\n");
    const state = canRestoreSaved
      ? savedState
      : EditorState.create({
          doc: Text.of(initial.bufferSource.split(/\r\n|\n/)),
          extensions: buildEditorExtensions(initialGutter, initialDiff, useCrlf),
        });

    const view = new EditorView({ state, parent: container });
    editorViewRef.current = view;
    lastAppliedInspectorPatchSeqRef.current = initial.lastInspectorPatch?.seq ?? 0;
    if (initial.lastInspectorPatch && initial.pendingInspectorPatches.length > 0) {
      scriptEditorStore.acknowledgeInspectorPatchesUpTo(initial.lastInspectorPatch.seq);
    }

    if (view.state.field(lineWrapEnabledField) !== initial.lineWrap) {
      applyingExternalSyncRef.current = true;
      try {
        editorWrapController.setWrapped(view, initial.lineWrap);
      } finally {
        applyingExternalSyncRef.current = false;
      }
    }

    return () => {
      scriptEditorStore.saveEditorState(view.state);
      editorViewRef.current = null;
      view.destroy();
    };
  }, []);

  useEffect(() => {
    const view = editorViewRef.current;
    if (!view) return;
    return registerTestHookCodeMirrorView(
      slotId ?? "script-editor",
      view,
      [moduleId ?? "script-editor", "script-editor"],
    );
  }, [moduleId, slotId]);

  // Sync external buffer updates (atomic inspector.patch queue, hydration, surgical patches) into CM6.
  useEffect(() => {
    const view = editorViewRef.current;
    if (!view) return;
    const wantCrlf = bufferSource.includes("\r\n");
    const hasCrlf = view.state.lineBreak === "\r\n";
    const needsLineSepReconfig = wantCrlf !== hasCrlf;
    const currentDoc = view.state.sliceDoc();
    const unseenPatches = pendingInspectorPatches.filter(
      (patch) => patch.seq > lastAppliedInspectorPatchSeqRef.current,
    );
    if (currentDoc === bufferSource && !needsLineSepReconfig) {
      if (unseenPatches.length > 0) {
        const maxSeq = unseenPatches[unseenPatches.length - 1]!.seq;
        lastAppliedInspectorPatchSeqRef.current = maxSeq;
        scriptEditorStore.acknowledgeInspectorPatchesUpTo(maxSeq);
      }
      return;
    }

    applyingExternalSyncRef.current = true;
    let ackSeq = lastAppliedInspectorPatchSeqRef.current;
    try {
      if (needsLineSepReconfig) {
        view.dispatch({
          effects: editorLineSeparatorCompartment.reconfigure(
            wantCrlf ? EditorState.lineSeparator.of("\r\n") : [],
          ),
        });
      }
      if (view.state.sliceDoc() === bufferSource) {
        if (unseenPatches.length > 0) {
          const maxSeq = unseenPatches[unseenPatches.length - 1]!.seq;
          lastAppliedInspectorPatchSeqRef.current = maxSeq;
          ackSeq = maxSeq;
        }
        return;
      }
      if (unseenPatches.length > 0) {
        let allValid = true;
        for (const patch of unseenPatches) {
          const docLen = view.state.doc.length;
          const cm6Edits = rawUtf16EditsToCm6Edits(
            view.state.sliceDoc(),
            patch.utf16Edits,
          );
          const withinBounds = cm6Edits.every(
            (edit) => edit.from >= 0 && edit.to >= edit.from && edit.to <= docLen,
          );
          if (!withinBounds) {
            allValid = false;
            break;
          }
          view.dispatch({
            changes: cm6Edits,
            userEvent: "input.type.inspector.patch",
            annotations: patch.coalesce ? [] : isolateHistory.of("before"),
          });
          ackSeq = patch.seq;
        }
        lastAppliedInspectorPatchSeqRef.current =
          unseenPatches[unseenPatches.length - 1]!.seq;
        ackSeq = lastAppliedInspectorPatchSeqRef.current;
        if (allValid && view.state.sliceDoc() === bufferSource) {
          return;
        }
      }
      view.dispatch({
        changes: {
          from: 0,
          to: view.state.doc.length,
          insert: Text.of(bufferSource.split(/\r\n|\n/)),
        },
        annotations: [
          Transaction.addToHistory.of(false),
          isolateHistory.of("full"),
        ],
      });
    } finally {
      applyingExternalSyncRef.current = false;
      if (unseenPatches.length > 0) {
        scriptEditorStore.acknowledgeInspectorPatchesUpTo(ackSeq);
      }
    }
  }, [bufferSource, pendingInspectorPatches]);

  // Sync line wrap preference when toggled externally via command/ribbon.
  useEffect(() => {
    const view = editorViewRef.current;
    if (!view) return;
    if (view.state.field(lineWrapEnabledField) === lineWrap) return;

    applyingExternalSyncRef.current = true;
    try {
      editorWrapController.setWrapped(view, lineWrap);
    } finally {
      applyingExternalSyncRef.current = false;
    }
  }, [lineWrap]);

  // Sync CST analysis & bindings into Column 1 gutter without clobbering
  // `tr.changes`-mapped markers on keystrokes while diffMode === "off".
  useEffect(() => {
    const view = editorViewRef.current;
    if (!view) return;

    const diffLines = getScriptDiffState(view.state).summary.lineStatuses;
    applyingExternalSyncRef.current = true;
    try {
      view.dispatch({
        effects: setScriptGutterMarkersEffect.of({
          diagnostics: analysis?.diagnostics,
          commands: analysis?.commands,
          bindings,
          diffLines,
        }),
      });
    } finally {
      applyingExternalSyncRef.current = false;
    }
  }, [analysis, bindings]);

  // Sync inline diff mode & Column 2 diff stripe (no-op on keystrokes when diffMode === "off").
  useEffect(() => {
    const view = editorViewRef.current;
    if (!view) return;
    const prevDiffMode = prevDiffModeRef.current;
    prevDiffModeRef.current = diffMode;
    if (diffMode === "off" && prevDiffMode === "off") {
      return;
    }

    const diffConfig = resolveDiffBase(diffMode, appliedSource, diskSource);
    applyingExternalSyncRef.current = true;
    try {
      view.dispatch({
        effects: setScriptDiffEffect.of(diffConfig),
      });
      const diffLines = getScriptDiffState(view.state).summary.lineStatuses;
      const snapshot = scriptEditorStore.getSnapshot();
      view.dispatch({
        effects: setScriptGutterMarkersEffect.of({
          diagnostics: snapshot.analysis?.diagnostics,
          commands: snapshot.analysis?.commands,
          bindings: snapshot.bindings,
          diffLines,
        }),
      });
    } finally {
      applyingExternalSyncRef.current = false;
    }
  }, [appliedSource, bufferSource, diffMode, diskSource]);

  // Review Focus #1: passive Split-Screen reveal when 3D/Explorer selects an entity.
  // Scrolls & highlights bound span WITHOUT calling view.focus() and WITHOUT
  // writing script.command back into SelectionController.
  useEffect(() => {
    if (!kernel?.selection) return;
    return kernel.selection.subscribe(() => {
      const view = editorViewRef.current;
      if (!view) return;
      const sel = kernel.selection.get();
      if (
        sel.moduleSource === "script-editor" ||
        isScriptCursorSelectionKind(sel.kind)
      ) {
        return;
      }
      const refEntityId =
        sel.ref && "stageId" in sel.ref && typeof sel.ref.stageId === "string"
          ? sel.ref.stageId
          : null;
      const targetId = sel.objectId ?? refEntityId;
      const span = resolveEntityScriptSpan(
        scriptEditorStore.getSnapshot(),
        targetId,
      );
      applyingExternalSyncRef.current = true;
      try {
        if (!span) {
          view.dispatch({ effects: setPassiveHighlightEffect.of(null) });
          return;
        }
        const docText = view.state.sliceDoc();
        const cm6From = utf8ByteRangeToCm6Range(docText, span).from;
        view.dispatch({
          effects: [
            setPassiveHighlightEffect.of(span),
            EditorView.scrollIntoView(cm6From, { y: "center" }),
          ],
        });
      } catch {
        // Ignore stale span if buffer changed concurrently.
      } finally {
        applyingExternalSyncRef.current = false;
      }
    });
  }, [kernel]);

  // Handle explicit jump (Outline / Go to Script / Constant usage) vs passive reveal.
  useEffect(() => {
    const view = editorViewRef.current;
    if (!view || !navigationRequest) return;
    if (navigationRequest.seq === lastHandledNavSeqRef.current) return;
    lastHandledNavSeqRef.current = navigationRequest.seq;

    const docText = view.state.sliceDoc();
    let cm6Pos = 0;
    try {
      if (
        navigationRequest.line !== undefined &&
        navigationRequest.line >= 1 &&
        navigationRequest.line <= view.state.doc.lines &&
        navigationRequest.byteStart === 0
      ) {
        cm6Pos = view.state.doc.line(navigationRequest.line).from;
      } else {
        const clampedByte = Math.max(0, navigationRequest.byteStart);
        cm6Pos = utf8ByteRangeToCm6Range(docText, {
          start: clampedByte,
          end: clampedByte,
        }).from;
      }
    } catch {
      if (
        navigationRequest.line !== undefined &&
        navigationRequest.line >= 1 &&
        navigationRequest.line <= view.state.doc.lines
      ) {
        cm6Pos = view.state.doc.line(navigationRequest.line).from;
      }
    }

    const highlightSpan: ByteRange | null = navigationRequest.focusEditor
      ? null
      : {
          start: navigationRequest.byteStart,
          end: navigationRequest.byteEnd ?? navigationRequest.byteStart,
        };

    applyingExternalSyncRef.current = true;
    try {
      if (navigationRequest.focusEditor) {
        view.dispatch({
          selection: { anchor: cm6Pos },
          effects: [
            setPassiveHighlightEffect.of(null),
            EditorView.scrollIntoView(cm6Pos, { y: "center" }),
          ],
        });
        view.focus();
      } else {
        view.dispatch({
          effects: [
            setPassiveHighlightEffect.of(highlightSpan),
            EditorView.scrollIntoView(cm6Pos, { y: "center" }),
          ],
        });
      }
    } finally {
      applyingExternalSyncRef.current = false;
    }

    if (navigationRequest.focusEditor) {
      const bytePos = cm6PosToUtf8ByteOffset(docText, cm6Pos);
      scriptEditorStore.setCursorByteOffset(bytePos);
      publishCursorSelection(bytePos, true);
    }
    scriptEditorStore.consumeNavigationRequest(navigationRequest.seq);
  }, [navigationRequest, publishCursorSelection]);

  // Handle Fold / Unfold requests from `script.cell` Inspector.
  useEffect(() => {
    const view = editorViewRef.current;
    if (!view || !foldToggleRequest) return;
    if (foldToggleRequest.seq === lastHandledFoldSeqRef.current) return;
    lastHandledFoldSeqRef.current = foldToggleRequest.seq;

    try {
      if (
        foldToggleRequest.line < 1 ||
        foldToggleRequest.line > view.state.doc.lines
      ) {
        return;
      }
      const line = view.state.doc.line(foldToggleRequest.line);
      const range = foldable(view.state, line.from, line.to);
      if (!range) return;

      let alreadyFolded = false;
      foldedRanges(view.state).between(range.from, range.to, (from, to) => {
        if (from === range.from && to === range.to) {
          alreadyFolded = true;
        }
      });

      view.dispatch({
        effects: alreadyFolded ? unfoldEffect.of(range) : foldEffect.of(range),
      });
    } finally {
      scriptEditorStore.consumeFoldToggleRequest(foldToggleRequest.seq);
    }
  }, [foldToggleRequest]);

  // Sync surgical-patch flash range highlights.
  useEffect(() => {
    const view = editorViewRef.current;
    if (!view || flashSequence === 0) return;

    applyingExternalSyncRef.current = true;
    try {
      view.dispatch({
        effects: setFlashByteRangesEffect.of(flashRanges),
      });
    } finally {
      applyingExternalSyncRef.current = false;
    }
  }, [flashRanges, flashSequence]);

  const saveDisabledReason =
    diskWritePolicy === "export_copy_only"
      ? "This script is read-only; export a canonical copy instead."
      : isSaving
        ? "Saving script to disk..."
        : null;

  const applyDisabledReason = runLocked
    ? (runLockedReason ?? "Applying script edits is locked while a simulation run is active.")
    : isApplying
      ? "Applying script to scene..."
      : null;

  const displayName = scriptDisplayName(scriptPath);
  const diffActive = diffMode !== "off";

  return (
    <section
      aria-label="Python Script Editor"
      className={cn("fm-script-editor", className)}
      data-module-id="script-editor"
      data-sync-state={syncState}
    >
      <header className="fm-script-editor__toolbar">
        <div className="fm-script-editor__identity">
          <FileCode2 aria-hidden="true" className="fm-script-editor__icon" size={15} />
          <span
            className="fm-script-editor__filename"
            title={scriptPath || displayName}
          >
            {displayName}
            {unsavedToDisk ? " •" : ""}
          </span>
          <span className="fm-script-editor__badge" data-origin={origin}>
            {originBadgeLabel(origin)}
          </span>
          <span
            className="fm-script-editor__sync-pill"
            data-sync-state={syncState}
            role="status"
          >
            {syncState === "IN_SYNC" ? (
              <Check aria-hidden="true" size={12} />
            ) : (
              <AlertTriangle aria-hidden="true" size={12} />
            )}
            <span>{syncStateLabel(syncState)}</span>
          </span>
          {diskConflict ? (
            <span
              className="fm-script-editor__flag"
              data-flag="disk-conflict"
              role="alert"
            >
              <AlertTriangle aria-hidden="true" size={12} />
              <span>Disk changed</span>
            </span>
          ) : null}
          {runLocked ? (
            <span className="fm-script-editor__flag" data-flag="run-locked">
              <Lock aria-hidden="true" size={12} />
              <span>Run locked</span>
            </span>
          ) : null}
        </div>

        <div className="fm-script-editor__actions">
          <Button
            aria-label="Toggle word wrap"
            aria-pressed={lineWrap}
            className="fm-script-editor__tool-btn"
            data-active={lineWrap ? "true" : "false"}
            onClick={handleToggleWrap}
            size="sm"
            title="Toggle word wrap (Alt+Z)"
            type="button"
            variant="ghost"
          >
            <WrapText aria-hidden="true" size={14} />
            <span>Wrap</span>
          </Button>
          <Button
            aria-label="Toggle inline diff"
            aria-pressed={diffActive}
            className="fm-script-editor__tool-btn"
            data-active={diffActive ? "true" : "false"}
            onClick={handleToggleDiff}
            size="sm"
            title="Toggle inline diff against applied script"
            type="button"
            variant="ghost"
          >
            <GitCompare aria-hidden="true" size={14} />
            <span>Diff</span>
          </Button>
          <Button
            aria-label="Save script to disk"
            className="fm-script-editor__tool-btn"
            disabled={saveDisabledReason !== null}
            disabledReason={saveDisabledReason}
            onClick={() => {
              void handleSaveToDisk();
            }}
            size="sm"
            title="Save script to .py (Ctrl+S)"
            type="button"
            variant="secondary"
          >
            <Save aria-hidden="true" size={14} />
            <span>Save</span>
          </Button>
          <Button
            aria-label="Apply script to scene"
            className="fm-script-editor__apply-btn"
            disabled={applyDisabledReason !== null}
            disabledReason={applyDisabledReason}
            onClick={() => {
              void handleApplyToScene();
            }}
            size="sm"
            title="Apply script to scene (Ctrl+Enter)"
            type="button"
            variant="primary"
          >
            <Play aria-hidden="true" size={13} />
            <span>Apply to Scene</span>
          </Button>
        </div>
      </header>

      <ScriptEditorBannerStack
        scriptPath={scriptPath}
        origin={origin}
        hasBufferEdits={bufferSource !== appliedSource}
        syncState={syncState}
        diskConflict={diskConflict}
        diskSha256={diskSha256}
        appliedSourceSha256={appliedSourceSha256}
        diskWritePolicy={diskWritePolicy}
        unsavedToDisk={unsavedToDisk}
        runLocked={runLocked}
        runLockedReason={runLockedReason}
        unpatchedItems={unpatchedItems}
        isSaving={isSaving}
        isResolvingConflict={isResolvingConflict}
        actionError={actionError}
        onCompareDiskDiff={handleCompareDiskDiff}
        onReloadFromDisk={() => {
          void handleReloadFromDisk();
        }}
        onKeepBuffer={() => {
          void handleKeepBuffer();
        }}
        onReviewUnpatched={handleReviewUnpatched}
        onSyncUnpatched={() => {
          void handleSyncUnpatched();
        }}
        onSaveForPolicy={(target) => {
          void handleSaveToDisk(target);
        }}
        onDismissActionError={() => setActionError(null)}
      />

      <div
        className="fm-script-editor__surface"
        data-testid="script-editor-surface"
        ref={editorContainerRef}
      />
    </section>
  );
}

export default ScriptEditorModule;
