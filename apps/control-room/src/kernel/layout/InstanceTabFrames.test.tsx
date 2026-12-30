// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { DiscoveredInstance } from "../api/apiTypes";
import { InstanceTabFrames } from "./InstanceTabFrames";
import { INSTANCE_TABS_STORAGE_KEY, instanceTabs } from "./instanceTabs";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let discovery: readonly DiscoveredInstance[] | null;
let failed: boolean;
vi.mock("../resources/instanceDiscoveryResources", () => ({
  useInstanceDiscovery: () => ({
    data: discovery && { instances: discovery },
    status: failed ? "error" : discovery ? "ready" : "loading",
  }),
}));

function peer(port: number, id = "11111111-1111-4111-8111-111111111111"): DiscoveredInstance {
  return { port, api_instance_id: id, is_self: false, sessions: [] };
}

describe("restoring peer tabs", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    instanceTabs.resetForTests();
    sessionStorage.removeItem(INSTANCE_TABS_STORAGE_KEY);
    discovery = null;
    failed = false;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    instanceTabs.resetForTests();
    sessionStorage.removeItem(INSTANCE_TABS_STORAGE_KEY);
  });

  async function render(instances: readonly DiscoveredInstance[] | null) {
    discovery = instances;
    await act(async () => root.render(<InstanceTabFrames />));
  }

  it("only opens a discovered peer, never a stale address or an alias of this API", async () => {
    instanceTabs.open(3206);
    await render(null);
    expect(container.querySelector("iframe")).toBeNull();
    await render([]);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[role="status"]')?.textContent).toContain("3206");
    await render([{ ...peer(3206), is_self: true }]);
    expect(container.querySelector("iframe")).toBeNull();
    await render([peer(3206)]);
    expect(container.querySelector("iframe")?.src).toBe("http://localhost:3206/workspace");
    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it("leaves an unavailable tab closable when the first discovery request fails", async () => {
    instanceTabs.open(3206);
    failed = true;
    await render(null);
    expect(container.querySelector("iframe")).toBeNull();
    const close = container.querySelector("button");
    expect(close).not.toBeNull();
    await act(async () => close!.click());
    expect(instanceTabs.getSnapshot().activePort).toBeNull();
  });

  it("keeps the document while switching tabs and reopens it when a new API takes over", async () => {
    instanceTabs.open(3206);
    instanceTabs.open(3210);
    const peers = [peer(3206), peer(3210, "22222222-2222-4222-8222-222222222222")];
    await render(peers);
    const frame = container.querySelector<HTMLIFrameElement>('iframe[data-instance-port="3206"]')!;
    const child = frame.contentWindow;
    expect(child).not.toBeNull();
    await act(async () => instanceTabs.activate(3206));
    expect(frame.contentWindow).toBe(child);
    await render([peers[1]]);
    expect(container.querySelector('[role="status"]')).not.toBeNull();
    await render(peers);
    expect(container.querySelector('iframe[data-instance-port="3206"]')).toBe(frame);
    expect(frame.contentWindow).toBe(child);
    await render([peer(3206, "33333333-3333-4333-8333-333333333333"), peers[1]]);
    const replacement = container.querySelector('iframe[data-instance-port="3206"]');
    expect(replacement).not.toBeNull();
    expect(replacement).not.toBe(frame);
    expect(sessionStorage.getItem(INSTANCE_TABS_STORAGE_KEY)).toBe("[3206,3210]");
  });
});
