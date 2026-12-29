import {
  resolveSupportBasis, sectionUvToWorld3D,
  type TextureOverlayModel, type TexturePlaneAxis, type TextureSupportTransform,
} from "./textureOverlay";

type Vec3 = readonly [number, number, number];
type Vec2 = readonly [number, number];
export interface TextureSpatialSupport {
  readonly plane:TexturePlaneAxis;
  readonly origin_m:Vec3;
  readonly u_axis?:Vec3;
  readonly v_axis?:Vec3;
  readonly normal?:Vec3;
  readonly slice_offset_m?:number;
  readonly cell_size_m?:Vec2 | null;
  readonly periodic_axes?:readonly ("u" | "v")[];
  readonly periodic_bounds_uv_m?:readonly [number, number, number, number] | null;
}

// Worker UV coordinates are absolute projections onto the support axes.
// The source grid origin is retained in the wire support and must not be added
// a second time to these coordinates.
export function textureSupportToOverlay(support: TextureSpatialSupport | null): TextureSupportTransform | null {
  if (!support || !Number.isFinite(support.slice_offset_m) ||
      !support.origin_m.every(Number.isFinite) ||
      [support.u_axis, support.v_axis, support.normal].some(v => v && !v.every(Number.isFinite))) return null;
  return {plane:support.plane, originM:[0, 0, 0], uAxis:support.u_axis, vAxis:support.v_axis,
    normal:support.normal, sliceOffsetM:support.slice_offset_m,
    cellSizeUvM:support.cell_size_m, periodicAxes:support.periodic_axes,
    periodicBoundsUvM:support.periodic_bounds_uv_m};
}

function project(p: Vec3, plane: TexturePlaneAxis, scale = 1): Vec2 {
  return plane === "xy" ? [p[0] / scale, p[1] / scale] :
    plane === "xz" ? [p[0] / scale, p[2] / scale] : [p[1] / scale, p[2] / scale];
}

export function texturePlaneCoordinate(support: TextureSupportTransform): number {
  const b = resolveSupportBasis(support);
  const p = sectionUvToWorld3D(0, 0, {...support, worldCoordScale:1});
  return p[b.plane === "xy" ? 2 : b.plane === "xz" ? 1 : 0];
}

/** Reproject the already PBC-split model into the canonical axes used by planar viewers. */
export function projectTextureOverlayToPlane(model: TextureOverlayModel | null, plane: TexturePlaneAxis,
    crop?: readonly [number, number, number, number] | null): TextureOverlayModel | null {
  if (!model || model.support.plane !== plane) return null;
  const b = model.support, axis = plane === "xy" ? 2 : plane === "xz" ? 1 : 0;
  if (Math.abs(Math.abs(b.normal[axis]) - 1) > 1e-8) return null;
  const scale = b.worldCoordScale;
  const fromUv = (uv:Vec2) => project(sectionUvToWorld3D(uv[0], uv[1], b), plane, scale);
  const u = project(b.uAxis, plane), v = project(b.vAxis, plane);
  const angle = Math.atan2(u[1], u[0]), handedness = u[0] * v[1] - u[1] * v[0] < 0 ? -1 : 1;
  const coord = texturePlaneCoordinate({plane, originM:b.originM, uAxis:b.uAxis, vAxis:b.vAxis,
    normal:b.normal, sliceOffsetM:b.sliceOffsetM});
  const canonical = resolveSupportBasis({plane, originM:[0,0,0], sliceOffsetM:coord,
    worldCoordScale:scale, cropBoundsUvM:crop ?? null});
  return {...model, support:canonical,
    markers:model.markers.map(m => ({...m, uvM:project(m.worldM, plane, scale),
      orientationRad:angle + handedness * m.orientationRad,
      velocityUvMS:m.velocityUvMS ? [u[0]*m.velocityUvMS[0]+v[0]*m.velocityUvMS[1],
        u[1]*m.velocityUvMS[0]+v[1]*m.velocityUvMS[1]] : null})),
    trackSegments:model.trackSegments.map(s => ({...s, pointsUvM:s.pointsWorld.map(p => project(p, plane, scale))})),
    contourSegmentsUvM:model.contourSegmentsWorld.map(([a,b]) => ({a:project(a, plane, scale), b:project(b, plane, scale)})),
    referenceRings:model.referenceRings.map(r => ({...r, centerUvM:fromUv(r.centerUvM)})),
    orbitCurveUvM:model.orbitCurveUvM.map(fromUv),
    orbitInstantPointUvM:model.orbitInstantPointUvM ? fromUv(model.orbitInstantPointUvM) : null,
  };
}
