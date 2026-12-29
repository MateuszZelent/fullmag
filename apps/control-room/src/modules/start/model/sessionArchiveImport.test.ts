import { describe, expect, it, vi } from "vitest";
import type { KernelApi } from "@/kernel/types";
import { importSessionForViewing } from "./sessionArchiveImport";

function harness() {
  const execute = vi.fn(async () => ({ status: "completed" }));
  const release = vi.fn();
  const assertCurrent = vi.fn();
  const prepareTransition = vi.fn(async (_options: { applyPendingChanges: boolean }) => ({
    assertCurrent,
    release,
  }));
  const getSessionScopeKey = vi.fn((): string | null => "scope-a");
  const resource = { dirty: false };
  const api = {
    sessions: { list: async () => ({ sessions: [{ status: "running" }] }) },
    resourceCacheScope: "connection",
    getActiveSessionGeneration: () => 1,
  };
  const kernel = {
    commands: { execute, getSessionScopeKey },
    projectDocument: { getSnapshot: () => ({ resource }) },
    pendingForms: { prepareTransition },
    api,
  } as unknown as KernelApi;
  const submit = () =>
    importSessionForViewing(kernel, "scope-a", {
      stagedImportToken: "upload",
      serverPath: "/archive.fms",
    });
  return {
    kernel,
    execute,
    release,
    assertCurrent,
    prepareTransition,
    getSessionScopeKey,
    resource,
    submit,
  };
}

describe("Home session archive import", () => {
  it("uses the guarded study command in viewing mode and prefers the staged copy", async () => {
    const { submit, execute, release, prepareTransition } = harness();
    expect(await submit()).toBeNull();
    expect(prepareTransition).toHaveBeenCalledWith({ applyPendingChanges: false });
    expect(execute).toHaveBeenCalledWith(
      "study.import-state",
      expect.objectContaining({
        sessionScopeKey: "scope-a",
        input: { stagedImportToken: "upload", restoreMode: "visualization_only" },
      }),
    );
    expect(release).toHaveBeenCalledOnce();
  });

  it("refuses an unscoped import if a session has since opened on the server", async () => {
    const { kernel, execute, release, getSessionScopeKey } = harness();
    getSessionScopeKey.mockReturnValue(null);
    expect(await importSessionForViewing(kernel, null, { serverPath: "/archive.fms" })).toMatch(
      /changed/i,
    );
    expect(release).toHaveBeenCalledOnce();
    expect(execute).not.toHaveBeenCalled();
  });

  it("blocks dirty projects and a different session appearing during review", async () => {
    const check = harness();
    check.resource.dirty = true;
    expect(await check.submit()).toMatch(/save/i);
    check.resource.dirty = false;
    check.getSessionScopeKey.mockReturnValue("scope-b");
    expect(await check.submit()).toMatch(/changed/i);
    expect(check.execute).not.toHaveBeenCalled();
  });

  it("rechecks the selection and pending edits before issuing a transition", async () => {
    const check = harness();
    check.prepareTransition.mockImplementationOnce(async () => {
      check.getSessionScopeKey.mockReturnValue("scope-b");
      return { release: check.release, assertCurrent: check.assertCurrent };
    });
    expect(await check.submit()).toMatch(/changed/i);
    expect(check.release).toHaveBeenCalledOnce();
    check.getSessionScopeKey.mockReturnValue("scope-a");
    check.prepareTransition.mockRejectedValueOnce(new Error("Apply pending edits first."));
    expect(await check.submit()).toBe("Apply pending edits first.");
    expect(check.execute).not.toHaveBeenCalled();
  });
});
