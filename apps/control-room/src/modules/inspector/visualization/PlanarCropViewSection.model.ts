import type { PlanarCropState } from "@/kernel/api/apiTypes";

import { parseLengthToMeters, type PlanarLengthUnit } from "./planarFormatting";

export type CropField = keyof PlanarCropState;

/** Validates one edited crop limit against the other three; errors name the edited field. */
export function planarCropFromEdit(
  base: PlanarCropState,
  field: CropField,
  raw: string,
  unit: PlanarLengthUnit = "nm",
): { crop: PlanarCropState } | { error: string } {
  const meters = parseLengthToMeters(raw, unit);
  if (meters === null) return { error: `Enter a finite value in ${unit}.` };
  const crop = { ...base, [field]: meters };
  if (crop.u_min_m >= crop.u_max_m) {
    return { error: field.endsWith("min_m") ? "Minimum must be below the maximum." : "Maximum must be above the minimum." };
  }
  if (crop.v_min_m >= crop.v_max_m) {
    return { error: field.endsWith("min_m") ? "Minimum must be below the maximum." : "Maximum must be above the minimum." };
  }
  return { crop };
}
