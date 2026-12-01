import { MathUtils, OrthographicCamera, PerspectiveCamera, Vector3, type Camera } from "three";

import { resolveViewport3DCameraDepthRange } from "./layers/viewport3DCameraClip";
import type { Viewport3DBounds } from "./viewport3dRenderModel";

const CAPTURE_FIT_MARGIN = 1.24;
const captureLayouts = new WeakMap<HTMLCanvasElement, Array<{ update: () => void; priority: number }>>();

export function registerViewport3DCaptureLayout(canvas: HTMLCanvasElement, update: () => void, priority: number): () => void {
  const layouts = captureLayouts.get(canvas) ?? [];
  const entry = { update, priority };
  layouts.push(entry);
  layouts.sort((left, right) => left.priority - right.priority);
  captureLayouts.set(canvas, layouts);
  return () => {
    const index = layouts.indexOf(entry);
    if (index >= 0) layouts.splice(index, 1);
    if (layouts.length === 0 && captureLayouts.get(canvas) === layouts) captureLayouts.delete(canvas);
  };
}

export function updateViewport3DCaptureLayouts(canvas: HTMLCanvasElement): void {
  for (const layout of captureLayouts.get(canvas) ?? []) layout.update();
}

/** Frames the scene through the existing projection without passing a pose through camera controls. */
export function alignViewport3DCaptureCamera(camera: Camera, bounds: Viewport3DBounds, aspect: number): (() => void) | null {
  if (!(camera instanceof PerspectiveCamera || camera instanceof OrthographicCamera)) return null;
  if (!bounds.center.every(Number.isFinite) || !bounds.size.every((size) => Number.isFinite(size) && size >= 0)) return null;
  const span = Math.max(...bounds.size);
  if (span <= 0) return null;

  const towardEye = camera.getWorldDirection(new Vector3()).negate();
  const { x, y, z } = towardEye;
  const axis = Math.abs(x) >= Math.max(Math.abs(y), Math.abs(z)) ? 0 : Math.abs(y) >= Math.abs(z) ? 1 : 2;
  const upAxis = axis === 2 ? 1 : 2;
  const horizontalAxis = axis === 0 ? 1 : 0;
  const direction = new Vector3().setComponent(axis, towardEye.getComponent(axis) < 0 ? -1 : 1);
  const center = new Vector3(...bounds.center);
  const halfHeight = CAPTURE_FIT_MARGIN / 2 * Math.max(bounds.size[upAxis], bounds.size[horizontalAxis] / aspect, span * 0.001);
  const halfDepth = bounds.size[axis] / 2;
  const original: Camera = camera instanceof PerspectiveCamera ? new PerspectiveCamera() : new OrthographicCamera();
  original.copy(camera, false);

  let distance: number;
  if (camera instanceof PerspectiveCamera) {
    const verticalSlope = Math.tan(MathUtils.degToRad(camera.getEffectiveFOV() / 2));
    distance = halfDepth + halfHeight / verticalSlope;
    camera.aspect = aspect;
    camera.filmOffset = 0;
  } else {
    distance = halfDepth + span;
    camera.left = -halfHeight * aspect;
    camera.right = halfHeight * aspect;
    camera.top = halfHeight;
    camera.bottom = -halfHeight;
    camera.zoom = 1;
  }
  if (camera.view?.enabled) camera.clearViewOffset();
  camera.position.copy(center).addScaledVector(direction, distance);
  camera.up.set(0, 0, 0).setComponent(upAxis, 1);
  camera.lookAt(center);
  const { near, far } = resolveViewport3DCameraDepthRange(bounds, camera.position, direction.negate(), distance);
  camera.near = near;
  camera.far = far;
  camera.updateProjectionMatrix();
  camera.updateMatrixWorld(true);

  return () => {
    (camera as Camera).copy(original, false);
    camera.updateMatrixWorld(true);
  };
}
