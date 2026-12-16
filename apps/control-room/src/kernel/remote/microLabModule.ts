"use client";

import { useSyncExternalStore } from "react";

import type {
  MicroLabDeviceStatusResource,
  MicroLabProfilePreferences,
  MicroLabProfileSettings,
} from "../api/apiTypes";

const STORAGE_KEY = "fullmag.modules.microlab.enabled.v1";
const SERVER_SNAPSHOT = false;

let enabled = SERVER_SNAPSHOT;
let profilePreferences: MicroLabProfilePreferences | null = null;
let profileAvailable = false;
let deviceStatusChecked = false;
let mutationRevision = 0;
let storageWindow: Window | null = null;
let hydratedWindow: Window | null = null;
const listeners = new Set<() => void>();

export interface MicroLabProfileWriter {
  device?: (signal?: AbortSignal) => Promise<MicroLabDeviceStatusResource>;
  configureDevice?: (
    settings: MicroLabProfileSettings,
    signal?: AbortSignal,
  ) => Promise<MicroLabDeviceStatusResource>;
}

function publish(next: boolean, notifyUnchanged = false): void {
  if (enabled === next && !notifyUnchanged) return;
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
  if (profileAvailable) return;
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
    profilePreferences = null;
    profileAvailable = false;
    deviceStatusChecked = false;
    currentWindow.addEventListener?.("storage", handleStorage);
  }

  if (profileAvailable || hydratedWindow === currentWindow) return;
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
  if (profileAvailable) return;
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

function applyDeviceStatus(status: MicroLabDeviceStatusResource): void {
  synchronizeBrowserState();
  deviceStatusChecked = true;
  if (status.preferences) {
    const next = status.preferences;
    const preferencesChanged = !profileAvailable || !profilePreferences ||
      profilePreferences.module_enabled !== next.module_enabled ||
      profilePreferences.remember_on_host !== next.remember_on_host ||
      profilePreferences.auto_sign_in !== next.auto_sign_in ||
      profilePreferences.profile_revision !== next.profile_revision;
    profilePreferences = next;
    profileAvailable = true;
    if (typeof window !== "undefined") hydratedWindow = window;
    publish(next.module_enabled, preferencesChanged);
    return;
  }
  const profileWasAvailable = profileAvailable;
  profilePreferences = null;
  profileAvailable = false;
  hydratedWindow = null;
  if (profileWasAvailable) publish(enabled, true);
  synchronizeBrowserState();
}

function profileSettings(): MicroLabProfilePreferences | null {
  return profilePreferences;
}

function isProfileConflict(error: unknown): boolean {
  return Boolean(error && typeof error === "object" && "status" in error &&
    (error as { status?: unknown }).status === 409);
}

function isMissingProfileRoute(error: unknown): boolean {
  return Boolean(error && typeof error === "object" && "status" in error &&
    [404, 405].includes((error as { status?: number }).status ?? 0));
}

async function updateProfile(
  patch: Partial<Pick<MicroLabProfilePreferences, "module_enabled" | "remember_on_host" | "auto_sign_in">>,
  writer: MicroLabProfileWriter,
): Promise<MicroLabDeviceStatusResource | null> {
  const current = profilePreferences;
  if (!current || !writer.configureDevice) return null;
  const revision = ++mutationRevision;
  try {
    const updated = await writer.configureDevice({ ...current, ...patch });
    if (revision !== mutationRevision) return null;
    applyDeviceStatus(updated);
    return updated;
  } catch (error) {
    if (revision === mutationRevision && isProfileConflict(error) && writer.device) {
      try {
        applyDeviceStatus(await writer.device());
      } catch {
        // Keep the last confirmed settings until the next status refresh.
      }
    }
    throw error;
  } finally {
    if (revision === mutationRevision) mutationRevision++;
  }
}

async function setEnabledFromClient(next: boolean, writer?: MicroLabProfileWriter): Promise<void> {
  if (!profilePreferences && writer?.device) {
    try {
      applyDeviceStatus(await writer.device());
    } catch {
      // Older local builds keep their per-origin setting when profile status is unavailable.
    }
  }
  if (!writer?.configureDevice || !profilePreferences) {
    setEnabled(next);
    return;
  }
  try {
    const updated = await updateProfile({ module_enabled: next }, writer);
    if (!updated) setEnabled(next);
  } catch (error) {
    if (isMissingProfileRoute(error)) {
      profilePreferences = null;
      profileAvailable = false;
      setEnabled(next);
      return;
    }
    throw error;
  }
}

export const microLabModule = {
  getSnapshot,
  subscribe,
  setEnabled,
  setEnabledFromClient,
  applyDeviceStatus,
  profileSettings,
  deviceStatusChecked: () => deviceStatusChecked,
  updateProfile,
  profileMutationRevision: () => mutationRevision,
};

export function useMicroLabEnabled(): boolean {
  return useSyncExternalStore(
    microLabModule.subscribe,
    microLabModule.getSnapshot,
    () => SERVER_SNAPSHOT,
  );
}
