"use client";

import { CopyPlus, Cpu } from "lucide-react";

import { ELASTIC_SYMMETRY_LABELS } from "@/shared/domain/material/materialLibrary";
import { Button } from "@/shared/ui/Button";

import {
  CONDUCTIVITY_UNITS,
  DENSITY_UNITS,
  ELASTIC_MODULUS_UNITS,
  MAGNETOELASTIC_B_UNITS,
} from "../../../panels/model-roots/SpecInspectorHost";
import type {
  InspectorActionContext,
  InspectorSectionSpec,
} from "../../../template";
import {
  type UnifiedObjectMaterialDraft,
  validateDraftBornStability,
} from "./materialShared";

function hasActiveElasticity(d: UnifiedObjectMaterialDraft): boolean {
  return (
    d.isElasticSolidBody ||
    (d.isMagneticBody && (d.elasticityEnabled || d.magnetoelasticEnabled))
  );
}

function validateMagnetoelasticSymmetryCompatibility(
  elasticSymmetry: string,
  magnetoelasticKind: string,
  d: Pick<UnifiedObjectMaterialDraft, "isMagneticBody" | "magnetoelasticEnabled">,
): string | null {
  if (
    d.isMagneticBody &&
    d.magnetoelasticEnabled &&
    magnetoelasticKind === "isotropic" &&
    elasticSymmetry !== "isotropic"
  ) {
    return "Isotropic magnetoelastic coupling requires isotropic elastic symmetry.";
  }
  return null;
}

/**
 * Builds Section 5 ("Mechanical & elasticity" for `elastic_solid`, or
 * "Electrical, mechanical & magnetoelastic" for magnetic/conducting bodies).
 */
export function buildElasticAndMagnetoelasticSection(
  baseline: UnifiedObjectMaterialDraft,
  onDuplicateAndUnlink: (
    ctx: InspectorActionContext<UnifiedObjectMaterialDraft>,
  ) => Promise<void>,
): InspectorSectionSpec<UnifiedObjectMaterialDraft> {
  return {
    id: "material-transport-elastic",
    title: baseline.isElasticSolidBody
      ? "Mechanical & elasticity"
      : "Electrical, mechanical & magnetoelastic",
    icon: Cpu,
    defaultOpen: !baseline.isMagneticBody,
    summary: (d) =>
      d.isElasticSolidBody
        ? `\u03c1 = ${d.density} kg/m\u00b3 \u00b7 ${ELASTIC_SYMMETRY_LABELS[d.elasticSymmetry]}`
        : `\u03c3 = ${(d.sigma / 1e6).toFixed(2)} MS/m \u00b7 \u03c1 = ${d.density} kg/m\u00b3`,
    rows: [
      {
        key: "sigma",
        type: "quantity",
        label: "Electrical conductivity",
        symbol: <>&sigma;</>,
        units: CONDUCTIVITY_UNITS,
        defaultDisplayUnit: "MS/m",
        min: 0,
        showWhen: (d) => !d.isElasticSolidBody,
        validate: (v) => (v < 0 ? "Conductivity \u03c3 must be non-negative." : null),
      },
      {
        key: "density",
        type: "quantity",
        label: "Mass density",
        symbol: <>&rho;</>,
        units: DENSITY_UNITS,
        defaultDisplayUnit: "kg/m\u00b3",
        min: 0,
        validate: (v, d) =>
          hasActiveElasticity(d)
            ? v <= 0
              ? "Mass density \u03c1 must be positive (> 0 kg/m\u00b3)."
              : null
            : v < 0
              ? "Mass density \u03c1 must be non-negative."
              : null,
      },
      {
        key: "elasticityEnabled",
        type: "switch",
        label: "Enable elasticity module",
        structural: true,
        showWhen: (d) => d.isMagneticBody,
      },
      {
        key: "magnetoelasticEnabled",
        type: "switch",
        label: "Enable magnetoelastic coupling",
        structural: true,
        showWhen: (d) => d.isMagneticBody,
      },
      {
        key: "elasticSymmetry",
        type: "select",
        label: "Elastic symmetry",
        showWhen: hasActiveElasticity,
        validate: (v, d) =>
          validateMagnetoelasticSymmetryCompatibility(v, d.magnetoelasticKind, d),
        options: [
          { value: "isotropic", label: "Isotropic (E, \u03bd)" },
          { value: "cubic", label: "Cubic (C11, C12, C44)" },
          { value: "hexagonal", label: "Hexagonal (C11, C12, C13, C33, C44)" },
          { value: "trigonal_3m", label: "Trigonal 3m (C11, C12, C13, C14, C33, C44)" },
        ],
      },
      {
        key: "youngsModulusPa",
        type: "quantity",
        label: "Young's modulus",
        symbol: <>E</>,
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        min: 0,
        minExclusive: true,
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry === "isotropic",
        validate: (v, d) => validateDraftBornStability({ ...d, youngsModulusPa: v }),
      },
      {
        key: "poissonsRatio",
        type: "number",
        label: "Poisson's ratio",
        symbol: <>&nu;</>,
        step: 0.01,
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry === "isotropic",
        validate: (v, d) => validateDraftBornStability({ ...d, poissonsRatio: v }),
      },
      {
        key: "c11",
        type: "quantity",
        label: "Cubic stiffness C11",
        symbol: (
          <>
            C<sub>11</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        min: 0,
        minExclusive: true,
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry !== "isotropic",
        validate: (v, d) => validateDraftBornStability({ ...d, c11: v }),
      },
      {
        key: "c12",
        type: "quantity",
        label: "Cubic stiffness C12",
        symbol: (
          <>
            C<sub>12</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry !== "isotropic",
        validate: (v, d) => validateDraftBornStability({ ...d, c12: v }),
      },
      {
        key: "c44",
        type: "quantity",
        label: "Shear stiffness C44",
        symbol: (
          <>
            C<sub>44</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        min: 0,
        minExclusive: true,
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry !== "isotropic",
        validate: (v, d) => validateDraftBornStability({ ...d, c44: v }),
      },
      {
        key: "c13",
        type: "quantity",
        label: "Stiffness C13",
        symbol: (
          <>
            C<sub>13</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        showWhen: (d) =>
          hasActiveElasticity(d) &&
          (d.elasticSymmetry === "hexagonal" || d.elasticSymmetry === "trigonal_3m"),
        validate: (v, d) => validateDraftBornStability({ ...d, c13: v }),
      },
      {
        key: "c33",
        type: "quantity",
        label: "Stiffness C33",
        symbol: (
          <>
            C<sub>33</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        min: 0,
        minExclusive: true,
        showWhen: (d) =>
          hasActiveElasticity(d) &&
          (d.elasticSymmetry === "hexagonal" || d.elasticSymmetry === "trigonal_3m"),
        validate: (v, d) => validateDraftBornStability({ ...d, c33: v }),
      },
      {
        key: "c14",
        type: "quantity",
        label: "Trigonal stiffness C14",
        symbol: (
          <>
            C<sub>14</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry === "trigonal_3m",
        validate: (v, d) => validateDraftBornStability({ ...d, c14: v }),
      },
      {
        key: "mechanicalDampingEta",
        type: "number",
        label: "Mechanical damping \u03b7 (s\u207b\u00b9)",
        min: 0,
        step: 100,
        showWhen: hasActiveElasticity,
        validate: (v) => (v < 0 ? "Mechanical damping \u03b7 must be non-negative." : null),
      },
      {
        type: "readonly",
        label: "Born elastic stability",
        showWhen: hasActiveElasticity,
        format: (d) => validateDraftBornStability(d) ?? "Stable (SPD)",
      },
      {
        key: "magnetoelasticKind",
        type: "select",
        label: "Magnetoelastic coupling law",
        showWhen: (d) => d.isMagneticBody && d.magnetoelasticEnabled,
        validate: (v, d) =>
          validateMagnetoelasticSymmetryCompatibility(d.elasticSymmetry, v, d),
        options: [
          { value: "isotropic", label: "Isotropic (\u03bb_s)" },
          { value: "cubic", label: "Cubic (B1, B2)" },
          { value: "hexagonal", label: "Hexagonal (B1\u2013B4)" },
        ],
      },
      {
        key: "lambdaS",
        type: "number",
        label: "Saturation magnetostriction \u03bb_s",
        step: 1e-6,
        showWhen: (d) =>
          d.isMagneticBody &&
          d.magnetoelasticEnabled &&
          d.magnetoelasticKind === "isotropic",
      },
      {
        key: "b1",
        type: "quantity",
        label: "Longitudinal coupling constant",
        symbol: (
          <>
            B<sub>1</sub>
          </>
        ),
        units: MAGNETOELASTIC_B_UNITS,
        defaultDisplayUnit: "MJ/m\u00b3",
        showWhen: (d) =>
          d.isMagneticBody &&
          d.magnetoelasticEnabled &&
          (d.magnetoelasticKind === "cubic" || d.magnetoelasticKind === "hexagonal"),
      },
      {
        key: "b2",
        type: "quantity",
        label: "Shear coupling constant",
        symbol: (
          <>
            B<sub>2</sub>
          </>
        ),
        units: MAGNETOELASTIC_B_UNITS,
        defaultDisplayUnit: "MJ/m\u00b3",
        showWhen: (d) =>
          d.isMagneticBody &&
          d.magnetoelasticEnabled &&
          (d.magnetoelasticKind === "cubic" || d.magnetoelasticKind === "hexagonal"),
      },
      {
        key: "b3",
        type: "quantity",
        label: "Hexagonal coupling constant B3",
        symbol: (
          <>
            B<sub>3</sub>
          </>
        ),
        units: MAGNETOELASTIC_B_UNITS,
        defaultDisplayUnit: "MJ/m\u00b3",
        showWhen: (d) =>
          d.isMagneticBody &&
          d.magnetoelasticEnabled &&
          d.magnetoelasticKind === "hexagonal",
      },
      {
        key: "b4",
        type: "quantity",
        label: "Hexagonal coupling constant B4",
        symbol: (
          <>
            B<sub>4</sub>
          </>
        ),
        units: MAGNETOELASTIC_B_UNITS,
        defaultDisplayUnit: "MJ/m\u00b3",
        showWhen: (d) =>
          d.isMagneticBody &&
          d.magnetoelasticEnabled &&
          d.magnetoelasticKind === "hexagonal",
      },
      {
        key: "anisotropyReference",
        type: "select",
        label: "Anisotropy reference",
        showWhen: (d) => d.isMagneticBody && d.magnetoelasticEnabled,
        options: [
          { value: "stress_free", label: "Stress-free" },
          { value: "clamped", label: "Clamped" },
        ],
      },
      {
        key: "includeLatticeRotation",
        type: "switch",
        label: "Include lattice rotation (\u03c9_rot)",
        showWhen: (d) => d.isMagneticBody && d.magnetoelasticEnabled,
      },
    ],
    footer: (ctx) =>
      ctx.draft.sharedWithObjects.length > 1 && ctx.draft.materialId ? (
        <Button
          size="sm"
          type="button"
          variant="secondary"
          onClick={() => void onDuplicateAndUnlink(ctx)}
        >
          <CopyPlus aria-hidden="true" size={12} />
          <span>Duplicate &amp; Unlink Shared Material</span>
        </Button>
      ) : null,
  };
}
