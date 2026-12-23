// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { KernelApi } from "@/kernel/types";

import { OpenSavedRunForm } from "./OpenSavedRunForm";

vi.mock("@/kernel/analysis", () => ({ ANALYZE_VIEWPORT_MODULE_ID: "analysis" }));
vi.mock("./sections/AnalyzeSectionResults", () => ({ AnalyzeResults: () => null }));
vi.mock("@/modules/analysis-postprocess/public", () => ({
  SkyrmionReportPanel: ({ defaultOpen }: { readonly defaultOpen?: boolean }) => (
    <section data-skyrmion-open={String(defaultOpen)}>Skyrmion viewer</section>
  ),
}));

describe("Analyze Studio skyrmion source", () => {
  let root: Root;
  let container: HTMLDivElement;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
  });

  it("opens the shared report viewer without a saved run or live session", async () => {
    const kernel = {} as KernelApi;
    await act(async () => root.render(<OpenSavedRunForm hideEmptySessionAction kernel={kernel} />));
    expect(container.querySelector('input[name="path"]')).not.toBeNull();
    const source = container.querySelector<HTMLButtonElement>('[data-value="skyrmion"]')!;
    expect(source.textContent).toBe("Skyrmion report");
    await act(async () => source.click());
    expect(source.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('[data-skyrmion-open="true"]')).not.toBeNull();
    expect(container.querySelector('input[name="path"]')).toBeNull();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-value="path"]')!.click());
    expect(container.querySelector('input[name="path"]')).not.toBeNull();
    expect(container.querySelector("[data-skyrmion-open]")).toBeNull();
  });
});
