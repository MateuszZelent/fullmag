// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { RequestDiagnosticsController } from "@/kernel/api/RequestDiagnosticsController";
import { CommandDiagnosticsController } from "@/kernel/commands/CommandDiagnosticsController";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { setBottomDockExpanded } from "@/kernel/layout/bottomDockPreference";
import { LayoutController } from "@/kernel/layout/LayoutController";
import { subscribeTabRouteAddress } from "@/kernel/layout/tabRouteAddressStore";
import { TabRouteSync } from "@/kernel/layout/TabRouteSync";
import { workspaceNavigation } from "@/kernel/layout/workspaceNavigation";
import { SelectionController } from "@/kernel/selection/SelectionController";
import type { KernelApi } from "@/kernel/types";

import FooterModule from "./FooterModule";

vi.mock("@/kernel/resources/useSessionCollection", () => {
  const data = { sessions: [{ current: true, name: "Disk", session_id: "sess-1", status: "awaiting_command" }] };
  return {
    useActiveSessionId: () => "sess-1",
    useSessionCollection: () => ({ resource: { data } }),
  };
});
vi.mock("@/kernel/resources/instanceDiscoveryResources", () => ({
  useInstanceDiscovery: () => ({ data: { instances: [] } }),
}));
vi.mock("@/kernel/resources/useSessionStatus", () => ({ useSessionStatusSelector: () => null }));
vi.mock("@/kernel/resources/studyRuntimeResources", () => ({
  useStageExecutionResource: () => ({ data: null, status: "idle" }),
}));
vi.mock("./useProblemsProjection", () => ({
  useProblemsProjection: () => ({ errorCount: 0, warningCount: 0, rows: [] }),
}));
vi.mock("./RunProgressPanel", () => ({ RunProgressPanel: () => null }));
vi.mock("./TransportLogTable", () => ({ TransportLogTable: () => null }));

function mountFromAddress(root: Root) {
  const bus = new EventBus<KernelEventMap>();
  const kernel = {
    api: { getActiveSessionId: () => "sess-1", setActiveSessionId: vi.fn() },
    bus,
    commandDiagnostics: new CommandDiagnosticsController(),
    diagnostics: new RequestDiagnosticsController(),
    layout: new LayoutController(bus),
    selection: new SelectionController(bus),
  } as unknown as KernelApi;
  const render = (showFooter: boolean) => root.render(
    <KernelContext.Provider value={kernel}>
      <TabRouteSync />
      {showFooter && (
        <FooterModule kernel={kernel} config={{}} moduleId="transport-footer" slotId="panel-bottom" setConfig={vi.fn()} />
      )}
    </KernelContext.Provider>,
  );
  // The address is applied before the lazy footer mounts.
  act(() => render(false));
  const nav = workspaceNavigation(kernel);
  const { restore, explorer } = nav.getSnapshot();
  act(() => {
    nav.finishExplorer(restore!.id, explorer);
    render(true);
  });
}

it("restores Operations expanded after selecting it from a collapsed Logs dock", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  const selectedTab = () => container.querySelector('[role="tab"][aria-selected="true"]')?.getAttribute("aria-label");
  const expanded = () => container.querySelector(".fm-footer__toggle")?.getAttribute("aria-expanded");
  const published: URL[] = [];
  const stop = subscribeTabRouteAddress(() => published.push(new URL(window.location.href)));
  try {
    window.history.replaceState(null, "", "/session/sess-1~disk/3dview?dock=logs&collapsed=1");
    mountFromAddress(root);
    expect([selectedTab(), expanded()]).toEqual(["Logs", "false"]);

    const operations = container.querySelector<HTMLButtonElement>('[role="tab"][aria-label="Operations"]')!;
    act(() => { operations.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 })); });
    act(() => operations.click());
    expect([selectedTab(), expanded()]).toEqual(["Operations", "true"]);
    const current = new URL(window.location.href);
    expect(current.searchParams.get("dock")).toBe("operations");
    expect(current.searchParams.has("collapsed")).toBe(false);

    // A reader can capture the new tab's address as soon as it is published.
    const entry = published.find((url) => url.searchParams.get("dock") === "operations");
    expect(entry).toBeDefined();
    act(() => root.render(null));
    setBottomDockExpanded(false, { persist: false });
    window.history.replaceState(null, "", entry!);
    mountFromAddress(root);
    expect([selectedTab(), expanded()]).toEqual(["Operations", "true"]);
  } finally {
    stop();
    act(() => root.unmount());
    setBottomDockExpanded(true, { persist: false });
    vi.unstubAllGlobals();
  }
});
