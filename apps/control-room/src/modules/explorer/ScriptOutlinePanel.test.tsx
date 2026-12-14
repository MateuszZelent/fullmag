// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { LayoutController } from "@/kernel/layout/LayoutController";
import type { KernelApi } from "@/kernel/types";
import {
  scriptEditorStore,
  utf16OffsetToUtf8ByteOffset,
  type ScriptAnalysis,
} from "@/modules/script-editor/public";

import { EXPLORER_TABS } from "./explorerTabs";
import { explorerManifest } from "./manifest";
import {
  activateAndJumpToScript,
  formatOutlineCommandLabel,
  resolveModelNodeScriptTarget,
  ScriptOutlinePanel,
} from "./ScriptOutlinePanel";

const OUTLINE_SCRIPT = [
  "# %% Setup",
  "MS_PY = 800e3",
  "film = study.geometry(fm.Box(size=(100e-9, 100e-9, 10e-9)), Ms=MS_PY)",
  "# %% Relaxation",
  "study.stages.add_relax(name='relax')",
  "",
].join("\n");

function byteSpan(source: string, needle: string): { start: number; end: number } {
  const idx = source.indexOf(needle);
  if (idx < 0) throw new Error(`Missing needle: ${needle}`);
  return {
    start: utf16OffsetToUtf8ByteOffset(source, idx),
    end: utf16OffsetToUtf8ByteOffset(source, idx + needle.length),
  };
}

function createOutlineAnalysis(): ScriptAnalysis {
  const cell0 = byteSpan(OUTLINE_SCRIPT, "# %% Setup");
  const cell1 = byteSpan(OUTLINE_SCRIPT, "# %% Relaxation");
  const constDef = byteSpan(OUTLINE_SCRIPT, "MS_PY = 800e3");
  const constName = byteSpan(OUTLINE_SCRIPT, "MS_PY");
  const constVal = byteSpan(OUTLINE_SCRIPT, "800e3");
  const geomCmd = byteSpan(
    OUTLINE_SCRIPT,
    "film = study.geometry(fm.Box(size=(100e-9, 100e-9, 10e-9)), Ms=MS_PY)",
  );
  const relaxCmd = byteSpan(
    OUTLINE_SCRIPT,
    "study.stages.add_relax(name='relax')",
  );

  return {
    surface: "study_builder",
    style: {
      line_ending: "lf",
      quote_style: "single",
      indent_width: 4,
      uses_tabs: false,
      trailing_comma: false,
      fm_alias: "fm",
      study_var: "study",
      has_bom: false,
    },
    cells: [
      {
        index: 0,
        title: "Setup",
        header_span: cell0,
        body_span: { start: cell0.start, end: cell1.start },
        start_line: 1,
        end_line: 3,
        command_count: 1,
      },
      {
        index: 1,
        title: "Relaxation",
        header_span: cell1,
        body_span: { start: cell1.start, end: OUTLINE_SCRIPT.length },
        start_line: 4,
        end_line: 5,
        command_count: 1,
      },
    ],
    constants: [
      {
        name: "MS_PY",
        def_span: constDef,
        name_span: constName,
        value_span: constVal,
        line: 2,
        value_text: "800e3",
        numeric_value_si: 800_000,
        value_editability: { kind: "literal" },
        usage_spans: [{ start: geomCmd.end - 6, end: geomCmd.end - 1 }],
        usage_count: 1,
      },
    ],
    commands: [
      {
        callee: "study.geometry",
        command_id: "study.geometry",
        domain: "geometry",
        entity_id: "mag_film",
        handle_var: "film",
        span: geomCmd,
        start: { line: 3, column: 1 },
        end: { line: 3, column: 70 },
        func_end_line: 3,
        is_incomplete: false,
        has_kwargs_splat: false,
        editability: { kind: "literal" },
      },
      {
        callee: "study.stages.add_relax",
        command_id: "study.stages.add_relax",
        domain: "study",
        entity_id: "stage_relax",
        span: relaxCmd,
        start: { line: 5, column: 1 },
        end: { line: 5, column: 36 },
        func_end_line: 5,
        is_incomplete: false,
        has_kwargs_splat: false,
        editability: { kind: "literal" },
      },
    ],
    diagnostics: [
      {
        severity: "warning",
        code: "W001",
        message: "Missing explicit tolT tolerance",
        span: relaxCmd,
        start: { line: 5, column: 1 },
        end: { line: 5, column: 36 },
      },
    ],
    bindings: [
      {
        scope: "object",
        entity_id: "mag_film",
        field_path: "geometry",
        span: geomCmd,
        value_span: geomCmd,
        editability: { kind: "literal" },
      },
    ],
    cursor_context: {
      kind: "document",
      cursor_byte: 0,
      position: { line: 1, column: 1 },
      span: { start: 0, end: 0 },
    },
    has_syntax_errors: false,
    line_count: 6,
  };
}

const activeRoots: Array<{ root: Root; host: HTMLDivElement }> = [];

beforeAll(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
});

beforeEach(() => {
  scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });
  scriptEditorStore.hydrateFromServer({
    sessionId: "sess-outline-1",
    script_path: "/state/sessions/sess-outline-1/outline.py",
    source: OUTLINE_SCRIPT,
    origin: "generated",
    canonical: true,
    script_revision: 1,
    scene_revision: 1,
    live_scene_revision: 1,
    script_binding_id: "bind-outline-1",
    binding_revision: 1,
    source_sha256: "c".repeat(64),
    disk_sha256: "c".repeat(64),
    disk_write_policy: "direct",
    unsaved_to_disk: false,
    disk_drift: false,
    bindings: [],
    unpatched_scene_drift: false,
  });
  const analysis = createOutlineAnalysis();
  scriptEditorStore.setAnalysis(analysis);
  scriptEditorStore.setBindings(analysis.bindings);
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

describe("Explorer 8th tab Outline & Go to Script", () => {
  it("registers script-outline as an Explorer left-rail tab and supports explorer.activate-tab", () => {
    expect(EXPLORER_TABS).toHaveLength(10);
    const outlineTab = EXPLORER_TABS.find((t) => t.id === "script-outline");
    expect(outlineTab).toBeDefined();
    expect(outlineTab?.label).toBe("Outline");

    const activateCmd = explorerManifest.contributes?.commands?.find(
      (c) => c.id === "explorer.activate-tab",
    );
    expect(activateCmd).toBeDefined();
  });

  it("omits duplicate receiver handle_var prefix while preserving distinct assignment targets and line numbers", () => {
    expect(formatOutlineCommandLabel("fm.study", "fm")).toBe("fm.study");
    expect(formatOutlineCommandLabel("study.engine", "study")).toBe("study.engine");
    expect(formatOutlineCommandLabel("fm", "fm")).toBe("fm");
    expect(formatOutlineCommandLabel("study.geometry", "film")).toBe(
      "film = study.geometry",
    );

    const analysis = createOutlineAnalysis();
    scriptEditorStore.setAnalysis({
      ...analysis,
      commands: [
        {
          callee: "fm.study",
          command_id: "fm.study",
          domain: "runtime_solver",
          handle_var: "fm",
          span: { start: 0, end: 18 },
          start: { line: 4, column: 1 },
          end: { line: 4, column: 19 },
          func_end_line: 4,
          is_incomplete: false,
          has_kwargs_splat: false,
          editability: { kind: "literal" },
        },
        {
          callee: "study.engine",
          command_id: "study.engine",
          domain: "runtime_solver",
          handle_var: "study",
          span: { start: 19, end: 36 },
          start: { line: 5, column: 1 },
          end: { line: 5, column: 18 },
          func_end_line: 5,
          is_incomplete: false,
          has_kwargs_splat: false,
          editability: { kind: "literal" },
        },
        ...analysis.commands,
      ],
    });

    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const kernel = { bus, layout } as unknown as KernelApi;

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => {
      root.render(createElement(ScriptOutlinePanel, { kernel }));
    });
    activeRoots.push({ root, host });

    const cmd0 = host.querySelector('button[data-outline-item="command:0"]');
    const cmd1 = host.querySelector('button[data-outline-item="command:1"]');
    const cmd2 = host.querySelector('button[data-outline-item="command:2"]');
    expect(cmd0?.querySelector(".fm-script-outline__label")?.textContent).toBe(
      "fm.study",
    );
    expect(cmd0?.querySelector(".fm-script-outline__label")?.getAttribute("title")).toContain(
      "runtime_solver",
    );
    expect(cmd0?.querySelector(".fm-script-outline__meta")?.textContent).toBe("L4");
    expect(cmd1?.querySelector(".fm-script-outline__label")?.textContent).toBe(
      "study.engine",
    );
    expect(cmd1?.querySelector(".fm-script-outline__meta")?.textContent).toBe("L5");
    expect(cmd2?.querySelector(".fm-script-outline__label")?.textContent).toBe(
      "film = study.geometry",
    );
    expect(cmd2?.querySelector(".fm-script-outline__meta")?.textContent).toBe("L3");
  });

  it("renders Cells, Constants, Commands, and Diagnostics and jumps to script on click", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const kernel = { bus, layout } as unknown as KernelApi;

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => {
      root.render(createElement(ScriptOutlinePanel, { kernel }));
    });
    activeRoots.push({ root, host });

    expect(host.querySelector('[data-slot="script-outline-panel"]')).not.toBeNull();
    expect(host.textContent).toContain("Setup");
    expect(host.textContent).toContain("Relaxation");
    expect(host.textContent).toContain("MS_PY");
    expect(host.textContent).toContain("×1");
    expect(host.textContent).toContain("film = study.geometry");
    expect(host.textContent).toContain("Missing explicit tolT tolerance");

    // Clicking a cell switches center viewport to script-editor and dispatches jump
    const cellBtn = host.querySelector(
      'button[data-outline-item="cell:1"]',
    ) as HTMLButtonElement | null;
    expect(cellBtn).not.toBeNull();
    act(() => {
      cellBtn!.click();
    });
    expect(layout.get().activeViewportMainModuleId).toBe("script-editor");
    expect(layout.get().focusedSlot).toBe("viewport-main");
    expect(scriptEditorStore.getSnapshot().navigationRequest?.line).toBe(4);
    expect(scriptEditorStore.getSnapshot().navigationRequest?.focusEditor).toBe(true);
    expect(scriptEditorStore.getSnapshot().navigationRequest?.source).toBe("outline");

    // Clicking a diagnostic jumps to line 5
    const diagBtn = host.querySelector(
      'button[data-outline-item="diagnostic:0"]',
    ) as HTMLButtonElement | null;
    expect(diagBtn).not.toBeNull();
    act(() => {
      diagBtn!.click();
    });
    expect(scriptEditorStore.getSnapshot().navigationRequest?.line).toBe(5);
  });

  it("resolves Model tree items for Go to Script and preserves Split-Screen companion layout", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    layout.setActiveViewportMainModule("viewport-3d");
    layout.openCenterSplit("beside", "script-editor");
    const kernel = { bus, layout } as unknown as KernelApi;

    const target = resolveModelNodeScriptTarget(
      { id: "object:mag_film", objectId: "mag_film" },
      scriptEditorStore.getSnapshot(),
    );
    expect(target).not.toBeNull();
    expect(target?.line).toBe(3);

    activateAndJumpToScript(kernel, {
      byteStart: target!.byteStart,
      byteEnd: target!.byteEnd,
      line: target!.line,
      source: "explorer",
    });

    // Preserves 3D + Script Split-Screen without collapsing the companion!
    expect(layout.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(layout.get().viewportCompanion?.moduleId).toBe("script-editor");
    expect(layout.get().focusedCenterPane).toBe("companion");
    expect(scriptEditorStore.getSnapshot().navigationRequest?.line).toBe(3);
    expect(scriptEditorStore.getSnapshot().navigationRequest?.source).toBe("explorer");
  });
});
