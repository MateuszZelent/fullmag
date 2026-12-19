// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { SurfaceReview } from "./ImportSectionReview";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("focuses invalid STL controls and imports the original file only after explicit unit and positive scale selection", async () => {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const file = new File(["solid sample"], "surface.stl");
  const importSurface = vi.fn();
  try {
    await act(async () => root.render(
      <SurfaceReview
        active
        busy={false}
        onDiscard={vi.fn()}
        onImport={importSurface}
        review={{ kind: "stl", file, summary: { triangles: 1, extents: [10, 4, 0] } }}
      />,
    ));
    const form = host.querySelector("form")!;
    const select = host.querySelector("select")!;
    const input = host.querySelector("input")!;
    await act(async () => form.requestSubmit());
    expect(document.activeElement).toBe(select);
    expect(select.getAttribute("aria-invalid")).toBe("true");
    const scale = (value: string) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    await act(async () => {
      select.value = "nm";
      select.dispatchEvent(new Event("change", { bubbles: true }));
      scale("0");
    });
    await act(async () => form.requestSubmit());
    expect(document.activeElement).toBe(input);
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("greater than zero");
    expect(importSurface).not.toHaveBeenCalled();
    await act(async () => scale("2"));
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(host.querySelector("output")?.textContent).toContain("2e-8 × 8e-9 × 0 m");
    await act(async () => form.requestSubmit());
    expect(importSurface).toHaveBeenCalledWith(file, "nm", 2);
    expect(importSurface).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
