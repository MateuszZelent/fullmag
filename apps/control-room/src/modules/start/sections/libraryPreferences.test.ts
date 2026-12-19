// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";

import { toast } from "@/shared/ui/toastStore";
import { libraryPreferences } from "./libraryPreferences";

const key = "fullmag.start-screen.library.v1";

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.removeItem(key);
});

describe("Home library preferences", () => {
  it("refreshes saved changes while subscribed and after a gap between visits", () => {
    const changed = vi.fn();
    const leave = libraryPreferences.subscribe(changed);
    try {
      libraryPreferences.toggle("favorites", "vortex-gyration");
      expect(localStorage.getItem(key)).toContain("vortex-gyration");
      localStorage.setItem(key, JSON.stringify({
        bookmarks: ["python", null, "python", "invalid value"], readingSize: 5,
        progress: { vortex: 2, compare: -2, python: "3" },
      }));
      window.dispatchEvent(new StorageEvent("storage", { key }));
      expect(changed).toHaveBeenCalledTimes(2);
      expect(libraryPreferences.get()).toEqual({
        favorites: [], bookmarks: ["python"], readingSize: 0, progress: { vortex: 2 },
      });
    } finally {
      leave();
    }

    localStorage.removeItem(key);
    const leaveAgain = libraryPreferences.subscribe(changed);
    try {
      expect(libraryPreferences.get().bookmarks).toEqual([]);
      expect(libraryPreferences.get().progress).toEqual({});
    } finally {
      leaveAgain();
    }
  });

  it("warns once and keeps progress in memory if persistence is blocked", () => {
    const warning = vi.spyOn(toast, "warning").mockReturnValue("storage");
    const save = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("Storage unavailable", "QuotaExceededError");
    });
    const leave = libraryPreferences.subscribe(vi.fn());
    try {
      libraryPreferences.update({ progress: { vortex: 1 } });
      libraryPreferences.update({ progress: { vortex: 2 } });
      expect(warning).toHaveBeenCalledOnce();
    } finally {
      leave();
    }
    expect(libraryPreferences.get().progress).toEqual({ vortex: 2 });
    save.mockRestore();
    libraryPreferences.update({ progress: {} });
  });
});
