// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}

import {
  AnalysisContextStore,
  type AnalyzeSpatialQuantityOption,
} from "@/kernel/analysis";

import { AnalyzeSpatialVisualizationInspector } from "./AnalyzeSpatialVisualizationInspector";

const TEST_QUANTITIES: readonly AnalyzeSpatialQuantityOption[] = [
  {
    id: "m",
    label: "Magnetization",
    unit: "1",
    vector: true,
    path: "/tmp/run/fields.zarr",
    arrayName: "m_t",
    components: [
      { value: "x", label: "x component" },
      { value: "y", label: "y component" },
      { value: "z", label: "z component" },
      { value: "magnitude", label: "Magnitude |v|" },
    ],
  },
  {
    id: "b_ext",
    label: "External Field",
    unit: "T",
    vector: true,
    path: "/tmp/run/fields.zarr",
    arrayName: "b_ext",
    components: [
      { value: "x", label: "x component" },
      { value: "y", label: "y component" },
      { value: "z", label: "z component" },
      { value: "magnitude", label: "Magnitude |v|" },
    ],
  },
  {
    id: "e_dens",
    label: "Energy Density",
    unit: "J/m³",
    vector: false,
    path: "/tmp/run/fields.zarr",
    arrayName: "e_dens",
    components: [{ value: "magnitude", label: "Value", outputKind: "scalar" }],
  },
];

describe("AnalyzeSpatialVisualizationInspector (shared modular 2D/3D viewport controls)", () => {
  const cleanups: (() => void)[] = [];

  afterEach(() => {
    while (cleanups.length > 0) {
      cleanups.pop()?.();
    }
    document.body.innerHTML = "";
  });

  function mount(element: React.ReactElement) {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(element);
    });
    cleanups.push(() => {
      act(() => {
        root.unmount();
      });
      container.remove();
    });
    return container;
  }

  it("renders unified Live-style 2D visualization inspector shell and toggles Vectors + quantities cleanly", () => {
    const store = new AnalysisContextStore();
    store.setAvailableSpatialQuantities(TEST_QUANTITIES);

    const el = mount(<AnalyzeSpatialVisualizationInspector mode="2d" store={store} />);
    const root = el.querySelector('[data-slot="inspector-root"]');
    expect(root?.getAttribute("data-domain")).toBe("visualization");
    expect(el.querySelector('[data-slot="object-visualization-overview"]')).not.toBeNull();
    expect(el.querySelector('[data-slot="inspector-overview-frame"]')).not.toBeNull();
    expect(el.textContent).toContain("Visualization");
    expect(el.textContent).toContain("Analyze 2D");
    expect(el.textContent).toContain("3 quantities");
    expect(el.textContent).toContain("Display");
    expect(el.textContent).toContain("Surface Coloring");
    expect(el.textContent).toContain("Vectors");
    expect(el.textContent).toContain("Colorbar");
    expect(el.textContent).toContain("Section plane");
    expect(el.textContent).toContain("Render quality");
    // Vector Magnetization enables Vectors controls (shows scale/opacity summary, not Scalar field)
    expect(el.textContent).toContain("1.0× · 85%");

    // Clicking the top-level Vectors chip in Display turns vectors off immediately
    const vectorsToggle = el.querySelector<HTMLButtonElement>('button[aria-label="Toggle Vectors"]');
    expect(vectorsToggle).not.toBeNull();
    expect(vectorsToggle!.getAttribute("aria-pressed")).toBe("true");
    act(() => {
      vectorsToggle!.click();
    });
    expect(store.getSnapshot().spatialVisualization.showArrows).toBe(false);

    // Switching to scalar Energy Density automatically marks Vectors as Scalar field
    act(() => {
      store.patchSpatialVisualization({ selectedQuantityId: "e_dens" });
    });
    expect(el.textContent).toContain("Energy Density");
    expect(el.textContent).toContain("Scalar field");
  });

  it("renders unified Live-style 3D controls (Display passes, Render Mode, Clipping, Quality & View switch)", () => {
    const store = new AnalysisContextStore();
    store.setAvailableSpatialQuantities(TEST_QUANTITIES);
    store.setViewSurface("analyze-3d");

    const el = mount(<AnalyzeSpatialVisualizationInspector mode="3d" store={store} />);
    expect(el.textContent).toContain("Visualization");
    expect(el.textContent).toContain("Analyze 3D");
    expect(el.textContent).toContain("3 quantities");
    expect(el.textContent).toContain("Display");
    expect(el.textContent).toContain("Surface Coloring");
    expect(el.textContent).toContain("Vectors");
    expect(el.textContent).toContain("Colorbar");
    expect(el.textContent).toContain("Clipping & Section");
    expect(el.textContent).toContain("Quality & Rendering");
    expect(el.textContent).toContain("Visualization mode");
    expect(el.textContent).toContain("Quality profile");

    // Top-level Display chips toggle Vectors and Alpha directly
    const alphaBtn = el.querySelector<HTMLButtonElement>('button[aria-label="Toggle Alpha"]');
    expect(alphaBtn).not.toBeNull();
    act(() => {
      alphaBtn!.click();
    });
    expect(store.getSnapshot().spatialVisualization.amplitudeAlpha3D).toBe(true);

    // Clicking Presentation updates store.spatialVisualization.renderMode3D
    const presBtn = Array.from(el.querySelectorAll("button")).find(
      (btn) => btn.textContent?.trim() === "Presentation",
    );
    expect(presBtn).toBeDefined();
    act(() => {
      presBtn!.click();
    });
    expect(store.getSnapshot().spatialVisualization.renderMode3D).toBe("presentation");

    // Quality profile trigger shows the active profile label and reflects store updates
    const qualityTrigger = el.querySelector("#fm-analyze-3d-quality");
    expect(qualityTrigger).not.toBeNull();
    expect(qualityTrigger!.textContent).toContain("Detailed");
    act(() => {
      store.patchSpatialVisualization({ qualityProfile3D: "figure" });
    });
    expect(qualityTrigger!.textContent).toContain("Figure");
    expect(el.textContent).toContain("Active quality: Figure.");

    // Surface render mode control switches to wireframe cleanly
    const wireframeBtn = Array.from(el.querySelectorAll("button")).find(
      (btn) => btn.textContent?.trim() === "Wireframe",
    );
    expect(wireframeBtn).toBeDefined();
    act(() => {
      wireframeBtn!.click();
    });
    expect(store.getSnapshot().spatialVisualization.surfaceRenderStyle3D).toBe("wireframe");

    // View mode switch (3D | 2D) switches analyze viewSurface
    const view2DBtn = Array.from(
      el.querySelectorAll('[data-slot="visualization-view-switch"] button'),
    ).find((btn) => btn.textContent?.trim() === "2D") as HTMLButtonElement | undefined;
    expect(view2DBtn).toBeDefined();
    act(() => {
      view2DBtn!.click();
    });
    expect(store.getSnapshot().viewSurface).toBe("analyze-2d");
  });
});
