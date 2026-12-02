"use client";

import { useState, type ReactNode } from "react";
import { Crop, Maximize } from "lucide-react";

import type { PlanarCropState } from "@/kernel/api/apiTypes";
import {
  formatPlanarAspectModeLabel,
  PLANAR_ASPECT_MODES,
  type PlanarAspectMode,
} from "@/kernel/visualization/planarSectionModel";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import { FormField } from "../primitives/FormField";
import { InspectorGroup } from "../primitives/InspectorGroup";
import { type CropField, planarCropFromEdit } from "./PlanarCropViewSection.model";
import { formatLengthInUnit, selectAdaptiveBoundsUnit } from "./planarFormatting";
import { PlanarSliderRow } from "./PlanarSliderRow";

type FullBounds = readonly [number, number, number, number];

const FIELDS: readonly { field: CropField; axis: "u" | "v"; bound: "min" | "max"; boundsIndex: number }[] = [
  { field: "u_min_m", axis: "u", bound: "min", boundsIndex: 0 },
  { field: "u_max_m", axis: "u", bound: "max", boundsIndex: 1 },
  { field: "v_min_m", axis: "v", bound: "min", boundsIndex: 2 },
  { field: "v_max_m", axis: "v", bound: "max", boundsIndex: 3 },
];

/**
 * Crop window and view of the 2D section (plan §2.4 block 5). The crop
 * resamples the backend window; zoom, Aspect, and Fit only change the view.
 */
export function PlanarCropViewSection({
  aspectMode = "1:1",
  axisLabels,
  crop,
  fullBounds,
  quality,
  zoom,
  onAspectModeChange,
  onClear,
  onCrop,
  onFit,
  onZoomChange,
}: {
  aspectMode?: PlanarAspectMode;
  axisLabels: { u: string; v: string };
  crop: PlanarCropState | null;
  /** Full u/v bounds of the uncropped frame; null when no sample is available. */
  fullBounds: FullBounds | null;
  quality?: ReactNode;
  zoom: number;
  onAspectModeChange?: (mode: PlanarAspectMode) => void;
  onClear: () => void;
  onCrop: (crop: PlanarCropState) => void;
  onFit: () => void;
  onZoomChange?: (zoom: number) => void;
}) {
  const [drafts, setDrafts] = useState<Partial<Record<CropField, string>>>({});
  const [errors, setErrors] = useState<Partial<Record<CropField, string>>>({});
  const base: PlanarCropState | null = crop ?? (fullBounds
    ? { u_min_m: fullBounds[0], u_max_m: fullBounds[1], v_min_m: fullBounds[2], v_max_m: fullBounds[3] }
    : null);
  const lengthUnit = base
    ? selectAdaptiveBoundsUnit([base.u_min_m, base.u_max_m, base.v_min_m, base.v_max_m])
    : "nm";

  const commit = (field: CropField, raw: string) => {
    if (!base) {
      setErrors({ [field]: "The section frame is not available yet." });
      return;
    }
    const result = planarCropFromEdit(base, field, raw, lengthUnit);
    if ("error" in result) {
      setErrors({ [field]: result.error });
      return;
    }
    setErrors({});
    setDrafts({});
    onCrop(result.crop);
  };

  return (
    <InspectorGroup
      collapsible
      defaultOpen={false}
      icon={<Crop aria-hidden="true" size={16} strokeWidth={1.75} />}
      summary={crop ? `Cropped · ${Math.round(zoom * 100)}%` : `Full · ${Math.round(zoom * 100)}%`}
      title="Crop and view"
      variant="nav"
    >
      <div className="fm-planar-crop-grid">
        {FIELDS.map(({ field, axis, bound, boundsIndex }) => (
          <FormField
            key={field}
            error={errors[field]}
            inline={false}
            label={`${axisLabels[axis]} ${bound}`}
            placeholder={fullBounds ? formatLengthInUnit(fullBounds[boundsIndex]!, lengthUnit) : "—"}
            type="number"
            unit={lengthUnit}
            value={drafts[field] ?? (crop ? formatLengthInUnit(crop[field], lengthUnit) : "")}
            onBlur={(event) => { if (drafts[field] !== undefined) commit(field, event.currentTarget.value); }}
            onChange={(event) => {
              const value = event.currentTarget.value;
              setDrafts((current) => ({ ...current, [field]: value }));
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.nativeEvent.isComposing && event.keyCode !== 229) {
                event.preventDefault();
                commit(field, event.currentTarget.value);
              } else if (event.key === "Escape") {
                setDrafts((current) => ({ ...current, [field]: undefined }));
                setErrors({});
              }
            }}
          />
        ))}
      </div>
      <div className="fm-inspector-toolbar">
        <Button
          disabled={!crop}
          disabledReason="No crop is set."
          size="sm"
          type="button"
          variant="secondary"
          onClick={() => {
            setDrafts({});
            setErrors({});
            onClear();
          }}
        >
          Clear crop
        </Button>
        <Button size="sm" type="button" variant="secondary" onClick={onFit}>
          <Maximize aria-hidden="true" size={14} /> Fit
        </Button>
      </div>
      {onAspectModeChange ? (
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Aspect ratio</span>
          <SegmentedControl<PlanarAspectMode>
            aria-label="Aspect ratio"
            options={PLANAR_ASPECT_MODES.map((mode) => ({
              label: formatPlanarAspectModeLabel(mode),
              value: mode,
            }))}
            value={aspectMode}
            onValueChange={(value) => onAspectModeChange(value)}
          />
        </div>
      ) : null}
      {onZoomChange ? (
        <PlanarSliderRow
          formatValue={(value) => `${Math.round(value * 100)}%`}
          label="Zoom"
          max={16}
          min={0.25}
          step={0.25}
          value={zoom}
          onChange={onZoomChange}
        />
      ) : null}
      {quality}
    </InspectorGroup>
  );
}
