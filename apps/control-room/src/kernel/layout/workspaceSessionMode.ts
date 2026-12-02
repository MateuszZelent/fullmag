import type { AnalysisSource } from "../analysis/analysisContextTypes";

export type WorkspaceSessionMode =
  | "live-session"
  | "empty-session"
  | "project-readonly"
  | "standalone-folder";

export type WorkspaceSurfaceTone = "live" | "analyze";

export interface ResolveWorkspaceSessionModeInput {
  readonly sessionReady: boolean;
  readonly projectReady: boolean;
  readonly hasSavedRun: boolean;
  readonly hasStandaloneSavedPlayback: boolean;
  readonly activeAnalysisSource: AnalysisSource | null;
  readonly emptySessionAnalyzeActive: boolean;
}

/**
 * Pure, deterministic resolver for the unified `WorkspaceShell` mode.
 * Returns `null` when the Start screen / reconnect shell owns the viewport.
 */
export function resolveWorkspaceSessionMode(
  input: ResolveWorkspaceSessionModeInput,
): WorkspaceSessionMode | null {
  if (input.sessionReady) {
    return "live-session";
  }

  if (input.hasStandaloneSavedPlayback) {
    return "standalone-folder";
  }

  if (input.hasSavedRun) {
    return "project-readonly";
  }

  if (input.activeAnalysisSource) {
    if (
      input.activeAnalysisSource.kind === "standalone-file" ||
      input.activeAnalysisSource.kind === "folder-batch"
    ) {
      return "standalone-folder";
    }
    if (input.activeAnalysisSource.kind === "saved-run") {
      if (
        input.activeAnalysisSource.folderPath ||
        input.activeAnalysisSource.workspaceItemId
      ) {
        return "standalone-folder";
      }
      return "project-readonly";
    }
  }

  if (input.projectReady) {
    return "project-readonly";
  }

  if (input.emptySessionAnalyzeActive) {
    return "empty-session";
  }

  return null;
}

export function isNonLiveSessionMode(mode: WorkspaceSessionMode): boolean {
  return mode !== "live-session";
}

export function workspaceSurfaceForViewportModule(
  activeViewportMainModuleId: string,
): WorkspaceSurfaceTone {
  return activeViewportMainModuleId === "analysis-plots" ? "analyze" : "live";
}
