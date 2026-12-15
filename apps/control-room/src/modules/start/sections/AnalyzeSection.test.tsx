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

    expect(html).toContain("Offline &amp; Postprocessing");
    expect(html).toContain("Analyze Studio");
    expect(html.match(/Open Analyze Studio \(Empty Session\)/g)).toHaveLength(1);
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
});
