import { afterEach, describe, expect, it, vi } from "vitest";

import { startupSplashBridge } from "./startupSplashBridge";

afterEach(() => {
  startupSplashBridge.resetForTests();
});

describe("startupSplashBridge", () => {
  it("keeps the splash visible until the shell mounts and presentation completes, then reopens only on reconnect", () => {
    expect(startupSplashBridge.isExternallyHosted()).toBe(false);
    const unmount = startupSplashBridge.mountHost();
    expect(startupSplashBridge.isExternallyHosted()).toBe(true);
    expect(startupSplashBridge.getSnapshot()).toMatchObject({
      appMounted: false,
      visible: true,
      presented: false,
      target: "session",
      checking: true,
    });

    const onRetry = vi.fn();
    startupSplashBridge.publishFromShell({
      connecting: false,
      target: "home",
      checking: false,
      collectionReady: true,
      error: null,
      onRetry,
    });
    expect(startupSplashBridge.getSnapshot()).toMatchObject({
      appMounted: true,
      visible: true,
      presented: false,
      target: "home",
      checking: false,
      collectionReady: true,
    });

    startupSplashBridge.markPresented();
    expect(startupSplashBridge.getSnapshot()).toMatchObject({
      visible: false,
      presented: true,
    });

    // Later session reconnect re-shows the splash cleanly.
    startupSplashBridge.publishFromShell({
      connecting: true,
      target: "session",
      checking: false,
      collectionReady: true,
      error: null,
      onRetry,
    });
    expect(startupSplashBridge.getSnapshot()).toMatchObject({
      visible: true,
      target: "session",
    });

    unmount();
    expect(startupSplashBridge.isExternallyHosted()).toBe(false);
  });

  it("surfaces bootstrap chunk errors with retry action", () => {
    const unmount = startupSplashBridge.mountHost();
    const retry = vi.fn();
    startupSplashBridge.publishBootstrapError(retry);
    expect(startupSplashBridge.getSnapshot()).toMatchObject({
      visible: true,
      checking: false,
      error: "error",
      onRetry: retry,
    });
    unmount();
  });
});
