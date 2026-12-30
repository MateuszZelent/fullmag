/**
 * Fit the current selection in the 3D Inspector. Keep planar navigation separate.
 */
export function inspectorFitCommandId(activeViewportMainModuleId: string | null | undefined): string {
  if (activeViewportMainModuleId === "field-map") return "field-map.fit";
  if (activeViewportMainModuleId === "viewport-3d") return "viewport-3d.fit-selection";
  return "viewport-3d.fit";
}
