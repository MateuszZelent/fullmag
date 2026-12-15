"use client";

import { ShieldAlert, ShieldCheck, Zap } from "lucide-react";
import { useId, useState } from "react";

import type { Matrix3x3 } from "@/shared/domain/material/elasticMath";
import {
  analyzePermittivitySpd,
  clonePermittivityUpper6,
  clonePiezoEVoigt,
  EPSILON_0_F_PER_M,
  findPiezoelectricPreset,
  matchPiezoelectricPresetId,
  PERMITTIVITY_UPPER6_LABELS,
  PIEZO_ROW_LABELS,
  PIEZO_VOIGT_COL_LABELS,
  PIEZOELECTRIC_PRESETS,
  type PermittivityUpper6,
  type PiezoelectricPresetSpec,
  type PiezoEVoigt3x6,
  validatePiezoelectricOrientation,
} from "@/shared/domain/physics/piezoelectricPresets";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { CrystalOrientationEditor } from "@/shared/ui/material/CrystalOrientationEditor";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";

export interface PiezoelectricModuleCardValue {
  readonly eVoigtCPerM2: PiezoEVoigt3x6;
  readonly epsilonSUpperFPerM: PermittivityUpper6;
  readonly freeChargeDensityCPerM3: number;
  readonly crystalRotationSo3?: Matrix3x3 | null;
}

export interface PiezoelectricModuleCardProps {
  readonly value: PiezoelectricModuleCardValue;
  readonly elasticRotation?: Matrix3x3 | null;
  readonly onChange?: (patch: Partial<PiezoelectricModuleCardValue>) => void;
  readonly onSelectPreset?: (preset: PiezoelectricPresetSpec) => void;
  readonly readOnly?: boolean;
}

type PermittivityDisplayMode = "relative" | "si";

export function PiezoelectricModuleCard({
  value,
  elasticRotation,
  onChange,
  onSelectPreset,
  readOnly = false,
}: PiezoelectricModuleCardProps) {
  const baseId = useId();
  const [epsDisplayMode, setEpsDisplayMode] = useState<PermittivityDisplayMode>("relative");

  const spd = analyzePermittivitySpd(value.epsilonSUpperFPerM);
  const chargeError = !Number.isFinite(value.freeChargeDensityCPerM3)
    ? "Free charge density ρ_free must be a finite number [C/m³]."
    : null;
  const activeError = spd.error ?? chargeError ??
    validatePiezoelectricOrientation(value.crystalRotationSo3, elasticRotation);
  const errorId = `${baseId}-error`;

  const matchedPreset = matchPiezoelectricPresetId(
    value.eVoigtCPerM2,
    value.epsilonSUpperFPerM,
    value.crystalRotationSo3,
  );

  const disabled = readOnly || !onChange;

  const handlePresetChange = (presetId: string) => {
    const preset = findPiezoelectricPreset(presetId);
    if (!preset) return;
    onChange?.({
      eVoigtCPerM2: clonePiezoEVoigt(preset.eVoigtCPerM2),
      epsilonSUpperFPerM: clonePermittivityUpper6(preset.epsilonSUpperFPerM),
      crystalRotationSo3: preset.crystalRotationSo3
        ? [
            [...preset.crystalRotationSo3[0]] as [number, number, number],
            [...preset.crystalRotationSo3[1]] as [number, number, number],
            [...preset.crystalRotationSo3[2]] as [number, number, number],
          ]
        : null,
    });
    onSelectPreset?.(preset);
  };

  const updateEVoigtCell = (rowIdx: 0 | 1 | 2, colIdx: 0 | 1 | 2 | 3 | 4 | 5, raw: string) => {
    const currentVal = value.eVoigtCPerM2[rowIdx][colIdx];
    const nextVal = parseFinite(raw, currentVal);
    const cloned = clonePiezoEVoigt(value.eVoigtCPerM2);
    cloned[rowIdx][colIdx] = nextVal;
    onChange?.({ eVoigtCPerM2: cloned });
  };

  const updateEpsEntry = (idx: 0 | 1 | 2 | 3 | 4 | 5, raw: string) => {
    const currentSi = value.epsilonSUpperFPerM[idx];
    const scale = epsDisplayMode === "relative" ? EPSILON_0_F_PER_M : 1;
    const nextDisplay = parseFinite(raw, currentSi / scale);
    const cloned = clonePermittivityUpper6(value.epsilonSUpperFPerM);
    cloned[idx] = nextDisplay * scale;
    onChange?.({ epsilonSUpperFPerM: cloned });
  };

  const formatEpsDisplay = (siValue: number): string => {
    if (!Number.isFinite(siValue)) return "0";
    if (epsDisplayMode === "relative") {
      const rel = siValue / EPSILON_0_F_PER_M;
      return String(Number(rel.toPrecision(6)));
    }
    return siValue === 0 ? "0" : siValue.toExponential(4);
  };

  return (
    <div
      className="flex flex-col gap-3 rounded-[var(--fm-radius-md)] border border-[var(--fm-border)] bg-[var(--fm-surface-2)] p-3"
      data-testid="piezoelectric-module-card"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-xs font-medium text-[var(--fm-text)]">
          <Zap aria-hidden="true" className="h-3.5 w-3.5 text-[var(--fm-accent)]" />
          <span>Coupled Piezoelectricity (IEEE 176)</span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          {!spd.valid ? (
            <Badge variant="danger">
              <ShieldAlert aria-hidden="true" className="mr-1 h-3 w-3" />
              SPD check failed
            </Badge>
          ) : (
            <Badge variant="success">
              <ShieldCheck aria-hidden="true" className="mr-1 h-3 w-3" />
              εˢ SPD verified
            </Badge>
          )}
          <Badge variant="secondary">FP64 · Voigt [11,22,33,23,13,12]</Badge>
        </div>
      </div>

      {/* Verified 5-preset SI selector */}
      <div className="flex flex-col gap-1 text-xs">
        <label
          className="text-[var(--fm-text-muted)]"
          htmlFor={`${baseId}-preset-select`}
        >
          Verified SI piezoelectric preset
        </label>
        <Select
          disabled={disabled}
          value={matchedPreset}
          onValueChange={handlePresetChange}
        >
          <SelectTrigger
            aria-label="Verified SI piezoelectric preset"
            id={`${baseId}-preset-select`}
          >
            <SelectValue placeholder="Select a verified SI crystal preset" />
          </SelectTrigger>
          <SelectContent>
            {PIEZOELECTRIC_PRESETS.map((preset) => (
              <SelectItem key={preset.id} value={preset.id}>
                {preset.label} — {preset.citation}
              </SelectItem>
            ))}
            <SelectItem disabled value="custom">
              Custom piezoelectric tensors
            </SelectItem>
          </SelectContent>
        </Select>
      </div>

      {/* 3x6 Piezoelectric stress tensor e_voigt_c_per_m2 */}
      <fieldset className="flex flex-col gap-1.5 rounded-[var(--fm-radius-sm)] border border-[var(--fm-border)] bg-[var(--fm-surface-1)] p-2 text-xs">
        <legend className="px-1 text-xs font-medium text-[var(--fm-text-muted)]">
          Piezoelectric stress tensor e [C/m²] (3 × 6 Voigt)
        </legend>
        <div className="grid grid-cols-7 items-center gap-1 text-center text-xs text-[var(--fm-text-muted)]">
          <span aria-hidden="true" />
          {PIEZO_VOIGT_COL_LABELS.map((col) => (
            <span key={col} className="font-mono">
              {col}
            </span>
          ))}
        </div>
        {([0, 1, 2] as const).map((rowIdx) => (
          <div key={rowIdx} className="grid grid-cols-7 items-center gap-1">
            <span className="font-mono text-xs text-[var(--fm-text-muted)]">
              {PIEZO_ROW_LABELS[rowIdx]}
            </span>
            {([0, 1, 2, 3, 4, 5] as const).map((colIdx) => {
              const cellVal = value.eVoigtCPerM2[rowIdx][colIdx];
              const inputId = `${baseId}-e-${rowIdx}-${colIdx}`;
              return (
                <Input
                  key={colIdx}
                  aria-invalid="false"
                  aria-label={`e_${rowIdx + 1}${PIEZO_VOIGT_COL_LABELS[colIdx]} C/m^2`}
                  className="px-1.5 font-mono text-xs"
                  disabled={disabled}
                  id={inputId}
                  inputMode="decimal"
                  step="any"
                  type="number"
                  value={String(cellVal)}
                  onChange={(e) => updateEVoigtCell(rowIdx, colIdx, e.target.value)}
                />
              );
            })}
          </div>
        ))}
      </fieldset>

      {/* 6-entry symmetric clamped permittivity epsilon_s_upper_f_per_m + live Sylvester SPD check */}
      <fieldset className="flex flex-col gap-2 rounded-[var(--fm-radius-sm)] border border-[var(--fm-border)] bg-[var(--fm-surface-1)] p-2 text-xs">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <legend className="px-1 text-xs font-medium text-[var(--fm-text-muted)]">
            Clamped permittivity εˢ upper triangle (
            {epsDisplayMode === "relative" ? "εˢ / ε₀" : "F/m"})
          </legend>
          <div className="flex items-center gap-1">
            <Button
              size="sm"
              type="button"
              variant={epsDisplayMode === "relative" ? "secondary" : "ghost"}
              onClick={() => setEpsDisplayMode("relative")}
            >
              Relative εᵣ
            </Button>
            <Button
              size="sm"
              type="button"
              variant={epsDisplayMode === "si" ? "secondary" : "ghost"}
              onClick={() => setEpsDisplayMode("si")}
            >
              SI [F/m]
            </Button>
          </div>
        </div>
        <div className="grid grid-cols-3 gap-1.5">
          {([0, 1, 2, 3, 4, 5] as const).map((idx) => {
            const labelText = PERMITTIVITY_UPPER6_LABELS[idx];
            const inputId = `${baseId}-eps-${idx}`;
            return (
              <div key={idx} className="flex flex-col gap-0.5">
                <label
                  className="font-mono text-xs text-[var(--fm-text-muted)]"
                  htmlFor={inputId}
                >
                  {labelText}
                </label>
                <Input
                  aria-describedby={spd.valid ? undefined : errorId}
                  aria-invalid={spd.valid ? "false" : "true"}
                  aria-label={`Clamped permittivity ${labelText} (${epsDisplayMode === "relative" ? "relative" : "F/m"})`}
                  className="font-mono text-xs"
                  disabled={disabled}
                  id={inputId}
                  inputMode="decimal"
                  step="any"
                  type="number"
                  value={formatEpsDisplay(value.epsilonSUpperFPerM[idx])}
                  onChange={(e) => updateEpsEntry(idx, e.target.value)}
                />
              </div>
            );
          })}
        </div>
        <div
          className="flex flex-wrap items-center justify-between gap-1.5 rounded-[var(--fm-radius-sm)] bg-[var(--fm-surface-2)] px-2 py-1 font-mono text-xs text-[var(--fm-text-muted)]"
          data-testid="piezo-sylvester-readout"
        >
          <span>Sylvester SPD minors:</span>
          <span>
            Δ₁={Number.isFinite(spd.delta1) ? spd.delta1.toExponential(2) : "NaN"} · Δ₂=
            {Number.isFinite(spd.delta2) ? spd.delta2.toExponential(2) : "NaN"} · Δ₃=
            {Number.isFinite(spd.delta3) ? spd.delta3.toExponential(2) : "NaN"}
          </span>
        </div>
      </fieldset>

      <PiezoelectricChargeAndOrientation
        value={value}
        elasticRotation={elasticRotation}
        onChange={onChange}
        readOnly={readOnly}
        chargeErrorId={chargeError ? errorId : undefined}
      />
      {activeError ? (
        <div
          className="flex items-start gap-1.5 rounded-[var(--fm-radius-sm)] border border-[var(--fm-status-err)]/40 bg-[var(--fm-surface-1)] px-2 py-1.5 text-xs text-[var(--fm-status-err)]"
          id={errorId}
          role="alert"
        >
          <ShieldAlert aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
          <span>{activeError}</span>
        </div>
      ) : null}
    </div>
  );
}

function parseFinite(raw: string, fallback: number): number {
  const parsed = Number(raw);
  return Number.isFinite(parsed) ? parsed : fallback;
}

function PiezoelectricChargeAndOrientation({
  value, elasticRotation, onChange, readOnly, chargeErrorId,
}: PiezoelectricModuleCardProps & { readonly chargeErrorId?: string }) {
  const inputId = useId();
  const disabled = readOnly || !onChange;
  return (
    <div role="group" aria-label="Piezoelectric charge and crystal axes" className="flex flex-col gap-2">
      <div className="grid grid-cols-2 items-end gap-2 text-xs">
        <div className="flex flex-col gap-1">
          <label
            className="text-[var(--fm-text-muted)]"
            htmlFor={inputId}
          >
            Free charge density ρ_free [C/m³]
          </label>
          <Input
            aria-describedby={chargeErrorId}
            aria-invalid={chargeErrorId ? "true" : "false"}
            aria-label="Free volume charge density C/m^3"
            className="font-mono text-xs"
            disabled={disabled}
            id={inputId}
            inputMode="decimal"
            step="any"
            type="number"
            value={String(value.freeChargeDensityCPerM3)}
            onChange={(e) =>
              onChange?.({
                freeChargeDensityCPerM3: parseFinite(
                  e.target.value,
                  value.freeChargeDensityCPerM3,
                ),
              })
            }
          />
        </div>
        <div className="flex flex-col gap-1 text-xs text-[var(--fm-text-muted)]">
          <span>Crystal-to-lab orientation</span>
          <div className="flex items-center gap-1.5 rounded-[var(--fm-radius-sm)] border border-[var(--fm-border)] bg-[var(--fm-surface-1)] px-2 py-1.5 text-[var(--fm-text)]">
            <span>
              {value.crystalRotationSo3 ? "Explicit SO(3) cut matrix" : "Inherits elasticity SO(3)"}
            </span>
          </div>
        </div>
      </div>

      <CrystalOrientationEditor
        value={value.crystalRotationSo3 ?? null}
        disabled={disabled}
        readOnly={readOnly}
        inheritedRotation={elasticRotation}
        inheritedLabel="Uses the elastic crystal axes, or the lab axes if no cut is set."
        toggleLabel="Explicit piezoelectric orientation"
        onChange={(crystalRotationSo3) => onChange?.({ crystalRotationSo3 })}
      />
    </div>
  );
}
