"use client";

import type { JsonObject } from "@/kernel/api/apiTypes";

import { TEMPERATURE_UNITS } from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorRowSpec } from "../../../template";
import {
  formatCurvilinearScalarSampledSummary,
  SCALAR_FIELD_MODE_OPTIONS,
  SCALAR_FUNCTION_FRAME_OPTIONS,
} from "../curvilinearScalarField";
import type { PhysicsModuleDraft } from "./physicsShared";

export function buildVdwThermodynamicsAndLlbRows(): readonly InspectorRowSpec<PhysicsModuleDraft>[] {
  return [
    /* Spatial Tc_field & StrainThermodynamicLaw (`study.thermodynamics` + `tc` field) */
    {
      key: "tcMode",
      type: "segmented",
      label: "Curie temperature field",
      symbol: (
        <>
          T<sub>c</sub>(r)
        </>
      ),
      structural: true,
      options: SCALAR_FIELD_MODE_OPTIONS,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.scopeKind === "object",
      hint: "Uniform scalar Tc on assigned material or spatially varying Tc(x, y, z) field in K (e.g. strain-enhanced Tc at wrinkle crest).",
    },
    {
      key: "tcScalar",
      type: "quantity",
      label: "Reference Curie temperature",
      symbol: (
        <>
          T<sub>c</sub>
        </>
      ),
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "uniform",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "uniform" &&
        !(v > 0)
          ? "Curie temperature Tc must be strictly positive (> 0 K)."
          : null,
    },
    {
      key: "tcFrame",
      type: "segmented",
      label: "Tc(r) coordinate frame",
      options: SCALAR_FUNCTION_FRAME_OPTIONS,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "function",
    },
    {
      key: "tcExpr",
      type: "expression",
      label: "Spatial Curie temperature Tc(r) (K)",
      symbol: (
        <>
          T<sub>c</sub>(r)
        </>
      ),
      placeholder: "61.0 + 45.0 * exp(-(x / 120e-9)**2)",
      allowedVariables: ["x", "y", "z"],
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "function",
      validate: (v: string, d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "function" &&
        v.trim().length === 0
          ? "Spatial Tc(r) expression is required."
          : null,
    },
    {
      type: "readonly",
      label: "Authored sampled Tc field",
      mono: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.scopeKind === "object" &&
        d.tcMode === "sampled",
      format: (d: PhysicsModuleDraft) =>
        formatCurvilinearScalarSampledSummary(d.tcSampledField),
    },
    {
      key: "strainLawEnabled",
      type: "switch",
      label: "Enable StrainThermodynamicLaw scaling",
      structural: true,
      hint: "Applies Kuz'min Ms(T/Tc) and power-law A(r,T), K(r,T), D(r,T) renormalization from spatial Tc(r).",
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "thermodynamics",
    },
    {
      key: "strainTc0K",
      type: "quantity",
      label: "Unstrained reference Tc0",
      symbol: (
        <>
          T<sub>c0</sub>
        </>
      ),
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "Reference Tc0 must be strictly positive (> 0 K)." : null,
    },
    {
      key: "strainTemperatureSet",
      type: "switch",
      label: "Specify thermodynamic operating temperature",
      structural: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
    },
    {
      key: "strainTemperatureK",
      type: "quantity",
      label: "Operating temperature T",
      symbol: <>T</>,
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" &&
        d.strainLawEnabled &&
        d.strainTemperatureSet,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && d.strainTemperatureSet && !(v > 0)
          ? "Operating temperature T must be strictly positive (> 0 K)."
          : null,
    },
    {
      key: "strainNuA",
      type: "number",
      label: "Exchange scaling exponent",
      symbol: (
        <>
          &nu;<sub>A</sub>
        </>
      ),
      min: 0.01,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "nu_A must be strictly positive." : null,
    },
    {
      key: "strainNuK",
      type: "number",
      label: "Anisotropy scaling exponent",
      symbol: (
        <>
          &nu;<sub>K</sub>
        </>
      ),
      min: 0.01,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "nu_K must be strictly positive." : null,
    },
    {
      key: "strainNuD",
      type: "number",
      label: "DMI scaling exponent",
      symbol: (
        <>
          &nu;<sub>D</sub>
        </>
      ),
      min: 0.01,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "nu_D must be strictly positive." : null,
    },
    {
      key: "strainKuzminS",
      type: "number",
      label: "Kuz'min shape parameter",
      symbol: <>s</>,
      min: 0.01,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0) ? "Kuz'min s must be strictly positive." : null,
    },
    {
      key: "strainKuzminBeta",
      type: "number",
      label: "Critical exponent",
      symbol: <>&beta;</>,
      min: 0.01,
      max: 0.99,
      step: 0.01,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && !(v > 0 && v < 1)
          ? "Critical exponent beta must lie strictly in (0, 1)."
          : null,
    },
    {
      key: "strainAllowZeroMs",
      type: "switch",
      label: "Permit paramagnetic Ms = 0 subdomains",
      hint: "Allow Ms(r, T) = 0 where T >= Tc(r) without fail-closed rejection (essential for strained wrinkles at 60–90 K).",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
    },
    {
      key: "strainChiPmCurieConstantK",
      type: "number",
      label: "Paramagnetic Curie constant (K)",
      symbol: (
        <>
          C<sub>pm</sub>
        </>
      ),
      min: 0,
      step: 0.1,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "thermodynamics" && d.strainLawEnabled,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.strainLawEnabled && v < 0
          ? "Paramagnetic Curie constant C_pm must be non-negative."
          : null,
    },
    /* Spin Dynamics Equation (`study.dynamics`: LLG vs LLB cleanly separated) */
    {
      key: "dynamicsKind",
      type: "segmented",
      label: "Spin dynamics formulation",
      structural: true,
      options: [
        { value: "llg", label: "LLG (|m| = 1)" },
        { value: "llb", label: "LLB (finite-T |m|)" },
      ],
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "llb_dynamics",
      hint: "LLG preserves unit magnetization length; LLB evolves unnormalized m in R^3 across Tc(r) with longitudinal susceptibility.",
    },
    {
      type: "readonly",
      label: "Active LLG contract",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llg",
      format: () =>
        "Constant-length Landau-Lifshitz-Gilbert dynamics (|m(r,t)| = 1). Configure Gilbert damping on Material and optional Brown noise in Thermal Stochastic Field.",
    },
    {
      key: "llbTemperatureK",
      type: "quantity",
      label: "LLB bath temperature",
      symbol: <>T</>,
      units: TEMPERATURE_UNITS,
      defaultDisplayUnit: "K",
      min: 0,
      minExclusive: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb" && !(v > 0)
          ? "LLB temperature_k must be strictly positive (> 0 K)."
          : null,
    },
    {
      key: "llbSpinS",
      type: "number",
      label: "Effective atomic spin S",
      symbol: <>S</>,
      min: 0.5,
      step: 0.5,
      hint: "Brillouin spin quantum number (1.5 for Cr3+ in Cr2Ge2Te6).",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb" && !(v > 0)
          ? "LLB spin_s must be strictly positive."
          : null,
    },
    {
      key: "llbLambdaDamp",
      type: "number",
      label: "Microscopic bath coupling",
      symbol: <>&lambda;</>,
      min: 1e-6,
      step: 0.005,
      hint: "Atomistic coupling parameter governing longitudinal (alpha_parallel) and transverse (alpha_perp) LLB damping.",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb" && !(v > 0)
          ? "LLB lambda_damp must be strictly positive."
          : null,
    },
    {
      key: "llbMuAtSet",
      type: "switch",
      label: "Explicit atomic magnetic moment (mu_at)",
      structural: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
    },
    {
      key: "llbMuAt",
      type: "number",
      label: "Atomic magnetic moment (A\u00b7m\u00b2)",
      symbol: (
        <>
          &mu;<sub>at</sub>
        </>
      ),
      min: 0,
      step: 1e-24,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" &&
        d.dynamicsKind === "llb" &&
        d.llbMuAtSet,
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" &&
        d.dynamicsKind === "llb" &&
        d.llbMuAtSet &&
        !(v > 0)
          ? "Atomic magnetic moment mu_at must be strictly positive (> 0 A·m²)."
          : null,
    },
    {
      key: "llbStochastic",
      type: "switch",
      label: "Stochastic LLB thermal noise (sLLB)",
      structural: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
    },
    {
      key: "llbThermalSeed",
      type: "text",
      mono: true,
      label: "sLLB deterministic PRNG seed",
      placeholder: "Leave empty for entropy",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" &&
        d.dynamicsKind === "llb" &&
        d.llbStochastic,
      validate: (v: string, d: PhysicsModuleDraft) => {
        if (
          d.moduleKind !== "llb_dynamics" ||
          d.dynamicsKind !== "llb" ||
          !d.llbStochastic ||
          v.trim() === ""
        ) {
          return null;
        }
        return /^[1-9][0-9]*$/.test(v.trim())
          ? null
          : "Seed must be a positive decimal integer without leading zeroes.";
      },
    },
    {
      key: "llbMReg",
      type: "number",
      label: "Transverse regularization floor",
      symbol: (
        <>
          m<sub>reg</sub>
        </>
      ),
      min: 0,
      step: 1e-12,
      hint: "Guards transverse 1/(|m|^2 + m_reg^2) division near the paramagnetic phase.",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb",
      validate: (v: number, d: PhysicsModuleDraft) =>
        d.moduleKind === "llb_dynamics" && d.dynamicsKind === "llb" && !(v > 0)
          ? "LLB regularization floor m_reg must be strictly positive."
          : null,
    },
  ];
}

export function applyVdwThermodynamicsOrDynamicsStudyPatch(
  draft: PhysicsModuleDraft,
  studyPatch: JsonObject,
): boolean {
  if (draft.moduleKind === "thermodynamics") {
    studyPatch.thermodynamics = draft.strainLawEnabled
      ? {
          allow_zero_ms: draft.strainAllowZeroMs,
          scaling: {
            tc0_k: draft.strainTc0K,
            nu_a: draft.strainNuA,
            nu_k: draft.strainNuK,
            nu_d: draft.strainNuD,
            kuzmin_s: draft.strainKuzminS,
            kuzmin_beta: draft.strainKuzminBeta,
            temperature_k: draft.strainTemperatureSet ? draft.strainTemperatureK : null,
            allow_zero_ms: draft.strainAllowZeroMs,
            chi_pm_curie_constant_k: draft.strainChiPmCurieConstantK,
          },
        }
      : null;
    return true;
  }
  if (draft.moduleKind === "llb_dynamics") {
    studyPatch.dynamics =
      draft.dynamicsKind === "llb"
        ? {
            kind: "llb",
            temperature_k: draft.llbTemperatureK,
            spin_s: draft.llbSpinS,
            lambda_damp: draft.llbLambdaDamp,
            ...(draft.llbMuAtSet ? { mu_at: draft.llbMuAt } : {}),
            stochastic: draft.llbStochastic,
            ...(draft.llbStochastic && draft.llbThermalSeed.trim()
              ? { thermal_seed: draft.llbThermalSeed.trim() }
              : {}),
            m_reg: draft.llbMReg,
          }
        : {
            kind: "llg",
          };
    return true;
  }
  return false;
}
