// @vitest-environment jsdom
import { act, type ReactNode, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { JsonValue } from "@/kernel/api/apiTypes";
import { MechanicalLoadsSection } from "./MechanicalLoadsSection";

vi.mock("@radix-ui/react-select", () => ({
  Root: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Trigger: ({ children, "aria-label": ariaLabel }: { children?: ReactNode; "aria-label"?: string }) => (
    <button aria-label={ariaLabel} type="button">{children}</button>
  ),
  Value: ({ placeholder }: { placeholder?: string }) => <span>{placeholder ?? ""}</span>,
  Icon: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Viewport: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Group: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
  ScrollUpButton: () => null,
  ScrollDownButton: () => null,
}));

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

describe("MechanicalLoadsSection", () => {
  it("explains all SI units and shear conventions before the first load is added", async () => {
    await act(async () => root.render(<MechanicalLoadsSection loads={[]} onPatch={vi.fn()} />));
    expect(container.textContent).toContain("N/m³");
    expect(container.textContent).toContain("2yz");
    expect(container.textContent).toContain("in Pa");
  });

  it("edits, adds, and removes uniform loads through complete collection patches", async () => {
    const patches: JsonValue[][] = [];
    const initial: JsonValue[] = [
      { kind: "body_force", f: [0, 0, 0], source: "catalog" },
    ];

    function Harness() {
      const [loads, setLoads] = useState<readonly JsonValue[]>(initial);
      return (
        <MechanicalLoadsSection
          loads={loads}
          onPatch={(mergePatch) => {
            const next = mergePatch.mechanical_loads as JsonValue[];
            patches.push(next);
            setLoads(next);
          }}
        />
      );
    }

    await act(async () => root.render(<Harness />));
    expect(container.textContent).toContain("global coordinate frame");
    expect(container.textContent).toContain("N/m³");
    expect(container.textContent).toContain("One-way / Prescribed strain");

    const forceX = container.querySelector<HTMLInputElement>('input[aria-label="Mechanical load 1 x"]');
    expect(forceX).not.toBeNull();
    await act(async () => {
      forceX!.focus();
      setNativeInputValue(forceX!, "1250");
      forceX!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(patches).toHaveLength(1);
    expect(patches.at(-1)?.[0]).toMatchObject({ kind: "body_force", f: [1250, 0, 0], source: "catalog" });

    expect(container.querySelector('input[aria-label="Mechanical load 1 x"]')).toBe(forceX);

    await act(async () => {
      forceX!.focus();
      setNativeInputValue(forceX!, "-950");
      forceX!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(patches).toHaveLength(1);
    expect(forceX!.value).toBe("1250");

    const addStrain = container.querySelector<HTMLButtonElement>('[aria-label="Add Prescribed strain"]');
    expect(addStrain).not.toBeNull();
    await act(async () => addStrain!.click());
    expect(patches.at(-1)?.[1]).toEqual({ kind: "prescribed_strain", strain: [0, 0, 0, 0, 0, 0] });

    const removeStrain = container.querySelector<HTMLButtonElement>('[aria-label="Remove mechanical load 2"]');
    expect(removeStrain).not.toBeNull();
    await act(async () => removeStrain!.click());
    expect(patches.at(-1)).toHaveLength(1);
    expect(patches.at(-1)?.[0]).toMatchObject({ kind: "body_force", f: [1250, 0, 0] });
  });

  it("keeps the surviving input when the preceding load of the same kind is removed", async () => {
    function Harness() {
      const [loads, setLoads] = useState<JsonValue[]>([
        { kind: "body_force", f: [1, 0, 0] },
        { kind: "body_force", f: [2, 0, 0] },
      ]);
      return <MechanicalLoadsSection loads={loads}
        onPatch={(patch) => setLoads(patch.mechanical_loads as JsonValue[])} />;
    }

    await act(async () => root.render(<Harness />));
    const remaining = container.querySelector<HTMLInputElement>('input[aria-label="Mechanical load 2 x"]')!;
    const remove = container.querySelector<HTMLButtonElement>('[aria-label="Remove mechanical load 1"]')!;
    await act(async () => {
      remaining.focus();
      setNativeInputValue(remaining, "25");
      remove.click();
    });
    expect(container.querySelector('input[aria-label="Mechanical load 1 x"]')).toBe(remaining);
    expect(document.activeElement).toBe(remaining);
    expect(remaining.value).toBe("25");
  });

  it("shows the distinct strain and stress shear orders and edits stress in pascals", async () => {
    const patches: JsonValue[][] = [];
    const loads: JsonValue[] = [
      { kind: "prescribed_strain", strain: [0, 0, 0, 1e-4, 0, 0] },
      { kind: "prescribed_stress", stress: [0, 0, 0, 1e6, 0, 0] },
    ];
    await act(async () => root.render(
      <MechanicalLoadsSection
        loads={loads}
        onPatch={(mergePatch) => patches.push(mergePatch.mechanical_loads as JsonValue[])}
      />,
    ));

    expect(container.textContent).toContain("2 εyz [1]");
    expect(container.textContent).toContain("σyz [Pa]");
    const stressYz = container.querySelector<HTMLInputElement>('input[aria-label="Mechanical load 2 yz"]');
    expect(stressYz).not.toBeNull();
    await act(async () => {
      stressYz!.focus();
      setNativeInputValue(stressYz!, "2500000");
      stressYz!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(patches.at(-1)?.[1]).toEqual({ kind: "prescribed_stress", stress: [0, 0, 0, 2500000, 0, 0] });
  });
});
