// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import { AnalysisContextStore } from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";

import { DISPERSION_RIGHT_TOOL_PANELS } from "./components/DispersionRightToolPanels";
import { FourierDispersionSpectrumCard } from "./components/FourierDispersionSpectrumCard";
import {
  DEFAULT_DISPERSION_MATERIAL,
  type NativeEigenFourierSpectrumPayload,
} from "./dispersionModel";
import { dispersionModuleStore } from "./dispersionStore";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
}

const MOCK_PAYLOAD: NativeEigenFourierSpectrumPayload = {
  weighting: "fem_volume",
  components: ["x", "y", "z"],
  kVectorsRadPerM: [
    [-20e6, 0, 0],
    [-10e6, 0, 0],
    [0, 0, 0],
    [10e6, 0, 0],
    [20e6, 0, 0],
  ],
  modes: [
    {
      modeIndex: 0,
      frequencyGHz: 1.08,
      intensityTotal: [0.05, 0.2, 1.0, 0.2, 0.05],
      intensityByComponent: {
        x: [0.05, 0.2, 1.0, 0.2, 0.05],
        y: [0.01, 0.02, 0.1, 0.02, 0.01],
        z: [0.02, 0.1, 0.5, 0.1, 0.02],
      },
    },
    {
      modeIndex: 2,
      frequencyGHz: 1.35,
      intensityTotal: [0.1, 0.9, 0.1, 0.9, 0.1],
      intensityByComponent: {
        x: [0.1, 0.9, 0.1, 0.9, 0.1],
        y: [0.02, 0.1, 0.02, 0.1, 0.02],
        z: [0.05, 0.4, 0.05, 0.4, 0.05],
      },
    },
  ],
};

let container: HTMLDivElement | null = null;
let root: Root | null = null;

function mount(element: React.ReactNode): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(element);
  });
  return container;
}

afterEach(() => {
  if (root) {
    act(() => {
      root!.unmount();
    });
    root = null;
  }
  if (container) {
    container.remove();
    container = null;
  }
  dispersionModuleStore.reset();
});

describe("Interactive Fourier Dispersion Plot, Inspector & Mode Jump", () => {
  it("exposes Plot & Spectrum as the first right tool panel with colormap, dB/Linear range, and axis controls", () => {
    expect(DISPERSION_RIGHT_TOOL_PANELS[0]?.id).toBe("dispersion-plot");
    expect(DISPERSION_RIGHT_TOOL_PANELS[1]?.id).toBe("dispersion-ks");

    const PlotInspector = DISPERSION_RIGHT_TOOL_PANELS[0]!.Component;
    const contextStore = new AnalysisContextStore();
    dispersionModuleStore.setNativeFourierSpectrum(MOCK_PAYLOAD);

    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <PlotInspector moduleId="analysis.dispersion" />
      </KernelContext.Provider>,
    );

    const colormapSelect = host.querySelector<HTMLSelectElement>(
      'select[aria-label="Dispersion spectrum colormap"]',
    );
    expect(colormapSelect).toBeTruthy();
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(
        HTMLSelectElement.prototype,
        "value",
      )?.set;
      setter?.call(colormapSelect, "viridis");
      colormapSelect!.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(dispersionModuleStore.get().fourierColormap).toBe("viridis");
  });

  it("jumps from a selected dispersion mode directly to 2D/3D spatial visualization", () => {
    const contextStore = new AnalysisContextStore({
      activeSource: {
        kind: "saved-run",
        id: "saved-run:run-test-disp",
        runId: "run-test-disp",
        label: "Dispersion #1",
        discretization: "fem",
      },
    });
    dispersionModuleStore.setNativeFourierSpectrum(MOCK_PAYLOAD);
    dispersionModuleStore.setSelectedFourierMode({
      modeIndex: 2,
      frequencyGHz: 1.35,
      kCoordRadPerUm: 10,
      peakIntensity: 0.9,
    });

    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <FourierDispersionSpectrumCard
          material={DEFAULT_DISPERSION_MATERIAL}
          payload={MOCK_PAYLOAD}
          physicsRegime="de"
        />
      </KernelContext.Provider>,
    );

    const actionBar = host.querySelector('[data-testid="dispersion-selected-mode-bar"]');
    expect(actionBar).toBeTruthy();
    expect(actionBar?.textContent).toContain("Mode #3");

    const buttons = Array.from(actionBar!.querySelectorAll("button"));
    const btn2d = buttons.find((b) => b.textContent?.trim() === "+2D");
    const btn3d = buttons.find((b) => b.textContent?.trim() === "+3D");
    expect(btn2d).toBeTruthy();
    expect(btn3d).toBeTruthy();

    act(() => {
      btn2d!.click();
    });
    expect(contextStore.get().splitMode).toBe("split-2d");
    expect(contextStore.get().activeResultFieldRef?.quantityId).toBe(
      "analysis:eigen:sample-0000:mode-0002",
    );
    expect(contextStore.get().activeResultFieldRef?.runId).toBe("run-test-disp");

    act(() => {
      btn3d!.click();
    });
    expect(contextStore.get().splitMode).toBe("split-3d");
  });
});
