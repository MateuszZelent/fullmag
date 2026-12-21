"use client";

import { ArrowLeft, ArrowRight, Layers, SlidersHorizontal } from "lucide-react";
import type { JSX } from "react";

import type { ParametricModeFieldView } from "@/kernel/api/apiTypes";
import type { DecodedParametricCube } from "@/shared/codecs/parametricCubeCodec";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  convertSiToDisplayUnit,
  decodeCaseMultiIndex,
  encodeCaseMultiIndex,
  formatParametricNumber,
  getAxisScalarValueSi,
  normalizeDisplayUnit,
  resolveAxisGridLayout,
  type ParametricColorEncoding,
  type ParametricPointSelection,
  type ParametricXAxisChoice,
} from "./parametricWorkbenchModel";

export interface ParametricDimensionPivotBarProps {
  readonly cube: DecodedParametricCube;
  readonly xAxis: ParametricXAxisChoice;
  readonly onXAxisChange: (next: ParametricXAxisChoice) => void;
  readonly fixedCaseIndex: number;
  readonly onFixedCaseIndexChange: (caseIndex: number) => void;
  readonly fixedKIndex: number;
  readonly onFixedKIndexChange: (kIndex: number) => void;
  readonly useTrackedBranches: boolean;
  readonly onUseTrackedBranchesChange: (tracked: boolean) => void;
  readonly colorEncoding: ParametricColorEncoding;
  readonly onColorEncodingChange: (encoding: ParametricColorEncoding) => void;
  readonly modeFieldView: ParametricModeFieldView;
  readonly onModeFieldViewChange: (view: ParametricModeFieldView) => void;
  readonly selectedPoint: ParametricPointSelection | null;
  readonly stepNotice: string | null;
  readonly onStepBranch: (direction: -1 | 1) => void;
}

const TRACKING_MODE_OPTIONS = [
  { label: "Tracked Branches", value: "tracked" },
  { label: "Raw Mode Index", value: "raw" },
] as const;

const MODE_VIEW_OPTIONS: readonly { readonly label: string; readonly value: ParametricModeFieldView }[] = [
  { label: "Re", value: "real" },
  { label: "Im", value: "imag" },
  { label: "|δm|", value: "abs" },
  { label: "Phase", value: "phase" },
];

const COLOR_ENCODING_OPTIONS: readonly {
  readonly value: ParametricColorEncoding;
  readonly label: string;
}[] = [
  { value: "branch_id", label: "Tracked Branch ID" },
  { value: "raw_mode_index", label: "Raw Mode Index" },
  { value: "eta_fmr", label: "FMR Coupling η" },
  { value: "bls_intensity", label: "BLS Intensity" },
  { value: "ipr", label: "Localization (IPR)" },
  { value: "overlap_confidence", label: "Overlap Confidence" },
];

export function ParametricDimensionPivotBar({
  cube,
  xAxis,
  onXAxisChange,
  fixedCaseIndex,
  onFixedCaseIndexChange,
  fixedKIndex,
  onFixedKIndexChange,
  useTrackedBranches,
  onUseTrackedBranchesChange,
  colorEncoding,
  onColorEncodingChange,
  modeFieldView,
  onModeFieldViewChange,
  selectedPoint,
  stepNotice,
  onStepBranch,
}: ParametricDimensionPivotBarProps): JSX.Element {
  const layout = resolveAxisGridLayout(cube);
  const coords = decodeCaseMultiIndex(fixedCaseIndex, layout);
  const hasKDimension = cube.header.kCount > 1;
  const kCoordDisplay =
    cube.kPathS && fixedKIndex < cube.kPathS.length
      ? convertSiToDisplayUnit(cube.kPathS[fixedKIndex]!, "rad/m", "rad/μm")
      : fixedKIndex;

  return (
    <section
      aria-label="Parametric dimension pivot and slicer controls"
      className="fm-parametric-pivot"
      data-slot="parametric-pivot-bar"
    >
      <div className="fm-parametric-pivot__row">
        <div className="fm-parametric-pivot__group">
          <span className="fm-parametric-pivot__label">
            <SlidersHorizontal size={13} aria-hidden="true" data-icon />
            X-Axis
          </span>
          <div className="fm-parametric-pivot__axis-pills" role="group" aria-label="X-Axis dimension">
            {cube.axes.map((axis) => {
              const active = xAxis.kind === "sweep_axis" && xAxis.axisIndex === axis.index;
              const unit = normalizeDisplayUnit(axis.siUnit, axis.displayUnit);
              return (
                <button
                  key={axis.index}
                  type="button"
                  aria-pressed={active}
                  className={
                    active
                      ? "fm-parametric-pivot__pill fm-parametric-pivot__pill--active"
                      : "fm-parametric-pivot__pill"
                  }
                  data-slot={`parametric-xaxis-axis-${axis.index}`}
                  onClick={() => onXAxisChange({ kind: "sweep_axis", axisIndex: axis.index })}
                >
                  <span className="fm-sym">{axis.name}</span>
                  <span className="fm-parametric-pivot__unit">({unit})</span>
                </button>
              );
            })}
            {hasKDimension && (
              <button
                type="button"
                aria-pressed={xAxis.kind === "k_axis"}
                className={
                  xAxis.kind === "k_axis"
                    ? "fm-parametric-pivot__pill fm-parametric-pivot__pill--active"
                    : "fm-parametric-pivot__pill"
                }
                data-slot="parametric-xaxis-k"
                onClick={() => onXAxisChange({ kind: "k_axis" })}
              >
                <span className="fm-sym">k</span>
                <span className="fm-parametric-pivot__unit">(rad/μm)</span>
              </button>
            )}
          </div>
        </div>

        <div className="fm-parametric-pivot__group">
          <SegmentedControl
            aria-label="Branch labeling mode"
            columns={2}
            disabled={!cube.header.hasTracking}
            options={TRACKING_MODE_OPTIONS}
            value={useTrackedBranches && cube.header.hasTracking ? "tracked" : "raw"}
            onValueChange={(next) => onUseTrackedBranchesChange(next === "tracked")}
          />
        </div>

        <label className="fm-parametric-pivot__group fm-parametric-pivot__select-wrap">
          <span className="fm-parametric-pivot__label">Color</span>
          <select
            aria-label="Color encoding"
            className="fm-analysis-plots__select fm-parametric-pivot__select"
            data-slot="parametric-color-encoding"
            value={colorEncoding}
            onChange={(event) =>
              onColorEncodingChange(event.target.value as ParametricColorEncoding)
            }
          >
            {COLOR_ENCODING_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        </label>

        <div className="fm-parametric-pivot__group">
          <span className="fm-parametric-pivot__label">
            <Layers size={13} aria-hidden="true" data-icon />
            3D View
          </span>
          <SegmentedControl
            aria-label="3D mode field representation"
            columns={4}
            options={MODE_VIEW_OPTIONS}
            value={modeFieldView}
            onValueChange={onModeFieldViewChange}
          />
        </div>
      </div>

      {/* Scrubbable local in-memory sliders for every remaining inactive dimension */}
      <div className="fm-parametric-pivot__sliders">
        {cube.axes.map((axis) => {
          const isAxisActive = xAxis.kind === "sweep_axis" && xAxis.axisIndex === axis.index;
          if (isAxisActive) return null;
          if (!layout.isCartesianProduct) {
            // In zipped multi-axis sweeps, all sweep axes co-vary with caseIndex.
            // Suppress dead secondary sweep-axis sliders when plotting against a sweep axis,
            // and show a single case slider (axis 0) when plotting against k.
            if (xAxis.kind === "sweep_axis" || axis.index !== 0) return null;
          }
          const axisLen = layout.isCartesianProduct
            ? (layout.lengths[axis.index] ?? cube.header.caseCount)
            : cube.header.caseCount;
          if (axisLen <= 1) return null;
          const pos = layout.isCartesianProduct ? (coords[axis.index] ?? 0) : fixedCaseIndex;
          const unit = normalizeDisplayUnit(axis.siUnit, axis.displayUnit);
          const valDisp = convertSiToDisplayUnit(
            getAxisScalarValueSi(axis, fixedCaseIndex),
            axis.siUnit,
            unit,
          );
          return (
            <div className="fm-parametric-pivot__slider-row" key={axis.index}>
              <label
                className="fm-parametric-pivot__slider-label"
                htmlFor={`fm-param-slider-axis-${axis.index}`}
              >
                <span className="fm-sym">{axis.name}</span>
                <span className="fm-parametric-pivot__slider-value">
                  {formatParametricNumber(valDisp, 1, unit)}
                  {" · "}#{pos + 1}/{axisLen}
                </span>
              </label>
              <input
                id={`fm-param-slider-axis-${axis.index}`}
                aria-label={`Slice ${axis.name} index`}
                className="fm-parametric-pivot__range"
                data-slot={`parametric-slider-axis-${axis.index}`}
                max={axisLen - 1}
                min={0}
                step={1}
                type="range"
                value={pos}
                onChange={(event) => {
                  const nextPos = Number(event.target.value);
                  if (!Number.isFinite(nextPos)) return;
                  if (layout.isCartesianProduct) {
                    const nextCoords = [...coords];
                    nextCoords[axis.index] = nextPos;
                    onFixedCaseIndexChange(encodeCaseMultiIndex(nextCoords, layout));
                  } else {
                    onFixedCaseIndexChange(nextPos);
                  }
                }}
              />
            </div>
          );
        })}

        {hasKDimension && xAxis.kind !== "k_axis" && (
          <div className="fm-parametric-pivot__slider-row">
            <label className="fm-parametric-pivot__slider-label" htmlFor="fm-param-slider-k">
              <span className="fm-sym">k</span>
              <span className="fm-parametric-pivot__slider-value">
                {formatParametricNumber(kCoordDisplay, 2, "rad/μm")}
                {" · "}#{fixedKIndex + 1}/{cube.header.kCount}
              </span>
            </label>
            <input
              id="fm-param-slider-k"
              aria-label="Slice wavevector k index"
              className="fm-parametric-pivot__range"
              data-slot="parametric-slider-k"
              max={cube.header.kCount - 1}
              min={0}
              step={1}
              type="range"
              value={fixedKIndex}
              onChange={(event) => {
                const nextK = Number(event.target.value);
                if (Number.isFinite(nextK)) {
                  onFixedKIndexChange(nextK);
                }
              }}
            />
          </div>
        )}
      </div>

      <div className="fm-parametric-pivot__stepper">
        <div className="fm-parametric-pivot__step-buttons">
          <Button
            aria-label="Previous step along tracked branch (ArrowLeft)"
            data-slot="parametric-step-prev"
            disabled={!selectedPoint}
            size="sm"
            variant="secondary"
            onClick={() => onStepBranch(-1)}
          >
            <ArrowLeft size={13} aria-hidden="true" data-icon />
            Prev
          </Button>
          <Button
            aria-label="Next step along tracked branch (ArrowRight)"
            data-slot="parametric-step-next"
            disabled={!selectedPoint}
            size="sm"
            variant="secondary"
            onClick={() => onStepBranch(1)}
          >
            Next
            <ArrowRight size={13} aria-hidden="true" data-icon />
          </Button>
          <span className="fm-parametric-pivot__kbd-hint">← / → branch step</span>
        </div>

        <div className="fm-parametric-pivot__selection-summary">
          {selectedPoint ? (
            <>
              <Badge variant="accent">
                {selectedPoint.branchId >= 0
                  ? `Branch ${selectedPoint.branchId}`
                  : `Mode ${selectedPoint.modeIndex}`}
              </Badge>
              <span className="fm-parametric-pivot__mono">
                case {selectedPoint.caseIndex} · k {selectedPoint.kIndex} · m{" "}
                {selectedPoint.modeIndex} ·{" "}
                {formatParametricNumber(selectedPoint.freqHz * 1e-9, 3, "GHz")}
              </span>
              <Badge variant={selectedPoint.fieldRetained ? "success" : "warning"}>
                {selectedPoint.fieldRetained ? "3D retained" : "spectrum only"}
              </Badge>
            </>
          ) : (
            <span className="fm-parametric-pivot__muted">
              Click any point on a branch curve to synchronize with the 3D WebGL viewport
            </span>
          )}
          {stepNotice && (
            <Badge data-slot="parametric-step-notice" variant="warning">
              {stepNotice}
            </Badge>
          )}
        </div>
      </div>
    </section>
  );
}
