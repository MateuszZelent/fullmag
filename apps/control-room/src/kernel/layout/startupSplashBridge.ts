"use client";

import { useSyncExternalStore } from "react";

export type StartupSplashTarget = "session" | "home" | "workspace";
export type StartupSplashError = "error" | "status-error" | "status-inconsistent" | null;

export interface StartupSplashSnapshot {
  readonly appMounted: boolean;
  readonly visible: boolean;
  readonly presented: boolean;
  readonly target: StartupSplashTarget;
  readonly checking: boolean;
  readonly collectionReady: boolean;
  readonly error: StartupSplashError;
  readonly onRetry: () => void;
}

const NOOP = () => undefined;

const INITIAL_SNAPSHOT: StartupSplashSnapshot = {
  appMounted: false,
  visible: true,
  presented: false,
  target: "session",
  checking: true,
  collectionReady: false,
  error: null,
  onRetry: NOOP,
};

/**
 * Lightweight bridge between the persistent top-level splash host
 * (`WorkspaceBootstrapGate`) and the lazily loaded `WorkspaceShellClient`.
 *
 * Keeping the splash host outside the heavy application chunk lets the startup
 * OffscreenCanvas Worker paint and animate before `KernelProvider`, Three.js,
 * ECharts, or CodeMirror download, while ensuring only one `<dialog class="fm-assembly">`
 * ever exists in the DOM.
 */
class StartupSplashBridge {
  private hostCount = 0;
  private snapshot: StartupSplashSnapshot = INITIAL_SNAPSHOT;
  private readonly listeners = new Set<() => void>();

  private emit(): void {
    for (const listener of this.listeners) listener();
  }

  mountHost = (): (() => void) => {
    this.hostCount += 1;
    return () => {
      this.hostCount = Math.max(0, this.hostCount - 1);
      if (this.hostCount === 0) {
        this.snapshot = INITIAL_SNAPSHOT;
      }
    };
  };

  isExternallyHosted = (): boolean => this.hostCount > 0;

  getSnapshot = (): StartupSplashSnapshot => this.snapshot;

  getServerSnapshot = (): StartupSplashSnapshot => INITIAL_SNAPSHOT;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  publishFromShell(update: {
    readonly connecting: boolean;
    readonly target: StartupSplashTarget;
    readonly checking: boolean;
    readonly collectionReady: boolean;
    readonly error: StartupSplashError;
    readonly onRetry: () => void;
  }): void {
    const visible = !this.snapshot.presented || update.connecting;
    if (
      this.snapshot.appMounted &&
      this.snapshot.visible === visible &&
      this.snapshot.target === update.target &&
      this.snapshot.checking === update.checking &&
      this.snapshot.collectionReady === update.collectionReady &&
      this.snapshot.error === update.error &&
      this.snapshot.onRetry === update.onRetry
    ) {
      return;
    }
    this.snapshot = {
      ...this.snapshot,
      appMounted: true,
      visible,
      target: update.target,
      checking: update.checking,
      collectionReady: update.collectionReady,
      error: update.error,
      onRetry: update.onRetry,
    };
    this.emit();
  }

  publishBootstrapError(onRetry: () => void): void {
    this.snapshot = {
      ...this.snapshot,
      visible: true,
      target: "session",
      checking: false,
      collectionReady: false,
      error: "error",
      onRetry,
    };
    this.emit();
  }

  markPresented = (): void => {
    if (this.snapshot.presented && !this.snapshot.visible) return;
    const stillConnecting = this.snapshot.appMounted && this.snapshot.target === "session";
    this.snapshot = {
      ...this.snapshot,
      presented: true,
      visible: stillConnecting,
    };
    this.emit();
  };

  resetForTests(): void {
    this.hostCount = 0;
    this.snapshot = INITIAL_SNAPSHOT;
    this.listeners.clear();
  }
}

export const startupSplashBridge = new StartupSplashBridge();

export function useStartupSplashState(): StartupSplashSnapshot {
  return useSyncExternalStore(
    startupSplashBridge.subscribe,
    startupSplashBridge.getSnapshot,
    startupSplashBridge.getServerSnapshot,
  );
}
