// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { startScreenStore } from "../model/startScreenState";
import { STUDY_TEMPLATES } from "../model/templates";
import { TemplateArtwork } from "./TemplateArtwork";
import { TemplatesSection } from "./TemplatesSection";

describe("TemplateArtwork", () => {
  it("renders a distinct vector SVG schematic for every shipped template without broken-image icons", () => {
    const seenMarkups = new Set<string>();
    for (const template of STUDY_TEMPLATES) {
      const html = renderToStaticMarkup(
        <TemplateArtwork solver={template.solver} templateId={template.id} />,
      );
      expect(html).toContain("<svg");
      expect(html).toContain(`data-template-artwork="${template.id}"`);
      expect(html).toContain(`data-solver="${template.solver}"`);
      expect(html).not.toContain("fm-start-thumb__placeholder");
      expect(html).not.toMatch(/#[0-9a-f]{3,8}\b/i);
      seenMarkups.add(html.replace(/data-template-artwork="[^"]+"|data-solver="[^"]+"/g, ""));
    }
    expect(seenMarkups.size).toBe(STUDY_TEMPLATES.length);
  });
});

describe("TemplatesSection", () => {
  let container: HTMLDivElement;
  let root: Root;
  const originalMatchMedia = window.matchMedia;

  beforeEach(() => {
    startScreenStore.resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    window.matchMedia = originalMatchMedia;
    startScreenStore.resetForTests();
    vi.restoreAllMocks();
  });

  function mockViewport(compact: boolean) {
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: query.includes("1180px") ? compact : false,
      media: query,
      onchange: null,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));
  }

  it("auto-selects the first visible template on desktop and supports search + solver filtering + clear", async () => {
    mockViewport(false);
    await act(async () => {
      root.render(<TemplatesSection compute={null} />);
    });

    expect(container.textContent).toContain("Canonical Python Studies");
    expect(container.querySelector("search")).not.toBeNull();
    expect(startScreenStore.getSnapshot().selectedTemplateId).toBe(STUDY_TEMPLATES[0]!.id);

    // Filter to FEM studies
    const femRadio = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="radio"]')).find(
      (btn) => btn.textContent === "FEM",
    );
    expect(femRadio).toBeDefined();
    await act(async () => {
      femRadio!.click();
    });

    const femTemplates = STUDY_TEMPLATES.filter((t) => t.solver === "FEM");
    expect(container.querySelectorAll('[role="option"]')).toHaveLength(femTemplates.length);
    expect(startScreenStore.getSnapshot().selectedTemplateId).toBe(femTemplates[0]!.id);

    // Filter by query and clear via Clear filter button
    const input = container.querySelector<HTMLInputElement>('input[type="search"]')!;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "vortex");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(container.querySelectorAll('[role="option"]')).toHaveLength(1);
    expect(container.textContent).toContain("Vortex gyration");

    const clearBtn = container.querySelector<HTMLButtonElement>('[aria-label="Clear filter"]');
    expect(clearBtn).not.toBeNull();
    await act(async () => {
      clearBtn!.click();
    });
    expect(input.value).toBe("");
    expect(document.activeElement).toBe(input);
  });

  it("opens the compact details Sheet trigger on click or Enter/Space on <= 1180px viewports", async () => {
    mockViewport(true);
    const detailsTrigger = document.createElement("button");
    detailsTrigger.setAttribute("data-start-details-trigger", "");
    const onDetailsClick = vi.fn();
    detailsTrigger.addEventListener("click", onDetailsClick);
    document.body.appendChild(detailsTrigger);

    try {
      await act(async () => {
        root.render(<TemplatesSection compute={null} />);
      });

      const options = container.querySelectorAll<HTMLElement>('[role="option"]');
      expect(options.length).toBe(STUDY_TEMPLATES.length);

      await act(async () => {
        options[1]!.click();
      });
      expect(startScreenStore.getSnapshot().selectedTemplateId).toBe(STUDY_TEMPLATES[1]!.id);
      expect(onDetailsClick).toHaveBeenCalledTimes(1);

      await act(async () => {
        options[2]!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      });
      expect(startScreenStore.getSnapshot().selectedTemplateId).toBe(STUDY_TEMPLATES[2]!.id);
      expect(onDetailsClick).toHaveBeenCalledTimes(2);

      await act(async () => {
        options[2]!.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
      });
      expect(startScreenStore.getSnapshot().selectedTemplateId).toBe(
        STUDY_TEMPLATES[STUDY_TEMPLATES.length - 1]!.id,
      );
    } finally {
      detailsTrigger.remove();
    }
  });
});
