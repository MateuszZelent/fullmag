"use client";

import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import { selectViewport3DRenderMode, useViewport3DCommandState } from "../viewport3dStore";

const VISUALIZATION_MODE_OPTIONS = [
  { label: "Scientific", value: "scientific" },
  { label: "Presentation", value: "presentation" },
] as const;

export type Viewport3DVisualizationMode = "scientific" | "presentation";

export interface Viewport3DVisualizationModeControlProps {
  /** Optional controlled mode for embedded/constrained consumers (e.g. Analyze 3D). */
  readonly value?: Viewport3DVisualizationMode;
  /** Optional controlled handler; defaults to the live 3D viewport store when omitted. */
  readonly onValueChange?: (mode: Viewport3DVisualizationMode) => void;
  readonly disabled?: boolean;
  readonly helpText?: string;
}

export function Viewport3DVisualizationModeControl({
  value: controlledValue,
  onValueChange,
  disabled = false,
  helpText = "Scientific preserves exact field colors. Presentation shades field colors to reveal shape; use Scientific for quantitative color reading.",
}: Viewport3DVisualizationModeControlProps = {}) {
  const { appearance } = useViewport3DCommandState();
  const activeMode: Viewport3DVisualizationMode = controlledValue ?? appearance.renderMode;

  const handleChange = (renderMode: Viewport3DVisualizationMode) => {
    if (onValueChange) {
      onValueChange(renderMode);
      return;
    }
    selectViewport3DRenderMode(appearance.renderMode, renderMode);
  };

  return (
    <fieldset className="fm-viewport-3d-settings__group fm-viewport-3d__settings-section">
      <legend className="fm-viewport-3d-settings__legend">Visualization mode</legend>
      <div className="fm-viewport-3d-settings__field-list">
        <SegmentedControl
          aria-label="Visualization mode"
          columns={2}
          disabled={disabled}
          options={VISUALIZATION_MODE_OPTIONS}
          value={activeMode}
          onValueChange={handleChange}
        />
        <p className="fm-viewport-3d-settings__help">
          {helpText}
        </p>
      </div>
    </fieldset>
  );
}
