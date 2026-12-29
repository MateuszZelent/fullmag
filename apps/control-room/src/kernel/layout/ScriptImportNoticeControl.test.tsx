// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { toastStore } from "@/shared/ui/toastStore";
import { KernelContext } from "../KernelContext";
import type { ScriptImportNotice } from "../persistence/ProjectDocumentController";
import type { KernelApi } from "../types";
import { ScriptImportNoticeControl } from "./ScriptImportNoticeControl";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeNotice(roundTrip: "verified" | "failed" | "not_checked" = "verified"): ScriptImportNotice {
  return {
    projectId: "proj-sp4",
    projectName: "µMAG Standard Problem #4",
    scriptName: "umag-sp4.py",
    sha256: "b61616641eff0123456789abcdef0123456789abcdef0123456789abcdef0123",
    origin: "template:umag-sp4",
    fidelity: {
      scene_exported: true,
      round_trip: roundTrip,
      notes: ["compared with a second evaluation of the original script"],
    },
  };
}

describe("ScriptImportNoticeControl", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    toastStore.dismissAll();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    toastStore.dismissAll();
    vi.restoreAllMocks();
  });

  it("renders nothing when no script import notice is active", async () => {
    const kernel = {
      projectDocument: {
        subscribe: () => () => undefined,
        getScriptImportNotice: () => null,
        dismissScriptImportNotice: vi.fn(),
      },
    } as unknown as KernelApi;

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <ScriptImportNoticeControl />
        </KernelContext.Provider>,
      );
    });
    expect(container.innerHTML).toBe("");
    expect(toastStore.getSnapshot().items).toHaveLength(0);
  });

  it("renders a compact header trigger, opens floating details in a popover, toasts once, and dismisses cleanly", async () => {
    let notice: ScriptImportNotice | null = makeNotice("verified");
    const listeners = new Set<() => void>();
    const dismissScriptImportNotice = vi.fn(() => {
      notice = null;
      for (const listener of listeners) listener();
    });
    const kernel = {
      projectDocument: {
        subscribe: (listener: () => void) => {
          listeners.add(listener);
          return () => listeners.delete(listener);
        },
        getScriptImportNotice: () => notice,
        dismissScriptImportNotice,
      },
    } as unknown as KernelApi;

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <ScriptImportNoticeControl />
        </KernelContext.Provider>,
      );
    });

    const trigger = container.querySelector<HTMLButtonElement>(
      'button[data-script-import-fidelity="verified"]',
    );
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toContain("Round trip verified");
    // Popover content is closed by default so zero inline text bloats the header.
    expect(document.body.textContent).not.toContain("Details (1)");
    // Fires one calm success toast on arrival.
    expect(toastStore.getSnapshot().items).toHaveLength(1);
    expect(toastStore.getSnapshot().items[0]?.title).toBe("Round trip verified");

    await act(async () => {
      trigger!.click();
    });
    expect(document.body.textContent).toContain("µMAG Standard Problem #4 was created from umag-sp4.py (b61616641eff).");
    expect(document.body.textContent).toContain("Details (1)");

    const dismissButton = [...document.body.querySelectorAll("button")].find(
      (btn) => btn.textContent?.trim() === "Dismiss",
    );
    expect(dismissButton).toBeDefined();
    await act(async () => {
      dismissButton!.click();
    });
    expect(dismissScriptImportNotice).toHaveBeenCalledTimes(1);
    expect(container.querySelector('button[data-script-import-fidelity]')).toBeNull();
  });
});
