import { createElement } from "react";
import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import type { MicroLabProfileSettings } from "../api/apiTypes";
import { microLabModule, useMicroLabEnabled } from "./microLabModule";

const STORAGE_KEY = "fullmag.modules.microlab.enabled.v1";

type StorageState = {
  readonly values: Map<string, string>;
  readonly listeners: Set<(event: StorageEvent) => void>;
  readonly sessionStorage: object;
};

function installWindow(
  initial: ReadonlyArray<readonly [string, string]> = [],
  blocked = false,
  storageEvents = true,
  url?: string,
): { restore: () => void; state: StorageState } {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "window");
  const values = new Map(initial);
  const listeners = new Set<(event: StorageEvent) => void>();
  const sessionStorage = {};
  const state = { values, listeners, sessionStorage };
  const localStorage = {
    getItem: (key: string) => {
      if (blocked) throw new Error("storage blocked");
      return values.get(key) ?? null;
    },
    setItem: (key: string, value: string) => {
      if (blocked) throw new Error("storage blocked");
      values.set(key, value);
    },
    removeItem: (key: string) => {
      if (blocked) throw new Error("storage blocked");
      values.delete(key);
    },
  };
  const fakeWindow: Record<string, unknown> = { localStorage, sessionStorage };
  if (url) {
    fakeWindow.location = new URL(url);
  }
  if (storageEvents) {
    fakeWindow.addEventListener = (type: string, listener: (event: StorageEvent) => void) => {
      if (type === "storage") listeners.add(listener);
    };
    fakeWindow.removeEventListener = (type: string, listener: (event: StorageEvent) => void) => {
      if (type === "storage") listeners.delete(listener);
    };
  }
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    writable: true,
    value: fakeWindow,
  });
  return {
    restore: () => {
      if (previous) Object.defineProperty(globalThis, "window", previous);
      else Reflect.deleteProperty(globalThis, "window");
    },
    state,
  };
}

function dispatchStorage(
  state: StorageState,
  key: string | null,
  storageArea?: object | null,
): void {
  for (const listener of state.listeners) {
    listener({ key, storageArea } as StorageEvent);
  }
}

describe("microLabModule", () => {
  let restoreWindow: (() => void) | null = null;

  afterEach(() => {
    microLabModule.applyDeviceStatus({ available: false, host_token_saved: false, can_resume: false });
    microLabModule.setEnabled(false);
    restoreWindow?.();
    restoreWindow = null;
  });

  it("renders the server snapshot as disabled", () => {
    function Probe() {
      return createElement("span", null, String(useMicroLabEnabled()));
    }

    expect(renderToString(createElement(Probe))).toBe("<span>false</span>");
  });

  it("defaults to false even on localhost and stores only the explicit true opt-in", () => {
    const fake = installWindow([], false, true, "http://localhost:3281/home");
    restoreWindow = fake.restore;

    expect(microLabModule.getSnapshot()).toBe(false);
    expect(fake.state.values.has(STORAGE_KEY)).toBe(false);

    microLabModule.setEnabled(true);
    expect(microLabModule.getSnapshot()).toBe(true);
    expect(fake.state.values.get(STORAGE_KEY)).toBe("true");

    microLabModule.setEnabled(false);
    expect(microLabModule.getSnapshot()).toBe(false);
    expect(fake.state.values.has(STORAGE_KEY)).toBe(false);
  });

  it("restores only the exact true value from localStorage", () => {
    const fake = installWindow([[STORAGE_KEY, "true"]]);
    restoreWindow = fake.restore;

    expect(microLabModule.getSnapshot()).toBe(true);

    fake.state.values.set(STORAGE_KEY, "1");
    dispatchStorage(fake.state, STORAGE_KEY);
    expect(microLabModule.getSnapshot()).toBe(false);

    fake.state.values.set(STORAGE_KEY, "true");
    dispatchStorage(fake.state, STORAGE_KEY);
    expect(microLabModule.getSnapshot()).toBe(true);
  });

  it("handles storage events from other tabs, including clear", () => {
    const fake = installWindow([[STORAGE_KEY, "true"]]);
    restoreWindow = fake.restore;
    const updates: boolean[] = [];
    const unsubscribe = microLabModule.subscribe(() => {
      updates.push(microLabModule.getSnapshot());
    });

    fake.state.values.delete(STORAGE_KEY);
    dispatchStorage(fake.state, STORAGE_KEY);
    expect(microLabModule.getSnapshot()).toBe(false);

    fake.state.values.set(STORAGE_KEY, "true");
    dispatchStorage(fake.state, STORAGE_KEY);
    expect(microLabModule.getSnapshot()).toBe(true);

    fake.state.values.clear();
    dispatchStorage(fake.state, null);
    expect(microLabModule.getSnapshot()).toBe(false);
    expect(updates).toEqual([true, false, true, false]);

    fake.state.values.set(STORAGE_KEY, "true");
    dispatchStorage(fake.state, STORAGE_KEY, fake.state.sessionStorage);
    expect(microLabModule.getSnapshot()).toBe(false);
    unsubscribe();
  });

  it("keeps the in-memory setting usable when localStorage is blocked", () => {
    const fake = installWindow([], true);
    restoreWindow = fake.restore;

    expect(microLabModule.getSnapshot()).toBe(false);
    microLabModule.setEnabled(true);
    expect(microLabModule.getSnapshot()).toBe(true);
    dispatchStorage(fake.state, STORAGE_KEY);
    expect(microLabModule.getSnapshot()).toBe(true);
    microLabModule.setEnabled(false);
    expect(microLabModule.getSnapshot()).toBe(false);
  });

  it("uses the shared profile as authority and updates it with compare-and-swap settings", async () => {
    const fake = installWindow([[STORAGE_KEY, "true"]]);
    restoreWindow = fake.restore;
    const initial = {
      available: true,
      host_token_saved: true,
      can_resume: true,
      preferences: {
        module_enabled: false,
        remember_on_host: true,
        auto_sign_in: true,
        profile_revision: "a".repeat(32),
      },
    };
    microLabModule.applyDeviceStatus(initial);
    expect(microLabModule.getSnapshot()).toBe(false);
    microLabModule.setEnabled(true);
    fake.state.values.set(STORAGE_KEY, "true");
    dispatchStorage(fake.state, STORAGE_KEY);
    expect(microLabModule.getSnapshot()).toBe(false);

    const configureDevice = async (settings: MicroLabProfileSettings) => ({
      ...initial,
      preferences: { ...settings, profile_revision: "b".repeat(32) },
    });
    await microLabModule.setEnabledFromClient(true, {
      device: async () => initial,
      configureDevice,
    });
    expect(microLabModule.getSnapshot()).toBe(true);
    expect(microLabModule.profileSettings()).toMatchObject({
      module_enabled: true,
      profile_revision: "b".repeat(32),
    });
  });

  it("refreshes the shared profile after a compare-and-swap conflict", async () => {
    const updated = {
      available: true,
      host_token_saved: false,
      can_resume: false,
      preferences: {
        module_enabled: false,
        remember_on_host: false,
        auto_sign_in: false,
        profile_revision: "c".repeat(32),
      },
    };
    microLabModule.applyDeviceStatus({
      ...updated,
      preferences: { ...updated.preferences, profile_revision: "b".repeat(32) },
    });
    const conflict = Object.assign(new Error("changed"), { status: 409 });
    await expect(microLabModule.setEnabledFromClient(true, {
      device: async () => updated,
      configureDevice: async () => { throw conflict; },
    })).rejects.toBe(conflict);
    expect(microLabModule.getSnapshot()).toBe(false);
    expect(microLabModule.profileSettings()?.profile_revision).toBe("c".repeat(32));
  });

  it("works with a window mock that does not implement storage events", () => {
    const fake = installWindow([], false, false);
    restoreWindow = fake.restore;

    expect(microLabModule.getSnapshot()).toBe(false);
    microLabModule.setEnabled(true);
    expect(microLabModule.getSnapshot()).toBe(true);
  });
});
