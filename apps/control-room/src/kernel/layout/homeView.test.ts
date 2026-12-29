import { afterEach, describe, expect, it, vi } from "vitest";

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

  it("tracks section and docPage independently of open/close transitions", () => {
    const listener = vi.fn();
    homeView.subscribe(listener);

    homeView.open("templates");
    expect(homeView.getSnapshot()).toEqual({
      open: true,
      section: "templates",
      docPage: null,
    });

    homeView.close();
    expect(homeView.isOpen()).toBe(false);
    expect(homeView.getSection()).toBe("templates");

    homeView.openDocs("python-api/index.html");
    expect(homeView.getSnapshot()).toEqual({
      open: true,
      section: "docs",
      docPage: "python-api/index.html",
    });

    // Leaving docs clears the docs-specific page query state.
    homeView.setSection("microlab");
    expect(homeView.getSnapshot()).toEqual({
      open: true,
      section: "microlab",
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
