"use client";

import { useId, useState } from "react";
import { AlertTriangle, Compass, Info } from "lucide-react";

import {
  DEFAULT_SHAPE_NORMAL,
  hasOutOfPlaneShapeNormalComponent,
  normalizeShapeNormal,
} from "@/shared/domain/material/elasticMath";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";

export interface ShapeNormalVectorEditorProps {
  readonly value: readonly [number, number, number];
  readonly onChange?: (next: [number, number, number]) => void;
  readonly disabled?: boolean;
  readonly active?: boolean;
}

const PRESETS: readonly { readonly id: string; readonly label: string; readonly vec: [number, number, number] }[] = [
  { id: "z", label: "ẑ [0, 0, 1]", vec: [0, 0, 1] },
  { id: "x", label: "x̂ [1, 0, 0]", vec: [1, 0, 0] },
  { id: "y", label: "ŷ [0, 1, 0]", vec: [0, 1, 0] },
];

function formatComponent(v: number): string {
  if (!Number.isFinite(v)) return "0";
  if (Math.abs(v) < 1e-12) return "0";
  return String(Number(v.toPrecision(6)));
}

function formatUnitPreview(unit: readonly [number, number, number]): string {
  return `[${unit.map((c) => Number(c.toFixed(4))).join(", ")}]`;
}

export function ShapeNormalVectorEditor({
  value,
  onChange,
  disabled = false,
  active = true,
}: ShapeNormalVectorEditorProps) {
  const baseId = useId();
  const errorId = `${baseId}-error`;
  const hintId = `${baseId}-hint`;

  const propSignature = value.map(formatComponent).join(",");
  const [prevSignature, setPrevSignature] = useState(propSignature);
  const [rawStrings, setRawStrings] = useState<[string, string, string]>([
    formatComponent(value[0]),
    formatComponent(value[1]),
    formatComponent(value[2]),
  ]);

  if (propSignature !== prevSignature) {
    setPrevSignature(propSignature);
    setRawStrings([
      formatComponent(value[0]),
      formatComponent(value[1]),
      formatComponent(value[2]),
    ]);
  }

  const parsedDraft = rawStrings.map((raw) => {
    const trimmed = raw.trim();
    if (!trimmed || /^[+-]?\.?$/.test(trimmed) || /[eE][+-]?$/.test(trimmed)) {
      return Number.NaN;
    }
    return Number(trimmed);
  }) as [number, number, number];

  const hasParseError = parsedDraft.some((n) => !Number.isFinite(n));
  const normCheck = normalizeShapeNormal(hasParseError ? value : parsedDraft);
  const validationError = hasParseError
    ? "Enter finite numeric components [nx, ny, nz] for surface normal n\u2080."
    : active && !normCheck.ok
      ? normCheck.error
      : null;

  const isInvalid = validationError !== null;
  const outOfPlane = !isInvalid && hasOutOfPlaneShapeNormalComponent(hasParseError ? value : parsedDraft);
  const needsNormalize = normCheck.ok && Math.abs(normCheck.norm - 1) > 1e-6;

  const handleComponentChange = (index: 0 | 1 | 2, nextRaw: string) => {
    const nextStrings: [string, string, string] = [...rawStrings] as [string, string, string];
    nextStrings[index] = nextRaw;
    setRawStrings(nextStrings);
    const trimmed = nextRaw.trim();
    if (!trimmed || /^[+-]?\.?$/.test(trimmed) || /[eE][+-]?$/.test(trimmed)) {
      return;
    }
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed)) return;
    const nextVec: [number, number, number] = [value[0], value[1], value[2]];
    nextVec[index] = parsed;
    onChange?.(nextVec);
  };

  const handleNormalizeClick = () => {
    const res = normalizeShapeNormal(value);
    if (res.ok) {
      onChange?.(res.unit);
    } else {
      onChange?.([...DEFAULT_SHAPE_NORMAL] as [number, number, number]);
    }
  };

  const describedBy = isInvalid ? `${errorId} ${hintId}` : hintId;

  return (
    <fieldset
      className="flex flex-col gap-2 rounded-[var(--fm-radius-sm)] border border-[var(--fm-border)] bg-[var(--fm-surface-1)] p-2.5"
      data-testid="shape-normal-editor"
    >
      <legend className="flex items-center gap-1.5 px-1 text-xs font-medium text-[var(--fm-text)]">
        <Compass aria-hidden="true" className="h-3.5 w-3.5 text-[var(--fm-accent)]" />
        <span>Reference film / surface normal n₀</span>
      </legend>

      <div className="flex flex-wrap items-center justify-between gap-1.5 text-xs">
        <span className="font-mono text-[var(--fm-text-muted)]" data-testid="shape-normal-live-unit">
          {normCheck.ok
            ? `n̂₀ = ${formatUnitPreview(normCheck.unit)} · ‖n₀‖₂ = ${Number(normCheck.norm.toPrecision(4))}`
            : "‖n₀‖₂ = 0 (invalid zero vector)"}
        </span>
        <div className="flex items-center gap-1">
          {PRESETS.map((preset) => (
            <Button
              key={preset.id}
              disabled={disabled || !onChange}
              size="sm"
              type="button"
              variant="ghost"
              onClick={() => onChange?.([...preset.vec])}
            >
              {preset.label}
            </Button>
          ))}
          <Button
            disabled={disabled || !onChange || !normCheck.ok || !needsNormalize}
            size="sm"
            type="button"
            variant="secondary"
            onClick={handleNormalizeClick}
          >
            Normalize
          </Button>
        </div>
      </div>

      <div className="grid grid-cols-3 gap-2 text-xs">
        {(["nx", "ny", "nz"] as const).map((axis, idx) => {
          const inputId = `${baseId}-${axis}`;
          return (
            <div key={axis} className="flex flex-col gap-1">
              <label
                className="font-mono text-xs text-[var(--fm-text-muted)]"
                htmlFor={inputId}
              >
                {axis}
              </label>
              <Input
                aria-describedby={describedBy}
                aria-invalid={isInvalid ? "true" : "false"}
                className="font-mono text-xs"
                disabled={disabled || !onChange}
                id={inputId}
                inputMode="decimal"
                name={`shape_normal_${axis}`}
                type="text"
                value={rawStrings[idx as 0 | 1 | 2]}
                onChange={(e) => handleComponentChange(idx as 0 | 1 | 2, e.target.value)}
              />
            </div>
          );
        })}
      </div>

      {isInvalid ? (
        <p
          className="flex items-center gap-1.5 text-xs text-[var(--fm-status-err)]"
          id={errorId}
          role="alert"
        >
          <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
          <span>{validationError}</span>
        </p>
      ) : null}

      <div
        className="flex items-start gap-1.5 rounded-[var(--fm-radius-sm)] bg-[var(--fm-surface-2)] px-2 py-1.5 text-xs text-[var(--fm-text-muted)]"
        data-testid="shape-normal-plane-stress-hint"
        id={hintId}
      >
        <Info aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--fm-accent)]" />
        <div className="flex flex-col gap-0.5">
          <span>
            Unit normal is normalized automatically on commit (<code>shape_normal</code>).
          </span>
          <span>
            <strong>PlaneStress2D hint:</strong> Monolayer FDM (<code>N_z = 1</code>) requires an
            in-plane normal (<code>n_z = 0</code>). Out-of-plane normals (e.g.{" "}
            <code>[0, 0, 1]</code>) require 3D Virieux thickness (<code>N_z &ge; 2</code>) or 3D
            FEM.
          </span>
          {outOfPlane ? (
            <div className="pt-0.5">
              <Badge variant="warning">Out-of-plane n_z ≠ 0 · Requires 3D (N_z ≥ 2 or FEM)</Badge>
            </div>
          ) : null}
        </div>
      </div>
    </fieldset>
  );
}
