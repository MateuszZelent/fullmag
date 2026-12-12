import type { StudyNodeFocus } from "../model/studyStudioModel";

export type FullmagEditorLanguage = "python" | "mx3" | "yaml" | "typescript" | "tsx" | "javascript" | "jsx" | "text";

export function inferEditorLanguageFromFilename(filename: string): FullmagEditorLanguage {
  const lower = filename.trim().toLowerCase();
  if (lower.endsWith(".mx3")) return "mx3";
  if (lower.endsWith(".yaml") || lower.endsWith(".yml")) return "yaml";
  if (/\.[cm]?ts$/.test(lower)) return "typescript";
  if (lower.endsWith(".tsx")) return "tsx";
  if (/\.[cm]?js$/.test(lower)) return "javascript";
  if (lower.endsWith(".jsx")) return "jsx";
  if (lower.endsWith(".py")) return "python";
  return "text";
}

export const FEM_AUTOMESH_PREVIEW_KEY = "__fem_automesh_preview__";

type FileSelection =
  | { layout: "files"; file: string }
  | { layout: "split"; file: string; right: string };

/** A tree selection may arrive before the list of version files. */
export function resolveFileFocus({
  focus, files, entrypoint, solver, supportsFem,
}: {
  focus?: StudyNodeFocus;
  files: readonly string[];
  entrypoint: string;
  solver: boolean;
  supportsFem: boolean;
}): FileSelection | null {
  if (!focus || !files.length) return null;
  if (focus.kind === "file") {
    return files.includes(focus.path) ? { layout: "files", file: focus.path } : null;
  }
  if (!files.includes(entrypoint)) return null;
  const hasMx3 = solver && files.includes("reference.mx3");
  if (focus.kind === "script_fem" && solver && supportsFem) {
    return { layout: "split", file: hasMx3 ? "reference.mx3" : entrypoint, right: FEM_AUTOMESH_PREVIEW_KEY };
  }
  if (focus.kind === "script_base" || (solver && (focus.kind === "script_fdm" || focus.kind === "source_mx3"))) {
    return hasMx3
      ? { layout: "split", file: "reference.mx3", right: entrypoint }
      : { layout: "files", file: entrypoint };
  }
  return null;
}
