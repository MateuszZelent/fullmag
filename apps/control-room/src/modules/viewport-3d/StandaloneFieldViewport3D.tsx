"use client";

import { OrbitControls, PerspectiveCamera } from "@react-three/drei";
import { useFrame, useThree } from "@react-three/fiber";
import {
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEventHandler,
} from "react";
import {
  BoxGeometry,
  BufferAttribute,
  BufferGeometry,
  Color,
  type ColorRepresentation,
  ConeGeometry,
  CylinderGeometry,
  DoubleSide,
  DynamicDrawUsage,
  InstancedBufferAttribute,
  InstancedMesh,
  Matrix4,
  MeshBasicMaterial,
  MeshStandardMaterial,
  Quaternion,
  Vector3,
} from "three";

import { KernelContext } from "@/kernel/KernelContext";
import type { VisualizationStateResource } from "@/kernel/api/apiTypes";
import { useInstanceTabHidden } from "@/kernel/layout/instanceTabVisibility";
import { acquireWebglContextLease } from "@/kernel/visualization/webglContextTracker";
import {
  PlanarColorLegend,
  type PlanarColorbarLayout,
  type PlanarColorRangeUpdate,
  type StandaloneColorbarCorner,
} from "@/modules/field-map/public";
import { cn } from "@/shared/utils/className";
import {
  VIEWPORT_3D_QUALITY_PROFILE_LABELS,
  type Viewport3DQualityProfileId,
} from "@/shared/viewport3dQualityLabels";
import { directionHslSrgb, isDirectionColormap } from "@/shared/visualization/directionColor";
import {
  scalarColorRgb,
} from "@/shared/visualization/scalarColorPalette";

import type { TextureOverlayModel } from "@/shared/domain/analysis/textureOverlay";
import { useViewport3DColors } from "./hooks/useViewport3DColors";
import { ClipPlaneLayer } from "./layers/ClipPlaneLayer";
import { TextureTracksLayer } from "./layers/TextureTracksLayer";
import { Viewport3DCaptureSource } from "./layers/Viewport3DCaptureSource";
import { Viewport3DBackground } from "./layers/Viewport3DBackground";
import { Viewport3DLightingRig } from "./layers/Viewport3DLightingRig";
import { resolveViewport3DMaterialProfile } from "./layers/viewport3DMaterialProfile";
import { savedCameraDistance } from "./model/savedResultsPlaybackModel";
import {
  DEFAULT_VIEWPORT_3D_APPEARANCE_PREFERENCES,
  type Viewport3DAppearancePreferences,
} from "./viewport3dAppearancePreferences";
import { useBatchedInvalidate } from "./viewport3dBatchedInvalidate";
import { Viewport3DCanvas } from "./Viewport3DCanvas";
import { srgbToLinearRgb } from "./viewport3dColorSpace";
import { Viewport3DResourceTracker } from "./viewport3dDiagnostics";
import { Viewport3DErrorBoundary } from "./Viewport3DErrorBoundary";
import {
  captureViewport3DCanvas,
  captureViewport3DImage,
  type Viewport3DImageCaptureOptions,
} from "./viewport3dImageExport";
import type { ScalarColorBuffer } from "./viewport3dFieldMapping";
import type { Viewport3DBounds } from "./viewport3dRenderModel";
import {
  createScalarSurfaceShaderMaterial,
  setScalarSurfaceRangeUniforms,
  VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE,
  VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE,
  VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE,
} from "./viewport3dScalarSurfaceShader";
import {
  configureViewport3DRenderer,
  getViewport3DVisualProfile,
  resolveViewport3DCanvasDpr,
  resolveViewport3DCanvasGlOptions,
} from "./viewport3dVisualProfile";
import { dragViewCubeCamera } from "./orientation/cameraOrientation";

export type StandaloneField3DGeometry =
  | {
      readonly kind: "fdm-grid";
      readonly nx: number;
      readonly ny: number;
      readonly nz: number;
      /** Physical bounds `[xMin, xMax, yMin, yMax, zMin, zMax]` in metres (or grid units). */
      readonly bounds: readonly [number, number, number, number, number, number];
      /** Row-major `(iz * ny + iy) * nx + ix` scalar values. */
      readonly scalarValues: Float32Array;
      /** Optional normalized per-cell amplitude alpha weights in `[0, 1]`. */
      readonly alphaValues?: Float32Array | null;
      /** Optional world vectors `[vx, vy, vz]` per cell (null for scalar-only quantities). */
      readonly vectorValues: Float32Array | null;
    }
  | {
      readonly kind: "fem-surface";
      /** Interleaved node coordinates `[x0, y0, z0, ...]` in metres. */
      readonly positions: Float32Array | Float64Array | readonly number[];
      /** Surface triangle node indices `[a0, b0, c0, ...]`. */
      readonly triangles: Uint32Array | readonly number[];
      /** Per-node scalar values. */
      readonly scalarValues: Float32Array;
      /** Optional normalized per-node amplitude alpha weights in `[0, 1]`. */
      readonly alphaValues?: Float32Array | null;
      /** Optional per-node world vectors `[vx, vy, vz]`. */
      readonly vectorValues: Float32Array | null;
    };

export interface StandaloneFieldViewport3DProps {
  readonly geometry: StandaloneField3DGeometry;
  readonly quantityId: string;
  readonly canonicalUnit: string;
  readonly component: "direction" | "x" | "y" | "z" | "magnitude";
  readonly colormap: string;
  readonly rangeMode: "auto" | "symmetric" | "manual";
  readonly rangeMin?: number | null;
  readonly rangeMax?: number | null;
  /** Resolved render envelope; rangeMode remains the selected policy shown in the legend. */
  readonly rangeOverride?: { readonly min: number; readonly max: number } | null;
  readonly rasterOpacity: number;
  /** When true, vertex/voxel opacity scales linearly with local mode amplitude (0 => transparent). */
  readonly amplitudeAlpha?: boolean;
  readonly showColor: boolean;
  readonly showArrows: boolean;
  readonly vectorBudget: number;
  readonly vectorScale: number;
  readonly vectorOpacity: number;
  readonly vectorThickness: number;
  readonly vectorLengthMode: "magnitude" | "uniform";
  readonly vectorColorMode: "orientation" | "monochrome" | "magnitude";
  readonly vectorMonochromeColor: string;
  readonly renderMode: "scientific" | "presentation";
  readonly qualityProfile: Viewport3DQualityProfileId;
  readonly surfaceRenderStyle: "surface" | "surface+edges" | "wireframe";
  readonly clipEnabled: boolean;
  readonly clipAxis: "x" | "y" | "z";
  readonly clipPositionPercent: number;
  readonly clipFlipped: boolean;
  readonly cameraResetNonce?: number;
  readonly targetLabel?: string;
  readonly colorbarVisible?: boolean;
  readonly colorbarLayout?: PlanarColorbarLayout;
  readonly colorbarFloatingCorner?: StandaloneColorbarCorner;
  readonly onColorbarLayoutChange?: (next: PlanarColorbarLayout) => void;
  readonly onColorbarHide?: () => void;
  readonly onRangeChange?: (next: PlanarColorRangeUpdate) => void;
  readonly onColormapChange?: (colormap: string) => void;
  readonly textureOverlay?: TextureOverlayModel | null;
  readonly onSelectTextureTrack?: (trackId: string, additive: boolean) => void;
  readonly className?: string;
}

const UNIT_Y = new Vector3(0, 1, 0);
const NOOP_RECORDER = { record: () => {} };

interface ComputedRange {
  readonly min: number;
  readonly max: number;
}

export function resolveStandaloneFieldRange(
  values: Float32Array,
  rangeMode: "auto" | "symmetric" | "manual",
  rangeMin: number | null,
  rangeMax: number | null,
  rangeOverride: { readonly min: number; readonly max: number } | null = null,
): ComputedRange {
  if (
    rangeMode === "manual" &&
    rangeMin != null &&
    rangeMax != null &&
    Number.isFinite(rangeMin) &&
    Number.isFinite(rangeMax) &&
    rangeMax > rangeMin
  ) {
    return { min: rangeMin, max: rangeMax };
  }
  if (
    rangeMode !== "manual" &&
    rangeOverride &&
    Number.isFinite(rangeOverride.min) &&
    Number.isFinite(rangeOverride.max) &&
    rangeOverride.max > rangeOverride.min
  ) {
    return { min: rangeOverride.min, max: rangeOverride.max };
  }
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  for (let i = 0; i < values.length; i += 1) {
    const v = values[i]!;
    if (!Number.isFinite(v)) continue;
    if (v < min) min = v;
    if (v > max) max = v;
  }
  if (!Number.isFinite(min) || !Number.isFinite(max)) {
    return { min: 0, max: 1 };
  }
  if (rangeMode === "symmetric") {
    const mag = Math.max(Math.abs(min), Math.abs(max), 1e-12);
    return { min: -mag, max: mag };
  }
  return max > min ? { min, max } : { min, max: min + 1e-12 };
}

function computeDisplayBoundsAndScale(geometry: StandaloneField3DGeometry): {
  readonly bounds: Viewport3DBounds;
  readonly coordScale: number;
  readonly origin: readonly [number, number, number];
  readonly cellSizeDisplay: readonly [number, number, number];
} {
  if (geometry.kind === "fdm-grid") {
    const [x0, x1, y0, y1, z0, z1] = geometry.bounds;
    const rawSpan = Math.max(Math.abs(x1 - x0), Math.abs(y1 - y0), Math.abs(z1 - z0));
    // Convert SI metres (<= 0.1 m) to micrometres (matching live Viewport3D world units)
    const coordScale = rawSpan > 0 && rawSpan <= 0.1 ? 1e6 : 1;
    const sx = Math.max(1e-6, Math.abs(x1 - x0) * coordScale);
    const sy = Math.max(1e-6, Math.abs(y1 - y0) * coordScale);
    const rawSz = Math.abs(z1 - z0) * coordScale;
    const sz = rawSz > 1e-9 ? rawSz : Math.max(sx / Math.max(1, geometry.nx), sy / Math.max(1, geometry.ny)) * 0.5;
    const cx = ((x0 + x1) * 0.5) * coordScale;
    const cy = ((y0 + y1) * 0.5) * coordScale;
    const cz = ((z0 + z1) * 0.5) * coordScale;
    const radius = Math.max(1e-6, 0.5 * Math.hypot(sx, sy, sz));
    return {
      bounds: { center: [cx, cy, cz], size: [sx, sy, sz], radius },
      coordScale,
      origin: [Math.min(x0, x1) * coordScale, Math.min(y0, y1) * coordScale, Math.min(z0, z1) * coordScale],
      cellSizeDisplay: [
        sx / Math.max(1, geometry.nx),
        sy / Math.max(1, geometry.ny),
        sz / Math.max(1, geometry.nz),
      ],
    };
  }

  const n = Math.floor(geometry.positions.length / 3);
  let minX = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;
  let minZ = Number.POSITIVE_INFINITY;
  let maxZ = Number.NEGATIVE_INFINITY;
  if (geometry.triangles.length >= 3) {
    for (let t = 0; t < geometry.triangles.length; t += 1) {
      const i = geometry.triangles[t]!;
      if (i < 0 || i >= n) continue;
      const x = geometry.positions[3 * i]!;
      const y = geometry.positions[3 * i + 1]!;
      const z = geometry.positions[3 * i + 2]!;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
      if (z < minZ) minZ = z;
      if (z > maxZ) maxZ = z;
    }
  } else {
    for (let i = 0; i < n; i += 1) {
      const x = geometry.positions[3 * i]!;
      const y = geometry.positions[3 * i + 1]!;
      const z = geometry.positions[3 * i + 2]!;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
      if (z < minZ) minZ = z;
      if (z > maxZ) maxZ = z;
    }
  }
  if (!Number.isFinite(minX)) {
    return {
      bounds: { center: [0, 0, 0], size: [1, 1, 1], radius: 0.87 },
      coordScale: 1,
      origin: [0, 0, 0],
      cellSizeDisplay: [0.1, 0.1, 0.1],
    };
  }
  const rawSpan = Math.max(maxX - minX, maxY - minY, maxZ - minZ);
  const coordScale = rawSpan > 0 && rawSpan <= 0.1 ? 1e6 : 1;
  const sx = Math.max(1e-6, (maxX - minX) * coordScale);
  const sy = Math.max(1e-6, (maxY - minY) * coordScale);
  const sz = Math.max(1e-6, (maxZ - minZ) * coordScale);
  const cx = ((minX + maxX) * 0.5) * coordScale;
  const cy = ((minY + maxY) * 0.5) * coordScale;
  const cz = ((minZ + maxZ) * 0.5) * coordScale;
  const radius = Math.max(1e-6, 0.5 * Math.hypot(sx, sy, sz));
  return {
    bounds: { center: [cx, cy, cz], size: [sx, sy, sz], radius },
    coordScale,
    origin: [minX * coordScale, minY * coordScale, minZ * coordScale],
    cellSizeDisplay: [sx * 0.05, sy * 0.05, sz * 0.05],
  };
}

/**
 * Explicit priority-1 render pass matching `Viewport3DScene` / `PostProcessingLayer`.
 * Required because `Viewport3DLightingRig` registers a `useFrame(..., 2.5)` shadow-map
 * observer, which disables R3F's automatic `gl.render(scene, camera)`.
 */
function StandaloneSceneRenderPass() {
  useFrame(({ gl, scene, camera }) => {
    const autoClear = gl.autoClear;
    try {
      gl.autoClear = true;
      gl.setRenderTarget(null);
      gl.render(scene, camera);
    } finally {
      gl.autoClear = autoClear;
    }
  }, 1);
  return null;
}

const FIELD_ORBIT_KEY_DIRECTION: Partial<Record<string, readonly [number, number]>> = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
};

function FittedCameraAndOrbit({
  bounds,
  resetNonce,
}: {
  readonly bounds: Viewport3DBounds;
  readonly resetNonce: number;
}) {
  const size = useThree((state) => state.size);
  const getThree = useThree((state) => state.get);
  const invalidate = useBatchedInvalidate("camera");
  const controlsRef = useRef<{ target: Vector3; update: () => void } | null>(null);
  const aspect = size.width && size.height ? size.width / size.height : 1;
  const distance = savedCameraDistance(bounds.size, aspect);
  const fitSignature = `${bounds.size[0].toPrecision(3)}:${bounds.size[1].toPrecision(3)}:${bounds.size[2].toPrecision(3)}:${resetNonce}`;
  const lastFitRef = useRef<string>("");

  useEffect(() => {
    if (lastFitRef.current === fitSignature) return;
    lastFitRef.current = fitSignature;
    const { camera } = getThree();
    const [cx, cy, cz] = bounds.center;
    camera.position.set(
      cx + distance * 0.42,
      cy - distance * 0.78,
      cz + distance * 0.62,
    );
    camera.up.set(0, 0, 1);
    camera.near = Math.max(1e-6, distance / 100);
    camera.far = Math.max(10, distance * 100);
    camera.updateProjectionMatrix();
    if (controlsRef.current) {
      controlsRef.current.target.set(cx, cy, cz);
      controlsRef.current.update();
    } else {
      camera.lookAt(cx, cy, cz);
    }
    invalidate();
  }, [bounds.center, distance, fitSignature, getThree, invalidate]);

  useEffect(() => {
    const canvas = getThree().gl.domElement;
    const previousTabIndex = canvas.getAttribute("tabindex");
    const previousLabel = canvas.getAttribute("aria-label");
    canvas.setAttribute("tabindex", "0");
    canvas.setAttribute("aria-label", "3D field viewport. Arrow keys orbit, plus and minus zoom.");
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.altKey || event.ctrlKey || event.metaKey || event.defaultPrevented) return;
      const controls = controlsRef.current;
      if (!controls) return;
      const { camera } = getThree();
      const direction = FIELD_ORBIT_KEY_DIRECTION[event.key];
      if (direction) {
        const orbit = dragViewCubeCamera(
          { position: camera.position.toArray(), target: controls.target.toArray(), up: camera.up.toArray() },
          direction[0], direction[1], event.shiftKey ? 0.18 : 0.08, "object",
        );
        camera.position.set(...orbit.position);
        camera.up.set(...orbit.up);
      } else if (event.key === "+" || event.key === "=" || event.key === "-") {
        const scale = event.key === "-" ? 1.12 : 1 / 1.12;
        const radius = camera.position.distanceTo(controls.target);
        const zoomRadius = Math.max(distance / 20, Math.min(distance * 30, radius * scale));
        if (radius > 0) camera.position.lerp(controls.target, 1 - zoomRadius / radius);
      } else {
        return;
      }
      event.preventDefault();
      controls.update();
      invalidate();
    };
    canvas.addEventListener("keydown", onKeyDown);
    return () => {
      canvas.removeEventListener("keydown", onKeyDown);
      if (previousTabIndex === null) canvas.removeAttribute("tabindex");
      else canvas.setAttribute("tabindex", previousTabIndex);
      if (previousLabel === null) canvas.removeAttribute("aria-label");
      else canvas.setAttribute("aria-label", previousLabel);
    };
  }, [distance, getThree, invalidate]);

  return (
    <>
      <PerspectiveCamera
        far={Math.max(10, distance * 100)}
        makeDefault
        near={Math.max(1e-6, distance / 100)}
        position={[
          bounds.center[0] + distance * 0.42,
          bounds.center[1] - distance * 0.78,
          bounds.center[2] + distance * 0.62,
        ]}
        up={[0, 0, 1]}
      />
      <OrbitControls
        enableDamping={false}
        makeDefault
        onChange={() => invalidate()}
        ref={controlsRef as never}
        target={bounds.center}
      />
    </>
  );
}

function FdmVoxelFieldLayer({
  geometry,
  origin,
  cellSizeDisplay,
  range,
  useDirectionColor,
  colormap,
  rasterOpacity,
  amplitudeAlpha,
  showColor,
  surfaceRenderStyle,
  renderMode,
  roughness,
  metalness,
  wireframeColor,
  maxDimPerAxis,
  tracker,
}: {
  readonly geometry: Extract<StandaloneField3DGeometry, { kind: "fdm-grid" }>;
  readonly origin: readonly [number, number, number];
  readonly cellSizeDisplay: readonly [number, number, number];
  readonly range: ComputedRange;
  readonly useDirectionColor: boolean;
  readonly colormap: string;
  readonly rasterOpacity: number;
  readonly amplitudeAlpha: boolean;
  readonly showColor: boolean;
  readonly surfaceRenderStyle: "surface" | "surface+edges" | "wireframe";
  readonly renderMode: "scientific" | "presentation";
  readonly roughness: number;
  readonly metalness: number;
  readonly wireframeColor: ColorRepresentation;
  readonly maxDimPerAxis: number;
  readonly tracker: Viewport3DResourceTracker;
}) {
  const invalidate = useBatchedInvalidate("material-style");
  const surfaceRef = useRef<InstancedMesh | null>(null);
  const wireRef = useRef<InstancedMesh | null>(null);

  const boxGeometry = useMemo(
    () => tracker.track("geometry", new BoxGeometry(1, 1, 1)),
    [tracker],
  );
  useEffect(() => () => tracker.release("geometry", boxGeometry), [boxGeometry, tracker]);

  const sampled = useMemo(() => {
    const stepX = Math.max(1, Math.ceil(geometry.nx / maxDimPerAxis));
    const stepY = Math.max(1, Math.ceil(geometry.ny / maxDimPerAxis));
    const stepZ = Math.max(1, Math.ceil(geometry.nz / Math.max(8, Math.floor(maxDimPerAxis / 2))));
    const indices: number[] = [];
    const positions: number[] = [];
    const [dx, dy, dz] = cellSizeDisplay;
    const sx = dx * stepX * 0.96;
    const sy = dy * stepY * 0.96;
    const sz = dz * stepZ * 0.96;
    for (let iz = 0; iz < geometry.nz; iz += stepZ) {
      for (let iy = 0; iy < geometry.ny; iy += stepY) {
        for (let ix = 0; ix < geometry.nx; ix += stepX) {
          indices.push((iz * geometry.ny + iy) * geometry.nx + ix);
          positions.push(
            origin[0] + (ix + stepX * 0.5) * dx,
            origin[1] + (iy + stepY * 0.5) * dy,
            origin[2] + (iz + stepZ * 0.5) * dz,
          );
        }
      }
    }
    return {
      count: indices.length,
      indices,
      positions,
      scale: [sx, sy, sz] as const,
    };
  }, [cellSizeDisplay, geometry.nx, geometry.ny, geometry.nz, maxDimPerAxis, origin]);

  const showSurface = showColor && surfaceRenderStyle !== "wireframe" && rasterOpacity > 0.001;
  const showEdges = surfaceRenderStyle === "surface+edges" || surfaceRenderStyle === "wireframe";
  const transparent = amplitudeAlpha || rasterOpacity < 0.999;

  const surfaceMaterial = useMemo(() => {
    const mat =
      renderMode === "presentation"
        ? new MeshStandardMaterial({
            clipShadows: true,
            depthWrite: !amplitudeAlpha && rasterOpacity >= 0.999,
            metalness,
            opacity: rasterOpacity,
            roughness,
            transparent,
          })
        : new MeshBasicMaterial({
            depthWrite: !amplitudeAlpha && rasterOpacity >= 0.999,
            opacity: rasterOpacity,
            toneMapped: false,
            transparent,
          });
    if (amplitudeAlpha) {
      mat.onBeforeCompile = (shader) => {
        shader.vertexShader = shader.vertexShader
          .replace(
            "#include <common>",
            `#include <common>\nattribute float ${VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE};\nvarying float vFmAlphaWeight;`,
          )
          .replace(
            "#include <begin_vertex>",
            `#include <begin_vertex>\nvFmAlphaWeight = ${VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE};`,
          );
        shader.fragmentShader = shader.fragmentShader
          .replace("#include <common>", "#include <common>\nvarying float vFmAlphaWeight;")
          .replace(
            "#include <dithering_fragment>",
            "gl_FragColor.a *= clamp(vFmAlphaWeight, 0.0, 1.0);\nif (gl_FragColor.a < 0.01) discard;\n#include <dithering_fragment>",
          );
      };
      mat.customProgramCacheKey = () => `fm-fdm-voxel-alpha:${renderMode}`;
    }
    return tracker.track("material", mat);
  }, [amplitudeAlpha, metalness, rasterOpacity, renderMode, roughness, tracker, transparent]);
  useEffect(() => () => tracker.release("material", surfaceMaterial), [surfaceMaterial, tracker]);

  const wireMaterial = useMemo(
    () =>
      tracker.track(
        "material",
        new MeshBasicMaterial({
          color: new Color(wireframeColor),
          opacity: surfaceRenderStyle === "wireframe" ? 0.82 : 0.28,
          toneMapped: false,
          transparent: true,
          wireframe: true,
        }),
      ),
    [surfaceRenderStyle, tracker, wireframeColor],
  );
  useEffect(() => () => tracker.release("material", wireMaterial), [tracker, wireMaterial]);

  useLayoutEffect(() => {
    const mesh = surfaceRef.current;
    const wire = wireRef.current;
    const hadSurfaceColor = mesh?.instanceColor != null;
    const hadWireColor = wire?.instanceColor != null;
    const matrix = new Matrix4();
    const color = new Color();
    const [sx, sy, sz] = sampled.scale;
    const span = Math.max(1e-30, range.max - range.min);

    let maxAbsScalar = 0;
    if (amplitudeAlpha && !geometry.alphaValues) {
      for (let i = 0; i < geometry.scalarValues.length; i += 1) {
        const a = Math.abs(geometry.scalarValues[i]!);
        if (Number.isFinite(a) && a > maxAbsScalar) maxAbsScalar = a;
      }
    }
    const alphaBuffer = new Float32Array(sampled.count);

    for (let i = 0; i < sampled.count; i += 1) {
      const px = sampled.positions[i * 3]!;
      const py = sampled.positions[i * 3 + 1]!;
      const pz = sampled.positions[i * 3 + 2]!;
      const cellIdx = sampled.indices[i]!;
      let alphaWeight = 1;
      if (amplitudeAlpha) {
        if (geometry.alphaValues && cellIdx < geometry.alphaValues.length) {
          alphaWeight = Math.max(0, Math.min(1, geometry.alphaValues[cellIdx] ?? 0));
        } else if (maxAbsScalar > 1e-30) {
          alphaWeight = Math.max(0, Math.min(1, Math.abs(geometry.scalarValues[cellIdx] ?? 0) / maxAbsScalar));
        }
      }
      alphaBuffer[i] = alphaWeight;
      if (amplitudeAlpha && alphaWeight < 0.015) {
        matrix.makeScale(0, 0, 0);
      } else {
        matrix.makeScale(sx, sy, sz);
      }
      matrix.setPosition(px, py, pz);
      if (mesh) mesh.setMatrixAt(i, matrix);
      if (wire) wire.setMatrixAt(i, matrix);

      let lr: number;
      let lg: number;
      let lb: number;
      if (useDirectionColor && geometry.vectorValues) {
        const vx = geometry.vectorValues[cellIdx * 3] ?? 0;
        const vy = geometry.vectorValues[cellIdx * 3 + 1] ?? 0;
        const vz = geometry.vectorValues[cellIdx * 3 + 2] ?? 0;
        [lr, lg, lb] = srgbToLinearRgb(directionHslSrgb(vx, vy, vz));
      } else {
        const val = geometry.scalarValues[cellIdx] ?? 0;
        const t = Math.max(0, Math.min(1, (val - range.min) / span));
        [lr, lg, lb] = scalarColorRgb(t, colormap);
      }
      color.setRGB(lr, lg, lb);
      if (mesh) mesh.setColorAt(i, color);
      if (wire && surfaceRenderStyle === "wireframe") wire.setColorAt(i, color);
    }
    boxGeometry.setAttribute(
      VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE,
      new InstancedBufferAttribute(alphaBuffer, 1),
    );
    if (mesh) {
      mesh.count = sampled.count;
      mesh.instanceMatrix.needsUpdate = true;
      if (mesh.instanceColor) {
        mesh.instanceColor.needsUpdate = true;
        if (!hadSurfaceColor && !Array.isArray(mesh.material)) {
          mesh.material.needsUpdate = true;
        }
      }
    }
    if (wire) {
      wire.count = sampled.count;
      wire.instanceMatrix.needsUpdate = true;
      if (wire.instanceColor) {
        wire.instanceColor.needsUpdate = true;
        if (!hadWireColor && !Array.isArray(wire.material)) {
          wire.material.needsUpdate = true;
        }
      }
    }
    invalidate();
  }, [
    amplitudeAlpha,
    boxGeometry,
    colormap,
    geometry.alphaValues,
    geometry.scalarValues,
    geometry.vectorValues,
    invalidate,
    range.max,
    range.min,
    sampled,
    surfaceMaterial,
    surfaceRenderStyle,
    useDirectionColor,
    wireMaterial,
  ]);

  if (sampled.count === 0) return null;

  return (
    <>
      <instancedMesh
        args={[boxGeometry, undefined, sampled.count]}
        castShadow={renderMode === "presentation"}
        count={0}
        frustumCulled={false}
        key={`fdm-surf-${sampled.count}`}
        receiveShadow={renderMode === "presentation"}
        ref={surfaceRef}
        visible={showSurface}
      >
        <primitive attach="material" object={surfaceMaterial} />
      </instancedMesh>
      <instancedMesh
        args={[boxGeometry, undefined, sampled.count]}
        count={0}
        frustumCulled={false}
        key={`fdm-wire-${sampled.count}`}
        ref={wireRef}
        visible={showEdges}
      >
        <primitive attach="material" object={wireMaterial} />
      </instancedMesh>
    </>
  );
}

function FemShaderFieldLayer({
  geometry,
  coordScale,
  range,
  useDirectionColor,
  colormap,
  rasterOpacity,
  amplitudeAlpha,
  showColor,
  surfaceRenderStyle,
  renderMode,
  roughness,
  metalness,
  wireframeColor,
  tracker,
}: {
  readonly geometry: Extract<StandaloneField3DGeometry, { kind: "fem-surface" }>;
  readonly coordScale: number;
  readonly range: ComputedRange;
  readonly useDirectionColor: boolean;
  readonly colormap: string;
  readonly rasterOpacity: number;
  readonly amplitudeAlpha: boolean;
  readonly showColor: boolean;
  readonly surfaceRenderStyle: "surface" | "surface+edges" | "wireframe";
  readonly renderMode: "scientific" | "presentation";
  readonly roughness: number;
  readonly metalness: number;
  readonly wireframeColor: ColorRepresentation;
  readonly tracker: Viewport3DResourceTracker;
}) {
  const invalidate = useBatchedInvalidate("material-style");

  const normalizedScalars = useMemo(() => {
    const src = geometry.scalarValues;
    const out = new Float32Array(src.length);
    const span = range.max - range.min;
    const invSpan = span > 1e-30 ? 1 / span : 0;
    for (let i = 0; i < src.length; i += 1) {
      const v = src[i]!;
      out[i] = Number.isFinite(v)
        ? invSpan > 0
          ? Math.max(0, Math.min(1, (v - range.min) * invSpan))
          : 0.5
        : Number.NaN;
    }
    return out;
  }, [geometry.scalarValues, range.max, range.min]);

  const alphaWeights = useMemo(() => {
    if (geometry.alphaValues && geometry.alphaValues.length === geometry.scalarValues.length) {
      return geometry.alphaValues;
    }
    const src = geometry.scalarValues;
    const out = new Float32Array(src.length);
    let maxAbs = 0;
    for (let i = 0; i < src.length; i += 1) {
      const a = Math.abs(src[i]!);
      if (Number.isFinite(a) && a > maxAbs) maxAbs = a;
    }
    if (maxAbs <= 1e-30) {
      out.fill(1);
      return out;
    }
    const invMax = 1 / maxAbs;
    for (let i = 0; i < src.length; i += 1) {
      const a = Math.abs(src[i]!);
      out[i] = Number.isFinite(a) ? Math.max(0, Math.min(1, a * invMax)) : 0;
    }
    return out;
  }, [geometry.alphaValues, geometry.scalarValues]);

  const hasVectorValues = Boolean(geometry.vectorValues);

  // Build topology BufferGeometry once per mesh/scale change; dynamic scalar,
  // alpha-weight, and vector attributes update in place below so harmonic phase
  // animation never reallocates GPU buffers or recomputes vertex normals.
  const bufferGeometry = useMemo(() => {
    const geom = new BufferGeometry();
    const pos = new Float32Array(geometry.positions.length);
    for (let i = 0; i < geometry.positions.length; i += 1) {
      pos[i] = geometry.positions[i]! * coordScale;
    }
    geom.setAttribute("position", new BufferAttribute(pos, 3));
    const idx =
      geometry.triangles instanceof Uint32Array
        ? geometry.triangles
        : Uint32Array.from(geometry.triangles);
    geom.setIndex(new BufferAttribute(idx, 1));
    geom.computeVertexNormals();
    const vertexCount = Math.floor(geometry.positions.length / 3);
    geom.setAttribute(
      VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE,
      new BufferAttribute(new Float32Array(vertexCount), 1),
    );
    const initialAlpha = new Float32Array(vertexCount);
    initialAlpha.fill(1);
    geom.setAttribute(
      VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE,
      new BufferAttribute(initialAlpha, 1),
    );
    if (hasVectorValues) {
      geom.setAttribute(
        VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE,
        new BufferAttribute(new Float32Array(vertexCount * 3), 3),
      );
    }
    return tracker.track("geometry", geom);
  }, [coordScale, geometry.positions, geometry.triangles, hasVectorValues, tracker]);
  useEffect(() => () => tracker.release("geometry", bufferGeometry), [bufferGeometry, tracker]);

  useEffect(() => {
    const scalarAttr = bufferGeometry.getAttribute(VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE) as
      | BufferAttribute
      | undefined;
    if (scalarAttr && scalarAttr.array.length === normalizedScalars.length) {
      (scalarAttr.array as Float32Array).set(normalizedScalars);
      scalarAttr.needsUpdate = true;
    } else {
      bufferGeometry.setAttribute(
        VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE,
        new BufferAttribute(new Float32Array(normalizedScalars), 1),
      );
    }

    const alphaAttr = bufferGeometry.getAttribute(VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE) as
      | BufferAttribute
      | undefined;
    if (alphaAttr && alphaAttr.array.length === alphaWeights.length) {
      (alphaAttr.array as Float32Array).set(alphaWeights);
      alphaAttr.needsUpdate = true;
    } else {
      bufferGeometry.setAttribute(
        VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE,
        new BufferAttribute(new Float32Array(alphaWeights), 1),
      );
    }

    if (geometry.vectorValues) {
      const vecAttr = bufferGeometry.getAttribute(VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE) as
        | BufferAttribute
        | undefined;
      if (vecAttr && vecAttr.array.length === geometry.vectorValues.length) {
        (vecAttr.array as Float32Array).set(geometry.vectorValues);
        vecAttr.needsUpdate = true;
      } else {
        bufferGeometry.setAttribute(
          VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE,
          new BufferAttribute(new Float32Array(geometry.vectorValues), 3),
        );
      }
    }
    invalidate();
  }, [alphaWeights, bufferGeometry, geometry.vectorValues, invalidate, normalizedScalars]);

  // Keep ShaderMaterial / Viewport3DFieldPresentationMaterial stable across
  // phase animation frames; dynamic range uniforms update in place below.
  const shaderMaterial = useMemo(() => {
    const scalarBuffer: ScalarColorBuffer = {
      colors: new Float32Array(0),
      colorMode: useDirectionColor && hasVectorValues ? "orientation" : "scalar",
      colorPalette: colormap,
      range: { min: 0, max: 1 },
      scalarValues: new Float32Array(0),
    };
    const isTransparent = amplitudeAlpha || rasterOpacity < 0.999;
    const mat = createScalarSurfaceShaderMaterial(scalarBuffer, {
      amplitudeAlpha,
      depthTest: true,
      depthWrite: !isTransparent,
      opacity: rasterOpacity,
      polygonOffset: surfaceRenderStyle === "surface+edges",
      polygonOffsetFactor: 1,
      polygonOffsetUnits: 1,
      presentation: renderMode === "presentation" ? { roughness, metalness } : null,
      shadeStrength: renderMode === "presentation" ? 1 : 0,
      side: DoubleSide,
      toneMapped: renderMode === "presentation",
      transparent: isTransparent,
    });
    return tracker.track("material", mat);
  }, [
    amplitudeAlpha,
    colormap,
    hasVectorValues,
    metalness,
    rasterOpacity,
    renderMode,
    roughness,
    surfaceRenderStyle,
    tracker,
    useDirectionColor,
  ]);
  useEffect(() => () => tracker.release("material", shaderMaterial), [shaderMaterial, tracker]);

  useEffect(() => {
    setScalarSurfaceRangeUniforms(shaderMaterial, range.min, range.max);
    invalidate();
  }, [invalidate, range.max, range.min, shaderMaterial]);

  const wireMaterial = useMemo(
    () =>
      tracker.track(
        "material",
        new MeshBasicMaterial({
          color: new Color(wireframeColor),
          opacity: surfaceRenderStyle === "wireframe" ? 0.85 : 0.3,
          toneMapped: false,
          transparent: true,
          wireframe: true,
        }),
      ),
    [surfaceRenderStyle, tracker, wireframeColor],
  );
  useEffect(() => () => tracker.release("material", wireMaterial), [tracker, wireMaterial]);

  useEffect(() => {
    invalidate();
  }, [bufferGeometry, invalidate, shaderMaterial, wireMaterial]);

  const showSurface = showColor && surfaceRenderStyle !== "wireframe" && rasterOpacity > 0.001;
  const showEdges = surfaceRenderStyle === "surface+edges" || surfaceRenderStyle === "wireframe";

  return (
    <>
      {showSurface ? (
        <mesh
          castShadow={renderMode === "presentation"}
          geometry={bufferGeometry}
          receiveShadow={renderMode === "presentation"}
        >
          <primitive attach="material" object={shaderMaterial} />
        </mesh>
      ) : null}
      {showEdges ? (
        <mesh geometry={bufferGeometry}>
          <primitive attach="material" object={wireMaterial} />
        </mesh>
      ) : null}
    </>
  );
}

export interface StandaloneVectorArrowSample {
  readonly px: number;
  readonly py: number;
  readonly pz: number;
  readonly vx: number;
  readonly vy: number;
  readonly vz: number;
  readonly mag: number;
}

/**
 * Returns a stable power-of-two `InstancedMesh` capacity sized at least for the
 * requested vector budget and active sample count. Keeping capacity stable across
 * per-frame count fluctuations (e.g. harmonic phasor animation with Alpha masking)
 * prevents React/R3F from remounting `InstancedMesh`es mid-animation.
 */
export function resolveStandaloneArrowCapacity(
  sampleCount: number,
  vectorBudget: number,
): number {
  const boundedBudget = Math.max(16, Math.min(2400, Math.round(vectorBudget)));
  const desired = Math.max(boundedBudget, Math.max(0, Math.floor(sampleCount)));
  let capacity = 16;
  while (capacity < desired && capacity < (1 << 20)) {
    capacity *= 2;
  }
  return capacity;
}

export function syncStandaloneVectorArrowInstances({
  boundsSize,
  colormap,
  head,
  samples,
  shaft,
  vectorColorMode,
  vectorLengthMode,
  vectorMonochromeColor,
  vectorScale,
  vectorThickness,
}: {
  readonly boundsSize: readonly [number, number, number];
  readonly colormap: string;
  readonly head: InstancedMesh;
  readonly samples: readonly StandaloneVectorArrowSample[];
  readonly shaft: InstancedMesh;
  readonly vectorColorMode: "orientation" | "monochrome" | "magnitude";
  readonly vectorLengthMode: "magnitude" | "uniform";
  readonly vectorMonochromeColor: string;
  readonly vectorScale: number;
  readonly vectorThickness: number;
}): number {
  shaft.instanceMatrix.setUsage(DynamicDrawUsage);
  head.instanceMatrix.setUsage(DynamicDrawUsage);

  const maxInstances = Math.min(
    samples.length,
    shaft.instanceMatrix.count,
    head.instanceMatrix.count,
  );
  if (maxInstances === 0) {
    shaft.count = 0;
    head.count = 0;
    return 0;
  }

  const hadShaftColor = shaft.instanceColor != null;
  const hadHeadColor = head.instanceColor != null;

  let maxMag = 1e-30;
  for (let i = 0; i < maxInstances; i += 1) {
    const mag = samples[i]!.mag;
    if (Number.isFinite(mag) && mag > maxMag) maxMag = mag;
  }

  const baseLen =
    Math.max(boundsSize[0], boundsSize[1], boundsSize[2]) *
    0.085 *
    Math.max(0.25, Math.min(3, vectorScale));
  const radScale = Math.max(0.45, Math.min(3, vectorThickness));
  const dir = new Vector3();
  const quat = new Quaternion();
  const pos = new Vector3();
  const scl = new Vector3();
  const mat = new Matrix4();
  const color = new Color();
  const monoColor = new Color(vectorMonochromeColor || "rgb(205, 214, 244)");
  const magPalette = isDirectionColormap(colormap) ? "viridis" : colormap;

  let written = 0;
  for (let i = 0; i < maxInstances; i += 1) {
    const s = samples[i]!;
    if (
      !Number.isFinite(s.px) ||
      !Number.isFinite(s.py) ||
      !Number.isFinite(s.pz) ||
      !Number.isFinite(s.vx) ||
      !Number.isFinite(s.vy) ||
      !Number.isFinite(s.vz) ||
      !Number.isFinite(s.mag) ||
      s.mag <= 1e-30
    ) {
      continue;
    }

    const rel = Math.min(1, s.mag / maxMag);
    const len = baseLen * (vectorLengthMode === "uniform" ? 1 : Math.max(0.2, rel));
    const invMag = 1 / s.mag;
    dir.set(s.vx * invMag, s.vy * invMag, s.vz * invMag);
    quat.setFromUnitVectors(UNIT_Y, dir);

    // Shaft centered slightly behind tip
    pos.set(s.px - dir.x * len * 0.14, s.py - dir.y * len * 0.14, s.pz - dir.z * len * 0.14);
    scl.set(len * radScale, len, len * radScale);
    mat.compose(pos, quat, scl);
    shaft.setMatrixAt(written, mat);

    // Cone arrowhead at tip
    pos.set(s.px + dir.x * len * 0.34, s.py + dir.y * len * 0.34, s.pz + dir.z * len * 0.34);
    scl.set(len * radScale, len, len * radScale);
    mat.compose(pos, quat, scl);
    head.setMatrixAt(written, mat);

    if (vectorColorMode === "orientation") {
      const [lr, lg, lb] = srgbToLinearRgb(directionHslSrgb(s.vx, s.vy, s.vz));
      color.setRGB(lr, lg, lb);
    } else if (vectorColorMode === "magnitude") {
      const [lr, lg, lb] = scalarColorRgb(rel, magPalette);
      color.setRGB(lr, lg, lb);
    } else {
      color.copy(monoColor);
    }
    shaft.setColorAt(written, color);
    head.setColorAt(written, color);
    written += 1;
  }

  shaft.count = written;
  head.count = written;
  if (written > 0) {
    shaft.instanceMatrix.needsUpdate = true;
    head.instanceMatrix.needsUpdate = true;
    if (shaft.instanceColor) shaft.instanceColor.needsUpdate = true;
    if (head.instanceColor) head.instanceColor.needsUpdate = true;
    if (!hadShaftColor && shaft.instanceColor && !Array.isArray(shaft.material)) {
      shaft.material.needsUpdate = true;
    }
    if (!hadHeadColor && head.instanceColor && !Array.isArray(head.material)) {
      head.material.needsUpdate = true;
    }
  }
  return written;
}

function StandaloneVectorArrows3D({
  geometry,
  origin,
  cellSizeDisplay,
  coordScale,
  bounds,
  colormap,
  amplitudeAlpha,
  vectorBudget,
  vectorScale,
  vectorOpacity,
  vectorThickness,
  vectorLengthMode,
  vectorColorMode,
  vectorMonochromeColor,
  tracker,
}: {
  readonly geometry: StandaloneField3DGeometry;
  readonly origin: readonly [number, number, number];
  readonly cellSizeDisplay: readonly [number, number, number];
  readonly coordScale: number;
  readonly bounds: Viewport3DBounds;
  readonly colormap: string;
  readonly amplitudeAlpha: boolean;
  readonly vectorBudget: number;
  readonly vectorScale: number;
  readonly vectorOpacity: number;
  readonly vectorThickness: number;
  readonly vectorLengthMode: "magnitude" | "uniform";
  readonly vectorColorMode: "orientation" | "monochrome" | "magnitude";
  readonly vectorMonochromeColor: string;
  readonly tracker: Viewport3DResourceTracker;
}) {
  const invalidate = useBatchedInvalidate("material-style");
  const shaftRef = useRef<InstancedMesh | null>(null);
  const headRef = useRef<InstancedMesh | null>(null);

  const shaftGeometry = useMemo(
    () => tracker.track("geometry", new CylinderGeometry(0.055, 0.055, 0.68, 8)),
    [tracker],
  );
  const headGeometry = useMemo(
    () => tracker.track("geometry", new ConeGeometry(0.14, 0.34, 10)),
    [tracker],
  );
  useEffect(() => {
    return () => {
      tracker.release("geometry", shaftGeometry);
      tracker.release("geometry", headGeometry);
    };
  }, [headGeometry, shaftGeometry, tracker]);

  const samples = useMemo(() => {
    const vecs = geometry.vectorValues;
    if (!vecs || vecs.length < 3) return [];
    const budget = Math.max(16, Math.min(2400, Math.round(vectorBudget)));
    const out: StandaloneVectorArrowSample[] = [];

    if (geometry.kind === "fdm-grid") {
      const targetXY = Math.max(4, Math.round(Math.sqrt(budget / Math.max(1, Math.min(geometry.nz, 4)))));
      const stepX = Math.max(1, Math.ceil(geometry.nx / targetXY));
      const stepY = Math.max(1, Math.ceil(geometry.ny / targetXY));
      const stepZ = Math.max(1, Math.ceil(geometry.nz / 4));
      const [dx, dy, dz] = cellSizeDisplay;
      const liftZ = geometry.nz === 1 ? dz * 0.72 : 0;
      for (let iz = 0; iz < geometry.nz; iz += stepZ) {
        for (let iy = Math.floor(stepY / 2); iy < geometry.ny; iy += stepY) {
          for (let ix = Math.floor(stepX / 2); ix < geometry.nx; ix += stepX) {
            const idx = (iz * geometry.ny + iy) * geometry.nx + ix;
            const vx = vecs[idx * 3] ?? 0;
            const vy = vecs[idx * 3 + 1] ?? 0;
            const vz = vecs[idx * 3 + 2] ?? 0;
            const mag = Math.hypot(vx, vy, vz);
            if (!Number.isFinite(mag) || mag <= 1e-30) continue;
            out.push({
              px: origin[0] + (ix + 0.5) * dx,
              py: origin[1] + (iy + 0.5) * dy,
              pz: origin[2] + (iz + 0.5) * dz + liftZ,
              vx,
              vy,
              vz,
              mag,
            });
          }
        }
      }
      return out;
    }

    const totalNodes = Math.min(Math.floor(geometry.positions.length / 3), Math.floor(vecs.length / 3));
    const maxXY = Math.max(bounds.size[0], bounds.size[1]);
    const isThinFilm = maxXY > 0 && bounds.size[2] < maxXY * 0.03;
    const topZ = bounds.center[2] + bounds.size[2] * 0.5;
    const liftZ = isThinFilm ? maxXY * 0.016 : 0;
    const activeIndices: number[] = [];
    let maxMag = 0;
    for (let i = 0; i < totalNodes; i += 1) {
      const vx = vecs[i * 3] ?? 0;
      const vy = vecs[i * 3 + 1] ?? 0;
      const vz = vecs[i * 3 + 2] ?? 0;
      const mag = Math.hypot(vx, vy, vz);
      if (!Number.isFinite(mag) || mag <= 1e-30) continue;
      if (mag > maxMag) maxMag = mag;
      activeIndices.push(i);
    }
    const stride = Math.max(1, Math.ceil(activeIndices.length / budget));
    for (let k = 0; k < activeIndices.length; k += stride) {
      const i = activeIndices[k]!;
      const vx = vecs[i * 3] ?? 0;
      const vy = vecs[i * 3 + 1] ?? 0;
      const vz = vecs[i * 3 + 2] ?? 0;
      const mag = Math.hypot(vx, vy, vz);
      if (!Number.isFinite(mag) || mag <= 1e-30) continue;
      if (amplitudeAlpha && maxMag > 1e-30 && mag / maxMag < 0.05) continue;
      const rawPz = geometry.positions[i * 3 + 2]! * coordScale;
      out.push({
        px: geometry.positions[i * 3]! * coordScale,
        py: geometry.positions[i * 3 + 1]! * coordScale,
        pz: isThinFilm ? topZ + liftZ : rawPz,
        vx,
        vy,
        vz,
        mag,
      });
    }
    return out;
  }, [amplitudeAlpha, bounds.center, bounds.size, cellSizeDisplay, coordScale, geometry, origin, vectorBudget]);

  const capacity = useMemo(
    () => resolveStandaloneArrowCapacity(samples.length, vectorBudget),
    [samples.length, vectorBudget],
  );
  const shaftArgs = useMemo(
    () => [shaftGeometry, undefined, capacity] as [CylinderGeometry, undefined, number],
    [capacity, shaftGeometry],
  );
  const headArgs = useMemo(
    () => [headGeometry, undefined, capacity] as [ConeGeometry, undefined, number],
    [capacity, headGeometry],
  );

  const material = useMemo(
    () =>
      tracker.track(
        "material",
        new MeshBasicMaterial({
          opacity: Math.max(0.05, Math.min(1, vectorOpacity)),
          toneMapped: false,
          transparent: vectorOpacity < 0.999,
        }),
      ),
    [tracker, vectorOpacity],
  );
  useEffect(() => () => tracker.release("material", material), [material, tracker]);

  useLayoutEffect(() => {
    const shaft = shaftRef.current;
    const head = headRef.current;
    if (!shaft || !head) return;

    syncStandaloneVectorArrowInstances({
      boundsSize: bounds.size,
      colormap,
      head,
      samples,
      shaft,
      vectorColorMode,
      vectorLengthMode,
      vectorMonochromeColor,
      vectorScale,
      vectorThickness,
    });
    invalidate();
  }, [
    bounds.size,
    capacity,
    colormap,
    invalidate,
    material,
    samples,
    vectorColorMode,
    vectorLengthMode,
    vectorMonochromeColor,
    vectorScale,
    vectorThickness,
  ]);

  return (
    <>
      {/* Start every freshly mounted InstancedMesh at count={0} and key on
          stable capacity rather than per-frame samples.length so phasor
          animation never remounts meshes or flashes identity-matrix arrows
          collapsed at the origin before transforms are written. */}
      <instancedMesh
        args={shaftArgs}
        count={0}
        frustumCulled={false}
        key={`vec-shaft-${capacity}`}
        ref={shaftRef}
      >
        <primitive attach="material" object={material} />
      </instancedMesh>
      <instancedMesh
        args={headArgs}
        count={0}
        frustumCulled={false}
        key={`vec-head-${capacity}`}
        ref={headRef}
      >
        <primitive attach="material" object={material} />
      </instancedMesh>
    </>
  );
}

/**
 * Shared standalone 3D field viewport powered by the exact live 3D Three.js/R3F engine
 * (`Viewport3DCanvas`, `Viewport3DBackground`, `Viewport3DLightingRig`, `ClipPlaneLayer`,
 * `createScalarSurfaceShaderMaterial`, `Viewport3DFieldPresentationMaterial`, and instanced
 * 3D voxels & vector arrows).
 *
 * Automatically releases its WebGL context while its Analyze tab is hidden via
 * `useInstanceTabHidden()` so multi-tab sessions never exhaust browser WebGL limits.
 */
export function StandaloneFieldViewport3D({
  geometry,
  quantityId,
  canonicalUnit,
  component,
  colormap,
  rangeMode,
  rangeMin = null,
  rangeMax = null,
  rangeOverride = null,
  rasterOpacity,
  amplitudeAlpha = false,
  showColor,
  showArrows,
  vectorBudget,
  vectorScale,
  vectorOpacity,
  vectorThickness,
  vectorLengthMode,
  vectorColorMode,
  vectorMonochromeColor,
  renderMode,
  qualityProfile,
  surfaceRenderStyle,
  clipEnabled,
  clipAxis,
  clipPositionPercent,
  clipFlipped,
  cameraResetNonce = 0,
  targetLabel,
  colorbarVisible = true,
  colorbarLayout = "docked-right",
  colorbarFloatingCorner = "bottom-right",
  onColorbarLayoutChange,
  onColorbarHide,
  onRangeChange,
  onColormapChange,
  textureOverlay = null,
  onSelectTextureTrack,
  className,
}: StandaloneFieldViewport3DProps) {
  const tabHidden = useInstanceTabHidden();
  const kernel = useContext(KernelContext);
  const { colors, colorsUnavailable } = useViewport3DColors();

  const [floatingOffset, setFloatingOffset] = useState<{
    readonly corner: StandaloneColorbarCorner;
    readonly dx: number;
    readonly dy: number;
  }>({ corner: colorbarFloatingCorner, dx: 0, dy: 0 });
  const dragOriginRef = useRef<{
    readonly startX: number;
    readonly startY: number;
    readonly baseDx: number;
    readonly baseDy: number;
  } | null>(null);
  const activeOffset =
    floatingOffset.corner === colorbarFloatingCorner
      ? { dx: floatingOffset.dx, dy: floatingOffset.dy }
      : { dx: 0, dy: 0 };

  const onDragPointerDown: PointerEventHandler<HTMLElement> = (event) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest("button, input")) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    dragOriginRef.current = {
      startX: event.clientX,
      startY: event.clientY,
      baseDx: activeOffset.dx,
      baseDy: activeOffset.dy,
    };
  };
  const onDragPointerMove: PointerEventHandler<HTMLElement> = (event) => {
    const drag = dragOriginRef.current;
    if (!drag) return;
    setFloatingOffset({
      corner: colorbarFloatingCorner,
      dx: drag.baseDx + (event.clientX - drag.startX),
      dy: drag.baseDy + (event.clientY - drag.startY),
    });
  };
  const onDragPointerEnd: PointerEventHandler<HTMLElement> = () => {
    dragOriginRef.current = null;
  };

  const kernelRecorder = kernel?.diagnosticRecorder;
  const diagnosticRecorder = useMemo(
    () =>
      kernelRecorder
        ? {
            record: (record: Parameters<typeof kernelRecorder.record>[0]) =>
              kernelRecorder.record(record),
          }
        : NOOP_RECORDER,
    [kernelRecorder],
  );
  const tracker = useMemo(() => new Viewport3DResourceTracker(), []);

  const visualProfile = useMemo(
    () => getViewport3DVisualProfile(qualityProfile),
    [qualityProfile],
  );
  const appearance = useMemo<Viewport3DAppearancePreferences>(
    () => ({
      ...DEFAULT_VIEWPORT_3D_APPEARANCE_PREFERENCES,
      renderMode,
      lightingMode: renderMode === "presentation" ? "studio" : "flat",
      backgroundMode: renderMode === "presentation" ? "gradient" : "solid",
      softShadows: renderMode === "presentation" && qualityProfile !== "interactive-lite",
    }),
    [qualityProfile, renderMode],
  );
  const materialProfile = useMemo(
    () => resolveViewport3DMaterialProfile(visualProfile, appearance),
    [appearance, visualProfile],
  );
  const canvasDpr = useMemo(
    () =>
      resolveViewport3DCanvasDpr({
        devicePixelRatio: typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1,
        profile: visualProfile,
      }),
    [visualProfile],
  );
  const glOptions = useMemo(
    () => resolveViewport3DCanvasGlOptions(visualProfile),
    [visualProfile],
  );

  const { bounds, coordScale, origin, cellSizeDisplay } = useMemo(
    () => computeDisplayBoundsAndScale(geometry),
    [geometry],
  );
  const range = useMemo(
    () =>
      resolveStandaloneFieldRange(
        geometry.scalarValues,
        rangeMode,
        rangeMin,
        rangeMax,
        rangeOverride,
      ),
    [geometry.scalarValues, rangeMax, rangeMin, rangeMode, rangeOverride],
  );
  const useDirectionColor =
    Boolean(geometry.vectorValues) &&
    (component === "direction" || isDirectionColormap(colormap));

  const clipResource = useMemo<VisualizationStateResource["clip"]>(
    () => ({
      enabled: clipEnabled,
      axis: clipAxis,
      position_percent: clipPositionPercent,
      flipped: clipFlipped,
    }),
    [clipAxis, clipEnabled, clipFlipped, clipPositionPercent],
  );

  const maxFdmDim = useMemo(() => {
    switch (qualityProfile) {
      case "interactive-lite":
        return 24;
      case "interactive":
        return 36;
      case "balanced":
        return 48;
      case "figure":
        return 64;
    }
  }, [qualityProfile]);

  const unitLabel = canonicalUnit && canonicalUnit !== "1" ? canonicalUnit : "";
  const qualityLabel = VIEWPORT_3D_QUALITY_PROFILE_LABELS[qualityProfile];
  const releaseWebglLeaseRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    if (tabHidden) {
      releaseWebglLeaseRef.current?.();
      releaseWebglLeaseRef.current = null;
    }
  }, [tabHidden]);

  useEffect(() => {
    return () => {
      releaseWebglLeaseRef.current?.();
      releaseWebglLeaseRef.current = null;
    };
  }, []);

  if (tabHidden) {
    return (
      <div
        className={cn(
          "flex h-full min-h-[220px] w-full items-center justify-center bg-[var(--fm-bg-viewport)] text-fm-xs text-[var(--fm-text-muted)]",
          className,
        )}
        data-live-viewport3d-engine="paused-hidden-tab"
      >
        3D Viewport paused while tab is inactive
      </div>
    );
  }

  if (colorsUnavailable) {
    return (
      <p className="m-0 p-3 text-fm-xs text-[var(--fm-danger-text)]" role="alert">
        3D Viewport theme is unavailable.
      </p>
    );
  }

  if (!colors) {
    return (
      <p className="m-0 p-3 text-fm-xs text-[var(--fm-text-muted)]" role="status">
        Initializing live 3D Viewport engine…
      </p>
    );
  }

  const legendNode = colorbarVisible ? (
    <PlanarColorLegend
      colormap={useDirectionColor ? "hsl_direction" : colormap}
      compact
      component={useDirectionColor ? "direction" : component}
      dragHandleProps={
        colorbarLayout === "floating"
          ? {
              onPointerDown: onDragPointerDown,
              onPointerMove: onDragPointerMove,
              onPointerUp: onDragPointerEnd,
              onPointerCancel: onDragPointerEnd,
            }
          : undefined
      }
      layout={colorbarLayout}
      legendUnit={unitLabel || "1"}
      probeScale={1}
      quantityId={quantityId}
      range={range}
      rangeMode={rangeMode}
      targetLabel={targetLabel}
      onColormapChange={onColormapChange}
      onHide={onColorbarHide}
      onLayoutChange={onColorbarLayoutChange}
      onRangeChange={onRangeChange}
    />
  ) : null;

  const isDockedRight = colorbarVisible && colorbarLayout === "docked-right";
  const isDockedBottom = colorbarVisible && colorbarLayout === "docked-bottom";
  const isFloating = colorbarVisible && colorbarLayout === "floating";

  return (
    <div
      className={cn(
        "fm-field-map fm-field-map--embedded",
        isDockedRight && "fm-field-map--colorbar-docked-right",
        isDockedBottom && "fm-field-map--colorbar-docked-bottom",
        className,
      )}
      data-amplitude-alpha={amplitudeAlpha ? "true" : "false"}
      data-colorbar-layout={colorbarVisible ? colorbarLayout : "hidden"}
      data-live-viewport3d-engine="true"
      data-render-mode={renderMode}
      data-quality-profile={qualityProfile}
    >
      <div className="relative flex h-full min-h-[220px] w-full min-w-0 flex-1 overflow-hidden">
        <Viewport3DErrorBoundary diagnosticRecorder={diagnosticRecorder}>
          <Viewport3DCanvas
            className="h-full min-h-0 w-full flex-1"
            dpr={canvasDpr}
            frameloop="demand"
            gl={glOptions}
            onCreated={({ gl }) => {
              configureViewport3DRenderer(gl, visualProfile);
              releaseWebglLeaseRef.current?.();
              const release = acquireWebglContextLease();
              releaseWebglLeaseRef.current = release;
              const onContextLost = () => {
                release();
                if (releaseWebglLeaseRef.current === release) {
                  releaseWebglLeaseRef.current = null;
                }
              };
              gl.domElement.addEventListener("webglcontextlost", onContextLost, { once: true });
            }}
          >
            <StandaloneSceneRenderPass />
            <Viewport3DCaptureSource bounds={bounds} />
            <Viewport3DBackground
              colors={colors}
              mode={appearance.backgroundMode}
              strength={appearance.backgroundStrength}
              tracker={tracker}
            />
            <Viewport3DLightingRig
              appearance={appearance}
              bounds={bounds}
              profileId={visualProfile.id}
              tracker={tracker}
            />
            <FittedCameraAndOrbit bounds={bounds} resetNonce={cameraResetNonce} />
            <ClipPlaneLayer
              bounds={bounds}
              clip={clipResource}
              colors={colors}
              frameRotationDegrees={0}
              intersectionMarkers={null}
              tracker={tracker}
            />
            {geometry.kind === "fdm-grid" ? (
              <FdmVoxelFieldLayer
                amplitudeAlpha={amplitudeAlpha}
                cellSizeDisplay={cellSizeDisplay}
                colormap={colormap}
                geometry={geometry}
                maxDimPerAxis={maxFdmDim}
                metalness={appearance.materialMetalness}
                origin={origin}
                range={range}
                rasterOpacity={rasterOpacity}
                renderMode={renderMode}
                roughness={appearance.materialRoughness}
                showColor={showColor}
                surfaceRenderStyle={surfaceRenderStyle}
                tracker={tracker}
                useDirectionColor={useDirectionColor}
                wireframeColor={colors.wire}
              />
            ) : (
              <FemShaderFieldLayer
                amplitudeAlpha={amplitudeAlpha}
                colormap={colormap}
                coordScale={coordScale}
                geometry={geometry}
                metalness={materialProfile.magneticSurface.presentation?.metalness ?? appearance.materialMetalness}
                range={range}
                rasterOpacity={rasterOpacity}
                renderMode={renderMode}
                roughness={materialProfile.magneticSurface.presentation?.roughness ?? appearance.materialRoughness}
                showColor={showColor}
                surfaceRenderStyle={surfaceRenderStyle}
                tracker={tracker}
                useDirectionColor={useDirectionColor}
                wireframeColor={colors.wire}
              />
            )}
            {showArrows && geometry.vectorValues ? (
              <StandaloneVectorArrows3D
                amplitudeAlpha={amplitudeAlpha}
                bounds={bounds}
                cellSizeDisplay={cellSizeDisplay}
                colormap={colormap}
                coordScale={coordScale}
                geometry={geometry}
                origin={origin}
                tracker={tracker}
                vectorBudget={vectorBudget}
                vectorColorMode={vectorColorMode}
                vectorLengthMode={vectorLengthMode}
                vectorMonochromeColor={vectorMonochromeColor}
                vectorOpacity={vectorOpacity}
                vectorScale={vectorScale}
                vectorThickness={vectorThickness}
              />
            ) : null}
            {textureOverlay ? (
              <TextureTracksLayer
                colors={colors}
                model={textureOverlay}
                onSelectTrack={onSelectTextureTrack}
                tracker={tracker}
              />
            ) : null}
          </Viewport3DCanvas>
        </Viewport3DErrorBoundary>

        {/* Compact live 3D mode badge */}
        <div
          className="pointer-events-none absolute bottom-2 left-2 flex items-end gap-2"
          data-standalone-viewport-3d-hud=""
        >
          <span
            className="rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)]/90 px-2 py-0.5 text-[10px] font-medium text-[var(--fm-text-secondary)]"
            data-standalone-viewport-3d-badge=""
          >
            {renderMode === "presentation" ? "Presentation" : "Scientific"} · {qualityLabel}
            {amplitudeAlpha ? " · Alpha" : ""}
          </span>
        </div>

        {isFloating ? (
          <div
            className={cn(
              "fm-field-map__single-legend",
              `fm-field-map__single-legend--${colorbarFloatingCorner}`,
            )}
            data-standalone-viewport-3d-legend=""
            style={
              activeOffset.dx !== 0 || activeOffset.dy !== 0
                ? { transform: `translate3d(${activeOffset.dx}px, ${activeOffset.dy}px, 0)` }
                : undefined
            }
          >
            {legendNode}
          </div>
        ) : null}
      </div>

      {isDockedRight ? (
        <div
          className="fm-field-map__docked-legend fm-field-map__docked-legend--right"
          data-standalone-viewport-3d-legend=""
        >
          {legendNode}
        </div>
      ) : null}
      {isDockedBottom ? (
        <div
          className="fm-field-map__docked-legend fm-field-map__docked-legend--bottom"
          data-standalone-viewport-3d-legend=""
        >
          {legendNode}
        </div>
      ) : null}
    </div>
  );
}

/**
 * Captures a mounted `StandaloneFieldViewport3D` container synchronously into a bounded
 * `HTMLCanvasElement` for multi-frame MP4/GIF animation encoding without PNG roundtrips.
 */
export function captureStandaloneViewport3DCanvas(
  container: HTMLElement,
  options: Viewport3DImageCaptureOptions,
): HTMLCanvasElement {
  const canvas = container.querySelector<HTMLCanvasElement>("canvas");
  if (!canvas) {
    throw new Error("Viewport capture failed: 3D canvas is not ready.");
  }
  return captureViewport3DCanvas(canvas, options);
}

/**
 * Captures a mounted `StandaloneFieldViewport3D` container as a bounded high-DPI PNG Blob
 * using the exact live 3D Visualization capture pipeline (transparent/viewport background,
 * 1×/2×/4× scale, optional HUD annotations, and optional axis alignment).
 */
export async function captureStandaloneViewport3DPng(
  container: HTMLElement,
  options: Viewport3DImageCaptureOptions,
): Promise<Blob> {
  const canvas = container.querySelector<HTMLCanvasElement>("canvas");
  if (!canvas) {
    throw new Error("Viewport PNG export failed: 3D canvas is not ready.");
  }
  return captureViewport3DImage(canvas, options);
}
