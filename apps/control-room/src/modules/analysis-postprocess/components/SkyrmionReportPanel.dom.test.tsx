// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { exportReport, restoreReport, writeReport } from "@/kernel/persistence/skyrmionWorkspace";
import { SkyrmionReportPanel } from "./SkyrmionReportPanel";

vi.mock("@/shared/charts/ScientificEChart", () => ({
  ScientificEChart: ({ ariaLabel }: { ariaLabel: string }) => <div aria-label={ariaLabel} role="img" />,
}));

const report = {
  schema: "fullmag.skyrmion.v1",
  source: "run.zarr",
  layer: 2,
  samples: [
    { time_s: 0, q: -1, x_m: 2e-9, y_m: 3e-9, vx_m_s: null, vy_m_s: null, energy_J: 1e-20, status: "ok" },
    { time_s: 1e-9, q: -0.3, x_m: null, y_m: null, vx_m_s: null, vy_m_s: null, energy_J: null, status: "topology_lost" },
  ],
};

describe("SkyrmionReportPanel", () => {
  let root: Root;
  let container: HTMLDivElement;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    act(() => root.render(<SkyrmionReportPanel />));
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
  });

  async function importFile(contents: string) {
    const input = container.querySelector<HTMLInputElement>('input[type="file"]')!;
    const file = new File([contents], "report.json", { type: "application/json" });
    Object.defineProperty(file, "text", { value: async () => contents });
    Object.defineProperty(input, "files", { configurable: true, value: [file] });
    await act(async () => {
      input.dispatchEvent(new Event("change", { bubbles: true }));
    });
  }

  it("reopens the saved plot and table in a different session and keeps compact reports empty", async () => {
    const contents = JSON.stringify({ ...report, samples: Array.from({ length: 151 }, (_, index) =>
      ({ ...report.samples[0], time_s: index * 1e-10 })) });
    act(() => root.render(<SkyrmionReportPanel defaultOpen key="source" sessionId="source" />));
    await importFile(contents);
    const trajectory = Array.from(container.querySelectorAll('[role="tab"]'))
      .find(button => button.textContent === "x–y trajectory")!;
    act(() => { trajectory.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 })); });
    const table = container.querySelector("details details")!;
    act(() => {
      table.setAttribute("open", "");
      table.dispatchEvent(new Event("toggle"));
    });
    act(() => Array.from(container.querySelectorAll("button")).find(b => b.textContent === "Next")!.click());
    const full = JSON.stringify(exportReport("source", true));
    const compact = JSON.stringify(exportReport("source", false));
    act(() => root.render(null));
    writeReport("source", undefined);
    restoreReport("full", JSON.parse(full));
    act(() => root.render(<SkyrmionReportPanel key="full" sessionId="full" />));
    expect(container.querySelector("details details")?.hasAttribute("open")).toBe(true);
    expect(container.textContent).toContain("Samples 51–100 of 151");
    expect(container.querySelector('[aria-selected="true"]')?.textContent).toBe("x–y trajectory");
    restoreReport("compact", JSON.parse(compact));
    act(() => root.render(<SkyrmionReportPanel key="compact" sessionId="compact" />));
    expect(container.querySelector("table")).toBeNull();
    await importFile(contents);
    expect(container.querySelector('[aria-selected="true"]')?.textContent).toBe("x–y trajectory");
    expect(container.textContent).toContain("Samples 1–50 of 151");
  });

  it("can open directly from the Analyze Studio source picker", () => {
    act(() => root.render(<SkyrmionReportPanel defaultOpen key="open" />));
    expect(container.querySelector("details")?.open).toBe(true);
    expect(container.querySelector("button")?.textContent).toContain("Open report");
  });

  it("imports a report, exposes plot tabs and a semantic table, and keeps it on an invalid import", async () => {
    expect(container.querySelector("summary")?.textContent).toContain("Skyrmion report");
    await importFile(JSON.stringify(report));
    expect(container.textContent).toContain("run.zarr");
    expect(container.textContent).toContain("Tracking gaps");
    expect(container.querySelector('[role="img"]')?.getAttribute("aria-label")).toContain("Charge");
    const trajectory = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="tab"]'))
      .find((button) => button.textContent === "x–y trajectory")!;
    act(() => {
      trajectory.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
    });
    expect(trajectory.getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector('[role="img"]')?.getAttribute("aria-label")).toContain("x–y trajectory");
    expect(container.querySelector("table caption")?.textContent).toContain("Skyrmion samples");
    expect(container.querySelector("table")?.textContent).toContain("Topology lost");
    expect(container.querySelector('th[scope="col"]')?.textContent).toContain("Time (ns)");

    await importFile("{");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("not valid JSON");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("previous report remains open");
    expect(container.textContent).toContain("run.zarr");
  });

  it("shows an empty state for unavailable values and closes the report", async () => {
    await importFile(JSON.stringify({ ...report, samples: [{ ...report.samples[0], q: null }] }));
    expect(container.textContent).toContain("No valid values are available for this view");
    const close = Array.from(container.querySelectorAll("button")).find((button) => button.textContent?.includes("Close report"))!;
    act(() => close.click());
    expect(container.textContent).toContain("Open a fullmag.skyrmion.v1 JSON file");
    expect(container.querySelector("table")).toBeNull();
  });
});
