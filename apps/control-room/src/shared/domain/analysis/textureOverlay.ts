/**
 * Pure TypeScript coordinate transforms, PBC seam / frame-gap segment splitting,
 * dynamic phase-synchronized core orbit R_c(tau) & m_z(r, tau) = 0 contour extraction,
 * 1px screen hit-testing, and Canvas2D overlay renderer for Magnetic Textures
 * across Live 3D, Live 2D (`PlanarSurface`), and Analyze Studio (`SpatialModeViewerPane`).
 *
 * Renderers consume `TextureOverlayModel` directly in world/plane units and never
 * reinterpret core identity, PBC topology, or detection segmentation.
 */

import { marchingSquaresSegments, type IsoContourSegment } from "./magnonicsPhysics";
import type { ComplexModeSlice2D } from "./modeDiagnostics";
import { phasorAdapter, type PhasorConvention } from "./phasorConventionAdapter";

export type TexturePlaneAxis = "xy" | "xz" | "yz";

export interface TextureSupportTransform {
  readonly plane: TexturePlaneAxis;
  /** Physical 3D origin `[ox, oy, oz]` of `(u = 0, v = 0, n = 0)` in metres. */
  readonly originM: readonly [number, number, number];
  /** Orthonormal unit tangent/normal vectors in 3D world space (derived from `plane` + `rotationRad` if omitted). */
  readonly uAxis?: readonly [number, number, number];
  readonly vAxis?: readonly [number, number, number];
  readonly normal?: readonly [number, number, number];
  /** Slice coordinate along `normal` in metres (added to `originM`). */
  readonly sliceOffsetM?: number;
  /** Optional in-plane rotation in radians applied around `originM`. */
  readonly rotationRad?: number;
  /** Optional FDM cell size `[du, dv]` in metres. */
  readonly cellSizeUvM?: readonly [number, number] | null;
  /** Optional active crop window `[uMin, uMax, vMin, vMax]` in metres. */
  readonly cropBoundsUvM?: readonly [number, number, number, number] | null;
  /** Periodic boundary axes (`"u"`, `"v"`) from model metadata (never inferred from image aspect). */
  readonly periodicAxes?: readonly ("u" | "v")[];
  /** Periodic domain lengths `[Lu, Lv]` in metres (`[uMin, uMax, vMin, vMax]` used when periodic). */
  readonly periodicBoundsUvM?: readonly [number, number, number, number] | null;
  /** World display scale factor (e.g. `1` for SI-metre live Viewport3D, `1e6` for micrometre StandaloneFieldViewport3D). */
  readonly worldCoordScale?: number;
}

export interface TextureTrackSampleInput {
  readonly trackId: string;
  readonly segmentId?: string;
  readonly frameId?: string;
  readonly sequence?: number;
  readonly timeS: number;
  /** Wrapped coordinates `[u, v]` inside the physical domain in metres (`null` on missing/lost frame). */
  readonly wrappedUvM: readonly [number, number] | null;
  /** Optional unwrapped continuous coordinates `[u, v]` in metres. */
  readonly unwrappedUvM?: readonly [number, number] | null;
  /** Optional integer periodic image shift `[nu, nv]`. */
  readonly imageShift?: readonly [number, number] | null;
  /** Optional instantaneous velocity `[vu, vv]` in m/s (`null` right after a gap). */
  readonly velocityUvMS?: readonly [number, number] | null;
  readonly polarity?: -1 | 0 | 1 | null;
  readonly qLocal?: number | null;
  readonly radiusM?: number | null;
  readonly axesM?: readonly [number, number] | null;
  readonly orientationRad?: number | null;
  readonly uncertaintyM?: number | null;
  readonly qualityCode?: string;
}

export interface TextureDynamicOrbitSpec {
  /** Equilibrium center R_0 = [u_0, v_0] in metres. */
  readonly centerUvM: readonly [number, number];
  /** Semi-axes `[a_u, a_v]` of harmonic core orbit R_c(tau) in metres. */
  readonly semiAxesM: readonly [number, number];
  /** Ellipse tilt in radians. */
  readonly tiltRad?: number;
  /** Orbit handedness (`+1` = CCW, `-1` = CW, `0` = linear). */
  readonly handedness: -1 | 0 | 1;
  readonly phasorConvention?: PhasorConvention;
}

export interface TextureReferenceRingSpec {
  readonly kind: "core_radius" | "classifier_inner" | "classifier_outer";
  readonly centerUvM: readonly [number, number];
  readonly radiusM: number;
  readonly label?: string;
}

export interface TextureOverlaySpec {
  readonly overlayId: string;
  /** Source identity guard: overlay renders ONLY when matching `ActiveResultFieldRef.sourceId`. */
  readonly sourceId: string;
  /** Source-scoped identity for explicit marker selection. */
  readonly interactionKey?: string | null;
  /** Hide a marker when this time has no measurement for the track. */
  readonly requireExactTime?: boolean;
  /** Optional field/dataset revision guard: mismatches suppress stale overlay rendering. */
  readonly expectedRevision?: string | null;
  readonly support: TextureSupportTransform;
  readonly tracks: readonly {
    readonly trackId: string;
    readonly label?: string;
    readonly objectId?: string;
    readonly textureClass?: string;
    readonly samples: readonly TextureTrackSampleInput[];
    /** Optional explicit static contour vertices `[u0, v0, u1, v1, ...]` at the inspected frame. */
    readonly contourSegmentsUvM?: readonly IsoContourSegment[];
  }[];
  /** Inspected frame index or physical cursor time (defaults to latest sample). */
  readonly activeTimeS?: number | null;
  readonly selectedTrackIds?: readonly string[];
  readonly focusedTrackId?: string | null;
  /** Maximum number of trailing samples drawn per track (`0` = markers only, `undefined` = all). */
  readonly maxTrailSamples?: number;
  readonly showLabels?: boolean;
  readonly showVelocityVectors?: boolean;
  readonly showUncertainty?: boolean;
  readonly showContours?: boolean;
  /** Optional harmonic core orbit R_c(tau) synchronized with `AnalysisFieldOverlayPhaseClock`. */
  readonly dynamicOrbit?: TextureDynamicOrbitSpec | null;
  /** Optional equilibrium slice `m_0z(u, v)` enabling dynamic `m_z(r, tau) = m_0z + eta * Re[dm_z e^(+-i tau)] = 0` contour. */
  readonly equilibriumMzGrid?: {
    readonly nu: number;
    readonly nv: number;
    readonly uMin: number;
    readonly uMax: number;
    readonly vMin: number;
    readonly vMax: number;
    readonly m0z: ArrayLike<number>;
    readonly modulationScale?: number;
  } | null;
  readonly referenceRings?: readonly TextureReferenceRingSpec[];
  /** Enforces strict 1:1 physical aspect ratio in Mode A vs B circular nanodisk views. */
  readonly enforceIsotropicAspect?: boolean;
}

export interface TextureMarkerModel {
  readonly trackId: string;
  readonly timeS: number;
  readonly label: string;
  readonly objectId?: string;
  readonly textureClass?: string;
  readonly uvM: readonly [number, number];
  readonly worldM: readonly [number, number, number];
  readonly polarity: -1 | 0 | 1 | null;
  readonly qLocal: number | null;
  readonly radiusM: number;
  readonly axesM: readonly [number, number] | null;
  readonly orientationRad: number;
  readonly uncertaintyM: number | null;
  readonly velocityUvMS: readonly [number, number] | null;
  readonly velocityEndWorldM: readonly [number, number, number] | null;
  readonly selected: boolean;
  readonly focused: boolean;
  readonly qualityCode: string;
}

export interface TexturePolylineSegmentModel {
  readonly trackId: string;
  readonly segmentId: string;
  readonly polarity: -1 | 0 | 1 | null;
  readonly selected: boolean;
  /** Contiguous polyline points `[u, v]` in metres (already broken at PBC seams & frame gaps). */
  readonly pointsUvM: readonly (readonly [number, number])[];
  /** Contiguous 3D world points `[x, y, z]` scaled by `support.worldCoordScale ?? 1`. */
  readonly pointsWorld: readonly (readonly [number, number, number])[];
}

export interface TextureOverlayModel {
  readonly overlayId: string;
  readonly sourceId: string;
  readonly interactionKey?: string | null;
  readonly support: ResolvedSupportBasis;
  readonly markers: readonly TextureMarkerModel[];
  readonly showLabels?: boolean;
  readonly trackSegments: readonly TexturePolylineSegmentModel[];
  readonly contourSegmentsUvM: readonly IsoContourSegment[];
  readonly contourSegmentsWorld: readonly (readonly [
    readonly [number, number, number],
    readonly [number, number, number],
  ])[];
  readonly referenceRings: readonly TextureReferenceRingSpec[];
  readonly orbitCurveUvM: readonly (readonly [number, number])[];
  readonly orbitInstantPointUvM: readonly [number, number] | null;
  readonly orbitInstantPointWorld: readonly [number, number, number] | null;
  readonly hasPbcBreaks: boolean;
  readonly hasGapBreaks: boolean;
}

export interface ResolvedSupportBasis {
  readonly plane: TexturePlaneAxis;
  readonly originM: readonly [number, number, number];
  readonly uAxis: readonly [number, number, number];
  readonly vAxis: readonly [number, number, number];
  readonly normal: readonly [number, number, number];
  readonly sliceOffsetM: number;
  readonly worldCoordScale: number;
  readonly cropBoundsUvM: readonly [number, number, number, number] | null;
  readonly periodicAxes: ReadonlySet<"u" | "v">;
  readonly periodicBoundsUvM: readonly [number, number, number, number] | null;
}

export interface TextureOverlayThemePalette {
  readonly accent: string;
  readonly polarityPositive: string;
  readonly polarityNegative: string;
  readonly polarityNeutral: string;
  readonly selectedStroke: string;
  readonly contourStroke: string;
  readonly ringStroke: string;
  readonly labelBackground: string;
  readonly labelText: string;
  readonly labelBorder: string;
}

function defaultPlaneAxes(plane: TexturePlaneAxis): {
  readonly uAxis: readonly [number, number, number];
  readonly vAxis: readonly [number, number, number];
  readonly normal: readonly [number, number, number];
} {
  if (plane === "xz") {
    return {
      uAxis: [1, 0, 0],
      vAxis: [0, 0, 1],
      normal: [0, 1, 0],
    };
  }
  if (plane === "yz") {
    return {
      uAxis: [0, 1, 0],
      vAxis: [0, 0, 1],
      normal: [1, 0, 0],
    };
  }
  return {
    uAxis: [1, 0, 0],
    vAxis: [0, 1, 0],
    normal: [0, 0, 1],
  };
}

function normalizeVec3(
  v: readonly [number, number, number],
  fallback: readonly [number, number, number],
): readonly [number, number, number] {
  const len = Math.hypot(v[0], v[1], v[2]);
  return len > 1e-12 ? [v[0] / len, v[1] / len, v[2] / len] : fallback;
}

export function resolveSupportBasis(support: TextureSupportTransform): ResolvedSupportBasis {
  const defaults = defaultPlaneAxes(support.plane);
  const baseU = support.uAxis ? normalizeVec3(support.uAxis, defaults.uAxis) : defaults.uAxis;
  const baseV = support.vAxis ? normalizeVec3(support.vAxis, defaults.vAxis) : defaults.vAxis;
  const normal = support.normal ? normalizeVec3(support.normal, defaults.normal) : defaults.normal;

  const rot = support.rotationRad ?? 0;
  let uAxis = baseU;
  let vAxis = baseV;
  if (Math.abs(rot) > 1e-12) {
    const c = Math.cos(rot);
    const s = Math.sin(rot);
    uAxis = [
      c * baseU[0] + s * baseV[0],
      c * baseU[1] + s * baseV[1],
      c * baseU[2] + s * baseV[2],
    ];
    vAxis = [
      -s * baseU[0] + c * baseV[0],
      -s * baseU[1] + c * baseV[1],
      -s * baseU[2] + c * baseV[2],
    ];
  }

  return {
    plane: support.plane,
    originM: support.originM,
    uAxis,
    vAxis,
    normal,
    sliceOffsetM: support.sliceOffsetM ?? 0,
    worldCoordScale:
      typeof support.worldCoordScale === "number" &&
      Number.isFinite(support.worldCoordScale) &&
      support.worldCoordScale > 0
        ? support.worldCoordScale
        : 1,
    cropBoundsUvM: support.cropBoundsUvM ?? null,
    periodicAxes: new Set(support.periodicAxes ?? []),
    periodicBoundsUvM: support.periodicBoundsUvM ?? null,
  };
}

/** Converts section `(u, v)` coordinates (in metres) to 3D world coordinates (scaled by `worldCoordScale`). */
export function sectionUvToWorld3D(
  uM: number,
  vM: number,
  basisInput: TextureSupportTransform | ResolvedSupportBasis,
): readonly [number, number, number] {
  const basis = "periodicAxes" in basisInput && basisInput.periodicAxes instanceof Set
    ? (basisInput as ResolvedSupportBasis)
    : resolveSupportBasis(basisInput as TextureSupportTransform);
  const { originM, uAxis, vAxis, normal, sliceOffsetM, worldCoordScale } = basis;

  const wx = originM[0] + uM * uAxis[0] + vM * vAxis[0] + sliceOffsetM * normal[0];
  const wy = originM[1] + uM * uAxis[1] + vM * vAxis[1] + sliceOffsetM * normal[1];
  const wz = originM[2] + uM * uAxis[2] + vM * vAxis[2] + sliceOffsetM * normal[2];

  return [wx * worldCoordScale, wy * worldCoordScale, wz * worldCoordScale];
}

/** Projects a 3D world coordinate back onto section `(u, v, normalOffset)` in SI metres. */
export function world3DToSectionUv(
  xWorld: number,
  yWorld: number,
  zWorld: number,
  basisInput: TextureSupportTransform | ResolvedSupportBasis,
): { readonly uM: number; readonly vM: number; readonly normalOffsetM: number } {
  const basis = "periodicAxes" in basisInput && basisInput.periodicAxes instanceof Set
    ? (basisInput as ResolvedSupportBasis)
    : resolveSupportBasis(basisInput as TextureSupportTransform);
  const invScale = 1 / basis.worldCoordScale;
  const dx = xWorld * invScale - basis.originM[0];
  const dy = yWorld * invScale - basis.originM[1];
  const dz = zWorld * invScale - basis.originM[2];

  return {
    uM: dx * basis.uAxis[0] + dy * basis.uAxis[1] + dz * basis.uAxis[2],
    vM: dx * basis.vAxis[0] + dy * basis.vAxis[1] + dz * basis.vAxis[2],
    normalOffsetM:
      dx * basis.normal[0] + dy * basis.normal[1] + dz * basis.normal[2] - basis.sliceOffsetM,
  };
}

/** Converts FDM fractional cell index `(iCell, jCell)` (0-based cell centers at `i + 0.5`) to section `(u, v)` metres. */
export function cellIndexToSectionUv(
  iCell: number,
  jCell: number,
  cellSizeUvM: readonly [number, number],
  gridOriginUvM: readonly [number, number] = [0, 0],
): readonly [number, number] {
  return [
    gridOriginUvM[0] + (iCell + 0.5) * cellSizeUvM[0],
    gridOriginUvM[1] + (jCell + 0.5) * cellSizeUvM[1],
  ];
}

/**
 * Projects section `(u, v)` metres to CSS screen pixels `[px, py]` inside `canvasSizePx`,
 * matching `PlanarSurface`'s exact `viewportX` / `viewportY` convention (`v` increases upward).
 */
export function sectionUvToScreenPx(
  uM: number,
  vM: number,
  viewportBoundsUvM: readonly [number, number, number, number],
  canvasSizePx: { readonly width: number; readonly height: number },
  cropBoundsUvM?: readonly [number, number, number, number] | null,
): { readonly xPx: number; readonly yPx: number; readonly clippedByCrop: boolean } {
  const spanU = viewportBoundsUvM[1] - viewportBoundsUvM[0];
  const spanV = viewportBoundsUvM[3] - viewportBoundsUvM[2];
  const tx = Math.abs(spanU) > 1e-30 ? (uM - viewportBoundsUvM[0]) / spanU : 0.5;
  const ty = Math.abs(spanV) > 1e-30 ? (viewportBoundsUvM[3] - vM) / spanV : 0.5;

  const clippedByCrop = Boolean(
    cropBoundsUvM &&
      (uM < cropBoundsUvM[0] ||
        uM > cropBoundsUvM[1] ||
        vM < cropBoundsUvM[2] ||
        vM > cropBoundsUvM[3]),
  );

  return {
    xPx: tx * canvasSizePx.width,
    yPx: ty * canvasSizePx.height,
    clippedByCrop,
  };
}

/** Inverse projection from CSS screen pixels `[xPx, yPx]` to physical section `(u, v)` metres. */
export function screenPxToSectionUv(
  xPx: number,
  yPx: number,
  viewportBoundsUvM: readonly [number, number, number, number],
  canvasSizePx: { readonly width: number; readonly height: number },
): readonly [number, number] {
  const tx = canvasSizePx.width > 0 ? xPx / canvasSizePx.width : 0;
  const ty = canvasSizePx.height > 0 ? yPx / canvasSizePx.height : 0;
  return [
    viewportBoundsUvM[0] + tx * (viewportBoundsUvM[1] - viewportBoundsUvM[0]),
    viewportBoundsUvM[3] - ty * (viewportBoundsUvM[3] - viewportBoundsUvM[2]),
  ];
}

/**
 * Hit-tests visible 2D texture markers in CSS pixel space (matching `PlanarSurface` projection
 * to < 1 CSS pixel) without hijacking camera pan/zoom gestures.
 */
export function hitTestTextureMarker2D(
  pointerUvM: readonly [number, number],
  viewportBoundsUvM: readonly [number, number, number, number],
  canvasSizePx: { readonly width: number; readonly height: number },
  markers: readonly Pick<TextureMarkerModel, "trackId" | "uvM" | "radiusM">[],
  options: {
    readonly cropBoundsUvM?: readonly [number, number, number, number] | null;
    readonly minHitRadiusPx?: number;
  } = {},
): { readonly trackId: string; readonly distancePx: number } | null {
  if (canvasSizePx.width <= 0 || canvasSizePx.height <= 0 || markers.length === 0) {
    return null;
  }
  const pointerPx = sectionUvToScreenPx(
    pointerUvM[0],
    pointerUvM[1],
    viewportBoundsUvM,
    canvasSizePx,
    options.cropBoundsUvM,
  );
  const pxPerMetreU =
    canvasSizePx.width / Math.max(1e-30, Math.abs(viewportBoundsUvM[1] - viewportBoundsUvM[0]));
  const minHitRadiusPx = options.minHitRadiusPx ?? 9;

  let bestTrackId: string | null = null;
  let bestDistPx = Number.POSITIVE_INFINITY;

  for (const marker of markers) {
    const proj = sectionUvToScreenPx(
      marker.uvM[0],
      marker.uvM[1],
      viewportBoundsUvM,
      canvasSizePx,
      options.cropBoundsUvM,
    );
    if (proj.clippedByCrop) continue;
    const physicalRadiusPx = Math.max(minHitRadiusPx, marker.radiusM * pxPerMetreU * 1.15);
    const dist = Math.hypot(pointerPx.xPx - proj.xPx, pointerPx.yPx - proj.yPx);
    if (dist <= physicalRadiusPx && dist < bestDistPx) {
      bestDistPx = dist;
      bestTrackId = marker.trackId;
    }
  }

  return bestTrackId !== null ? { trackId: bestTrackId, distancePx: bestDistPx } : null;
}

/**
 * Splits a track's ordered sample history into disjoint contiguous segments at:
 *   1. Missing frames (`wrappedUvM === null`),
 *   2. Explicit `segmentId` changes (stage boundary / ambiguity break),
 *   3. Periodic boundary (PBC) seam crossings (`imageShift` jump or > 0.5 period jump on declared periodic axes),
 *   4. Crop window clipping when `cropBoundsUvM` is active.
 */
export function splitTrackAtPbcSeamAndGaps(
  samples: readonly TextureTrackSampleInput[],
  basis: ResolvedSupportBasis,
  options: {
    readonly trackId: string;
    readonly selected?: boolean;
    readonly upToTimeS?: number | null;
    readonly maxTrailSamples?: number;
  },
): {
  readonly segments: readonly TexturePolylineSegmentModel[];
  readonly hasPbcBreaks: boolean;
  readonly hasGapBreaks: boolean;
} {
  const filtered =
    typeof options.upToTimeS === "number" && Number.isFinite(options.upToTimeS)
      ? samples.filter((s) => s.timeS <= options.upToTimeS! + 1e-18)
      : samples;

  const windowed =
    typeof options.maxTrailSamples === "number" && options.maxTrailSamples >= 0
      ? options.maxTrailSamples === 0
        ? []
        : filtered.slice(Math.max(0, filtered.length - options.maxTrailSamples))
      : filtered;

  const segments: TexturePolylineSegmentModel[] = [];
  let currentUv: Array<readonly [number, number]> = [];
  let currentWorld: Array<readonly [number, number, number]> = [];
  let currentSegId = "";
  let currentPolarity: -1 | 0 | 1 | null = null;
  let prevSample: TextureTrackSampleInput | null = null;
  let subSegCounter = 0;
  let hasPbcBreaks = false;
  let hasGapBreaks = false;

  const flush = () => {
    if (currentUv.length >= 2) {
      subSegCounter += 1;
      segments.push({
        trackId: options.trackId,
        segmentId: currentSegId || `${options.trackId}:seg-${subSegCounter}`,
        polarity: currentPolarity,
        selected: Boolean(options.selected),
        pointsUvM: currentUv,
        pointsWorld: currentWorld,
      });
    }
    currentUv = [];
    currentWorld = [];
  };

  const periodU =
    basis.periodicAxes.has("u") && basis.periodicBoundsUvM
      ? Math.abs(basis.periodicBoundsUvM[1] - basis.periodicBoundsUvM[0])
      : null;
  const periodV =
    basis.periodicAxes.has("v") && basis.periodicBoundsUvM
      ? Math.abs(basis.periodicBoundsUvM[3] - basis.periodicBoundsUvM[2])
      : null;

  for (const sample of windowed) {
    const uv = sample.wrappedUvM;
    if (!uv || !Number.isFinite(uv[0]) || !Number.isFinite(uv[1])) {
      if (currentUv.length > 0) hasGapBreaks = true;
      flush();
      prevSample = null;
      continue;
    }

    if (
      basis.cropBoundsUvM &&
      (uv[0] < basis.cropBoundsUvM[0] ||
        uv[0] > basis.cropBoundsUvM[1] ||
        uv[1] < basis.cropBoundsUvM[2] ||
        uv[1] > basis.cropBoundsUvM[3])
    ) {
      flush();
      prevSample = null;
      continue;
    }

    if (prevSample && prevSample.wrappedUvM) {
      const segChanged =
        sample.segmentId !== undefined &&
        prevSample.segmentId !== undefined &&
        sample.segmentId !== prevSample.segmentId;

      const shiftChanged = Boolean(
        sample.imageShift &&
          prevSample.imageShift &&
          (sample.imageShift[0] !== prevSample.imageShift[0] ||
            sample.imageShift[1] !== prevSample.imageShift[1]),
      );

      const wrappedJumpU =
        periodU !== null && periodU > 0 && Math.abs(uv[0] - prevSample.wrappedUvM[0]) > 0.5 * periodU;
      const wrappedJumpV =
        periodV !== null && periodV > 0 && Math.abs(uv[1] - prevSample.wrappedUvM[1]) > 0.5 * periodV;

      if (shiftChanged || wrappedJumpU || wrappedJumpV) {
        hasPbcBreaks = true;
        flush();
      } else if (segChanged) {
        hasGapBreaks = true;
        flush();
      }
    }

    if (currentUv.length === 0) {
      currentSegId = sample.segmentId ?? `${options.trackId}:seg-${subSegCounter + 1}`;
      currentPolarity = sample.polarity ?? null;
    }
    currentUv.push([uv[0], uv[1]]);
    currentWorld.push(sectionUvToWorld3D(uv[0], uv[1], basis));
    prevSample = sample;
  }

  flush();
  return { segments, hasPbcBreaks, hasGapBreaks };
}

/**
 * Extracts dynamic `m_z(r, tau) = m_0z(r) + scale * Re[m~_z(r) e^(i s tau)] = 0` iso-contour segments
 * using Marching Squares so breathing (`m = 0`), elliptical (`|m| = 2`), and triangular (`|m| = 3`)
 * skyrmion boundary deformations animate smoothly in sync with `AnalysisFieldOverlayPhaseClock`.
 */
export function extractDynamicMzZeroContour(
  equilibriumMz: NonNullable<TextureOverlaySpec["equilibriumMzGrid"]>,
  modeSlice: ComplexModeSlice2D | null,
  phaseTauRad: number,
  phasorConvention: PhasorConvention = "exp_plus_i_omega_t",
): readonly IsoContourSegment[] {
  const { nu, nv, uMin, uMax, vMin, vMax, m0z } = equilibriumMz;
  if (nu < 2 || nv < 2 || m0z.length < nu * nv) return [];

  const scale = equilibriumMz.modulationScale ?? 0.35;
  const phaseSign = phasorAdapter(phasorConvention).phaseAnimationDirection;
  const cosTau = Math.cos(phaseSign * phaseTauRad);
  const sinTau = Math.sin(phaseSign * phaseTauRad);

  const hasMatchingMode =
    modeSlice !== null &&
    modeSlice.nu === nu &&
    modeSlice.nv === nv &&
    modeSlice.vector.reZ.length >= nu * nv;

  let normFactor = 1;
  if (hasMatchingMode && modeSlice) {
    let maxMzAmp = 0;
    for (let i = 0; i < nu * nv; i += 1) {
      if ((modeSlice.occupancyMask[i] ?? 1) === 0) continue;
      const amp = Math.hypot(modeSlice.vector.reZ[i] ?? 0, modeSlice.vector.imZ[i] ?? 0);
      if (amp > maxMzAmp) maxMzAmp = amp;
    }
    normFactor = maxMzAmp > 1e-20 ? scale / maxMzAmp : 0;
  }

  const grid = new Float64Array(nu * nv);
  const du = (uMax - uMin) / nu;
  const dv = (vMax - vMin) / nv;

  for (let i = 0; i < nu * nv; i += 1) {
    if (hasMatchingMode && modeSlice && (modeSlice.occupancyMask[i] ?? 1) === 0) {
      grid[i] = Number.NaN;
      continue;
    }
    const baseMz = m0z[i] ?? Number.NaN;
    if (!Number.isFinite(baseMz)) {
      grid[i] = Number.NaN;
      continue;
    }
    const dmz =
      hasMatchingMode && modeSlice
        ? normFactor *
          ((modeSlice.vector.reZ[i] ?? 0) * cosTau -
            (modeSlice.vector.imZ[i] ?? 0) * sinTau)
        : 0;
    grid[i] = baseMz + dmz;
  }

  return marchingSquaresSegments(
    grid,
    nu,
    nv,
    0,
    uMin + 0.5 * du,
    uMax - 0.5 * du,
    vMin + 0.5 * dv,
    vMax - 0.5 * dv,
  );
}

/**
 * Builds the renderer-ready `TextureOverlayModel` for a specific physical time cursor & harmonic phase `tau`.
 * Rejects rendering (`returns null`) if `activeFieldIdentity` disagrees with `spec.sourceId` or `spec.expectedRevision`.
 */
export function buildTextureOverlayModel(
  spec: TextureOverlaySpec | null | undefined,
  options: {
    readonly activeSourceId?: string | null;
    readonly activeRevision?: string | null;
    readonly phaseTauRad?: number;
    readonly modeSliceForDynamicContour?: ComplexModeSlice2D | null;
  } = {},
): TextureOverlayModel | null {
  if (!spec) return null;
  if (
    options.activeSourceId != null &&
    spec.sourceId &&
    options.activeSourceId !== spec.sourceId
  ) {
    return null;
  }
  if (
    spec.expectedRevision != null &&
    options.activeRevision != null &&
    spec.expectedRevision !== options.activeRevision
  ) {
    return null;
  }

  const basis = resolveSupportBasis(spec.support);
  const selectedSet = new Set(spec.selectedTrackIds ?? []);
  const focusedId = spec.focusedTrackId ?? null;
  const phaseTau = options.phaseTauRad ?? 0;

  const markers: TextureMarkerModel[] = [];
  const trackSegments: TexturePolylineSegmentModel[] = [];
  const contourSegmentsUvM: IsoContourSegment[] = [];
  let hasPbcBreaks = false;
  let hasGapBreaks = false;

  for (const track of spec.tracks) {
    const isSelected = selectedSet.has(track.trackId) || focusedId === track.trackId;
    const split = splitTrackAtPbcSeamAndGaps(track.samples, basis, {
      trackId: track.trackId,
      selected: isSelected,
      upToTimeS: spec.activeTimeS,
      maxTrailSamples: spec.maxTrailSamples,
    });
    trackSegments.push(...split.segments);
    if (split.hasPbcBreaks) hasPbcBreaks = true;
    if (split.hasGapBreaks) hasGapBreaks = true;

    // Pick sample at or immediately preceding `activeTimeS`
    let currentSample: TextureTrackSampleInput | null = null;
    for (let i = track.samples.length - 1; i >= 0; i -= 1) {
      const candidate = track.samples[i]!;
      if (spec.activeTimeS == null || candidate.timeS <= spec.activeTimeS + 1e-18) {
        currentSample = candidate;
        break;
      }
    }

    if (spec.requireExactTime && spec.activeTimeS != null && currentSample &&
        Math.abs(currentSample.timeS - spec.activeTimeS) > Math.max(1e-18, Math.abs(spec.activeTimeS) * 1e-12)) {
      currentSample = null;
    }
    if (currentSample?.wrappedUvM) {
      const [u, v] = currentSample.wrappedUvM;
      const insideCrop =
        !basis.cropBoundsUvM ||
        (u >= basis.cropBoundsUvM[0] &&
          u <= basis.cropBoundsUvM[1] &&
          v >= basis.cropBoundsUvM[2] &&
          v <= basis.cropBoundsUvM[3]);

      if (insideCrop && Number.isFinite(u) && Number.isFinite(v)) {
        const radiusM =
          typeof currentSample.radiusM === "number" &&
          Number.isFinite(currentSample.radiusM) &&
          currentSample.radiusM > 0
            ? currentSample.radiusM
            : spec.support.cellSizeUvM
              ? Math.max(spec.support.cellSizeUvM[0], spec.support.cellSizeUvM[1]) * 2
              : 10e-9;

        let velocityEndWorldM: readonly [number, number, number] | null = null;
        const vel = currentSample.velocityUvMS ?? null;
        if (spec.showVelocityVectors !== false && vel && (vel[0] !== 0 || vel[1] !== 0)) {
          const speed = Math.hypot(vel[0], vel[1]);
          const arrowLenM = speed > 1e-9 ? radiusM * 2.4 : 0;
          if (arrowLenM > 0) {
            velocityEndWorldM = sectionUvToWorld3D(
              u + (vel[0] / speed) * arrowLenM,
              v + (vel[1] / speed) * arrowLenM,
              basis,
            );
          }
        }

        markers.push({
          trackId: track.trackId,
          timeS: currentSample.timeS,
          label: track.label ?? track.trackId,
          objectId: track.objectId,
          textureClass: track.textureClass,
          uvM: [u, v],
          worldM: sectionUvToWorld3D(u, v, basis),
          polarity: currentSample.polarity ?? null,
          qLocal: currentSample.qLocal ?? null,
          radiusM,
          axesM: currentSample.axesM ?? null,
          orientationRad: currentSample.orientationRad ?? 0,
          uncertaintyM: currentSample.uncertaintyM ?? null,
          velocityUvMS: vel,
          velocityEndWorldM,
          selected: isSelected,
          focused: focusedId === track.trackId,
          qualityCode: currentSample.qualityCode ?? "ok",
        });
      }
    }

    if (spec.showContours !== false && track.contourSegmentsUvM?.length) {
      contourSegmentsUvM.push(...track.contourSegmentsUvM);
    }
  }

  if (spec.showContours !== false && spec.equilibriumMzGrid) {
    contourSegmentsUvM.push(
      ...extractDynamicMzZeroContour(
        spec.equilibriumMzGrid,
        options.modeSliceForDynamicContour ?? null,
        phaseTau,
        spec.dynamicOrbit?.phasorConvention ?? "exp_plus_i_omega_t",
      ),
    );
  }

  const contourSegmentsWorld = contourSegmentsUvM.map(
    (seg) =>
      [
        sectionUvToWorld3D(seg.a[0], seg.a[1], basis),
        sectionUvToWorld3D(seg.b[0], seg.b[1], basis),
      ] as const,
  );

  // Harmonic core orbit R_c(tau) around R_0
  const orbitCurveUvM: Array<readonly [number, number]> = [];
  let orbitInstantPointUvM: readonly [number, number] | null = null;
  let orbitInstantPointWorld: readonly [number, number, number] | null = null;

  if (spec.dynamicOrbit) {
    const { centerUvM, semiAxesM, handedness, tiltRad = 0, phasorConvention = "exp_plus_i_omega_t" } =
      spec.dynamicOrbit;
    const cosTilt = Math.cos(tiltRad);
    const sinTilt = Math.sin(tiltRad);
    const nOrbitPts = 64;
    for (let k = 0; k <= nOrbitPts; k += 1) {
      const ang = (2 * Math.PI * k) / nOrbitPts;
      const eu = semiAxesM[0] * Math.cos(ang);
      const ev = semiAxesM[1] * Math.sin(ang);
      orbitCurveUvM.push([
        centerUvM[0] + eu * cosTilt - ev * sinTilt,
        centerUvM[1] + eu * sinTilt + ev * cosTilt,
      ]);
    }
    const phaseSign = phasorAdapter(phasorConvention).phaseAnimationDirection;
    const thetaNow = (handedness === 0 ? 1 : handedness) * phaseSign * phaseTau;
    const euNow = semiAxesM[0] * Math.cos(thetaNow);
    const evNow = (handedness === 0 ? 0 : semiAxesM[1]) * Math.sin(thetaNow);
    orbitInstantPointUvM = [
      centerUvM[0] + euNow * cosTilt - evNow * sinTilt,
      centerUvM[1] + euNow * sinTilt + evNow * cosTilt,
    ];
    orbitInstantPointWorld = sectionUvToWorld3D(
      orbitInstantPointUvM[0],
      orbitInstantPointUvM[1],
      basis,
    );
  }

  return {
    overlayId: spec.overlayId,
    sourceId: spec.sourceId,
    ...(spec.interactionKey ? {interactionKey:spec.interactionKey} : {}),
    support: basis,
    showLabels: spec.showLabels !== false,
    markers,
    trackSegments,
    contourSegmentsUvM,
    contourSegmentsWorld,
    referenceRings: spec.referenceRings ?? [],
    orbitCurveUvM,
    orbitInstantPointUvM,
    orbitInstantPointWorld,
    hasPbcBreaks,
    hasGapBreaks,
  };
}

/** Keep the complete identity for selection and assistive technology. */
export function compactTextureLabel(label: string): string {
  const match = /^trk_([0-9a-f]{16,})$/i.exec(label);
  return match ? match[1]!.slice(0, 6) : label;
}

/**
 * Selects collision-free marker indices for text labels so dense 100-1000 core lattices
 * stay legible at 60 FPS without overlapping badge clutter (selected/focused cores always win).
 */
export function selectNonOverlappingLabelIndices(
  markers: readonly Pick<TextureMarkerModel, "uvM" | "selected" | "focused">[],
  viewportBoundsUvM: readonly [number, number, number, number],
  canvasSizePx: { readonly width: number; readonly height: number },
  minSpacingPx = 38,
): ReadonlySet<number> {
  const accepted = new Set<number>();
  const occupiedPx: Array<readonly [number, number]> = [];
  const minSq = minSpacingPx * minSpacingPx;

  const order = markers.map((_, index) => index).sort((a, b) => {
    const ma = markers[a]!;
    const mb = markers[b]!;
    if (ma.focused !== mb.focused) return ma.focused ? -1 : 1;
    if (ma.selected !== mb.selected) return ma.selected ? -1 : 1;
    return a - b;
  });

  for (const idx of order) {
    const marker = markers[idx]!;
    const proj = sectionUvToScreenPx(marker.uvM[0], marker.uvM[1], viewportBoundsUvM, canvasSizePx);
    if (
      proj.xPx < -8 ||
      proj.xPx > canvasSizePx.width + 8 ||
      proj.yPx < -8 ||
      proj.yPx > canvasSizePx.height + 8
    ) {
      continue;
    }
    const isPriority = marker.focused || marker.selected;
    const collides =
      !isPriority &&
      occupiedPx.some(([ox, oy]) => (proj.xPx - ox) ** 2 + (proj.yPx - oy) ** 2 < minSq);
    if (!collides) {
      accepted.add(idx);
      occupiedPx.push([proj.xPx, proj.yPx]);
    }
  }

  return accepted;
}

/**
 * Draws a `TextureOverlayModel` onto a 2D CanvasRenderingContext2D (zero canvas blur filters,
 * shape + color polarity encoding, dashed reference rings, dynamic m_z=0 contour, and PBC-safe tracks).
 */
export function renderTextureOverlay2DToCanvas(
  ctx: Pick<
    CanvasRenderingContext2D,
    | "save"
    | "restore"
    | "beginPath"
    | "moveTo"
    | "lineTo"
    | "arc"
    | "ellipse"
    | "stroke"
    | "fill"
    | "setLineDash"
    | "fillRect"
    | "strokeRect"
    | "fillText"
    | "measureText"
    | "clip"
    | "rect"
  > & {
    strokeStyle: string | CanvasGradient | CanvasPattern;
    fillStyle: string | CanvasGradient | CanvasPattern;
    lineWidth: number;
    font: string;
    textBaseline: CanvasTextBaseline;
  },
  model: TextureOverlayModel,
  viewportBoundsUvM: readonly [number, number, number, number],
  plotBox: { readonly x?: number; readonly y?: number; readonly width: number; readonly height: number },
  palette: TextureOverlayThemePalette,
  options: {
    readonly showLabels?: boolean;
    readonly showVelocityVectors?: boolean;
    readonly showUncertainty?: boolean;
  } = {},
): { readonly drawnMarkerCount: number; readonly drawnSegmentCount: number; readonly drawnLabelCount: number } {
  const ox = plotBox.x ?? 0;
  const oy = plotBox.y ?? 0;
  const width = plotBox.width;
  const height = plotBox.height;
  if (width <= 2 || height <= 2) {
    return { drawnMarkerCount: 0, drawnSegmentCount: 0, drawnLabelCount: 0 };
  }

  const pxPerMetreU = width / Math.max(1e-30, Math.abs(viewportBoundsUvM[1] - viewportBoundsUvM[0]));
  const pxPerMetreV = height / Math.max(1e-30, Math.abs(viewportBoundsUvM[3] - viewportBoundsUvM[2]));
  const toCanvas = (u: number, v: number) => {
    const p = sectionUvToScreenPx(u, v, viewportBoundsUvM, { width, height }, model.support.cropBoundsUvM);
    return { x: ox + p.xPx, y: oy + p.yPx, clipped: p.clippedByCrop };
  };

  ctx.save();
  ctx.beginPath();
  ctx.rect(ox, oy, width, height);
  ctx.clip();

  // 1. Reference rings (r_core, R_max)
  for (const ring of model.referenceRings) {
    const c = toCanvas(ring.centerUvM[0], ring.centerUvM[1]);
    const rx = Math.max(2, ring.radiusM * pxPerMetreU);
    const ry = Math.max(2, ring.radiusM * pxPerMetreV);
    ctx.strokeStyle = palette.ringStroke;
    ctx.lineWidth = ring.kind === "core_radius" ? 1.25 : 1;
    ctx.setLineDash(ring.kind === "core_radius" ? [4, 3] : [6, 4]);
    ctx.beginPath();
    ctx.ellipse(c.x, c.y, rx, ry, 0, 0, 2 * Math.PI);
    ctx.stroke();
  }

  // 2. Dynamic / static m_z(r, tau) = 0 contour segments
  if (model.contourSegmentsUvM.length > 0) {
    ctx.strokeStyle = palette.contourStroke;
    ctx.lineWidth = 1.35;
    ctx.setLineDash([3, 2]);
    ctx.beginPath();
    for (const seg of model.contourSegmentsUvM) {
      const p0 = toCanvas(seg.a[0], seg.a[1]);
      const p1 = toCanvas(seg.b[0], seg.b[1]);
      ctx.moveTo(p0.x, p0.y);
      ctx.lineTo(p1.x, p1.y);
    }
    ctx.stroke();
  }

  // 3. Harmonic core orbit R_c(tau)
  if (model.orbitCurveUvM.length >= 2) {
    ctx.strokeStyle = palette.accent;
    ctx.lineWidth = 1.5;
    ctx.setLineDash([]);
    ctx.beginPath();
    for (let i = 0; i < model.orbitCurveUvM.length; i += 1) {
      const pt = model.orbitCurveUvM[i]!;
      const p = toCanvas(pt[0], pt[1]);
      if (i === 0) ctx.moveTo(p.x, p.y);
      else ctx.lineTo(p.x, p.y);
    }
    ctx.stroke();

    if (model.orbitInstantPointUvM) {
      const pNow = toCanvas(model.orbitInstantPointUvM[0], model.orbitInstantPointUvM[1]);
      ctx.fillStyle = palette.accent;
      ctx.beginPath();
      ctx.arc(pNow.x, pNow.y, 4, 0, 2 * Math.PI);
      ctx.fill();
    }
  }

  // 4. Segmented track histories (cleanly broken at PBC seams & missing frames)
  ctx.setLineDash([]);
  let drawnSegmentCount = 0;
  for (const seg of model.trackSegments) {
    if (seg.pointsUvM.length < 2) continue;
    ctx.strokeStyle = seg.selected
      ? palette.selectedStroke
      : seg.polarity === 1
        ? palette.polarityPositive
        : seg.polarity === -1
          ? palette.polarityNegative
          : palette.polarityNeutral;
    ctx.lineWidth = seg.selected ? 2.2 : 1.45;
    ctx.beginPath();
    for (let i = 0; i < seg.pointsUvM.length; i += 1) {
      const pt = seg.pointsUvM[i]!;
      const p = toCanvas(pt[0], pt[1]);
      if (i === 0) ctx.moveTo(p.x, p.y);
      else ctx.lineTo(p.x, p.y);
    }
    ctx.stroke();
    drawnSegmentCount += 1;
  }

  // 5. Core markers, uncertainty circles, velocity arrows, and non-color polarity glyphs (+ / x / diamond)
  const labelIndices =
    options.showLabels !== false && model.showLabels !== false
      ? selectNonOverlappingLabelIndices(model.markers, viewportBoundsUvM, { width, height })
      : new Set<number>();

  let drawnMarkerCount = 0;
  let drawnLabelCount = 0;
  ctx.font = '600 10px "JetBrains Mono", monospace';
  ctx.textBaseline = "middle";

  model.markers.forEach((marker, index) => {
    const p = toCanvas(marker.uvM[0], marker.uvM[1]);
    if (p.clipped) return;
    drawnMarkerCount += 1;

    const strokeColor =
      marker.polarity === 1
        ? palette.polarityPositive
        : marker.polarity === -1
          ? palette.polarityNegative
          : palette.polarityNeutral;

    const rPx = Math.max(4.5, Math.min(18, marker.radiusM * pxPerMetreU * 0.55));

    if (options.showUncertainty !== false && marker.uncertaintyM && marker.uncertaintyM > 0) {
      const uPx = Math.max(rPx + 2, marker.uncertaintyM * pxPerMetreU);
      ctx.strokeStyle = palette.ringStroke;
      ctx.lineWidth = 1;
      ctx.setLineDash([2, 2]);
      ctx.beginPath();
      ctx.arc(p.x, p.y, uPx, 0, 2 * Math.PI);
      ctx.stroke();
      ctx.setLineDash([]);
    }

    if (options.showVelocityVectors !== false && marker.velocityUvMS) {
      const [vu, vv] = marker.velocityUvMS;
      const speed = Math.hypot(vu, vv);
      if (speed > 1e-9) {
        const lenPx = Math.min(26, Math.max(12, rPx * 2.2));
        const dx = (vu / speed) * lenPx;
        const dy = -(vv / speed) * lenPx;
        const ex = p.x + dx;
        const ey = p.y + dy;
        ctx.strokeStyle = strokeColor;
        ctx.lineWidth = 1.4;
        ctx.beginPath();
        ctx.moveTo(p.x, p.y);
        ctx.lineTo(ex, ey);
        const head = 4.5;
        const ang = Math.atan2(dy, dx);
        ctx.lineTo(ex - head * Math.cos(ang - 0.5), ey - head * Math.sin(ang - 0.5));
        ctx.moveTo(ex, ey);
        ctx.lineTo(ex - head * Math.cos(ang + 0.5), ey - head * Math.sin(ang + 0.5));
        ctx.stroke();
      }
    }

    // Outer selection halo + marker ring
    if (marker.selected || marker.focused) {
      ctx.strokeStyle = palette.selectedStroke;
      ctx.lineWidth = 2.2;
      ctx.beginPath();
      ctx.arc(p.x, p.y, rPx + 2.5, 0, 2 * Math.PI);
      ctx.stroke();
    }

    ctx.strokeStyle = strokeColor;
    ctx.lineWidth = 1.75;
    ctx.beginPath();
    ctx.arc(p.x, p.y, rPx, 0, 2 * Math.PI);
    ctx.stroke();

    // Non-color polarity symbol inside core marker (+ for P=+1, x for P=-1, small dot for P=0)
    const g = Math.max(2.2, rPx * 0.48);
    ctx.beginPath();
    if (marker.polarity === 1) {
      ctx.moveTo(p.x - g, p.y);
      ctx.lineTo(p.x + g, p.y);
      ctx.moveTo(p.x, p.y - g);
      ctx.lineTo(p.x, p.y + g);
      ctx.stroke();
    } else if (marker.polarity === -1) {
      const d = g * 0.75;
      ctx.moveTo(p.x - d, p.y - d);
      ctx.lineTo(p.x + d, p.y + d);
      ctx.moveTo(p.x - d, p.y + d);
      ctx.lineTo(p.x + d, p.y - d);
      ctx.stroke();
    } else {
      ctx.fillStyle = strokeColor;
      ctx.arc(p.x, p.y, 1.8, 0, 2 * Math.PI);
      ctx.fill();
    }

    if (labelIndices.has(index)) {
      const text = compactTextureLabel(marker.label);
      const textW = ctx.measureText(text).width;
      const padX = 4;
      const boxH = 14;
      const boxW = textW + padX * 2;
      const bx = Math.min(ox + width - boxW - 2, Math.max(ox + 2, p.x + rPx + 4));
      const by = Math.min(oy + height - boxH - 2, Math.max(oy + 2, p.y - boxH * 0.5));
      ctx.fillStyle = palette.labelBackground;
      ctx.fillRect(bx, by, boxW, boxH);
      ctx.strokeStyle = marker.selected ? palette.selectedStroke : palette.labelBorder;
      ctx.lineWidth = 1;
      ctx.strokeRect(bx, by, boxW, boxH);
      ctx.fillStyle = palette.labelText;
      ctx.fillText(text, bx + padX, by + boxH * 0.5);
      drawnLabelCount += 1;
    }
  });

  ctx.restore();
  return { drawnMarkerCount, drawnSegmentCount, drawnLabelCount };
}
