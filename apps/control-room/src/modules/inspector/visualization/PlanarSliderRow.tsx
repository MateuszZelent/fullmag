"use client";

import type { ReactNode } from "react";

import { Slider } from "@/shared/ui/Slider";

import { InspectorPropertyRow } from "../primitives/InspectorPropertyRow";
import { formatTabularReadout } from "./planarFormatting";

function defaultStepDecimals(step: number): number {
  if (!Number.isFinite(step) || step >= 1) return 0;
  return Math.min(3, Math.ceil(-Math.log10(step)));
}

/**
 * Recessed-track range slider with inline tabular value readout matching the
 * `docs/design/inspector-redesign` control recipe (Catppuccin Mocha & Latte).
 */
export function PlanarSliderRow({
  disabled = false,
  formatValue,
  hint,
  label,
  max,
  min,
  step,
  symbol,
  value,
  onChange,
}: {
  disabled?: boolean;
  formatValue?: (value: number) => string;
  hint?: string;
  label: string;
  max: number;
  min: number;
  step: number;
  symbol?: ReactNode;
  value: number;
  onChange: (value: number) => void;
}) {
  const safeValue = Number.isFinite(value) ? Math.min(max, Math.max(min, value)) : min;
  const formatDisplay = (numeric: number) =>
    formatTabularReadout(
      formatValue
        ? formatValue(numeric)
        : numeric.toFixed(defaultStepDecimals(step)),
    );
  const displayText = formatDisplay(safeValue);

  return (
    <InspectorPropertyRow
      className="fm-planar-slider-row"
      description={hint}
      label={
        <span className="fm-planar-slider-row__label">
          <span>{label}</span>
          {symbol}
        </span>
      }
      layout="inline"
    >
      <div
        className="fm-planar-slider-well"
        data-disabled={disabled || undefined}
        data-slot="planar-slider-well"
      >
        <Slider
          aria-label={label}
          className="fm-planar-slider"
          data-slot="visualization-number-control"
          disabled={disabled}
          max={max}
          min={min}
          step={step}
          value={[safeValue]}
          valueText={formatDisplay}
          onValueChange={([nextValue]: number[]) => {
            if (nextValue !== undefined && Number.isFinite(nextValue)) {
              onChange(nextValue);
            }
          }}
        />
        <output className="fm-planar-slider__value">{displayText}</output>
      </div>
    </InspectorPropertyRow>
  );
}
