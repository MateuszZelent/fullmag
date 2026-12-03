import { Raycaster } from "three";

/** One renderer draws the scientific scene first and annotations after effects. */
export const VIEWPORT_3D_HUD_LAYER = 31;
export const VIEWPORT_3D_ORIENTATION_LAYER = 30;

export function viewport3DHudMask(annotations: boolean, orientationWidgets: boolean): number {
  return (annotations ? 1 << VIEWPORT_3D_HUD_LAYER : 0) |
    (orientationWidgets ? 1 << VIEWPORT_3D_ORIENTATION_LAYER : 0);
}

export function createViewport3DHudRaycaster(): Raycaster {
  const raycaster = new Raycaster();
  raycaster.layers.mask = viewport3DHudMask(true, true);
  return raycaster;
}

/** The HUD owns only its extra event layer, never the scene raycaster's mask. */
export function enableViewport3DHudRaycasting(raycaster: Raycaster): () => void {
  const addedLayers = viewport3DHudMask(true, true) & ~raycaster.layers.mask;
  raycaster.layers.mask |= addedLayers;
  return () => {
    raycaster.layers.mask &= ~addedLayers;
  };
}
