import { type PlanarSectionGeometry } from "@/kernel/visualization/planarSectionModel";

import { parseLengthToMeters, type PlanarLengthUnit } from "./planarFormatting";

/** Fraction of the requested normal position in the active SI length unit, clamped to the section. */
export function sectionFractionFromLength(
  raw: string,
  geometry: PlanarSectionGeometry,
  unit: PlanarLengthUnit = "nm",
): number | null {
  if (geometry.normalExtent <= 0) return null;
  const meters = parseLengthToMeters(raw, unit);
  if (meters === null) return null;
  const fraction = (meters - geometry.normalMin) / geometry.normalExtent;
  return Math.min(1, Math.max(0, fraction));
}

/** Fraction of the requested normal position in nm, clamped to the section. */
export function sectionFractionFromNanometres(
  raw: string,
  geometry: PlanarSectionGeometry,
): number | null {
  return sectionFractionFromLength(raw, geometry, "nm");
}
