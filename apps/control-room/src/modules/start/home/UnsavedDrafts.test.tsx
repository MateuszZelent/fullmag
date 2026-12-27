import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  findElement,
  installSimulationPreparationTestDom,
} from "../../../kernel/layout/simulationPreparationTestDom.test-support";
import { UnsavedDrafts } from "./UnsavedDrafts";

const mocks = vi.hoisted(() => ({
  resource: { data: null as unknown, error: null as Error | null, status: "ready", refetch: vi.fn() },
  api: { workspace: { drafts: vi.fn(), restoreDraft: vi.fn(), discardDraft: vi.fn() } },
  invalidate: vi.fn(),
  createProject: vi.fn(),
  warn: vi.fn(),
}));

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({
    api: mocks.api,
    projectDocument: "project-document",
    resources: { invalidate: mocks.invalidate },
  }),
}));
vi.mock("@/kernel/persistence/ProjectAuthoringSessionBinding", () => ({
  createProjectForSession: mocks.createProject,
}));
vi.mock("@/shared/ui/toastStore", () => ({ toast: { warning: mocks.warn } }));
vi.mock("@/kernel/resources/useResource", () => ({ useResource: () => mocks.resource }));
vi.mock("@/shared/ui/Dialog", () => ({
  Dialog: ({ children, open }: { children: React.ReactNode; open: boolean }) =>
    open ? children : null,
  DialogContent: ({ children }: { children: React.ReactNode }) => <section>{children}</section>,
  DialogHeader: "header",
  DialogTitle: "h2",
  DialogDescription: "p",
  DialogFooter: "footer",
}));

const DRAFT = {
  id: "d1",
  name: "Nanopillar",
  updated_at: "2026-12-23T10:00:00Z",
  object_count: 2,
  script_path: "/home/user/models/nanopillar.py",
};

async function withDrafts(
  run: (view: {
    text: () => string;
    click: (label: string) => Promise<void>;
    onRestored: ReturnType<typeof vi.fn>;
    rerender: (sessionsKey: string) => Promise<void>;
  }) => Promise<void>,
) {
  const dom = installSimulationPreparationTestDom();
  const container = dom.document.createElement("div");
  const root = createRoot(container as unknown as Element);
  const onRestored = vi.fn();
  const rerender = (sessionsKey: string) =>
    act(async () => {
      root.render(<UnsavedDrafts onRestored={onRestored} sessionsKey={sessionsKey} />);
    });
  try {
    await rerender("");
    await run({
      text: () => container.textContent ?? "",
      click: (label) =>
        act(async () => {
          findElement(
            container,
            (el) =>
              el.tagName.toLowerCase() === "button" &&
              (el.getAttribute("aria-label") ?? el.textContent) === label,
            label,
          ).click();
        }),
      onRestored,
      rerender,
    });
  } finally {
    await act(async () => root.unmount());
    dom.restore();
  }
}

describe("UnsavedDrafts", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    Object.assign(mocks.resource, { data: { drafts: [DRAFT] }, error: null, status: "ready" });
  });

  it("draws nothing without drafts", async () => {
    mocks.resource.data = { drafts: [] };
    await withDrafts(async ({ text }) => expect(text()).toBe(""));
  });

  it("restores a draft and opens its new session", async () => {
    mocks.api.workspace.restoreDraft.mockResolvedValue({ session_id: "s2", name: "Nanopillar" });
    await withDrafts(async ({ text, click, onRestored }) => {
      expect(text()).toContain("2 objects");
      await click("Restore Nanopillar");
      expect(mocks.api.workspace.restoreDraft).toHaveBeenCalledWith("d1", expect.anything());
      expect(mocks.createProject).toHaveBeenCalledWith(
        "project-document",
        mocks.api,
        "Nanopillar",
        "s2",
        { routeExplicitSessionId: true },
      );
      expect(onRestored).toHaveBeenCalledWith("s2");
    });
  });

  it("opens the restored session even when its project cannot be prepared", async () => {
    mocks.api.workspace.restoreDraft.mockResolvedValue({ session_id: "s2", name: "Nanopillar" });
    mocks.createProject.mockRejectedValueOnce(new Error("Another operation is running."));
    await withDrafts(async ({ click, onRestored }) => {
      await click("Restore Nanopillar");
      expect(mocks.warn).toHaveBeenCalledWith(expect.any(String), "Another operation is running.");
      expect(onRestored).toHaveBeenCalledWith("s2");
    });
  });

  it("stays in Home and shows why a restore failed", async () => {
    mocks.api.workspace.restoreDraft.mockRejectedValue(new Error("This draft no longer exists."));
    await withDrafts(async ({ text, click, onRestored }) => {
      await click("Restore Nanopillar");
      expect(text()).toContain("This draft no longer exists.");
      expect(onRestored).not.toHaveBeenCalled();
    });
  });

  it("discards only after confirmation", async () => {
    mocks.api.workspace.discardDraft.mockResolvedValue({ drafts: [] });
    await withDrafts(async ({ click }) => {
      await click("Discard Nanopillar");
      await click("Cancel");
      expect(mocks.api.workspace.discardDraft).not.toHaveBeenCalled();
      await click("Discard Nanopillar");
      await click("Discard changes");
      expect(mocks.api.workspace.discardDraft).toHaveBeenCalledWith("d1");
    });
  });

  it("reads the list again when a session closes", async () => {
    await withDrafts(async ({ rerender }) => {
      expect(mocks.resource.refetch).not.toHaveBeenCalled();
      await rerender("session-1");
      expect(mocks.resource.refetch).toHaveBeenCalledTimes(1);
    });
  });
});
