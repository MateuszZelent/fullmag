// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { DATA_FIELD_META_PATH } from "@/kernel/api/apiPaths";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { emitResourceLoadFailed } from "@/kernel/resources/resourceLoadFailure";
import { ToastHost } from "@/shared/ui/Toast";
import { createToastStore, type ToastStore } from "@/shared/ui/toastStore";

import { KernelNotificationBridge } from "./KernelNotificationBridge";
import {
  mapMeshTopologyRenderedToToast,
  mapResourceLoadFailedToToast,
} from "./notificationToastMapper";

(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

interface MountedHarness {
  readonly bus: EventBus<KernelEventMap>;
  readonly container: HTMLDivElement;
  readonly root: Root;
  readonly store: ToastStore;
  showRuntimeBanner(): void;
  unmount(): void;
}

function mountNotificationHarness(
  connectionStatusVisible = false,
  runtimeStatusVisible = false,
): MountedHarness {
  const bus = new EventBus<KernelEventMap>();
  const store = createToastStore();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const render = (showRuntime: boolean) => act(() => {
    root.render(
      <>
        <KernelNotificationBridge
          bus={bus}
          store={store}
          connectionStatusVisible={connectionStatusVisible}
          runtimeStatusVisible={showRuntime}
        />
        <ToastHost store={store} />
      </>,
    );
  });

  render(runtimeStatusVisible);
  return {
    showRuntimeBanner: () => render(true),
    bus,
    container,
    root,
    store,
    unmount() {
      act(() => {
        root.unmount();
      });
      store.dispose();
      container.remove();
    },
  };
}

describe("KernelNotificationBridge", () => {
  let harness: MountedHarness | null = null;

  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    harness?.unmount();
    harness = null;
    document.body.innerHTML = "";
    vi.useRealTimers();
  });

  it("uses the connection banner for API outages while retaining all unrelated resource errors", () => {
    harness = mountNotificationHarness(true);
    const failure: KernelEventMap["resource:load-failed"] = {
      cause: "Fullmag API unavailable",
      errorName: "ControlRoomApiError",
      resourceKey: "workspace:items",
      revision: null,
      situation: "Reading the index",
      source: "resource-hook",
      status: 502,
    };
    act(() => {
      for (let i = 0; i < 10; i++) harness?.bus.emit("resource:load-failed", failure);
      vi.advanceTimersByTime(50);
    });
    expect(document.body.querySelector(".fm-toast")).toBeNull();
    act(() => {
      harness?.bus.emit("resource:load-failed", { ...failure, cause: "Access denied", status: 403 });
      vi.advanceTimersByTime(50);
    });
    expect(document.body.textContent).toContain("Access denied");
  });

  it("lets the Home runtime banner explain only the matching failure", () => {
    const mounted = mountNotificationHarness();
    harness = mounted;
    const publish = (code: string, message: string) => {
      act(() => {
        emitResourceLoadFailed({
          bus: mounted.bus,
          error: new ControlRoomApiError(message, 503, null, code),
          resourceKey: "workspace:items",
          revision: null,
        });
        vi.advanceTimersByTime(50);
      });
    };
    publish("runtime_unavailable", "Runtime unavailable");
    expect(mounted.store.getSnapshot().items).toHaveLength(1);
    mounted.showRuntimeBanner();
    publish("runtime_unavailable", "Runtime unavailable");
    expect(mounted.store.getSnapshot().items).toHaveLength(0);
    publish("storage_busy", "Storage is read-only");
    expect(document.body.textContent).toContain("Storage is read-only");
  });

  it("still reports API outages when the connection banner is absent", () => {
    harness = mountNotificationHarness();
    act(() => {
      harness?.bus.emit("resource:load-failed", {
        cause: "Fullmag API unavailable",
        errorName: "ControlRoomApiError",
        resourceKey: "workspace:items",
        revision: null,
        situation: "Reading the index",
        source: "resource-hook",
        status: 502,
      });
      vi.advanceTimersByTime(50);
    });
    expect(document.body.textContent).toContain("Fullmag API unavailable");
  });

  it("maps and renders mesh:topology-rendered as a polite success toast", () => {
    const mapped = mapMeshTopologyRenderedToToast({
      meshRevision: 42,
      rendererId: "viewport-main",
    });

    expect(mapped.variant).toBe("success");
    expect(mapped.source).toBe("mesh");
    expect(mapped.title).toBe("Mesh built");
    expect(mapped.description).toContain("rev 42");
    expect(mapped.description).toContain("viewport updated");

    harness = mountNotificationHarness();

    act(() => {
      harness?.bus.emit("mesh:topology-rendered", {
        meshRevision: 42,
        rendererId: "viewport-main",
      });
      vi.advanceTimersByTime(50);
    });

    const toast = document.body.querySelector(
      '.fm-toast[data-variant="success"][data-toast-source="mesh"]',
    );
    expect(toast).not.toBeNull();
    expect(toast?.getAttribute("role")).toBeNull();
    expect(toast?.querySelector(".fm-toast__title")?.textContent).toContain(
      "Mesh built",
    );
    expect(
      toast?.querySelector(".fm-toast__description")?.textContent,
    ).toContain("rev 42");
    expect(
      toast?.querySelector(".fm-toast__description")?.textContent,
    ).toContain("viewport updated");

    const politeRegion = document.body.querySelector(
      '[role="status"][aria-live="polite"]',
    );
    const assertiveRegion = document.body.querySelector(
      '[role="alert"][aria-live="assertive"]',
    );
    expect(politeRegion?.textContent).toContain("Mesh built");
    expect(assertiveRegion?.textContent?.trim() ?? "").toBe("");
  });

  it("maps and renders resource:load-failed for a quantity with expandable technical details and assertive alert announcement", () => {
    const resourceKey = `${DATA_FIELD_META_PATH.replace(
      "{quantity_id}",
      "H_eff",
    )}?component=magnitude`;
    const payload: KernelEventMap["resource:load-failed"] = {
      cause: "Request failed with status 404",
      errorName: "ControlRoomApiError",
      resourceKey,
      revision: null,
      situation: "Loading field metadata for the selected quantity",
      source: "resource-hook",
      status: 404,
    };

    const mapped = mapResourceLoadFailedToToast(payload);
    expect(mapped.variant).toBe("error");
    expect(mapped.source).toBe("resource");
    expect(mapped.title).toBe("Quantity data unavailable");
    expect(mapped.description).toContain("Quantity H_eff");
    expect(mapped.description).toContain("field metadata request");
    expect(mapped.technical).toContain("Status 404");
    expect(mapped.technical).toContain("Cause ControlRoomApiError");
    expect(mapped.technical).toContain("Loading field metadata");
    expect(mapped.technical).toContain("Log resource:load-failed");

    harness = mountNotificationHarness();

    act(() => {
      harness?.bus.emit("resource:load-failed", payload);
      vi.advanceTimersByTime(50);
    });

    const toast = document.body.querySelector(
      '.fm-toast[data-variant="error"][data-toast-source="resource"]',
    );
    expect(toast).not.toBeNull();
    expect(toast?.querySelector(".fm-toast__title")?.textContent).toContain(
      "Quantity data unavailable",
    );
    expect(
      toast?.querySelector(".fm-toast__description")?.textContent,
    ).toContain("Quantity H_eff");
    expect(
      toast?.querySelector(".fm-toast__description")?.textContent,
    ).toContain("field metadata request");

    const technical = toast?.querySelector("details.fm-toast__technical");
    expect(technical).not.toBeNull();
    expect(technical?.textContent).toContain("Status 404");
    expect(technical?.textContent).toContain("Cause ControlRoomApiError");
    expect(technical?.textContent).toContain("Loading field metadata");
    expect(technical?.textContent).toContain("Log resource:load-failed");

    const assertiveRegion = document.body.querySelector(
      '[role="alert"][aria-live="assertive"]',
    );
    expect(assertiveRegion?.textContent).toContain("Quantity data unavailable");
  });

  it("deduplicates repeated viewport mesh delivery events with a repeat counter", () => {
    harness = mountNotificationHarness();

    act(() => {
      harness?.bus.emit("mesh:topology-rendered", {
        meshRevision: 4,
        rendererId: "viewport-main",
      });
      harness?.bus.emit("mesh:topology-rendered", {
        meshRevision: 4,
        rendererId: "viewport-main",
      });
      vi.advanceTimersByTime(50);
    });

    const items = harness.store.getSnapshot().items;
    expect(items).toHaveLength(1);
    expect(items[0]?.repeatCount).toBe(2);

    const toasts = document.body.querySelectorAll(
      '.fm-toast[data-variant="success"][data-toast-source="mesh"]',
    );
    expect(toasts).toHaveLength(1);
    expect(toasts[0]?.querySelector(".fm-toast__repeat")?.textContent).toContain(
      "×2",
    );
  });

  it("collapses concurrent identical resource error toasts across different endpoints with ×2 repeat count", () => {
    harness = mountNotificationHarness();

    act(() => {
      harness?.bus.emit("resource:load-failed", {
        cause:
          "Workspace changes are unavailable while runtime execution cannot be confirmed.",
        errorName: "ControlRoomApiError",
        resourceKey: "/v2/sessions/current/simulation/objects/a/metrics",
        revision: null,
        situation: "Loading object metrics",
        source: "resource-hook",
        status: 503,
      });
      harness?.bus.emit("resource:load-failed", {
        cause:
          "Workspace changes are unavailable while runtime execution cannot be confirmed.",
        errorName: "ControlRoomApiError",
        resourceKey: "/v2/sessions/current/model/geometry/diagnostics",
        revision: null,
        situation: "Loading geometry diagnostics",
        source: "resource-hook",
        status: 503,
      });
      vi.advanceTimersByTime(50);
    });

    const items = harness.store.getSnapshot().items;
    expect(items).toHaveLength(1);
    expect(items[0]?.title).toBe("Resource load failed");
    expect(items[0]?.repeatCount).toBe(2);

    const toasts = document.body.querySelectorAll(
      '.fm-toast[data-variant="error"][data-toast-source="resource"]',
    );
    expect(toasts).toHaveLength(1);
    expect(toasts[0]?.querySelector(".fm-toast__title")?.textContent).toContain(
      "Resource load failed",
    );
    expect(toasts[0]?.querySelector(".fm-toast__repeat")?.textContent).toContain(
      "×2",
    );
  });

  it("keeps resource error toasts persistent past 5s and dismisses them manually", () => {
    harness = mountNotificationHarness();

    act(() => {
      harness?.bus.emit("mesh:topology-rendered", {
        meshRevision: 9,
        rendererId: "viewport-main",
      });
      harness?.bus.emit("resource:load-failed", {
        cause: "Backend unavailable",
        errorName: "ControlRoomApiError",
        resourceKey: "/v2/sessions/current/status",
        revision: null,
        situation: "Refreshing session status",
        source: "resource-hook",
        status: 503,
      });
    });

    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(2);

    // Advance well beyond legacy 5000ms TTL: success auto-dismisses, error persists.
    act(() => {
      vi.advanceTimersByTime(6_000);
    });
    act(() => {
      vi.advanceTimersByTime(25_000);
    });

    expect(
      document.body.querySelectorAll('.fm-toast[data-variant="success"]'),
    ).toHaveLength(0);
    const errorToasts = document.body.querySelectorAll(
      '.fm-toast[data-variant="error"][data-toast-source="resource"]',
    );
    expect(errorToasts).toHaveLength(1);

    const closeButton = errorToasts[0]?.querySelector<HTMLButtonElement>(
      "button.fm-toast__close",
    );
    expect(closeButton).not.toBeNull();

    act(() => {
      closeButton?.click();
      vi.advanceTimersByTime(500);
    });

    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(0);
    expect(harness.store.getSnapshot().items).toHaveLength(0);
  });

  it("stops forwarding EventBus events after unmount", () => {
    const bus = new EventBus<KernelEventMap>();
    const store = createToastStore();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<KernelNotificationBridge bus={bus} store={store} />);
    });
    act(() => {
      root.unmount();
    });

    act(() => {
      bus.emit("mesh:topology-rendered", {
        meshRevision: 11,
        rendererId: "viewport-main",
      });
      bus.emit("resource:load-failed", {
        cause: "Unmounted failure",
        errorName: "ControlRoomApiError",
        resourceKey: "/v2/sessions/current/status",
        revision: null,
        situation: "Unmounted check",
        source: "resource-hook",
        status: 500,
      });
    });

    expect(store.getSnapshot().items).toHaveLength(0);
    store.dispose();
    container.remove();
  });
});
