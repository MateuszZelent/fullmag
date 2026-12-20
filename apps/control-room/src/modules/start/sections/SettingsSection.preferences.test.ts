// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  homeAppearance,
  parseHomeAppearance,
} from "./SettingsSection.preferences";

const DISPLAY = "fullmag.home.appearance.v1";
const AUTHOR = "fullmag.home.author.v1";

afterEach(() => {
  homeAppearance.resetForTests();
  vi.restoreAllMocks();
  localStorage.clear();
});

describe("Home appearance and local author", () => {
  it("uses safe defaults for obsolete, malformed or unknown preferences", () => {
    const defaults = homeAppearance.getServerSnapshot();
    expect(parseHomeAppearance(null)).toEqual(defaults);
    expect(parseHomeAppearance({
      author: { name: 7, email: [], orcid: {}, affiliation: null },
      density: "dense", homeLayout: "debug", motion: 0, motionMode: "turbo", glass: "off",
    })).toEqual(defaults);
    expect(defaults.homeLayout).toBe("studio");
    expect(defaults.motionMode).toBe("system");
  });

  it("supports system, always, and off motion modes with backward-compatible boolean sync", () => {
    expect(parseHomeAppearance({ motion: false })).toMatchObject({ motion: false, motionMode: "off" });
    expect(parseHomeAppearance({ motion: true })).toMatchObject({ motion: true, motionMode: "system" });
    expect(parseHomeAppearance({ motionMode: "always" })).toMatchObject({ motion: true, motionMode: "always" });
    expect(parseHomeAppearance({ motionMode: "off", motion: true })).toMatchObject({ motion: false, motionMode: "off" });

    homeAppearance.update({ motionMode: "always" });
    expect(homeAppearance.getSnapshot()).toMatchObject({ motion: true, motionMode: "always" });
    homeAppearance.update({ motion: false });
    expect(homeAppearance.getSnapshot()).toMatchObject({ motion: false, motionMode: "off" });
    homeAppearance.update({ motion: true });
    expect(homeAppearance.getSnapshot()).toMatchObject({ motion: true, motionMode: "system" });
  });

  it("retains only the four author fields and display preferences across reloads", () => {
    const author = { name: "A. Scientist", email: "", affiliation: "Lab", orcid: "" };
    const onChange = vi.fn();
    const unsubscribe = homeAppearance.subscribe(onChange);
    expect(homeAppearance.update({ author, density: "compact", motion: false })).toBe(true);
    expect(onChange).toHaveBeenCalledOnce();
    unsubscribe();
    homeAppearance.resetForTests();
    expect(homeAppearance.getSnapshot()).toMatchObject({ author, density: "compact", motion: false, motionMode: "off" });
    expect(parseHomeAppearance({ author: { ...author, secret: "ignore" } }).author).toEqual(author);
    expect(homeAppearance.getServerSnapshot().author.name).toBe("");
  });

  it("never revives a profile cleared in another tab, even before the storage event arrives", () => {
    const author = { name: "A. Scientist", email: "private@example.org", affiliation: "Lab", orcid: "" };
    homeAppearance.update({ author, homeLayout: "focus" });
    expect(localStorage.getItem(AUTHOR)).toContain(author.email);
    expect(localStorage.getItem(DISPLAY)).not.toContain(author.email);
    // The other tab removes the author and changes layout while this tab still has its old snapshot.
    localStorage.removeItem(AUTHOR);
    localStorage.setItem(DISPLAY, JSON.stringify({ homeLayout: "gallery", motion: false }));
    expect(homeAppearance.getSnapshot().author).toEqual(author);
    homeAppearance.update({ density: "compact" });
    expect(localStorage.getItem(AUTHOR)).toBeNull();
    expect(JSON.parse(localStorage.getItem(DISPLAY)!)).toEqual({
      density: "compact", homeLayout: "gallery", motion: false, motionMode: "off", glass: true,
    });
    expect(homeAppearance.getSnapshot().author.name).toBe("");
  });

  it("compares the profile at save time and only rejects conflicting author changes", () => {
    const original = { name: "A. Scientist", email: "private@example.org", affiliation: "Lab", orcid: "" };
    const edited = { ...original, name: "Local edit" };
    homeAppearance.update({ author: original });
    localStorage.setItem(DISPLAY, JSON.stringify({ motion: false }));
    expect(homeAppearance.saveAuthor(edited, original)).toBe("saved");
    expect(homeAppearance.getSnapshot().motion).toBe(false);
    const changed = { ...edited, orcid: "0000-0001-2345-6789" };
    localStorage.setItem(AUTHOR, JSON.stringify(changed));
    expect(homeAppearance.saveAuthor(original, edited)).toBe("conflict");
    expect(JSON.parse(localStorage.getItem(AUTHOR)!)).toEqual(changed);
    expect(homeAppearance.getSnapshot().author).toEqual(changed);
    expect(homeAppearance.saveAuthor(homeAppearance.getServerSnapshot().author, edited)).toBe("conflict");
    expect(JSON.parse(localStorage.getItem(AUTHOR)!)).toEqual(changed);
  });

  it("tracks other tabs while mounted and rereads the record when subscribing again", () => {
    const notify = vi.fn();
    const stop = homeAppearance.subscribe(notify);
    localStorage.setItem(AUTHOR, JSON.stringify({ name: "New name" }));
    window.dispatchEvent(new StorageEvent("storage", { key: AUTHOR, storageArea: localStorage }));
    expect(homeAppearance.getSnapshot().author.name).toBe("New name");
    expect(notify).toHaveBeenCalledOnce();
    window.dispatchEvent(new StorageEvent("storage", { key: DISPLAY, storageArea: sessionStorage }));
    expect(notify).toHaveBeenCalledOnce();
    stop();
    localStorage.removeItem(AUTHOR);
    localStorage.setItem(DISPLAY, JSON.stringify({ motion: false }));
    window.dispatchEvent(new StorageEvent("storage", { key: DISPLAY, storageArea: localStorage }));
    expect(notify).toHaveBeenCalledOnce();
    const stopAgain = homeAppearance.subscribe(notify);
    expect(homeAppearance.getSnapshot()).toMatchObject({ author: { name: "" }, motion: false, motionMode: "off" });
    localStorage.clear();
    window.dispatchEvent(new StorageEvent("storage", { key: null, storageArea: localStorage }));
    expect(homeAppearance.getSnapshot()).toEqual(homeAppearance.getServerSnapshot());
    expect(notify).toHaveBeenCalledTimes(2);
    stopAgain();
  });

  it("detects removal before the storage event even after a temporary save", () => {
    const original = { name: "A. Scientist", email: "private@example.org", affiliation: "Lab", orcid: "" };
    const edited = { ...original, name: "Local edit" };
    homeAppearance.update({ author: original });
    vi.spyOn(window.Storage.prototype, "setItem").mockImplementationOnce(() => { throw new Error("quota exceeded"); });
    expect(homeAppearance.saveAuthor(edited, original)).toBe("temporary");
    expect(homeAppearance.getSnapshot().author).toEqual(edited);
    localStorage.removeItem(AUTHOR);
    expect(homeAppearance.saveAuthor(edited, edited)).toBe("conflict");
    expect(localStorage.getItem(AUTHOR)).toBeNull();
    expect(homeAppearance.getSnapshot().author.email).toBe("");
  });

  it("reports a partial write when only the profile was saved", () => {
    const setItem = window.Storage.prototype.setItem;
    vi.spyOn(window.Storage.prototype, "setItem").mockImplementation(function (this: Storage, key, value) {
      if (key === DISPLAY) throw new Error("quota exceeded");
      setItem.call(this, key, value);
    });
    const author = { name: "A. Scientist", email: "", affiliation: "Lab", orcid: "" };
    expect(homeAppearance.update({ author, density: "compact" })).toBe(false);
    expect(homeAppearance.getSnapshot()).toMatchObject({ author, density: "compact" });
    expect(localStorage.getItem(AUTHOR)).toContain(author.name);
    expect(localStorage.getItem(DISPLAY)).toBeNull();
  });

  it("keeps local changes in memory and reports blocked persistence", () => {
    vi.spyOn(window.Storage.prototype, "setItem").mockImplementation(() => { throw new Error("blocked"); });
    expect(homeAppearance.update({ glass: false, homeLayout: "focus" })).toBe(false);
    const stop = homeAppearance.subscribe(vi.fn());
    expect(homeAppearance.update({ motion: false })).toBe(false);
    stop();
    expect(homeAppearance.getSnapshot()).toMatchObject({ glass: false, homeLayout: "focus", motion: false, motionMode: "off" });
  });
});
