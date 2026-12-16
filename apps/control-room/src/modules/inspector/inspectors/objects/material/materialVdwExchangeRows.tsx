"use client";

import {
  EXCHANGE_UNITS,
  TEMPERATURE_UNITS,
} from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorRowSpec } from "../../../template";
import type { UnifiedObjectMaterialDraft } from "./materialShared";

export function buildMaterialVdwExchangeAndCurieRows(): readonly InspectorRowSpec<UnifiedObjectMaterialDraft>[] {
  return [
    {
      key: "aPerpSet",
      type: "switch",
      label: "Anisotropic vdW interlayer exchange (A_perp)",
      hint: "Off = isotropic exchange (A_⊥ = A_∥). Enable for layered van der Waals magnets such as Cr2Ge2Te6.",
      structural: true,
    },
    {
      key: "aPerp",
      type: "quantity",
      label: "Interlayer exchange stiffness",
      symbol: (
        <>
          A<sub>&perp;</sub>
        </>
      ),
      symbolInfo: {
        name: "Out-of-plane / interlayer exchange stiffness",
        definition:
          "Transverse exchange stiffness along local shell normal n̂ for layered van der Waals ferromagnets.",
        siUnit: "J/m",
        typicalRange: "Cr2Ge2Te6 ≈ 0.05–0.3 pJ/m (A_∥/A_⊥ ≈ 10–30)",
      },
      units: EXCHANGE_UNITS,
      defaultDisplayUnit: "pJ/m",
      min: 0,
      showWhen: (d) => d.aPerpSet,
      validate: (v, d) =>
        d.aPerpSet && v < 0 ? "A_perp must be non-negative (>= 0 J/m)." : null,
    },
    {
      type: "readonly",
      label: "Exchange anisotropy ratio",
      symbol: (
        <>
          A<sub>&parallel;</sub> / A<sub>&perp;</sub>
        </>
      ),
      mono: true,
      showWhen: (d) => d.aPerpSet,
      format: (d) => {
        if (!d.aexSet || d.aex <= 0) return "Requires Aex > 0";
        if (d.aPerp <= 0) return "\u221e (decoupled 2D layers)";
        return `${Number((d.aex / d.aPerp).toPrecision(4))}\u00d7`;
      },
    },
    {
      key: "tcSet",
      type: "switch",
      label: "Specify Curie temperature (Tc)",
      hint: "Reference Curie temperature for strain-thermodynamic scaling and LLB finite-temperature dynamics.",
      structural: true,
    },
    {
      key: "tc",
      type: "quantity",
      label: "Curie temperature",
      symbol: (
        <>
          T<sub>c</sub>
        </>
      ),
      symbolInfo: {
        name: "Ferromagnetic Curie temperature",
        definition:
          "Critical temperature above which spontaneous magnetization vanishes (paramagnetic phase).",
        siUnit: "K",
        typicalRange: "Cr2Ge2Te6 ≈ 61 K, Fe3GeTe2 ≈ 220 K, YIG ≈ 560 K",
      },
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d) => d.tcSet,
      validate: (v, d) =>
        d.tcSet && v <= 0 ? "Curie temperature Tc must be strictly positive (> 0 K)." : null,
    },
  ];
}
