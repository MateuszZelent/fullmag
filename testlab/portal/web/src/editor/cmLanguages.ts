import { StreamLanguage, type StreamParser } from "@codemirror/language";
import type { Extension } from "@codemirror/state";

import {
  inferEditorLanguageFromFilename,
  type FullmagEditorLanguage,
} from "./fileSelection";

export { inferEditorLanguageFromFilename, type FullmagEditorLanguage } from "./fileSelection";

const KNOWN_NON_PYTHON_EDITOR_LANGUAGES = new Set<string>([
  "typescript",
  "tsx",
  "javascript",
  "jsx",
  "yaml",
  "mx3",
  "text",
]);

/**
 * Resolves the CodeMirror 6 language mode for a package file path (`B-03`, `Ruling P3-R2`):
 * `.spec.ts` / `.ts` -> `"typescript"`, `.tsx` -> `"tsx"`, `.py` -> `"python"`,
 * `.mx3` -> `"mx3"`, `.yaml` / `.yml` -> `"yaml"`.
 */
export function detectEditorLanguageForPath(filePath: string): FullmagEditorLanguage {
  return inferEditorLanguageFromFilename(filePath);
}

/**
 * Gates Fullmag Python DSL (`fm.*` / `study.*`) completions and physics hover tooltips
 * strictly to Python (`.py` / `"python"`), keeping `.spec.ts` / TypeScript / YAML / `.mx3`
 * free of Python completions (`B-03`).
 */
export function shouldEnableFullmagPythonDsl(filePathOrLang: string): boolean {
  const normalized = filePathOrLang.trim().toLowerCase();
  if (!normalized) return false;
  if (normalized === "python") return true;
  if (KNOWN_NON_PYTHON_EDITOR_LANGUAGES.has(normalized)) return false;
  return detectEditorLanguageForPath(normalized) === "python";
}

const MX3_KEYWORDS = new Set([
  "for",
  "if",
  "else",
  "func",
  "return",
  "true",
  "false",
  "const",
  "var",
]);

const MX3_BUILTINS = new Set([
  "SetGridsize",
  "SetGridSize",
  "SetCellsize",
  "SetCellSize",
  "SetMesh",
  "SetGeom",
  "SetPBC",
  "DefRegion",
  "DefRegionCell",
  "Run",
  "RunWhile",
  "Steps",
  "Relax",
  "Minimize",
  "TableAdd",
  "TableAddVar",
  "TableAutoSave",
  "TableSave",
  "Save",
  "SaveAs",
  "AutoSave",
  "Snapshot",
  "expect",
  "expectv",
  "print",
  "uniform",
  "vector",
  "vortex",
  "antivortex",
  "twodomain",
  "blochskyrmion",
  "neelskyrmion",
  "randommag",
  "randommagseed",
  "cuboid",
  "cylinder",
  "ellipse",
  "ellipsoid",
  "rect",
  "circle",
  "layer",
  "layers",
  "xrange",
  "yrange",
  "zrange",
  "universe",
  "add",
  "sub",
  "intersect",
  "inverse",
  "transl",
  "rotz",
  "roty",
  "rotx",
  "repeat",
  "SetSolver",
  "ThermSeed",
  "LoadFile",
  "sin",
  "cos",
  "tan",
  "exp",
  "sqrt",
  "pow",
  "abs",
  "sinc",
]);

const MX3_PARAMS = new Set([
  "Msat",
  "Aex",
  "Ku1",
  "Ku2",
  "Kc1",
  "Kc2",
  "Kc3",
  "anisU",
  "anisC1",
  "anisC2",
  "alpha",
  "Dind",
  "Dbulk",
  "B_ext",
  "EnableDemag",
  "DisableZhangLiTorque",
  "DisableSlonczewskiTorque",
  "FixDt",
  "MinDt",
  "MaxDt",
  "MaxErr",
  "MaxAngle",
  "Headroom",
  "Temp",
  "EdgeSmooth",
  "OpenBC",
  "NoDemagSpins",
  "FrozenSpins",
  "GammaLL",
  "J",
  "Pol",
  "xi",
  "Lambda",
  "EpsilonPrime",
  "m",
  "E_total",
  "E_anis",
  "E_exch",
  "E_demag",
  "E_Zeeman",
  "E_therm",
  "t",
  "dt",
  "pi",
]);

interface Mx3ParserState {
  inBlockComment: boolean;
}

const mx3StreamParser: StreamParser<Mx3ParserState> = {
  startState: () => ({ inBlockComment: false }),
  token(stream, state) {
    if (state.inBlockComment) {
      if (stream.skipTo("*/")) {
        stream.match("*/");
        state.inBlockComment = false;
      } else {
        stream.skipToEnd();
      }
      return "comment";
    }
    if (stream.eatSpace()) return null;
    if (stream.match("//")) {
      stream.skipToEnd();
      return "comment";
    }
    if (stream.match("/*")) {
      state.inBlockComment = true;
      return "comment";
    }
    const ch = stream.peek();
    if (ch === '"' || ch === "'") {
      const quote = stream.next();
      while (!stream.eol()) {
        const cur = stream.next();
        if (cur === "\\") {
          stream.next();
        } else if (cur === quote) {
          break;
        }
      }
      return "string";
    }
    if (stream.match(/^(?:0x[0-9a-fA-F]+|(?:\d+\.\d*|\.\d+|\d+)(?:[eE][+-]?\d+)?)/)) {
      return "number";
    }
    if (stream.match(/^(?::=|==|!=|<=|>=|&&|\|\||[+\-*/%=<>!&|])/)) {
      return "operator";
    }
    if (stream.match(/^[A-Za-z_][A-Za-z0-9_]*/)) {
      const word = stream.current();
      if (MX3_KEYWORDS.has(word)) return "keyword";
      if (MX3_BUILTINS.has(word)) return "function";
      if (MX3_PARAMS.has(word)) return "propertyName";
      if (stream.peek() === "(") return "function";
      return "variableName";
    }
    if (stream.match(/^[()[\]{}.,:;]/)) {
      return "punctuation";
    }
    stream.next();
    return null;
  },
};

const yamlStreamParser: StreamParser<Record<string, never>> = {
  startState: () => ({}),
  token(stream) {
    if (stream.eatSpace()) return null;
    if (stream.peek() === "#") {
      stream.skipToEnd();
      return "comment";
    }
    if (stream.sol() && stream.match(/^---|\.\.\./)) {
      return "meta";
    }
    if (stream.match(/^-\s/)) {
      return "operator";
    }
    const ch = stream.peek();
    if (ch === '"' || ch === "'") {
      const quote = stream.next();
      while (!stream.eol()) {
        const cur = stream.next();
        if (cur === "\\") stream.next();
        else if (cur === quote) break;
      }
      return "string";
    }
    if (stream.match(/^[A-Za-z0-9_.-]+(?=\s*:)/)) {
      return "propertyName";
    }
    if (stream.match(/^:/)) {
      return "punctuation";
    }
    if (stream.match(/^(?:true|false|null|~)(?=\s|$|,|\])/i)) {
      return "atom";
    }
    if (stream.match(/^[+-]?(?:\d+\.\d*|\.\d+|\d+)(?:[eE][+-]?\d+)?(?=\s|$|,|\])/)) {
      return "number";
    }
    stream.next();
    return null;
  },
};

const mx3Language = StreamLanguage.define(mx3StreamParser);
const yamlLanguage = StreamLanguage.define(yamlStreamParser);

export async function createLanguageExtension(language: FullmagEditorLanguage): Promise<Extension> {
  switch (language) {
    case "mx3":
      return mx3Language;
    case "yaml":
      return yamlLanguage;
    case "typescript":
    case "tsx":
    case "javascript":
    case "jsx": {
      const { javascript } = await import("@codemirror/lang-javascript");
      return javascript({
        typescript: language === "typescript" || language === "tsx",
        jsx: language === "jsx" || language === "tsx",
      });
    }
    case "python":
      return (await import("@codemirror/lang-python")).python();
    case "text":
      return [];
  }
}
