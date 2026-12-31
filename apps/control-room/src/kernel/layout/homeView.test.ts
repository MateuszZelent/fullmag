import { afterEach, describe, expect, it, vi } from "vitest";

import { HOME_PAGES, normalizeHomePage } from "./homePages";
import { HOME_SECTIONS, homeView, isHomeSection } from "./homeView";

afterEach(() => {
  homeView.resetForTests();
});

describe("homeView", () => {
  it("preserves restored analysis only for the matching session transition", () => {
    homeView.restoreAnalysis("loaded");
    homeView.closeForActiveSession();
    homeView.closeForActiveSession("loaded");
    expect(homeView.isOpen()).toBe(true);
    expect(homeView.getSection()).toBe("analyze");
    homeView.closeForActiveSession("other");
    expect(homeView.isOpen()).toBe(false);
    homeView.restoreAnalysis("loaded");
    homeView.close();
    homeView.closeForActiveSession("loaded");
    expect(homeView.isOpen()).toBe(false);
  });

  it("stays open when a session is closed from Home until a new one appears", () => {
    homeView.open("home");
    homeView.keepOpenAfterSessionClose(["other"]);
    homeView.closeForActiveSession();
    homeView.closeForActiveSession("other");
    expect(homeView.isOpen()).toBe(true);
    homeView.closeForActiveSession("new");
    expect(homeView.isOpen()).toBe(false);

    homeView.open("home");
    homeView.closeForActiveSession("other");
    expect(homeView.isOpen()).toBe(false);
  });

  it("recognizes every canonical /home section", () => {
    for (const section of HOME_SECTIONS) {
      expect(isHomeSection(section)).toBe(true);
    }
    expect(isHomeSection("overview")).toBe(false);
    expect(isHomeSection("unknown")).toBe(false);
  });

  it("only accepts pages registered for that section and keeps explicit defaults", () => {
    for (const section of ["settings", "about"] as const) {
      for (const page of HOME_PAGES[section]) {
        expect(normalizeHomePage(section, page)).toBe(page);
      }
    }
    expect(normalizeHomePage("settings", "  CoMpuTE  ")).toBe("compute");
    expect(normalizeHomePage("about", "appearance")).toBeNull();
    expect(normalizeHomePage("settings", "overview")).toBeNull();
    expect(normalizeHomePage("settings", "../compute")).toBeNull();
    expect(normalizeHomePage("settings", " ")).toBeNull();
    expect(normalizeHomePage("about")).toBeNull();
    expect(normalizeHomePage("docs", "license")).toBeNull();
    expect(normalizeHomePage(undefined, "appearance")).toBeNull();
  });

  it("changes section and page together and resets even shared page names on section changes", () => {
    const listener = vi.fn();
    homeView.subscribe(listener);
    homeView.setSection("settings", "license");
    expect(listener).toHaveBeenCalledOnce();
    const selected = homeView.getSnapshot();
    expect(selected).toMatchObject({ section: "settings", page: "license" });
    homeView.setSection("settings");
    homeView.setPage("license");
    expect(homeView.getSnapshot()).toBe(selected);
    expect(listener).toHaveBeenCalledOnce();

    homeView.open("about");
    expect(homeView.getSnapshot().page).toBeNull();
    homeView.setPage("overview");
    expect(homeView.getSnapshot().page).toBe("overview");
    homeView.setPage(null);
    expect(homeView.getSnapshot().page).toBeNull();
    homeView.setPage("citation");
    homeView.close();
    homeView.open();
    expect(homeView.getSnapshot().page).toBe("citation");
    homeView.setPage("compute");
    expect(homeView.getSnapshot().page).toBeNull();
  });

  it("keeps settings and about pages separate from bundled documentation", () => {
    homeView.setSection("settings", "compute");
    homeView.openDocs("tutorials/compute.html");
    homeView.setPage("compute");
    expect(homeView.getSnapshot()).toMatchObject({ page: null, docPage: "tutorials/compute.html" });
    homeView.setSection("about", "citation");
    expect(homeView.getSnapshot()).toMatchObject({ page: "citation", docPage: null });
    expect(homeView.getServerSnapshot().page).toBeNull();
  });

  it("tracks section and docPage independently of open/close transitions", () => {
    const listener = vi.fn();
    homeView.subscribe(listener);

    homeView.open("templates");
    expect(homeView.getSnapshot()).toEqual({
      open: true,
      section: "templates",
      page: null,
      docPage: null,
    });

    homeView.close();
    expect(homeView.isOpen()).toBe(false);
    expect(homeView.getSection()).toBe("templates");

    homeView.openDocs("python-api/index.html");
    expect(homeView.getSnapshot()).toEqual({
      open: true,
      section: "docs",
      page: null,
      docPage: "python-api/index.html",
    });

    // Leaving docs clears the docs-specific page query state.
    homeView.setSection("microlab");
    expect(homeView.getSnapshot()).toEqual({
      open: true,
      section: "microlab",
      page: null,
      docPage: null,
    });
    expect(listener).toHaveBeenCalled();
  });

  it("normalizes index.html and blank docPage values to null", () => {
    homeView.setSection("docs");
    homeView.setDocPage("index.html");
    expect(homeView.getDocPage()).toBeNull();

    homeView.setDocPage("  tutorials/quickstart.html  ");
    expect(homeView.getDocPage()).toBe("tutorials/quickstart.html");

    homeView.setDocPage("   ");
    expect(homeView.getDocPage()).toBeNull();
  });
});
