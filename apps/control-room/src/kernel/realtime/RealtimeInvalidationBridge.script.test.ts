import { describe, expect, it, vi } from "vitest";

import { MODEL_SCRIPT_PATH } from "../api/apiPaths";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { ResourceInvalidationController } from "../resources/ResourceInvalidationController";
import { RealtimeInvalidationBridge } from "./RealtimeInvalidationBridge";

describe("RealtimeInvalidationBridge script resource invalidation (ADR 0090)", () => {
  it("invalidates MODEL_SCRIPT_PATH on resource: 'script' without carrying script text", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const diskChangedSpy = vi.fn();
    bus.on("script:disk-changed", diskChangedSpy);

    const bridge = new RealtimeInvalidationBridge(resources, {
      bus,
      scheduleFlush: (cb) => {
        cb();
        return () => {};
      },
    });

    const handled = bridge.handleEvent({
      type: "resource.batch_changed",
      seq: 11,
      session_id: "sess-1",
      payload: {
        coalesced: false,
        window_ms: 0,
        changes: [
          {
            resource: "script",
            revision: 4,
            resource_id: null,
            recommended_fetch: MODEL_SCRIPT_PATH,
          },
        ],
      },
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(MODEL_SCRIPT_PATH)).toBe(4);
    expect(diskChangedSpy).not.toHaveBeenCalled();
  });

  it("handles resource: 'script' with resource_id: 'disk_changed' via distinct invalidation revision and thin bus event", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const diskChangedSpy = vi.fn();
    bus.on("script:disk-changed", diskChangedSpy);

    const bridge = new RealtimeInvalidationBridge(resources, {
      bus,
      scheduleFlush: (cb) => {
        cb();
        return () => {};
      },
    });

    const handled = bridge.handleEvent({
      type: "resource.batch_changed",
      seq: 12,
      session_id: "sess-1",
      payload: {
        coalesced: false,
        window_ms: 0,
        changes: [
          {
            resource: "script",
            revision: 5,
            resource_id: "disk_changed",
            recommended_fetch: MODEL_SCRIPT_PATH,
          },
        ],
      },
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(MODEL_SCRIPT_PATH)).toBe("disk_changed:5");
    expect(diskChangedSpy).toHaveBeenCalledTimes(1);
    expect(diskChangedSpy).toHaveBeenCalledWith({
      revision: 5,
      sessionId: "sess-1",
    });
  });

  it("falls back cleanly to MODEL_SCRIPT_PATH when recommended_fetch is omitted on script change", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources, {
      scheduleFlush: (cb) => {
        cb();
        return () => {};
      },
    });

    const handled = bridge.handleEvent({
      type: "resource.batch_changed",
      seq: 13,
      session_id: "sess-1",
      payload: {
        coalesced: false,
        window_ms: 0,
        changes: [
          {
            resource: "script",
            revision: 9,
          },
        ],
      },
    });

    expect(handled).toBe(true);
    expect(resources.getRevision(MODEL_SCRIPT_PATH)).toBe(9);
  });
});
