// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ThemeProvider } from "@/design/theme/ThemeProvider";
import { homeView } from "@/kernel/layout/homeView";
import { startScreenStore } from "../model/startScreenState";
import { DocsSection } from "./DocsSection";
import { LearnSection } from "./LearnSection";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  startScreenStore.resetForTests();
  vi.restoreAllMocks();
});

function action(label: string) {
  const button = [...document.querySelectorAll("button")].find(
    (element) => element.getAttribute("aria-label") === label || element.textContent === label,
  );
  expect(button, label).toBeDefined();
  return button!;
}

async function click(label: string) {
  await act(async () => action(label).click());
}

describe("Home study guides", () => {
  it("requires a correct answer, resumes after remount and confirms reset", async () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<LearnSection />));
      await click("Shortcuts");
      const map = document.querySelector('[role="dialog"]')!;
      expect(map.querySelector('[aria-label="Filter shortcuts or actions"]')).not.toBeNull();
      expect(map.querySelector("details kbd")).not.toBeNull();
      expect(map.textContent).toContain("MicroLab compute hub");
      await click("Close");
      await click("Start lesson");
      expect(action("Next step").disabled).toBe(true);
      const quizGroup = host.querySelector('[role="group"]')!;
      const quizChoice = (label: string) => {
        const button = [...quizGroup.querySelectorAll("button")].find(
          (element) => element.textContent === label,
        );
        expect(button, `quiz choice ${label}`).toBeDefined();
        return button!;
      };
      await act(async () => quizChoice("FEM").click());
      expect(host.textContent).toContain("Try again");
      expect(action("Next step").disabled).toBe(true);
      await act(async () => quizChoice("FDM").click());
      await click("Next step");
      expect(host.textContent).toContain("Step 2 of 3");
      await act(async () => root.render(null));
      await act(async () => root.render(<LearnSection />));
      await click("Continue lesson");
      expect(host.textContent).toContain("Step 2 of 3");
      await click("All lessons");
      await click("Reset progress");
      await click("Cancel");
      expect(action("Continue lesson")).toBeDefined();
      await click("Reset progress");
      const confirm = document.querySelector<HTMLButtonElement>('[role="alertdialog"] .fm-button--danger')!;
      await act(async () => confirm.click());
      expect(action("Start lesson")).toBeDefined();
    } finally {
      await act(async () => root.unmount());
      host.remove();
    }
  });

  it("keeps the built-in guide and Sphinx search routes distinct when navigating back", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue({ ok: true } as Response);
    startScreenStore.requestDocs("index.html");
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<ThemeProvider><DocsSection /></ThemeProvider>));
      await click("Python API");
      const guide = homeView.getDocPage();
      expect(guide).toContain("python-api/index.html");
      await click("Full reference");
      expect(host.querySelector("iframe")?.getAttribute("src")).toBe("/docs/python-api/index.html");
      await act(async () => root.render(null));
      homeView.setSection("learn");
      homeView.setSection("docs");
      homeView.setDocPage(guide);
      await act(async () => root.render(<ThemeProvider><DocsSection /></ThemeProvider>));
      expect(host.querySelector("iframe")).toBeNull();
      expect(host.textContent).toContain("Python study API");

      const search = host.querySelector<HTMLInputElement>('input[type="search"]')!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(search, "spin wave");
        search.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await click("Search");
      expect(host.querySelector("iframe")?.getAttribute("src")).toBe("/docs/search.html?q=spin%20wave");
      await click("Clear documentation search");
      expect(host.textContent).toContain("Your first study");
      expect(homeView.getDocPage()).toBeNull();
      await act(async () => homeView.setDocPage(guide));
      expect(host.textContent).toContain("Python study API");
    } finally {
      await act(async () => root.unmount());
      host.remove();
    }
  });

  it("keeps local guides, bookmarks, chapters and template actions usable without Sphinx", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue({ ok: false, status: 404 } as Response);
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<ThemeProvider><DocsSection /></ThemeProvider>));
      expect(host.textContent).toContain("Your first study");
      await click("Python API");
      expect(host.textContent).toContain("Python study API");
      expect(host.textContent).toContain('study.engine("fem")');
      await click("Bookmark page");
      await click("Saved pages");
      const nav = host.querySelector('nav[aria-label="Documentation contents"]')!;
      expect(nav.textContent).toContain("Python API");
      expect(nav.textContent).not.toContain("Vortex gyration");
      await click("Inspect template");
      expect(startScreenStore.getSnapshot()).toMatchObject({
        section: "templates",
        selectedTemplateId: "vortex-gyration",
      });
      expect(host.querySelector("iframe")).toBeNull();
    } finally {
      await act(async () => root.unmount());
      host.remove();
    }
  });
});
