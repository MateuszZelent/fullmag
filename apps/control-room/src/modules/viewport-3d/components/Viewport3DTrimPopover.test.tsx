import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  findElement,
  findElements,
  installSimulationPreparationTestDom,
  TestEvent,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";

import { viewport3dStore } from "../viewport3dStore";

vi.mock("@/shared/ui/Slider", () => ({
  Slider: ({
    "aria-labelledby": ariaLabelledBy,
    max,
    min,
    onValueChange,
    step,
    value,
  }: {
    "aria-labelledby"?: string;
    max: number;
    min: number;
    onValueChange: (values: number[]) => void;
    step: number;
    value: number[];
  }) => (
    <input
      aria-labelledby={ariaLabelledBy}
      max={max}
      min={min}
      onChange={(event) => onValueChange([event.currentTarget.valueAsNumber])}
      step={step}
      type="range"
      value={value[0] ?? min}
    />
  ),
}));

import { Viewport3DTrimPopover } from "./Viewport3DTrimPopover";

function click(element: ReturnType<typeof findElement>) {
  element.dispatchEvent(new TestEvent("click", { bubbles: true }));
}

describe("Viewport3DTrimPopover", () => {
  beforeEach(() => viewport3dStore.resetForTest());
  afterEach(() => viewport3dStore.resetForTest());

  it("applies presets, toggles modes, disables selected scope without selection, and resets", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root: Root = createRoot(container as unknown as Element);

    try {
      await act(async () =>
        root.render(<Viewport3DTrimPopover hasSelectedObject={false} />),
      );

      // Zero bare HTML title attributes
      expect(
        findElements(container, (el) => el.getAttribute("title") !== null),
      ).toHaveLength(0);

      // Selected scope is disabled without a selected object
      const selectedScope = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-scope-selected",
        "selected scope",
      );
      expect(selectedScope.disabled).toBe(true);
      expect(container.textContent).toContain("Select an object in the scene");

      // Apply Half X preset
      const halfX = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-preset-half-x",
        "Half X preset",
      );
      await act(async () => click(halfX));
      expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("plane");
      expect(viewport3dStore.getSnapshot().widgets.trim.axis).toBe("x");
      expect(halfX.getAttribute("aria-pressed")).toBe("true");

      // Flip plane direction
      const flip = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-flip",
        "Flip button",
      );
      await act(async () => click(flip));
      expect(viewport3dStore.getSnapshot().widgets.trim.invert).toBe(true);

      // Apply Octant preset & flip X corner sign
      const octant = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-preset-octant",
        "Octant preset",
      );
      await act(async () => click(octant));
      expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("corner");
      const signX = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-corner-sign-x",
        "X sign flip",
      );
      await act(async () => click(signX));
      expect(viewport3dStore.getSnapshot().widgets.trim.cornerSign[0]).toBe(-1);

      // Reset trim returns to Off
      const reset = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-reset",
        "Reset trim",
      );
      await act(async () => click(reset));
      expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("off");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("toggles Dynamic Camera Peel options and enables selected scope when an object is selected", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root: Root = createRoot(container as unknown as Element);

    try {
      await act(async () =>
        root.render(<Viewport3DTrimPopover hasSelectedObject={true} />),
      );

      const selectedScope = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-scope-selected",
        "selected scope",
      );
      expect(selectedScope.disabled).toBe(false);
      await act(async () => click(selectedScope));
      expect(viewport3dStore.getSnapshot().widgets.trim.scope).toBe("selected");

      // Enable Dynamic Camera Peel
      const peelToggle = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-peel-toggle",
        "Dynamic camera peel toggle",
      );
      await act(async () => peelToggle.click());
      expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel.enabled).toBe(true);

      // Switch to radial lens & exact dither
      const radialBtn = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-peel-mode-radial-sphere",
        "Radial lens mode",
      );
      const ditherBtn = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-peel-style-dither",
        "Dither fade style",
      );
      await act(async () => click(radialBtn));
      await act(async () => click(ditherBtn));
      expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel).toMatchObject({
        enabled: true,
        mode: "radial-sphere",
        style: "dither",
      });

      // Reset dynamic camera peel
      const peelReset = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-peel-reset",
        "Reset dynamic camera peel",
      );
      await act(async () => click(peelReset));
      expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel.enabled).toBe(false);
      expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel.mode).toBe("depth-plane");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("shows Inspect in 2D View button for axis-aligned planes, adapts peel hint for orthographic mode, and follows popover accessibility semantics", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root: Root = createRoot(container as unknown as Element);
    const onInspectIn2D = vi.fn();

    try {
      await act(async () =>
        root.render(
          <Viewport3DTrimPopover
            hasSelectedObject={true}
            onInspectIn2D={onInspectIn2D}
            projection="orthographic"
          />,
        ),
      );

      // No redundant <section> landmarks inside popover; status uses implicit aria-live
      expect(
        findElements(container, (el) => el.tagName.toLowerCase() === "section"),
      ).toHaveLength(0);
      const statusNode = findElement(
        container,
        (el) => el.getAttribute("role") === "status",
        "status live region",
      );
      expect(statusNode.getAttribute("aria-live")).toBeNull();
      expect(container.textContent).toContain("orthographic view");

      // Apply Half X -> shows Inspect YZ slice in 2D View button (no aria-pressed on action)
      const halfX = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-preset-half-x",
        "Half X preset",
      );
      await act(async () => click(halfX));

      const inspect2D = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-open-2d",
        "Inspect in 2D button",
      );
      expect(inspect2D.textContent).toContain("Inspect YZ slice in 2D View");
      expect(inspect2D.getAttribute("aria-pressed")).toBeNull();
      await act(async () => click(inspect2D));
      expect(onInspectIn2D).toHaveBeenCalledTimes(1);

      // Switch to Octant cutaway -> 2D single-plane button hides
      const octant = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "viewport-trim-preset-octant",
        "Octant preset",
      );
      await act(async () => click(octant));
      expect(
        findElements(
          container,
          (el) => el.getAttribute("data-testid") === "viewport-trim-open-2d",
        ),
      ).toHaveLength(0);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
