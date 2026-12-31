// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { FmrMapView } from "./FmrMapView";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("FMR map view", () => {
  it("keeps the signed step on the descending branch and skips repeated fields", async () => {
    const canvas = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      for (const [second, expected] of [[0, "-795.8"], [1000, "—"]] as const) {
        await act(async () => root.render(<FmrMapView map={{
          fieldApm: new Float64Array([1000, second]),
          frequencyHz: new Float64Array([1e9]),
          powerDensity: new Float64Array([0, 1]),
          mask: new Uint8Array([1, 1]),
        }} />));
        expect(host.textContent).toContain("verified · 0.000 W/m³");
        expect(host.textContent).toContain(`${expected} W/(m³·T)`);
      }
    } finally {
      await act(async () => root.unmount());
      canvas.mockRestore();
    }
  });

  it("shows verified SI samples, missing cells and interactive cuts", async () => {
    const canvas = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<FmrMapView map={{
        fieldApm: new Float64Array([0, 1000]),
        frequencyHz: new Float64Array([1e9, 4e9]),
        powerDensity: new Float64Array([2, NaN, NaN, 5]),
        mask: new Uint8Array([1, 0, 2, 1]),
      }} />));
      expect(host.textContent).toContain("verified · 2.000 W/m³");
      expect(host.textContent).toContain("Frequency cut at selected field");
      expect(host.textContent).toContain("Field cut at selected frequency");
      expect(host.textContent).toContain("Power density (W/m³) · Frequency (GHz)");
      expect(host.textContent).toContain("Power density (W/m³) · μ₀H (mT)");
      const charts = host.querySelectorAll("figure");
      expect(charts).toHaveLength(2);
      for (const chart of charts) {
        expect(chart.textContent).toContain("5.000");
        expect(chart.textContent).toContain("2.000");
      }
      const sliders = host.querySelectorAll<HTMLInputElement>('input[type="range"]');
      expect(sliders).toHaveLength(2);
      const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      await act(async () => {
        setValue?.call(sliders[1], "1");
        sliders[1].dispatchEvent(new Event("input", { bubbles: true }));
      });
      expect(host.textContent).toContain("missing · no verified sample");
      expect(host.textContent).toContain("visits 1–2 · — W/(m³·T)");
    } finally {
      await act(async () => root.unmount());
      host.remove();
      canvas.mockRestore();
    }
  });
});
