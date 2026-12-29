import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import {
  TestEvent,
  findElement,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";

import { startScreenStore } from "../model/startScreenState";

import {
  LearnSection,
  docsDeepLinkHref,
} from "./LearnSection";
import { filterKeyGroups, tokenizeShortcutKeys } from "./LearnSection.shortcuts";
import { LESSONS, resolveLessonStep } from "./LearnSection.lessons";
import { STUDY_TEMPLATES, SUPPORTED_TEMPLATE_SOLVERS } from "../model/templates";
import { KEY_GROUPS, LEARN_RESOURCES } from "./LearnSection.model";

afterEach(() => {
  startScreenStore.resetForTests();
});

describe("LearnSection", () => {
  it("lists Documentation (F1) and MicroLab navigation in the keyboard map", () => {
    const startKeys = KEY_GROUPS.find(
      (group) => group.title === "Anywhere on the start screen",
    );
    expect(startKeys?.rows).toContainEqual({
      action: "Documentation",
      keys: "F1",
    });
    expect(startKeys?.rows).toContainEqual({
      action: "MicroLab compute hub",
      keys: "Ctrl 6",
    });

    const microLabGroup = KEY_GROUPS.find(
      (group) => group.id === "microlab-remote",
    );
    expect(microLabGroup?.rows).toContainEqual({
      action: "Navigate directly to MicroLab hub",
      keys: "/home/microlab",
    });
  });

  it("renders progressive links, domain badges, four lessons and the shortcuts action", () => {
    const html = renderToStaticMarkup(createElement(LearnSection));
    expect(html).toContain("Resources");
    for (const resource of LEARN_RESOURCES) {
      expect(html).toContain(resource.title.replaceAll("&", "&amp;"));
      expect(html).toContain(`data-domain="${resource.domain}"`);
      if (resource.page) {
        expect(html).toContain(`href="${docsDeepLinkHref(resource.page)}"`);
      }
    }
    expect(
      LEARN_RESOURCES.filter((resource) => Boolean(resource.page)).map(
        (resource) => resource.page,
      ),
    ).toEqual([
      "index.html",
      "getting-started/index.html",
      "python-api/index.html",
      "validation/mumag-standard-problems.html",
      "changelog/index.html",
    ]);

    expect(html).toContain("Shortcuts");
    expect(LESSONS).toHaveLength(4);
    for (const lesson of LESSONS) {
      expect(html).toContain(lesson.title);
      expect(STUDY_TEMPLATES.some((study) => study.id === lesson.studyId)).toBe(true);
      for (const step of lesson.steps) {
        expect(step.choices).toContain(step.correct);
        for (const solver of SUPPORTED_TEMPLATE_SOLVERS) {
          const resolved = resolveLessonStep(step, solver);
          expect(resolved.choices).toContain(resolved.correct);
        }
      }
      expect(lesson.solverNotes.FDM.length).toBeGreaterThan(0);
      expect(lesson.solverNotes.FEM.length).toBeGreaterThan(0);
    }
  });

  it("filters keyboard groups by action, keycap, or group title and tokenizes key clusters", () => {
    const microLabFiltered = filterKeyGroups(KEY_GROUPS, "microlab");
    expect(microLabFiltered.length).toBeGreaterThanOrEqual(2);
    expect(
      microLabFiltered.some((group) =>
        group.rows.some((row) => row.action === "MicroLab compute hub"),
      ),
    ).toBe(true);

    expect(filterKeyGroups(KEY_GROUPS, "f1")).toEqual([
      {
        id: "global-start",
        title: "Anywhere on the start screen",
        rows: [{ action: "Documentation", keys: "F1" }],
      },
    ]);
    expect(filterKeyGroups(KEY_GROUPS, "nonexistent-shortcut-xyz")).toEqual([]);

    expect(tokenizeShortcutKeys("Ctrl ⇧ P")).toEqual([
      { kind: "kbd", text: "Ctrl" },
      { kind: "kbd", text: "⇧" },
      { kind: "kbd", text: "P" },
    ]);
    expect(tokenizeShortcutKeys("↑ ↓ (grid: ← → too)")).toContainEqual({
      kind: "note",
      text: "(grid:",
    });
  });

  it("intercepts unmodified left-clicks on doc cards while preserving modified new-tab clicks", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.assign(window, { location: new URL("http://localhost:3241/home/learn") });
    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host as unknown as HTMLElement);
    try {
      await act(async () => {
        root.render(createElement(LearnSection));
      });

      const pythonCard = findElement(
        host,
        (el) =>
          el.tagName === "A" &&
          el.getAttribute("href") === "/home/docs?page=python-api/index.html",
        "Python API resource card",
      );

      const ctrlClick = Object.assign(new TestEvent("click", { bubbles: true }), {
        button: 0,
        ctrlKey: true,
      });
      await act(async () => {
        pythonCard.dispatchEvent(ctrlClick);
      });
      expect(ctrlClick.defaultPrevented).toBe(false);
      expect(startScreenStore.getSnapshot().docsRequest).toBeNull();

      const plainClick = Object.assign(new TestEvent("click", { bubbles: true }), {
        button: 0,
      });
      await act(async () => {
        pythonCard.dispatchEvent(plainClick);
      });
      expect(plainClick.defaultPrevented).toBe(true);
      expect(startScreenStore.getSnapshot().docsRequest).toEqual({
        seq: 1,
        page: "python-api/index.html",
      });
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("lets every lesson switch between FDM and FEM and passes the selected solver to Templates", async () => {
    const dom = installSimulationPreparationTestDom();
    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host as unknown as HTMLElement);
    try {
      await act(async () => {
        root.render(createElement(LearnSection));
      });

      const startButton = findElement(
        host,
        (el) => el.getAttribute("id") === "fm-library-lesson-first-study",
        "First study lesson trigger",
      );
      await act(async () => {
        startButton.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      expect(host.textContent).toContain("FDM mode:");
      expect(host.textContent).toContain("umag-sp4.py");

      const femButton = findElement(
        host,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("data-value") === "FEM" &&
          el.parentElement?.getAttribute("aria-label") === "Lesson discretization",
        "Lesson FEM switcher",
      );
      await act(async () => {
        femButton.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      expect(host.textContent).toContain("FEM mode:");
      expect(host.textContent).toContain("umag-sp4-fem.py");
      expect(host.textContent).toContain("tetrahedral mesh");

      const templateButton = findElement(
        host,
        (el) => el.tagName === "BUTTON" && el.textContent?.includes("Study template"),
        "Study template button",
      );
      await act(async () => {
        templateButton.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      expect(startScreenStore.getSnapshot().section).toBe("templates");
      expect(startScreenStore.getSnapshot().selectedTemplateId).toBe("umag-sp4");
      expect(startScreenStore.getSnapshot().selectedTemplateSolver).toBe("FEM");
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });
});
