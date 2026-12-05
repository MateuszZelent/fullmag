import { describe, expect, it, vi } from "vitest";

import { MODEL_SCENE_PATH, SESSION_CURRENT_PATH, SESSION_GPU_RESERVATION_PATH } from "../api/apiPaths";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";

import { ResourceInvalidationController } from "./ResourceInvalidationController";
import { sessionScopedResourceKey } from "./sessionResourceIdentity";

describe("ResourceInvalidationController", () => {
  it("tracks resource revisions and emits invalidation events", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);
    const eventListener = vi.fn();
    const resourceListener = vi.fn();

    bus.on("resource:invalidated", eventListener);
    controller.subscribe("session:status", resourceListener);

    controller.invalidate("session:status", 3);

    expect(controller.getRevision("session:status")).toBe(3);
    expect(resourceListener).toHaveBeenCalledWith(3);
    expect(eventListener).toHaveBeenCalledWith({
      resourceKey: "session:status",
      revision: 3,
    });
  });

  it("does not notify subscribers for duplicate resource revisions", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);
    const eventListener = vi.fn();
    const resourceListener = vi.fn();

    bus.on("resource:invalidated", eventListener);
    controller.subscribe("session:status", resourceListener);

    controller.invalidate("session:status", 3);
    controller.invalidate("session:status", 3);
    controller.invalidate("session:status", 4);

    expect(resourceListener).toHaveBeenCalledTimes(2);
    expect(eventListener).toHaveBeenCalledTimes(2);
    expect(controller.getRevision("session:status")).toBe(4);
  });

  it("does not move numeric resource revisions backwards", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);
    const eventListener = vi.fn();
    const resourceListener = vi.fn();

    bus.on("resource:invalidated", eventListener);
    controller.subscribe("visualization/state", resourceListener);

    controller.invalidate("visualization/state", 11);
    controller.invalidate("visualization/state", 10);

    expect(controller.getRevision("visualization/state")).toBe(11);
    expect(resourceListener).toHaveBeenCalledTimes(1);
    expect(eventListener).toHaveBeenCalledTimes(1);
  });

  it("invalidates subscribed child resources by prefix", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);
    const fieldListener = vi.fn();
    const scalarListener = vi.fn();

    controller.subscribe("data:fields:m:full", fieldListener);
    controller.subscribe("data:scalars", scalarListener);

    controller.invalidatePrefix("data:fields", 7);

    expect(fieldListener).toHaveBeenCalledWith(7);
    expect(scalarListener).not.toHaveBeenCalled();
    expect(controller.getRevision("data:fields:m:full")).toBe(7);
  });

  it("invalidates subscribed resources by predicate", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);
    const mListener = vi.fn();
    const hEffListener = vi.fn();

    controller.subscribe("data:fields:m:samples/vector", mListener);
    controller.subscribe("data:fields:H_eff:samples/vector", hEffListener);

    controller.invalidateMatching(
      (resourceKey) => resourceKey.includes(":m:"),
      12,
    );

    expect(mListener).toHaveBeenCalledWith(12);
    expect(hEffListener).not.toHaveBeenCalled();
    expect(controller.getRevision("data:fields:m:samples/vector")).toBe(12);
    expect(controller.getRevision("data:fields:H_eff:samples/vector")).toBeNull();
  });

  it("applies prefix revisions to child resources subscribed after invalidation", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);

    controller.invalidatePrefix("data:fields", 7);

    expect(controller.getRevision("data:fields:m:full")).toBe(7);
  });

  it("does not move numeric child revisions backwards through prefix revisions", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);

    controller.invalidate("data:fields:m:full", 9);
    controller.invalidatePrefix("data:fields", 8);

    expect(controller.getRevision("data:fields:m:full")).toBe(9);
  });

  it("lets an exact resource revision supersede an older session-scope prefix", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);

    controller.subscribe(MODEL_SCENE_PATH, () => {});
    controller.invalidatePrefix(SESSION_CURRENT_PATH, "session:active:10");
    controller.invalidate(MODEL_SCENE_PATH, 16);

    expect(controller.getRevision(MODEL_SCENE_PATH)).toBe(16);
  });

  it("applies canonical session-prefix invalidation to session-scoped keys", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);
    const resourceKey = sessionScopedResourceKey(
      { sessionId: "session-a", sessionEpoch: "session-a@7", requestScopeEpoch: "test-api:7" },
      MODEL_SCENE_PATH,
    );
    const listener = vi.fn();

    controller.subscribe(resourceKey, listener);
    controller.invalidatePrefix(SESSION_CURRENT_PATH, "session:session-a:8");

    expect(listener).toHaveBeenCalledWith("session:session-a:8");
    expect(controller.getRevision(resourceKey)).toBe("session:session-a:8");
  });

  it("keeps exact session-scoped resources out of canonical path prefixes", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);
    const sessionScopeKey = sessionScopedResourceKey(
      { sessionId: "session-a", sessionEpoch: "session-a@7", requestScopeEpoch: "test-api:7" },
      MODEL_SCENE_PATH,
    );
    const sceneListener = vi.fn();
    const descendantKey = `${sessionScopeKey}/diagnostics`;
    const descendantListener = vi.fn();

    controller.subscribe(sessionScopeKey, sceneListener);
    controller.subscribe(descendantKey, descendantListener);
    controller.invalidatePrefix(MODEL_SCENE_PATH, 10);

    expect(sceneListener).not.toHaveBeenCalled();
    expect(controller.getRevision(sessionScopeKey)).toBeNull();
    expect(descendantListener).toHaveBeenCalledWith(10);
    expect(controller.getRevision(descendantKey)).toBe(10);
  });

  it("does not carry an old scene-path prefix revision into a replacement session", () => {
    const bus = new EventBus<KernelEventMap>();
    const controller = new ResourceInvalidationController(bus);
    const oldSceneKey = sessionScopedResourceKey(
      { sessionId: "session-old", sessionEpoch: "session-old@1", requestScopeEpoch: "api:1" },
      MODEL_SCENE_PATH,
    );
    const newSceneKey = sessionScopedResourceKey(
      { sessionId: "session-new", sessionEpoch: "session-new@1", requestScopeEpoch: "api:2" },
      MODEL_SCENE_PATH,
    );

    controller.invalidate(oldSceneKey, 10);
    controller.invalidatePrefix(MODEL_SCENE_PATH, 10);
    controller.invalidatePrefix(SESSION_CURRENT_PATH, "session:session-new");
    controller.invalidate(newSceneKey, 1);
    controller.invalidate(newSceneKey, 2);

    expect(controller.getRevision(newSceneKey)).toBe(2);
  });

  it.each([MODEL_SCENE_PATH, SESSION_GPU_RESERVATION_PATH])(
    "propagates exact canonical invalidation of %s to an active session-scoped key",
    (canonicalPath) => {
      const bus = new EventBus<KernelEventMap>();
      const controller = new ResourceInvalidationController(bus);
      const resourceKey = sessionScopedResourceKey(
        { sessionId: "session-a", sessionEpoch: "session-a@7", requestScopeEpoch: "test-api:7" },
        canonicalPath,
      );
      const listener = vi.fn();

      controller.subscribe(resourceKey, listener);
      controller.invalidate(canonicalPath, "new-resource-revision");

      expect(listener).toHaveBeenCalledWith("new-resource-revision");
      expect(controller.getRevision(resourceKey)).toBe("new-resource-revision");
    },
  );
});
