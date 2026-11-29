"use client";

import { Activity, ShieldAlert, ShieldCheck } from "lucide-react";

import { Badge } from "@/shared/ui/Badge";
import { Input } from "@/shared/ui/Input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";

import { validateBornCubicStability } from "../material";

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
  c11: number;
  c12: number;
  c44: number;
  dampingKind: MechanicalDampingKindOption;
  rayleighAlphaPerS: number;
  rayleighBetaS: number;
  thermalBathEnabled: boolean;
}

export interface ElasticityModuleCardProps {
  value: ElasticityModuleCardValue;
  onChange?: (patch: Partial<ElasticityModuleCardValue>) => void;
  readOnly?: boolean;
}

const SYMMETRY_LABELS: Record<ElasticitySymmetryOption, string> = {
  isotropic: "Isotropic (λ, μ)",
  cubic: "Cubic (C11, C12, C44)",
  hexagonal: "Hexagonal",
  trigonal_3m: "Trigonal (3m)",
  tetragonal_4mmm: "Tetragonal (4/mmm)",
  orthorhombic: "Orthorhombic",
  anisotropic_voigt_21: "General Voigt (21)",
};

const DAMPING_LABELS: Record<MechanicalDampingKindOption, string> = {
  none: "Undamped (none)",
  rayleigh: "Rayleigh (α_R M + β_R K)",
  mass_proportional: "Mass-proportional (η_m)",
  kelvin_voigt: "Kelvin-Voigt viscosity",
  combined: "Combined mass + viscosity",
};

export function ElasticityModuleCard({
  value,
  onChange,
  readOnly = false,
}: ElasticityModuleCardProps) {
  const bornError =
    value.symmetry === "isotropic"
      ? value.c44 <= 0 || 3 * value.c12 + 2 * value.c44 <= 0
        ? "Isotropic elasticity requires μ > 0 and 3λ + 2μ > 0."
        : null
      : validateBornCubicStability(value.c11, value.c12, value.c44);
  const densityError = !(value.densityKgM3 > 0)
    ? "Mass density ρ must be strictly positive."
    : null;
  const stabilityError = densityError ?? bornError;

  const parseFinite = (raw: string, fallback: number): number => {
    const parsed = Number(raw);
    return Number.isFinite(parsed) ? parsed : fallback;
  };

  return (
    <div
      className="flex flex-col gap-3 rounded-[var(--fm-radius-md)] border border-[var(--fm-border)] bg-[var(--fm-surface-2)] p-3"
      data-testid="elasticity-module-card"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-xs font-medium text-[var(--fm-text)]">
          <Activity aria-hidden="true" className="h-3.5 w-3.5 text-[var(--fm-accent)]" />
          <span>Continuum Elasticity Tensor</span>
        </div>
        <Badge variant={stabilityError ? "danger" : "secondary"}>
          {stabilityError ? (
            <span className="inline-flex items-center gap-1">
              <ShieldAlert aria-hidden="true" className="h-3 w-3" />
              Born check failed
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
          <Input
            aria-label="Mass density kg/m^3"
            disabled={readOnly || !onChange}
            type="number"
            value={String(value.densityKgM3)}
            onChange={(e) =>
              onChange?.({ densityKgM3: parseFinite(e.target.value, value.densityKgM3) })
            }
          />
        </label>

        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>{value.symmetry === "isotropic" ? "Lamé λ [GPa]" : "C11 [GPa]"}</span>
          <Input
            aria-label={value.symmetry === "isotropic" ? "Lame lambda GPa" : "Stiffness C11 GPa"}
            disabled={readOnly || !onChange}
            type="number"
            value={String(Number((value.symmetry === "isotropic" ? value.c12 : value.c11) / 1e9))}
            onChange={(e) => {
              const pa = parseFinite(e.target.value, 0) * 1e9;
              onChange?.(value.symmetry === "isotropic" ? { c12: pa } : { c11: pa });
            }}
          />
        </label>

        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>{value.symmetry === "isotropic" ? "Shear μ [GPa]" : "C12 [GPa]"}</span>
          <Input
            aria-label={value.symmetry === "isotropic" ? "Shear mu GPa" : "Stiffness C12 GPa"}
            disabled={readOnly || !onChange}
            type="number"
            value={String(Number((value.symmetry === "isotropic" ? value.c44 : value.c12) / 1e9))}
            onChange={(e) => {
              const pa = parseFinite(e.target.value, 0) * 1e9;
              onChange?.(value.symmetry === "isotropic" ? { c44: pa } : { c12: pa });
            }}
          />
        </label>

        {value.symmetry !== "isotropic" ? (
          <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
            <span>C44 [GPa]</span>
            <Input
              aria-label="Shear stiffness C44 GPa"
              disabled={readOnly || !onChange}
              type="number"
              value={String(Number(value.c44 / 1e9))}
              onChange={(e) =>
                onChange?.({ c44: parseFinite(e.target.value, value.c44 / 1e9) * 1e9 })
              }
            />
          </label>
        ) : null}

        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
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
            <Input
              aria-label="Rayleigh alpha"
              disabled={readOnly || !onChange}
              type="number"
              value={String(value.rayleighAlphaPerS)}
              onChange={(e) =>
                onChange?.({
                  rayleighAlphaPerS: parseFinite(e.target.value, value.rayleighAlphaPerS),
                })
              }
            />
          </label>
          <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
            <span>Rayleigh β_R [s]</span>
            <Input
              aria-label="Rayleigh beta"
              disabled={readOnly || !onChange}
              type="number"
              value={String(value.rayleighBetaS)}
              onChange={(e) =>
                onChange?.({
                  rayleighBetaS: parseFinite(e.target.value, value.rayleighBetaS),
                })
              }
            />
          </label>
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

      {stabilityError ? (
        <p className="text-xs text-[var(--fm-status-err)]" role="alert">
          {stabilityError}
        </p>
      ) : null}
    </div>
  );
}
