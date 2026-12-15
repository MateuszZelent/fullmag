"use client";

import { useState } from "react";
import { Activity, ShieldAlert, ShieldCheck } from "lucide-react";

import {
  computeEffectiveVoigtPoissonRatio,
  ELASTIC_KINEMATICS_LABELS,
  FINITE_STRAIN_CONSTITUTIVE_MODEL_LABELS,
  FINITE_STRAIN_SPECTRAL_COMPATIBILITY_NOTE,
  validateFiniteStrainElasticityCompatibility,
  type ElasticKinematicsKind,
  type FiniteStrainConstitutiveModelKind,
} from "@/shared/domain/material/elasticMath";
import { Badge } from "@/shared/ui/Badge";
import { Input } from "@/shared/ui/Input";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { IncompressibleMechanicsStatusBadge } from "@/shared/ui/material";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";
import type { JsonObject } from "@/kernel/api/apiTypes";
import { ElasticAbsorbingLayerEditor } from "./ElasticAbsorbingLayerEditor";

export type ElasticitySymmetryOption =
  | "isotropic"
  | "cubic"
  | "hexagonal"
  | "trigonal_3m"
  | "tetragonal_4mmm"
  | "orthorhombic"
  | "anisotropic_voigt_21";

export type MechanicalDampingKindOption =
  | "none"
  | "mass_proportional"
  | "kelvin_voigt"
  | "rayleigh"
  | "combined";

export interface ElasticityModuleCardValue {
  symmetry: ElasticitySymmetryOption;
  densityKgM3: number;
  lambdaPa: number;
  muPa: number;
  c11: number;
  c12: number;
  c13: number;
  c14: number;
  c22: number;
  c23: number;
  c33: number;
  c44: number;
  c55: number;
  c66: number;
  upperTrianglePa: readonly number[];
  dampingKind: MechanicalDampingKindOption;
  rayleighAlphaPerS: number;
  rayleighBetaS: number;
  massProportionalEtaPerS: number;
  kelvinVoigtViscosityPaS: readonly number[];
  thermalBathEnabled: boolean;
  kinematics?: ElasticKinematicsKind;
  constitutiveModel?: FiniteStrainConstitutiveModelKind;
  hasCrystalRotation?: boolean;
  absorbingBoundary?: JsonObject | null;
  isFemLane?: boolean;
  hasMagnetoelasticCoupling?: boolean;
  displacementOrder?: number | null;
  useTaylorHoodP2P1?: boolean | null;
}

export interface ElasticityModuleCardProps {
  value: ElasticityModuleCardValue;
  onChange?: (patch: Partial<ElasticityModuleCardValue>) => void;
  readOnly?: boolean;
}

export const DEFAULT_VOIGT_21_UPPER_TRIANGLE_PA: readonly number[] = [
  269e9, 107.7e9, 107.7e9, 0, 0, 0,
  269e9, 107.7e9, 0, 0, 0,
  269e9, 0, 0, 0,
  76.4e9, 0, 0,
  76.4e9, 0,
  76.4e9,
];

export const DEFAULT_VISCOSITY_VOIGT_21_PA_S: readonly number[] = [
  0, 0, 0, 0, 0, 0,
  0, 0, 0, 0, 0,
  0, 0, 0, 0,
  0, 0, 0,
  0, 0,
  0,
];

const SYMMETRY_LABELS: Record<ElasticitySymmetryOption, string> = {
  isotropic: "Isotropic (λ, μ)",
  cubic: "Cubic (C11, C12, C44)",
  hexagonal: "Hexagonal (5)",
  trigonal_3m: "Trigonal 3m (6)",
  tetragonal_4mmm: "Tetragonal 4/mmm (6)",
  orthorhombic: "Orthorhombic (9)",
  anisotropic_voigt_21: "General Voigt (21)",
};

const DAMPING_LABELS: Record<MechanicalDampingKindOption, string> = {
  none: "Undamped (none)",
  rayleigh: "Rayleigh (α_R M + β_R K)",
  mass_proportional: "Mass-proportional (η_m)",
  kelvin_voigt: "Kelvin-Voigt viscosity (21)",
  combined: "Combined mass + viscosity",
};

/**
 * Assemble the symmetric 6×6 Voigt stiffness matrix in `[11, 22, 33, 23, 13, 12]`
 * order matching `crates/fullmag-plan/src/mechanics.rs`.
 */
export function buildVoigt6x6StiffnessMatrix(
  value: Pick<
    ElasticityModuleCardValue,
    | "symmetry"
    | "lambdaPa"
    | "muPa"
    | "c11"
    | "c12"
    | "c13"
    | "c14"
    | "c22"
    | "c23"
    | "c33"
    | "c44"
    | "c55"
    | "c66"
    | "upperTrianglePa"
  >,
): number[][] | null {
  const m = Array.from({ length: 6 }, () => [0, 0, 0, 0, 0, 0]);
  const setSym = (i: number, j: number, v: number) => {
    m[i]![j] = v;
    m[j]![i] = v;
  };
  switch (value.symmetry) {
    case "isotropic": {
      const c11 = value.lambdaPa + 2 * value.muPa;
      const c12 = value.lambdaPa;
      const c44 = value.muPa;
      for (let i = 0; i < 3; i += 1) m[i]![i] = c11;
      setSym(0, 1, c12);
      setSym(0, 2, c12);
      setSym(1, 2, c12);
      m[3]![3] = c44;
      m[4]![4] = c44;
      m[5]![5] = c44;
      return m;
    }
    case "cubic": {
      for (let i = 0; i < 3; i += 1) m[i]![i] = value.c11;
      setSym(0, 1, value.c12);
      setSym(0, 2, value.c12);
      setSym(1, 2, value.c12);
      m[3]![3] = value.c44;
      m[4]![4] = value.c44;
      m[5]![5] = value.c44;
      return m;
    }
    case "hexagonal": {
      m[0]![0] = value.c11;
      m[1]![1] = value.c11;
      m[2]![2] = value.c33;
      setSym(0, 1, value.c12);
      setSym(0, 2, value.c13);
      setSym(1, 2, value.c13);
      m[3]![3] = value.c44;
      m[4]![4] = value.c44;
      m[5]![5] = 0.5 * (value.c11 - value.c12);
      return m;
    }
    case "trigonal_3m": {
      m[0]![0] = value.c11;
      m[1]![1] = value.c11;
      m[2]![2] = value.c33;
      setSym(0, 1, value.c12);
      setSym(0, 2, value.c13);
      setSym(1, 2, value.c13);
      setSym(0, 3, value.c14);
      setSym(1, 3, -value.c14);
      setSym(4, 5, value.c14);
      m[3]![3] = value.c44;
      m[4]![4] = value.c44;
      m[5]![5] = 0.5 * (value.c11 - value.c12);
      return m;
    }
    case "tetragonal_4mmm": {
      m[0]![0] = value.c11;
      m[1]![1] = value.c11;
      m[2]![2] = value.c33;
      setSym(0, 1, value.c12);
      setSym(0, 2, value.c13);
      setSym(1, 2, value.c13);
      m[3]![3] = value.c44;
      m[4]![4] = value.c44;
      m[5]![5] = value.c66;
      return m;
    }
    case "orthorhombic": {
      m[0]![0] = value.c11;
      m[1]![1] = value.c22;
      m[2]![2] = value.c33;
      setSym(0, 1, value.c12);
      setSym(0, 2, value.c13);
      setSym(1, 2, value.c23);
      m[3]![3] = value.c44;
      m[4]![4] = value.c55;
      m[5]![5] = value.c66;
      return m;
    }
    case "anisotropic_voigt_21": {
      if (value.upperTrianglePa.length !== 21) return null;
      let k = 0;
      for (let i = 0; i < 6; i += 1) {
        for (let j = i; j < 6; j += 1) {
          const entry = value.upperTrianglePa[k] ?? NaN;
          if (!Number.isFinite(entry)) return null;
          setSym(i, j, entry);
          k += 1;
        }
      }
      return m;
    }
  }
}

/**
 * Exact 6×6 Cholesky SPD check for every supported crystal symmetry class.
 * Returns `null` when strictly symmetric positive definite, otherwise an error message.
 */
export function validateStiffnessTensorSpd(
  value: Pick<
    ElasticityModuleCardValue,
    | "symmetry"
    | "lambdaPa"
    | "muPa"
    | "c11"
    | "c12"
    | "c13"
    | "c14"
    | "c22"
    | "c23"
    | "c33"
    | "c44"
    | "c55"
    | "c66"
    | "upperTrianglePa"
  >,
): string | null {
  const mat = buildVoigt6x6StiffnessMatrix(value);
  if (!mat) {
    return "General Voigt stiffness requires 21 finite upper-triangle entries [Pa].";
  }
  for (let i = 0; i < 6; i += 1) {
    for (let j = 0; j < 6; j += 1) {
      if (!Number.isFinite(mat[i]![j])) {
        return "Elastic stiffness moduli must all be finite numbers.";
      }
    }
  }
  const l = Array.from({ length: 6 }, () => [0, 0, 0, 0, 0, 0]);
  for (let i = 0; i < 6; i += 1) {
    for (let j = 0; j <= i; j += 1) {
      let sum = mat[i]![j]!;
      for (let k = 0; k < j; k += 1) {
        sum -= l[i]![k]! * l[j]![k]!;
      }
      if (i === j) {
        if (!(sum > 0)) {
          return value.symmetry === "isotropic"
            ? "Isotropic elasticity requires μ > 0 and 3λ + 2μ > 0 (Cholesky SPD failed)."
            : `${SYMMETRY_LABELS[value.symmetry]} stiffness tensor is not symmetric positive definite (Cholesky pivot ${i + 1} <= 0).`;
        }
        l[i]![i] = Math.sqrt(sum);
      } else {
        l[i]![j] = sum / l[j]![j]!;
      }
    }
  }
  return null;
}

export function parseStrictCsvVector21(
  raw: string,
  scale: number,
): { values: number[] } | { error: string } {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { error: "Expected 21 finite comma-separated numbers (currently 0)." };
  }
  const tokens = trimmed
    .split(/[,\s]+/)
    .map((part) => part.trim())
    .filter((part) => part.length > 0);
  if (tokens.length !== 21) {
    return {
      error: `Expected 21 finite comma-separated numbers (currently ${tokens.length}).`,
    };
  }
  const parsed: number[] = [];
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i]!;
    // Reject incomplete numeric prefixes/exponents like "-", "+", ".", "1e", "1e-"
    if (/^[+-]?\.?$/.test(tok) || /[eE][+-]?$/.test(tok)) {
      return { error: `Entry ${i + 1} ('${tok}') is an incomplete number.` };
    }
    const num = Number(tok);
    if (!Number.isFinite(num)) {
      return { error: `Entry ${i + 1} ('${tok}') is not a finite number.` };
    }
    parsed.push(num * scale);
  }
  return { values: parsed };
}

function formatVector21ForDisplay(values: readonly number[], displayScale: number): string {
  return values.map((v) => String(Number(v * displayScale))).join(", ");
}

export function Vector21CsvInput({
  ariaLabel,
  className,
  commitScale,
  disabled,
  displayScale,
  label,
  onCommit,
  onDraftErrorChange,
  values,
}: {
  ariaLabel: string;
  className?: string;
  commitScale: number;
  disabled: boolean;
  displayScale: number;
  label: string;
  onCommit: (nextValues: number[]) => void;
  onDraftErrorChange?: (error: string | null) => void;
  values: readonly number[];
}) {
  const propSignature = formatVector21ForDisplay(values, displayScale);
  const [prevPropSignature, setPrevPropSignature] = useState(propSignature);
  const [draftText, setDraftText] = useState(propSignature);

  if (propSignature !== prevPropSignature) {
    setPrevPropSignature(propSignature);
    const parsedDraft = parseStrictCsvVector21(draftText, commitScale);
    const numericallySame =
      "values" in parsedDraft &&
      parsedDraft.values.length === values.length &&
      parsedDraft.values.every(
        (v, idx) =>
          Math.abs(v - (values[idx] ?? 0)) <=
          1e-9 * Math.max(1, Math.abs(v), Math.abs(values[idx] ?? 0)),
      );
    if (!numericallySame) {
      setDraftText(propSignature);
    }
  }

  const parsedCurrent = parseStrictCsvVector21(draftText, commitScale);
  const draftError = "error" in parsedCurrent ? parsedCurrent.error : null;

  return (
    <label className={className ?? "col-span-2 flex flex-col gap-1 text-[var(--fm-text-muted)]"}>
      <span>{label}</span>
      <Input
        aria-invalid={draftError !== null}
        aria-label={ariaLabel}
        className="font-mono text-xs"
        disabled={disabled}
        type="text"
        value={draftText}
        onChange={(e) => {
          const nextRaw = e.target.value;
          setDraftText(nextRaw);
          const parsed = parseStrictCsvVector21(nextRaw, commitScale);
          if ("values" in parsed) {
            onDraftErrorChange?.(null);
            onCommit(parsed.values);
          } else {
            onDraftErrorChange?.(parsed.error);
          }
        }}
      />
      {draftError ? (
        <span className="text-[11px] text-[var(--fm-status-err)]" role="alert">
          {draftError}
        </span>
      ) : null}
    </label>
  );
}

export function ElasticityModuleCard({
  value,
  onChange,
  readOnly = false,
}: ElasticityModuleCardProps) {
  const [stiffnessCsvError, setStiffnessCsvError] = useState<string | null>(null);
  const [viscosityCsvError, setViscosityCsvError] = useState<string | null>(null);
  const activeStiffnessCsvError =
    value.symmetry === "anisotropic_voigt_21" ? stiffnessCsvError : null;
  const activeViscosityCsvError =
    value.dampingKind === "kelvin_voigt" || value.dampingKind === "combined"
      ? viscosityCsvError
      : null;

  const bornError = validateStiffnessTensorSpd(value);
  const stiffnessMatrix = bornError === null ? buildVoigt6x6StiffnessMatrix(value) : null;
  const effectivePoissonRatio = stiffnessMatrix
    ? computeEffectiveVoigtPoissonRatio(stiffnessMatrix)
    : null;
  const densityError = !(value.densityKgM3 > 0)
    ? "Mass density ρ must be strictly positive."
    : null;
  const dampingError =
    value.dampingKind === "rayleigh" &&
    (value.rayleighAlphaPerS < 0 || value.rayleighBetaS < 0)
      ? "Rayleigh damping coefficients α_R and β_R must be non-negative."
      : (value.dampingKind === "mass_proportional" || value.dampingKind === "combined") &&
          value.massProportionalEtaPerS < 0
        ? "Mass-proportional damping η_m must be non-negative."
        : null;
  const kinematics: ElasticKinematicsKind = value.kinematics ?? "small_strain";
  const constitutiveModel: FiniteStrainConstitutiveModelKind =
    value.constitutiveModel ?? "saint_venant_kirchhoff";
  const finiteStrainError = validateFiniteStrainElasticityCompatibility(
    kinematics,
    constitutiveModel,
    value.symmetry,
  );
  const stabilityError =
    activeStiffnessCsvError ??
    activeViscosityCsvError ??
    densityError ??
    bornError ??
    dampingError ??
    finiteStrainError;

  const renderModulusGpa = (
    label: string,
    ariaLabel: string,
    valuePa: number,
    key:
      | "lambdaPa"
      | "muPa"
      | "c11"
      | "c12"
      | "c13"
      | "c14"
      | "c22"
      | "c23"
      | "c33"
      | "c44"
      | "c55"
      | "c66",
  ) => (
    <label key={key} className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
      <span>{label}</span>
      <NumericDraftInput
        aria-label={ariaLabel}
        commitOnChange
        disabled={readOnly || !onChange}
        value={Number.isFinite(valuePa) ? valuePa / 1e9 : null}
        onCommit={(nextGpa) => {
          if (nextGpa !== null && Number.isFinite(nextGpa)) {
            onChange?.({ [key]: nextGpa * 1e9 });
          }
        }}
      />
    </label>
  );

  return (
    <div
      className="flex flex-col gap-3 rounded-[var(--fm-radius-md)] border border-[var(--fm-border)] bg-[var(--fm-surface-2)] p-3"
      data-testid="elasticity-module-card"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-xs font-medium text-[var(--fm-text)]">
          <Activity aria-hidden="true" className="h-3.5 w-3.5 text-[var(--fm-accent)]" />
          <span>Continuum Elasticity Tensor</span>
        </div>
        <Badge variant={stabilityError ? "danger" : "secondary"}>
          {stabilityError ? (
            <span className="inline-flex items-center gap-1">
              <ShieldAlert aria-hidden="true" className="h-3 w-3" />
              SPD check failed
            </span>
          ) : (
            <span className="inline-flex items-center gap-1">
              <ShieldCheck aria-hidden="true" className="h-3 w-3" />
              SPD verified
            </span>
          )}
        </Badge>
      </div>

      <div className="grid grid-cols-2 gap-2 text-xs">
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Crystal symmetry</span>
          <Select
            disabled={readOnly || !onChange}
            value={value.symmetry}
            onValueChange={(next) =>
              onChange?.({ symmetry: next as ElasticitySymmetryOption })
            }
          >
            <SelectTrigger aria-label="Elasticity crystal symmetry">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {(Object.keys(SYMMETRY_LABELS) as ElasticitySymmetryOption[]).map((sym) => (
                <SelectItem key={sym} value={sym}>
                  {SYMMETRY_LABELS[sym]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </label>

        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Density ρ [kg/m³]</span>
          <NumericDraftInput
            aria-label="Mass density kg/m^3"
            commitOnChange
            disabled={readOnly || !onChange}
            value={Number.isFinite(value.densityKgM3) ? value.densityKgM3 : null}
            onCommit={(next) => {
              if (next !== null && Number.isFinite(next)) {
                onChange?.({ densityKgM3: next });
              }
            }}
          />
        </label>

        {value.symmetry === "isotropic" ? (
          <>
            {renderModulusGpa("Lamé λ [GPa]", "Lame lambda GPa", value.lambdaPa, "lambdaPa")}
            {renderModulusGpa("Shear μ [GPa]", "Shear mu GPa", value.muPa, "muPa")}
          </>
        ) : null}

        {value.symmetry === "cubic" ? (
          <>
            {renderModulusGpa("C11 [GPa]", "Stiffness C11 GPa", value.c11, "c11")}
            {renderModulusGpa("C12 [GPa]", "Stiffness C12 GPa", value.c12, "c12")}
            {renderModulusGpa("C44 [GPa]", "Shear stiffness C44 GPa", value.c44, "c44")}
          </>
        ) : null}

        {value.symmetry === "hexagonal" ? (
          <>
            {renderModulusGpa("C11 [GPa]", "Stiffness C11 GPa", value.c11, "c11")}
            {renderModulusGpa("C12 [GPa]", "Stiffness C12 GPa", value.c12, "c12")}
            {renderModulusGpa("C13 [GPa]", "Stiffness C13 GPa", value.c13, "c13")}
            {renderModulusGpa("C33 [GPa]", "Stiffness C33 GPa", value.c33, "c33")}
            {renderModulusGpa("C44 [GPa]", "Shear stiffness C44 GPa", value.c44, "c44")}
          </>
        ) : null}

        {value.symmetry === "trigonal_3m" ? (
          <>
            {renderModulusGpa("C11 [GPa]", "Stiffness C11 GPa", value.c11, "c11")}
            {renderModulusGpa("C12 [GPa]", "Stiffness C12 GPa", value.c12, "c12")}
            {renderModulusGpa("C13 [GPa]", "Stiffness C13 GPa", value.c13, "c13")}
            {renderModulusGpa("C14 [GPa]", "Stiffness C14 GPa", value.c14, "c14")}
            {renderModulusGpa("C33 [GPa]", "Stiffness C33 GPa", value.c33, "c33")}
            {renderModulusGpa("C44 [GPa]", "Shear stiffness C44 GPa", value.c44, "c44")}
          </>
        ) : null}

        {value.symmetry === "tetragonal_4mmm" ? (
          <>
            {renderModulusGpa("C11 [GPa]", "Stiffness C11 GPa", value.c11, "c11")}
            {renderModulusGpa("C12 [GPa]", "Stiffness C12 GPa", value.c12, "c12")}
            {renderModulusGpa("C13 [GPa]", "Stiffness C13 GPa", value.c13, "c13")}
            {renderModulusGpa("C33 [GPa]", "Stiffness C33 GPa", value.c33, "c33")}
            {renderModulusGpa("C44 [GPa]", "Shear stiffness C44 GPa", value.c44, "c44")}
            {renderModulusGpa("C66 [GPa]", "Shear stiffness C66 GPa", value.c66, "c66")}
          </>
        ) : null}

        {value.symmetry === "orthorhombic" ? (
          <>
            {renderModulusGpa("C11 [GPa]", "Stiffness C11 GPa", value.c11, "c11")}
            {renderModulusGpa("C12 [GPa]", "Stiffness C12 GPa", value.c12, "c12")}
            {renderModulusGpa("C13 [GPa]", "Stiffness C13 GPa", value.c13, "c13")}
            {renderModulusGpa("C22 [GPa]", "Stiffness C22 GPa", value.c22, "c22")}
            {renderModulusGpa("C23 [GPa]", "Stiffness C23 GPa", value.c23, "c23")}
            {renderModulusGpa("C33 [GPa]", "Stiffness C33 GPa", value.c33, "c33")}
            {renderModulusGpa("C44 [GPa]", "Shear stiffness C44 GPa", value.c44, "c44")}
            {renderModulusGpa("C55 [GPa]", "Shear stiffness C55 GPa", value.c55, "c55")}
            {renderModulusGpa("C66 [GPa]", "Shear stiffness C66 GPa", value.c66, "c66")}
          </>
        ) : null}

        {value.symmetry === "anisotropic_voigt_21" ? (
          <Vector21CsvInput
            ariaLabel="Voigt 21 upper triangle GPa"
            commitScale={1e9}
            disabled={readOnly || !onChange}
            displayScale={1 / 1e9}
            label="Voigt 6×6 upper triangle [GPa] (21 entries, row-major)"
            values={value.upperTrianglePa}
            onCommit={(upperTrianglePa) => onChange?.({ upperTrianglePa })}
            onDraftErrorChange={setStiffnessCsvError}
          />
        ) : null}

        <label className="col-span-2 flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Mechanical damping</span>
          <Select
            disabled={readOnly || !onChange}
            value={value.dampingKind}
            onValueChange={(next) =>
              onChange?.({ dampingKind: next as MechanicalDampingKindOption })
            }
          >
            <SelectTrigger aria-label="Mechanical damping model">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {(Object.keys(DAMPING_LABELS) as MechanicalDampingKindOption[]).map((kind) => (
                <SelectItem key={kind} value={kind}>
                  {DAMPING_LABELS[kind]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </label>
      </div>

      {value.dampingKind === "rayleigh" ? (
        <div className="grid grid-cols-2 gap-2 text-xs">
          <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
            <span>Rayleigh α_R [1/s]</span>
            <NumericDraftInput
              aria-label="Rayleigh alpha"
              commitOnChange
              disabled={readOnly || !onChange}
              value={Number.isFinite(value.rayleighAlphaPerS) ? value.rayleighAlphaPerS : null}
              onCommit={(next) => {
                if (next !== null && Number.isFinite(next)) {
                  onChange?.({ rayleighAlphaPerS: next });
                }
              }}
            />
          </label>
          <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
            <span>Rayleigh β_R [s]</span>
            <NumericDraftInput
              aria-label="Rayleigh beta"
              commitOnChange
              disabled={readOnly || !onChange}
              value={Number.isFinite(value.rayleighBetaS) ? value.rayleighBetaS : null}
              onCommit={(next) => {
                if (next !== null && Number.isFinite(next)) {
                  onChange?.({ rayleighBetaS: next });
                }
              }}
            />
          </label>
        </div>
      ) : null}

      {value.dampingKind === "mass_proportional" || value.dampingKind === "combined" ? (
        <label className="flex flex-col gap-1 text-xs text-[var(--fm-text-muted)]">
          <span>Mass-proportional η_m [1/s]</span>
          <NumericDraftInput
            aria-label="Mass proportional damping eta_m"
            commitOnChange
            disabled={readOnly || !onChange}
            value={
              Number.isFinite(value.massProportionalEtaPerS)
                ? value.massProportionalEtaPerS
                : null
            }
            onCommit={(next) => {
              if (next !== null && Number.isFinite(next)) {
                onChange?.({ massProportionalEtaPerS: next });
              }
            }}
          />
        </label>
      ) : null}

      {value.dampingKind === "kelvin_voigt" || value.dampingKind === "combined" ? (
        <Vector21CsvInput
          ariaLabel="Kelvin-Voigt viscosity upper triangle Pa*s"
          className="flex flex-col gap-1 text-xs text-[var(--fm-text-muted)]"
          commitScale={1}
          disabled={readOnly || !onChange}
          displayScale={1}
          label="Kelvin-Voigt viscosity upper triangle [Pa·s] (21 entries)"
          values={value.kelvinVoigtViscosityPaS}
          onCommit={(kelvinVoigtViscosityPaS) => onChange?.({ kelvinVoigtViscosityPaS })}
          onDraftErrorChange={setViscosityCsvError}
        />
      ) : null}

      <div className="grid grid-cols-2 gap-2 text-xs">
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Strain kinematics</span>
          <Select
            disabled={readOnly || !onChange}
            value={kinematics}
            onValueChange={(next) => {
              const nextKin = next as ElasticKinematicsKind;
              onChange?.({
                kinematics: nextKin,
                ...(nextKin === "small_strain"
                  ? { constitutiveModel: "saint_venant_kirchhoff" }
                  : {}),
              });
            }}
          >
            <SelectTrigger aria-label="Elastic strain kinematics">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="small_strain">{ELASTIC_KINEMATICS_LABELS.small_strain}</SelectItem>
              <SelectItem value="green_lagrange">
                {ELASTIC_KINEMATICS_LABELS.green_lagrange}
              </SelectItem>
            </SelectContent>
          </Select>
        </label>

        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Hyperelastic constitutive law</span>
          <Select
            disabled={readOnly || !onChange || kinematics !== "green_lagrange"}
            value={constitutiveModel}
            onValueChange={(next) =>
              onChange?.({
                constitutiveModel: next as FiniteStrainConstitutiveModelKind,
              })
            }
          >
            <SelectTrigger aria-label="Finite-strain constitutive model">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="saint_venant_kirchhoff">
                {FINITE_STRAIN_CONSTITUTIVE_MODEL_LABELS.saint_venant_kirchhoff}
              </SelectItem>
              <SelectItem value="neo_hookean">
                {FINITE_STRAIN_CONSTITUTIVE_MODEL_LABELS.neo_hookean}
              </SelectItem>
            </SelectContent>
          </Select>
        </label>
      </div>

      {kinematics === "green_lagrange" ? (
        <div className="flex flex-col gap-1">
          <p
            className="rounded-[var(--fm-radius-sm)] border border-[var(--fm-border)] bg-[var(--fm-surface-1)] px-2 py-1.5 text-xs text-[var(--fm-text-muted)]"
            data-testid="finite-strain-spectral-note"
          >
            {FINITE_STRAIN_SPECTRAL_COMPATIBILITY_NOTE}
          </p>
          {value.isFemLane && value.hasMagnetoelasticCoupling ? (
            <p
              className="rounded-[var(--fm-radius-sm)] border border-[var(--fm-status-warn)]/40 bg-[var(--fm-status-warn)]/5 px-2 py-1.5 text-xs text-[var(--fm-status-warn)]"
              data-testid="fem-magnetoelastic-finite-strain-warning"
            >
              FEM does not admit active magnetostriction with Green–Lagrange kinematics. Use small-strain kinematics for the coupled model.
            </p>
          ) : null}
        </div>
      ) : null}

      <div className="flex items-center justify-between gap-2 text-xs text-[var(--fm-text-muted)]">
        <span>Phonon Langevin FDT thermal bath</span>
        <Switch
          aria-label="Enable phonon thermal bath"
          checked={value.thermalBathEnabled}
          disabled={readOnly || !onChange}
          onCheckedChange={(checked) => onChange?.({ thermalBathEnabled: checked })}
        />
      </div>

      {bornError === null && effectivePoissonRatio !== null ? (
        <IncompressibleMechanicsStatusBadge
          displacementOrder={value.displacementOrder}
          nuEff={effectivePoissonRatio}
          useTaylorHoodP2P1={value.useTaylorHoodP2P1}
        />
      ) : null}

      {value.hasCrystalRotation ? (
        <div className="flex flex-wrap gap-1.5 text-xs">
          <Badge variant="secondary">SO(3) crystal rotation preserved</Badge>
        </div>
      ) : null}

      <ElasticAbsorbingLayerEditor
        value={value.absorbingBoundary ?? null}
        isFemLane={value.isFemLane}
        onChange={(absorbingBoundary) => onChange?.({ absorbingBoundary })}
        readOnly={readOnly || !onChange}
      />

      {stabilityError ? (
        <p className="text-xs text-[var(--fm-status-err)]" role="alert">
          {stabilityError}
        </p>
      ) : null}
    </div>
  );
}
