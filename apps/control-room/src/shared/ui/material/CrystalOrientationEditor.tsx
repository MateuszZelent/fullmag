"use client";

import { useId, useMemo, useState } from "react";

import {
  analyzeCrystalRotationSo3,
  CRYSTAL_ORIENTATION_PRESETS,
  crystalRotationFromMiller,
  IDENTITY_3X3,
  type Matrix3x3,
  orthonormalizeRotationSo3,
} from "@/shared/domain/material/elasticMath";
import { Button } from "@/shared/ui/Button";

export interface CrystalOrientationEditorProps {
  readonly value: Matrix3x3 | null;
  readonly onChange: (next: Matrix3x3 | null) => void;
  readonly disabled?: boolean;
  readonly readOnly?: boolean;
  readonly toggleLabel?: string;
  readonly inheritedRotation?: Matrix3x3 | null;
  readonly inheritedLabel?: string;
}

const ROW_LABELS = ["x\u0302_lab", "y\u0302_lab", "z\u0302_lab"] as const;
const COL_LABELS = ["c\u2081", "c\u2082", "c\u2083"] as const;

function formatMatrixEntry(val: number): string {
  if (!Number.isFinite(val)) return "";
  if (Math.abs(val) < 1e-15) return "0";
  if (Math.abs(val - 1) < 1e-12) return "1";
  if (Math.abs(val + 1) < 1e-12) return "-1";
  return Number(val.toFixed(6)).toString();
}

export function CrystalOrientationEditor({
  value,
  onChange,
  disabled = false,
  readOnly = false,
  toggleLabel = "Custom crystal orientation (SO(3))",
  inheritedRotation,
  inheritedLabel = "Aligned with lab axes (Identity I₃)",
}: CrystalOrientationEditorProps) {
  const presetSelectId = useId();
  const [millerX, setMillerX] = useState<[string, string, string]>(["1", "-1", "0"]);
  const [millerZ, setMillerZ] = useState<[string, string, string]>(["1", "1", "1"]);
  const [millerError, setMillerError] = useState<string | null>(null);
  const [editingCells, setEditingCells] = useState<Record<string, string>>({});

  const analysis = useMemo(
    () => (value ? analyzeCrystalRotationSo3(value) : null),
    [value],
  );

  const handleToggleEnabled = () => {
    if (disabled || readOnly) return;
    setMillerError(null);
    setEditingCells({});
    if (value === null) {
      const initial = inheritedRotation ?? IDENTITY_3X3;
      onChange([[...initial[0]], [...initial[1]], [...initial[2]]]);
    } else {
      onChange(null);
    }
  };

  const handlePresetChange = (presetId: string) => {
    const preset = CRYSTAL_ORIENTATION_PRESETS.find((item) => item.id === presetId);
    if (!preset) return;
    setMillerX([
      String(preset.millerX[0]),
      String(preset.millerX[1]),
      String(preset.millerX[2]),
    ]);
    setMillerZ([
      String(preset.millerZ[0]),
      String(preset.millerZ[1]),
      String(preset.millerZ[2]),
    ]);
    setMillerError(null);
    setEditingCells({});
    onChange([
      [...preset.matrix[0]],
      [...preset.matrix[1]],
      [...preset.matrix[2]],
    ]);
  };

  const handleBuildFromMiller = () => {
    const parsedX = millerX.map((s) => Number(s.trim())) as [number, number, number];
    const parsedZ = millerZ.map((s) => Number(s.trim())) as [number, number, number];
    const built = crystalRotationFromMiller(parsedX, parsedZ);
    if (!built.ok) {
      setMillerError(built.error);
      return;
    }
    setMillerError(null);
    setEditingCells({});
    onChange(built.matrix);
  };

  const handleCellChange = (r: number, c: number, raw: string) => {
    if (!value) return;
    const key = `${r}-${c}`;
    setEditingCells((prev) => ({ ...prev, [key]: raw }));
    const parsed = Number(raw.trim());
    if (raw.trim().length > 0 && Number.isFinite(parsed)) {
      const next: [[number, number, number], [number, number, number], [number, number, number]] = [
        [value[0][0], value[0][1], value[0][2]],
        [value[1][0], value[1][1], value[1][2]],
        [value[2][0], value[2][1], value[2][2]],
      ];
      next[r]![c] = parsed;
      onChange(next);
    }
  };

  const handleCellBlur = (r: number, c: number) => {
    const key = `${r}-${c}`;
    setEditingCells((prev) => {
      if (!(key in prev)) return prev;
      const next = { ...prev };
      delete next[key];
      return next;
    });
  };

  const handleOrthonormalize = () => {
    if (!value) return;
    const snapped = orthonormalizeRotationSo3(value);
    if (!snapped.ok) {
      setMillerError(snapped.error);
      return;
    }
    setMillerError(null);
    setEditingCells({});
    onChange(snapped.matrix);
  };

  return (
    <div
      className="so3-editor"
      data-enabled={value !== null ? "true" : "false"}
      data-slot="crystal-orientation-editor"
    >
      <div className="so3-header">
        {!readOnly ? (
          <label className="so3-toggle">
            <input
              aria-label={toggleLabel}
              checked={value !== null}
              disabled={disabled}
              type="checkbox"
              onChange={handleToggleEnabled}
            />
            <span>{toggleLabel}</span>
          </label>
        ) : (
          <span className="so3-readonly-label">Crystal orientation (SO(3))</span>
        )}
        {value === null ? (
          <span className="so3-identity-note">{inheritedLabel}</span>
        ) : null}
      </div>

      {value !== null ? (
        <>
          {!readOnly ? (
            <div className="so3-builders">
              <div className="so3-preset-row">
                <label className="so3-sublabel" htmlFor={presetSelectId}>
                  Orientation preset
                </label>
                <select
                  aria-label="Crystal orientation preset"
                  className="fm-material-library__select"
                  defaultValue=""
                  disabled={disabled}
                  id={presetSelectId}
                  onChange={(event) => {
                    if (event.target.value) {
                      handlePresetChange(event.target.value);
                    }
                  }}
                >
                  <option value="">Choose preset…</option>
                  {CRYSTAL_ORIENTATION_PRESETS.map((preset) => (
                    <option key={preset.id} value={preset.id}>
                      {preset.label}
                    </option>
                  ))}
                </select>
              </div>

              <div className="so3-miller-row" data-slot="so3-miller-builder">
                <div className="so3-miller-group">
                  <span className="so3-sublabel">x_lab // [h k l]</span>
                  <div className="so3-miller-inputs">
                    {[0, 1, 2].map((i) => (
                      <input
                        key={`mx-${i}`}
                        aria-label={`Miller x[${i}]`}
                        className="so3-cell-input"
                        disabled={disabled}
                        inputMode="decimal"
                        type="text"
                        value={millerX[i]}
                        onChange={(event) => {
                          const next: [string, string, string] = [...millerX];
                          next[i] = event.target.value;
                          setMillerX(next);
                        }}
                      />
                    ))}
                  </div>
                </div>
                <div className="so3-miller-group">
                  <span className="so3-sublabel">z_lab // [h k l]</span>
                  <div className="so3-miller-inputs">
                    {[0, 1, 2].map((i) => (
                      <input
                        key={`mz-${i}`}
                        aria-label={`Miller z[${i}]`}
                        className="so3-cell-input"
                        disabled={disabled}
                        inputMode="decimal"
                        type="text"
                        value={millerZ[i]}
                        onChange={(event) => {
                          const next: [string, string, string] = [...millerZ];
                          next[i] = event.target.value;
                          setMillerZ(next);
                        }}
                      />
                    ))}
                  </div>
                </div>
                <Button
                  disabled={disabled}
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={handleBuildFromMiller}
                >
                  Build R from Miller
                </Button>
              </div>
              {millerError ? (
                <div className="validation-pill validation-pill--error" role="alert">
                  {millerError}
                </div>
              ) : null}
            </div>
          ) : null}

          <div
            className="so3-matrix-grid"
            role="grid"
            aria-label="Crystal rotation SO(3) 3x3 matrix"
          >
            <div className="so3-matrix-grid__corner" aria-hidden="true">
              R
            </div>
            {COL_LABELS.map((col) => (
              <div key={col} className="so3-matrix-grid__header" role="columnheader">
                {col}
              </div>
            ))}
            {ROW_LABELS.map((rowLabel, r) => (
              <div key={rowLabel} className="so3-matrix-grid__row" role="row">
                <div className="so3-matrix-grid__row-header" role="rowheader">
                  {rowLabel}
                </div>
                {[0, 1, 2].map((c) => {
                  const key = `${r}-${c}`;
                  const cellText =
                    key in editingCells
                      ? editingCells[key]!
                      : formatMatrixEntry(value[r]![c]!);
                  if (readOnly) {
                    return (
                      <div
                        key={key}
                        className="so3-matrix-grid__cell"
                        data-so3-cell={key}
                        role="gridcell"
                      >
                        {formatMatrixEntry(value[r]![c]!)}
                      </div>
                    );
                  }
                  return (
                    <div key={key} className="so3-matrix-grid__cell" role="gridcell">
                      <input
                        aria-label={`R[${r + 1},${c + 1}]`}
                        className="so3-cell-input"
                        data-so3-cell={key}
                        disabled={disabled}
                        inputMode="decimal"
                        type="text"
                        value={cellText}
                        onBlur={() => handleCellBlur(r, c)}
                        onChange={(event) => handleCellChange(r, c, event.target.value)}
                      />
                    </div>
                  );
                })}
              </div>
            ))}
          </div>

          {analysis ? (
            <div className="so3-status-bar">
              <div
                className={
                  analysis.valid
                    ? "validation-pill validation-pill--ok"
                    : "validation-pill validation-pill--error"
                }
                data-validation-status={analysis.valid ? "ok" : "error"}
                role="status"
              >
                {analysis.valid
                  ? `SO(3) valid \u2713 \u00b7 det(R) = ${analysis.det >= 0 ? "+" : ""}${analysis.det.toFixed(6)} \u00b7 max|R\u1d40R \u2212 I| = ${analysis.maxOrthoError.toExponential(1)}`
                  : `${analysis.error ?? "Invalid SO(3)"} (det = ${Number.isFinite(analysis.det) ? analysis.det.toFixed(6) : "NaN"}, max|R\u1d40R \u2212 I| = ${Number.isFinite(analysis.maxOrthoError) ? analysis.maxOrthoError.toExponential(1) : "NaN"})`}
              </div>
              {!readOnly ? (
                <Button
                  disabled={disabled}
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={handleOrthonormalize}
                >
                  Orthonormalize
                </Button>
              ) : null}
            </div>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
