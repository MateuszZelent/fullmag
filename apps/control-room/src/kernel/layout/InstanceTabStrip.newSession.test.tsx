// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KernelContext } from "../KernelContext";
import { remoteBackends } from "../remote/remoteBackends";
import type { KernelApi } from "../types";
import { analyzeSessionTabs } from "./analyzeSessionTabs";
import { homeView } from "./homeView";
import { InstanceTabStrip } from "./InstanceTabStrip";
import { resetNewProblemDialogRequestForTests } from "./NewProblemDialog";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("../resources/instanceDiscoveryResources", () => ({
  useInstanceDiscovery: () => ({ data: { instances: [] }, status: "ready" }),
}));

const live = vi.hoisted(() => ({ id: null as string | null }));

vi.mock("../resources/useSessionCollection", () => ({
  useActiveSessionId: () => live.id,
  useSessionCollection: () => ({
    resource: {
      data: { sessions: live.id ? [{ session_id: live.id, name: "FEM", status: "ready" }] : [] },
      status: "ready",
    },
    state: live.id ? "ready" : "no-session",
  }),
}));

vi.mock("../persistence/ProjectDocumentStatus", () => ({
  useProjectDocumentSnapshot: () => ({
    error: null,
    fileName: null,
    hostPath: null,
    resource: null,
    state: "empty",
    storageLocation: null,
  }),
}));

vi.mock("./useSessionTabAddress", () => ({
  useSessionTabAddress: () => false,
}));

function makeKernel(execute = vi.fn(async () => ({ status: "completed" }))) {
  return {
    api: {
      getActiveSessionId: () => null,
      setActiveSessionId: vi.fn(),
    },
    bus: {
      emit: vi.fn(),
      on: () => () => undefined,
    },
    commands: {
      execute,
      get: (id: string) => (id === "workspace.new-problem" ? { id } : undefined),
    },
  } as unknown as KernelApi;
}

describe("InstanceTabStrip + New session menu", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    resetNewProblemDialogRequestForTests();
    remoteBackends.setDialogOpen(false);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    live.id = null;
    analyzeSessionTabs.resetForTests();
    homeView.resetForTests();
    resetNewProblemDialogRequestForTests();
    remoteBackends.setDialogOpen(false);
    vi.restoreAllMocks();
  });

  it("keeps the live session selected when closing an inactive Analyze tab", async () => {
    live.id = "session-fem";
    analyzeSessionTabs.openNew({ mode: "empty-session" });
    analyzeSessionTabs.deactivate();
    await act(async () => {
      root.render(
        <KernelContext.Provider value={makeKernel()}>
          <InstanceTabStrip />
        </KernelContext.Provider>,
      );
    });
    const session = container.querySelector<HTMLButtonElement>('[data-tab-kind="session"]')!;
    expect(session.getAttribute("aria-selected")).toBe("true");
    for (const tab of container.querySelectorAll<HTMLButtonElement>('[role="tab"]')) {
      // jsdom returns no client rects even for visible tab controls.
      vi.spyOn(tab, "getClientRects").mockReturnValue([new DOMRect()] as unknown as DOMRectList);
    }
    const close = container.querySelector<HTMLButtonElement>('[aria-label^="Close Analyze tab"]')!;
    await act(async () => close.click());
    await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));

    expect(analyzeSessionTabs.getSnapshot().tabs).toHaveLength(0);
    expect(homeView.isOpen()).toBe(false);
    expect(session.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(session);
  });

  it("replaces the standalone + Remote button with a + New session dropdown offering Local and Remote choices", async () => {
    const execute = vi.fn(async () => ({ status: "completed" }));
    const kernel = makeKernel(execute);

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <InstanceTabStrip />
        </KernelContext.Provider>,
      );
    });

    // No standalone "+ Remote" button in the top strip.
    expect(container.querySelector(".fm-instance-tabs__add-remote")).toBeNull();
    const trigger = container.querySelector<HTMLButtonElement>('button[data-action="new-session"]');
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toContain("New session");

    // Open Radix dropdown menu via pointerDown/click (jsdom uses PointerEvent/click on Radix trigger).
    await act(async () => {
      trigger!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, ctrlKey: false }));
      trigger!.click();
    });

    const localItem = document.body.querySelector<HTMLElement>('[data-action="new-local-session"]');
    const remoteItem = document.body.querySelector<HTMLElement>('[data-action="connect-remote"]');
    expect(localItem?.textContent).toContain("Local simulation");
    expect(remoteItem?.textContent).toContain("Remote session");

    // Choosing Local simulation triggers workspace.new-problem.
    await act(async () => {
      localItem!.click();
    });
    expect(execute).toHaveBeenCalledWith("workspace.new-problem", expect.anything());

    // Re-open menu and choose Remote session -> opens remote connection dialog.
    await act(async () => {
      trigger!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, ctrlKey: false }));
      trigger!.click();
    });
    const remoteItemAgain = document.body.querySelector<HTMLElement>('[data-action="connect-remote"]');
    await act(async () => {
      remoteItemAgain!.click();
    });
    expect(remoteBackends.getSnapshot().dialogOpen).toBe(true);
  });
});
