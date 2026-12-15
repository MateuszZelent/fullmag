// @vitest-environment jsdom
import { act, useState } from "react";
import type { ComponentProps, ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { JsonObject } from "@/kernel/api/apiTypes";

import { stageMechanicsValues, type MechanicalStage } from "../../../panels/stageMechanics";
import { StageMechanicsEditor } from "./StageMechanicsEditor";

vi.mock("@/shared/ui/Select", async () => {
  const React = await import("react");
  const SelectContext = React.createContext<{
    value?: string;
    onValueChange?: (next: string) => void;
  }>({});
  return {
    Select: ({ children, value, onValueChange }: {
      children?: ReactNode;
      value?: string;
      onValueChange?: (next: string) => void;
    }) => (
      <SelectContext.Provider value={{ value, onValueChange }}>
        <div>{children}</div>
      </SelectContext.Provider>
    ),
    SelectContent: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    SelectItem: ({ children, value, disabled }: {
      children?: ReactNode;
      value: string;
      disabled?: boolean;
    }) => {
      const context = React.useContext(SelectContext);
      return (
        <button data-select-value={value} disabled={disabled} role="option" type="button"
          aria-selected={context.value === value} onClick={() => context.onValueChange?.(value)}>
          {children}
        </button>
      );
    },
    SelectTrigger: ({ children, ...props }: ComponentProps<"button">) => (
      <button type="button" {...props}>{children}</button>
    ),
    SelectValue: () => {
      const context = React.useContext(SelectContext);
      return <span>{context.value ?? ""}</span>;
    },
  };
});

let root: Root;
let host: HTMLDivElement;

function Fixture({ kind, initial, backend = "fdm" }: {
  kind: MechanicalStage;
  initial: JsonObject;
  backend?: string;
}) {
  const [values, setValues] = useState(initial);
  return (
    <>
      <StageMechanicsEditor backend={backend} kind={kind} values={values} onChange={setValues} />
      <output>{JSON.stringify(stageMechanicsValues({ kind, preservedMechanics: values }, backend))}</output>
    </>
  );
}

function output() {
  return JSON.parse(host.querySelector("output")!.textContent ?? "{}");
}

function change(label: string, value: string) {
  const input = host.querySelector<HTMLInputElement>('input[aria-label="' + label + '"]')!;
  expect(input).not.toBeNull();
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function choose(label: string, value: string) {
  const trigger = host.querySelector<HTMLButtonElement>('button[aria-label="' + label + '"]');
  expect(trigger).not.toBeNull();
  const option = host.querySelector<HTMLButtonElement>('button[role="option"][data-select-value="' + value + '"]');
  expect(option).not.toBeNull();
  act(() => option!.click());
}

describe("Mechanics section", () => {
  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  });

  it("edits a nested Run time step without duplicating keys or touching fallback fields", () => {
    const initial = {
      mechanics: { kind: "elastodynamics", mechanical_dt: 1e-14, future: 4 },
      mechanical_scheme: "implicit_hht", kinematics: "green_lagrange",
    };
    act(() => root.render(<Fixture kind="run" initial={initial} />));
    change("Mechanical time step (s)", "20 fs");
    change("Load increments", "4");
    expect(output()).toEqual({
      ...initial, mechanics: { ...initial.mechanics, mechanical_dt: expect.closeTo(2e-14, 25) }, load_steps: 4,
    });
    expect(initial.mechanics.mechanical_dt).toBe(1e-14);
  });

  it("edits the authoritative nested values even when the export also has a stale flat copy", () => {
    const initial = {
      mechanics: { kind: "elastodynamics", mechanical_dt: 1e-14, scheme: "implicit_hht",
        kinematics: "green_lagrange", load_steps: 3, future: 4 },
      mechanical_dt: 8e-14,
    };
    act(() => root.render(<Fixture kind="run" initial={initial} />));
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Mechanical time step (s)"]')!;
    expect(Number(input.value)).toBe(1e-14);
    change("Mechanical time step (s)", "15 fs");
    change("Load increments", "5");
    expect(output().mechanics).toMatchObject({ mechanical_dt: expect.closeTo(15e-15, 25), load_steps: 5, future: 4 });
    expect(output().mechanical_dt).toBeCloseTo(15e-15, 25);
    change("Mechanical time step (s)", "");
    expect(output().mechanics.mechanical_dt).toBeNull();
    expect(output().mechanical_dt).toBeNull();
  });

  it("distinguishes an explicit zero Newton tolerance from the default", () => {
    const initial = { mechanics: "quasistatic", kinematics: "green_lagrange" };
    act(() => root.render(<Fixture kind="relax" initial={initial} />));
    change("Newton absolute tolerance", "0");
    expect(output().newton_atol).toBe(0);
    expect(host.textContent).toContain("relative tolerance");
    expect(host.textContent).toContain("force residual in N");
    expect(host.textContent).toContain("cell area");
    change("Newton absolute tolerance", "");
    expect(output().newton_atol).toBeNull();
  });

  it("shows a dimensionless elastic tolerance without a dynamical step on Relax", () => {
    act(() => root.render(<Fixture kind="relax" initial={{ mechanics: "quasistatic" }} />));
    change("Elastic relative tolerance", "3e-12");
    expect(output().elastic_rtol).toBe(3e-12);
    expect(host.textContent).not.toContain("Mechanical time step");
  });

  it.each(["auto", "generalized_alpha"])(
    "retains an explicit FEM spectral radius of zero for %s and clears both copies when emptied",
    (scheme) => {
      const initial = {
        mechanics: { kind: "elastodynamics", scheme, rho_inf: 0.6, future: 4 },
        mechanical_scheme: scheme, rho_inf: 0.4,
      };
      act(() => root.render(<Fixture kind="run" backend="fem" initial={initial} />));
      const input = host.querySelector<HTMLInputElement>('input[aria-label="High-frequency spectral radius ρ∞ [0–1]"]')!;
      expect(input.value).toBe("0.6");
      expect(host.textContent).toContain("backend default 0.8");
      change("High-frequency spectral radius ρ∞ [0–1]", "0");
      expect(output().mechanics.rho_inf).toBe(0);
      expect(output().rho_inf).toBe(0);
      change("High-frequency spectral radius ρ∞ [0–1]", "");
      expect(output().mechanics).toEqual({ kind: "elastodynamics", scheme, future: 4 });
      expect(output()).not.toHaveProperty("rho_inf");
    },
  );

  it("hides and removes the FEM spectral radius for central difference", () => {
    act(() => root.render(<Fixture kind="run" backend="fem" initial={{
      mechanics: { kind: "elastodynamics", scheme: "central_difference", rho_inf: 0.7 },
      mechanical_scheme: "central_difference", rho_inf: 0.7,
    }} />));
    expect(host.querySelector('input[aria-label="High-frequency spectral radius ρ∞ [0–1]"]')).toBeNull();
    expect(output()).not.toHaveProperty("rho_inf");
    expect(output().mechanics).not.toHaveProperty("rho_inf");
  });

  it("accepts imported Verlet as a FEM central difference scheme without changing its spelling", () => {
    act(() => root.render(<Fixture kind="run" backend="fem" initial={{
      mechanics: "elastodynamics", mechanical_scheme: "verlet",
    }} />));
    expect(output().mechanical_scheme).toBe("verlet");
    expect(host.querySelector('button[aria-label="Time integration"]')?.textContent).toContain("central_difference");
    expect(host.textContent).not.toContain("Mechanical layout");
  });

  it("makes an imported FEM spectral radius editable under automatic backend selection", () => {
    act(() => root.render(<Fixture kind="run" backend="auto" initial={{
      mechanics: { kind: "elastodynamics", scheme: "auto", rho_inf: 0.6 },
    }} />));
    expect(host.textContent).toContain("requires FEM");
    expect(host.querySelector('button[aria-label="Mechanical layout"]')).toBeNull();
    change("High-frequency spectral radius ρ∞ [0–1]", "");
    expect(output().mechanics).not.toHaveProperty("rho_inf");
    expect(host.querySelector('button[aria-label="Mechanical layout"]')).not.toBeNull();
  });

  it.each(["none", "prescribed_strain"])("clears Lebedev when switching to %s", (model) => {
    act(() => root.render(<Fixture kind="run" initial={{
      mechanics: "quasistatic", mechanical_layout: "lebedev_4grid",
    }} />));
    choose("Mechanical model", model);
    expect(output()).not.toHaveProperty("mechanical_layout");
    expect(host.querySelector('button[aria-label="Mechanical layout"]')).toBeNull();
  });

  it("validates the FEM spectral radius range", () => {
    expect(() => stageMechanicsValues({
      kind: "run", preservedMechanics: { mechanics: "elastodynamics", rho_inf: 1.01 },
    }, "fem")).toThrow("rho_inf must lie between 0 and 1.");
  });

  it("preserves a legacy Picard iteration limit without exposing a control for it", () => {
    const saved = stageMechanicsValues({ kind: "run", rawStage: {
      mechanics: "quasistatic", max_picard_iterations: 31,
    } });
    expect(saved.max_picard_iterations).toBe(31);
    act(() => root.render(<Fixture kind="run" initial={saved} />));
    expect(host.textContent).not.toContain("Picard");
  });

  it("warns that FEM Green-Lagrange kinematics cannot be magnetoelastically coupled", () => {
    act(() => root.render(<Fixture kind="run" backend="fem" initial={{
      mechanics: "quasistatic", kinematics: "green_lagrange",
    }} />));
    expect(host.textContent).toContain("FEM does not support magnetoelastic coupling with this kinematics.");
  });

  it("canonicalizes the Lebedev import alias and removes all copies for the default layout", () => {
    const initial = {
      mechanics: { kind: "quasistatic_elasticity", mechanical_layout: "lebedev", future: 4 },
      mechanical_layout: "lebedev",
    };
    act(() => root.render(<Fixture kind="run" initial={initial} />));
    expect(output().mechanics.mechanical_layout).toBe("lebedev_4grid");
    expect(output().mechanical_layout).toBe("lebedev_4grid");
    expect(host.querySelector<HTMLButtonElement>('button[aria-label="Mechanical layout"]')!.textContent)
      .toContain("lebedev_4grid");
    expect(host.textContent).toContain("reference FDM CPU");
    expect(host.textContent).toContain("not FDM GPU or native HPC");
    expect(host.textContent).toContain("3D");
    expect(host.textContent).toContain("Verlet");
    expect(host.textContent).toContain("elastic ABL");
    choose("Mechanical layout", "default");
    expect(output().mechanics).toEqual({ kind: "quasistatic_elasticity", future: 4 });
    expect(output()).not.toHaveProperty("mechanical_layout");
  });

  it("keeps nested metadata while switching mode and clears stale dynamic settings", () => {
    act(() => root.render(<Fixture kind="run" initial={{
      mechanics: {
        kind: "elastodynamics", scheme: "auto", mechanical_dt: 1e-14, rho_inf: 0.4,
        mechanical_layout: "lebedev", max_picard_iterations: 31, future: 4,
      },
    }} />));
    choose("Mechanical model", "quasistatic");
    expect(output().mechanics).toEqual({
      kind: "quasistatic_elasticity", mechanical_layout: "lebedev_4grid",
      max_picard_iterations: 31, future: 4,
    });
    expect(output()).not.toHaveProperty("mechanical_dt");
    expect(output()).not.toHaveProperty("mechanical_scheme");
    expect(output()).not.toHaveProperty("rho_inf");
  });

  it.each(["eigenmodes", "frequency_response"] as const)("keeps %s magnetic damping independent", (kind) => {
    const prefix = kind === "eigenmodes" ? "eigen_" : "frequency_";
    const initial = {
      [prefix + "include_mechanics"]: true, [prefix + "mechanical_damping_policy"]: "include",
      [prefix + "equilibrium_mechanics"]: { u0_tensor_id: "u.bin", elastic_residual_norm: 1e-12 },
    };
    act(() => root.render(<Fixture kind={kind} initial={initial} />));
    change("Displacement SHA-256 (optional)", "ab".repeat(32));
    expect(output()[prefix + "equilibrium_mechanics"].u0_sha256).toBe("ab".repeat(32));
    act(() => host.querySelector<HTMLButtonElement>('[role="switch"]')!.click());
    expect(output()).toEqual({ [prefix + "include_mechanics"]: false });
    expect(host.textContent).not.toContain("Measured elastic residual");
  });
});
