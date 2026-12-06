import type { Viewport3DBounds } from "./viewport3dRenderModel";

export type Viewport3DTrimMode = "off" | "plane" | "box" | "corner";
export type Viewport3DTrimScope = "scene" | "selected";
export type Viewport3DTrimAxis = "x" | "y" | "z";
export type Viewport3DTrimPreset =
  | "half-x"
  | "half-y"
  | "half-z"
  | "quarter"
  | "octant"
  | "slab-z";

export type Viewport3DDynamicPeelMode = "depth-plane" | "radial-sphere";
export type Viewport3DDynamicPeelStyle = "alpha" | "dither";

export interface Viewport3DTrimState {
  readonly mode: Viewport3DTrimMode;
  readonly scope: Viewport3DTrimScope;
  readonly axis: Viewport3DTrimAxis;
  /** Normalized plane position along axis in [0, 1] relative to target/scene bounds. */
  readonly position: number;
  /** Flip kept half-space (or inverted box/corner). */
  readonly invert: boolean;
  /** Plane tilt azimuth angle in degrees [-180, 180]. */
  readonly azimuthDeg: number;
  /** Plane tilt elevation angle in degrees [-90, 90]. */
  readonly elevationDeg: number;
  /** Normalized kept box lower bounds in [0, 1]^3. */
  readonly boxMin: readonly [number, number, number];
  /** Normalized kept box upper bounds in [0, 1]^3. */
  readonly boxMax: readonly [number, number, number];
  /** Normalized removed corner/octant apex in [0, 1]^3. */
  readonly cornerOrigin: readonly [number, number, number];
  /** Signs of the removed octant along X, Y, Z (+1 removes > origin, -1 removes < origin). */
  readonly cornerSign: readonly [1 | -1, 1 | -1, 1 | -1];
  /** Render solid/textured/field-colored interior cross-section caps. */
  readonly showCap: boolean;
  /** Render subtle translucent trim plane / region guide in 3D. */
  readonly showGuide: boolean;
}

export interface Viewport3DDynamicCameraPeelState {
  readonly enabled: boolean;
  readonly scope: Viewport3DTrimScope;
  readonly mode: Viewport3DDynamicPeelMode;
  readonly style: Viewport3DDynamicPeelStyle;
  /** Normalized peel depth reach in [0, 1.5] relative to target/scene radius. */
  readonly depthFraction: number;
  /** Normalized fade band width in [0.05, 1] relative to target/scene radius. */
  readonly softnessFraction: number;
  /** Subtle edge highlight inside the fade band (zero color impact outside fade band). */
  readonly highlightRim: boolean;
}

export interface ResolvedViewport3DTrimPlane {
  readonly normal: [number, number, number];
  readonly sweepAxis: [number, number, number];
  readonly point: [number, number, number];
  /** Plane equation `dot(normal, p) + constant >= 0` is KEPT, `< 0` is DISCARDED. */
  readonly constant: number;
  readonly basisU: [number, number, number];
  readonly basisV: [number, number, number];
  readonly spanU: number;
  readonly spanV: number;
}

export interface ResolvedViewport3DTrimBox {
  readonly min: [number, number, number];
  readonly max: [number, number, number];
}

export interface ResolvedViewport3DTrimCorner {
  readonly origin: [number, number, number];
  readonly sign: [1 | -1, 1 | -1, 1 | -1];
}

export interface ResolvedViewport3DDynamicPeelRange {
  readonly active: boolean;
  readonly near: number;
  readonly far: number;
}

export const DEFAULT_VIEWPORT_3D_TRIM_STATE: Viewport3DTrimState = {
  mode: "off",
  scope: "scene",
  axis: "x",
  position: 0.5,
  invert: false,
  azimuthDeg: 0,
  elevationDeg: 0,
  boxMin: [0, 0, 0],
  boxMax: [1, 1, 1],
  cornerOrigin: [0.5, 0.5, 0.5],
  // Faces FullMag's default isometric camera (+X, -Y, +Z) so Octant opens the front corner.
  cornerSign: [1, -1, 1],
  showCap: true,
  showGuide: true,
};

export const DEFAULT_VIEWPORT_3D_DYNAMIC_CAMERA_PEEL_STATE: Viewport3DDynamicCameraPeelState = {
  enabled: false,
  scope: "scene",
  mode: "depth-plane",
  style: "alpha",
  depthFraction: 0.55,
  softnessFraction: 0.35,
  highlightRim: true,
};

const MIN_BOX_SPAN = 0.02;

function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.max(min, Math.min(max, value));
}

function normalizeSign(value: number | undefined, fallback: 1 | -1): 1 | -1 {
  if (value === 1 || value === -1) return value;
  return fallback;
}

export function normalizeViewport3DTrimState(
  patch: Partial<Viewport3DTrimState>,
  current: Viewport3DTrimState = DEFAULT_VIEWPORT_3D_TRIM_STATE,
): Viewport3DTrimState {
  const mode: Viewport3DTrimMode =
    patch.mode === "off" ||
    patch.mode === "plane" ||
    patch.mode === "box" ||
    patch.mode === "corner"
      ? patch.mode
      : current.mode;
  const scope: Viewport3DTrimScope =
    patch.scope === "scene" || patch.scope === "selected"
      ? patch.scope
      : current.scope;
  const axis: Viewport3DTrimAxis =
    patch.axis === "x" || patch.axis === "y" || patch.axis === "z"
      ? patch.axis
      : current.axis;
  const position = clamp(patch.position ?? current.position, 0, 1);
  const invert = patch.invert ?? current.invert;
  const azimuthDeg = clamp(patch.azimuthDeg ?? current.azimuthDeg, -180, 180);
  const elevationDeg = clamp(patch.elevationDeg ?? current.elevationDeg, -90, 90);

  const rawBoxMin = patch.boxMin ?? current.boxMin;
  const rawBoxMax = patch.boxMax ?? current.boxMax;
  const boxMin: [number, number, number] = [0, 0, 0];
  const boxMax: [number, number, number] = [1, 1, 1];
  for (let i = 0; i < 3; i += 1) {
    const lo = clamp(rawBoxMin[i] ?? 0, 0, 1 - MIN_BOX_SPAN);
    const hi = clamp(rawBoxMax[i] ?? 1, lo + MIN_BOX_SPAN, 1);
    boxMin[i] = lo;
    boxMax[i] = hi;
  }

  const rawOrigin = patch.cornerOrigin ?? current.cornerOrigin;
  const cornerOrigin: [number, number, number] = [
    clamp(rawOrigin[0] ?? 0.5, 0, 1),
    clamp(rawOrigin[1] ?? 0.5, 0, 1),
    clamp(rawOrigin[2] ?? 0.5, 0, 1),
  ];
  const rawSign = patch.cornerSign ?? current.cornerSign;
  const cornerSign: [1 | -1, 1 | -1, 1 | -1] = [
    normalizeSign(rawSign[0], current.cornerSign[0]),
    normalizeSign(rawSign[1], current.cornerSign[1]),
    normalizeSign(rawSign[2], current.cornerSign[2]),
  ];

  return {
    mode,
    scope,
    axis,
    position,
    invert,
    azimuthDeg,
    elevationDeg,
    boxMin,
    boxMax,
    cornerOrigin,
    cornerSign,
    showCap: patch.showCap ?? current.showCap,
    showGuide: patch.showGuide ?? current.showGuide,
  };
}

export function normalizeViewport3DDynamicCameraPeelState(
  patch: Partial<Viewport3DDynamicCameraPeelState>,
  current: Viewport3DDynamicCameraPeelState = DEFAULT_VIEWPORT_3D_DYNAMIC_CAMERA_PEEL_STATE,
): Viewport3DDynamicCameraPeelState {
  const scope: Viewport3DTrimScope =
    patch.scope === "scene" || patch.scope === "selected"
      ? patch.scope
      : current.scope;
  const mode: Viewport3DDynamicPeelMode =
    patch.mode === "depth-plane" || patch.mode === "radial-sphere"
      ? patch.mode
      : current.mode;
  const style: Viewport3DDynamicPeelStyle =
    patch.style === "alpha" || patch.style === "dither"
      ? patch.style
      : current.style;
  return {
    enabled: patch.enabled ?? current.enabled,
    scope,
    mode,
    style,
    depthFraction: clamp(patch.depthFraction ?? current.depthFraction, 0, 1.5),
    softnessFraction: clamp(
      patch.softnessFraction ?? current.softnessFraction,
      0.05,
      1,
    ),
    highlightRim: patch.highlightRim ?? current.highlightRim,
  };
}

export function sameViewport3DTrimState(
  left: Viewport3DTrimState,
  right: Viewport3DTrimState,
): boolean {
  return (
    left.mode === right.mode &&
    left.scope === right.scope &&
    left.axis === right.axis &&
    left.position === right.position &&
    left.invert === right.invert &&
    left.azimuthDeg === right.azimuthDeg &&
    left.elevationDeg === right.elevationDeg &&
    left.boxMin[0] === right.boxMin[0] &&
    left.boxMin[1] === right.boxMin[1] &&
    left.boxMin[2] === right.boxMin[2] &&
    left.boxMax[0] === right.boxMax[0] &&
    left.boxMax[1] === right.boxMax[1] &&
    left.boxMax[2] === right.boxMax[2] &&
    left.cornerOrigin[0] === right.cornerOrigin[0] &&
    left.cornerOrigin[1] === right.cornerOrigin[1] &&
    left.cornerOrigin[2] === right.cornerOrigin[2] &&
    left.cornerSign[0] === right.cornerSign[0] &&
    left.cornerSign[1] === right.cornerSign[1] &&
    left.cornerSign[2] === right.cornerSign[2] &&
    left.showCap === right.showCap &&
    left.showGuide === right.showGuide
  );
}

export function sameViewport3DDynamicCameraPeelState(
  left: Viewport3DDynamicCameraPeelState,
  right: Viewport3DDynamicCameraPeelState,
): boolean {
  return (
    left.enabled === right.enabled &&
    left.scope === right.scope &&
    left.mode === right.mode &&
    left.style === right.style &&
    left.depthFraction === right.depthFraction &&
    left.softnessFraction === right.softnessFraction &&
    left.highlightRim === right.highlightRim
  );
}

export function applyViewport3DTrimPreset(
  current: Viewport3DTrimState,
  preset: Viewport3DTrimPreset,
): Viewport3DTrimState {
  switch (preset) {
    case "half-x":
      return normalizeViewport3DTrimState(
        {
          mode: "plane",
          axis: "x",
          position: 0.5,
          invert: false,
          azimuthDeg: 0,
          elevationDeg: 0,
          showCap: true,
        },
        current,
      );
    case "half-y":
      return normalizeViewport3DTrimState(
        {
          mode: "plane",
          axis: "y",
          position: 0.5,
          invert: false,
          azimuthDeg: 0,
          elevationDeg: 0,
          showCap: true,
        },
        current,
      );
    case "half-z":
      return normalizeViewport3DTrimState(
        {
          mode: "plane",
          axis: "z",
          position: 0.5,
          invert: false,
          azimuthDeg: 0,
          elevationDeg: 0,
          showCap: true,
        },
        current,
      );
    case "quarter":
      return normalizeViewport3DTrimState(
        {
          mode: "corner",
          cornerOrigin: [0.5, 0.5, 0],
          cornerSign: [1, -1, 1],
          showCap: true,
        },
        current,
      );
    case "octant":
      return normalizeViewport3DTrimState(
        {
          mode: "corner",
          cornerOrigin: [0.5, 0.5, 0.5],
          cornerSign: [1, -1, 1],
          showCap: true,
        },
        current,
      );
    case "slab-z":
      return normalizeViewport3DTrimState(
        {
          mode: "box",
          boxMin: [0, 0, 0.28],
          boxMax: [1, 1, 0.72],
          showCap: true,
        },
        current,
      );
  }
}

export function resolveViewport3DTrimBounds({
  sceneBounds,
  scope,
  selectedBounds,
}: {
  readonly sceneBounds: Viewport3DBounds | null;
  readonly scope: Viewport3DTrimScope;
  readonly selectedBounds: Viewport3DBounds | null;
}): Viewport3DBounds | null {
  if (scope === "selected" && selectedBounds) {
    return selectedBounds;
  }
  return sceneBounds ?? selectedBounds;
}

function boundsExtents(bounds: Viewport3DBounds): {
  min: [number, number, number];
  max: [number, number, number];
  size: [number, number, number];
} {
  // Preserve real physical thickness on high-aspect-ratio thin films / 2D sheets
  // (e.g. 1000 x 1000 x 4 nm bilayers) instead of inflating Z to 2% of radius.
  // Only degenerate zero-thickness 2D sheets fall back to a tiny epsilon.
  const minAxisSpan = Math.max(bounds.radius * 1e-4, 1e-12);
  const sx = bounds.size[0] > 1e-15 ? bounds.size[0] : minAxisSpan;
  const sy = bounds.size[1] > 1e-15 ? bounds.size[1] : minAxisSpan;
  const sz = bounds.size[2] > 1e-15 ? bounds.size[2] : minAxisSpan;
  const [cx, cy, cz] = bounds.center;
  return {
    min: [cx - sx / 2, cy - sy / 2, cz - sz / 2],
    max: [cx + sx / 2, cy + sy / 2, cz + sz / 2],
    size: [sx, sy, sz],
  };
}

function normalizeVec3(x: number, y: number, z: number): [number, number, number] {
  const len = Math.hypot(x, y, z);
  if (!(len > 1e-24)) return [-1, 0, 0];
  return [x / len, y / len, z / len];
}

function crossVec3(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): [number, number, number] {
  return [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ];
}

function rotateAroundAxis(
  v: readonly [number, number, number],
  axis: readonly [number, number, number],
  angleRad: number,
): [number, number, number] {
  const c = Math.cos(angleRad);
  const s = Math.sin(angleRad);
  const dot = v[0] * axis[0] + v[1] * axis[1] + v[2] * axis[2];
  const cr = crossVec3(axis, v);
  return [
    v[0] * c + cr[0] * s + axis[0] * dot * (1 - c),
    v[1] * c + cr[1] * s + axis[1] * dot * (1 - c),
    v[2] * c + cr[2] * s + axis[2] * dot * (1 - c),
  ];
}

export function buildOrthonormalBasisForNormal(
  normal: readonly [number, number, number],
): { basisU: [number, number, number]; basisV: [number, number, number] } {
  const ref: [number, number, number] =
    Math.abs(normal[2]) < 0.9 ? [0, 0, 1] : [1, 0, 0];
  const rawU = crossVec3(ref, normal);
  const basisU = normalizeVec3(rawU[0], rawU[1], rawU[2]);
  const rawV = crossVec3(normal, basisU);
  const basisV = normalizeVec3(rawV[0], rawV[1], rawV[2]);
  return { basisU, basisV };
}

/**
 * Resolves the world-space cut plane for `mode === "plane"`.
 * Sign convention: `dot(normal, p) + constant >= 0` is KEPT, `< 0` is DISCARDED.
 */
export function resolveViewport3DTrimPlane(
  trim: Viewport3DTrimState,
  bounds: Viewport3DBounds,
): ResolvedViewport3DTrimPlane {
  const { size } = boundsExtents(bounds);

  // Base normal points toward the KEPT half-space so the removed side faces the
  // default (+X, -Y, +Z) isometric camera cleanly.
  let normal: [number, number, number] =
    trim.axis === "x"
      ? [-1, 0, 0]
      : trim.axis === "y"
        ? [0, 1, 0]
        : [0, 0, -1];
  // Sweep axis always runs along +X / +Y / +Z at zero tilt and rotates smoothly
  // with azimuth/elevation so position 0 -> 1 never jumps or mirrors when tilted.
  let sweepAxis: [number, number, number] =
    trim.axis === "x"
      ? [1, 0, 0]
      : trim.axis === "y"
        ? [0, 1, 0]
        : [0, 0, 1];

  const azRad = (trim.azimuthDeg * Math.PI) / 180;
  const elRad = (trim.elevationDeg * Math.PI) / 180;
  if (Math.abs(azRad) > 1e-9) {
    const rotAxis: [number, number, number] =
      trim.axis === "z" ? [0, 1, 0] : [0, 0, 1];
    normal = rotateAroundAxis(normal, rotAxis, azRad);
    sweepAxis = rotateAroundAxis(sweepAxis, rotAxis, azRad);
  }
  if (Math.abs(elRad) > 1e-9) {
    const { basisU } = buildOrthonormalBasisForNormal(normal);
    normal = rotateAroundAxis(normal, basisU, elRad);
    sweepAxis = rotateAroundAxis(sweepAxis, basisU, elRad);
  }
  normal = normalizeVec3(normal[0], normal[1], normal[2]);
  sweepAxis = normalizeVec3(sweepAxis[0], sweepAxis[1], sweepAxis[2]);
  if (trim.invert) {
    normal = [-normal[0], -normal[1], -normal[2]];
  }

  // Position 0..1 sweeps continuously along sweepAxis across the bounding box.
  const halfProj =
    0.5 *
    (Math.abs(sweepAxis[0]) * size[0] +
      Math.abs(sweepAxis[1]) * size[1] +
      Math.abs(sweepAxis[2]) * size[2]);
  const signedOffset = (trim.position - 0.5) * 2 * halfProj;
  const point: [number, number, number] = [
    bounds.center[0] + sweepAxis[0] * signedOffset,
    bounds.center[1] + sweepAxis[1] * signedOffset,
    bounds.center[2] + sweepAxis[2] * signedOffset,
  ];

  const constant = -(
    normal[0] * point[0] +
    normal[1] * point[1] +
    normal[2] * point[2]
  );
  const { basisU, basisV } = buildOrthonormalBasisForNormal(normal);
  const spanU =
    Math.abs(basisU[0]) * size[0] +
    Math.abs(basisU[1]) * size[1] +
    Math.abs(basisU[2]) * size[2];
  const spanV =
    Math.abs(basisV[0]) * size[0] +
    Math.abs(basisV[1]) * size[1] +
    Math.abs(basisV[2]) * size[2];

  return {
    normal,
    sweepAxis,
    point,
    constant,
    basisU,
    basisV,
    spanU: Math.max(spanU, bounds.radius * 0.2, 1e-12),
    spanV: Math.max(spanV, bounds.radius * 0.2, 1e-12),
  };
}

export function resolveViewport3DTrimBoxWorld(
  trim: Viewport3DTrimState,
  bounds: Viewport3DBounds,
): ResolvedViewport3DTrimBox {
  const { min, size } = boundsExtents(bounds);
  return {
    min: [
      min[0] + size[0] * trim.boxMin[0],
      min[1] + size[1] * trim.boxMin[1],
      min[2] + size[2] * trim.boxMin[2],
    ],
    max: [
      min[0] + size[0] * trim.boxMax[0],
      min[1] + size[1] * trim.boxMax[1],
      min[2] + size[2] * trim.boxMax[2],
    ],
  };
}

export function resolveViewport3DTrimCornerWorld(
  trim: Viewport3DTrimState,
  bounds: Viewport3DBounds,
): ResolvedViewport3DTrimCorner {
  const { min, size } = boundsExtents(bounds);
  // Nudge corner at 0 or 1 slightly past the box face so Quarter (z=0) cleanly
  // includes the entire bottom face without leaving a razor-thin sliver.
  const pad = (t: number, extent: number, sign: 1 | -1): number => {
    if (t <= 1e-4 && sign === 1) return -extent * 0.01;
    if (t >= 1 - 1e-4 && sign === -1) return extent * 0.01;
    return 0;
  };
  return {
    origin: [
      min[0] + size[0] * trim.cornerOrigin[0] + pad(trim.cornerOrigin[0], size[0], trim.cornerSign[0]),
      min[1] + size[1] * trim.cornerOrigin[1] + pad(trim.cornerOrigin[1], size[1], trim.cornerSign[1]),
      min[2] + size[2] * trim.cornerOrigin[2] + pad(trim.cornerOrigin[2], size[2], trim.cornerSign[2]),
    ],
    sign: [trim.cornerSign[0], trim.cornerSign[1], trim.cornerSign[2]],
  };
}

/**
 * Resolves the world-space near/far distance band for Dynamic Camera Proximity Peel.
 * Scale-invariant across nanometres and metres, supporting both Perspective
 * approach distance and Orthographic zoom-span approach, as well as thin-film
 * depth adaptation along the camera viewing axis.
 */
export function resolveViewport3DDynamicPeelRange({
  bounds,
  cameraForward,
  cameraPosition,
  orthographicViewSpan = null,
  peel,
}: {
  readonly bounds: Viewport3DBounds | null;
  readonly cameraForward: readonly [number, number, number];
  readonly cameraPosition: readonly [number, number, number];
  /** World-space visible vertical span `(top - bottom) / zoom` when camera is orthographic. */
  readonly orthographicViewSpan?: number | null;
  readonly peel: Viewport3DDynamicCameraPeelState;
}): ResolvedViewport3DDynamicPeelRange {
  if (!peel.enabled || !bounds) {
    return { active: false, near: 0, far: 1 };
  }
  const radius = Math.max(bounds.radius, 1e-12);
  const { size } = boundsExtents(bounds);
  const fwdLen = Math.hypot(cameraForward[0], cameraForward[1], cameraForward[2]);
  const fx = fwdLen > 1e-24 ? cameraForward[0] / fwdLen : 0;
  const fy = fwdLen > 1e-24 ? cameraForward[1] / fwdLen : 0;
  const fz = fwdLen > 1e-24 ? cameraForward[2] / fwdLen : -1;

  const dx = bounds.center[0] - cameraPosition[0];
  const dy = bounds.center[1] - cameraPosition[1];
  const dz = bounds.center[2] - cameraPosition[2];
  const centerDist =
    peel.mode === "depth-plane"
      ? dx * fx + dy * fy + dz * fz
      : Math.hypot(dx, dy, dz);

  // Projected half-extent along camera forward lets thin-film bilayers peel
  // layer-by-layer from top to bottom instead of fading uniformly in one huge band.
  const rawProjectedHalfDepth =
    0.5 * (Math.abs(fx) * size[0] + Math.abs(fy) * size[1] + Math.abs(fz) * size[2]);
  const projectedHalfDepth =
    peel.mode === "depth-plane"
      ? Math.max(Math.min(rawProjectedHalfDepth, radius), Math.max(radius * 1e-4, 1e-12))
      : radius;
  const effectiveFadeScale = Math.min(
    radius,
    Math.max(projectedHalfDepth * 2, radius * 0.002),
  );
  const fadeWidth = Math.max(
    effectiveFadeScale * 0.04,
    effectiveFadeScale * peel.softnessFraction * 0.9,
  );
  const frontDist = centerDist - projectedHalfDepth;

  // Orthographic cameras zoom by changing `camera.zoom` (shrinking visible world
  // span) rather than moving `camera.position`. Map visible span ratio smoothly
  // into a front-to-back peel progression through the object.
  if (
    typeof orthographicViewSpan === "number" &&
    Number.isFinite(orthographicViewSpan) &&
    orthographicViewSpan > 0
  ) {
    const zoomRatio = orthographicViewSpan / (radius * 2);
    const triggerRatio = 0.65 + peel.depthFraction * 1.05;
    if (zoomRatio >= triggerRatio) {
      const near = Math.max(radius * 1e-6, frontDist - fadeWidth - radius * 0.05);
      return { active: false, near, far: near + fadeWidth };
    }
    const progress = clamp(
      (triggerRatio - zoomRatio) / Math.max(triggerRatio * 0.75, 0.25),
      0,
      1.15,
    );
    const sweepSpan = 2 * projectedHalfDepth + fadeWidth;
    const near = Math.max(
      radius * 1e-6,
      frontDist - fadeWidth + progress * sweepSpan,
    );
    const far = near + fadeWidth;
    return { active: far > frontDist, near, far };
  }

  // Perspective camera:
  // - far camera: reach + fadeWidth < front of object -> object untouched
  // - approaching camera: peel shell enters front surface smoothly
  // - high depthFraction: lets user sweep right through at default camera fit
  const reach = radius * (0.4 + peel.depthFraction * 1.8);
  const near = Math.max(radius * 1e-6, reach);
  const far = near + fadeWidth;
  const active = far > frontDist;

  return { active, near, far };
}

function canonicalTrimObjectId(id: string | null | undefined): string | null {
  if (!id) return null;
  const trimmed = id.trim();
  if (!trimmed) return null;
  return trimmed.endsWith("_geom") ? trimmed.slice(0, -5) : trimmed;
}

export function isTargetAffectedByViewport3DTrim({
  objectId,
  peel,
  selectedObjectId,
  trim,
}: {
  readonly objectId: string | null;
  readonly peel: Viewport3DDynamicCameraPeelState;
  readonly selectedObjectId: string | null;
  readonly trim: Viewport3DTrimState;
}): { trimActive: boolean; peelActive: boolean; cutOpen: boolean } {
  const trimEnabled = trim.mode !== "off";
  const canonicalSelected = canonicalTrimObjectId(selectedObjectId);
  const canonicalTarget = canonicalTrimObjectId(objectId);
  const matchesSelected =
    !canonicalSelected ||
    (canonicalTarget !== null && canonicalTarget === canonicalSelected);
  const trimActive =
    trimEnabled && (trim.scope === "scene" || matchesSelected);
  const peelActive =
    peel.enabled && (peel.scope === "scene" || matchesSelected);
  return {
    trimActive,
    peelActive,
    cutOpen: trimActive || peelActive,
  };
}

/**
 * Maps an axis-aligned 3D trim cut plane to the corresponding 2D Field Map
 * section plane (`x -> yz`, `y -> xz`, `z -> xy`) and slice fraction.
 * Returns `null` when trim is not an untitled/axis-aligned plane cut.
 */
export function resolveViewport3DTrimAxisAlignedPlanarSlice(
  trim: Viewport3DTrimState,
): {
  readonly plane: "xy" | "xz" | "yz";
  readonly positionFraction: number;
} | null {
  if (trim.mode !== "plane") return null;
  if (Math.abs(trim.azimuthDeg) > 0.5 || Math.abs(trim.elevationDeg) > 0.5) {
    return null;
  }
  const plane: "xy" | "xz" | "yz" =
    trim.axis === "x" ? "yz" : trim.axis === "y" ? "xz" : "xy";
  return {
    plane,
    positionFraction: clamp(trim.position, 0, 1),
  };
}

/**
 * Exact CPU mirror of the GLSL trim discard condition.
 * Returns `true` when `point` is KEPT (visible), `false` when trimmed away.
 */
export function isPointKeptByViewport3DTrim(
  point: readonly [number, number, number],
  trim: Viewport3DTrimState,
  bounds: Viewport3DBounds,
): boolean {
  if (trim.mode === "off") return true;
  if (trim.mode === "plane") {
    const plane = resolveViewport3DTrimPlane(trim, bounds);
    return (
      plane.normal[0] * point[0] +
        plane.normal[1] * point[1] +
        plane.normal[2] * point[2] +
        plane.constant >=
      -1e-12 * Math.max(bounds.radius, 1)
    );
  }
  if (trim.mode === "box") {
    const box = resolveViewport3DTrimBoxWorld(trim, bounds);
    const eps = 1e-12 * Math.max(bounds.radius, 1);
    const inside =
      point[0] >= box.min[0] - eps &&
      point[0] <= box.max[0] + eps &&
      point[1] >= box.min[1] - eps &&
      point[1] <= box.max[1] + eps &&
      point[2] >= box.min[2] - eps &&
      point[2] <= box.max[2] + eps;
    return trim.invert ? !inside : inside;
  }
  const corner = resolveViewport3DTrimCornerWorld(trim, bounds);
  const inCutOctant =
    (point[0] - corner.origin[0]) * corner.sign[0] > 0 &&
    (point[1] - corner.origin[1]) * corner.sign[1] > 0 &&
    (point[2] - corner.origin[2]) * corner.sign[2] > 0;
  return trim.invert ? inCutOctant : !inCutOctant;
}
