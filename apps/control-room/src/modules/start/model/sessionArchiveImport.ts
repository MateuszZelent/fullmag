import { createCommandContext } from "@/kernel/commands/commandContext";
import type { KernelApi } from "@/kernel/types";

const changed = "The active session changed. Check the target and review the archive again.";

export async function importSessionForViewing(
  kernel: KernelApi,
  scopeKey: string | null,
  target: { readonly serverPath?: string | null; readonly stagedImportToken?: string | null },
): Promise<string | null> {
  const token = target.stagedImportToken?.trim();
  const path = target.serverPath?.trim();
  if (!token && !path) return "Choose the archive again.";
  const api = kernel.api;
  const generation = api.getActiveSessionGeneration();
  const stale = () =>
    kernel.api !== api ||
    api.getActiveSessionGeneration() !== generation ||
    kernel.commands.getSessionScopeKey() !== scopeKey;
  const dirty = () => kernel.projectDocument?.getSnapshot().resource?.dirty;
  const save = "Save or close the project before importing a session.";
  if (stale()) return changed;
  if (dirty()) return save;
  if (!kernel.pendingForms) return "Fullmag cannot check for unsaved changes right now.";
  try {
    const guard = await kernel.pendingForms.prepareTransition({ applyPendingChanges: false });
    try {
      // An empty workspace has no session scope to put in request headers.
      if (
        scopeKey === null &&
        (await api.sessions.list()).sessions.some((session) => session.status !== "preview")
      ) {
        return changed;
      }
      guard.assertCurrent();
      if (stale()) return changed;
      if (dirty()) return save;
      const result = await kernel.commands.execute(
        "study.import-state",
        createCommandContext("menu", kernel, {
          feedback: "local",
          input: {
            ...(token ? { stagedImportToken: token } : { serverPath: path }),
            restoreMode: "visualization_only",
          },
          sessionScopeKey: scopeKey,
          sourceDetail: "start-screen",
        }),
      );
      return result.status === "completed"
        ? null
        : (result.message ?? "The session import could not be confirmed.");
    } finally {
      guard.release();
    }
  } catch (error) {
    return error instanceof Error ? error.message : "Could not import the session archive.";
  }
}
