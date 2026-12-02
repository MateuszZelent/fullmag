// @vitest-environment jsdom
import { isolateHistory, undo } from "@codemirror/commands";
import { EditorView } from "@codemirror/view";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import {
  dispatchShortcutCommand,
  isEditableShortcutTarget,
} from "@/kernel/commands/commandShortcuts";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { LayoutController } from "@/kernel/layout/LayoutController";
import { SelectionController } from "@/kernel/selection/SelectionController";
import type { CommandContext, KernelApi } from "@/kernel/types";

import { lineWrapEnabledField } from "./cmTheme";
import { scriptEditorManifest } from "./manifest";
import { ScriptEditorModule } from "./ScriptEditorModule";
import type { ScriptEditorHostActions } from "./scriptEditorHostActions";
import { scriptEditorStore, utf16OffsetToUtf8ByteOffset } from "./scriptEditorStore";

const INITIAL_SOURCE = [
  "# %% Geometry",
  "import fullmag as fm",
  "s = fm.study('demo')",
  "m = s.geometry(fm.Box(size=(20e-9, 20e-9, 5e-9)))",
  "m.Ms = 800e3",
  "",
].join("\n");

const activeRoots: Array<{ root: Root; host: HTMLDivElement }> = [];

function mountModule(
  hostActions?: ScriptEditorHostActions,
  kernel?: KernelApi,
) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(createElement(ScriptEditorModule, { hostActions, kernel }));
  });
  activeRoots.push({ root, host });
  return { root, host };
}

function getEditorView(host: HTMLElement): EditorView {
  const editorDom = host.querySelector(".cm-editor") as HTMLElement | null;
  expect(editorDom).not.toBeNull();
  const view = EditorView.findFromDOM(editorDom!);
  expect(view).not.toBeNull();
  return view!;
}

beforeAll(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  if (typeof Range !== "undefined") {
    if (!Range.prototype.getClientRects) {
      Range.prototype.getClientRects = () =>
        ({
          length: 0,
          item: () => null,
          [Symbol.iterator]: function* () {},
        }) as unknown as DOMRectList;
    }
    if (!Range.prototype.getBoundingClientRect) {
      Range.prototype.getBoundingClientRect = () =>
        ({
          x: 0,
          y: 0,
          width: 0,
          height: 0,
          top: 0,
          right: 0,
          bottom: 0,
          left: 0,
          toJSON: () => ({}),
        }) as DOMRect;
    }
  }
});

beforeEach(() => {
  scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });
  scriptEditorStore.hydrateFromServer({
    sessionId: "sess-1",
    script_path: "/state/sessions/sess-1/permalloy.py",
    source: INITIAL_SOURCE,
    origin: "generated",
    canonical: true,
    script_revision: 1,
    scene_revision: 3,
    live_scene_revision: 3,
    script_binding_id: "bind-script-editor-test",
    binding_revision: 1,
    source_sha256: "a".repeat(64),
    disk_sha256: "a".repeat(64),
    disk_write_policy: "direct",
    unsaved_to_disk: false,
    disk_drift: false,
    bindings: [],
    unpatched_scene_drift: false,
  });
});

afterEach(() => {
  while (activeRoots.length > 0) {
    const entry = activeRoots.pop()!;
    act(() => {
      entry.root.unmount();
    });
    entry.host.remove();
  }
});

describe("ScriptEditorModule", () => {
  it("preserves text, cursor position, and Ctrl+Z undo stack across unmount/remount (ADR 0070)", async () => {
    const firstApply = vi.fn().mockResolvedValue({ status: "completed" as const });
    const mount1 = mountModule({ applyToScene: firstApply });
    const view1 = getEditorView(mount1.host);

    const msIdx = INITIAL_SOURCE.indexOf("800e3");
    act(() => {
      view1.dispatch({
        changes: { from: msIdx, to: msIdx + 5, insert: "820e3" },
        annotations: isolateHistory.of("full"),
      });
    });
    act(() => {
      view1.dispatch({
        changes: { from: msIdx, to: msIdx + 5, insert: "860e3" },
        selection: { anchor: msIdx + 5 },
        annotations: isolateHistory.of("full"),
      });
    });

    expect(view1.state.doc.toString()).toContain("m.Ms = 860e3");
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");

    // Simulate switching center tab Script -> 3D (unmount)
    act(() => {
      mount1.root.unmount();
    });
    mount1.host.remove();
    activeRoots.pop();

    expect(scriptEditorStore.getSavedEditorState()).not.toBeNull();

    // Simulate switching center tab 3D -> Script (remount with fresh actions)
    const secondApply = vi.fn().mockResolvedValue({ status: "completed" as const });
    const mount2 = mountModule({ applyToScene: secondApply });
    const view2 = getEditorView(mount2.host);

    expect(view2.state.doc.toString()).toContain("m.Ms = 860e3");
    expect(view2.state.selection.main.head).toBe(msIdx + 5);

    // Undo reverts step 2 -> step 1 cleanly, proving CM6 history survived unmount!
    act(() => {
      expect(undo(view2)).toBe(true);
    });
    expect(view2.state.doc.toString()).toContain("m.Ms = 820e3");

    // Ctrl+Enter after remount invokes the NEW mount's applyToScene handler
    await act(async () => {
      view2.contentDOM.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Enter",
          ctrlKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
      await Promise.resolve();
    });
    expect(firstApply).not.toHaveBeenCalled();
    expect(secondApply).toHaveBeenCalledTimes(1);
    expect(secondApply.mock.calls[0]?.[0]?.source).toContain("m.Ms = 820e3");
  });

  it("toggles line wrapping via Wrap toolbar button and Alt+Z shortcut", () => {
    const { host } = mountModule();
    const view = getEditorView(host);
    const wrapBtn = host.querySelector(
      'button[aria-label="Toggle word wrap"]',
    ) as HTMLButtonElement | null;
    expect(wrapBtn).not.toBeNull();
    expect(wrapBtn?.getAttribute("aria-pressed")).toBe("false");
    expect(view.state.field(lineWrapEnabledField)).toBe(false);
    expect(view.contentDOM.classList.contains("cm-lineWrapping")).toBe(false);

    act(() => {
      wrapBtn!.click();
    });
    expect(wrapBtn?.getAttribute("aria-pressed")).toBe("true");
    expect(view.state.field(lineWrapEnabledField)).toBe(true);
    expect(view.contentDOM.classList.contains("cm-lineWrapping")).toBe(true);

    act(() => {
      view.contentDOM.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "z",
          altKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(wrapBtn?.getAttribute("aria-pressed")).toBe("false");
    expect(view.state.field(lineWrapEnabledField)).toBe(false);
    expect(view.contentDOM.classList.contains("cm-lineWrapping")).toBe(false);
  });

  it("invokes applyToScene on Ctrl+Enter, saveToDisk on Ctrl+S, and locks actions when RUN_LOCKED", async () => {
    const applySpy = vi.fn().mockResolvedValue({ status: "completed" as const });
    const saveSpy = vi.fn().mockResolvedValue({ status: "completed" as const });
    const { host } = mountModule({ applyToScene: applySpy, saveToDisk: saveSpy });
    const view = getEditorView(host);

    await act(async () => {
      view.contentDOM.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Enter",
          ctrlKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
      view.contentDOM.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "s",
          ctrlKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
      await Promise.resolve();
    });

    expect(applySpy).toHaveBeenCalledTimes(1);
    expect(saveSpy).toHaveBeenCalledTimes(1);
    expect(saveSpy.mock.calls[0]?.[0]?.target).toBe("session_script");

    // RUN_LOCKED disables Apply to Scene while keeping Save to Disk enabled (ADR 0090 / API v2 §8.1)
    act(() => {
      scriptEditorStore.setRunLocked(true, "Simulation active");
    });

    const applyBtn = host.querySelector(
      'button[aria-label="Apply script to scene"]',
    ) as HTMLButtonElement | null;
    const saveBtn = host.querySelector(
      'button[aria-label="Save script to disk"]',
    ) as HTMLButtonElement | null;
    expect(applyBtn?.disabled).toBe(true);
    expect(saveBtn?.disabled).toBe(false);
    expect(host.querySelector('[data-flag="run-locked"]')).not.toBeNull();
  });

  it("toggles inline diff mode showing removed and modified lines against S2_applied", () => {
    const { host } = mountModule();
    const view = getEditorView(host);

    const msIdx = INITIAL_SOURCE.indexOf("800e3");
    act(() => {
      view.dispatch({
        changes: { from: msIdx, to: msIdx + 5, insert: "860e3" },
      });
    });

    const syncPill = host.querySelector(".fm-script-editor__sync-pill");
    expect(syncPill?.getAttribute("data-sync-state")).toBe("BUFFER_AHEAD");

    const diffBtn = host.querySelector(
      'button[aria-label="Toggle inline diff"]',
    ) as HTMLButtonElement | null;
    expect(diffBtn?.getAttribute("aria-pressed")).toBe("false");

    act(() => {
      diffBtn!.click();
    });
    expect(diffBtn?.getAttribute("aria-pressed")).toBe("true");
    expect(host.querySelectorAll(".cm-fm-diff-mod").length).toBeGreaterThanOrEqual(1);
    expect(host.querySelector(".cm-fm-diff-del-block")?.textContent).toContain(
      "- m.Ms = 800e3",
    );

    act(() => {
      diffBtn!.click();
    });
    expect(diffBtn?.getAttribute("aria-pressed")).toBe("false");
    expect(host.querySelectorAll(".cm-fm-diff-mod")).toHaveLength(0);
  });

  it("prevents global 3D viewport shortcuts (1, w, e, r, f) from firing while editing and renders SSR safely", () => {
    const ssrHtml = renderToStaticMarkup(createElement(ScriptEditorModule));
    expect(ssrHtml).toContain('data-module-id="script-editor"');
    expect(ssrHtml).toContain("Apply to Scene");

    const { host } = mountModule();
    const view = getEditorView(host);
    expect(isEditableShortcutTarget(view.contentDOM)).toBe(true);

    const executeSpy = vi.fn();
    const runStub = () => ({ status: "completed" as const });
    const registry = {
      all: () => [
        { id: "viewport.front", title: "Front", group: "viewport", scope: "viewport" as const, shortcut: "1", run: runStub },
        { id: "viewport.move", title: "Move", group: "viewport", scope: "viewport" as const, shortcut: "w", run: runStub },
        { id: "viewport.rotate", title: "Rotate", group: "viewport", scope: "viewport" as const, shortcut: "e", run: runStub },
        { id: "viewport.scale", title: "Scale", group: "viewport", scope: "viewport" as const, shortcut: "r", run: runStub },
        { id: "viewport.fit", title: "Fit", group: "viewport", scope: "viewport" as const, shortcut: "f", run: runStub },
      ],
      isEnabled: () => true,
      execute: executeSpy,
    };
    const dummyCtx = {} as CommandContext;

    // Positive control: non-editable target fires global shortcut
    expect(
      dispatchShortcutCommand(registry, { key: "w", target: document.body }, dummyCtx),
    ).toBe(true);
    expect(executeSpy).toHaveBeenCalledTimes(1);
    expect(executeSpy).toHaveBeenCalledWith("viewport.move", dummyCtx);
    executeSpy.mockClear();

    for (const key of ["1", "w", "e", "r", "f"]) {
      expect(
        dispatchShortcutCommand(registry, { key, target: view.contentDOM }, dummyCtx),
      ).toBe(false);
    }
    expect(executeSpy).not.toHaveBeenCalled();
  });

  it("Review Focus #1: passive 3D/Explorer reveal in Split-Screen never steals focus or loops SelectionController back to script.*", () => {
    const bus = new EventBus<KernelEventMap>();
    const selection = new SelectionController(bus);
    const mockKernel = { bus, selection } as unknown as KernelApi;

    const lineStart = INITIAL_SOURCE.indexOf("m = s.geometry");
    const lineEnd = INITIAL_SOURCE.indexOf("\n", lineStart);
    const byteStart = utf16OffsetToUtf8ByteOffset(INITIAL_SOURCE, lineStart);
    const byteEnd = utf16OffsetToUtf8ByteOffset(INITIAL_SOURCE, lineEnd);

    scriptEditorStore.setBindings([
      {
        scope: "object",
        entity_id: "mag_1",
        field_path: "geometry",
        span: { start: byteStart, end: byteEnd },
        value_span: { start: byteStart, end: byteEnd },
        editability: { kind: "literal" },
      },
    ]);

    const { host } = mountModule(undefined, mockKernel);
    const view = getEditorView(host);

    // Ensure an external element (simulating 3D viewport / Explorer) holds focus
    const externalButton = document.createElement("button");
    document.body.appendChild(externalButton);
    externalButton.focus();
    expect(document.activeElement).toBe(externalButton);

    const selectionEvents: string[] = [];
    const unsubscribe = selection.subscribe((next) => {
      selectionEvents.push(`${next.moduleSource}:${next.kind}`);
    });

    // Click object in 3D viewport -> passive reveal in Script Editor
    act(() => {
      selection.set(
        {
          kind: "object.root",
          label: "Permalloy Film",
          nodeId: "model:object:mag_1",
          objectId: "mag_1",
          ref: {
            type: "scene-object",
            kind: "object.root",
            nodeId: "model:object:mag_1",
            objectId: "mag_1",
            visualizationTargetId: "object:mag_1",
          },
        },
        "viewport-3d",
      );
    });

    // Passive highlight decoration applied without stealing focus or echoing script.*
    expect(host.querySelectorAll(".cm-fm-passive-highlight").length).toBeGreaterThanOrEqual(1);
    expect(document.activeElement).toBe(externalButton);
    expect(document.activeElement).not.toBe(view.contentDOM);
    expect(selection.get().kind).toBe("object.root");
    expect(selection.get().moduleSource).toBe("viewport-3d");
    expect(selectionEvents).toEqual(["viewport-3d:object.root"]);

    // Conversely, explicit focus + cursor movement inside CodeMirror publishes script.*
    act(() => {
      view.focus();
      view.dispatch({
        selection: { anchor: lineStart + 2 },
        userEvent: "select.pointer",
      });
    });

    expect(selection.get().moduleSource).toBe("script-editor");
    expect(selection.get().kind.startsWith("script.")).toBe(true);

    unsubscribe();
    externalButton.remove();
  });

  it("applies atomic inspector.patch edits with 300ms coalescing and clean single-step Ctrl+Z undo", () => {
    const { host } = mountModule();
    const view = getEditorView(host);

    const msIdx = INITIAL_SOURCE.indexOf("800e3");
    const byteStart = utf16OffsetToUtf8ByteOffset(INITIAL_SOURCE, msIdx);
    const byteEnd = byteStart + 5;

    // Two rapid slider ticks within 300 ms coalesce into one undo step
    act(() => {
      scriptEditorStore.applyInspectorTextPatch({
        edits: [{ byte_start: byteStart, byte_end: byteEnd, replacement: "820e3" }],
        coalesceKey: "script.command:ms",
        timestampMs: 1_000,
      });
    });
    expect(view.state.doc.toString()).toContain("m.Ms = 820e3");
    expect(scriptEditorStore.getSnapshot().lastInspectorPatch?.coalesce).toBe(false);

    act(() => {
      scriptEditorStore.applyInspectorTextPatch({
        edits: [{ byte_start: byteStart, byte_end: byteEnd, replacement: "860e3" }],
        coalesceKey: "script.command:ms",
        timestampMs: 1_150,
      });
    });
    expect(view.state.doc.toString()).toContain("m.Ms = 860e3");
    expect(scriptEditorStore.getSnapshot().lastInspectorPatch?.coalesce).toBe(true);

    // A single Ctrl+Z reverts the entire coalesced slider drag back to 800e3
    act(() => {
      undo(view);
    });
    expect(view.state.doc.toString()).toContain("m.Ms = 800e3");

    // Separate edit > 300 ms later opens a distinct undo boundary
    act(() => {
      scriptEditorStore.applyInspectorTextPatch({
        edits: [{ byte_start: byteStart, byte_end: byteEnd, replacement: "900e3" }],
        coalesceKey: "script.command:ms",
        timestampMs: 2_000,
      });
    });
    expect(scriptEditorStore.getSnapshot().lastInspectorPatch?.coalesce).toBe(false);
    expect(view.state.doc.toString()).toContain("m.Ms = 900e3");
  });

  it("drains multiple batched applyInspectorTextPatch calls in one React batch without RangeError and preserves single-step Ctrl+Z", () => {
    const { host } = mountModule();
    const view = getEditorView(host);

    const msIdx = INITIAL_SOURCE.indexOf("800e3");
    const byteStart = utf16OffsetToUtf8ByteOffset(INITIAL_SOURCE, msIdx);

    // Two patches with differing replacement lengths in ONE act() batch
    act(() => {
      scriptEditorStore.applyInspectorTextPatch({
        edits: [{ byte_start: byteStart, byte_end: byteStart + 5, replacement: "1000e3" }],
        coalesceKey: "script.command:ms-batch",
        timestampMs: 3_000,
      });
      scriptEditorStore.applyInspectorTextPatch({
        edits: [{ byte_start: byteStart, byte_end: byteStart + 6, replacement: "950e3" }],
        coalesceKey: "script.command:ms-batch",
        timestampMs: 3_050,
      });
    });

    expect(view.state.doc.toString()).toContain("m.Ms = 950e3");
    expect(scriptEditorStore.getSnapshot().pendingInspectorPatches).toHaveLength(0);

    // Single Ctrl+Z reverts both batched ticks back to original 800e3
    act(() => {
      undo(view);
    });
    expect(view.state.doc.toString()).toContain("m.Ms = 800e3");
  });

  it("consumes navigationRequest and foldToggleRequest so ADR 0070 tab unmount/remount never replays stale jumps or folds", () => {
    const mount1 = mountModule();
    const view1 = getEditorView(mount1.host);

    const msIdx = INITIAL_SOURCE.indexOf("m.Ms = 800e3");
    const msByte = utf16OffsetToUtf8ByteOffset(INITIAL_SOURCE, msIdx);

    act(() => {
      scriptEditorStore.requestJumpToLocation({
        byteStart: msByte,
        byteEnd: msByte + 12,
        line: 5,
        focusEditor: true,
        source: "outline",
      });
    });
    expect(view1.state.selection.main.head).toBe(msIdx);
    expect(scriptEditorStore.getSnapshot().navigationRequest).toBeNull();

    // User moves cursor elsewhere before switching tabs
    act(() => {
      view1.dispatch({ selection: { anchor: 0 } });
    });
    expect(view1.state.selection.main.head).toBe(0);

    // Trigger a fold request and verify it is consumed
    act(() => {
      scriptEditorStore.requestToggleFoldAtLine(1);
    });
    expect(scriptEditorStore.getSnapshot().foldToggleRequest).toBeNull();

    // Unmount (Script -> 3D) and remount (3D -> Script)
    act(() => {
      mount1.root.unmount();
    });
    mount1.host.remove();
    activeRoots.pop();

    const mount2 = mountModule();
    const view2 = getEditorView(mount2.host);
    // Restored cursor stays at 0 — stale line-5 jump did NOT replay!
    expect(view2.state.selection.main.head).toBe(0);
  });

  it("preserves CRLF + BOM + emoji across post-mount hydration, keystroke + Ctrl+Z IN_SYNC recovery, Inspector patch, and jumps", () => {
    // 1. Mount empty (LF default) BEFORE hydrating a CRLF script
    scriptEditorStore.resetForSessionChange("sess-crlf", { resetPreferences: true });
    const mount1 = mountModule();
    const view = getEditorView(mount1.host);
    expect(view.state.lineBreak).toBe("\n");

    const crlfSource = [
      "\uFEFF# 🧲 CRLF header",
      "import fullmag as fm",
      "m.Ms = 800e3",
      "m.alpha = 0.01",
      "",
    ].join("\r\n");

    act(() => {
      scriptEditorStore.hydrateFromServer({
        sessionId: "sess-crlf",
        script_path: "/state/sessions/sess-crlf/win.py",
        source: crlfSource,
        origin: "user_file",
        canonical: true,
        script_revision: 1,
        scene_revision: 1,
        live_scene_revision: 1,
        script_binding_id: "bind-crlf",
        binding_revision: 1,
        source_sha256: "a".repeat(64),
        disk_sha256: "a".repeat(64),
        disk_write_policy: "direct",
        unsaved_to_disk: false,
        disk_drift: false,
        bindings: [],
        unpatched_scene_drift: false,
        forceReplaceBuffer: true,
      });
    });

    expect(view.state.lineBreak).toBe("\r\n");
    expect(view.state.doc.lines).toBe(5);
    expect(view.state.sliceDoc()).toBe(crlfSource);

    // 2. Type keystroke inside CM6 -> bufferSource retains \r\n and exact cursorByteOffset
    const msCm6Idx = view.state.doc.toString().indexOf("800e3");
    act(() => {
      view.dispatch({
        changes: { from: msCm6Idx, to: msCm6Idx + 5, insert: "820e3" },
        selection: { anchor: msCm6Idx + 5 },
      });
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toBe(
      crlfSource.replace("800e3", "820e3"),
    );
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");
    const expectedCursorAfterEdit = utf16OffsetToUtf8ByteOffset(
      scriptEditorStore.getSnapshot().bufferSource,
      scriptEditorStore.getSnapshot().bufferSource.indexOf("820e3") + 5,
    );
    expect(scriptEditorStore.getSnapshot().cursorByteOffset).toBe(
      expectedCursorAfterEdit,
    );

    // 3. Ctrl+Z restores exact CRLF appliedSource -> returns cleanly to IN_SYNC!
    act(() => {
      undo(view);
    });
    expect(view.state.sliceDoc()).toBe(crlfSource);
    expect(scriptEditorStore.getSnapshot().bufferSource).toBe(crlfSource);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");

    // 4. Atomic Inspector patch on CRLF buffer preserves \r\n verbatim
    const msByteStart = utf16OffsetToUtf8ByteOffset(
      crlfSource,
      crlfSource.indexOf("800e3"),
    );
    act(() => {
      scriptEditorStore.applyInspectorTextPatch({
        edits: [{ byte_start: msByteStart, byte_end: msByteStart + 5, replacement: "860e3" }],
        coalesceKey: "script.command:crlf-ms",
        timestampMs: 9_000,
      });
    });
    const patchedCrlf = crlfSource.replace("800e3", "860e3");
    expect(view.state.sliceDoc()).toBe(patchedCrlf);
    expect(scriptEditorStore.getSnapshot().bufferSource).toBe(patchedCrlf);

    // 5. Outline jump to line 4 (`m.alpha`) lands on exact CM6 pos & UTF-8 byte offset
    const alphaRawIdx = patchedCrlf.indexOf("m.alpha");
    const alphaByteStart = utf16OffsetToUtf8ByteOffset(patchedCrlf, alphaRawIdx);
    const alphaCm6Idx = view.state.doc.toString().indexOf("m.alpha");
    act(() => {
      scriptEditorStore.requestJumpToLocation({
        byteStart: alphaByteStart,
        byteEnd: alphaByteStart + 14,
        line: 4,
        focusEditor: true,
        source: "outline",
      });
    });
    expect(view.state.selection.main.head).toBe(alphaCm6Idx);
    expect(scriptEditorStore.getSnapshot().cursorByteOffset).toBe(alphaByteStart);

    // 6. ADR 0070 unmount/remount preserves CRLF EditorState & Ctrl+Z history
    act(() => {
      mount1.root.unmount();
    });
    mount1.host.remove();
    activeRoots.pop();

    const mount2 = mountModule();
    const view2 = getEditorView(mount2.host);
    expect(view2.state.lineBreak).toBe("\r\n");
    expect(view2.state.sliceDoc()).toBe(patchedCrlf);
    expect(view2.state.selection.main.head).toBe(alphaCm6Idx);

    act(() => {
      undo(view2);
    });
    expect(view2.state.sliceDoc()).toBe(crlfSource);
    expect(scriptEditorStore.getSnapshot().bufferSource).toBe(crlfSource);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");
  });

  it("preserves exact CRLF lines on multi-line CM6 patches without inserting bare LF (Important #6b)", () => {
    const crlfSource = "import fullmag as fm\r\nfilm.Ms = 800e3\r\n";
    scriptEditorStore.hydrateFromServer({
      sessionId: "sess-crlf-multiline",
      script_path: "/state/sessions/sess-crlf-multiline/sim.py",
      source: crlfSource,
      origin: "user_file",
      script_revision: 1,
      scene_revision: 1,
      live_scene_revision: 1,
      script_binding_id: "bind-crlf-multi",
      binding_revision: 1,
      source_sha256: "b".repeat(64),
      disk_sha256: "b".repeat(64),
      disk_write_policy: "explicit_save_only",
      unsaved_to_disk: false,
      disk_drift: false,
      bindings: [],
      unpatched_scene_drift: false,
    });

    const { host } = mountModule();
    const view = getEditorView(host);
    expect(view.state.lineBreak).toBe("\r\n");

    const endByte = utf16OffsetToUtf8ByteOffset(crlfSource, crlfSource.length);
    const inserted = "film.Aex = 13e-12\r\nfilm.alpha = 0.01\r\n";
    act(() => {
      scriptEditorStore.applyInspectorTextPatch({
        edits: [{ byte_start: endByte, byte_end: endByte, replacement: inserted }],
        expectedBufferRevision: scriptEditorStore.getSnapshot().bufferRevision,
      });
    });

    const expected = `${crlfSource}${inserted}`;
    expect(view.state.lineBreak).toBe("\r\n");
    expect(view.state.doc.lines).toBe(5);
    expect(view.state.sliceDoc()).toBe(expected);
    expect(view.state.sliceDoc().replace(/\r\n/g, "")).not.toContain("\n");
    expect(scriptEditorStore.getSnapshot().bufferSource).toBe(expected);
  });

  it("focuses the visible companion script pane on Open Script / Review Script Diff without closing 3D Split-Screen (Important #5)", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    layout.setActiveViewportMainModule("viewport-3d");
    layout.openCenterSplit("beside", "script-editor");
    expect(layout.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(layout.get().viewportCompanion?.moduleId).toBe("script-editor");

    const diffCmd = scriptEditorManifest.contributes?.commands?.find(
      (c) => c.id === "script-editor.toggle-diff",
    );
    const openCmd = scriptEditorManifest.contributes?.commands?.find(
      (c) => c.id === "script-editor.open",
    );
    expect(diffCmd).toBeDefined();
    expect(openCmd).toBeDefined();

    const ctx = { layout } as never;
    expect(openCmd!.isActive?.(ctx)).toBe(true);

    diffCmd!.run(ctx);
    expect(layout.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(layout.get().viewportCompanion?.moduleId).toBe("script-editor");
    expect(layout.get().focusedCenterPane).toBe("companion");
    expect(scriptEditorStore.getSnapshot().diffMode).toBe("applied");

    openCmd!.run(ctx);
    expect(layout.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(layout.get().viewportCompanion?.moduleId).toBe("script-editor");
    expect(layout.get().focusedCenterPane).toBe("companion");
  });
});
