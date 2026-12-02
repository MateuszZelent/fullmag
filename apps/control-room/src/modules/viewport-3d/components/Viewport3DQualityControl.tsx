"use client";

import {
  VIEWPORT_3D_CAPTURE_PROFILE_DESCRIPTION,
  VIEWPORT_3D_QUALITY_PROFILE_DESCRIPTIONS,
  VIEWPORT_3D_QUALITY_PROFILE_LABELS,
  VIEWPORT_3D_QUALITY_PROFILE_OPTIONS,
  type Viewport3DQualityProfileId,
} from "@/shared/viewport3dQualityLabels";

import { Choice } from "./Viewport3DSettingsPrimitives";

export interface Viewport3DQualityControlProps {
  readonly id?: string;
  readonly value: Viewport3DQualityProfileId | "capture";
  readonly onChange: (value: Viewport3DQualityProfileId) => void;
  readonly disabled?: boolean;
  readonly isTemporaryCapture?: boolean;
  readonly allowedProfiles?: readonly Viewport3DQualityProfileId[];
  readonly helpText?: string;
  readonly constrainedNote?: string | null;
}

/**
 * Modular 3D render quality profile selector shared by both the live 3D Viewport
 * settings inspector and constrained Analyze 3D visualizations.
 */
export function Viewport3DQualityControl({
  id = "fm-view-quality",
  value,
  onChange,
  disabled = false,
  isTemporaryCapture = false,
  allowedProfiles,
  helpText = "Quality controls render detail and GPU cost. Scientific preserves exact field colors.",
  constrainedNote = null,
}: Viewport3DQualityControlProps) {
  const baseOptions = allowedProfiles
    ? VIEWPORT_3D_QUALITY_PROFILE_OPTIONS.filter(([profileId]) =>
        allowedProfiles.includes(profileId),
      )
    : VIEWPORT_3D_QUALITY_PROFILE_OPTIONS;
  const qualityOptions =
    value === "capture"
      ? [...baseOptions, ["capture", "Capture"] as const]
      : baseOptions;

  const currentQualityLabel =
    value === "capture"
      ? "Capture"
      : VIEWPORT_3D_QUALITY_PROFILE_LABELS[value];
  const qualityDescription =
    value === "capture"
      ? VIEWPORT_3D_CAPTURE_PROFILE_DESCRIPTION
      : VIEWPORT_3D_QUALITY_PROFILE_DESCRIPTIONS[value];

  const helpId = `${id}-help`;
  const descId = `${id}-description`;
  const statusId = `${id}-status`;

  return (
    <>
      <Choice
        describedBy={`${helpId} ${descId}`}
        disabled={disabled}
        id={id}
        label="Quality profile"
        onChange={(next) => {
          if (next !== "capture") {
            onChange(next as Viewport3DQualityProfileId);
          }
        }}
        options={qualityOptions}
        value={value}
      />
      <p className="fm-viewport-3d-settings__help" id={helpId}>
        {helpText}
      </p>
      <p className="fm-viewport-3d-settings__help" id={descId}>
        {qualityDescription}
      </p>
      <p className="fm-viewport-3d-settings__status" id={statusId} role="status">
        {isTemporaryCapture
          ? `Active quality: ${currentQualityLabel}. Exporting PNG.`
          : `Active quality: ${currentQualityLabel}.`}
      </p>
      {constrainedNote ? (
        <p className="fm-viewport-3d-settings__help" role="note">
          {constrainedNote}
        </p>
      ) : null}
    </>
  );
}
