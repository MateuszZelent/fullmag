// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { analyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";
import type { KernelApi } from "@/kernel/types";

import { LAUNCH_TILES } from "../home/LaunchTiles.model";
import { apiItem } from "../model/__fixtures__/workspaceApi";
import * as scriptRows from "../model/scriptRowModel";
import { RAIL_SECTIONS } from "../rail/StartRail.model";
import { AnalyzeSection } from "./AnalyzeSection";

describe("AnalyzeSection and Start entry points", () => {
  let container: HTMLDivElement | null = null;
  let root: Root | null = null;

  afterEach(async () => {
    if (root) {
      await act(async () => {
        root!.unmount();
      });
      root = null;
    }
    container?.remove();
    container = null;
    vi.restoreAllMocks();
  });

  it("exposes Analyze Studio as both a launch tile and a left-rail section", () => {
    expect(LAUNCH_TILES.find((tile) => tile.id === "analyze")).toMatchObject({
      commandId: "start.analyze",
      name: "Analyze Studio",
      tone: "analyze",
    });
    expect(RAIL_SECTIONS.find((entry) => entry.id === "analyze")).toMatchObject({
      commandId: "start.section.analyze",
      label: "Analyze Studio",
      shortcut: "Ctrl 4",
    });
  });

  it("renders the dedicated Analyze Studio section with single concise intro, DisabledReason, and recent datasets card", () => {
    const kernel = { savedRun: {} } as unknown as KernelApi;
    const recentResults = [
      apiItem({
        id: "res-1",
        kind: "result",
        name: "dispersion_yig.zarr",
        path: "/data/runs/dispersion_yig.zarr",
        sizeBytes: 128_000_000,
        meta: { status: "completed", source_name: "spin_wave" },
      }),
    ];
    const html = renderToStaticMarkup(
      createElement(AnalyzeSection, { kernel, recentResults }),
    );

    expect(html).toContain("Result preview");
    expect(html).toContain("Open in Analyze");
    expect(html).toContain("Analyze Studio");
    expect(html.match(/Empty session/g)).toHaveLength(1);
    expect(html).toContain('data-start-open-analyze-path="true"');
    expect(html).toContain('data-start-analyze-recent="true"');
    expect(html).toContain("dispersion_yig");
    expect(html).toContain(".zarr");
    expect(html).toContain('data-disabled-reason=""');
  });

  it("detects trajectory format badges live, clears path with focus return, and opens indexed result datasets", async () => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);

    const openSpy = vi
      .spyOn(analyzeSessionTabs, "openNew")
      .mockImplementation(() => ({ id: "tab-1" }) as ReturnType<typeof analyzeSessionTabs.openNew>);
    const kernel = {
      savedRun: undefined,
      layout: {
        setActiveViewportMainModule: vi.fn(),
        setFocusedSlot: vi.fn(),
      },
    } as unknown as KernelApi;
    const dataset = apiItem({
      id: "res-42",
      kind: "result",
      name: "sp4_switch.zarr",
      path: "/workspace/sp4_switch.zarr",
      sizeBytes: 64_000_000,
    });

    await act(async () => {
      root!.render(<AnalyzeSection kernel={kernel} recentResults={[dataset]} />);
    });

    const input = container.querySelector<HTMLInputElement>('input[placeholder*="m_t.zarr"]')!;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "/runs/mode_fields.zarr.zip");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });

    expect(container.querySelector('[data-detected-format="Zarr Zip"]')).not.toBeNull();

    const clearBtn = container.querySelector<HTMLButtonElement>('[aria-label="Clear path"]')!;
    await act(async () => {
      clearBtn.click();
    });
    expect(input.value).toBe("");
    expect(document.activeElement).toBe(input);

    const openDatasetBtn = container.querySelector<HTMLButtonElement>(
      '[data-action="open-indexed-result"]',
    )!;
    await act(async () => {
      openDatasetBtn.click();
    });
    expect(openSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        mode: "standalone-folder",
        title: "sp4_switch.zarr",
      }),
    );
  });
  it("keeps the path draft and rejects a trajectory in sweep mode without opening a tab", async () => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    const open = vi.spyOn(analyzeSessionTabs, "openNew");
    await act(async () => root!.render(<AnalyzeSection kernel={{} as KernelApi} recentResults={[]} />));
    const input = container.querySelector<HTMLInputElement>('input[name="path"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "/runs/ring.zarr/");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(container.querySelector('[data-detected-format="Zarr v3"]')).toBeTruthy();
    await act(async () => container!.querySelector<HTMLButtonElement>('[data-value="sweep"]')!.click());
    expect(input.value).toBe("/runs/ring.zarr/");
    await act(async () => container!.querySelector<HTMLFormElement>("form")!.requestSubmit());
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(document.activeElement).toBe(input);
    expect(container.textContent).toContain("parent folder");
    expect(open).not.toHaveBeenCalled();
    await act(async () => container!.querySelector<HTMLButtonElement>('[data-value="path"]')!.click());
    expect(input.getAttribute("aria-invalid")).not.toBe("true");
  });

  it("keeps missing results out of the preview and lets the user pick another indexed result", async () => {
    const results = [
      apiItem({ id: "absent", kind: "result", status: "missing" }),
      apiItem({ id: "a", kind: "result", name: "first.zarr" }),
      apiItem({ id: "b", kind: "result", name: "second.zarr" }),
    ];
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => root!.render(<AnalyzeSection kernel={{} as KernelApi} recentResults={results} />));
    expect(container.querySelector('[data-result-id="absent"]')).toBeNull();
    expect(container.querySelector('[data-result-id="a"][aria-pressed="true"]')).toBeTruthy();
    await act(async () => container!.querySelector<HTMLButtonElement>('[data-result-id="b"]')!.click());
    expect(container.querySelector('[data-action="open-indexed-result"]')?.getAttribute("aria-label")).toContain("second.zarr");
  });

  it("opens the selected workspace result with the chosen comparison pinned", async () => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    const open = vi.spyOn(analyzeSessionTabs, "openNew")
      .mockImplementation(() => ({ id: "comparison" }) as ReturnType<typeof analyzeSessionTabs.openNew>);
    const primary = apiItem({ id: "first", kind: "result", path: "/results/first", meta: { run_id: "run-1" } });
    const secondary = apiItem({ id: "second", kind: "result", path: "/results/second", meta: { run_id: "run-2" } });
    await act(async () => root!.render(<AnalyzeSection kernel={{} as KernelApi} recentResults={[primary, secondary]} />));
    const compare = [...container.querySelectorAll("button")].find((button) => button.textContent === "Compare…")!;
    await act(async () => compare.click());
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dialog.querySelector('[data-result-id="first"]')).toBeNull();
    await act(async () => dialog.querySelector<HTMLButtonElement>('[data-result-id="second"]')!.click());
    expect(open).not.toHaveBeenCalled();
    await act(async () => container!.querySelector<HTMLButtonElement>('[data-action="open-indexed-result"]')!.click());
    expect(open).toHaveBeenCalledWith(expect.objectContaining({
      initialAnalysisState: expect.objectContaining({
        activeSource: expect.objectContaining({ workspaceItemId: "first", runId: "run-1", folderPath: primary.path }),
        pinnedCompareSources: [
          expect.objectContaining({ workspaceItemId: "second", runId: "run-2", folderPath: secondary.path }),
        ],
      }),
    }));
  });

  it("finds project-generated runs by manifest project ID and copies the project and run IDs", async () => {
    const copy = vi.spyOn(scriptRows, "copyText").mockResolvedValue(true);
    const results = [
      apiItem({ id: "other", kind: "result" }),
      apiItem({ id: "index-9", kind: "result", meta: { run_id: "run-9", source: { kind: "project", project_id: "proj-42" } } }),
    ];
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => root!.render(<AnalyzeSection kernel={{} as KernelApi} recentResults={results} />));
    await act(async () => container!.querySelector<HTMLButtonElement>('[aria-label="Find result"]')!.click());
    const search = document.querySelector<HTMLInputElement>('[aria-label="Search indexed results"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(search, "PROJ-42");
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dialog.querySelector('[data-result-id="other"]')).toBeNull();
    await act(async () => dialog.querySelector<HTMLButtonElement>('[data-result-id="index-9"]')!.click());
    const details = [...container.querySelectorAll("button")].find((button) => button.textContent === "Run details")!;
    await act(async () => details.click());
    const facts = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(facts.textContent).toContain("proj-42");
    expect(facts.textContent).toContain("run-9");
    const copyIds = [...facts.querySelectorAll("button")].find((button) => button.textContent === "Copy IDs")!;
    await act(async () => copyIds.click());
    expect(copy).toHaveBeenCalledWith("proj-42\nrun-9");
  });
});
