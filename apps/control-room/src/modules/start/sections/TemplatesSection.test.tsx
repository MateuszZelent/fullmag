// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { startScreenStore } from "../model/startScreenState";
import { STUDY_TEMPLATES, templateScript } from "../model/templates";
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

  beforeEach(() => {
    startScreenStore.resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    startScreenStore.resetForTests();
    vi.restoreAllMocks();
  });

  function button(label: string) {
    const found = [...container.querySelectorAll("button")].find(
      (el) => el.getAttribute("aria-label") === label || el.textContent === label,
    );
    expect(found, label).toBeDefined();
    return found!;
  }

  it("switches all templates between FDM and FEM, filters by material and favorites, and restores the gallery", async () => {
    await act(async () => root.render(<TemplatesSection compute={null} />));
    expect(container.querySelectorAll("article")).toHaveLength(8);

    const toolbar = container.querySelector('[aria-label="Template discretization method"]')!;
    const femMode = [...toolbar.querySelectorAll("button")].find((el) => el.textContent === "FEM")!;
    await act(async () => femMode.click());
    // Every study supports FEM, so switching to FEM keeps all 8 templates visible in FEM mode.
    expect(container.querySelectorAll("article")).toHaveLength(8);
    expect([...container.querySelectorAll('[data-slot="solver-badge"]')].every((el) => el.textContent === "FEM")).toBe(true);

    const input = container.querySelector<HTMLInputElement>('input[type="search"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "Py disc");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(container.querySelectorAll("article")).toHaveLength(1);
    await act(async () => button("Clear filter").click());
    expect(input.value).toBe("");
    expect(document.activeElement).toBe(input);
    await act(async () => button("Favorite Vortex gyration").click());
    await act(async () => button("Favorites").click());
    expect(container.querySelectorAll("article")).toHaveLength(1);
    await act(async () => button("Vortex gyration").click());
    expect(startScreenStore.getSnapshot().selectedTemplateId).toBe("vortex-gyration");
    expect(startScreenStore.getSnapshot().selectedTemplateSolver).toBe("FEM");
    await act(async () => button("View full script").click());
    const selected = STUDY_TEMPLATES.find((study) => study.id === "vortex-gyration")!;
    expect(container.querySelector('[aria-label="Full Python script"] code')?.textContent)
      .toBe(templateScript(selected, "FEM"));
    // Switch Vortex gyration to FDM directly inside StudyDetails.
    const detailSolver = container.querySelector('[aria-label="Study discretization"]')!;
    const detailFdm = [...detailSolver.querySelectorAll("button")].find((el) => el.textContent === "FDM")!;
    await act(async () => detailFdm.click());
    expect(container.querySelector('[aria-label="Full Python script"] code')?.textContent)
      .toBe(templateScript(selected, "FDM"));

    await act(async () => button("All templates").click());
    expect(button("Favorites").getAttribute("aria-pressed")).toBe("true");
    expect(document.activeElement).toBe(button("Vortex gyration"));
    await act(async () => button("Remove Vortex gyration from favorites").click());
    expect(container.textContent).toContain("No matching favorites");
    await act(async () => button("Show all templates").click());
    expect(container.querySelectorAll("article")).toHaveLength(8);
  });

  it("opens the guide for the selected study even when two benchmarks share one reference page", async () => {
    await act(async () => root.render(<TemplatesSection compute={null} />));
    await act(async () => button("µMAG Standard Problem #4").click());
    await act(async () => button("Read documentation").click());
    expect(startScreenStore.getSnapshot().docsRequest?.page)
      .toBe("validation/mumag-standard-problems.html?guide=umag-sp4");
  });

  it("moves by keyboard without executing a script and opens the full template configuration dialog", async () => {
    const create = vi.fn();
    await act(async () => root.render(<TemplatesSection compute={null} projectCreator={create} />));
    const first = button("Vortex gyration");
    first.focus();
    await act(async () => {
      first.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
    });
    expect(document.activeElement).toBe(button("Broadband FMR"));
    expect(startScreenStore.getSnapshot().selectedTemplateId).toBeNull();
    await act(async () => button("Broadband FMR").click());
    expect(container.textContent).toContain("Study setup");
    await act(async () => button("Use template").click());
    expect(document.body.textContent).toContain("Configure Broadband FMR");
    expect(document.body.textContent).toContain("Results directory");
    expect(document.body.textContent).toContain("Project folder");
    expect(document.body.textContent).toContain("Temporary directory");
    expect(document.body.textContent).toContain("broadband-fmr.py");
    expect(create).not.toHaveBeenCalled();
  });
});
