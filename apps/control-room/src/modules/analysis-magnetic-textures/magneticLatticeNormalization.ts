/** Describe the support used for the radial pair-correlation normalization. */
export function describeLatticePairNormalization(model: string | null | undefined): {
  readonly label: string;
  readonly warning: string | null;
} {
  switch (model) {
    case "periodic_cell":
      return { label: "Periodic cell", warning: null };
    case "fdm_grid_rectangle":
      return { label: "FDM grid rectangle", warning: null };
    case "roi_rectangle":
      return { label: "ROI rectangle", warning: null };
    case "periodic_cell_ignores_mask":
      return { label: "Periodic cell", warning: "The active mask is excluded from the area calculation. The correlation may be biased." };
    case "fdm_grid_rectangle_ignores_mask":
      return { label: "FDM grid rectangle", warning: "The active mask is excluded from the area calculation. The correlation may be biased." };
    case "roi_rectangle_ignores_mask":
      return { label: "ROI rectangle", warning: "The active mask is excluded from the area calculation. The correlation may be biased." };
    case "site_bounding_box_estimate":
      return { label: "Bounding box of detected sites", warning: "The observation area was estimated from the sites. Edge corrections are approximate." };
    case "unsupported_oblique_periodic_strip":
      return { label: "Oblique periodic strip", warning: "Radial clipping for this geometry is unsupported." };
    default:
      return { label: "Unspecified", warning: "The source did not provide a recognized normalization model." };
  }
}
