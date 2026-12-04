// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  DEFAULT_VISCOSITY_VOIGT_21_PA_S,
  DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA,
  ElasticityModuleCard,
  type ElasticityModuleCardValue,
} from "./ElasticityModuleCard";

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

function makeCardValue(
  overrides: Partial<ElasticityModuleCardValue> = {},
): ElasticityModuleCardValue {
  return {
    symmetry: "anisotropic_voigt_21",
    densityKgM3: 5170,
    lambdaPa: 107.7e9,
    muPa: 76.4e9,
    c11: 269e9,
    c12: 107.7e9,
    c13: 107.7e9,
    c14: 0,
    c22: 269e9,
    c23: 107.7e9,
    c33: 269e9,
    c44: 76.4e9,
    c55: 76.4e9,
    c66: 76.4e9,
    upperTrianglePa: [...DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA],
    dampingKind: "kelvin_voigt",
    rayleighAlphaPerS: 0,
    rayleighBetaS: 0,
    massProportionalEtaPerS: 0,
    kelvinVoigtViscosityPaS: [...DEFAULT_VISCOSITY_VOIGT_21_PA_S],
    thermalBathEnabled: false,
    ...overrides,
  };
}

describe("ElasticityModuleCard CSV interactive editing (Fix Round 2 #2)", () => {
  it("preserves partial edits ('107.', '-', '1e-', 20 tokens) without snapping back and commits valid 21-token edits cleanly", async () => {
    const committedPatches: Partial<ElasticityModuleCardValue>[] = [];

    function Harness() {
      const [val, setVal] = useState<ElasticityModuleCardValue>(() =>
        makeCardValue(),
      );
      return (
        <ElasticityModuleCard
          value={val}
          onChange={(patch) => {
            committedPatches.push(patch);
            setVal((prev) => ({ ...prev, ...patch }));
          }}
        />
      );
    }

    await act(async () => {
      root.render(<Harness />);
    });

    const voigtInput = container.querySelector<HTMLInputElement>(
      'input[aria-label="Voigt 21 upper triangle GPa"]',
    );
    const viscInput = container.querySelector<HTMLInputElement>(
      'input[aria-label="Kelvin-Voigt viscosity upper triangle Pa*s"]',
    );
    expect(voigtInput).not.toBeNull();
    expect(viscInput).not.toBeNull();

    const baseTokens = DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA.map((v) =>
      String(Number(v / 1e9)),
    );

    // 1. Trailing decimal point "107." stays intact without snapping back
    const withTrailingDot = [...baseTokens];
    withTrailingDot[1] = "107.";
    const dotCsv = withTrailingDot.join(", ");
    await act(async () => {
      setNativeInputValue(voigtInput!, dotCsv);
    });
    expect(voigtInput!.value).toBe(dotCsv);

    // 2. Partial minus sign "-" stays editable, does NOT commit, and shows inline error
    const countBeforeMinus = committedPatches.length;
    const withMinus = [...baseTokens];
    withMinus[1] = "-";
    const minusCsv = withMinus.join(", ");
    await act(async () => {
      setNativeInputValue(voigtInput!, minusCsv);
    });
    expect(voigtInput!.value).toBe(minusCsv);
    expect(voigtInput!.getAttribute("aria-invalid")).toBe("true");
    expect(committedPatches.length).toBe(countBeforeMinus);

    // 3. Partial exponent "1e-" stays editable and does NOT commit
    const withPartialExp = [...baseTokens];
    withPartialExp[1] = "1e-";
    const expCsv = withPartialExp.join(", ");
    await act(async () => {
      setNativeInputValue(voigtInput!, expCsv);
    });
    expect(voigtInput!.value).toBe(expCsv);
    expect(voigtInput!.getAttribute("aria-invalid")).toBe("true");
    expect(committedPatches.length).toBe(countBeforeMinus);

    // 4. 20 tokens (deleted one entry) stays editable, does NOT commit, reports count=20
    const twentyCsv = baseTokens.slice(0, 20).join(", ");
    await act(async () => {
      setNativeInputValue(voigtInput!, twentyCsv);
    });
    expect(voigtInput!.value).toBe(twentyCsv);
    expect(voigtInput!.getAttribute("aria-invalid")).toBe("true");
    expect(container.textContent).toContain("currently 20");
    expect(committedPatches.length).toBe(countBeforeMinus);

    // 5. Completing 21 valid tokens commits cleanly and clears invalid state
    const updatedTokens = [...baseTokens];
    updatedTokens[0] = "312.5";
    const validCsv = updatedTokens.join(", ");
    await act(async () => {
      setNativeInputValue(voigtInput!, validCsv);
    });
    expect(voigtInput!.value).toBe(validCsv);
    expect(voigtInput!.getAttribute("aria-invalid")).toBe("false");
    expect(committedPatches.length).toBe(countBeforeMinus + 1);
    const lastVoigtPatch = committedPatches[committedPatches.length - 1]!;
    expect(lastVoigtPatch.upperTrianglePa?.[0]).toBeCloseTo(312.5e9, 3);

    // 6. Kelvin-Voigt viscosity input also preserves partial "1e-" then commits valid 21 entries
    const countBeforeVisc = committedPatches.length;
    const viscPartial = Array.from({ length: 21 }, (_, idx) =>
      idx === 0 ? "1e-" : "0",
    ).join(", ");
    await act(async () => {
      setNativeInputValue(viscInput!, viscPartial);
    });
    expect(viscInput!.value).toBe(viscPartial);
    expect(viscInput!.getAttribute("aria-invalid")).toBe("true");
    expect(committedPatches.length).toBe(countBeforeVisc);

    const viscValid = Array.from({ length: 21 }, (_, idx) =>
      idx === 0 ? "0.025" : "0",
    ).join(", ");
    await act(async () => {
      setNativeInputValue(viscInput!, viscValid);
    });
    expect(viscInput!.value).toBe(viscValid);
    expect(viscInput!.getAttribute("aria-invalid")).toBe("false");
    expect(committedPatches.length).toBe(countBeforeVisc + 1);
    expect(
      committedPatches[committedPatches.length - 1]!.kelvinVoigtViscosityPaS?.[0],
    ).toBeCloseTo(0.025, 12);
  });

  it("displays automatic Taylor-Hood P2/P1 / mixed u-p indicator when effective Voigt Poisson ratio nu_eff >= 0.499", async () => {
    const compressible = makeCardValue({
      symmetry: "isotropic",
      lambdaPa: 100e9,
      muPa: 75e9,
    });
    await act(async () => {
      root.render(<ElasticityModuleCard value={compressible} />);
    });
    const compressibleBadge = container.querySelector('[data-testid="incompressible-mechanics-status"]');
    expect(compressibleBadge?.textContent).toContain("Effective Voigt Poisson ratio");
    expect(compressibleBadge?.textContent).not.toContain("Taylor-Hood P2/P1");

    // Isotropic elastomer: nu = lambda / (2*(lambda + mu)) = 499.5 / (2*500) = 0.4995 >= 0.499
    const nearIncompressible = makeCardValue({
      symmetry: "isotropic",
      lambdaPa: 499.5e9,
      muPa: 0.5e9,
    });
    await act(async () => {
      root.render(<ElasticityModuleCard value={nearIncompressible} />);
    });
    const thBadge = container.querySelector('[data-testid="incompressible-mechanics-status"]');
    expect(thBadge?.textContent).toContain("Near-incompressible mixed u–p active");
    expect(thBadge?.textContent).toContain("Taylor-Hood P2/P1 · order 2");
    expect(thBadge?.textContent).toContain("0.49950");
  });
});
