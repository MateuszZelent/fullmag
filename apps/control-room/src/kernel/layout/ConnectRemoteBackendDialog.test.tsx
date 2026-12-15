// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { microLabModule } from "../remote/microLabModule";
import { ConnectRemoteBackendDialog } from "./ConnectRemoteBackendDialog";

vi.mock("@/shared/ui/Dialog", async () => {
  const { createElement } = await import("react");
  const wrap = (tag: string) =>
    function TestDialogPart({ children }: { readonly children?: import("react").ReactNode }) {
      return createElement(tag, null, children);
    };
  return {
    Dialog: wrap("div"),
    DialogClose: wrap("div"),
    DialogContent: wrap("div"),
    DialogDescription: wrap("p"),
    DialogFooter: wrap("div"),
    DialogHeader: wrap("header"),
    DialogTitle: wrap("h2"),
  };
});

function inputById(id: string): HTMLInputElement {
  const input = document.getElementById(id);
  if (!(input instanceof HTMLInputElement)) throw new Error(`${id} input was not rendered`);
  return input;
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  if (!setter) throw new Error("Missing browser input value setter");
  setter.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

describe("ConnectRemoteBackendDialog MicroLab opt-in", () => {
  let root: ReturnType<typeof createRoot> | null = null;
  let mount: HTMLDivElement | null = null;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  });

  afterEach(() => {
    if (root) {
      act(() => root?.unmount());
      root = null;
    }
    mount?.remove();
    mount = null;
    microLabModule.setEnabled(false);
    vi.unstubAllGlobals();
  });

  it("offers a local MicroLab sign-in and keeps the manual server route accessible", async () => {
    microLabModule.setEnabled(true);
    const client = {
      available: () => true,
      resumeTarget: () => null, deviceLogin: vi.fn(),
      signIn: vi.fn(), signOut: vi.fn(), check: vi.fn(),
      workspace: vi.fn(), queue: vi.fn(), chunk: vi.fn(),
    };
    mount = document.createElement("div");
    document.body.appendChild(mount);
    root = createRoot(mount);
    await act(async () => {
      root?.render(<ConnectRemoteBackendDialog microLab={client} open onOpenChange={vi.fn()} />);
    });
    expect(mount.textContent).toContain("Remote · MicroLab");
    expect(mount.querySelector('input[type="password"]')).not.toBeNull();
    expect(client.signIn).not.toHaveBeenCalled();
    const manual = [...mount.querySelectorAll("button")].find(
      (button) => button.textContent === "Connect to an existing server",
    );
    await act(async () => manual!.click());
    expect(mount.textContent).not.toContain("MicroLab CLI token");
    expect(mount.querySelector('[data-slot="segmented-control"]')).not.toBeNull();
    expect(client.queue).not.toHaveBeenCalled();
  });

  it("keeps MicroLab copy and the mode selector out of the disabled dialog", async () => {
    microLabModule.setEnabled(false);
    mount = document.createElement("div");
    document.body.appendChild(mount);
    root = createRoot(mount);

    await act(async () => {
      root?.render(<ConnectRemoteBackendDialog open onOpenChange={() => undefined} />);
    });

    expect(mount.textContent).not.toMatch(/microlab|amucontainers/i);
    expect(mount.querySelector('[data-slot="segmented-control"]')).toBeNull();
  });

  it("clears the MicroLab form draft and ignores its late test result when disabled", async () => {
    let resolveFetch: ((response: Response) => void) | null = null;
    const fetchMock = vi.fn(
      () => new Promise<Response>((resolve) => { resolveFetch = resolve; }),
    );
    vi.stubGlobal("fetch", fetchMock);
    microLabModule.setEnabled(true);
    mount = document.createElement("div");
    document.body.appendChild(mount);
    root = createRoot(mount);

    await act(async () => {
      root?.render(<ConnectRemoteBackendDialog open onOpenChange={() => undefined} />);
    });
    expect(mount.textContent).toContain("MicroLab");

    const microlabMode = Array.from(mount.querySelectorAll("button")).find(
      (button) => button.textContent?.trim() === "MicroLab",
    );
    if (!microlabMode) throw new Error("MicroLab mode button was not rendered");
    await act(async () => microlabMode.click());
    expect(mount.textContent).toContain("existing Fullmag server");
    expect(mount.textContent).toContain("Use a Fullmag API token here.");
    await act(async () => {
      setInputValue(inputById("fm-remote-backend-url"), "https://example.org/backend");
      setInputValue(inputById("fm-remote-backend-token"), "secret-test-token");
    });
    expect(inputById("fm-remote-backend-url").value).toBe("https://example.org/backend");
    expect(inputById("fm-remote-backend-token").value).toBe("secret-test-token");

    const testButton = Array.from(mount.querySelectorAll("button")).find(
      (button) => button.textContent?.trim() === "Test Connection",
    );
    if (!testButton) throw new Error("Test Connection button was not rendered");
    expect(testButton.disabled).toBe(false);
    await act(async () => {
      testButton.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(mount.textContent).toContain("Testing…");
    expect(fetchMock).toHaveBeenCalledOnce();

    await act(async () => microLabModule.setEnabled(false));

    expect(mount.textContent).not.toMatch(/microlab|amucontainers|Testing…/i);
    expect(mount.querySelector('[data-slot="segmented-control"]')).toBeNull();
    expect(inputById("fm-remote-backend-url").value).toBe("");
    expect(inputById("fm-remote-backend-token").value).toBe("");

    const finishFetch = resolveFetch as ((response: Response) => void) | null;
    if (!finishFetch) throw new Error("Remote test request did not reach fetch");
    await act(async () => {
      finishFetch(
        new Response(JSON.stringify({ code: "unavailable", message: "Test backend response" }), {
          status: 503,
          headers: { "content-type": "application/json" },
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(mount.textContent).not.toMatch(/Connection failed/i);
  });
});
