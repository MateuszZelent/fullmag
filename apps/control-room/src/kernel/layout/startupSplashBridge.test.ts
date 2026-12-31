import { afterEach, describe, expect, it, vi } from "vitest";

import { isDesktopSplashHosted, startupSplashBridge } from "./startupSplashBridge";

afterEach(() => {
  startupSplashBridge.resetForTests();
  if (typeof window !== "undefined") {
    delete (window as Window & { __FULLMAG_DESKTOP_SPLASH__?: unknown }).__FULLMAG_DESKTOP_SPLASH__;
  }
});

describe("startupSplashBridge", () => {
  it("keeps the startup splash visible until presentation completes and never reopens for session changes", () => {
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

    // Reconnecting uses the regular shell and cannot restart the startup intro.
    startupSplashBridge.publishFromShell({
      target: "session",
      checking: false,
      collectionReady: true,
      error: null,
      onRetry,
    });
    expect(startupSplashBridge.getSnapshot()).toMatchObject({
      visible: false,
      presented: true,
      target: "session",
    });
    startupSplashBridge.publishFromShell({
      target: "session",
      checking: false,
      collectionReady: true,
      error: "status-error",
      onRetry,
    });
    expect(startupSplashBridge.getSnapshot()).toMatchObject({
      visible: false,
      presented: true,
      error: "status-error",
    });

    unmount();
    expect(startupSplashBridge.isExternallyHosted()).toBe(false);
  });

  it("can retire the animation before an embedded instance mounts its shell", () => {
    const unmount = startupSplashBridge.mountHost();
    startupSplashBridge.markPresented();
    const retry = vi.fn();
    startupSplashBridge.publishFromShell({
      target: "session", checking: true, collectionReady: false, error: null, onRetry: retry,
    });
    expect(startupSplashBridge.getSnapshot()).toMatchObject({ visible: false, presented: true });
    startupSplashBridge.publishBootstrapError(retry);
    expect(startupSplashBridge.getSnapshot()).toMatchObject({ visible: false, presented: true, error: "error", onRetry: retry });
    unmount();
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

  it("detects when the Tauri host owns a standalone native splash window", () => {
    const previousWindow = globalThis.window;
    const fakeWindow: Record<string, unknown> = {};
    vi.stubGlobal("window", fakeWindow);
    try {
      expect(isDesktopSplashHosted()).toBe(false);
      fakeWindow.__FULLMAG_DESKTOP_SPLASH__ = true;
      expect(isDesktopSplashHosted()).toBe(true);
      fakeWindow.__FULLMAG_DESKTOP_SPLASH__ = false;
      expect(isDesktopSplashHosted()).toBe(false);
    } finally {
      if (previousWindow === undefined) {
        vi.unstubAllGlobals();
      } else {
        vi.stubGlobal("window", previousWindow);
      }
    }
  });
});
