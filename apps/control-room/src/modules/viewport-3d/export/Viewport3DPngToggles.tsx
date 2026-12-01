"use client";

import { TogglePreference } from "../components/Viewport3DSettingsPrimitives";
import type { Viewport3DAppearancePreferences } from "../viewport3dAppearancePreferences";
import { viewport3dStore } from "../viewport3dStore";

export function Viewport3DPngToggles({ appearance, idPrefix, orientationWidgetsAvailable = true }: {
  appearance: Viewport3DAppearancePreferences;
  idPrefix: string;
  orientationWidgetsAvailable?: boolean;
}) {
  return (
    <>
      <TogglePreference
        checked={appearance.exportAnnotations}
        description="Include the reference scale and legend."
        id={`${idPrefix}-annotations`}
        label="Include annotations"
        onCheckedChange={(exportAnnotations) => viewport3dStore.setAppearance({ exportAnnotations })}
      />
      {orientationWidgetsAvailable ? (
        <TogglePreference
          checked={appearance.exportOrientationWidgets}
          description="Include the orientation widgets visible in the viewport."
          id={`${idPrefix}-orientation`}
          label="Include HSL sphere and view cube"
          onCheckedChange={(exportOrientationWidgets) => viewport3dStore.setAppearance({ exportOrientationWidgets })}
        />
      ) : null}
      <TogglePreference
        checked={appearance.exportAlignToAxis}
        description="Fit the model and align the PNG to the nearest X, Y or Z axis."
        id={`${idPrefix}-align`}
        label="Center and align to axis"
        onCheckedChange={(exportAlignToAxis) => viewport3dStore.setAppearance({ exportAlignToAxis })}
      />
    </>
  );
}
