import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it } from "vitest";
import { EditorState } from "@codemirror/state";

import {
  applyUtf8ByteTextEdits,
  buildScriptConsentKey,
  deriveScriptSyncState,
  INITIAL_SCRIPT_EDITOR_STATE,
  resolveSyncedAppliedScriptSource,
  ScriptEditRevisionMismatchError,
  scriptEditorStore,
  useScriptEditorState,
  utf16OffsetToUtf8ByteOffset,
  utf16RangeToUtf8ByteRange,
  utf8ByteLength,
  utf8ByteOffsetToUtf16Offset,
  utf8ByteRangeToUtf16Range,
  type ScriptSourceHydrationPayload,
  type TextEdit,
} from "./scriptEditorStore";

const BASE_SCRIPT = [
  "import fullmag as fm",
  "NM = 1e-9",
  "study = fm.Study('demo')",
  "m = study.magnet(fm.Box(size=(20 * NM, 20 * NM, 5 * NM)))",
  "",
].join("\n");

function makeHydrationPayload(
  overrides: Partial<ScriptSourceHydrationPayload> = {},
): ScriptSourceHydrationPayload {
  return {
    sessionId: "sess-1",
    script_path: "/state/sessions/sess-1/model.py",
    source: BASE_SCRIPT,
    origin: "generated",
    canonical: true,
    script_revision: 1,
    scene_revision: 5,
    live_scene_revision: 5,
    script_binding_id: "bind-aaaa1111bbbb2222cccc3333",
    binding_revision: 1,
    source_sha256: "a".repeat(64),
    disk_sha256: "a".repeat(64),
    disk_write_policy: "direct",
    unsaved_to_disk: false,
    disk_drift: false,
    bindings: [],
    unpatched_scene_drift: false,
    ...overrides,
  };
}

describe("UTF-16 <-> UTF-8 byte offset codec (Integration Risk #4)", () => {
  it("converts offsets accurately with UTF-8 BOM + CRLF + non-BMP emoji before an edited field", () => {
    // BOM (\uFEFF: 1 UTF-16 unit, 3 UTF-8 bytes)
    // + "# 🧲 permalloy µm\r\n" (emoji 🧲: 2 UTF-16 units, 4 UTF-8 bytes; µ: 1 UTF-16 unit, 2 UTF-8 bytes; \r\n: 2 bytes)
    // + "m.Ms = 800e3\r\n"
    const script = "\uFEFF# 🧲 permalloy µm\r\nm.Ms = 800e3\r\n";
    const expectedBytes = new TextEncoder().encode(script);
    expect(utf8ByteLength(script)).toBe(expectedBytes.length);

    const msValueUtf16Start = script.indexOf("800e3");
    const msValueUtf16End = msValueUtf16Start + "800e3".length;
    expect(msValueUtf16Start).toBeGreaterThan(0);

    const byteStart = utf16OffsetToUtf8ByteOffset(script, msValueUtf16Start);
    const byteEnd = utf16OffsetToUtf8ByteOffset(script, msValueUtf16End);

    // Cross-check directly against TextEncoder UTF-8 bytes (exact Rust &str byte offsets)
    const decodedSlice = new TextDecoder().decode(
      expectedBytes.slice(byteStart, byteEnd),
    );
    expect(decodedSlice).toBe("800e3");
    expect(byteStart).toBeGreaterThan(msValueUtf16Start); // BOM (+2), emoji (+2), µ (+1) => +5 bytes

    // Exact inverse round-trip
    expect(utf8ByteOffsetToUtf16Offset(script, byteStart)).toBe(msValueUtf16Start);
    expect(utf8ByteOffsetToUtf16Offset(script, byteEnd)).toBe(msValueUtf16End);

    const range = utf16RangeToUtf8ByteRange(script, msValueUtf16Start, msValueUtf16End);
    expect(utf8ByteRangeToUtf16Range(script, range)).toEqual({
      from: msValueUtf16Start,
      to: msValueUtf16End,
    });

    // Apply Rust-style UTF-8 byte TextEdit and preserve BOM, emoji, µ, and CRLF verbatim
    const edits: TextEdit[] = [
      { byte_start: byteStart, byte_end: byteEnd, replacement: "860e3" },
    ];
    const result = applyUtf8ByteTextEdits(script, edits, {
      expectedSourceRevision: 7,
      currentSourceRevision: 7,
    });

    expect(result.text).toBe("\uFEFF# 🧲 permalloy µm\r\nm.Ms = 860e3\r\n");
    expect(result.appliedByteEditCount).toBe(1);
    expect(result.utf16Edits).toEqual([
      { from: msValueUtf16Start, to: msValueUtf16End, insert: "860e3" },
    ]);
  });

  it("applies multiple non-overlapping unsorted UTF-8 byte edits across multi-byte lines", () => {
    const script = "\uFEFF# 🧲\r\na = 10\r\nb = 20\r\n";
    const aStart = utf16OffsetToUtf8ByteOffset(script, script.indexOf("10"));
    const bStart = utf16OffsetToUtf8ByteOffset(script, script.indexOf("20"));

    // Deliberately pass edits out of order
    const result = applyUtf8ByteTextEdits(
      script,
      [
        { byte_start: bStart, byte_end: bStart + 2, replacement: "250" },
        { byte_start: aStart, byte_end: aStart + 2, replacement: "15" },
      ],
      { expectedSourceRevision: 2, currentSourceRevision: 2 },
    );

    expect(result.text).toBe("\uFEFF# 🧲\r\na = 15\r\nb = 250\r\n");
    expect(result.appliedByteEditCount).toBe(2);
    expect(result.utf16Edits[0]!.from).toBeLessThan(result.utf16Edits[1]!.from);
  });

  it("rejects stale sourceRevision, mid-codepoint offsets, split surrogate pairs, and overlapping edits", () => {
    const script = "\uFEFF# 🧲\r\nx = 1\r\n";
    const xStart = utf16OffsetToUtf8ByteOffset(script, script.indexOf("1"));

    // Stale sourceRevision throws ScriptEditRevisionMismatchError
    expect(() =>
      applyUtf8ByteTextEdits(
        script,
        [{ byte_start: xStart, byte_end: xStart + 1, replacement: "2" }],
        { expectedSourceRevision: 3, currentSourceRevision: 4 },
      ),
    ).toThrow(ScriptEditRevisionMismatchError);

    // Mid-BOM byte offset (1 inside 3-byte BOM)
    expect(() => utf8ByteOffsetToUtf16Offset(script, 1)).toThrow(RangeError);
    // Mid-emoji byte offset (BOM=3, '# '=2 => emoji starts at byte 5, spans 5..9)
    expect(() => utf8ByteOffsetToUtf16Offset(script, 6)).toThrow(RangeError);
    // Out-of-bounds byte offset
    expect(() => utf8ByteOffsetToUtf16Offset(script, 999)).toThrow(RangeError);
    // Splitting surrogate pair in UTF-16 (BOM=0, '#'=1, ' '=2, high surrogate=3, low surrogate=4)
    expect(() => utf16OffsetToUtf8ByteOffset(script, 4)).toThrow(RangeError);

    // Overlapping byte edits rejected
    expect(() =>
      applyUtf8ByteTextEdits(
        script,
        [
          { byte_start: xStart - 2, byte_end: xStart + 1, replacement: "= 2" },
          { byte_start: xStart, byte_end: xStart + 1, replacement: "3" },
        ],
        { expectedSourceRevision: 1, currentSourceRevision: 1 },
      ),
    ).toThrow(RangeError);
  });
});

describe("scriptEditorStore 4-state sync machine, R3 consent, EditorState & SSR", () => {
  beforeEach(() => {
    scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });
  });

  it("transitions IN_SYNC -> BUFFER_AHEAD -> IN_SYNC on user edit and revert", () => {
    scriptEditorStore.hydrateFromServer(makeHydrationPayload());
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");

    const edited = BASE_SCRIPT.replace("20 * NM", "25 * NM");
    scriptEditorStore.dispatchBufferEdit(edited, { cursorByteOffset: 42 });

    const afterEdit = scriptEditorStore.getSnapshot();
    expect(afterEdit.syncState).toBe("BUFFER_AHEAD");
    expect(afterEdit.bufferSource).toBe(edited);
    expect(afterEdit.cursorByteOffset).toBe(42);

    // Reverting buffer text back to S2_applied returns to IN_SYNC
    scriptEditorStore.dispatchBufferEdit(BASE_SCRIPT);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");
  });

  it("transitions IN_SYNC -> SCENE_AHEAD -> IN_SYNC on surgical patch with BOM+CRLF+emoji", () => {
    const unicodeScript = "\uFEFF# 🧲 strip\r\nm.Ms = 800e3\r\n";
    scriptEditorStore.hydrateFromServer(
      makeHydrationPayload({
        source: unicodeScript,
        scene_revision: 5,
        live_scene_revision: 5,
      }),
    );
    expect(scriptEditorStore.getSnapshot().syncState).toBe("IN_SYNC");

    // External UI mutation advances live SceneDocument revision
    scriptEditorStore.noteLiveSceneRevision(6);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("SCENE_AHEAD");

    const currentRev = scriptEditorStore.getSnapshot().bufferRevision;
    const byteStart = utf16OffsetToUtf8ByteOffset(
      unicodeScript,
      unicodeScript.indexOf("800e3"),
    );

    const patchResult = scriptEditorStore.applySurgicalPatchFromServer({
      expectedBufferRevision: currentRev,
      edits: [{ byte_start: byteStart, byte_end: byteStart + 5, replacement: "860e3" }],
      newAppliedSourceSha256: "b".repeat(64),
      newSceneRevision: 6,
      newScriptRevision: 2,
    });

    expect(patchResult?.text).toBe("\uFEFF# 🧲 strip\r\nm.Ms = 860e3\r\n");
    const afterPatch = scriptEditorStore.getSnapshot();
    expect(afterPatch.syncState).toBe("IN_SYNC");
    expect(afterPatch.appliedSceneRevision).toBe(6);
    expect(afterPatch.liveSceneRevision).toBe(6);
    expect(afterPatch.scriptRevision).toBe(2);
    expect(afterPatch.flashRanges).toHaveLength(1);
    expect(afterPatch.flashSequence).toBe(1);
  });

  it("transitions IN_SYNC -> SCENE_AHEAD_UNPATCHED when Option-A blocks patching", () => {
    scriptEditorStore.hydrateFromServer(makeHydrationPayload());
    const result = scriptEditorStore.applySurgicalPatchFromServer({
      expectedBufferRevision: scriptEditorStore.getSnapshot().bufferRevision,
      edits: [],
      newAppliedSourceSha256: "a".repeat(64),
      newSceneRevision: 6,
      newScriptRevision: 1,
      unpatchedItems: [
        {
          op_index: 0,
          scope: "base",
          entity_id: "mag_1",
          field_path: "material.Ms",
          reason: "Protected complex expression `0.89 / MU0`",
          editability: { kind: "complex_expr" },
          line: 4,
        },
      ],
    });

    expect(result).toBeNull();
    const state = scriptEditorStore.getSnapshot();
    expect(state.syncState).toBe("SCENE_AHEAD_UNPATCHED");
    expect(state.unpatchedSceneDrift).toBe(true);
    expect(state.unpatchedItems).toHaveLength(1);
  });

  it("transitions BUFFER_AHEAD + external scene revision bump -> DIVERGED and clears on markApplied", () => {
    scriptEditorStore.hydrateFromServer(makeHydrationPayload({ scene_revision: 5 }));
    const edited = BASE_SCRIPT.replace("20 * NM", "30 * NM");
    scriptEditorStore.dispatchBufferEdit(edited);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");

    scriptEditorStore.noteLiveSceneRevision(6);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("DIVERGED");

    scriptEditorStore.markApplied({
      source: edited,
      source_sha256: "c".repeat(64),
      script_revision: 2,
      scene_revision: 7,
      unsaved_to_disk: true,
    });

    const synced = scriptEditorStore.getSnapshot();
    expect(synced.syncState).toBe("IN_SYNC");
    expect(synced.appliedSceneRevision).toBe(7);
    expect(synced.liveSceneRevision).toBe(7);
    expect(synced.appliedSource).toBe(edited);
    expect(synced.unsavedToDisk).toBe(true);
  });

  it("keeps DISK_CONFLICT and RUN_LOCKED orthogonal to syncState", () => {
    scriptEditorStore.hydrateFromServer(makeHydrationPayload());
    scriptEditorStore.dispatchBufferEdit(`${BASE_SCRIPT}# note\n`);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");

    scriptEditorStore.markDiskConflict({
      diskSha256: "d".repeat(64),
      diskSource: "# changed on disk\n",
    });
    scriptEditorStore.setRunLocked(true, "active_accepted_run");

    const state = scriptEditorStore.getSnapshot();
    expect(state.syncState).toBe("BUFFER_AHEAD");
    expect(state.diskConflict).toBe(true);
    expect(state.diskSha256).toBe("d".repeat(64));
    expect(state.runLocked).toBe(true);
    expect(state.runLockedReason).toBe("active_accepted_run");

    scriptEditorStore.resolveDiskConflict({ action: "keep_buffer" });
    scriptEditorStore.setRunLocked(false);
    expect(scriptEditorStore.getSnapshot().diskConflict).toBe(false);
    expect(scriptEditorStore.getSnapshot().runLocked).toBe(false);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");

    // Explicit Reload from Disk replaces dirty BUFFER_AHEAD edits and discards savedEditorState
    const staleSavedState = EditorState.create({
      doc: scriptEditorStore.getSnapshot().bufferSource,
    });
    scriptEditorStore.saveEditorState(staleSavedState);
    scriptEditorStore.markDiskConflict({
      diskSha256: "d".repeat(64),
      diskSource: "# fresh disk content\n",
    });
    scriptEditorStore.resolveDiskConflict({
      action: "reload",
      payload: makeHydrationPayload({
        source: "# fresh disk content\n",
        source_sha256: "d".repeat(64),
        disk_sha256: "d".repeat(64),
        script_revision: 3,
      }),
    });
    const afterReload = scriptEditorStore.getSnapshot();
    expect(afterReload.bufferSource).toBe("# fresh disk content\n");
    expect(afterReload.appliedSource).toBe("# fresh disk content\n");
    expect(afterReload.syncState).toBe("IN_SYNC");
    expect(afterReload.diskConflict).toBe(false);
    expect(afterReload.hasSavedEditorState).toBe(false);
    expect(scriptEditorStore.getSavedEditorState()).toBeNull();
  });

  it("pins R3 consent strictly to (script_binding_id, binding_revision, script_sha256) and revokes on conflict or rebind", () => {
    const sharedSha = "e".repeat(64);
    scriptEditorStore.hydrateFromServer(
      makeHydrationPayload({
        script_binding_id: "bind-file-a",
        binding_revision: 1,
        source_sha256: sharedSha,
      }),
    );

    expect(scriptEditorStore.requiresExecutionConsent(sharedSha)).toBe(true);

    scriptEditorStore.recordExecutionConsent();
    expect(scriptEditorStore.requiresExecutionConsent(sharedSha)).toBe(false);
    expect(
      scriptEditorStore.hasExecutionConsent({
        scriptBindingId: "bind-file-a",
        bindingRevision: 1,
        scriptSha256: sharedSha,
      }),
    ).toBe(true);
    expect(
      buildScriptConsentKey({
        scriptBindingId: "bind-file-a",
        bindingRevision: 1,
        scriptSha256: sharedSha,
      }),
    ).toBe(`bind-file-a::1::${sharedSha}`);

    // Different file binding ID with IDENTICAL sha256 MUST require fresh R3 consent
    expect(
      scriptEditorStore.hasExecutionConsent({
        scriptBindingId: "bind-file-b",
        bindingRevision: 1,
        scriptSha256: sharedSha,
      }),
    ).toBe(false);

    // Same file binding ID with bumped binding_revision MUST require fresh R3 consent
    expect(
      scriptEditorStore.hasExecutionConsent({
        scriptBindingId: "bind-file-a",
        bindingRevision: 2,
        scriptSha256: sharedSha,
      }),
    ).toBe(false);

    // DISK_CONFLICT immediately revokes consent even for the same sha256
    scriptEditorStore.markDiskConflict({ diskSha256: "f".repeat(64) });
    expect(scriptEditorStore.requiresExecutionConsent(sharedSha)).toBe(true);
    expect(scriptEditorStore.hasExecutionConsent()).toBe(false);

    // Re-consent, then rebind to another file with identical bytes -> fresh consent required
    scriptEditorStore.resolveDiskConflict({ action: "keep_buffer" });
    scriptEditorStore.recordExecutionConsent();
    expect(scriptEditorStore.requiresExecutionConsent(sharedSha)).toBe(false);

    scriptEditorStore.hydrateFromServer(
      makeHydrationPayload({
        script_binding_id: "bind-file-b",
        binding_revision: 2,
        source_sha256: sharedSha,
      }),
    );
    expect(scriptEditorStore.requiresExecutionConsent(sharedSha)).toBe(true);
  });

  it("preserves live CodeMirror EditorState across tab unmount/remount and clears on session change", () => {
    scriptEditorStore.hydrateFromServer(makeHydrationPayload());
    const cmState = EditorState.create({
      doc: BASE_SCRIPT,
      selection: { anchor: 15 },
    });

    scriptEditorStore.saveEditorState(cmState);
    expect(scriptEditorStore.getSavedEditorState()).toBe(cmState);
    expect(scriptEditorStore.getSnapshot().hasSavedEditorState).toBe(true);

    // Toggle UI wrap preference — preserved across session change by default
    expect(scriptEditorStore.toggleLineWrap()).toBe(true);
    scriptEditorStore.recordExecutionConsent();

    scriptEditorStore.resetForSessionChange("sess-2");
    const afterReset = scriptEditorStore.getSnapshot();
    expect(afterReset.sessionId).toBe("sess-2");
    expect(afterReset.hydrated).toBe(false);
    expect(afterReset.bufferSource).toBe("");
    expect(afterReset.consentedBindings.size).toBe(0);
    expect(afterReset.hasSavedEditorState).toBe(false);
    expect(afterReset.lineWrap).toBe(true);
    expect(scriptEditorStore.getSavedEditorState()).toBeNull();
  });

  it("advances savedEditorState in place on surgical patch while unmounted and clears on divergent markApplied", () => {
    const unicodeScript = "\uFEFF# 🧲 strip\r\nm.Ms = 800e3\r\n";
    scriptEditorStore.hydrateFromServer(
      makeHydrationPayload({
        source: unicodeScript,
        scene_revision: 5,
        live_scene_revision: 5,
      }),
    );

    const saved = EditorState.create({
      doc: unicodeScript,
      selection: { anchor: 2 },
      extensions: [EditorState.lineSeparator.of("\r\n")],
    });
    scriptEditorStore.saveEditorState(saved);

    const byteStart = utf16OffsetToUtf8ByteOffset(
      unicodeScript,
      unicodeScript.indexOf("800e3"),
    );
    scriptEditorStore.applySurgicalPatchFromServer({
      expectedBufferRevision: scriptEditorStore.getSnapshot().bufferRevision,
      edits: [{ byte_start: byteStart, byte_end: byteStart + 5, replacement: "900e3" }],
      newAppliedSourceSha256: "b".repeat(64),
      newSceneRevision: 6,
      newScriptRevision: 2,
    });

    const updatedSaved = scriptEditorStore.getSavedEditorState();
    expect(updatedSaved).not.toBeNull();
    expect(updatedSaved?.sliceDoc()).toBe("\uFEFF# 🧲 strip\r\nm.Ms = 900e3\r\n");
    expect(updatedSaved?.selection.main.head).toBe(2);
    expect(scriptEditorStore.getSnapshot().hasSavedEditorState).toBe(true);

    // Divergent markApplied clears stale savedEditorState cleanly
    scriptEditorStore.markApplied({
      source: "# replaced externally\n",
      source_sha256: "c".repeat(64),
      script_revision: 3,
      scene_revision: 7,
    });
    expect(scriptEditorStore.getSavedEditorState()).toBeNull();
    expect(scriptEditorStore.getSnapshot().hasSavedEditorState).toBe(false);
  });

  it("renders SSR safely via getServerSnapshot without accessing window", () => {
    expect(typeof globalThis.window).toBe("undefined");
    expect(typeof globalThis.document).toBe("undefined");

    scriptEditorStore.hydrateFromServer(makeHydrationPayload());
    scriptEditorStore.dispatchBufferEdit("modified_on_client = 1\n");

    function SsrProbe() {
      const syncState = useScriptEditorState((state) => state.syncState);
      const lineWrap = useScriptEditorState((state) => state.lineWrap);
      return createElement("div", null, `${syncState}:${String(lineWrap)}`);
    }

    const html = renderToStaticMarkup(createElement(SsrProbe));
    expect(html).toBe("<div>IN_SYNC:false</div>");
    expect(scriptEditorStore.getServerSnapshot()).toBe(INITIAL_SCRIPT_EDITOR_STATE);
  });

  it("derives all five ScriptSyncState variants deterministically", () => {
    expect(
      deriveScriptSyncState({
        bufferSource: "a",
        appliedSource: "a",
        appliedSceneRevision: 1,
        liveSceneRevision: 1,
        unpatchedSceneDrift: false,
      }),
    ).toBe("IN_SYNC");
    expect(
      deriveScriptSyncState({
        bufferSource: "b",
        appliedSource: "a",
        appliedSceneRevision: 1,
        liveSceneRevision: 1,
        unpatchedSceneDrift: false,
      }),
    ).toBe("BUFFER_AHEAD");
    expect(
      deriveScriptSyncState({
        bufferSource: "a",
        appliedSource: "a",
        appliedSceneRevision: 1,
        liveSceneRevision: 2,
        unpatchedSceneDrift: false,
      }),
    ).toBe("SCENE_AHEAD");
    expect(
      deriveScriptSyncState({
        bufferSource: "a",
        appliedSource: "a",
        appliedSceneRevision: 1,
        liveSceneRevision: 2,
        unpatchedSceneDrift: true,
      }),
    ).toBe("SCENE_AHEAD_UNPATCHED");
    expect(
      deriveScriptSyncState({
        bufferSource: "b",
        appliedSource: "a",
        appliedSceneRevision: 1,
        liveSceneRevision: 2,
        unpatchedSceneDrift: false,
      }),
    ).toBe("DIVERGED");
  });

  it("rejects stale Inspector byte ranges after a raw buffer edit before fresh /analyze lands (Important #4)", () => {
    const initial = "import fullmag as fm\nm.Ms = 800e3\n";
    scriptEditorStore.hydrateFromServer(makeHydrationPayload({ source: initial }));
    const revAtAnalyze = scriptEditorStore.getSnapshot().bufferRevision;
    scriptEditorStore.setAnalysis(
      {
        surface: "study_builder",
        style: {
          line_ending: "lf",
          quote_style: "double",
          indent_width: 4,
          uses_tabs: false,
          trailing_comma: false,
          fm_alias: "fm",
          study_var: "study",
          has_bom: false,
        },
        cells: [],
        constants: [],
        commands: [],
        diagnostics: [],
        bindings: [],
        cursor_context: {
          kind: "document",
          cursor_byte: 0,
          position: { line: 1, column: 1 },
          span: { start: 0, end: initial.length },
        },
        has_syntax_errors: false,
        line_count: 2,
      },
      { bufferRevision: revAtAnalyze },
    );
    expect(scriptEditorStore.getSnapshot().analyzedBufferRevision).toBe(revAtAnalyze);

    const staleMsStart = utf16OffsetToUtf8ByteOffset(initial, initial.indexOf("800e3"));

    // User types a comment above line 1 while /analyze is still debouncing -> bufferRevision advances
    const edited = `# inserted comment\n${initial}`;
    scriptEditorStore.dispatchBufferEdit(edited);
    expect(scriptEditorStore.getSnapshot().bufferRevision).toBe(revAtAnalyze + 1);
    expect(scriptEditorStore.getSnapshot().analyzedBufferRevision).toBe(revAtAnalyze);

    // Guarded Inspector patch MUST reject stale byte offsets instead of corrupting the wrong bytes
    expect(() =>
      scriptEditorStore.applyInspectorTextPatch({
        edits: [
          {
            byte_start: staleMsStart,
            byte_end: staleMsStart + 5,
            replacement: "999e3",
          },
        ],
        expectedBufferRevision: revAtAnalyze,
        requireFreshAnalysis: true,
      }),
    ).toThrow(ScriptEditRevisionMismatchError);
    expect(scriptEditorStore.getSnapshot().bufferSource).toBe(edited);
  });

  it("preserves CRLF line breaks on multi-line CM6 patches in savedEditorState (Important #6b)", () => {
    const crlfScript = "import fullmag as fm\r\nfilm.Ms = 800e3\r\n";
    scriptEditorStore.hydrateFromServer(makeHydrationPayload({ source: crlfScript }));

    const saved = EditorState.create({
      doc: crlfScript,
      extensions: [EditorState.lineSeparator.of("\r\n")],
    });
    scriptEditorStore.saveEditorState(saved);

    const endByte = utf16OffsetToUtf8ByteOffset(crlfScript, crlfScript.length);
    scriptEditorStore.applyInspectorTextPatch({
      edits: [
        {
          byte_start: endByte,
          byte_end: endByte,
          replacement: "film.Aex = 13e-12\r\nfilm.alpha = 0.01\r\n",
        },
      ],
      expectedBufferRevision: scriptEditorStore.getSnapshot().bufferRevision,
    });

    const updated = scriptEditorStore.getSavedEditorState();
    expect(updated).not.toBeNull();
    expect(updated?.lineBreak).toBe("\r\n");
    expect(updated?.doc.lines).toBe(5);
    const sliced = updated!.sliceDoc();
    expect(sliced).toBe(
      "import fullmag as fm\r\nfilm.Ms = 800e3\r\nfilm.Aex = 13e-12\r\nfilm.alpha = 0.01\r\n",
    );
    expect(sliced.replace(/\r\n/g, "")).not.toContain("\n");
  });

  it("keeps appliedSceneRevision bound to appliedSource across Disjoint-Span Rebase (Critical #5b, Important #5, discardBufferEdits)", () => {
    const rev1Source = "import fullmag as fm\nm.Ms = 800e3\n";
    scriptEditorStore.hydrateFromServer(
      makeHydrationPayload({
        source: rev1Source,
        scene_revision: 1,
        live_scene_revision: 1,
      }),
    );

    // User makes a dirty buffer edit while scene is at rev 1
    const dirtySource = "import fullmag as fm\nm.Ms = 800e3\n# local note\n";
    scriptEditorStore.dispatchBufferEdit(dirtySource);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");

    // Approved Disjoint-Span Rebase incorporates rev-2 UI edit (800e3 -> 860e3) into bufferSource ONLY
    const startByte = utf16OffsetToUtf8ByteOffset(dirtySource, dirtySource.indexOf("800e3"));
    scriptEditorStore.applyRebasedBufferPatch({
      expectedBufferRevision: scriptEditorStore.getSnapshot().bufferRevision,
      edits: [{ byte_start: startByte, byte_end: startByte + 5, replacement: "860e3" }],
      rebasedSceneRevision: 2,
    });

    const afterRebase = scriptEditorStore.getSnapshot();
    expect(afterRebase.syncState).toBe("BUFFER_AHEAD");
    expect(afterRebase.appliedSource).toBe(rev1Source);
    expect(afterRebase.appliedSceneRevision).toBe(1);
    expect(afterRebase.rebasedSceneRevision).toBe(2);
    expect(afterRebase.liveSceneRevision).toBe(2);
    expect(afterRebase.bufferSource).toBe("import fullmag as fm\nm.Ms = 860e3\n# local note\n");

    // Invariant 1 (Critical #5b): Save Project at scene_revision=2 must NOT attach stale rev-1 appliedSource
    expect(resolveSyncedAppliedScriptSource({ scene_revision: 2 })).toBeNull();
    // Invariant 2 (Important #5): appliedSceneRevision stays 1 (cannot be paired with scene_revision=2)
    expect(afterRebase.appliedSceneRevision).not.toBe(2);

    // Subsequent typing in dirty buffer remains BUFFER_AHEAD, while a newer scene rev 3 transitions to DIVERGED
    scriptEditorStore.dispatchBufferEdit(`${afterRebase.bufferSource}# second note\n`);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");
    scriptEditorStore.noteLiveSceneRevision(3);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("DIVERGED");
    scriptEditorStore.noteLiveSceneRevision(2);
    expect(scriptEditorStore.getSnapshot().syncState).toBe("BUFFER_AHEAD");

    // Invariant 3: discardBufferEdits() reverts to stale rev-1 appliedSource -> SCENE_AHEAD (NOT false IN_SYNC)
    scriptEditorStore.discardBufferEdits();
    const afterDiscard = scriptEditorStore.getSnapshot();
    expect(afterDiscard.bufferSource).toBe(rev1Source);
    expect(afterDiscard.rebasedSceneRevision).toBeNull();
    expect(afterDiscard.appliedSceneRevision).toBe(1);
    expect(afterDiscard.liveSceneRevision).toBe(2);
    expect(afterDiscard.syncState).toBe("SCENE_AHEAD");

    // Also verify markApplied clears rebasedSceneRevision and resets analyzedBufferRevision when buffer changes
    scriptEditorStore.dispatchBufferEdit(dirtySource);
    const revAtAnalyze = scriptEditorStore.getSnapshot().bufferRevision;
    scriptEditorStore.setAnalysis(
      {
        surface: "study_builder",
        style: {
          line_ending: "lf",
          quote_style: "double",
          indent_width: 4,
          uses_tabs: false,
          trailing_comma: false,
          fm_alias: "fm",
          study_var: "study",
          has_bom: false,
        },
        cells: [],
        constants: [],
        commands: [],
        diagnostics: [],
        bindings: [],
        cursor_context: {
          kind: "document",
          cursor_byte: 0,
          position: { line: 1, column: 1 },
          span: { start: 0, end: dirtySource.length },
        },
        has_syntax_errors: false,
        line_count: 3,
      },
      { bufferRevision: revAtAnalyze },
    );
    scriptEditorStore.applyRebasedBufferPatch({
      expectedBufferRevision: scriptEditorStore.getSnapshot().bufferRevision,
      edits: [{ byte_start: startByte, byte_end: startByte + 5, replacement: "860e3" }],
      rebasedSceneRevision: 2,
    });
    expect(scriptEditorStore.getSnapshot().rebasedSceneRevision).toBe(2);

    const appliedRev3 = "import fullmag as fm\nm.Ms = 900e3\n";
    scriptEditorStore.markApplied({
      source: appliedRev3,
      source_sha256: "b".repeat(64),
      script_revision: 3,
      scene_revision: 3,
    });
    const afterApply = scriptEditorStore.getSnapshot();
    expect(afterApply.rebasedSceneRevision).toBeNull();
    expect(afterApply.appliedSceneRevision).toBe(3);
    expect(afterApply.analyzedBufferRevision).toBeNull();
    expect(afterApply.syncState).toBe("IN_SYNC");
  });
});
