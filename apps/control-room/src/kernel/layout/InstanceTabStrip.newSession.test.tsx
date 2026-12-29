// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KernelContext } from "../KernelContext";
import { remoteBackends } from "../remote/remoteBackends";
import type { KernelApi } from "../types";
import { InstanceTabStrip } from "./InstanceTabStrip";
import { resetNewProblemDialogRequestForTests } from "./NewProblemDialog";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("../resources/instanceDiscoveryResources", () => ({
  useInstanceDiscovery: () => ({ data: { instances: [] }, status: "ready" }),
}));

vi.mock("../resources/useSessionCollection", () => ({
  useActiveSessionId: () => null,
  useSessionCollection: () => ({
    resource: { data: { sessions: [] }, status: "ready" },
    state: "no-session",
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
    resetNewProblemDialogRequestForTests();
    remoteBackends.setDialogOpen(false);
    vi.restoreAllMocks();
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
