import { Matrix4, type Object3D } from "three";
import type { Viewport3DPrimitiveObject } from "../viewport3dPrimitiveModel";
import { unwrapGeometryWithTransform } from "./previewGeometryBuilder";
import { composePrimitiveObjectWorldMatrix } from "./textureSurfacePreviewGeometry";

export function localGeometry(object?: Viewport3DPrimitiveObject | null) {
  return unwrapGeometryWithTransform(object?.rawGeometry ?? {},
    object ? composePrimitiveObjectWorldMatrix(object) : new Matrix4());
}

/** Intersections are distance ordered. Only authored faces or a published part of
 * the edited object may supply a point. Helper and bounds meshes have no owner. */
export function selectedSurface<T extends { object: Object3D }>(
  hits: readonly T[], owner: string, back: boolean, stale = false,
): T | undefined {
  for (let n = 0; n < hits.length; n++) {
    const hit = hits[back ? hits.length - n - 1 : n]!;
    const mesh = hit.object;
    const part = mesh.userData.viewportMeshPartSurface === true;
    if (mesh.type !== "Mesh" || (part && stale)) continue;
    const id = part ? mesh.parent?.userData.meshRuleSurfaceOwner : mesh.userData.meshRuleSurfaceOwner;
    if (id !== owner) continue;
    let node: Object3D | null = mesh;
    while (node?.visible) node = node.parent;
    if (!node) return hit;
  }
  return undefined;
}

/** The same signal owns all subscriptions, including the keyboard outside the canvas. */
export function bindLocalMeshEvents(
  canvas: HTMLCanvasElement, keys: Window,
  down: (event: PointerEvent) => void, move: (event: PointerEvent) => void,
  finish: (event?: PointerEvent) => void,
) {
  const controls = new AbortController();
  const options = { capture: true, signal: controls.signal };
  canvas.addEventListener("pointerdown", down, options);
  canvas.addEventListener("pointermove", move, options);
  canvas.addEventListener("pointerup", finish, options);
  canvas.addEventListener("pointercancel", finish, options);
  canvas.addEventListener("lostpointercapture", finish, options);
  keys.addEventListener("keydown", (event) => {
    if (event.key === "Escape") finish();
  }, options);
  keys.addEventListener("blur", () => finish(), options);
  return () => {
    controls.abort();
    finish();
  };
}
