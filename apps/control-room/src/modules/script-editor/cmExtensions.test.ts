// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import path from "node:path";
import { CompletionContext } from "@codemirror/autocomplete";
import { python } from "@codemirror/lang-python";
import { ensureSyntaxTree, foldable } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import {
  dispatchShortcutCommand,
  isEditableShortcutTarget,
} from "@/kernel/commands/commandShortcuts";
import type { CommandContext } from "@/kernel/types";

import {
  createCellsFoldExtension,
  parsePercentCells,
} from "./cmCellsFold";
import {
  computeLineDiff,
  createScriptDiffExtension,
  getScriptDiffState,
  setScriptDiffEffect,
} from "./cmDiffView";
import {
  createDslCompletionSource,
  resolveDslHoverInfo,
} from "./cmDslAutocomplete";
import {
  buildGutterLineEntries,
  createScriptGutterExtension,
  scriptGutterStateField,
  setScriptGutterMarkersEffect,
} from "./cmGutter";
import {
  createLineWrapController,
  createScriptEditorTheme,
  flashHighlightField,
  lineWrapEnabledField,
  setFlashByteRangesEffect,
} from "./cmTheme";
import {
  utf16OffsetToUtf8ByteOffset,
  type DslSchema,
} from "./scriptEditorStore";

const mountedViews: EditorView[] = [];

function mountView(state: EditorState): { view: EditorView; host: HTMLDivElement } {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const view = new EditorView({ state, parent: host });
  mountedViews.push(view);
  return { view, host };
}

beforeAll(() => {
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

afterEach(() => {
  while (mountedViews.length > 0) {
    const view = mountedViews.pop()!;
    const parent = view.dom.parentElement;
    view.destroy();
    parent?.remove();
  }
});

const SAMPLE_DSL_SCHEMA: DslSchema = {
  schema_version: "dsl_schema.v1",
  schema_sha256: "1".repeat(64),
  commands: {
    "fm.Box": {
      id: "fm.Box",
      name: "Box",
      owner: "fullmag",
      domain: "geometry_materials",
      summary: "Axis-aligned rectangular prism primitive.",
      aliases: ["Box"],
      params: [
        {
          name: "size",
          annotation: "tuple[float, float, float]",
          required: false,
          default_repr: "None",
          unit: "m",
          meaning: "Box dimensions (Lx, Ly, Lz) in meters.",
          validation: "All components must be > 0.",
        },
        {
          name: "center",
          annotation: "tuple[float, float, float]",
          required: false,
          default_repr: "(0, 0, 0)",
          unit: "m",
          meaning: "Center coordinates in meters.",
        },
      ],
    },
    "fm.study": {
      id: "fm.study",
      name: "study",
      owner: "fullmag",
      domain: "runtime_solver",
      summary: "Create a Fullmag simulation study builder.",
      aliases: ["study"],
      params: [
        {
          name: "problem_name",
          annotation: "str",
          required: false,
          default_repr: '"study"',
          meaning: "Human-readable study title.",
        },
      ],
    },
    "fm.geometry": {
      id: "fm.geometry",
      name: "geometry",
      owner: "fullmag",
      domain: "geometry_materials",
      summary: "Register a magnetic geometry body in the active world.",
      aliases: ["geometry"],
      params: [
        {
          name: "shape",
          annotation: "GeometryPrimitive",
          required: true,
          meaning: "Magnetic body geometry.",
        },
      ],
    },
    "fm.texture.uniform": {
      id: "fm.texture.uniform",
      name: "uniform",
      owner: "texture",
      domain: "geometry_materials",
      summary: "Uniform magnetization texture vector.",
      params: [
        {
          name: "direction",
          annotation: "tuple[float, float, float]",
          required: true,
          unit: "1",
          meaning: "Unit magnetization direction vector.",
        },
      ],
    },
    "study.geometry": {
      id: "study.geometry",
      name: "geometry",
      owner: "StudyBuilder",
      domain: "geometry_materials",
      summary: "Add a magnetic object to the study.",
      aliases: ["StudyBuilder.geometry"],
      params: [
        {
          name: "shape",
          annotation: "GeometryPrimitive",
          required: true,
          meaning: "Magnetic body geometry.",
        },
      ],
    },
    "study.conductor": {
      id: "study.conductor",
      name: "conductor",
      owner: "StudyBuilder",
      domain: "geometry_materials",
      summary: "Add a non-magnetic conductor solid to the study.",
      aliases: ["StudyBuilder.conductor"],
      params: [
        {
          name: "shape",
          annotation: "GeometryPrimitive",
          required: true,
          meaning: "Conductor geometry.",
        },
      ],
    },
    "GeometryMeshHandle.configure": {
      id: "GeometryMeshHandle.configure",
      name: "configure",
      owner: "GeometryMeshHandle",
      domain: "mesh_workflow",
      summary: "Configure mesh sizing for a geometry handle.",
      aliases: ["MagnetHandle.mesh"],
      params: [
        {
          name: "hmax",
          annotation: "float",
          required: false,
          unit: "m",
          meaning: "Maximum tetrahedral element edge length in meters.",
        },
        {
          name: "cell_size",
          annotation: "tuple[float, float, float]",
          required: false,
          unit: "m",
          meaning: "FDM cell dimensions (dx, dy, dz) in meters.",
        },
      ],
    },
    "study.stages.add_relax": {
      id: "study.stages.add_relax",
      name: "add_relax",
      owner: "StudyStagesBuilder",
      domain: "stages",
      summary: "Append a static energy-minimization relaxation stage.",
      params: [
        {
          name: "name",
          annotation: "str",
          required: false,
          default_repr: '"relax"',
          meaning: "Stage identifier.",
        },
        {
          name: "tolT",
          annotation: "float",
          required: false,
          default_repr: "1e-4",
          unit: "T",
          meaning: "Torque convergence threshold in Tesla.",
          min: 0,
          exclusive_min: true,
          validation: "Must be strictly positive.",
        },
        {
          name: "solver",
          annotation: "str",
          required: false,
          default_repr: '"auto"',
          choices_ref: "relax_solver",
          meaning: "Relaxation minimizer algorithm.",
        },
      ],
    },
    "study.stages.add_run": {
      id: "study.stages.add_run",
      name: "add_run",
      owner: "StudyStagesBuilder",
      domain: "stages",
      summary: "Append a time-domain LLG dynamics stage.",
      params: [
        {
          name: "duration",
          annotation: "float",
          required: true,
          unit: "s",
          meaning: "Simulation duration in seconds.",
        },
      ],
    },
    "MagnetHandle.add_region": {
      id: "MagnetHandle.add_region",
      name: "add_region",
      owner: "MagnetHandle",
      domain: "geometry_materials",
      summary: "Define a spatial sub-region inside the magnet.",
      params: [
        {
          name: "name",
          annotation: "str",
          required: true,
          meaning: "Sub-region label.",
        },
      ],
    },
  },
  attributes: {
    "MagnetHandle.Ms": {
      id: "MagnetHandle.Ms",
      name: "Ms",
      owner: "MagnetHandle",
      domain: "geometry_materials",
      annotation: "float",
      unit: "A/m",
      quantity_id: "ms",
      min: 0,
      summary: "Saturation magnetization",
    },
    "MagnetHandle.Aex": {
      id: "MagnetHandle.Aex",
      name: "Aex",
      owner: "MagnetHandle",
      domain: "geometry_materials",
      annotation: "float",
      unit: "J/m",
      min: 0,
      summary: "Exchange stiffness constant in J/m.",
    },
    "SolidHandle.elasticity": {
      id: "SolidHandle.elasticity",
      name: "elasticity",
      owner: "SolidHandle",
      domain: "mechanics",
      annotation: "ElasticProperties",
      summary: "Linear elasticity parameters for a solid body.",
    },
  },
  enums: {
    relax_solver: {
      id: "relax_solver",
      values: ["auto", "ncg", "lbfgs"],
      labels: {
        auto: "Automatic",
        ncg: "Nonlinear CG",
        lbfgs: "L-BFGS",
      },
      description: "Supported relaxation solvers.",
    },
  },
  param_groups: {},
  quantities: [
    {
      id: "ms",
      label: "Saturation Magnetization",
      description: "Spontaneous saturation magnetization magnitude M_s.",
      shape: "scalar",
      unit: "A/m",
      location: "cell",
      domain: "material",
      n_comp: 1,
      ui_exposed: true,
      supports_history: false,
      supports_export: true,
    },
  ],
};

interface Rgba {
  r: number;
  g: number;
  b: number;
  a: number;
}

function parseColor(raw: string): Rgba {
  const hex = /^#([0-9a-f]{6})$/i.exec(raw.trim());
  if (hex?.[1]) {
    const h = hex[1];
    return {
      r: Number.parseInt(h.slice(0, 2), 16) / 255,
      g: Number.parseInt(h.slice(2, 4), 16) / 255,
      b: Number.parseInt(h.slice(4, 6), 16) / 255,
      a: 1,
    };
  }
  const rgb =
    /^rgb\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)(?:\s*\/\s*([\d.]+))?\s*\)$/i.exec(
      raw.trim(),
    );
  if (rgb) {
    return {
      r: Number.parseFloat(rgb[1]!) / 255,
      g: Number.parseFloat(rgb[2]!) / 255,
      b: Number.parseFloat(rgb[3]!) / 255,
      a: rgb[4] !== undefined ? Number.parseFloat(rgb[4]) : 1,
    };
  }
  throw new Error(`Unsupported color token value: ${raw}`);
}

function compositeOver(fg: Rgba, bg: Rgba): Rgba {
  return {
    r: fg.r * fg.a + bg.r * (1 - fg.a),
    g: fg.g * fg.a + bg.g * (1 - fg.a),
    b: fg.b * fg.a + bg.b * (1 - fg.a),
    a: 1,
  };
}

function luminance(c: Rgba): number {
  const lin = (v: number) =>
    v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  return 0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b);
}

function contrastRatio(fg: Rgba, bg: Rgba): number {
  const cFg = compositeOver(fg, bg);
  const l1 = luminance(cFg);
  const l2 = luminance(bg);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

describe("cmTheme & design-token compliance", () => {
  it("keeps zero raw #hex colors and zero backdrop-filter across all script-editor modules", () => {
    const moduleDir = path.join(process.cwd(), "src/modules/script-editor");
    const sourceFiles = [
      "scriptEditorStore.ts",
      "scriptEditorHostActions.ts",
      "ScriptEditorModule.tsx",
      "manifest.ts",
      "public.ts",
      "cmTheme.ts",
      "cmGutter.ts",
      "cmCellsFold.ts",
      "cmDslAutocomplete.ts",
      "cmDiffView.ts",
    ];
    const hexPattern = /#[0-9a-fA-F]{3,8}\b/;
    const backdropPattern = /backdrop-?filter/i;

    for (const file of sourceFiles) {
      const content = readFileSync(path.join(moduleDir, file), "utf8");
      expect(content, `${file} must contain zero raw #hex literals`).not.toMatch(
        hexPattern,
      );
      expect(
        content,
        `${file} must contain zero backdrop-filter rules on scrolling code surfaces`,
      ).not.toMatch(backdropPattern);
    }

    const cmThemeSource = readFileSync(path.join(moduleDir, "cmTheme.ts"), "utf8");
    expect(cmThemeSource).toContain("prefers-reduced-motion: reduce");
    expect(cmThemeSource).toContain("tabular-nums");
  });

  it("verifies WCAG 2.1 AA (>= 4.5:1) contrast for Mocha and Latte syntax/editor tokens in theme.css", () => {
    const themeCss = readFileSync(
      path.join(process.cwd(), "src/design/styles/theme.css"),
      "utf8",
    );

    const extractTokens = (selector: string): Map<string, string> => {
      const start = themeCss.indexOf(`${selector} {`);
      expect(start).toBeGreaterThanOrEqual(0);
      const block = themeCss.slice(start, themeCss.indexOf("\n}", start));
      const tokens = new Map<string, string>();
      for (const m of block.matchAll(
        /^\s*(--fm-(?:syntax|editor)-[a-z0-9-]+)\s*:\s*([^;]+);/gm,
      )) {
        tokens.set(m[1]!, m[2]!.trim());
      }
      return tokens;
    };

    const syntaxTokens = [
      "--fm-syntax-keyword",
      "--fm-syntax-function",
      "--fm-syntax-string",
      "--fm-syntax-number",
      "--fm-syntax-constant",
      "--fm-syntax-property",
      "--fm-syntax-comment",
      "--fm-syntax-cell",
      "--fm-syntax-operator",
      "--fm-syntax-decorator",
    ] as const;

    const editorTokens = [
      "--fm-editor-bg",
      "--fm-editor-gutter",
      "--fm-editor-gutter-text",
      "--fm-editor-active-line",
      "--fm-editor-selection",
      "--fm-editor-diff-add",
      "--fm-editor-diff-mod",
      "--fm-editor-diff-del",
      "--fm-editor-flash",
    ] as const;

    for (const [label, selector] of [
      ["mocha", '[data-theme="dark"]'],
      ["latte", '[data-theme="light"]'],
    ] as const) {
      const tokens = extractTokens(selector);
      for (const name of [...syntaxTokens, ...editorTokens]) {
        expect(tokens.has(name), `${label} missing ${name}`).toBe(true);
      }

      const editorBg = parseColor(tokens.get("--fm-editor-bg")!);
      const gutterBg = parseColor(tokens.get("--fm-editor-gutter")!);
      const gutterFg = parseColor(tokens.get("--fm-editor-gutter-text")!);
      expect(
        contrastRatio(gutterFg, gutterBg),
        `${label} gutter text contrast`,
      ).toBeGreaterThanOrEqual(4.5);

      const surfaces: ReadonlyArray<readonly [string, Rgba]> = [
        ["editor-bg", editorBg],
        ["active-line", compositeOver(parseColor(tokens.get("--fm-editor-active-line")!), editorBg)],
        ["selection", compositeOver(parseColor(tokens.get("--fm-editor-selection")!), editorBg)],
        ["diff-add", compositeOver(parseColor(tokens.get("--fm-editor-diff-add")!), editorBg)],
        ["diff-mod", compositeOver(parseColor(tokens.get("--fm-editor-diff-mod")!), editorBg)],
        ["diff-del", compositeOver(parseColor(tokens.get("--fm-editor-diff-del")!), editorBg)],
      ];

      for (const token of syntaxTokens) {
        const fg = parseColor(tokens.get(token)!);
        for (const [surfaceName, bg] of surfaces) {
          const ratio = contrastRatio(fg, bg);
          expect(
            ratio,
            `${label} ${token} on ${surfaceName} must clear 4.50:1 (got ${ratio.toFixed(2)}:1)`,
          ).toBeGreaterThanOrEqual(4.5);
        }
      }
    }
  });
});

describe("cmCellsFold (# %% cell sections & multiline call folding)", () => {
  it("parses and folds # %% sections, def blocks, and multiline calls across LF and CRLF", () => {
    const doc = [
      "# %% Geometry",
      "import fullmag as fm",
      "box = fm.Box(",
      "    size=(20e-9, 20e-9, 5e-9),",
      "    center=(0, 0, 0),",
      ")",
      "# %% Stages",
      "def build():",
      "    return box",
      "# %%",
      "x = 1",
    ].join("\n");

    const state = EditorState.create({
      doc,
      extensions: [python(), createCellsFoldExtension()],
    });
    ensureSyntaxTree(state, state.doc.length, 500);

    const cells = parsePercentCells(state.doc);
    expect(cells.map((c) => ({ title: c.title, start: c.startLine, end: c.endLine }))).toEqual([
      { title: "Geometry", start: 1, end: 6 },
      { title: "Stages", start: 7, end: 9 },
      { title: "Cell 3", start: 10, end: 11 },
    ]);

    // Fold cell 1 (# %% Geometry -> line 6)
    const cell1Line = state.doc.line(1);
    const cell1Fold = foldable(state, cell1Line.from, cell1Line.to);
    expect(cell1Fold).toEqual({ from: cell1Line.to, to: state.doc.line(6).to });

    // Fold cell 3 to EOF
    const cell3Line = state.doc.line(10);
    const cell3Fold = foldable(state, cell3Line.from, cell3Line.to);
    expect(cell3Fold).toEqual({ from: cell3Line.to, to: state.doc.line(11).to });

    // Fold multiline call `fm.Box(\n...\n)` on line 3
    const boxLine = state.doc.line(3);
    const boxFold = foldable(state, boxLine.from, boxLine.to);
    expect(boxFold).not.toBeNull();
    expect(boxFold!.to).toBeGreaterThan(boxLine.to);

    // Fold `def build():` via @codemirror/lang-python
    const defLine = state.doc.line(8);
    const defFold = foldable(state, defLine.from, defLine.to);
    expect(defFold).not.toBeNull();

    // Adjacent empty cell returns null (not foldable)
    const emptyCellsState = EditorState.create({
      doc: "# %% Empty\r\n# %% NonEmpty\r\ny = 2\r\n",
      extensions: [python(), createCellsFoldExtension()],
    });
    const emptyLine = emptyCellsState.doc.line(1);
    expect(foldable(emptyCellsState, emptyLine.from, emptyLine.to)).toBeNull();
    const nonEmptyLine = emptyCellsState.doc.line(2);
    expect(foldable(emptyCellsState, nonEmptyLine.from, nonEmptyLine.to)).not.toBeNull();

    // Mounted view applies `.cm-fm-cell-header` decoration
    const { view } = mountView(state);
    expect(view.dom.querySelectorAll(".cm-fm-cell-header").length).toBe(3);
  });
});

describe("cmDslAutocomplete (non-executing dsl_schema.v1 completions & hover)", () => {
  const source = createDslCompletionSource(() => SAMPLE_DSL_SCHEMA);

  it("completes real fm.study, study.geometry, film.Ms, film.mesh(...), and SolidHandle.elasticity", () => {
    // Dot completions stay unfiltered under validFor so Backspace reveals siblings
    const doc1 = "import fullmag as fm\nfm.Bo";
    const state1 = EditorState.create({ doc: doc1, extensions: [python()] });
    ensureSyntaxTree(state1, doc1.length, 500);
    const res1 = source(new CompletionContext(state1, doc1.length, false));
    expect(res1?.options.some((o) => o.label === "Box" && o.detail?.includes("fm.Box("))).toBe(true);
    expect(res1?.options.some((o) => o.label === "study")).toBe(true);

    // Real lowercase `s = fm.study(...)` infers StudyBuilder receiver
    const doc2 = "import fullmag as fm\ns = fm.study('demo')\ns.";
    const state2 = EditorState.create({ doc: doc2, extensions: [python()] });
    ensureSyntaxTree(state2, doc2.length, 500);
    const res2 = source(new CompletionContext(state2, doc2.length, true));
    const labels2 = res2?.options.map((o) => o.label) ?? [];
    expect(labels2).toContain("geometry");
    expect(labels2).toContain("conductor");
    expect(labels2).toContain("stages");

    const doc3 = "import fullmag as fm\ns = fm.study('demo')\ns.stages.add_";
    const state3 = EditorState.create({ doc: doc3, extensions: [python()] });
    ensureSyntaxTree(state3, doc3.length, 500);
    const res3 = source(new CompletionContext(state3, doc3.length, false));
    const labels3 = res3?.options.map((o) => o.label) ?? [];
    expect(labels3).toContain("add_relax");
    expect(labels3).toContain("add_run");

    // Real `film = s.geometry(...)` infers MagnetHandle (`Ms`, `Aex`, `mesh`, `add_region`)
    const doc4 = [
      "import fullmag as fm",
      "s = fm.study('demo')",
      "film = s.geometry(fm.Box(size=(1, 1, 1)))",
      "film.M",
    ].join("\n");
    const state4 = EditorState.create({ doc: doc4, extensions: [python()] });
    ensureSyntaxTree(state4, doc4.length, 500);
    const res4 = source(new CompletionContext(state4, doc4.length, false));
    const msOpt = res4?.options.find((o) => o.label === "Ms");
    expect(msOpt).toBeDefined();
    expect(msOpt?.detail).toContain("[A/m]");
    expect(msOpt?.detail).toContain("M_s");
    expect(res4?.options.some((o) => o.label === "mesh")).toBe(true);

    // `film.mesh(hm` resolves callable `GeometryMeshHandle.configure` kwargs
    const docMesh = [
      "import fullmag as fm",
      "s = fm.study('demo')",
      "film = s.geometry(fm.Box(size=(1, 1, 1)))",
      "film.mesh(hm",
    ].join("\n");
    const stateMesh = EditorState.create({ doc: docMesh, extensions: [python()] });
    ensureSyntaxTree(stateMesh, docMesh.length, 500);
    const resMesh = source(new CompletionContext(stateMesh, docMesh.length, false));
    const hmaxOpt = resMesh?.options.find((o) => o.label === "hmax");
    expect(hmaxOpt).toBeDefined();
    expect(hmaxOpt?.apply).toBe("hmax=");
    expect(hmaxOpt?.detail).toContain("[m]");
    expect(hmaxOpt?.detail).toContain("h_max");

    // `cond = s.conductor(...)` infers SolidHandle (`elasticity`)
    const docSolid = [
      "import fullmag as fm",
      "s = fm.study('demo')",
      "cond = s.conductor(fm.Box(size=(1, 1, 1)))",
      "cond.",
    ].join("\n");
    const stateSolid = EditorState.create({ doc: docSolid, extensions: [python()] });
    ensureSyntaxTree(stateSolid, docSolid.length, 500);
    const resSolid = source(new CompletionContext(stateSolid, docSolid.length, true));
    expect(resSolid?.options.some((o) => o.label === "elasticity")).toBe(true);
  });

  it("completes keyword arguments with quote-aware commas and enum values even on incomplete syntax", () => {
    // Incomplete unclosed call with comma inside quoted string `name="a, b", tol`
    const incompleteDoc = [
      "import fullmag as fm",
      "s = fm.study('demo')",
      's.stages.add_relax(name="a, b", tol',
    ].join("\n");
    const state = EditorState.create({ doc: incompleteDoc, extensions: [python()] });
    ensureSyntaxTree(state, incompleteDoc.length, 500);

    const res = source(new CompletionContext(state, incompleteDoc.length, false));
    const labels = res?.options.map((o) => o.label) ?? [];
    expect(labels).toContain("tolT");
    // Already-specified `name` kwarg must NOT be suggested again
    expect(labels).not.toContain("name");
    const tolOpt = res?.options.find((o) => o.label === "tolT");
    expect(tolOpt?.apply).toBe("tolT=");
    expect(tolOpt?.detail).toContain("[T]");
    expect(tolOpt?.detail).toContain("tol_B");

    // Enum completion inside `solver=`
    const enumDoc = "import fullmag as fm\ns = fm.study('demo')\ns.stages.add_relax(solver=";
    const enumState = EditorState.create({ doc: enumDoc, extensions: [python()] });
    ensureSyntaxTree(enumState, enumDoc.length, 500);
    const enumRes = source(new CompletionContext(enumState, enumDoc.length, true));
    expect(enumRes?.options.map((o) => o.label)).toEqual(['"auto"', '"ncg"', '"lbfgs"']);
  });

  it("resolves hover tooltips for commands, handle attributes, film.mesh(...), and call keyword arguments", () => {
    const doc = [
      "import fullmag as fm",
      "s = fm.study('demo')",
      "film = s.geometry(fm.Box(size=(1, 1, 1)))",
      "film.Ms = 800e3",
      "film.mesh(hmax=5e-9)",
      "s.stages.add_relax(tolT=1e-4)",
    ].join("\n");
    const state = EditorState.create({ doc, extensions: [python()] });
    ensureSyntaxTree(state, doc.length, 500);

    const boxHover = resolveDslHoverInfo(state, doc.indexOf("Box") + 1, SAMPLE_DSL_SCHEMA);
    expect(boxHover?.kind).toBe("command");
    expect(boxHover?.title).toBe("fm.Box");
    expect(boxHover?.signature).toContain("fm.Box(");

    const msHover = resolveDslHoverInfo(state, doc.indexOf("Ms") + 1, SAMPLE_DSL_SCHEMA);
    expect(msHover?.kind).toBe("attribute");
    expect(msHover?.title).toBe("MagnetHandle.Ms");
    expect(msHover?.unit).toBe("A/m");
    expect(msHover?.physicsSymbol).toBe("M_s");

    const hmaxHover = resolveDslHoverInfo(state, doc.indexOf("hmax") + 1, SAMPLE_DSL_SCHEMA);
    expect(hmaxHover?.kind).toBe("param");
    expect(hmaxHover?.title).toBe("GeometryMeshHandle.configure.hmax");
    expect(hmaxHover?.unit).toBe("m");
    expect(hmaxHover?.physicsSymbol).toBe("h_max");

    const tolHover = resolveDslHoverInfo(state, doc.indexOf("tolT") + 2, SAMPLE_DSL_SCHEMA);
    expect(tolHover?.kind).toBe("param");
    expect(tolHover?.title).toBe("study.stages.add_relax.tolT");
    expect(tolHover?.unit).toBe("T");
    expect(tolHover?.physicsSymbol).toBe("tol_B");
  });
});

describe("cmGutter (4-column gutter) & cmDiffView (inline diff decorations)", () => {
  it("prioritizes status markers, maps Option-A UTF-8 bindings after emoji/BOM, and renders 4 gutter columns in order", () => {
    const doc = [
      "\uFEFF# 🧲 permalloy",
      "m.Ms = 0.89 / MU0",
      "study.stages.add_relax(tolT=1e-4)",
      "broken(",
    ].join("\n");
    const msByteStart = utf16OffsetToUtf8ByteOffset(doc, doc.indexOf("0.89 / MU0"));

    const state = EditorState.create({
      doc,
      extensions: [
        createScriptEditorTheme(),
        createScriptGutterExtension({
          commands: [
            {
              callee: "study.stages.add_relax",
              domain: "stages",
              span: { start: 0, end: 10 },
              start: { line: 3, column: 1 },
              end: { line: 3, column: 30 },
              func_end_line: 3,
              is_incomplete: false,
              has_kwargs_splat: false,
              editability: { kind: "literal" },
            },
          ],
          bindings: [
            {
              scope: "base",
              entity_id: "mag_1",
              field_path: "material.Ms",
              span: { start: msByteStart, end: msByteStart + 10 },
              value_span: { start: msByteStart, end: msByteStart + 10 },
              editability: { kind: "complex_expr" },
            },
          ],
          diagnostics: [
            {
              severity: "error",
              code: "syntax_error",
              message: "Unclosed parenthesis",
              span: { start: 0, end: 1 },
              start: { line: 4, column: 1 },
              end: { line: 4, column: 7 },
            },
          ],
          diffLines: new Map([[2, "modified"]]),
          patchedLines: new Set([3]),
        }),
      ],
    });

    const entries = buildGutterLineEntries(
      {
        bindings: [
          {
            scope: "base",
            entity_id: "mag_1",
            field_path: "material.Ms",
            span: { start: msByteStart, end: msByteStart + 10 },
            value_span: { start: msByteStart, end: msByteStart + 10 },
            editability: { kind: "complex_expr" },
          },
        ],
        diagnostics: [
          {
            severity: "error",
            code: "syntax_error",
            message: "Unclosed parenthesis",
            span: { start: 0, end: 1 },
            start: { line: 4, column: 1 },
            end: { line: 4, column: 7 },
          },
        ],
        diffLines: new Map([[2, "modified"]]),
        patchedLines: new Set([3]),
      },
      state.doc.lines,
      state.doc,
    );

    expect(entries.statusByLine.get(2)?.kind).toBe("option_a");
    expect(entries.statusByLine.get(4)?.kind).toBe("error");
    expect(entries.diffByLine.get(2)).toBe("modified");
    expect(entries.diffByLine.get(3)).toBe("patched");

    const { view } = mountView(state);
    const gutterElements = [...view.dom.querySelectorAll(".cm-gutters > .cm-gutter")];
    expect(gutterElements).toHaveLength(4);
    expect(gutterElements[0]?.classList.contains("cm-fm-gutter-status")).toBe(true);
    expect(gutterElements[1]?.classList.contains("cm-fm-gutter-diff")).toBe(true);
    expect(gutterElements[2]?.classList.contains("cm-lineNumbers")).toBe(true);
    expect(gutterElements[3]?.classList.contains("cm-foldGutter")).toBe(true);

    // Dynamic update via StateEffect works without recreating the EditorView
    view.dispatch({
      effects: setScriptGutterMarkersEffect.of({
        diffLines: new Map([[1, "added"]]),
      }),
    });
    expect(view.dom.querySelectorAll(".cm-fm-diff-stripe[data-diff-kind='added']").length).toBeGreaterThanOrEqual(1);
  });

  it("computes added/modified/deleted line diffs and mounts inline diff decorations + removed-line block widgets", () => {
    const baseText = ["line1", "m.Ms = 800e3", "removed_line", "tail"].join("\n");
    const currText = ["line1", "m.Ms = 860e3", "added_line", "tail"].join("\n");

    const summary = computeLineDiff(baseText, currText);
    expect(summary.hasChanges).toBe(true);
    expect(summary.lineStatuses.get(1)).toBeUndefined();
    expect(summary.lineStatuses.get(2)).toBe("modified");
    expect(summary.lineStatuses.get(4)).toBeUndefined();

    const pureDeleteSummary = computeLineDiff("a\nb\nc", "a\nc");
    expect(pureDeleteSummary.deletedCount).toBe(1);
    expect(pureDeleteSummary.hunks[0]?.kind).toBe("deleted");
    expect(pureDeleteSummary.hunks[0]?.baseLines).toEqual(["b"]);

    const identicalSummary = computeLineDiff(baseText, baseText);
    expect(identicalSummary.hasChanges).toBe(false);
    expect(identicalSummary.hunks).toHaveLength(0);

    const state = EditorState.create({
      doc: currText,
      extensions: [createScriptEditorTheme(), createScriptDiffExtension()],
    });
    const { view } = mountView(state);

    // Toggle inline diff ON
    view.dispatch({
      effects: setScriptDiffEffect.of({
        enabled: true,
        baseText,
        label: "S2_applied",
      }),
    });

    const diffState = getScriptDiffState(view.state);
    expect(diffState.summary.hasChanges).toBe(true);
    expect(view.dom.querySelectorAll(".cm-fm-diff-mod").length).toBeGreaterThanOrEqual(1);
    const delBlock = view.dom.querySelector(".cm-fm-diff-del-block");
    expect(delBlock?.textContent).toContain("- m.Ms = 800e3");
    expect(delBlock?.textContent).toContain("- removed_line");

    // Toggle inline diff OFF clears all diff decorations
    view.dispatch({
      effects: setScriptDiffEffect.of({ enabled: false, baseText }),
    });
    expect(view.dom.querySelectorAll(".cm-fm-diff-mod")).toHaveLength(0);
    expect(view.dom.querySelectorAll(".cm-fm-diff-del-block")).toHaveLength(0);
  });
});

describe("Alt+Z line wrap toggle, flash highlights & zero global shortcut leak", () => {
  it("defaults to Wrap: OFF and toggles EditorView.lineWrapping via controller and Alt+Z keybinding", () => {
    const onToggle = vi.fn();
    const wrapController = createLineWrapController(false, onToggle);
    const state = EditorState.create({
      doc: "x = 'a very long line that should scroll horizontally by default'\n",
      extensions: [createScriptEditorTheme(), wrapController.extension],
    });
    const { view } = mountView(state);

    expect(view.state.field(lineWrapEnabledField)).toBe(false);
    expect(view.contentDOM.classList.contains("cm-lineWrapping")).toBe(false);

    // Toggle ON via controller
    expect(wrapController.toggleWrapped(view)).toBe(true);
    expect(view.state.field(lineWrapEnabledField)).toBe(true);
    expect(view.contentDOM.classList.contains("cm-lineWrapping")).toBe(true);
    expect(onToggle).toHaveBeenLastCalledWith(true);

    // Toggle OFF via Alt+Z keyboard event inside the editor
    const altZ = new KeyboardEvent("keydown", {
      key: "z",
      altKey: true,
      bubbles: true,
      cancelable: true,
    });
    view.contentDOM.dispatchEvent(altZ);
    expect(view.state.field(lineWrapEnabledField)).toBe(false);
    expect(view.contentDOM.classList.contains("cm-lineWrapping")).toBe(false);
    expect(onToggle).toHaveBeenLastCalledWith(false);
  });

  it("blocks global 3D viewport shortcuts (1, w, e, r, f) while typing in CodeMirror .cm-content", () => {
    const state = EditorState.create({
      doc: "m.Ms = 800e3\n",
      extensions: [python(), createScriptEditorTheme()],
    });
    const { view } = mountView(state);

    expect(view.contentDOM.getAttribute("contenteditable")).toBe("true");
    expect(isEditableShortcutTarget(view.contentDOM)).toBe(true);

    const executeSpy = vi.fn();
    const runStub = () => ({ status: "completed" as const });
    const fakeRegistry = {
      all: () => [
        { id: "viewport.camera.front", title: "Front", group: "viewport", scope: "viewport" as const, shortcut: "1", run: runStub },
        { id: "viewport.tool.move", title: "Move", group: "viewport", scope: "viewport" as const, shortcut: "w", run: runStub },
        { id: "viewport.tool.rotate", title: "Rotate", group: "viewport", scope: "viewport" as const, shortcut: "e", run: runStub },
        { id: "viewport.tool.scale", title: "Scale", group: "viewport", scope: "viewport" as const, shortcut: "r", run: runStub },
        { id: "viewport.camera.fit", title: "Fit", group: "viewport", scope: "viewport" as const, shortcut: "f", run: runStub },
      ],
      isEnabled: () => true,
      execute: executeSpy,
    };

    const dummyContext = {} as CommandContext;

    // Positive control: non-editable target MUST fire the global shortcut
    expect(
      dispatchShortcutCommand(
        fakeRegistry,
        { key: "w", target: document.body },
        dummyContext,
      ),
    ).toBe(true);
    expect(executeSpy).toHaveBeenCalledTimes(1);
    expect(executeSpy).toHaveBeenCalledWith("viewport.tool.move", dummyContext);
    executeSpy.mockClear();

    for (const key of ["1", "w", "e", "r", "f"]) {
      const handled = dispatchShortcutCommand(
        fakeRegistry,
        { key, target: view.contentDOM },
        dummyContext,
      );
      expect(handled, `shortcut '${key}' must not fire inside CodeMirror`).toBe(
        false,
      );
    }
    expect(executeSpy).not.toHaveBeenCalled();
  });

  it("applies flash highlight decorations accurately using UTF-8 byte ranges after BOM + emoji", () => {
    const doc = "\uFEFF# 🧲 header\r\nm.Ms = 860e3\r\n";
    const startByte = utf16OffsetToUtf8ByteOffset(doc, doc.indexOf("860e3"));
    const endByte = startByte + "860e3".length;

    const state = EditorState.create({
      doc,
      extensions: [
        EditorState.lineSeparator.of("\r\n"),
        createScriptEditorTheme(),
        flashHighlightField,
      ],
    });
    const { view } = mountView(state);

    view.dispatch({
      effects: setFlashByteRangesEffect.of([{ start: startByte, end: endByte }]),
    });

    const flashed = view.dom.querySelector(".cm-fm-flash-range");
    expect(flashed?.textContent).toBe("860e3");
  });

  it("maps Option-A gutter bindings onto exact lines on multi-line CRLF + BOM + emoji scripts", () => {
    // 12 CRLF line breaks before a 10-byte line ensure accumulated \r drift
    // would spill onto line 14 if gutter mapping used LF doc.toString().
    const crlfDoc = [
      "\uFEFF# 🧲 header",
      "# 2",
      "# 3",
      "# 4",
      "# 5",
      "# 6",
      "# 7",
      "# 8",
      "# 9",
      "# 10",
      "# 11",
      "# 12",
      "m.Ms = f()",
      "m.alpha = 0.01",
      "",
    ].join("\r\n");
    const targetStart = crlfDoc.indexOf("m.Ms = f()");
    const byteStart = utf16OffsetToUtf8ByteOffset(crlfDoc, targetStart);

    const binding = {
      scope: "base" as const,
      entity_id: "mag_1",
      field_path: "material.Ms",
      span: { start: byteStart, end: byteStart + 10 },
      value_span: { start: byteStart + 7, end: byteStart + 10 },
      editability: { kind: "complex_expr" as const },
    };

    const state = EditorState.create({
      doc: crlfDoc,
      extensions: [
        EditorState.lineSeparator.of("\r\n"),
        createScriptGutterExtension({ bindings: [binding] }),
      ],
    });

    const entries = state.field(scriptGutterStateField).entries;
    expect(entries.statusByLine.get(13)?.kind).toBe("option_a");
    expect(entries.statusByLine.get(14)).toBeUndefined();

    // Also verify update path via setScriptGutterMarkersEffect on a mounted view.
    const { view } = mountView(state);
    view.dispatch({
      effects: setScriptGutterMarkersEffect.of({ bindings: [binding] }),
    });
    const updatedEntries = view.state.field(scriptGutterStateField).entries;
    expect(updatedEntries.statusByLine.get(13)?.kind).toBe("option_a");
    expect(updatedEntries.statusByLine.get(14)).toBeUndefined();
  });

  it("autocompletes live Material Library families, builtins, and published versions under fm.materials.*", () => {
    const materials = [
      {
        id: "builtin:permalloy",
        name: "Permalloy",
        summary: "Soft NiFe",
        kind: "builtin" as const,
        materialClass: "ferromagnet",
        family: "permalloy",
        version: "v1",
        pythonRef: "fm.materials.builtins.permalloy",
        properties: { Ms: 800_000, Aex: 13e-12, alpha: 0.01 },
      },
      {
        id: "published:permalloy:v2_lab",
        name: "Permalloy Lab v2",
        summary: "Custom annealed Py",
        kind: "published" as const,
        materialClass: "ferromagnet",
        family: "permalloy",
        version: "v2_lab",
        pythonRef: "fm.materials.permalloy.v2_lab",
        properties: { Ms: 820_000, Aex: 12.5e-12, alpha: 0.008 },
      },
    ];
    const emptySchema: DslSchema = {
      schema_version: "dsl_schema.v1",
      schema_sha256: "a".repeat(64),
      commands: {
        "fm.study": {
          id: "fm.study",
          name: "study",
          owner: "fm",
          domain: "study",
          summary: "Create a study",
          params: [],
        },
      },
      attributes: {},
      enums: {},
      param_groups: {},
      quantities: [],
    };
    const source = createDslCompletionSource(
      () => emptySchema,
      () => materials,
    );

    const runAt = (doc: string) => {
      const state = EditorState.create({ doc, extensions: [python()] });
      const ctx = new CompletionContext(state, doc.length, true);
      const res = source(ctx);
      return (res && "options" in res ? res.options : []).map((o) => o.label);
    };

    expect(runAt("import fullmag as fm\nfm.")).toContain("materials");
    expect(runAt("import fullmag as fm\nfm.materials.")).toEqual(
      expect.arrayContaining(["builtins", "permalloy"]),
    );
    expect(runAt("import fullmag as fm\nfm.materials.builtins.")).toContain(
      "permalloy",
    );
    expect(runAt("import fullmag as fm\nfm.materials.permalloy.")).toEqual(
      expect.arrayContaining(["v1", "v2_lab"]),
    );
  });
});
