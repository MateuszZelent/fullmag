import { expect, it, vi } from "vitest";
import { EventBus } from "../events/EventBus";
import { ResourceInvalidationController } from "./ResourceInvalidationController";
import { connectWorkspaceSync, notifyWorkspacePeers } from "./workspaceSync";

it("routes only invalidation hints to matching backends and coalesces peer bursts", () => {
  vi.useFakeTimers();
  const channels = new Set<Channel>();
  const messages: unknown[] = [];
  class Channel {
    onmessage?: (event: { data: unknown }) => void;
    constructor(readonly name: string) { channels.add(this); }
    close() { channels.delete(this); }
    postMessage(data: unknown) {
      messages.push(data);
      for (const other of channels) {
        if (other !== this && other.name === this.name) other.onmessage?.({ data });
      }
    }
  }
  vi.stubGlobal("window", Object.assign(new EventTarget(), { BroadcastChannel: Channel }));
  vi.stubGlobal("document", Object.assign(new EventTarget(), { visibilityState: "visible" }));
  const api = (port: number) => ({ getBaseUrl: () => "http://localhost:" + port });
  const sender = api(8081);
  const local = new ResourceInvalidationController(new EventBus());
  const peer = new ResourceInvalidationController(new EventBus());
  const other = new ResourceInvalidationController(new EventBus());
  const read = vi.fn();
  peer.subscribe("workspace:item:abc", read);
  const dispose = [connectWorkspaceSync(sender, local), connectWorkspaceSync(api(8081), peer),
    connectWorkspaceSync(api(8082), other)];
  try {
    notifyWorkspacePeers(sender, "items");
    notifyWorkspacePeers(sender, "items");
    notifyWorkspacePeers(sender, "drafts");
    notifyWorkspacePeers(sender, "telemetry");
    vi.advanceTimersByTime(200);
    expect(read).toHaveBeenCalledTimes(1);
    expect(peer.getRevision("workspace:items?kind=all")).not.toBeNull();
    expect(peer.getRevision("workspace:drafts")).not.toBeNull();
    expect(peer.getRevision("workspace-setting:telemetry.enabled")).not.toBeNull();
    expect(peer.getRevision("workspace:saved-playback:abc")).toBeNull();
    expect(local.getRevision("workspace:item:abc")).toBeNull();
    expect(other.getRevision("workspace:item:abc")).toBeNull();
    expect(messages).toEqual(["items", "items", "drafts", "telemetry"]);
  } finally {
    dispose.forEach(fn => fn());
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
  expect(channels.size).toBe(0);
});

it("refreshes on return without BroadcastChannel, including a rapid switch, and cancels timers", () => {
  vi.useFakeTimers();
  const page = Object.assign(new EventTarget(), { visibilityState: "visible" });
  vi.stubGlobal("window", new EventTarget());
  vi.stubGlobal("document", page);
  const resources = new ResourceInvalidationController(new EventBus());
  const read = vi.fn();
  resources.subscribe("workspace:item:abc", read);
  const dispose = connectWorkspaceSync({ getBaseUrl: () => "local" }, resources);
  try {
    vi.advanceTimersByTime(100);
    window.dispatchEvent(new Event("focus"));
    page.dispatchEvent(new Event("visibilitychange"));
    vi.advanceTimersByTime(649);
    expect(read).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(read).toHaveBeenCalledTimes(1);
    expect(resources.getRevision("workspace:roots")).not.toBeNull();
    expect(resources.getRevision("workspace:archived-results")).not.toBeNull();
    page.visibilityState = "hidden";
    page.dispatchEvent(new Event("visibilitychange"));
    vi.advanceTimersByTime(1000);
    expect(read).toHaveBeenCalledTimes(1);
    page.visibilityState = "visible";
    page.dispatchEvent(new Event("visibilitychange"));
    vi.advanceTimersByTime(100);
    expect(read).toHaveBeenCalledTimes(2);
    window.dispatchEvent(new Event("online"));
    dispose();
    vi.advanceTimersByTime(1000);
    expect(read).toHaveBeenCalledTimes(2);
  } finally {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});
