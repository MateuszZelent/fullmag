// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ThemeProvider } from "@/design/theme/ThemeProvider";
import { KernelProvider } from "@/kernel/KernelProvider";
import { RemoteBackendContext } from "@/kernel/remote/RemoteBackendContext";
import { microLabModule } from "@/kernel/remote/microLabModule";
import {
  remoteBackends,
  type RemoteBackendConnection,
} from "@/kernel/remote/remoteBackends";
import { AppMenuBar } from "./AppMenuBar";
import { RemoteConnectionControl } from "./RemoteConnectionDialog";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
  true;

describe("RemoteConnectionDialog & AppMenuBar integration", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    microLabModule.setEnabled(true);
    remoteBackends.resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    remoteBackends.resetForTests();
    microLabModule.setEnabled(false);
    vi.restoreAllMocks();
  });

  it("does not render the Remote connection trigger in AppMenuBar outside a remote context", async () => {
    await act(async () => {
      root.render(
        <ThemeProvider>
          <KernelProvider sessionRuntimeEnabled={false}>
            <AppMenuBar />
          </KernelProvider>
        </ThemeProvider>,
      );
    });

    expect(
      container.querySelector('[data-remote-connection-trigger="true"]'),
    ).toBeNull();
  });

  it("renders the Remote connection trigger right beside the Help menubar when inside RemoteBackendContext", async () => {
    const connection: RemoteBackendConnection = {
      id: "remote-1",
      kind: "microlab",
      label: "container_mateuszz_test23",
      baseUrl: "https://workloads.amucontainers.example/run/1002",
      useCredentials: true,
      activeSessionId: null,
      viewMode: "project-workspace",
      activeProjectPath: "/scratch/project.fms",
    };

    await act(async () => {
      root.render(
        <ThemeProvider>
          <RemoteBackendContext.Provider value={connection}>
            <KernelProvider sessionRuntimeEnabled={false}>
              <AppMenuBar />
            </KernelProvider>
          </RemoteBackendContext.Provider>
        </ThemeProvider>,
      );
    });

    const nav = container.querySelector(".fm-header__nav");
    expect(nav).not.toBeNull();
    const trigger = container.querySelector(
      '[data-remote-connection-trigger="true"]',
    ) as HTMLButtonElement | null;
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toContain("Remote");
    expect(trigger?.previousElementSibling?.classList.contains("fm-header__compact-menu")).toBe(true);
    expect(trigger?.previousElementSibling?.previousElementSibling).toBe(nav);
    expect(nav?.querySelector('[role="menubar"]')?.textContent).toContain("Help");
  });

  it("opens a modal with endpoint link, copy, session info, Return to lobby, and Disconnect actions", async () => {
    const conn = remoteBackends.connect({
      kind: "microlab",
      label: "container_mateuszz_test23",
      baseUrl: "https://workloads.amucontainers.example/run/1002",
      authToken: "secret-bearer-token",
      useCredentials: true,
      activeSessionId: "sess-remote-42",
    });

    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    await act(async () => {
      root.render(<RemoteConnectionControl connection={conn} variant="header" />);
    });

    const trigger = container.querySelector(
      '[data-remote-connection-trigger="true"]',
    ) as HTMLButtonElement;
    expect(trigger).not.toBeNull();

    await act(async () => {
      trigger.click();
    });

    const dialog = document.body.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("container_mateuszz_test23");
    expect(dialog?.textContent).toContain(
      "https://workloads.amucontainers.example/run/1002",
    );
    expect(dialog?.textContent).toContain("Bearer + OAuth cookies");
    expect(dialog?.textContent).toContain("sess-remote-42");

    const openLink = dialog?.querySelector(
      '[data-remote-modal-action="open-url"]',
    ) as HTMLAnchorElement | null;
    expect(openLink?.getAttribute("href")).toBe(
      "https://workloads.amucontainers.example/run/1002",
    );
    expect(openLink?.getAttribute("target")).toBe("_blank");
    expect(openLink?.getAttribute("rel")).toBe("noopener noreferrer");

    const copyButton = dialog?.querySelector(
      '[data-remote-modal-action="copy-url"]',
    ) as HTMLButtonElement;
    await act(async () => {
      copyButton.click();
    });
    expect(writeText).toHaveBeenCalledWith(
      "https://workloads.amucontainers.example/run/1002",
    );

    const returnButton = dialog?.querySelector(
      '[data-remote-modal-action="return-to-lobby"]',
    ) as HTMLButtonElement;
    expect(returnButton.textContent).toContain("Remote sessions");
    await act(async () => {
      returnButton.click();
    });

    expect(
      remoteBackends.getSnapshot().connections.find((item) => item.id === conn.id)
        ?.activeSessionId,
    ).toBeNull();
    expect(document.body.querySelector('[role="dialog"]')).toBeNull();

    // Reopen, test footer Close button, then reopen and test Disconnect.
    await act(async () => {
      trigger.click();
    });
    const closeButton = document.body.querySelector(
      '[data-remote-modal-action="close"]',
    ) as HTMLButtonElement;
    expect(closeButton).not.toBeNull();
    await act(async () => {
      closeButton.click();
    });
    expect(document.body.querySelector('[role="dialog"]')).toBeNull();

    // Reopen and test Disconnect.
    await act(async () => {
      trigger.click();
    });
    const disconnectButton = document.body.querySelector(
      '[data-remote-modal-action="disconnect"]',
    ) as HTMLButtonElement;
    await act(async () => {
      disconnectButton.click();
    });

    expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
    expect(document.body.querySelector('[role="dialog"]')).toBeNull();
  });
});
