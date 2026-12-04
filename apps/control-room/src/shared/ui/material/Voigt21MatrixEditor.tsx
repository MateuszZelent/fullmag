"use client";

import { useMemo, useState } from "react";

import {
  checkCholeskyBorn6x6,
  unpackVoigt21To6x6,
  validateVoigt21Psd,
  VOIGT21_DIAGONAL_INDICES,
  VOIGT_SHORT_LABELS,
  voigtUpperIndex,
} from "@/shared/domain/material/elasticMath";
import { Button } from "@/shared/ui/Button";

export interface Voigt21MatrixEditorProps {
  readonly value: readonly number[];
  readonly onChange: (next: number[]) => void;
  readonly mode: "stiffness" | "viscosity";
  readonly disabled?: boolean;
  readonly readOnly?: boolean;
  readonly ariaLabelPrefix?: string;
}

type StiffnessDisplayUnit = "GPa" | "Pa";
type ViscosityDisplayUnit = "Pa·s" | "mPa·s";
type DisplayUnit = StiffnessDisplayUnit | ViscosityDisplayUnit;

const DIAGONAL_INDEX_SET = new Set<number>(VOIGT21_DIAGONAL_INDICES);

function scaleForUnit(unit: DisplayUnit): number {
  switch (unit) {
    case "GPa":
      return 1e9;
    case "Pa":
      return 1;
    case "Pa·s":
      return 1;
    case "mPa·s":
      return 1e-3;
  }
}

function formatScaledValue(siValue: number, unit: DisplayUnit): string {
  if (!Number.isFinite(siValue)) return "";
  if (siValue === 0) return "0";
  const scaled = siValue / scaleForUnit(unit);
  if (Math.abs(scaled) >= 1e-3 && Math.abs(scaled) < 1e6) {
    return String(Number(scaled.toPrecision(6)));
  }
  return scaled.toExponential(3);
}

function normalizeUpper21(value: readonly number[]): number[] {
  const out = new Array<number>(21).fill(0);
  for (let i = 0; i < 21; i += 1) {
    const entry = value[i];
    out[i] = typeof entry === "number" && Number.isFinite(entry) ? entry : 0;
  }
  return out;
}

export function Voigt21MatrixEditor({
  value,
  onChange,
  mode,
  disabled = false,
  readOnly = false,
  ariaLabelPrefix,
}: Voigt21MatrixEditorProps) {
  const [unit, setUnit] = useState<DisplayUnit>(mode === "stiffness" ? "GPa" : "Pa·s");
  const [editingText, setEditingText] = useState<Record<number, string>>({});
  const [pasteOpen, setPasteOpen] = useState(false);
  const [pasteText, setPasteText] = useState("");
  const [pasteFeedback, setPasteFeedback] = useState<string | null>(null);
  const [copyStatus, setCopyStatus] = useState<string | null>(null);

  const normalized = useMemo(() => normalizeUpper21(value), [value]);
  const effectiveUnit: DisplayUnit =
    mode === "stiffness"
      ? unit === "Pa" || unit === "GPa"
        ? unit
        : "GPa"
      : unit === "Pa·s" || unit === "mPa·s"
        ? unit
        : "Pa·s";
  const unitOptions: readonly DisplayUnit[] =
    mode === "stiffness" ? ["GPa", "Pa"] : ["Pa·s", "mPa·s"];
  const scale = scaleForUnit(effectiveUnit);

  const validation = useMemo(() => {
    if (mode === "stiffness") {
      const mat = unpackVoigt21To6x6(normalized);
      const cholesky = checkCholeskyBorn6x6(mat);
      if (cholesky.ok) {
        const minPivot = Math.min(...cholesky.pivots);
        return {
          ok: true,
          message: `Born SPD \u2713 (min pivot ${formatScaledValue(minPivot, "GPa")} GPa)`,
        };
      }
      return {
        ok: false,
        message: `Born SPD failed at pivot k = ${cholesky.failedIndex + 1} (${cholesky.error})`,
      };
    }
    const psd = validateVoigt21Psd(normalized);
    if (psd.ok) {
      return {
        ok: true,
        message: `PSD \u2713 (\u03bb_min = ${psd.minEigenvalue.toExponential(2)} Pa\u00b7s)`,
      };
    }
    return {
      ok: false,
      message:
        psd.minEigenvalue !== null
          ? `Not PSD (\u03bb_min = ${psd.minEigenvalue.toExponential(2)} < 0)`
          : psd.error,
    };
  }, [mode, normalized]);

  const labelPrefix = ariaLabelPrefix ?? (mode === "stiffness" ? "Stiffness C" : "Viscosity \u03b7");

  const handleCellChange = (idx: number, raw: string) => {
    setEditingText((prev) => ({ ...prev, [idx]: raw }));
    const trimmed = raw.trim();
    if (!trimmed) {
      const next = [...normalized];
      next[idx] = 0;
      onChange(next);
      return;
    }
    const parsed = Number(trimmed);
    if (Number.isFinite(parsed)) {
      const next = [...normalized];
      next[idx] = parsed * scale;
      onChange(next);
    }
  };

  const handleCellBlur = (idx: number) => {
    setEditingText((prev) => {
      if (!(idx in prev)) return prev;
      const next = { ...prev };
      delete next[idx];
      return next;
    });
  };

  const handleCopy21 = () => {
    const formatted = normalized.map((v) => formatScaledValue(v, effectiveUnit)).join(", ");
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(formatted).catch(() => {});
    }
    setCopyStatus(`Copied 21 values (${effectiveUnit})`);
  };

  const handleApplyPaste = () => {
    const tokens = pasteText
      .replace(/[[\](){}]/g, " ")
      .split(/[\s,;]+/)
      .map((t) => t.trim())
      .filter((t) => t.length > 0);
    if (tokens.length !== 21) {
      setPasteFeedback(`Expected 21 values in ${effectiveUnit}, got ${tokens.length}.`);
      return;
    }
    const parsed = tokens.map((t) => Number(t));
    if (parsed.some((n) => !Number.isFinite(n))) {
      setPasteFeedback("All 21 pasted entries must be finite decimal numbers.");
      return;
    }
    onChange(parsed.map((n) => n * scale));
    setEditingText({});
    setPasteFeedback(null);
    setPasteText("");
    setPasteOpen(false);
  };

  return (
    <div
      className="voigt21-editor"
      data-mode={mode}
      data-slot="voigt21-matrix-editor"
      data-valid={validation.ok ? "true" : "false"}
    >
      <div className="voigt21-toolbar">
        <div className="voigt21-unit-switch" role="group" aria-label="Voigt-21 display unit">
          {unitOptions.map((candidate) => (
            <Button
              key={candidate}
              aria-pressed={effectiveUnit === candidate}
              disabled={disabled}
              size="sm"
              type="button"
              variant={effectiveUnit === candidate ? "secondary" : "ghost"}
              onClick={() => {
                setEditingText({});
                setUnit(candidate);
              }}
            >
              {candidate}
            </Button>
          ))}
        </div>
        {!readOnly ? (
          <div className="voigt21-actions">
            <Button
              disabled={disabled}
              size="sm"
              type="button"
              variant="ghost"
              onClick={handleCopy21}
            >
              Copy 21
            </Button>
            <Button
              disabled={disabled}
              size="sm"
              type="button"
              variant="ghost"
              onClick={() => {
                setPasteOpen((prev) => !prev);
                setPasteFeedback(null);
              }}
            >
              Paste 21
            </Button>
          </div>
        ) : null}
      </div>

      {copyStatus ? (
        <div className="voigt21-hint" role="status">
          {copyStatus}
        </div>
      ) : null}

      {pasteOpen && !readOnly ? (
        <div className="voigt21-paste-bar" data-slot="voigt21-paste-bar">
          <input
            aria-label={`Paste 21 upper-triangular values in ${effectiveUnit}`}
            className="voigt21-paste-input"
            disabled={disabled}
            placeholder={`21 values in ${effectiveUnit} (comma or space separated)`}
            type="text"
            value={pasteText}
            onChange={(event) => setPasteText(event.target.value)}
          />
          <Button
            disabled={disabled}
            size="sm"
            type="button"
            variant="secondary"
            onClick={handleApplyPaste}
          >
            Apply 21
          </Button>
          {pasteFeedback ? (
            <div className="validation-pill validation-pill--error" role="alert">
              {pasteFeedback}
            </div>
          ) : null}
        </div>
      ) : null}

      <div className="voigt21-grid" role="grid" aria-label={`${labelPrefix} 6x6 symmetric matrix`}>
        <div className="voigt21-grid__corner" aria-hidden="true">
          {effectiveUnit}
        </div>
        {VOIGT_SHORT_LABELS.map((colLabel) => (
          <div key={`col-${colLabel}`} className="voigt21-grid__header" role="columnheader">
            {colLabel}
          </div>
        ))}

        {VOIGT_SHORT_LABELS.map((rowLabel, r) => (
          <div key={`row-${rowLabel}`} className="voigt21-grid__row" role="row">
            <div className="voigt21-grid__row-header" role="rowheader">
              {rowLabel}
            </div>
            {VOIGT_SHORT_LABELS.map((_colLabel, c) => {
              const idx = voigtUpperIndex(r, c);
              const isUpper = r <= c;
              const isDiag = DIAGONAL_INDEX_SET.has(idx);
              const displayValue =
                idx in editingText ? editingText[idx]! : formatScaledValue(normalized[idx]!, effectiveUnit);

              if (!isUpper || readOnly) {
                return (
                  <div
                    key={`cell-${r}-${c}`}
                    className={
                      isUpper
                        ? isDiag
                          ? "voigt21-grid__cell voigt21-grid__cell--diag"
                          : "voigt21-grid__cell"
                        : "voigt21-grid__cell voigt21-grid__cell--mirror"
                    }
                    data-diagonal={isDiag ? "true" : undefined}
                    data-voigt-index={idx}
                    role="gridcell"
                  >
                    {formatScaledValue(normalized[idx]!, effectiveUnit)}
                  </div>
                );
              }

              return (
                <div
                  key={`cell-${r}-${c}`}
                  className={
                    isDiag
                      ? "voigt21-grid__cell voigt21-grid__cell--diag"
                      : "voigt21-grid__cell"
                  }
                  data-diagonal={isDiag ? "true" : undefined}
                  role="gridcell"
                >
                  <input
                    aria-label={`${labelPrefix}${r + 1}${c + 1}`}
                    className="voigt21-grid__input"
                    data-voigt-index={idx}
                    disabled={disabled}
                    inputMode="decimal"
                    type="text"
                    value={displayValue}
                    onBlur={() => handleCellBlur(idx)}
                    onChange={(event) => handleCellChange(idx, event.target.value)}
                  />
                </div>
              );
            })}
          </div>
        ))}
      </div>

      <div
        className={
          validation.ok
            ? "validation-pill validation-pill--ok"
            : "validation-pill validation-pill--error"
        }
        data-validation-status={validation.ok ? "ok" : "error"}
        role="status"
      >
        {validation.message}
      </div>
    </div>
  );
}
