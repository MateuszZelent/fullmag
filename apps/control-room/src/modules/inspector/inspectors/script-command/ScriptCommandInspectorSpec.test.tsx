// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import {
  isScriptCursorSelectionKind,
  selectionRefEquals,
  type ScriptCursorSelectionKind,
  type ScriptCursorSelectionRef,
  type Selection,
} from "@/kernel/selection/selectionTypes";
import {
  buildInsertKwargEdit,
  buildRemoveKwargEdit,
  buildScriptCursorSelection,
  formatPythonValuePreservingStyle,
  scriptEditorStore,
  utf16OffsetToUtf8ByteOffset,
  type DslSchema,
  type ScriptAnalysis,
} from "@/modules/script-editor/public";

import { shouldBypassDirtyGuardForScriptCursorTransition } from "../../InspectorDirtySelectionGuard";
import { INSPECTOR_ROUTES, resolveInspectorRoute } from "../../inspectorRouteCatalog";
import { ScriptCommandInspectorPanel } from "./ScriptCommandInspectorSpec";
import { findCommandSpecForCursor } from "./scriptCommandHelpers";

vi.mock("@radix-ui/react-tooltip", () => ({
  Provider: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => (
    <span data-slot="mock-tooltip-content">{children}</span>
  ),
}));

vi.mock("@radix-ui/react-hover-card", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => (
    <div data-slot="mock-hover-card">{children}</div>
  ),
}));

vi.mock("@radix-ui/react-dropdown-menu", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Group: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Sub: ({ children }: { children?: ReactNode }) => <>{children}</>,
  SubTrigger: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  SubContent: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  CheckboxItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioGroup: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
}));

vi.mock("@radix-ui/react-context-menu", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Group: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Sub: ({ children }: { children?: ReactNode }) => <>{children}</>,
  SubTrigger: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  SubContent: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  CheckboxItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioGroup: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
}));

const SAMPLE_SCRIPT = [
  "# %% Material & Geometry",
  "NM = 1e-9",
  "MS_PY = 800e3",
  "film = study.geometry(fm.Box(thickness=20 * NM), Ms=MS_PY, Aex=base_aex * 2)",
  "film.configure(",
  "",
].join("\n");

const SAMPLE_SCHEMA: DslSchema = {
  schema_version: "1.0.0",
  schema_sha256: "b".repeat(64),
  commands: {
    "study.geometry": {
      id: "study.geometry",
      name: "geometry",
      owner: "StudyBuilder",
      domain: "geometry",
      summary: "Register a magnetic geometry body.",
      params: [
        {
          name: "thickness",
          kind: "keyword",
          required: false,
          unit: "m",
          default_repr: "10 * NM",
        },
        {
          name: "Ms",
          kind: "keyword",
          required: false,
          unit: "A/m",
          default_repr: "800e3",
        },
        {
          name: "Aex",
          kind: "keyword",
          required: false,
          unit: "J/m",
          default_repr: "13e-12",
        },
        {
          name: "alpha",
          kind: "keyword",
          required: false,
          default_repr: "0.01",
        },
      ],
    },
    "study.stages.add_relax": {
      id: "study.stages.add_relax",
      name: "add_relax",
      owner: "StageBuilder",
      domain: "study",
      summary: "Add a relaxation stage.",
      params: [],
    },
    "film.configure": {
      id: "film.configure",
      name: "configure",
      owner: "GeometryMeshHandle",
      domain: "mesh",
      summary: "Configure mesh resolution for this geometry.",
      params: [
        {
          name: "cell_size",
          kind: "keyword",
          required: true,
          unit: "m",
          default_repr: "(5e-9, 5e-9, 5e-9)",
        },
        {
          name: "method",
          kind: "keyword",
          required: false,
          default_repr: '"fdm"',
        },
      ],
    },
  },
  attributes: {},
  enums: {},
  param_groups: {},
  quantities: [],
};

function byteSpanOf(source: string, needle: string): { start: number; end: number } {
  const idx = source.indexOf(needle);
  if (idx < 0) throw new Error(`Missing needle: ${needle}`);
  return {
    start: utf16OffsetToUtf8ByteOffset(source, idx),
    end: utf16OffsetToUtf8ByteOffset(source, idx + needle.length),
  };
}

function makeScriptRef(
  kind: ScriptCursorSelectionKind,
  overrides: Omit<ScriptCursorSelectionRef, "type" | "kind" | "nodeId"> & {
    nodeId?: string;
  },
): ScriptCursorSelectionRef {
  return {
    type: "script-cursor",
    kind,
    nodeId: overrides.nodeId ?? `script:${kind}:L${overrides.line}`,
    ...overrides,
  };
}

function makeScriptSelection(
  kind: ScriptCursorSelectionKind,
  label: string,
  ref: ScriptCursorSelectionRef,
): Selection {
  return {
    objectId: ref.entityId ?? null,
    nodeId: ref.nodeId,
    kind,
    label,
    ref,
    moduleSource: "script-editor",
  };
}

function setReactInputValue(input: HTMLInputElement, nextValue: string): void {
  const setter = Object.getOwnPropertyDescriptor(
    HTMLInputElement.prototype,
    "value",
  )?.set;
  setter?.call(input, nextValue);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
  input.dispatchEvent(new FocusEvent("blur", { bubbles: true }));
}

function buildSampleAnalysis(): ScriptAnalysis {
  const cellHeaderSpan = byteSpanOf(SAMPLE_SCRIPT, "# %% Material & Geometry");
  const constDefSpan = byteSpanOf(SAMPLE_SCRIPT, "MS_PY = 800e3");
  const constNameSpan = byteSpanOf(SAMPLE_SCRIPT, "MS_PY");
  const constValSpan = byteSpanOf(SAMPLE_SCRIPT, "800e3");
  const cmdSpan = byteSpanOf(
    SAMPLE_SCRIPT,
    "film = study.geometry(fm.Box(thickness=20 * NM), Ms=MS_PY, Aex=base_aex * 2)",
  );
  const thickArgSpan = byteSpanOf(SAMPLE_SCRIPT, "thickness=20 * NM");
  const thickValSpan = byteSpanOf(SAMPLE_SCRIPT, "20 * NM");
  const msArgSpan = byteSpanOf(SAMPLE_SCRIPT, "Ms=MS_PY");
  const msValSpan = {
    start: msArgSpan.start + 3,
    end: msArgSpan.end,
  };
  const aexArgSpan = byteSpanOf(SAMPLE_SCRIPT, "Aex=base_aex * 2");
  const aexValSpan = byteSpanOf(SAMPLE_SCRIPT, "base_aex * 2");
  const incSpan = byteSpanOf(SAMPLE_SCRIPT, "film.configure(");

  return {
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
    cells: [
      {
        index: 0,
        title: "Material & Geometry",
        header_span: cellHeaderSpan,
        body_span: { start: cellHeaderSpan.start, end: SAMPLE_SCRIPT.length },
        start_line: 1,
        end_line: 5,
        command_count: 2,
      },
    ],
    constants: [
      {
        name: "MS_PY",
        def_span: constDefSpan,
        name_span: constNameSpan,
        value_span: constValSpan,
        line: 3,
        value_text: "800e3",
        numeric_value_si: 800_000,
        value_editability: { kind: "literal" },
        usage_spans: [
          msValSpan,
          { start: msValSpan.end + 1, end: msValSpan.end + 6 },
        ],
        usage_count: 2,
      },
    ],
    commands: [
      {
        callee: "study.geometry",
        command_id: "study.geometry",
        domain: "geometry",
        entity_id: "film",
        handle_var: "film",
        span: cmdSpan,
        start: { line: 4, column: 1 },
        end: { line: 4, column: 77 },
        func_end_line: 4,
        is_incomplete: false,
        has_kwargs_splat: false,
        editability: { kind: "literal" },
        args: [
          {
            name: "thickness",
            span: thickArgSpan,
            value_span: thickValSpan,
            value_text: "20 * NM",
            is_kwargs_splat: false,
            editability: {
              kind: "unit_scaled_literal",
              factor_symbol: "NM",
              scale_si: 1e-9,
            },
            evaluated_value: 20e-9,
          },
          {
            name: "Ms",
            span: msArgSpan,
            value_span: msValSpan,
            value_text: "MS_PY",
            is_kwargs_splat: false,
            editability: {
              kind: "single_const_ref",
              symbol: "MS_PY",
              def_span: constDefSpan,
              usage_count: 2,
            },
            evaluated_value: 800_000,
          },
          {
            name: "Aex",
            span: aexArgSpan,
            value_span: aexValSpan,
            value_text: "base_aex * 2",
            is_kwargs_splat: false,
            editability: { kind: "complex_expr" },
          },
        ],
      },
      {
        callee: "film.configure",
        command_id: "film.configure",
        domain: "mesh",
        span: incSpan,
        start: { line: 5, column: 1 },
        end: { line: 5, column: 16 },
        func_end_line: 5,
        is_incomplete: true,
        has_kwargs_splat: false,
        editability: { kind: "literal" },
        args: [],
      },
    ],
    diagnostics: [],
    bindings: [],
    cursor_context: {
      kind: "command",
      cursor_byte: cmdSpan.start,
      position: { line: 4, column: 1 },
      span: cmdSpan,
      callee: "study.geometry",
      command_id: "study.geometry",
      domain: "geometry",
    },
    has_syntax_errors: false,
    line_count: 6,
  };
}

const activeRoots: Array<{ root: Root; host: HTMLDivElement }> = [];

function mountPanel(selection: Selection) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(createElement(ScriptCommandInspectorPanel, { selection }));
  });
  activeRoots.push({ root, host });
  return { root, host };
}

beforeAll(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
});

beforeEach(() => {
  scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });
  scriptEditorStore.hydrateFromServer({
    sessionId: "sess-insp-1",
    script_path: "/state/sessions/sess-insp-1/film.py",
    source: SAMPLE_SCRIPT,
    origin: "user_file",
    canonical: true,
    script_revision: 1,
    scene_revision: 2,
    live_scene_revision: 2,
    script_binding_id: "bind-insp-1",
    binding_revision: 1,
    source_sha256: "a".repeat(64),
    disk_sha256: "a".repeat(64),
    disk_write_policy: "direct",
    unsaved_to_disk: false,
    disk_drift: false,
    bindings: [],
    unpatched_scene_drift: false,
  });
  scriptEditorStore.setDslSchema(SAMPLE_SCHEMA);
  scriptEditorStore.setAnalysis(buildSampleAnalysis());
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

describe("5-Context Dynamic Command Inspector (ADR 0091)", () => {
  it("registers all 5 script.* routes in INSPECTOR_ROUTES, resolves aliased receivers, and bypasses dirty-selection guard across script cursor transitions", () => {
    const kinds = [
      "script.command",
      "script.incomplete",
      "script.constant",
      "script.cell",
      "script.document",
    ] as const;

    for (const kind of kinds) {
      expect(isScriptCursorSelectionKind(kind)).toBe(true);
      const route = resolveInspectorRoute(kind);
      expect(route).not.toBeNull();
      expect(route?.component).toBe(ScriptCommandInspectorPanel);
    }
    expect(INSPECTOR_ROUTES.some((r) => r.id === "script-command")).toBe(true);

    // Receiver alias normalization (e.g. `s.stages.add_relax` -> `study.stages.add_relax`)
    expect(
      findCommandSpecForCursor(SAMPLE_SCHEMA, null, "s.stages.add_relax", "s")?.id,
    ).toBe("study.stages.add_relax");

    const refA = makeScriptRef("script.command", {
      byteStart: 20,
      byteEnd: 80,
      line: 4,
      column: 1,
      callee: "study.geometry",
    });
    const refB = makeScriptRef("script.constant", {
      byteStart: 10,
      byteEnd: 23,
      line: 3,
      column: 1,
      constName: "MS_PY",
    });
    expect(selectionRefEquals(refA, { ...refA })).toBe(true);
    expect(selectionRefEquals(refA, refB)).toBe(false);

    const selA = makeScriptSelection("script.command", "study.geometry", refA);
    const selB = makeScriptSelection("script.constant", "MS_PY", refB);
    const objRoot: Selection = {
      objectId: "film",
      nodeId: "model:object:film",
      kind: "object.root",
      label: "film",
      ref: {
        type: "scene-object",
        kind: "object.root",
        nodeId: "model:object:film",
        objectId: "film",
        visualizationTargetId: "object:film",
      },
      moduleSource: "explorer",
    };
    const objMat: Selection = {
      objectId: "film",
      nodeId: "model:object:film:material",
      kind: "object.material",
      label: "Permalloy",
      ref: {
        type: "scene-object",
        kind: "object.material",
        nodeId: "model:object:film:material",
        objectId: "film",
        visualizationTargetId: "object:film",
      },
      moduleSource: "explorer",
    };

    expect(shouldBypassDirtyGuardForScriptCursorTransition(selA, selB)).toBe(true);
    expect(shouldBypassDirtyGuardForScriptCursorTransition(selA, objRoot)).toBe(true);
    expect(shouldBypassDirtyGuardForScriptCursorTransition(objRoot, objMat)).toBe(false);
  });

  it("edits rendered DOM inputs in script.command, script.constant, and script.cell and patches bufferSource atomically", () => {
    // 1. script.command: edit rendered quantity input `thickness` (`20 * NM` -> `25 * NM`)
    const cmdSpan = byteSpanOf(
      SAMPLE_SCRIPT,
      "film = study.geometry(fm.Box(thickness=20 * NM), Ms=MS_PY, Aex=base_aex * 2)",
    );
    const cmdRef = makeScriptRef("script.command", {
      byteStart: cmdSpan.start,
      byteEnd: cmdSpan.end,
      line: 4,
      column: 1,
      callee: "study.geometry",
      commandId: "study.geometry",
      domain: "geometry",
      entityId: "film",
    });
    const cmdMount = mountPanel(
      makeScriptSelection("script.command", "study.geometry", cmdRef),
    );
    const thicknessInput = cmdMount.host.querySelector(
      'input.fm-inspector-field__input',
    ) as HTMLInputElement | null;
    expect(thicknessInput).not.toBeNull();

    act(() => {
      setReactInputValue(thicknessInput!, "25");
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain(
      "thickness=25 * NM",
    );

    // 2. script.constant: edit rendered number input `MS_PY` (`800e3` -> `9e5` / `900e3`)
    const constSpan = byteSpanOf(
      scriptEditorStore.getSnapshot().bufferSource,
      "MS_PY = 800e3",
    );
    const constRef = makeScriptRef("script.constant", {
      byteStart: constSpan.start,
      byteEnd: constSpan.end,
      line: 3,
      column: 1,
      constName: "MS_PY",
    });
    const constMount = mountPanel(
      makeScriptSelection("script.constant", "MS_PY", constRef),
    );
    const constInput = constMount.host.querySelector(
      "input.fm-inspector-field__input",
    ) as HTMLInputElement | null;
    expect(constInput).not.toBeNull();

    act(() => {
      setReactInputValue(constInput!, "900000");
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain("MS_PY = 9e5");

    // 3. script.cell: edit rendered cell title input (`# %% Material & Geometry` -> `# %% Permalloy Stack`)
    const cellSpan = byteSpanOf(
      scriptEditorStore.getSnapshot().bufferSource,
      "# %% Material & Geometry",
    );
    const cellRef = makeScriptRef("script.cell", {
      byteStart: cellSpan.start,
      byteEnd: cellSpan.end,
      line: 1,
      column: 1,
      cellIndex: 0,
      cellTitle: "Material & Geometry",
    });
    const cellMount = mountPanel(
      makeScriptSelection("script.cell", "Material & Geometry", cellRef),
    );
    const titleInput = cellMount.host.querySelector(
      'input[type="text"]',
    ) as HTMLInputElement | null;
    expect(titleInput).not.toBeNull();

    act(() => {
      setReactInputValue(titleInput!, "Permalloy Stack");
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain(
      "# %% Permalloy Stack",
    );
  });

  it("renders Context 1 (script.command) through InspectorTemplate with Option A dual buttons, protected cards, Override locally editability flip, and optional param +/-", () => {
    const cmdSpan = byteSpanOf(
      SAMPLE_SCRIPT,
      "film = study.geometry(fm.Box(thickness=20 * NM), Ms=MS_PY, Aex=base_aex * 2)",
    );
    const cmdRef = makeScriptRef("script.command", {
      byteStart: cmdSpan.start,
      byteEnd: cmdSpan.end,
      line: 4,
      column: 1,
      callee: "study.geometry",
      commandId: "study.geometry",
      domain: "geometry",
      entityId: "film",
    });
    const { host } = mountPanel(
      makeScriptSelection("script.command", "study.geometry", cmdRef),
    );

    expect(host.querySelector('[data-slot="inspector-root"]')).not.toBeNull();
    expect(host.textContent).toContain("study.geometry");

    const buttons = Array.from(host.querySelectorAll("button"));
    const editConstBtn = buttons.find((b) =>
      b.textContent?.includes("Edit MS_PY (2 usages)"),
    );
    const overrideBtn = buttons.find((b) =>
      b.textContent?.includes("Override locally"),
    );
    expect(editConstBtn).toBeDefined();
    expect(overrideBtn).toBeDefined();

    // Option A: ComplexExpr shows protected read-only notice and never overwrites Aex
    expect(host.textContent).toContain("Aex is protected (Option A)");
    expect(host.textContent).toContain("base_aex * 2");

    // Clicking "Edit MS_PY (2 usages)" jumps cursor to MS_PY definition line 3
    act(() => {
      editConstBtn!.click();
    });
    const nav = scriptEditorStore.getSnapshot().navigationRequest;
    expect(nav).not.toBeNull();
    expect(nav?.line).toBe(3);
    expect(nav?.focusEditor).toBe(true);

    // Clicking "Override locally" replaces ONLY call-site Ms=MS_PY -> Ms=800e3 AND flips arg editability to literal
    act(() => {
      overrideBtn!.click();
    });
    const afterOverride = scriptEditorStore.getSnapshot().bufferSource;
    expect(afterOverride).toContain("MS_PY = 800e3");
    expect(afterOverride).toContain("Ms=800e3");
    expect(afterOverride).toContain("Aex=base_aex * 2");
    expect(
      scriptEditorStore.getSnapshot().analysis?.commands[0]?.args?.[1]?.editability.kind,
    ).toBe("literal");

    // Clicking "+ alpha" inserts optional kwarg before closing paren
    const addAlphaBtn = Array.from(host.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "alpha",
    );
    expect(addAlphaBtn).toBeDefined();
    act(() => {
      addAlphaBtn!.click();
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain("alpha=0.01)");
  });

  it("preserves unit-scaled literal notation (20 * NM -> 25 * NM -> 100 * NM -> 50 * NM) across rapid slider ticks without byte drift", () => {
    const formatted = formatPythonValuePreservingStyle("20 * NM", 25e-9, {
      kind: "unit_scaled_literal",
      factor_symbol: "NM",
      scale_si: 1e-9,
    });
    expect(formatted).toBe("25 * NM");

    const arg1 = scriptEditorStore.getSnapshot().analysis!.commands[0]!.args![0]!;
    scriptEditorStore.applyInspectorTextPatch({
      edits: [
        {
          byte_start: arg1.value_span.start,
          byte_end: arg1.value_span.end,
          replacement: "25 * NM",
        },
      ],
      coalesceKey: "script.command:thickness",
      timestampMs: 5_000,
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain("thickness=25 * NM");

    const arg2 = scriptEditorStore.getSnapshot().analysis!.commands[0]!.args![0]!;
    expect(arg2.value_text).toBe("25 * NM");
    scriptEditorStore.applyInspectorTextPatch({
      edits: [
        {
          byte_start: arg2.value_span.start,
          byte_end: arg2.value_span.end,
          replacement: "100 * NM",
        },
      ],
      coalesceKey: "script.command:thickness",
      timestampMs: 5_100,
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain("thickness=100 * NM");
    expect(scriptEditorStore.getSnapshot().lastInspectorPatch?.coalesce).toBe(true);

    const arg3 = scriptEditorStore.getSnapshot().analysis!.commands[0]!.args![0]!;
    expect(arg3.value_text).toBe("100 * NM");
    scriptEditorStore.applyInspectorTextPatch({
      edits: [
        {
          byte_start: arg3.value_span.start,
          byte_end: arg3.value_span.end,
          replacement: "50 * NM",
        },
      ],
      coalesceKey: "script.command:thickness",
      timestampMs: 5_200,
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain(
      "fm.Box(thickness=50 * NM), Ms=MS_PY",
    );
  });

  it("formats tuple/vector/sequence literals without wrapping them into Python strings (Important #4)", () => {
    const tupleParam = {
      annotation: "tuple[float, float, float]",
      control: "vector",
    };

    expect(
      formatPythonValuePreservingStyle(
        "(100e-9, 50e-9, 10e-9)",
        "(200e-9, 50e-9, 10e-9)",
        { kind: "literal" },
        tupleParam,
      ),
    ).toBe("(200e-9, 50e-9, 10e-9)");

    expect(
      formatPythonValuePreservingStyle(
        "(100e-9, 50e-9, 10e-9)",
        "200e-9, 60e-9, 10e-9",
        { kind: "literal" },
        tupleParam,
      ),
    ).toBe("(200e-9, 60e-9, 10e-9)");

    expect(
      formatPythonValuePreservingStyle(
        "[1, 0, 0]",
        "0, 1, 0",
        { kind: "literal" },
        { annotation: "list[float]" },
      ),
    ).toBe("[0, 1, 0]");

    expect(
      formatPythonValuePreservingStyle(
        "(100 * NM, 50 * NM, 10 * NM)",
        "(200 * NM, 50 * NM, 10 * NM)",
        { kind: "literal" },
        tupleParam,
      ),
    ).toBe("(200 * NM, 50 * NM, 10 * NM)");

    // Invalid non-tuple string refuses to corrupt tuple into a quoted string
    expect(
      formatPythonValuePreservingStyle(
        "(100e-9, 50e-9, 10e-9)",
        "invalid_not_a_tuple",
        { kind: "literal" },
        tupleParam,
      ),
    ).toBe("(100e-9, 50e-9, 10e-9)");

    // Regular string params still format as quoted Python strings
    expect(
      formatPythonValuePreservingStyle(
        '"film"',
        "free_layer",
        { kind: "literal" },
        { annotation: "str" },
      ),
    ).toBe('"free_layer"');

    // dsl_schema.v1 "vector3" and "vector2" controls match sequence formatting directly
    expect(
      formatPythonValuePreservingStyle(
        "",
        "100e-9, 50e-9, 10e-9",
        { kind: "literal" },
        { control: "vector3" },
      ),
    ).toBe("(100e-9, 50e-9, 10e-9)");
    expect(
      formatPythonValuePreservingStyle(
        "",
        "10, 20",
        { kind: "literal" },
        { control: "vector2" },
      ),
    ).toBe("(10, 20)");
  });

  it("renders Context 2 (script.incomplete), Context 3 (script.constant), Context 4 (script.cell), and Context 5 (script.document) through InspectorTemplate", () => {
    const incSpan = byteSpanOf(SAMPLE_SCRIPT, "film.configure(");
    const incRef = makeScriptRef("script.incomplete", {
      byteStart: incSpan.start,
      byteEnd: incSpan.end,
      line: 5,
      column: 16,
      callee: "film.configure",
      commandId: "film.configure",
      domain: "mesh",
    });
    const inc = mountPanel(
      makeScriptSelection("script.incomplete", "film.configure", incRef),
    );
    expect(inc.host.querySelector('[data-slot="inspector-root"]')).not.toBeNull();
    expect(inc.host.textContent).toContain("film.configure(cell_size, method)");
    const insertCellSizeBtn = Array.from(inc.host.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("cell_size"),
    );
    expect(insertCellSizeBtn).toBeDefined();
    act(() => {
      insertCellSizeBtn!.click();
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain(
      "film.configure(cell_size=(5e-9, 5e-9, 5e-9))",
    );

    const constSpan = byteSpanOf(SAMPLE_SCRIPT, "MS_PY = 800e3");
    const constRef = makeScriptRef("script.constant", {
      byteStart: constSpan.start,
      byteEnd: constSpan.end,
      line: 3,
      column: 1,
      constName: "MS_PY",
    });
    const cst = mountPanel(
      makeScriptSelection("script.constant", "MS_PY", constRef),
    );
    expect(cst.host.querySelector('[data-slot="inspector-root"]')).not.toBeNull();
    expect(cst.host.textContent).toContain("Shared across 2 sites");
    const usageLinks = cst.host.querySelectorAll(
      '[data-testid="constant-usage-links"] button',
    );
    expect(usageLinks.length).toBe(2);

    const cellSpan = byteSpanOf(SAMPLE_SCRIPT, "# %% Material & Geometry");
    const cellRef = makeScriptRef("script.cell", {
      byteStart: cellSpan.start,
      byteEnd: cellSpan.end,
      line: 1,
      column: 1,
      cellIndex: 0,
      cellTitle: "Material & Geometry",
    });
    const cell = mountPanel(
      makeScriptSelection("script.cell", "Material & Geometry", cellRef),
    );
    expect(cell.host.querySelector('[data-slot="inspector-root"]')).not.toBeNull();
    const foldBtn = Array.from(cell.host.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Fold / Unfold cell"),
    );
    expect(foldBtn).toBeDefined();
    act(() => {
      foldBtn!.click();
    });
    expect(scriptEditorStore.getSnapshot().foldToggleRequest?.line).toBe(1);

    const docRef = makeScriptRef("script.document", {
      byteStart: 0,
      byteEnd: 0,
      line: 1,
      column: 1,
    });
    const doc = mountPanel(makeScriptSelection("script.document", "film.py", docRef));
    expect(doc.host.querySelector('[data-slot="inspector-root"]')).not.toBeNull();
    const addFieldBtn = Array.from(doc.host.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Add Field"),
    );
    expect(addFieldBtn).toBeDefined();
    act(() => {
      addFieldBtn!.click();
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain("study.b_ext(");
  });

  it("supports clean buildInsertKwargEdit and buildRemoveKwargEdit helpers", () => {
    const src = "s.geometry(a=1, b=2)";
    const cmdSpan = { start: 0, end: src.length };
    const insertEdit = buildInsertKwargEdit(src, cmdSpan, "c", "3");
    expect(insertEdit).not.toBeNull();
    expect(insertEdit?.replacement).toBe(", c=3");

    const bIdx = src.indexOf("b=2");
    const removeEdit = buildRemoveKwargEdit(src, { start: bIdx, end: bIdx + 3 });
    expect(removeEdit).not.toBeNull();
    const next =
      src.slice(0, removeEdit!.byte_start) +
      removeEdit!.replacement +
      src.slice(removeEdit!.byte_end);
    expect(next).toBe("s.geometry(a=1)");
  });

  it("renders interactive controls for handle attributes, quantity_or_auto, string_list, nested call jump, >8 optional params, and Material Library patching", () => {
    const richScript = [
      "import fullmag as fm",
      "MS_PY = 800e3",
      'study = fm.study("demo")',
      'film = study.geometry(fm.Box(size=(100e-9, 50e-9, 10e-9)), name="film")',
      "film.Ms = MS_PY",
      "film.Aex = 13e-12",
      'study.stages.add_run(duration=2e-9, dt="auto", quantities=("mx", "my"))',
      "",
    ].join("\n");

    const richSchema: DslSchema = {
      schema_version: "dsl_schema.v1",
      schema_sha256: "c".repeat(64),
      commands: {
        "study.geometry": {
          id: "study.geometry",
          name: "geometry",
          owner: "study",
          domain: "geometry",
          summary: "Register a magnetic body in the study.",
          params: [
            { name: "shape", required: true, meaning: "Geometry primitive or CSG shape." },
            { name: "name", control: "text", meaning: "Canonical object name." },
            ...Array.from({ length: 10 }, (_, idx) => ({
              name: `opt_param_${idx + 1}`,
              control: "number",
              meaning: `Optional parameter ${idx + 1}`,
            })),
          ],
        },
        "fm.Box": {
          id: "fm.Box",
          name: "Box",
          owner: "fm",
          domain: "geometry",
          summary: "Axis-aligned rectangular box.",
          params: [
            { name: "size", unit: "m", control: "vec3", meaning: "Box dimensions (Lx, Ly, Lz)." },
          ],
        },
        "study.stages.add_run": {
          id: "study.stages.add_run",
          name: "add_run",
          owner: "study.stages",
          domain: "stages",
          summary: "Append a time-domain LLG stage.",
          params: [
            { name: "duration", unit: "s", control: "quantity", required: true, meaning: "Run duration." },
            { name: "dt", unit: "s", control: "quantity_or_auto", meaning: "Timestep or auto." },
            {
              name: "quantities",
              control: "string_list",
              choices_ref: "TABLE_QTYS",
              meaning: "Scalar quantities to record.",
            },
          ],
        },
      },
      attributes: {
        "MagnetHandle.Aex": {
          id: "MagnetHandle.Aex",
          name: "Aex",
          owner: "MagnetHandle",
          domain: "material",
          unit: "J/m",
          quantity_id: "mat_aex",
          control: "quantity",
          summary: "Exchange stiffness constant.",
        },
        "MagnetHandle.Ms": {
          id: "MagnetHandle.Ms",
          name: "Ms",
          owner: "MagnetHandle",
          domain: "material",
          unit: "A/m",
          quantity_id: "mat_ms",
          control: "quantity",
          summary: "Saturation magnetization.",
        },
      },
      enums: {
        TABLE_QTYS: {
          id: "TABLE_QTYS",
          values: ["mx", "my", "mz", "e_total"],
          labels: {
            mx: "Mean mx",
            my: "Mean my",
            mz: "Mean mz",
            e_total: "Total energy",
          },
        },
      },
      param_groups: {},
      quantities: [
        {
          id: "mat_aex",
          label: "Exchange stiffness",
          description: "Heisenberg continuum exchange stiffness.",
          shape: "scalar",
          unit: "J/m",
          location: "cell",
          domain: "material",
          n_comp: 1,
          ui_exposed: true,
          supports_history: false,
          supports_export: true,
        },
      ],
    };

    const geomSpan = byteSpanOf(
      richScript,
      'film = study.geometry(fm.Box(size=(100e-9, 50e-9, 10e-9)), name="film")',
    );
    const boxSpan = byteSpanOf(richScript, "fm.Box(size=(100e-9, 50e-9, 10e-9))");
    const msSpan = byteSpanOf(richScript, "film.Ms = MS_PY");
    const msValSpan = { start: msSpan.end - "MS_PY".length, end: msSpan.end };
    const msDefSpan = byteSpanOf(richScript, "MS_PY = 800e3");
    const aexSpan = byteSpanOf(richScript, "film.Aex = 13e-12");
    const aexValSpan = byteSpanOf(richScript, "13e-12");
    const runSpan = byteSpanOf(
      richScript,
      'study.stages.add_run(duration=2e-9, dt="auto", quantities=("mx", "my"))',
    );
    const dtArgSpan = byteSpanOf(richScript, 'dt="auto"');
    const dtValSpan = byteSpanOf(richScript, '"auto"');
    const qtyArgSpan = byteSpanOf(richScript, 'quantities=("mx", "my")');
    const qtyValSpan = byteSpanOf(richScript, '("mx", "my")');
    const durArgSpan = byteSpanOf(richScript, "duration=2e-9");
    const durValSpan = byteSpanOf(richScript, "2e-9");

    const richAnalysis: ScriptAnalysis = {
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
      commands: [
        {
          callee: "study.geometry",
          command_id: "study.geometry",
          domain: "geometry",
          entity_id: "film",
          handle_var: "film",
          span: geomSpan,
          start: { line: 4, column: 1 },
          end: { line: 4, column: 71 },
          func_end_line: 4,
          is_incomplete: false,
          has_kwargs_splat: false,
          editability: { kind: "literal" },
          args: [
            {
              positional_index: 0,
              span: boxSpan,
              value_span: boxSpan,
              value_text: "fm.Box(size=(100e-9, 50e-9, 10e-9))",
              is_kwargs_splat: false,
              editability: { kind: "complex_expr" },
            },
          ],
        },
        {
          callee: "fm.Box",
          command_id: "fm.Box",
          domain: "geometry",
          span: boxSpan,
          start: { line: 4, column: 23 },
          end: { line: 4, column: 58 },
          func_end_line: 4,
          is_incomplete: false,
          has_kwargs_splat: false,
          editability: { kind: "literal" },
          args: [],
        },
        {
          callee: "film.Ms",
          command_id: "MagnetHandle.Ms",
          domain: "material",
          entity_id: "film",
          handle_var: "film",
          attribute_name: "Ms",
          span: msSpan,
          start: { line: 5, column: 1 },
          end: { line: 5, column: 16 },
          func_end_line: 5,
          is_incomplete: false,
          has_kwargs_splat: false,
          editability: {
            kind: "single_const_ref",
            symbol: "MS_PY",
            def_span: msDefSpan,
            usage_count: 1,
          },
          args: [
            {
              name: "Ms",
              span: msValSpan,
              value_span: msValSpan,
              value_text: "MS_PY",
              is_kwargs_splat: false,
              editability: {
                kind: "single_const_ref",
                symbol: "MS_PY",
                def_span: msDefSpan,
                usage_count: 1,
              },
              evaluated_value: 800_000,
            },
          ],
        },
        {
          callee: "film.Aex",
          command_id: "MagnetHandle.Aex",
          domain: "material",
          entity_id: "film",
          handle_var: "film",
          attribute_name: "Aex",
          span: aexSpan,
          start: { line: 6, column: 1 },
          end: { line: 6, column: 18 },
          func_end_line: 6,
          is_incomplete: false,
          has_kwargs_splat: false,
          editability: { kind: "literal" },
          args: [
            {
              name: "Aex",
              span: aexValSpan,
              value_span: aexValSpan,
              value_text: "13e-12",
              is_kwargs_splat: false,
              editability: { kind: "literal" },
              evaluated_value: 13e-12,
            },
          ],
        },
        {
          callee: "study.stages.add_run",
          command_id: "study.stages.add_run",
          domain: "stages",
          span: runSpan,
          start: { line: 7, column: 1 },
          end: { line: 7, column: 72 },
          func_end_line: 7,
          is_incomplete: false,
          has_kwargs_splat: false,
          editability: { kind: "literal" },
          args: [
            {
              name: "duration",
              span: durArgSpan,
              value_span: durValSpan,
              value_text: "2e-9",
              is_kwargs_splat: false,
              editability: { kind: "literal" },
              evaluated_value: 2e-9,
            },
            {
              name: "dt",
              span: dtArgSpan,
              value_span: dtValSpan,
              value_text: '"auto"',
              is_kwargs_splat: false,
              editability: { kind: "literal" },
              evaluated_value: "auto",
            },
            {
              name: "quantities",
              span: qtyArgSpan,
              value_span: qtyValSpan,
              value_text: '("mx", "my")',
              is_kwargs_splat: false,
              editability: { kind: "literal" },
              evaluated_value: ["mx", "my"],
            },
          ],
        },
      ],
      diagnostics: [],
      bindings: [],
      cursor_context: {
        kind: "command",
        cursor_byte: geomSpan.start,
        position: { line: 4, column: 1 },
        span: geomSpan,
        callee: "study.geometry",
        command_id: "study.geometry",
        domain: "geometry",
      },
      has_syntax_errors: false,
      line_count: 8,
    };

    scriptEditorStore.hydrateFromServer({
      sessionId: "sess-rich-1",
      script_path: "/state/sessions/sess-rich-1/rich.py",
      source: richScript,
      origin: "user_file",
      canonical: true,
      script_revision: 1,
      scene_revision: 1,
      live_scene_revision: 1,
      script_binding_id: "bind-rich-1",
      binding_revision: 1,
      source_sha256: "d".repeat(64),
      disk_sha256: "d".repeat(64),
      disk_write_policy: "direct",
      unsaved_to_disk: false,
      disk_drift: false,
      bindings: [],
      unpatched_scene_drift: false,
    });
    scriptEditorStore.setDslSchema(richSchema);
    scriptEditorStore.setAnalysis(richAnalysis);
    scriptEditorStore.setMaterialLibraryEntries([
      {
        id: "builtin:permalloy",
        name: "Permalloy (Ni80Fe20)",
        summary: "Standard soft ferromagnet",
        kind: "builtin",
        materialClass: "ferromagnet",
        family: "permalloy",
        version: "v1",
        pythonRef: "fm.materials.builtins.permalloy",
        properties: { Ms: 800_000, Aex: 13e-12, alpha: 0.01 },
      },
      {
        id: "builtin:yig",
        name: "YIG",
        summary: "Low-damping ferrimagnet",
        kind: "builtin",
        materialClass: "ferromagnet",
        family: "yig",
        version: "v1",
        pythonRef: "fm.materials.builtins.yig",
        properties: { Ms: 140_000, Aex: 3.7e-12, alpha: 0.0001 },
      },
    ]);

    // 1. Stale cursor_context (cursor_byte=geomSpan.start) must NOT leak when clicking on film.Aex!
    const aexSelection = buildScriptCursorSelection(
      scriptEditorStore.getSnapshot(),
      aexSpan.start + 5,
    );
    expect(aexSelection.kind).toBe("script.command");
    expect(aexSelection.label).toBe("film.Aex");

    // 2. Geometry call shows NestedCommandJumpControl (`Inspect fm.Box`) and ALL 11 optional params (not capped at 8).
    const geomRef = makeScriptRef("script.command", {
      byteStart: geomSpan.start,
      byteEnd: geomSpan.end,
      line: 4,
      column: 1,
      callee: "study.geometry",
      commandId: "study.geometry",
      domain: "geometry",
      entityId: "film",
    });
    const geomPanel = mountPanel(
      makeScriptSelection("script.command", "study.geometry", geomRef),
    );
    expect(geomPanel.host.textContent).toContain("Inspect fm.Box");
    expect(geomPanel.host.textContent).toContain("opt_param_10");

    // 3. `add_run` renders quantity_or_auto (`dt`) and string_list (`quantities`) and toggling `mz` patches Python tuple!
    const runRef = makeScriptRef("script.command", {
      byteStart: runSpan.start,
      byteEnd: runSpan.end,
      line: 7,
      column: 1,
      callee: "study.stages.add_run",
      commandId: "study.stages.add_run",
      domain: "stages",
    });
    const runPanel = mountPanel(
      makeScriptSelection("script.command", "study.stages.add_run", runRef),
    );
    expect(
      runPanel.host.querySelector('[data-control="quantity-or-auto"][data-param-name="dt"]'),
    ).not.toBeNull();
    const mzBtn = Array.from(
      runPanel.host.querySelectorAll('[data-control="string-list"] button'),
    ).find((b) => b.textContent?.trim() === "mz");
    expect(mzBtn).toBeDefined();
    act(() => {
      mzBtn!.click();
    });
    expect(scriptEditorStore.getSnapshot().bufferSource).toContain(
      'quantities=("mx", "my", "mz")',
    );

    // 4. Attribute assignment `film.Aex = 13e-12` resolves schema.attributes, shows Material Library, and applies YIG values while preserving Option-A `film.Ms = MS_PY`!
    const snapAfterQty = scriptEditorStore.getSnapshot();
    const aexCmdCurrent = snapAfterQty.analysis!.commands.find(
      (c) => c.attribute_name === "Aex",
    )!;
    const aexRef = makeScriptRef("script.command", {
      byteStart: aexCmdCurrent.span.start,
      byteEnd: aexCmdCurrent.span.end,
      line: 6,
      column: 1,
      callee: "film.Aex",
      commandId: "MagnetHandle.Aex",
      domain: "material",
      entityId: "film",
      handleVar: "film",
      attributeName: "Aex",
    });
    const aexPanel = mountPanel(
      makeScriptSelection("script.command", "film.Aex", aexRef),
    );
    expect(
      aexPanel.host.querySelector('[data-testid="script-material-library-picker"]'),
    ).not.toBeNull();
    const yigCard = aexPanel.host.querySelector('[data-material-id="builtin:yig"]');
    expect(yigCard).not.toBeNull();
    const applyYigBtn = Array.from(yigCard!.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Apply values"),
    );
    expect(applyYigBtn).toBeDefined();
    act(() => {
      applyYigBtn!.click();
    });
    const patchedSrc = scriptEditorStore.getSnapshot().bufferSource;
    expect(patchedSrc).toContain("film.Ms = MS_PY");
    expect(patchedSrc).toContain("film.Aex = 3.7e-12");
    expect(patchedSrc).toContain("film.alpha = 1e-4");
  });
});
