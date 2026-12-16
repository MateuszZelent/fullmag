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
  filterKeyGroups,
  tokenizeShortcutKeys,
} from "./LearnSection";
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

  it("renders progressive /home/docs?page= links, domain badges, search filter, and collapsible key groups", () => {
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

    expect(html).toContain("<search");
    expect(html).toContain('aria-label="Filter shortcuts or actions"');
    expect(html).toContain("<details");
    expect(html).toContain('class="fm-start-kbd"');
    expect(html).toContain("MicroLab compute hub");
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
});
