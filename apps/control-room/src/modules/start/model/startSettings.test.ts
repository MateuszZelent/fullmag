import { afterEach, describe, expect, it, vi } from "vitest";

import { parseStartSettings, startSettings } from "./startSettings";

afterEach(() => {
  vi.unstubAllGlobals();
  startSettings.resetForTests();
});

describe("parseStartSettings", () => {
  it("defaults to All, Last used and the list view", () => {
    expect(parseStartSettings(null)).toEqual({
      defaultView: "list",
      recentKind: "all",
      recentSort: "last_used",
    });
  });

  it("keeps valid remembered values", () => {
    expect(
      parseStartSettings({ defaultView: "grid", recentKind: "script", recentSort: "use_count" }),
    ).toEqual({ defaultView: "grid", recentKind: "script", recentSort: "use_count" });
  });

  it("replaces unknown values one by one, so an old settings file still loads", () => {
    expect(parseStartSettings({ defaultView: "grid" })).toEqual({
      defaultView: "grid",
      recentKind: "all",
      recentSort: "last_used",
    });
    expect(parseStartSettings({ recentKind: "everything", recentSort: "weight" })).toMatchObject({
      recentKind: "all",
      recentSort: "last_used",
    });
  });
});

describe("startSettings store", () => {
  function stubStorage(initial: string | null, failWrites = false) {
    const store = new Map<string, string>();
    if (initial) store.set("fullmag.start-screen.settings", initial);
    vi.stubGlobal("window", {
      localStorage: {
        getItem: (key: string) => store.get(key) ?? null,
        setItem: (key: string, value: string) => {
          if (failWrites) throw new Error("quota");
          store.set(key, value);
        },
      },
    });
    return store;
  }

  it("preserves a peer filter before its storage event arrives and follows clear", () => {
    const store = stubStorage(null);
    const target = new EventTarget();
    Object.assign(window, {
      addEventListener: target.addEventListener.bind(target),
      removeEventListener: target.removeEventListener.bind(target),
    });
    const onChange = vi.fn();
    const unsubscribe = startSettings.subscribe(onChange);
    expect(startSettings.getSnapshot().recentKind).toBe("all");
    store.set("fullmag.start-screen.settings.recentKind", "script");
    startSettings.update({ recentSort: "name" });
    expect(startSettings.getSnapshot()).toMatchObject({ recentKind: "script", recentSort: "name" });
    store.clear();
    target.dispatchEvent(Object.assign(new Event("storage"), { key: null }));
    expect(startSettings.getSnapshot().recentSort).toBe("last_used");
    expect(onChange).toHaveBeenCalledTimes(2);
    unsubscribe();
  });

  it("adopts storage changes and keeps legacy fields when only sort changes", () => {
    const store = stubStorage(JSON.stringify({ defaultView: "grid" }));
    const target = new EventTarget();
    Object.assign(window, {
      addEventListener: target.addEventListener.bind(target),
      removeEventListener: target.removeEventListener.bind(target),
    });
    const unsubscribe = startSettings.subscribe(vi.fn());
    const key = "fullmag.start-screen.settings.recentKind";
    store.set(key, "script");
    target.dispatchEvent(Object.assign(new Event("storage"), { key }));
    expect(startSettings.getSnapshot().recentKind).toBe("script");
    startSettings.update({ recentSort: "name" });
    unsubscribe();
    expect(startSettings.getSnapshot()).toEqual({ defaultView: "grid", recentKind: "script", recentSort: "name" });
  });

  it("remembers the kind and the sort in storage", () => {
    stubStorage(null);
    startSettings.update({ recentKind: "script", recentSort: "name" });
    expect(startSettings.getSnapshot()).toMatchObject({ recentKind: "script", recentSort: "name" });

    startSettings.resetForTests();
    expect(startSettings.getSnapshot()).toMatchObject({ recentKind: "script", recentSort: "name" });
  });

  it("still applies a change for the session when storage refuses writes", () => {
    stubStorage(null, true);
    startSettings.update({ recentKind: "project" });
    expect(startSettings.getSnapshot().recentKind).toBe("project");
  });

  it("starts from the defaults when storage holds garbage", () => {
    stubStorage("{not json");
    expect(startSettings.getSnapshot().recentKind).toBe("all");
  });
});
