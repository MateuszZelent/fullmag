import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { KernelApi } from "@/kernel/types";

import { LAUNCH_TILES } from "../home/LaunchTiles.model";
import { RAIL_SECTIONS } from "../rail/StartRail.model";
import { AnalyzeSection } from "./AnalyzeSection";

describe("AnalyzeSection and Start entry points", () => {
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

  it("renders the dedicated Analyze Studio section with offline launch controls", () => {
    const kernel = { savedRun: undefined } as unknown as KernelApi;
    const html = renderToStaticMarkup(createElement(AnalyzeSection, { kernel }));

    expect(html).toContain("Offline &amp; Postprocessing");
    expect(html).toContain("Analyze Studio");
    expect(html).toContain("Open Analyze Studio (Empty Session)");
    expect(html).toContain("data-start-open-analyze-path=\"true\"");
  });
});
