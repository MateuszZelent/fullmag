"use client";

import { CopyPlus, Cpu } from "lucide-react";

import {
  ELASTIC_KINEMATICS_LABELS,
  ELASTIC_SYMMETRIES,
  ELASTIC_SYMMETRY_LABELS,
  ELASTIC_SYMMETRY_OPTION_LABELS,
  FINITE_STRAIN_CONSTITUTIVE_MODEL_LABELS,
  FINITE_STRAIN_SPECTRAL_COMPATIBILITY_NOTE,
  type ElasticKinematicsKind,
  type FiniteStrainConstitutiveModelKind,
  type MaterialElasticSymmetry,
} from "@/shared/domain/material/materialLibrary";
import { Button } from "@/shared/ui/Button";
import {
  CrystalOrientationEditor,
  IncompressibleMechanicsStatusBadge,
  MechanicalDampingEditor,
  ShapeNormalVectorEditor,
  Voigt21MatrixEditor,
} from "@/shared/ui/material";
import { PiezoelectricModuleCard } from "../physics/PiezoelectricModuleCard";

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
  computeEffectivePoissonRatioForDraft,
  draftToMaterialMechanicalDamping,
  draftToStiffness6x6,
  patchDraftFromMechanicalDamping,
  type UnifiedObjectMaterialDraft,
  validateDraftBornStability,
  validateDraftCrystalOrientation,
  validateDraftFiniteStrainCompatibility,
  validateDraftMechanicalDamping,
  validateDraftPiezoelectricModule,
  validateDraftShapeNormal,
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
 * "Electrical, mechanical & magnetoelastic" for magnetic/conducting bodies),
 * exposing all 7 crystal symmetries, Voigt-21 stiffness editor, SO(3) crystal
 * orientation editor, and all 5 v2 mechanical damping models.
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
          validateMagnetoelasticSymmetryCompatibility(v, d.magnetoelasticKind, d) ??
          validateDraftFiniteStrainCompatibility({
            ...d,
            elasticSymmetry: v as MaterialElasticSymmetry,
          }),
        options: ELASTIC_SYMMETRIES.map((sym) => ({
          value: sym,
          label: ELASTIC_SYMMETRY_OPTION_LABELS[sym],
        })),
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
        showWhen: (d) =>
          hasActiveElasticity(d) &&
          d.elasticSymmetry !== "isotropic" &&
          d.elasticSymmetry !== "anisotropic",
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
        showWhen: (d) =>
          hasActiveElasticity(d) &&
          d.elasticSymmetry !== "isotropic" &&
          d.elasticSymmetry !== "anisotropic",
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
        showWhen: (d) =>
          hasActiveElasticity(d) &&
          d.elasticSymmetry !== "isotropic" &&
          d.elasticSymmetry !== "anisotropic",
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
          (d.elasticSymmetry === "hexagonal" ||
            d.elasticSymmetry === "trigonal_3m" ||
            d.elasticSymmetry === "tetragonal_4mmm" ||
            d.elasticSymmetry === "orthorhombic"),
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
          (d.elasticSymmetry === "hexagonal" ||
            d.elasticSymmetry === "trigonal_3m" ||
            d.elasticSymmetry === "tetragonal_4mmm" ||
            d.elasticSymmetry === "orthorhombic"),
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
        key: "c66",
        type: "quantity",
        label: "Shear stiffness C66",
        symbol: (
          <>
            C<sub>66</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        min: 0,
        minExclusive: true,
        showWhen: (d) =>
          hasActiveElasticity(d) &&
          (d.elasticSymmetry === "tetragonal_4mmm" || d.elasticSymmetry === "orthorhombic"),
        validate: (v, d) => validateDraftBornStability({ ...d, c66: v }),
      },
      {
        key: "c22",
        type: "quantity",
        label: "Orthorhombic stiffness C22",
        symbol: (
          <>
            C<sub>22</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        min: 0,
        minExclusive: true,
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry === "orthorhombic",
        validate: (v, d) => validateDraftBornStability({ ...d, c22: v }),
      },
      {
        key: "c23",
        type: "quantity",
        label: "Orthorhombic stiffness C23",
        symbol: (
          <>
            C<sub>23</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry === "orthorhombic",
        validate: (v, d) => validateDraftBornStability({ ...d, c23: v }),
      },
      {
        key: "c55",
        type: "quantity",
        label: "Shear stiffness C55",
        symbol: (
          <>
            C<sub>55</sub>
          </>
        ),
        units: ELASTIC_MODULUS_UNITS,
        defaultDisplayUnit: "GPa",
        min: 0,
        minExclusive: true,
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry === "orthorhombic",
        validate: (v, d) => validateDraftBornStability({ ...d, c55: v }),
      },
      {
        key: "voigt21Pa",
        type: "custom",
        wide: true,
        label: "Voigt-21 stiffness tensor",
        showWhen: (d) => hasActiveElasticity(d) && d.elasticSymmetry === "anisotropic",
        validate: (_v, d) => validateDraftBornStability(d),
        render: (ctx) => (
          <Voigt21MatrixEditor
            mode="stiffness"
            value={ctx.draft.voigt21Pa}
            onChange={(next) => ctx.setField("voigt21Pa", next)}
          />
        ),
      },
      {
        type: "readonly",
        label: "Born elastic stability",
        showWhen: hasActiveElasticity,
        format: (d) => validateDraftBornStability(d) ?? "Stable (SPD)",
      },
      {
        type: "custom",
        wide: true,
        label: "Near-incompressible mixed formulation",
        showWhen: (d) =>
          hasActiveElasticity(d) &&
          validateDraftBornStability(d) === null &&
          computeEffectivePoissonRatioForDraft(d) !== null,
        render: (ctx) => (
          <IncompressibleMechanicsStatusBadge
            nuEff={computeEffectivePoissonRatioForDraft(ctx.draft)}
          />
        ),
      },
      {
        key: "crystalRotationSo3",
        type: "custom",
        wide: true,
        label: "Crystal orientation",
        showWhen: hasActiveElasticity,
        validate: (_v, d) => validateDraftCrystalOrientation(d),
        render: (ctx) => (
          <CrystalOrientationEditor
            value={ctx.draft.crystalRotationSo3}
            onChange={(next) => ctx.setField("crystalRotationSo3", next)}
          />
        ),
      },
      {
        key: "mechanicalDampingEta",
        type: "custom",
        wide: true,
        label: "Mechanical damping",
        showWhen: hasActiveElasticity,
        validate: (_v, d) => validateDraftMechanicalDamping(d),
        render: (ctx) => (
          <MechanicalDampingEditor
            stiffness6x6={draftToStiffness6x6(ctx.draft)}
            value={draftToMaterialMechanicalDamping(ctx.draft)}
            onChange={(next) =>
              ctx.patchDraft(patchDraftFromMechanicalDamping(next, ctx.draft))
            }
          />
        ),
      },
      {
        key: "elasticKinematics",
        type: "select",
        label: "Strain kinematics",
        showWhen: hasActiveElasticity,
        validate: (v, d) =>
          validateDraftFiniteStrainCompatibility({
            ...d,
            elasticKinematics: v as ElasticKinematicsKind,
          }),
        options: [
          { value: "small_strain", label: ELASTIC_KINEMATICS_LABELS.small_strain },
          { value: "green_lagrange", label: ELASTIC_KINEMATICS_LABELS.green_lagrange },
        ],
      },
      {
        key: "finiteStrainConstitutiveModel",
        type: "select",
        label: "Hyperelastic constitutive law",
        showWhen: (d) => hasActiveElasticity(d) && d.elasticKinematics === "green_lagrange",
        validate: (v, d) =>
          validateDraftFiniteStrainCompatibility({
            ...d,
            finiteStrainConstitutiveModel: v as FiniteStrainConstitutiveModelKind,
          }),
        options: [
          {
            value: "saint_venant_kirchhoff",
            label: FINITE_STRAIN_CONSTITUTIVE_MODEL_LABELS.saint_venant_kirchhoff,
          },
          {
            value: "neo_hookean",
            label: FINITE_STRAIN_CONSTITUTIVE_MODEL_LABELS.neo_hookean,
          },
        ],
      },
      {
        type: "custom",
        wide: true,
        showWhen: (d) => hasActiveElasticity(d) && d.elasticKinematics === "green_lagrange",
        render: () => (
          <p
            className="rounded-[var(--fm-radius-sm)] border border-[var(--fm-border)] bg-[var(--fm-surface-1)] px-2.5 py-1.5 text-xs text-[var(--fm-text-muted)]"
            data-testid="material-finite-strain-note"
          >
            {FINITE_STRAIN_SPECTRAL_COMPATIBILITY_NOTE}
          </p>
        ),
      },
      {
        key: "piezoelectricEnabled",
        type: "switch",
        label: "Enable coupled piezoelectricity",
        structural: true,
        showWhen: hasActiveElasticity,
        validate: (v, d) =>
          validateDraftPiezoelectricModule({ ...d, piezoelectricEnabled: v }),
      },
      {
        key: "piezoEVoigtCPerM2",
        type: "custom",
        wide: true,
        label: "Piezoelectric tensors & presets",
        showWhen: (d) => hasActiveElasticity(d) && d.piezoelectricEnabled,
        validate: (_v, d) => validateDraftPiezoelectricModule(d),
        render: (ctx) => (
          <PiezoelectricModuleCard
            value={{
              eVoigtCPerM2: ctx.draft.piezoEVoigtCPerM2,
              epsilonSUpperFPerM: ctx.draft.piezoEpsilonSUpperFPerM,
              freeChargeDensityCPerM3: ctx.draft.piezoFreeChargeDensityCPerM3,
              crystalRotationSo3: ctx.draft.piezoCrystalRotationSo3,
            }}
            onChange={(patch) => {
              ctx.patchDraft({
                ...(patch.eVoigtCPerM2 !== undefined
                  ? { piezoEVoigtCPerM2: patch.eVoigtCPerM2 }
                  : {}),
                ...(patch.epsilonSUpperFPerM !== undefined
                  ? { piezoEpsilonSUpperFPerM: patch.epsilonSUpperFPerM }
                  : {}),
                ...(patch.freeChargeDensityCPerM3 !== undefined
                  ? { piezoFreeChargeDensityCPerM3: patch.freeChargeDensityCPerM3 }
                  : {}),
                ...(patch.crystalRotationSo3 !== undefined
                  ? { piezoCrystalRotationSo3: patch.crystalRotationSo3 }
                  : {}),
              });
            }}
            onSelectPreset={(preset) => {
              const comp = preset.elasticCompanion;
              ctx.patchDraft({
                density: comp.densityKgM3,
                elasticSymmetry: comp.symmetry,
                c11: comp.c11Pa,
                c12: comp.c12Pa,
                c13: comp.c13Pa,
                ...(comp.c14Pa !== undefined ? { c14: comp.c14Pa } : {}),
                c33: comp.c33Pa,
                c44: comp.c44Pa,
                crystalRotationSo3: preset.crystalRotationSo3
                  ? [
                      [...preset.crystalRotationSo3[0]] as [number, number, number],
                      [...preset.crystalRotationSo3[1]] as [number, number, number],
                      [...preset.crystalRotationSo3[2]] as [number, number, number],
                    ]
                  : null,
              });
            }}
          />
        ),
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
      {
        key: "includeBarnettGyromagnetic",
        type: "switch",
        label: "Barnett gyromagnetic & Einstein-de Haas",
        showWhen: (d) => d.isMagneticBody && d.magnetoelasticEnabled,
      },
      {
        key: "includeShapeRotation",
        type: "switch",
        label: "Nanson surface-tilt shape anisotropy",
        showWhen: (d) => d.isMagneticBody && d.magnetoelasticEnabled,
      },
      {
        key: "shapeNormal",
        type: "custom",
        wide: true,
        label: "Surface normal n\u2080",
        showWhen: (d) =>
          d.isMagneticBody && d.magnetoelasticEnabled && d.includeShapeRotation,
        validate: (_v, d) => validateDraftShapeNormal(d),
        render: (ctx) => (
          <ShapeNormalVectorEditor
            active={ctx.draft.includeShapeRotation}
            value={ctx.draft.shapeNormal}
            onChange={(next) => ctx.setField("shapeNormal", next)}
          />
        ),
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
