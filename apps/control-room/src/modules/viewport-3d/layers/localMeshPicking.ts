import { Matrix4, type Object3D } from "three";
import type { LocalMeshEdit, LocalMeshRule, LocalMeshTarget } from "@/shared/domain/mesh/localRules";
import type { WoodpileCrossing } from "./woodpilePreview";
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

export function allowsCrossingExclusion(rule: LocalMeshRule | null, hit: WoodpileCrossing) {
  return rule?.enabled === true && rule.target.kind === "layers" &&
    (rule.target.layer == null || rule.target.layer === hit.layer) &&
    (rule.target.state == null || rule.target.state === hit.state) && rule.target.inner_state === hit.inner_state;
}

export function crossingMarkerEdit(
  rule: LocalMeshRule | null, hit: WoodpileCrossing, action: "one" | "all" | "exclude",
): LocalMeshEdit | null {
  if (action === "exclude") {
    if (!rule || !allowsCrossingExclusion(rule, hit)) return null;
    const excluded = new Set(rule.exclude ?? []);
    const overrides = { ...rule.overrides };
    delete overrides[hit.id];
    if (excluded.has(hit.id)) excluded.delete(hit.id);
    else excluded.add(hit.id);
    return { ruleId: rule.id, patch: { exclude: [...excluded], overrides } };
  }
  const contact = { state: hit.state, ...(hit.inner_state ? { inner_state: hit.inner_state } : {}) };
  const target: LocalMeshTarget = action === "all"
    ? { kind: "layers", layer: hit.layer, zone: "core", ...contact }
    : { kind: "crossing", hit_id: hit.id, zone: "core", ...contact };
  return { target, patch: { frame: "object" } };
}
