// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  MagnetoelasticModuleCard,
  type MagnetoelasticModuleCardValue,
} from "./MagnetoelasticModuleCard";

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

function setNativeInputValue(input: HTMLInputElement, nextValue: string) {
  const descriptor = Object.getOwnPropertyDescriptor(
    HTMLInputElement.prototype,
    "value",
  );
  descriptor?.set?.call(input, nextValue);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function makeMelValue(
  overrides: Partial<MagnetoelasticModuleCardValue> = {},
): MagnetoelasticModuleCardValue {
  return {
    lawKind: "cubic",
    b1: 3.48e5,
    b2: 6.96e5,
    b3Pa: 0,
    b4Pa: 0,
    lambdaS: 20e-6,
    includeLatticeRotation: true,
    includeBarnettGyromagnetic: false,
    includeShapeRotation: false,
    shapeNormal: [0, 0, 1],
    anisotropyReference: "stress_free",
    ...overrides,
  };
}

describe("MagnetoelasticModuleCard v2.1 interactive controls", () => {
  it("exposes interactive Barnett/EdH and Nanson shape rotation switches plus live-normalized shape_normal editor with zero-vector validation and PlaneStress2D hint", async () => {
    const patches: Partial<MagnetoelasticModuleCardValue>[] = [];

    function Harness() {
      const [val, setVal] = useState<MagnetoelasticModuleCardValue>(() =>
        makeMelValue(),
      );
      return (
        <MagnetoelasticModuleCard
          value={val}
          onChange={(patch) => {
            patches.push(patch);
            setVal((prev) => ({ ...prev, ...patch }));
          }}
        />
      );
    }

    await act(async () => {
      root.render(<Harness />);
    });

    expect(container.textContent).toContain("A/m");
    expect(container.textContent).toContain("rotating frame");
    expect(container.textContent).toContain("tangent plane");
    expect(container.textContent).toContain("J/m");

    const barnettSwitch = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Include Barnett gyromagnetic and Einstein-de Haas coupling"]',
    );
    const shapeSwitch = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Include Nanson surface-tilt shape anisotropy"]',
    );
    expect(barnettSwitch).not.toBeNull();
    expect(shapeSwitch).not.toBeNull();
    expect(container.querySelector('[data-testid="shape-normal-editor"]')).toBeNull();

    // Toggle Barnett / Einstein-de Haas on
    await act(async () => {
      barnettSwitch!.click();
    });
    expect(patches.at(-1)).toEqual({ includeBarnettGyromagnetic: true });

    // Toggle Nanson surface-tilt shape anisotropy on -> reveals shape_normal editor
    await act(async () => {
      shapeSwitch!.click();
    });
    expect(patches.at(-1)).toEqual({ includeShapeRotation: true });
    const normalEditor = container.querySelector('[data-testid="shape-normal-editor"]');
    expect(normalEditor).not.toBeNull();
    expect(
      container.querySelector('[data-testid="shape-normal-plane-stress-hint"]')?.textContent,
    ).toContain("PlaneStress2D");
    expect(container.textContent).toContain("Out-of-plane n_z ≠ 0");

    // Enter non-unit vector [0, 3, 4] -> live unit preview shows [0, 0.6, 0.8] and Normalize commits unit vector
    const nyInput = container.querySelector<HTMLInputElement>('input[name="shape_normal_ny"]')!;
    const nzInput = container.querySelector<HTMLInputElement>('input[name="shape_normal_nz"]')!;
    await act(async () => {
      setNativeInputValue(nyInput, "3");
    });
    await act(async () => {
      setNativeInputValue(nzInput, "4");
    });
    expect(
      container.querySelector('[data-testid="shape-normal-live-unit"]')?.textContent,
    ).toContain("[0, 0.6, 0.8]");

    const normalizeBtn = Array.from(container.querySelectorAll("button")).find(
      (btn) => btn.textContent?.trim() === "Normalize",
    );
    expect(normalizeBtn).not.toBeUndefined();
    expect(normalizeBtn!.disabled).toBe(false);
    await act(async () => {
      normalizeBtn!.click();
    });
    const lastNorm = patches.at(-1)?.shapeNormal;
    expect(lastNorm?.[0]).toBeCloseTo(0, 10);
    expect(lastNorm?.[1]).toBeCloseTo(0.6, 10);
    expect(lastNorm?.[2]).toBeCloseTo(0.8, 10);

    // Zero vector [0, 0, 0] triggers accessible alert & aria-invalid="true"
    const nxInput = container.querySelector<HTMLInputElement>('input[name="shape_normal_nx"]')!;
    await act(async () => {
      setNativeInputValue(nxInput, "0");
      setNativeInputValue(nyInput, "0");
      setNativeInputValue(nzInput, "0");
    });
    expect(nxInput.getAttribute("aria-invalid")).toBe("true");
    expect(container.querySelector('[role="alert"]')?.textContent).toMatch(/non-zero/i);

    // Clicking in-plane preset x̂ [1, 0, 0] clears validation error & out-of-plane badge
    const xPresetBtn = Array.from(container.querySelectorAll("button")).find(
      (btn) => btn.textContent?.includes("[1, 0, 0]"),
    );
    expect(xPresetBtn).not.toBeUndefined();
    await act(async () => {
      xPresetBtn!.click();
    });
    expect(nxInput.getAttribute("aria-invalid")).toBe("false");
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.textContent).not.toContain("Out-of-plane n_z ≠ 0");
  });
});
