import { describe, expect, it, vi } from "vitest";

import { PendingFormRegistry, type PendingForm } from "./PendingFormRegistry";
import { installPendingFormUnloadGuard } from "./pendingFormUnloadGuard";

function form(patch: Partial<PendingForm> = {}): PendingForm {
  return {
    apply: vi.fn(async () => true),
    applying: false,
    dirty: false,
    mode: "staged",
    reset: vi.fn(async () => undefined),
    valid: true,
    ...patch,
  };
}

function setup() {
  const registry = new PendingFormRegistry();
  const target = new EventTarget();
  const dispose = installPendingFormUnloadGuard(registry, target as unknown as Window);
  const asksBeforeUnload = () => {
    const event = new Event("beforeunload", { cancelable: true });
    target.dispatchEvent(event);
    return event.defaultPrevented;
  };
  return { asksBeforeUnload, dispose, registry };
}

describe("installPendingFormUnloadGuard", () => {
  it("asks only while a staged form has unapplied edits", () => {
    const { asksBeforeUnload, registry } = setup();
    const owner = Symbol("form");
    expect(asksBeforeUnload()).toBe(false);

    registry.register(owner, form());
    expect(asksBeforeUnload()).toBe(false);

    registry.update(owner, form({ dirty: true }));
    expect(asksBeforeUnload()).toBe(true);

    registry.update(owner, form());
    expect(asksBeforeUnload()).toBe(false);
  });

  it("covers the script buffer and an apply in progress, not live viewport edits", () => {
    const { asksBeforeUnload, registry } = setup();
    const owner = Symbol("form");
    registry.register(owner, form({ dirty: true, mode: "liveViewport" }));
    expect(asksBeforeUnload()).toBe(false);

    registry.update(owner, form({ dirty: true, mode: "scriptBuffer" }));
    expect(asksBeforeUnload()).toBe(true);

    registry.update(owner, form({ applying: true }));
    expect(asksBeforeUnload()).toBe(true);
  });

  it("stops asking once the form is gone or the guard is disposed", () => {
    const { asksBeforeUnload, dispose, registry } = setup();
    const owner = Symbol("form");
    registry.register(owner, form({ dirty: true }));
    registry.unregister(owner);
    expect(asksBeforeUnload()).toBe(false);

    registry.register(owner, form({ dirty: true }));
    dispose();
    expect(asksBeforeUnload()).toBe(false);
  });
});
