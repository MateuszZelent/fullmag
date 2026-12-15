// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { JsonObject } from "@/kernel/api/apiTypes";

import { stageMechanicsValues, type MechanicalStage } from "../../../panels/stageMechanics";
import { StageMechanicsEditor } from "./StageMechanicsEditor";

let root: Root;
let host: HTMLDivElement;

function Fixture({ kind, initial }: { kind: MechanicalStage; initial: JsonObject }) {
  const [values, setValues] = useState(initial);
  return (
    <>
      <StageMechanicsEditor backend="fdm" kind={kind} values={values} onChange={setValues} />
      <output>{JSON.stringify(stageMechanicsValues({ kind, preservedMechanics: values }))}</output>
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
