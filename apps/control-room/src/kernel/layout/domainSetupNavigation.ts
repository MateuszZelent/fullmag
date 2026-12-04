import { useLayoutEffect } from "react";

import type { KernelApi } from "../types";

/**
 * "Configure now" in the New simulation dialog opens the Universe Inspector
 * once the created session is confirmed. The workspace shell switches
 * subtrees while a session is created, which remounts the dialog, so the
 * intent lives here instead of in dialog state.
 */
export type DomainSetupNavigationTarget = "model" | "universe";

let pendingRequest: {
  sessionId: string;
  target: DomainSetupNavigationTarget;
} | null = null;

export function requestDomainSetupNavigation(
  sessionId: string,
  target: DomainSetupNavigationTarget = "universe",
): void {
  pendingRequest = { sessionId, target };
}

export function pendingDomainSetupNavigation(): string | null {
  return pendingRequest?.sessionId ?? null;
}

export function pendingDomainSetupNavigationTarget(): DomainSetupNavigationTarget | null {
  return pendingRequest?.target ?? null;
}

export function cancelDomainSetupNavigation(): void {
  pendingRequest = null;
}

/**
 * Applies a pending request for the confirmed session. Call it after the
 * session-transition selection clearing so the Universe selection survives.
 */
export function useDomainSetupNavigation(
  kernel: KernelApi,
  sessionId: string | null,
  scopeKey: string | null,
): void {
  useLayoutEffect(() => {
    if (!sessionId || scopeKey === null || pendingRequest?.sessionId !== sessionId) return;
    const target = pendingRequest.target;
    pendingRequest = null;
    kernel.layout.setActiveViewportMainModule("viewport-3d");
    kernel.layout.setActiveTab("geometry");
    kernel.layout.setPanelVisible("left", true);
    kernel.layout.setPanelVisible("right", true);
    kernel.bus.emit("explorer:tab-requested", {
      source: "explorer",
      tab: "model",
    });
    if (target === "universe") {
      kernel.selection.set(
        {
          kind: "universe.root",
          label: "Universe",
          nodeId: "model:universe",
          objectId: null,
          ref: null,
        },
        "ribbon",
      );
    }
  }, [kernel, sessionId, scopeKey]);
}
