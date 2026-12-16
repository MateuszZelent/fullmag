"use client";

import { useSyncExternalStore } from "react";

const STORAGE_KEY = "fullmag.modules.microlab.enabled.v1";
const SERVER_SNAPSHOT = false;

let enabled = SERVER_SNAPSHOT;
let storageWindow: Window | null = null;
let hydratedWindow: Window | null = null;
const listeners = new Set<() => void>();

function publish(next: boolean): void {
  if (enabled === next) return;
  enabled = next;
  for (const listener of listeners) listener();
}

function readEnabledFromStorage(target: Window): boolean | null {
  try {
    return target.localStorage.getItem(STORAGE_KEY) === "true";
  } catch {
    return null;
  }
}

function handleStorage(event: StorageEvent): void {
  if (event.key !== null && event.key !== STORAGE_KEY) return;
  if (!storageWindow) return;
  if (event.storageArea != null) {
    try {
      if (event.storageArea !== storageWindow.localStorage) return;
    } catch {
      return;
    }
  }
  const stored = readEnabledFromStorage(storageWindow);
  if (stored !== null) publish(stored);
}

function synchronizeBrowserState(): void {
  if (typeof window === "undefined") {
    if (storageWindow !== null) {
      storageWindow.removeEventListener?.("storage", handleStorage);
      storageWindow = null;
      hydratedWindow = null;
    }
    return;
  }
  const currentWindow = window;

  if (storageWindow !== currentWindow) {
    storageWindow?.removeEventListener?.("storage", handleStorage);
    storageWindow = currentWindow;
    hydratedWindow = null;
    currentWindow.addEventListener?.("storage", handleStorage);
  }

  if (hydratedWindow === currentWindow) return;
  const stored = readEnabledFromStorage(currentWindow);
  if (stored === null) return;
  hydratedWindow = currentWindow;
  publish(stored);
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  synchronizeBrowserState();
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): boolean {
  synchronizeBrowserState();
  return enabled;
}

function setEnabled(next: boolean): void {
  synchronizeBrowserState();
  if (typeof window !== "undefined") {
    try {
      if (next) window.localStorage.setItem(STORAGE_KEY, "true");
      else window.localStorage.removeItem(STORAGE_KEY);
    } catch {
      // Keep the setting usable in memory when browser storage is unavailable.
    }
  }
  publish(next);
}

export const microLabModule = {
  getSnapshot,
  subscribe,
  setEnabled,
};

export function useMicroLabEnabled(): boolean {
  return useSyncExternalStore(
    microLabModule.subscribe,
    microLabModule.getSnapshot,
    () => SERVER_SNAPSHOT,
  );
}
