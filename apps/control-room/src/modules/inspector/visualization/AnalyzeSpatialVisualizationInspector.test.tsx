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

  it("renders constrained shared 2D viewport inspector sections and switches quantities cleanly", () => {
    const store = new AnalysisContextStore();
    store.setAvailableSpatialQuantities(TEST_QUANTITIES);

    const el = mount(<AnalyzeSpatialVisualizationInspector mode="2d" store={store} />);
    expect(el.textContent).toContain("2D Visualization");
    expect(el.textContent).toContain("3 quantities");
    expect(el.textContent).toContain("Section plane");
    expect(el.textContent).toContain("Render quality");
    // Vector Magnetization enables Arrows controls (shows scale/opacity summary, not Scalar field)
    expect(el.textContent).toContain("1.0× · 85%");

    // Switching to scalar Energy Density automatically marks Arrows as Scalar field
    act(() => {
      store.patchSpatialVisualization({ selectedQuantityId: "e_dens" });
    });
    expect(el.textContent).toContain("Energy Density");
    expect(el.textContent).toContain("Scalar field");
  });

  it("renders shared live 3D controls (Scientific/Presentation, Quality profile, Surface mode, Clipping)", () => {
    const store = new AnalysisContextStore();
    store.setAvailableSpatialQuantities(TEST_QUANTITIES);

    const el = mount(<AnalyzeSpatialVisualizationInspector mode="3d" store={store} />);
    expect(el.textContent).toContain("3D Visualization");
    expect(el.textContent).toContain("3 quantities");
    expect(el.textContent).toContain("Visualization mode");
    expect(el.textContent).toContain("Surface & Quality");
    expect(el.textContent).toContain("Quality profile");
    expect(el.textContent).toContain("Section Clipping");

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
  });
});
