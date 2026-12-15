// @vitest-environment jsdom
import { act, createContext, type ReactNode, useContext, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  defaultPermittivityUpper6,
  defaultPiezoelectricEVoigt,
  EPSILON_0_F_PER_M,
  findPiezoelectricPreset,
} from "@/shared/domain/physics/piezoelectricPresets";

const SelectCtx = createContext<{
  value?: string;
  onValueChange?: (val: string) => void;
}>({});

vi.mock("@radix-ui/react-select", () => ({
  Root: ({
    children,
    value,
    onValueChange,
  }: {
    children?: ReactNode;
    value?: string;
    onValueChange?: (val: string) => void;
  }) => (
    <SelectCtx.Provider value={{ value, onValueChange }}>
      <div>{children}</div>
    </SelectCtx.Provider>
  ),
  Trigger: ({ children, "aria-label": ariaLabel }: { children?: ReactNode; "aria-label"?: string }) => (
    <button aria-label={ariaLabel} type="button">
      {children}
    </button>
  ),
  Value: ({ placeholder }: { placeholder?: string }) => <span>{placeholder ?? ""}</span>,
  Icon: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Viewport: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({ children, value }: { children?: ReactNode; value: string }) => {
    const ctx = useContext(SelectCtx);
    return (
      <button
        data-select-value={value}
        type="button"
        onClick={() => ctx.onValueChange?.(value)}
      >
        {children}
      </button>
    );
  },
  ItemText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Group: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
  ScrollUpButton: () => null,
  ScrollDownButton: () => null,
}));

import {
  PiezoelectricModuleCard,
  type PiezoelectricModuleCardValue,
} from "./PiezoelectricModuleCard";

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
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(input, nextValue);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("PiezoelectricModuleCard v2.2 interactive presets & Sylvester SPD check", () => {
  it("can inherit the elastic orientation, detects conflicting cuts, and keeps SPD independent", async () => {
    const cut = findPiezoelectricPreset("YZ-LiNbO3")!;
    const different = findPiezoelectricPreset("128YX-LiNbO3")!;
    const patch = vi.fn();
    const value = {
      eVoigtCPerM2: cut.eVoigtCPerM2,
      epsilonSUpperFPerM: cut.epsilonSUpperFPerM,
      freeChargeDensityCPerM3: 0,
      crystalRotationSo3: cut.crystalRotationSo3,
    };
    await act(async () => {
      root.render(
        <PiezoelectricModuleCard
          value={value}
          elasticRotation={different.crystalRotationSo3}
          onChange={patch}
        />,
      );
    });
    expect(container.querySelector('[role="alert"]')?.textContent).toMatch(/elasticity/i);
    expect(container.textContent).toContain("εˢ SPD verified");
    const toggle = container.querySelector<HTMLInputElement>(
      'input[aria-label="Explicit piezoelectric orientation"]',
    )!;
    expect(toggle.checked).toBe(true);
    await act(async () => toggle.click());
    expect(patch).toHaveBeenLastCalledWith({ crystalRotationSo3: null });

    await act(async () => {
      root.render(
        <PiezoelectricModuleCard
          value={{ ...value, crystalRotationSo3: null }}
          elasticRotation={different.crystalRotationSo3}
          onChange={patch}
        />,
      );
    });
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.textContent).toContain("Inherits elasticity SO(3)");
    expect(container.textContent).not.toContain("Aligned with lab axes");
    await act(async () => toggle.click());
    expect(patch).toHaveBeenLastCalledWith({ crystalRotationSo3: different.crystalRotationSo3 });
  });

  it("applies verified 5-preset SI tensors, edits e_voigt & rho_free, toggles relative/SI permittivity, and flags non-SPD matrices", async () => {
    const selectedPresets: string[] = [];
    let latestValue: PiezoelectricModuleCardValue = {
      eVoigtCPerM2: defaultPiezoelectricEVoigt(),
      epsilonSUpperFPerM: defaultPermittivityUpper6(),
      freeChargeDensityCPerM3: 0,
      crystalRotationSo3: null,
    };

    function Harness() {
      const [val, setVal] = useState<PiezoelectricModuleCardValue>(() => latestValue);
      return (
        <PiezoelectricModuleCard
          value={val}
          onChange={(patch) => {
            setVal((prev) => {
              const next = { ...prev, ...patch };
              latestValue = next;
              return next;
            });
          }}
          onSelectPreset={(preset) => selectedPresets.push(preset.id)}
        />
      );
    }

    await act(async () => {
      root.render(<Harness />);
    });

    expect(container.querySelector('[data-testid="piezoelectric-module-card"]')).not.toBeNull();
    expect(container.textContent).toContain("εˢ SPD verified");
    expect(container.querySelector('[data-testid="piezo-sylvester-readout"]')?.textContent).toContain(
      "Δ₁=",
    );
    expect(container.querySelector('[role="alert"]')).toBeNull();

    // Select YZ-LiNbO3 preset
    const yzBtn = container.querySelector<HTMLButtonElement>('[data-select-value="YZ-LiNbO3"]');
    expect(yzBtn).not.toBeNull();
    await act(async () => {
      yzBtn!.click();
    });
    expect(selectedPresets).toEqual(["YZ-LiNbO3"]);
    const yz = findPiezoelectricPreset("YZ-LiNbO3")!;
    expect(latestValue.eVoigtCPerM2).toEqual(yz.eVoigtCPerM2);
    expect(latestValue.epsilonSUpperFPerM).toEqual(yz.epsilonSUpperFPerM);
    expect(latestValue.crystalRotationSo3).toEqual(yz.crystalRotationSo3);
    expect(container.textContent).toContain("Explicit SO(3) cut matrix");

    // Edit e_333 cell
    const e33Input = container.querySelector<HTMLInputElement>('input[aria-label="e_333 C/m^2"]')!;
    await act(async () => {
      setNativeInputValue(e33Input, "1.85");
    });
    expect(latestValue.eVoigtCPerM2[2][2]).toBe(1.85);

    // Edit free charge density
    const rhoInput = container.querySelector<HTMLInputElement>(
      'input[aria-label="Free volume charge density C/m^3"]',
    )!;
    await act(async () => {
      setNativeInputValue(rhoInput, "1e-6");
    });
    expect(latestValue.freeChargeDensityCPerM3).toBe(1e-6);

    // Enter non-SPD off-diagonal epsilon_12 > sqrt(eps_11 * eps_22) in relative mode -> triggers Sylvester alert
    const eps12Input = container.querySelector<HTMLInputElement>(
      'input[aria-label="Clamped permittivity ε₁₂ (relative)"]',
    )!;
    await act(async () => {
      setNativeInputValue(eps12Input, "100");
    });
    expect(latestValue.epsilonSUpperFPerM[1]).toBeCloseTo(100 * EPSILON_0_F_PER_M, 20);
    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toMatch(/strictly positive definite/i);
    expect(container.textContent).toContain("SPD check failed");
    expect(eps12Input.getAttribute("aria-invalid")).toBe("true");

    // Switch to AlN preset -> restores SPD & clears alert
    const alnBtn = container.querySelector<HTMLButtonElement>('[data-select-value="AlN"]');
    await act(async () => {
      alnBtn!.click();
    });
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.textContent).toContain("εˢ SPD verified");
    expect(container.textContent).toContain("Inherits elasticity SO(3)");
  });
});
