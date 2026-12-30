/**
 * Pure TypeScript geometry, colormap, ROI brushing, and Canvas2D 2D/3D painter's
 * algorithm engine for `SpatialModeViewerPane`.
 *
 * Guarantees:
 *   - 0 WebGL contexts (100% pure Canvas2D)
 *   - Flat Catppuccin canvas rendering (no canvas shadow filters)
 *   - No array spread into Math.min or Math.max
 *   - Supports both regular FDM/Zarr grids and unstructured FEM `FMMT v2/v3` / `FMVP v5` meshes
 *   - Strict 1:1 aspect ratio viewport box for circular nanodisks
 */

import {
  isSavedStudyStageResultSpatialPayload,
  type ActiveResultFieldPlane,
  type ActiveResultFieldRef,
  type SavedStudyStageResultSpatialPayload,
} from "@/kernel/analysis";
import { savedSupportNodeIsActive } from "@/kernel/api/codecs/savedSupportCodec";
import type {
  DecodedComplexFieldVector,
  DecodedFieldVector,
  DecodedTopology,
} from "@/kernel/api/codecs/types";
import {
  buildTopologySurfaceIndicesForElements,
  prepareBernsteinDisplay,
  prepareQuadraticSelection,
  type QuadraticGeometryExport,
} from "@/modules/viewport-3d/public";
import {
  complexModeVectorFromInterleaved,
  computeModeScalarField,
  extractModeChordCut,
  extractModeNodalLines,
  resolvePhasorTrig,
  sliceComplexMode2D,
  type ComplexMode3DSource,
  type ComplexModeSlice2D,
  type ComplexModeVector,
  type ModeChordCutResult,
  type ModeComponentSelector,
  type ModeScalarFieldResult,
  type ModeScalarRepresentation,
} from "@/shared/domain/analysis/modeDiagnostics";
import type { PhasorConvention } from "@/shared/domain/analysis/phasorConventionAdapter";
import {
  computeTransverseTangentBasis,
  type TrajectoryModeSlice2D,
  type TrajectoryModeVolume3D,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { directionHslSrgb, isDirectionColormap } from "@/shared/visualization/directionColor";
import { scalarColorSrgb } from "@/shared/visualization/scalarColorPalette";

export type SpatialModeViewerMode = "2d" | "3d" | "compare-ab";
export type SpatialClipAxis = "x" | "y" | "z";

export interface SpatialModeViewerRangeProps {
  readonly rangeMode: "auto" | "symmetric" | "manual";
  readonly rangeMin: number | null;
  readonly rangeMax: number | null;
  readonly rangeOverride: { readonly min: number; readonly max: number } | null;
}

/**
 * Keep the user's Auto/Sym/Man choice independent from representation-specific
 * render envelopes. The override stabilizes phase/phasor colors while the
 * legend continues to show the selected policy and its resolved numeric range.
 */
export function resolveSpatialModeViewerRangeProps(input: {
  readonly representation: ModeScalarRepresentation;
  readonly selectedMode: "auto" | "symmetric" | "manual";
  readonly selectedMin: number | null;
  readonly selectedMax: number | null;
  readonly phasorEnvelopeMax?: number | null;
}): SpatialModeViewerRangeProps {
  const { representation, selectedMode, selectedMin, selectedMax, phasorEnvelopeMax } = input;
  if (selectedMode === "manual") {
    return {
      rangeMode: selectedMode,
      rangeMin: selectedMin,
      rangeMax: selectedMax,
      rangeOverride: null,
    };
  }

  if (representation === "phase") {
    return {
      rangeMode: selectedMode,
      rangeMin: null,
      rangeMax: null,
      rangeOverride: { min: -Math.PI, max: Math.PI },
    };
  }

  if (
    representation === "phasor" &&
    Number.isFinite(phasorEnvelopeMax ?? Number.NaN) &&
    (phasorEnvelopeMax ?? 0) > 1e-30
  ) {
    const envelope = phasorEnvelopeMax ?? 0;
    return {
      rangeMode: selectedMode,
      rangeMin: null,
      rangeMax: null,
      rangeOverride: { min: -envelope, max: envelope },
    };
  }

  return {
    rangeMode: selectedMode,
    rangeMin: null,
    rangeMax: null,
    rangeOverride: null,
  };
}

export interface SpatialRegularGridFieldData {
  readonly kind: "fdm-grid";
  /** Physical exp(-i k·r) field on one periodic xy cell, k in rad/m. */
  readonly blochKRadPerM?: readonly [number, number, number];
  /** Per-mode vector support, independent of the sample geometry. */
  readonly supportMask?: Uint8Array;
  readonly nx: number;
  readonly ny: number;
  readonly nz: number;
  readonly bounds?: readonly [number, number, number, number, number, number];
  readonly vector: ComplexModeVector;
  readonly m0Dir?: readonly [number, number, number];
  readonly circularDisk?: boolean;
  readonly label?: string;
  readonly frequencyHz?: number;
}

export interface SpatialFemSurfaceFieldData {
  readonly kind: "fem-surface";
  readonly midpointMapSha256?: string;
  /** Interleaved node coordinates `[x0, y0, z0, x1, y1, z1, ...]`. */
  readonly positions: Float64Array | Float32Array | readonly number[];
  /** Interleaved surface triangle node indices `[a0, b0, c0, ...]`. */
  readonly triangles: Uint32Array | readonly number[];
  /** Original Tet10 geometry for VTU. The optional slice array below is display-only. */
  readonly quadraticExport?: QuadraticGeometryExport;
  /** Optional Tet4 connectivity for piecewise linear plane slicing. */
  readonly tetIndices?: Uint32Array | readonly number[] | null;
  readonly vector: ComplexModeVector;
  readonly m0Dir?: readonly [number, number, number];
  readonly circularDisk?: boolean;
  readonly label?: string;
  readonly frequencyHz?: number;
}

export function rotateModeVectorPhase(vB: ComplexModeVector, theta: number) {
  const cosT = Math.cos(theta);
  const sinT = Math.sin(theta);
  const lenB = vB.reX.length;
  const rReX = new Float64Array(lenB);
  const rImX = new Float64Array(lenB);
  const rReY = new Float64Array(lenB);
  const rImY = new Float64Array(lenB);
  const rReZ = new Float64Array(lenB);
  const rImZ = new Float64Array(lenB);
  for (let i = 0; i < lenB; i += 1) {
    const bxr = vB.reX[i] ?? 0;
    const bxi = vB.imX[i] ?? 0;
    const byr = vB.reY[i] ?? 0;
    const byi = vB.imY[i] ?? 0;
    const bzr = vB.reZ[i] ?? 0;
    const bzi = vB.imZ[i] ?? 0;
    rReX[i] = bxr * cosT - bxi * sinT;
    rImX[i] = bxr * sinT + bxi * cosT;
    rReY[i] = byr * cosT - byi * sinT;
    rImY[i] = byr * sinT + byi * cosT;
    rReZ[i] = bzr * cosT - bzi * sinT;
    rImZ[i] = bzr * sinT + bzi * cosT;
  }
  return { reX: rReX, imX: rImX, reY: rReY, imY: rImY, reZ: rReZ, imZ: rImZ };
}

export type SpatialModeFieldData = SpatialRegularGridFieldData | SpatialFemSurfaceFieldData;

export interface AspectViewportBox {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface Canvas2DRenderSurfaceLike {
  readonly canvas?: { width: number; height: number };
  fillStyle: string | CanvasGradient | CanvasPattern;
  strokeStyle: string | CanvasGradient | CanvasPattern;
  lineWidth: number;
  globalAlpha?: number;
  clearRect(x: number, y: number, w: number, h: number): void;
  fillRect(x: number, y: number, w: number, h: number): void;
  strokeRect(x: number, y: number, w: number, h: number): void;
  beginPath(): void;
  moveTo(x: number, y: number): void;
  lineTo(x: number, y: number): void;
  closePath(): void;
  fill(): void;
  stroke(): void;
  setLineDash?(segments: number[]): void;
  save?(): void;
  restore?(): void;
}

export interface SpatialCanvasThemeColors {
  readonly backdropRgb: readonly [number, number, number];
  readonly backdropCss: string;
  readonly nodalStrokeCss: string;
  readonly arrowStrokeCss: string;
  readonly wireframeStrokeCss: string;
  readonly chordAxisStrokeCss: string;
  readonly chordReStrokeCss: string;
  readonly chordImStrokeCss: string;
  readonly chordEnvStrokeCss: string;
  readonly roiStrokeCss: string;
  readonly roiFillCss: string;
}

export function formatCssRgb(
  r: number,
  g: number,
  b: number,
  alpha?: number,
): string {
  const cr = Math.max(0, Math.min(255, Math.round(r)));
  const cg = Math.max(0, Math.min(255, Math.round(g)));
  const cb = Math.max(0, Math.min(255, Math.round(b)));
  return alpha === undefined
    ? ["rgb(", cr, " ", cg, " ", cb, ")"].join("")
    : ["rgb(", cr, " ", cg, " ", cb, " / ", alpha, ")"].join("");
}

export const DEFAULT_SPATIAL_THEME_COLORS: SpatialCanvasThemeColors = {
  backdropRgb: [17, 17, 27],
  backdropCss: formatCssRgb(17, 17, 27),
  nodalStrokeCss: formatCssRgb(205, 214, 244, 0.88),
  arrowStrokeCss: formatCssRgb(205, 214, 244, 0.78),
  wireframeStrokeCss: formatCssRgb(205, 214, 244, 0.16),
  chordAxisStrokeCss: formatCssRgb(166, 173, 200, 0.45),
  chordReStrokeCss: formatCssRgb(203, 166, 247),
  chordImStrokeCss: formatCssRgb(137, 180, 250),
  chordEnvStrokeCss: formatCssRgb(166, 227, 161, 0.65),
  roiStrokeCss: formatCssRgb(203, 166, 247),
  roiFillCss: formatCssRgb(203, 166, 247, 0.16),
};

function parseCssColorChannels(raw: string): readonly [number, number, number] | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (trimmed.startsWith("#")) {
    const hex = trimmed.slice(1);
    if (hex.length === 6) {
      const r = Number.parseInt(hex.slice(0, 2), 16);
      const g = Number.parseInt(hex.slice(2, 4), 16);
      const b = Number.parseInt(hex.slice(4, 6), 16);
      if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) {
        return [r, g, b];
      }
    }
    return null;
  }
  const nums = trimmed.match(/[\d.]+/g);
  if (nums && nums.length >= 3) {
    const r = Number.parseFloat(nums[0]!);
    const g = Number.parseFloat(nums[1]!);
    const b = Number.parseFloat(nums[2]!);
    if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) {
      return [r, g, b];
    }
  }
  return null;
}

/**
 * Resolves theme-aware Canvas2D stroke/backdrop colors from Catppuccin Mocha/Latte
 * CSS variables on the host element without embedding raw palette literals.
 */
export function resolveSpatialThemeColors(
  element: { ownerDocument?: Document | null } | null | undefined,
): SpatialCanvasThemeColors {
  if (!element || typeof getComputedStyle !== "function") {
    return DEFAULT_SPATIAL_THEME_COLORS;
  }
  try {
    const style = getComputedStyle(element as unknown as Element);
    const readVar = (name: string): string => style.getPropertyValue(name).trim();
    const bgRaw = readVar("--fm-bg-canvas");
    const textRaw = readVar("--fm-text-primary");
    const mutedRaw = readVar("--fm-text-muted");
    const accentRaw = readVar("--fm-analyze-accent");
    const blueRaw = readVar("--fm-chart-blue");
    const greenRaw = readVar("--fm-chart-green");

    const bgRgb = parseCssColorChannels(bgRaw) ?? DEFAULT_SPATIAL_THEME_COLORS.backdropRgb;
    const textRgb = parseCssColorChannels(textRaw);
    const accentRgb = parseCssColorChannels(accentRaw);

    return {
      backdropRgb: bgRgb,
      backdropCss: bgRaw || DEFAULT_SPATIAL_THEME_COLORS.backdropCss,
      nodalStrokeCss: textRgb
        ? formatCssRgb(textRgb[0], textRgb[1], textRgb[2], 0.88)
        : DEFAULT_SPATIAL_THEME_COLORS.nodalStrokeCss,
      arrowStrokeCss: textRgb
        ? formatCssRgb(textRgb[0], textRgb[1], textRgb[2], 0.78)
        : DEFAULT_SPATIAL_THEME_COLORS.arrowStrokeCss,
      wireframeStrokeCss: textRgb
        ? formatCssRgb(textRgb[0], textRgb[1], textRgb[2], 0.16)
        : DEFAULT_SPATIAL_THEME_COLORS.wireframeStrokeCss,
      chordAxisStrokeCss: mutedRaw || DEFAULT_SPATIAL_THEME_COLORS.chordAxisStrokeCss,
      chordReStrokeCss: accentRaw || DEFAULT_SPATIAL_THEME_COLORS.chordReStrokeCss,
      chordImStrokeCss: blueRaw || DEFAULT_SPATIAL_THEME_COLORS.chordImStrokeCss,
      chordEnvStrokeCss: greenRaw || DEFAULT_SPATIAL_THEME_COLORS.chordEnvStrokeCss,
      roiStrokeCss: accentRaw || DEFAULT_SPATIAL_THEME_COLORS.roiStrokeCss,
      roiFillCss: accentRgb
        ? formatCssRgb(accentRgb[0], accentRgb[1], accentRgb[2], 0.16)
        : DEFAULT_SPATIAL_THEME_COLORS.roiFillCss,
    };
  } catch {
    return DEFAULT_SPATIAL_THEME_COLORS;
  }
}

export interface Spatial3DCameraState {
  readonly azimuthRad: number;
  readonly elevationRad: number;
  readonly zoom: number;
}

export const DEFAULT_SPATIAL_3D_CAMERA: Spatial3DCameraState = {
  azimuthRad: 0.62,
  elevationRad: 0.48,
  zoom: 1.0,
};

export interface Spatial2DRenderOptions {
  readonly width: number;
  readonly height: number;
  readonly representation: ModeScalarRepresentation;
  readonly phaseRad: number;
  readonly component?: ModeComponentSelector;
  readonly phasorConvention?: PhasorConvention;
  readonly m0Dir?: readonly [number, number, number];
  readonly colormap?: string;
  readonly rangeMode?: "auto" | "symmetric" | "manual";
  readonly showColor?: boolean;
  readonly rasterOpacity?: number;
  readonly showNodes: boolean;
  readonly showArrows: boolean;
  readonly vectorBudget?: number;
  readonly vectorScale?: number;
  readonly vectorOpacity?: number;
  readonly vectorThickness?: number;
  readonly vectorLengthMode?: "magnitude" | "uniform";
  readonly vectorColorMode?: "orientation" | "monochrome" | "magnitude";
  readonly vectorMonochromeColor?: string;
  readonly forceSquare?: boolean;
  readonly chordAxis?: "u" | "v";
  readonly chordFraction?: number;
  readonly roiBox?: readonly [number, number, number, number] | null;
  readonly explicitRange?: readonly [number, number] | null;
  readonly theme?: SpatialCanvasThemeColors;
}

export interface Spatial2DRenderSummary {
  readonly viewport: AspectViewportBox;
  readonly scalarField: ModeScalarFieldResult;
  readonly nodalSegmentCount: number;
  readonly drawnCells: number;
}

export interface Spatial3DRenderOptions {
  readonly width: number;
  readonly height: number;
  readonly representation: ModeScalarRepresentation;
  readonly phaseRad: number;
  readonly component?: ModeComponentSelector;
  readonly phasorConvention?: PhasorConvention;
  readonly m0Dir?: readonly [number, number, number];
  readonly colormap?: string;
  readonly rangeMode?: "auto" | "symmetric" | "manual";
  readonly explicitRange?: readonly [number, number] | null;
  readonly rasterOpacity?: number;
  readonly renderMode?: "scientific" | "presentation";
  readonly surfaceStyle?: "surface" | "surface+edges" | "wireframe";
  readonly camera: Spatial3DCameraState;
  readonly clipEnabled?: boolean;
  readonly clipAxis?: SpatialClipAxis;
  readonly clipFraction?: number;
  readonly clipFlipped?: boolean;
  readonly reliefScale?: number;
  readonly showWireframe?: boolean;
  readonly showArrows?: boolean;
  readonly forceSquare?: boolean;
  readonly maxGridDim?: number;
  readonly maxFemTriangles?: number;
  readonly theme?: SpatialCanvasThemeColors;
}

export interface Spatial3DRenderSummary {
  readonly kind: SpatialModeFieldData["kind"];
  readonly viewport: AspectViewportBox;
  readonly scalarField: ModeScalarFieldResult;
  readonly drawnTriangles: number;
  readonly totalSourceTriangles: number;
}

export interface ModeSliceDifferenceResult {
  readonly values: Float64Array;
  readonly occupancyMask: Uint8Array;
  readonly nu: number;
  readonly nv: number;
  readonly maxAbsDiff: number;
  readonly rmsDiff: number;
  readonly compatible: boolean;
  readonly overlapCellCount: number;
  readonly incompatibilityReason: string | null;
  /** Optimal U(1) global phase-gauge rotation (rad) applied to slice B when `alignGlobalPhase` is enabled. */
  readonly appliedGlobalPhaseGaugeRad?: number | null;
}

const UNICODE_MINUS = "\u2212";
const THIN_SPACE = "\u2009";

export function formatSignedScientific(value: number, digits = 2): string {
  if (!Number.isFinite(value)) return `${UNICODE_MINUS}`;
  const formatted = Math.abs(value).toFixed(digits);
  return value < 0 ? `${UNICODE_MINUS}${formatted}` : formatted;
}

export function formatFrequencyGHz(frequencyHz: number | undefined): string | null {
  if (frequencyHz == null || !Number.isFinite(frequencyHz)) return null;
  const ghz = frequencyHz / 1e9;
  return `${formatSignedScientific(ghz, 2)}${THIN_SPACE}GHz`;
}

export function formatPhaseDegrees(phaseRad: number): string {
  const deg = (((phaseRad * 180) / Math.PI) % 360 + 360) % 360;
  return `${Math.round(deg)}°`;
}

class InvalidModeChannels extends Error {}

type ModeAxis = readonly [number, number, number];

function modeChannelAxes(names: readonly string[], direction?: ModeAxis | null): ModeAxis[] {
  const channels = names.map((value) => {
    switch (typeof value === "string" ? value.toLowerCase() : "") {
      case "x": case "mx": return "x";
      case "y": case "my": return "y";
      case "z": case "mz": return "z";
      case "e1": case "transverse_1": return "e1";
      case "e2": case "transverse_2": return "e2";
      default: throw new InvalidModeChannels("The recorded mode has no known component.");
    }
  });
  if (!channels.length || new Set(channels).size !== channels.length) {
    throw new InvalidModeChannels("The mode channels must be distinct.");
  }
  if (channels.some((name) => name === "e1" || name === "e2")) {
    if (!direction || direction.length !== 3 || !direction.every(Number.isFinite) ||
        Math.abs(Math.hypot(...direction) - 1) > 1e-6) {
      throw new InvalidModeChannels("A transverse mode requires its recorded unit magnetization direction.");
    }
    const basis = computeTransverseTangentBasis(direction, true);
    return channels.map((name) => {
      if (name === "e1" || name === "e2") return basis[name];
      throw new InvalidModeChannels("The mode mixes transverse and Cartesian channels.");
    });
  }
  return channels.map((name): ModeAxis => name === "x" ? [1, 0, 0] : name === "y" ? [0, 1, 0] : [0, 0, 1]);
}

/**
 * Converts a backend `TrajectoryModeSlice2D` (`amplitude`, `phase`, `nx`, `ny`)
 * into a 2D regular FDM grid (`nz = 1`) preserving exact amplitude, phase,
 * physical cell bounds (when `cell_size_m` is present), and active component channel.
 */
export function spatialRegularGridFromModeSlice2D(
  slice: TrajectoryModeSlice2D,
  options: { readonly label?: string; readonly circularDisk?: boolean } = {},
): SpatialRegularGridFieldData {
  const nx = Math.max(1, Math.floor(slice.nx));
  const ny = Math.max(1, Math.floor(slice.ny));
  const total = nx * ny;
  const reX = new Float64Array(total);
  const imX = new Float64Array(total);
  const reY = new Float64Array(total);
  const imY = new Float64Array(total);
  const reZ = new Float64Array(total);
  const imZ = new Float64Array(total);

  const [axis] = modeChannelAxes([slice.component ?? ""], slice.m0_dir);
  for (let i = 0; i < total; i++) {
    const amp = slice.amplitude[i] ?? 0;
    const phi = slice.phase[i] ?? 0;
    const real = amp * Math.cos(phi);
    const imag = amp * Math.sin(phi);
    reX[i] = real * axis[0];
    imX[i] = imag * axis[0];
    reY[i] = real * axis[1];
    imY[i] = imag * axis[1];
    reZ[i] = real * axis[2];
    imZ[i] = imag * axis[2];
  }

  const cs = slice.cell_size_m;
  const hasPhysicalScale =
    cs != null &&
    cs.length >= 3 &&
    Number.isFinite(cs[0]) &&
    Number.isFinite(cs[1]) &&
    Number.isFinite(cs[2]) &&
    cs[0] > 0 &&
    cs[1] > 0 &&
    cs[2] > 0;
  const bounds: readonly [number, number, number, number, number, number] = hasPhysicalScale
    ? [0, nx * cs[0], 0, ny * cs[1], 0, cs[2]]
    : [0, nx, 0, ny, 0, 1];

  const rawM0 = slice.m0_dir;
  const resolvedM0: readonly [number, number, number] =
    rawM0 &&
    rawM0.length >= 3 &&
    Number.isFinite(rawM0[0]) &&
    Number.isFinite(rawM0[1]) &&
    Number.isFinite(rawM0[2]) &&
    Math.hypot(rawM0[0], rawM0[1], rawM0[2]) > 1e-9
      ? [rawM0[0], rawM0[1], rawM0[2]]
      : [0, 0, 1];

  return {
    kind: "fdm-grid",
    nx,
    ny,
    nz: 1,
    bounds,
    vector: { reX, imX, reY, imY, reZ, imZ },
    m0Dir: resolvedM0,
    circularDisk: options.circularDisk,
    label: options.label,
    frequencyHz: slice.focus_frequency_hz,
  };
}

/**
 * Converts a backend `TrajectoryModeVolume3D` (full 3D complex vector mode volume)
 * into a 3D regular FDM grid (`nx × ny × nz`) with physical bounds and full
 * `(reX, imX, reY, imY, reZ, imZ)` components for live 3D vector & chirality views.
 */
export function spatialRegularGridFromModeVolume3D(
  vol: TrajectoryModeVolume3D,
  options: { readonly label?: string; readonly circularDisk?: boolean } = {},
): SpatialRegularGridFieldData {
  const nx = Math.max(1, Math.floor(vol.nx));
  const ny = Math.max(1, Math.floor(vol.ny));
  const nz = Math.max(1, Math.floor(vol.nz));
  const total = nx * ny * nz;
  const reX = new Float64Array(total);
  const imX = new Float64Array(total);
  const reY = new Float64Array(total);
  const imY = new Float64Array(total);
  const reZ = new Float64Array(total);
  const imZ = new Float64Array(total);

  const axes = modeChannelAxes(vol.components, vol.m0_dir);
  for (let cell = 0; cell < total; cell++) {
    const base = cell * axes.length;
    for (let ch = 0; ch < axes.length; ch++) {
      const axis = axes[ch];
      const rv = vol.re[base + ch] ?? 0;
      const iv = vol.im[base + ch] ?? 0;
      reX[cell] += rv * axis[0];
      imX[cell] += iv * axis[0];
      reY[cell] += rv * axis[1];
      imY[cell] += iv * axis[1];
      reZ[cell] += rv * axis[2];
      imZ[cell] += iv * axis[2];
    }
  }

  const [dx, dy, dz] = vol.cell_size_m;
  const hasPhysicalScale =
    Number.isFinite(dx) && Number.isFinite(dy) && Number.isFinite(dz) && dx > 0 && dy > 0 && dz > 0;
  const bounds: readonly [number, number, number, number, number, number] = hasPhysicalScale
    ? [0, nx * dx, 0, ny * dy, 0, nz * dz]
    : [0, nx, 0, ny, 0, nz];

  const rawM0 = vol.m0_dir;
  const resolvedM0: readonly [number, number, number] =
    rawM0 &&
    rawM0.length >= 3 &&
    Number.isFinite(rawM0[0]) &&
    Number.isFinite(rawM0[1]) &&
    Number.isFinite(rawM0[2]) &&
    Math.hypot(rawM0[0], rawM0[1], rawM0[2]) > 1e-9
      ? [rawM0[0], rawM0[1], rawM0[2]]
      : [0, 0, 1];

  return {
    kind: "fdm-grid",
    nx,
    ny,
    nz,
    bounds,
    vector: { reX, imX, reY, imY, reZ, imZ },
    m0Dir: resolvedM0,
    circularDisk: options.circularDisk,
    label: options.label,
    frequencyHz: vol.focus_frequency_hz,
  };
}

/**
 * Resolves the vector component (`"x" | "y" | "z"`) with the largest complex L2 energy,
 * preventing single-component trajectory slices from rendering all-zero phasors.
 */
export function resolveDominantVectorComponent(
  field: SpatialModeFieldData | null | undefined,
): "x" | "y" | "z" {
  if (!field) return "z";
  const vec = field.vector;
  let ex = 0;
  let ey = 0;
  let ez = 0;
  const len = vec.reX.length;
  for (let i = 0; i < len; i++) {
    const rx = vec.reX[i] ?? 0;
    const ix = vec.imX[i] ?? 0;
    const ry = vec.reY[i] ?? 0;
    const iy = vec.imY[i] ?? 0;
    const rz = vec.reZ[i] ?? 0;
    const iz = vec.imZ[i] ?? 0;
    ex += rx * rx + ix * ix;
    ey += ry * ry + iy * iy;
    ez += rz * rz + iz * iz;
  }
  if (ez >= ex && ez >= ey && ez > 0) return "z";
  if (ey >= ex && ey > 0) return "y";
  if (ex > 0) return "x";
  return "z";
}

/**
 * Extracts surface triangles from a `DecodedTopology` (`FMMT v2/v3` CSR facets
 * with `tri3`/`quad4` triangulation, preferring exterior role `1`, or `FMMT v1`
 * `boundaryFaces` fallback).
 */
export function extractSurfaceTrianglesFromTopology(topology: DecodedTopology): Uint32Array {
  if (topology.facetOffsets && topology.facetNodes && topology.facetOffsets.length >= 2) {
    const facetCount = topology.facetCount ?? topology.facetOffsets.length - 1;
    const roles = topology.facetRoles;
    const hasExterior =
      roles != null &&
      roles.length >= facetCount &&
      (() => {
        for (let f = 0; f < facetCount; f++) {
          if (roles[f] === 1) return true;
        }
        return false;
      })();

    const triList: number[] = [];
    for (let f = 0; f < facetCount; f++) {
      if (hasExterior && roles && roles[f] !== 1) continue;
      const start = topology.facetOffsets[f] ?? 0;
      const end = topology.facetOffsets[f + 1] ?? start;
      const arity = end - start;
      if (arity < 3) continue;
      const n0 = topology.facetNodes[start]!;
      for (let k = 1; k < arity - 1; k++) {
        const n1 = topology.facetNodes[start + k]!;
        const n2 = topology.facetNodes[start + k + 1]!;
        triList.push(n0, n1, n2);
      }
    }
    if (triList.length >= 3) {
      return Uint32Array.from(triList);
    }
  }

  if (topology.boundaryFaces && topology.boundaryFaces.length >= 3) {
    const count = Math.floor(topology.boundaryFaces.length / 3) * 3;
    return topology.boundaryFaces.slice(0, count);
  }

  return new Uint32Array(0);
}

/** Tessellate only after the active cells were chosen on the canonical mesh.
 * Interpolate Re and Im before computing norms, phase or phasor rotation. */
function sampledSurface(
  selection: ReturnType<typeof prepareBernsteinDisplay>,
  field: DecodedComplexFieldVector | DecodedFieldVector,
  vector: ComplexModeVector,
  options: Pick<SpatialFemSurfaceFieldData, "label" | "frequencyHz" | "m0Dir" | "circularDisk">,
): SpatialFemSurfaceFieldData {
  return {
    kind: "fem-surface",
    positions: selection.positionsM,
    triangles: selection.surfaceIndices,
    get tetIndices() { return selection.tetIndices; },
    quadraticExport: selection.quadraticExport,
    midpointMapSha256: field.scopeId ?? undefined,
    vector,
    label: options.label,
    frequencyHz: options.frequencyHz,
    m0Dir: options.m0Dir ?? [0, 0, 1],
    circularDisk: options.circularDisk,
  };
}

function quadraticModeSurface(
  topology: DecodedTopology,
  vector: ComplexModeVector,
  cornerTriangles: Uint32Array,
  cornerTets: Uint32Array,
  compact: boolean,
  markers?: Uint32Array,
) {
  const { nodeCount } = topology;
  if (!cornerTets.length || !cornerTriangles.length) {
    throw new Error("FMMT v3 requires active Tet4 cells and a surface to display the mode");
  }
  const selected = prepareQuadraticSelection(topology, cornerTets, cornerTriangles, markers, compact);
  const { positionsM, nodeIndices, corners, quadraticExport } = selected;
  const edges = quadraticExport.geometryEdgeVertices;
  const count = positionsM.length / 3;
  const values = {
    reX: new Float64Array(count), imX: new Float64Array(count),
    reY: new Float64Array(count), imY: new Float64Array(count),
    reZ: new Float64Array(count), imZ: new Float64Array(count),
  };
  for (const key of ["reX", "imX", "reY", "imY", "reZ", "imZ"] as const) {
    const source = vector[key];
    const output = values[key];
    if (source.length !== nodeCount) {
      throw new Error("FMMT v3 requires vertex samples; a separate edge-DOF layout is unsupported");
    }
    if (nodeIndices) {
      for (let i = 0; i < corners; i++) output[i] = source[nodeIndices[i]];
    } else output.set(source);
    for (let i = 0; i < edges.length; i += 2) {
      output[corners + i / 2] = output[edges[i]] / 2 + output[edges[i + 1]] / 2;
    }
  }
  return {
    positions: positionsM,
    triangles: selected.surfaceIndices,
    vector: values,
    quadraticExport,
    get tetIndices() { return selected.tetIndices; },
  };
}

/**
 * Extracts and compacts the active magnetic subdomain (surface triangles,
 * tetrahedra, vertex positions, and complex field vectors) when a shared-domain
 * FEM mesh includes an surrounding non-magnetic airbox (marker 0 or nodes absent
 * from `decoded.nodeIndices`). Prevents the opaque zero-field airbox exterior
 * from occluding the interior magnetic sample in 3D and diluting 2D/camera framing.
 */
function compactActiveMagneticSubdomain(
  topology: DecodedTopology,
  vector: ComplexModeVector,
  activeNodeIndices: Uint32Array | readonly number[] | null | undefined,
): {
  readonly positions: Float64Array | Float32Array;
  readonly triangles: Uint32Array;
  readonly tetIndices: Uint32Array | null;
  readonly quadraticExport?: QuadraticGeometryExport;
  readonly vector: ComplexModeVector;
} | null {
  const nodeCount = topology.nodeCount;
  if (nodeCount <= 0) return null;

  const hasCellCsr = Boolean(
    topology.cellOffsets &&
      topology.cellNodes &&
      topology.cellOffsets.length >= 2,
  );
  const hasFlatTets = Boolean(
    !hasCellCsr && topology.indices && topology.indices.length >= 4,
  );
  if (!hasCellCsr && !hasFlatTets) return null;

  const cellCount = hasCellCsr
    ? topology.cellOffsets!.length - 1
    : Math.floor(topology.indices!.length / 4);
  if (cellCount <= 0) return null;

  const cellMarkers =
    topology.cellMarkers && topology.cellMarkers.length >= cellCount
      ? topology.cellMarkers
      : topology.elementMarkers && topology.elementMarkers.length >= cellCount
        ? topology.elementMarkers
        : null;

  let hasAirboxMarker = false;
  let hasMagneticMarker = false;
  if (cellMarkers) {
    for (let c = 0; c < cellCount; c += 1) {
      if (cellMarkers[c] === 0) hasAirboxMarker = true;
      else hasMagneticMarker = true;
      if (hasAirboxMarker && hasMagneticMarker) break;
    }
  }
  const hasMixedMarkers = hasAirboxMarker && hasMagneticMarker;

  let activeNodeMask: Uint8Array | null = null;
  if (activeNodeIndices?.length && (topology.quadraticGeometry || activeNodeIndices.length < nodeCount)) {
    const mask = new Uint8Array(nodeCount);
    for (let i = 0; i < activeNodeIndices.length; i += 1) {
      const idx = activeNodeIndices[i]!;
      if (topology.quadraticGeometry &&
          (!Number.isInteger(idx) || idx < 0 || idx >= nodeCount || mask[idx])) {
        throw new Error("FMMT v3 requires unique in-range vertex identities for a mode");
      }
      if (idx >= 0 && idx < nodeCount) mask[idx] = 1;
    }
    if (activeNodeIndices.length < nodeCount) activeNodeMask = mask;
  }

  // If no explicit active node subset was provided, only filter out marker-0 airbox
  // cells when airbox-only nodes actually carry zero field (preserving airbox H_demag).
  if (!activeNodeMask) {
    if (!hasMixedMarkers || !cellMarkers) return null;
    const magneticNodeMask = new Uint8Array(nodeCount);
    for (let c = 0; c < cellCount; c += 1) {
      if (cellMarkers[c] === 0) continue;
      const start = hasCellCsr ? topology.cellOffsets![c]! : c * 4;
      const end = hasCellCsr ? topology.cellOffsets![c + 1]! : start + 4;
      const nodesArr = hasCellCsr ? topology.cellNodes! : topology.indices!;
      for (let e = start; e < end; e += 1) {
        const nIdx = nodesArr[e]!;
        if (nIdx >= 0 && nIdx < nodeCount) magneticNodeMask[nIdx] = 1;
      }
    }
    let hasMagneticEnergy = false;
    let hasAirboxOnlyEnergy = false;
    for (let i = 0; i < nodeCount; i += 1) {
      const mag2 =
        (vector.reX[i] ?? 0) ** 2 +
        (vector.imX[i] ?? 0) ** 2 +
        (vector.reY[i] ?? 0) ** 2 +
        (vector.imY[i] ?? 0) ** 2 +
        (vector.reZ[i] ?? 0) ** 2 +
        (vector.imZ[i] ?? 0) ** 2;
      if (mag2 <= 1e-60) continue;
      if (magneticNodeMask[i]) hasMagneticEnergy = true;
      else {
        hasAirboxOnlyEnergy = true;
        break;
      }
    }
    if (!hasMagneticEnergy || hasAirboxOnlyEnergy) return null;
    activeNodeMask = magneticNodeMask;
  }

  const activeCells = new Set<number>();
  const filteredTets: number[] = [];
  const nodesArr = hasCellCsr ? topology.cellNodes! : topology.indices!;
  for (let c = 0; c < cellCount; c += 1) {
    if (hasMixedMarkers && cellMarkers && cellMarkers[c] === 0) continue;
    const start = hasCellCsr ? topology.cellOffsets![c]! : c * 4;
    const end = hasCellCsr ? topology.cellOffsets![c + 1]! : start + 4;
    const arity = end - start;
    if (arity < 3) continue;
    let allActive = true;
    for (let e = start; e < end; e += 1) {
      const nIdx = nodesArr[e]!;
      if (nIdx < 0 || nIdx >= nodeCount || !activeNodeMask[nIdx]) {
        allActive = false;
        break;
      }
    }
    if (!allActive) continue;
    activeCells.add(c);
    if (arity === 4) {
      filteredTets.push(
        nodesArr[start]!,
        nodesArr[start + 1]!,
        nodesArr[start + 2]!,
        nodesArr[start + 3]!,
      );
    }
  }

  if (activeCells.size === 0 && topology.quadraticGeometry) {
    throw new Error("FMMT v3 node subset does not cover any complete magnetic Tet4 cell");
  }
  if (activeCells.size === 0 || activeCells.size >= cellCount) return null;

  const rawTriangles = buildTopologySurfaceIndicesForElements(topology, activeCells);
  if (topology.quadraticGeometry) {
    return quadraticModeSurface(
      topology, vector, rawTriangles, Uint32Array.from(filteredTets), true,
      cellMarkers ? Uint32Array.from(activeCells, c => cellMarkers[c]) : undefined,
    );
  }
  if (rawTriangles.length < 3) return null;

  // Compact node indices to only nodes referenced by active magnetic cells/triangles
  // so 3D camera bounds, 2D slice framing, scalar range, and vector arrows focus on the sample.
  const oldToNew = new Int32Array(nodeCount).fill(-1);
  let nextIdx = 0;
  const markNode = (oldIdx: number): number => {
    let mapped = oldToNew[oldIdx]!;
    if (mapped < 0) {
      mapped = nextIdx;
      oldToNew[oldIdx] = mapped;
      nextIdx += 1;
    }
    return mapped;
  };

  const remappedTriangles = new Uint32Array(rawTriangles.length);
  for (let i = 0; i < rawTriangles.length; i += 1) {
    remappedTriangles[i] = markNode(rawTriangles[i]!);
  }
  const remappedTets =
    filteredTets.length >= 4 ? new Uint32Array(filteredTets.length) : null;
  if (remappedTets) {
    for (let i = 0; i < filteredTets.length; i += 1) {
      remappedTets[i] = markNode(filteredTets[i]!);
    }
  }

  const positions = new Float32Array(nextIdx * 3);
  const reX = new Float64Array(nextIdx);
  const imX = new Float64Array(nextIdx);
  const reY = new Float64Array(nextIdx);
  const imY = new Float64Array(nextIdx);
  const reZ = new Float64Array(nextIdx);
  const imZ = new Float64Array(nextIdx);

  for (let oldIdx = 0; oldIdx < nodeCount; oldIdx += 1) {
    const mapped = oldToNew[oldIdx]!;
    if (mapped < 0) continue;
    positions[mapped * 3] = topology.positions[oldIdx * 3] ?? 0;
    positions[mapped * 3 + 1] = topology.positions[oldIdx * 3 + 1] ?? 0;
    positions[mapped * 3 + 2] = topology.positions[oldIdx * 3 + 2] ?? 0;
    reX[mapped] = vector.reX[oldIdx] ?? 0;
    imX[mapped] = vector.imX[oldIdx] ?? 0;
    reY[mapped] = vector.reY[oldIdx] ?? 0;
    imY[mapped] = vector.imY[oldIdx] ?? 0;
    reZ[mapped] = vector.reZ[oldIdx] ?? 0;
    imZ[mapped] = vector.imZ[oldIdx] ?? 0;
  }

  return {
    positions,
    triangles: remappedTriangles,
    tetIndices: remappedTets,
    vector: { reX, imX, reY, imY, reZ, imZ },
  };
}

/**
 * Builds a `SpatialFemSurfaceFieldData` from a decoded `FMMT v2/v3`/`v1` topology
 * and complex mode vector (e.g. `FMVP v5`).
 */
export function spatialFemSurfaceFromTopology(
  topology: DecodedTopology,
  vector: ComplexModeVector,
  options: {
    readonly label?: string;
    readonly frequencyHz?: number;
    readonly circularDisk?: boolean;
    readonly m0Dir?: readonly [number, number, number];
    readonly activeNodeIndices?: Uint32Array | readonly number[] | null;
  } = {},
): SpatialFemSurfaceFieldData {
  if (topology.formatVersion === 3 && !topology.quadraticGeometry) {
    throw new Error("FMMT v3 geometry is missing");
  }
  const compacted = compactActiveMagneticSubdomain(
    topology,
    vector,
    options.activeNodeIndices,
  );
  if (compacted) {
    return {
      kind: "fem-surface",
      positions: compacted.positions,
      triangles: compacted.triangles,
      get tetIndices() { return compacted.tetIndices; },
      quadraticExport: compacted.quadraticExport,
      vector: compacted.vector,
      m0Dir: options.m0Dir ?? [0, 0, 1],
      circularDisk: options.circularDisk,
      label: options.label,
      frequencyHz: options.frequencyHz,
    };
  }

  let triangles = extractSurfaceTrianglesFromTopology(topology);
  if (!triangles.length && topology.quadraticGeometry) {
    triangles = buildTopologySurfaceIndicesForElements(topology, null);
  }
  const tetIndices =
    topology.cellNodes && topology.cellNodes.length >= 4
      ? topology.cellNodes
      : topology.indices && topology.indices.length >= 4
        ? topology.indices
        : null;

  const surface = topology.quadraticGeometry
    ? quadraticModeSurface(
        topology, vector, triangles, tetIndices ?? new Uint32Array(), false,
        topology.cellMarkers?.length ? topology.cellMarkers : topology.elementMarkers,
      )
    : { positions: topology.positions, triangles, tetIndices, vector, quadraticExport: undefined };
  return {
    kind: "fem-surface",
    positions: surface.positions,
    triangles: surface.triangles,
    get tetIndices() { return surface.tetIndices; },
    quadraticExport: surface.quadraticExport,
    vector: surface.vector,
    m0Dir: options.m0Dir ?? [0, 0, 1],
    circularDisk: options.circularDisk,
    label: options.label,
    frequencyHz: options.frequencyHz,
  };
}

/**
 * Unpacks a decoded `FMVP v5` complex field vector (+ optional `FMMT v2/v3` topology)
 * into a unified `SpatialModeFieldData` for 2D/3D Canvas2D rendering.
 */
export function spatialFieldFromDecodedComplex(
  decoded: DecodedComplexFieldVector,
  topology?: DecodedTopology | null,
  options: {
    readonly label?: string;
    readonly frequencyHz?: number;
    readonly circularDisk?: boolean;
    readonly m0Dir?: readonly [number, number, number];
  } = {},
): SpatialModeFieldData {
  if (decoded.scopeKind === "bernstein_p2_midpoints_v1") {
    const selection = prepareBernsteinDisplay(topology, decoded);
    return sampledSurface(selection, decoded, complexModeVectorFromInterleaved(decoded), options);
  }
  if (topology?.quadraticGeometry) checkModeTopology(topology, decoded);
  const unpacked = complexModeVectorFromInterleaved(decoded);

  if (topology && topology.nodeCount > 0) {
    let vector: ComplexModeVector = unpacked;
    if (decoded.nodeIndices && decoded.nodeIndices.length > 0 && topology.nodeCount >= decoded.pointCount) {
      const n = topology.nodeCount;
      const reX = new Float64Array(n);
      const imX = new Float64Array(n);
      const reY = new Float64Array(n);
      const imY = new Float64Array(n);
      const reZ = new Float64Array(n);
      const imZ = new Float64Array(n);
      const count = Math.min(decoded.nodeIndices.length, decoded.pointCount);
      for (let i = 0; i < count; i++) {
        const target = decoded.nodeIndices[i]!;
        if (target >= 0 && target < n) {
          reX[target] = unpacked.reX[i] ?? 0;
          imX[target] = unpacked.imX[i] ?? 0;
          reY[target] = unpacked.reY[i] ?? 0;
          imY[target] = unpacked.imY[i] ?? 0;
          reZ[target] = unpacked.reZ[i] ?? 0;
          imZ[target] = unpacked.imZ[i] ?? 0;
        }
      }
      vector = { reX, imX, reY, imY, reZ, imZ };
    }
    return spatialFemSurfaceFromTopology(topology, vector, {
      ...options,
      activeNodeIndices: decoded.nodeIndices,
    });
  }

  const nx = Math.max(1, decoded.grid[0] || 1);
  const ny = Math.max(1, decoded.grid[1] || 1);
  const nz = Math.max(1, decoded.grid[2] || 1);
  return {
    kind: "fdm-grid",
    nx,
    ny,
    nz,
    vector: unpacked,
    m0Dir: options.m0Dir ?? [0, 0, 1],
    circularDisk: options.circularDisk,
    label: options.label,
    frequencyHz: options.frequencyHz,
  };
}

export type DecodedRealFieldViewKind = "real" | "imag" | "abs" | "phase";

function isDecodedRealFieldViewKind(value: unknown): value is DecodedRealFieldViewKind {
  return value === "real" || value === "imag" || value === "abs" || value === "phase";
}

function checkModeTopology(
  topology: DecodedTopology,
  field: DecodedComplexFieldVector | DecodedFieldVector,
): void {
  isValidFemTopologyForField(topology, field.pointCount, field.nodeIndices);
  const expected = topology.topologyFingerprint?.replace(/^sha256:/, "");
  const actual = field.meshTopologyHash?.replace(/^sha256:/, "");
  if (expected && actual && expected !== actual) {
    throw new Error("FMMT v3 and mode field have different topology fingerprints");
  }
}

function isValidFemTopologyForField(
  topology: DecodedTopology | null | undefined,
  pointCount: number,
  nodeIndices?: readonly number[] | Uint32Array | null,
  scope?: DecodedFieldVector["scopeKind"],
): topology is DecodedTopology {
  if (!topology || topology.nodeCount <= 0) return false;
  // prepareBernsteinDisplay does the full binding before accepting this field.
  if (scope === "bernstein_p2_midpoints_v1") return Boolean(topology.quadraticGeometry);
  if (topology.quadraticGeometry && (nodeIndices?.length
    ? nodeIndices.length !== pointCount || pointCount > topology.nodeCount
    : pointCount !== topology.nodeCount)) {
    throw new Error("FMMT v3 requires a matching vertex field or an explicit vertex subset");
  }
  if (nodeIndices && nodeIndices.length > 0) {
    return topology.nodeCount >= pointCount;
  }
  return topology.nodeCount === pointCount;
}

function scatterComplexVectorToTopology(
  vector: ComplexModeVector,
  pointCount: number,
  topology: DecodedTopology,
  nodeIndices?: readonly number[] | Uint32Array | null,
): ComplexModeVector {
  if (!nodeIndices || nodeIndices.length === 0 || topology.nodeCount < pointCount) {
    return vector;
  }
  const fullN = topology.nodeCount;
  const fReX = new Float64Array(fullN);
  const fImX = new Float64Array(fullN);
  const fReY = new Float64Array(fullN);
  const fImY = new Float64Array(fullN);
  const fReZ = new Float64Array(fullN);
  const fImZ = new Float64Array(fullN);
  const count = Math.min(nodeIndices.length, pointCount);
  for (let i = 0; i < count; i += 1) {
    const target = nodeIndices[i]!;
    if (target >= 0 && target < fullN) {
      fReX[target] = vector.reX[i] ?? 0;
      fImX[target] = vector.imX[i] ?? 0;
      fReY[target] = vector.reY[i] ?? 0;
      fImY[target] = vector.imY[i] ?? 0;
      fReZ[target] = vector.reZ[i] ?? 0;
      fImZ[target] = vector.imZ[i] ?? 0;
    }
  }
  return { reX: fReX, imX: fImX, reY: fReY, imY: fImY, reZ: fReZ, imZ: fImZ };
}

/**
 * Unpacks a paired `(Re[δm], Im[δm])` set of real `DecodedFieldVector` slices
 * into a full complex `SpatialModeFieldData` so `amplitude`, `phase`, `phasor`,
 * `chirality`, and phase-clock animation are mathematically exact.
 */
export function spatialFieldFromDecodedRealImagPair(
  realField: DecodedFieldVector,
  imagField: DecodedFieldVector,
  topology?: DecodedTopology | null,
  options: {
    readonly label?: string;
    readonly frequencyHz?: number;
    readonly circularDisk?: boolean;
    readonly m0Dir?: readonly [number, number, number];
  } = {},
): SpatialModeFieldData {
  // Separate v5 responses do not embed a common immutable generation.
  // Request one complex member so real and imaginary rows cannot drift.
  if (realField.scopeKind === "bernstein_p2_midpoints_v1" ||
      imagField.scopeKind === "bernstein_p2_midpoints_v1") {
    throw new Error("Load one complex RF payload for verified P2 edge samples.");
  }
  if (topology?.quadraticGeometry) {
    checkModeTopology(topology, realField);
    checkModeTopology(topology, imagField);
  }
  if (topology?.quadraticGeometry &&
      (realField.pointCount !== imagField.pointCount ||
       realField.nodeIndices?.length !== imagField.nodeIndices?.length ||
       realField.nodeIndices?.some((id, i) => id !== imagField.nodeIndices?.[i]))) {
    throw new Error("FMMT v3 real and imaginary samples have different vertex mappings");
  }
  const n = Math.min(realField.pointCount, imagField.pointCount);
  const nCompRe = Math.max(1, realField.nComp);
  const nCompIm = Math.max(1, imagField.nComp);
  const reX = new Float64Array(n);
  const imX = new Float64Array(n);
  const reY = new Float64Array(n);
  const imY = new Float64Array(n);
  const reZ = new Float64Array(n);
  const imZ = new Float64Array(n);

  for (let i = 0; i < n; i += 1) {
    const baseRe = i * nCompRe;
    const baseIm = i * nCompIm;
    reX[i] = realField.values[baseRe] ?? 0;
    imX[i] = imagField.values[baseIm] ?? 0;
    if (nCompRe >= 2) reY[i] = realField.values[baseRe + 1] ?? 0;
    if (nCompIm >= 2) imY[i] = imagField.values[baseIm + 1] ?? 0;
    if (nCompRe >= 3) reZ[i] = realField.values[baseRe + 2] ?? 0;
    if (nCompIm >= 3) imZ[i] = imagField.values[baseIm + 2] ?? 0;
  }

  const unpacked: ComplexModeVector = { reX, imX, reY, imY, reZ, imZ };
  if (topology && topology.nodeCount > 0) {
    const vector = scatterComplexVectorToTopology(
      unpacked,
      n,
      topology,
      realField.nodeIndices,
    );
    return spatialFemSurfaceFromTopology(topology, vector, {
      ...options,
      activeNodeIndices: realField.nodeIndices,
    });
  }

  return {
    kind: "fdm-grid",
    nx: Math.max(1, realField.grid[0] || 1),
    ny: Math.max(1, realField.grid[1] || 1),
    nz: Math.max(1, realField.grid[2] || 1),
    vector: unpacked,
    m0Dir: options.m0Dir ?? [0, 0, 1],
    circularDisk: options.circularDisk,
    label: options.label,
    frequencyHz: options.frequencyHz,
  };
}

/**
 * Unpacks a real-valued `DecodedFieldVector` (e.g. hysteresis/saved snapshot or
 * projected parametric mode slice) into a `SpatialModeFieldData` for unified
 * 2D/3D Canvas2D/WebGL rendering.
 *
 * When `options.fieldView === "phase"`, each pre-projected phase angle `theta`
 * in `[-pi, pi]` is lifted to the exact unit complex phasor `(cos(theta), sin(theta))`
 * so downstream `atan2(im, re)` recovers `theta` faithfully with uniform unit
 * amplitude instead of collapsing to `{0, pi}`.
 */
export function spatialFieldFromDecodedRealVector(
  decoded: DecodedFieldVector,
  topology?: DecodedTopology | null,
  options: {
    readonly label?: string;
    readonly frequencyHz?: number;
    readonly circularDisk?: boolean;
    readonly m0Dir?: readonly [number, number, number];
    readonly fieldView?: DecodedRealFieldViewKind;
  } = {},
): SpatialModeFieldData {
  const n = decoded.pointCount;
  const nComp = Math.max(1, decoded.nComp);
  const reX = new Float64Array(n);
  const imX = new Float64Array(n);
  const reY = new Float64Array(n);
  const imY = new Float64Array(n);
  const reZ = new Float64Array(n);
  const imZ = new Float64Array(n);

  const selected = decoded.scopeKind === "bernstein_p2_midpoints_v1"
    ? prepareBernsteinDisplay(topology, decoded) : null;
  if (!selected && topology?.quadraticGeometry) checkModeTopology(topology, decoded);
  if (options.fieldView === "phase") {
    for (let i = 0; i < n; i += 1) {
      const base = i * nComp;
      const ax = decoded.values[base] ?? Number.NaN;
      if (Number.isFinite(ax)) {
        reX[i] = Math.cos(ax);
        imX[i] = Math.sin(ax);
      }
      if (nComp >= 2) {
        const ay = decoded.values[base + 1] ?? Number.NaN;
        if (Number.isFinite(ay)) {
          reY[i] = Math.cos(ay);
          imY[i] = Math.sin(ay);
        }
      }
      if (nComp >= 3) {
        const az = decoded.values[base + 2] ?? Number.NaN;
        if (Number.isFinite(az)) {
          reZ[i] = Math.cos(az);
          imZ[i] = Math.sin(az);
        }
      }
    }
  } else {
    for (let i = 0; i < n; i += 1) {
      const base = i * nComp;
      reX[i] = decoded.values[base] ?? 0;
      if (nComp >= 2) reY[i] = decoded.values[base + 1] ?? 0;
      if (nComp >= 3) reZ[i] = decoded.values[base + 2] ?? 0;
    }
  }

  const unpacked: ComplexModeVector = { reX, imX, reY, imY, reZ, imZ };
  if (selected) return sampledSurface(selected, decoded, unpacked, options);
  if (topology && topology.nodeCount > 0) {
    const vector = scatterComplexVectorToTopology(
      unpacked,
      n,
      topology,
      decoded.nodeIndices,
    );
    return spatialFemSurfaceFromTopology(topology, vector, {
      ...options,
      activeNodeIndices: decoded.nodeIndices,
    });
  }

  return {
    kind: "fdm-grid",
    nx: Math.max(1, decoded.grid[0] || 1),
    ny: Math.max(1, decoded.grid[1] || 1),
    nz: Math.max(1, decoded.grid[2] || 1),
    vector: unpacked,
    m0Dir: options.m0Dir ?? [0, 0, 1],
    circularDisk: options.circularDisk,
    label: options.label,
    frequencyHz: options.frequencyHz,
  };
}

/** Hard pre-allocation memory budget for multi-layer FDM boundary surface extraction (128 MiB). */
export const MAX_MULTILAYER_SURFACE_BYTES = 128 * 1024 * 1024;
/** Bytes per emitted boundary quad: 4 verts * (3*4 pos + 6*8 complex) + 6*4 tri indices = 264 bytes. */
const MULTILAYER_BYTES_PER_QUAD = 4 * (12 + 48) + 24;

function buildMultilayerSavedStudySurface(
  payload: SavedStudyStageResultSpatialPayload,
  options: { readonly label?: string; readonly maxBytes?: number } = {},
): SpatialFemSurfaceFieldData {
  const { state, support, magnetization } = payload;
  if (state.geometry.kind !== "fdm_multilayer") {
    throw new Error("Expected fdm_multilayer geometry.");
  }

  const maxBytes = Math.max(4096, options.maxBytes ?? MAX_MULTILAYER_SURFACE_BYTES);

  // Pass 1: build per-layer occupancy bitmaps and count ONLY exposed exterior boundary faces
  // (culling interior shared faces between adjacent active cells reduces memory by ~O(N^(1/3))).
  interface LayerOccupancy {
    readonly nx: number;
    readonly ny: number;
    readonly nz: number;
    readonly dx: number;
    readonly dy: number;
    readonly dz: number;
    readonly ox: number;
    readonly oy: number;
    readonly oz: number;
    readonly valueOffset: number;
    readonly active: Uint8Array;
  }

  const layers: LayerOccupancy[] = [];
  let exposedQuadCount = 0;

  for (const layer of state.geometry.layers) {
    const [nx, ny, nz] = layer.grid_cells;
    const [dx, dy, dz] = layer.cell_size_m;
    const [ox, oy, oz] = layer.origin_m;
    const cellCount = nx * ny * nz;
    const active = new Uint8Array(cellCount);
    for (let i = 0; i < cellCount; i += 1) {
      const sampleIndex = layer.value_offset + i;
      if (!support || savedSupportNodeIsActive(support, sampleIndex)) {
        active[i] = 1;
      }
    }

    const nxy = nx * ny;
    for (let iz = 0; iz < nz; iz += 1) {
      for (let iy = 0; iy < ny; iy += 1) {
        const rowBase = iz * nxy + iy * nx;
        for (let ix = 0; ix < nx; ix += 1) {
          const idx = rowBase + ix;
          if (active[idx] === 0) continue;
          if (iz === 0 || active[idx - nxy] === 0) exposedQuadCount += 1;
          if (iz === nz - 1 || active[idx + nxy] === 0) exposedQuadCount += 1;
          if (iy === 0 || active[idx - nx] === 0) exposedQuadCount += 1;
          if (iy === ny - 1 || active[idx + nx] === 0) exposedQuadCount += 1;
          if (ix === 0 || active[idx - 1] === 0) exposedQuadCount += 1;
          if (ix === nx - 1 || active[idx + 1] === 0) exposedQuadCount += 1;
        }
      }
    }

    layers.push({
      nx,
      ny,
      nz,
      dx,
      dy,
      dz,
      ox,
      oy,
      oz,
      valueOffset: layer.value_offset,
      active,
    });
  }

  const estimatedBytes = exposedQuadCount * MULTILAYER_BYTES_PER_QUAD;
  if (estimatedBytes > maxBytes) {
    throw new Error(
      `Multilayer 3D boundary surface requires ${(estimatedBytes / (1024 * 1024)).toFixed(1)} MiB (${exposedQuadCount} faces), exceeding the ${(maxBytes / (1024 * 1024)).toFixed(1)} MiB safety budget.`,
    );
  }

  const vertexCount = exposedQuadCount * 4;
  const positions = new Float32Array(vertexCount * 3);
  const triangles = new Uint32Array(exposedQuadCount * 6);
  const reX = new Float64Array(vertexCount);
  const imX = new Float64Array(vertexCount);
  const reY = new Float64Array(vertexCount);
  const imY = new Float64Array(vertexCount);
  const reZ = new Float64Array(vertexCount);
  const imZ = new Float64Array(vertexCount);

  let quadCursor = 0;
  const emitQuad = (
    c0: readonly [number, number, number],
    c1: readonly [number, number, number],
    c2: readonly [number, number, number],
    c3: readonly [number, number, number],
    mx: number,
    my: number,
    mz: number,
  ) => {
    const vBase = quadCursor * 4;
    const quadCorners = [c0, c1, c2, c3] as const;
    for (let k = 0; k < 4; k += 1) {
      const v = vBase + k;
      const pt = quadCorners[k]!;
      positions[v * 3] = pt[0];
      positions[v * 3 + 1] = pt[1];
      positions[v * 3 + 2] = pt[2];
      reX[v] = mx;
      reY[v] = my;
      reZ[v] = mz;
    }
    const tBase = quadCursor * 6;
    triangles[tBase] = vBase;
    triangles[tBase + 1] = vBase + 1;
    triangles[tBase + 2] = vBase + 2;
    triangles[tBase + 3] = vBase;
    triangles[tBase + 4] = vBase + 2;
    triangles[tBase + 5] = vBase + 3;
    quadCursor += 1;
  };

  for (const layer of layers) {
    const { nx, ny, nz, dx, dy, dz, ox, oy, oz, valueOffset, active } = layer;
    const nxy = nx * ny;
    for (let iz = 0; iz < nz; iz += 1) {
      const z0 = oz + iz * dz;
      const z1 = z0 + dz;
      for (let iy = 0; iy < ny; iy += 1) {
        const y0 = oy + iy * dy;
        const y1 = y0 + dy;
        const rowBase = iz * nxy + iy * nx;
        for (let ix = 0; ix < nx; ix += 1) {
          const idx = rowBase + ix;
          if (active[idx] === 0) continue;
          const x0 = ox + ix * dx;
          const x1 = x0 + dx;
          const sampleIndex = valueOffset + idx;
          const mx = magnetization[sampleIndex * 3] ?? 0;
          const my = magnetization[sampleIndex * 3 + 1] ?? 0;
          const mz = magnetization[sampleIndex * 3 + 2] ?? 0;

          if (iz === 0 || active[idx - nxy] === 0) {
            emitQuad([x0, y0, z0], [x0, y1, z0], [x1, y1, z0], [x1, y0, z0], mx, my, mz);
          }
          if (iz === nz - 1 || active[idx + nxy] === 0) {
            emitQuad([x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1], mx, my, mz);
          }
          if (iy === 0 || active[idx - nx] === 0) {
            emitQuad([x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1], mx, my, mz);
          }
          if (iy === ny - 1 || active[idx + nx] === 0) {
            emitQuad([x1, y1, z0], [x0, y1, z0], [x0, y1, z1], [x1, y1, z1], mx, my, mz);
          }
          if (ix === 0 || active[idx - 1] === 0) {
            emitQuad([x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0], mx, my, mz);
          }
          if (ix === nx - 1 || active[idx + 1] === 0) {
            emitQuad([x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1], mx, my, mz);
          }
        }
      }
    }
  }

  return {
    kind: "fem-surface",
    positions,
    triangles,
    tetIndices: null,
    vector: { reX, imX, reY, imY, reZ, imZ },
    m0Dir: [0, 0, 1],
    label: options.label ?? payload.label,
  };
}

/**
 * Converts a loaded saved `StudyStageResult` payload (state descriptor +
 * optional FEM topology + magnetic support + validated magnetization) into a
 * unified `SpatialModeFieldData` for Analyze 3D & 2D rendering.
 */
export function spatialFieldFromSavedStudyResult(
  payload: SavedStudyStageResultSpatialPayload,
  options: { readonly label?: string } = {},
): SpatialModeFieldData {
  const { state, topology, support, magnetization } = payload;
  const label = options.label ?? payload.label;
  const sampleCount = state.sample_count;

  if (state.geometry.kind === "fem") {
    if (!topology || topology.nodeCount <= 0) {
      throw new Error("Saved FEM study result topology is unavailable.");
    }
    const trace = payload.trace;
    const selected = trace ? prepareBernsteinDisplay(topology, trace, support) : null;
    const data = trace?.values ?? magnetization;
    const n = trace?.pointCount ?? topology.nodeCount;
    const reX = new Float64Array(n);
    const imX = new Float64Array(n);
    const reY = new Float64Array(n);
    const imY = new Float64Array(n);
    const reZ = new Float64Array(n);
    const imZ = new Float64Array(n);

    for (let i = 0; i < n; i += 1) {
      if (!trace && support && !savedSupportNodeIsActive(support, i)) continue;
      reX[i] = data[i * 3] ?? 0;
      reY[i] = data[i * 3 + 1] ?? 0;
      reZ[i] = data[i * 3 + 2] ?? 0;
    }
    if (trace && selected) {
      return sampledSurface(selected, trace, { reX, imX, reY, imY, reZ, imZ }, { label });
    }

    if (topology.quadraticGeometry) {
      const activeNodeIndices = support
        ? Uint32Array.from({ length: n }, (_, i) => i).filter(i => savedSupportNodeIsActive(support, i))
        : undefined;
      if (activeNodeIndices?.length === 0) throw new Error("Saved FEM mode has no active nodes");
      return spatialFemSurfaceFromTopology(topology, { reX, imX, reY, imY, reZ, imZ }, {
        activeNodeIndices, label,
      });
    }
    let triangles: Uint32Array;
    if (support && topology.cellOffsets && topology.cellNodes) {
      const activeCells = new Set<number>();
      const offsets = topology.cellOffsets;
      const nodes = topology.cellNodes;
      for (let cell = 0; cell < offsets.length - 1; cell += 1) {
        let active = true;
        for (let entry = offsets[cell]!; entry < offsets[cell + 1]!; entry += 1) {
          if (!savedSupportNodeIsActive(support, nodes[entry]!)) {
            active = false;
            break;
          }
        }
        if (active) activeCells.add(cell);
      }
      triangles = buildTopologySurfaceIndicesForElements(topology, activeCells);
      if (triangles.length === 0) {
        triangles = extractSurfaceTrianglesFromTopology(topology);
      }
    } else {
      triangles = extractSurfaceTrianglesFromTopology(topology);
    }

    const tetIndices =
      topology.cellNodes && topology.cellNodes.length >= 4
        ? topology.cellNodes
        : topology.indices && topology.indices.length >= 4
          ? topology.indices
          : null;

    return {
      kind: "fem-surface",
      positions: topology.positions,
      triangles,
      tetIndices,
      vector: { reX, imX, reY, imY, reZ, imZ },
      m0Dir: [0, 0, 1],
      label,
    };
  }

  if (state.geometry.kind === "fdm_multilayer") {
    if (state.geometry.layers.length !== 1) {
      return buildMultilayerSavedStudySurface(payload, { label });
    }
    const layer = state.geometry.layers[0]!;
    const [nx, ny, nz] = layer.grid_cells;
    const [dx, dy, dz] = layer.cell_size_m;
    const [ox, oy, oz] = layer.origin_m;
    const count = nx * ny * nz;
    const reX = new Float64Array(count);
    const imX = new Float64Array(count);
    const reY = new Float64Array(count);
    const imY = new Float64Array(count);
    const reZ = new Float64Array(count);
    const imZ = new Float64Array(count);
    for (let i = 0; i < count; i += 1) {
      const sampleIndex = layer.value_offset + i;
      if (support && !savedSupportNodeIsActive(support, sampleIndex)) continue;
      reX[i] = magnetization[sampleIndex * 3] ?? 0;
      reY[i] = magnetization[sampleIndex * 3 + 1] ?? 0;
      reZ[i] = magnetization[sampleIndex * 3 + 2] ?? 0;
    }
    return {
      kind: "fdm-grid",
      nx,
      ny,
      nz,
      bounds: [ox, ox + nx * dx, oy, oy + ny * dy, oz, oz + nz * dz],
      vector: { reX, imX, reY, imY, reZ, imZ },
      m0Dir: [0, 0, 1],
      label,
    };
  }

  const [nx, ny, nz] = state.geometry.grid_cells;
  const [dx, dy, dz] = state.geometry.cell_size_m;
  const [ox, oy, oz] = state.geometry.origin_m;
  const reX = new Float64Array(sampleCount);
  const imX = new Float64Array(sampleCount);
  const reY = new Float64Array(sampleCount);
  const imY = new Float64Array(sampleCount);
  const reZ = new Float64Array(sampleCount);
  const imZ = new Float64Array(sampleCount);
  for (let i = 0; i < sampleCount; i += 1) {
    if (support && !savedSupportNodeIsActive(support, i)) continue;
    reX[i] = magnetization[i * 3] ?? 0;
    reY[i] = magnetization[i * 3 + 1] ?? 0;
    reZ[i] = magnetization[i * 3 + 2] ?? 0;
  }

  return {
    kind: "fdm-grid",
    nx,
    ny,
    nz,
    bounds: [ox, ox + nx * dx, oy, oy + ny * dy, oz, oz + nz * dz],
    vector: { reX, imX, reY, imY, reZ, imZ },
    m0Dir: [0, 0, 1],
    label,
  };
}

function isTrajectoryModeSlice2D(value: unknown): value is TrajectoryModeSlice2D {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.nx === "number" &&
    typeof candidate.ny === "number" &&
    Array.isArray(candidate.amplitude) &&
    Array.isArray(candidate.phase)
  );
}

function isDecodedComplexFieldVector(value: unknown): value is DecodedComplexFieldVector {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Record<string, unknown>;
  return (
    candidate.dtype === "complex128" &&
    typeof candidate.pointCount === "number" &&
    candidate.values instanceof Float64Array
  );
}

function isDecodedRealFieldVector(value: unknown): value is DecodedFieldVector {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Record<string, unknown>;
  const validDtype = candidate.dtype === "float32" || candidate.dtype === "float64";
  const validValues =
    candidate.values instanceof Float32Array || candidate.values instanceof Float64Array;
  return (
    validDtype &&
    validValues &&
    typeof candidate.pointCount === "number" &&
    typeof candidate.nComp === "number" &&
    Array.isArray(candidate.grid)
  );
}

/**
 * Resolves heterogeneous cached payloads (from `DerivedPayloadCache`, plugin props,
 * or inline `ActiveResultFieldRef.modeSlice2D`) into `SpatialModeFieldData`.
 */
function isTrajectoryModeVolume3D(value: unknown): value is TrajectoryModeVolume3D {
  if (!value || typeof value !== "object") return false;
  const v = value as Record<string, unknown>;
  return (
    typeof v.nx === "number" &&
    typeof v.ny === "number" &&
    typeof v.nz === "number" &&
    Array.isArray(v.components) &&
    Array.isArray(v.re) &&
    Array.isArray(v.im)
  );
}

function resolveTrajectoryGrid(
  payload: TrajectoryModeVolume3D | TrajectoryModeSlice2D,
  label?: string,
): SpatialRegularGridFieldData | null {
  try {
    return "nz" in payload
      ? spatialRegularGridFromModeVolume3D(payload, { label })
      : spatialRegularGridFromModeSlice2D(payload, { label });
  } catch (error) {
    if (error instanceof InvalidModeChannels) return null;
    throw error;
  }
}

export function resolveSpatialFieldDataFromPayload(
  payload: unknown,
  ref?: ActiveResultFieldRef | null,
): SpatialModeFieldData | null {
  if (payload && typeof payload === "object") {
    if (isSavedStudyStageResultSpatialPayload(payload)) {
      return spatialFieldFromSavedStudyResult(payload, { label: ref?.label });
    }
    const obj = payload as Record<string, unknown>;
    if (obj.kind === "fdm-grid" || obj.kind === "fem-surface") {
      return payload as SpatialModeFieldData;
    }
    if (obj.kind === "grid3d") {
      const src = payload as Extract<ComplexMode3DSource, { kind: "grid3d" }>;
      return {
        kind: "fdm-grid",
        nx: src.nx,
        ny: src.ny,
        nz: src.nz,
        bounds: src.bounds,
        supportMask: src.supportMask,
        vector: src.vector,
        label: ref?.label,
        frequencyHz: ref?.frequencyHz,
      };
    }
    if (obj.kind === "unstructured") {
      const src = payload as Extract<ComplexMode3DSource, { kind: "unstructured" }>;
      return {
        kind: "fem-surface",
        positions: src.positions,
        triangles: new Uint32Array(0),
        tetIndices: src.tetIndices,
        vector: src.vector,
        label: ref?.label,
        frequencyHz: ref?.frequencyHz,
      };
    }
    if (isTrajectoryModeVolume3D(obj)) {
      return resolveTrajectoryGrid(obj, ref?.label);
    }
    if (Array.isArray(obj.mode_volumes_3d) && obj.mode_volumes_3d.length > 0) {
      const candidate = obj.mode_volumes_3d[0];
      if (isTrajectoryModeVolume3D(candidate)) {
        return resolveTrajectoryGrid(candidate, ref?.label);
      }
    }
    if (isTrajectoryModeSlice2D(obj)) {
      return resolveTrajectoryGrid(obj, ref?.label);
    }
    if (isTrajectoryModeSlice2D(obj.mode_slice_2d)) {
      return resolveTrajectoryGrid(obj.mode_slice_2d, ref?.label);
    }
    if (isDecodedComplexFieldVector(obj)) {
      if (ref?.discretization === "fem") {
        return null;
      }
      return spatialFieldFromDecodedComplex(obj, null, {
        label: ref?.label,
        frequencyHz: ref?.frequencyHz,
      });
    }
    if (isDecodedRealFieldVector(obj)) {
      if (ref?.discretization === "fem") {
        return null;
      }
      return spatialFieldFromDecodedRealVector(obj, null, {
        label: ref?.label,
        frequencyHz: ref?.frequencyHz,
      });
    }
    const nestedMesh = (obj.mesh ?? obj.topology ?? obj.decodedTopology) as
      | DecodedTopology
      | null
      | undefined;
    const nestedRealField = obj.realField;
    const nestedImagField = obj.imagField;
    if (isDecodedRealFieldVector(nestedRealField) && isDecodedRealFieldVector(nestedImagField)) {
      if (nestedRealField.pointCount !== nestedImagField.pointCount) {
        return null;
      }
      if (ref?.discretization === "fem") {
        if (
          !isValidFemTopologyForField(
            nestedMesh,
            nestedRealField.pointCount,
            nestedRealField.nodeIndices,
          )
        ) {
          return null;
        }
      } else if (
        nestedMesh &&
        !isValidFemTopologyForField(
          nestedMesh,
          nestedRealField.pointCount,
          nestedRealField.nodeIndices,
        )
      ) {
        return null;
      }
      return spatialFieldFromDecodedRealImagPair(
        nestedRealField,
        nestedImagField,
        nestedMesh ?? null,
        {
          label: ref?.label,
          frequencyHz: ref?.frequencyHz,
        },
      );
    }
    const nestedField = obj.field ?? obj.decodedField;
    const nestedFieldView = isDecodedRealFieldViewKind(obj.fieldView)
      ? obj.fieldView
      : undefined;
    if (isDecodedComplexFieldVector(nestedField)) {
      if (ref?.discretization === "fem") {
        if (
          !isValidFemTopologyForField(nestedMesh, nestedField.pointCount, nestedField.nodeIndices, nestedField.scopeKind)
        ) {
          return null;
        }
      } else if (
        nestedMesh &&
        !isValidFemTopologyForField(nestedMesh, nestedField.pointCount, nestedField.nodeIndices, nestedField.scopeKind)
      ) {
        return null;
      }
      return spatialFieldFromDecodedComplex(nestedField, nestedMesh ?? null, {
        label: ref?.label,
        frequencyHz: ref?.frequencyHz,
      });
    }
    if (isDecodedRealFieldVector(nestedField)) {
      if (ref?.discretization === "fem") {
        if (
          !isValidFemTopologyForField(nestedMesh, nestedField.pointCount, nestedField.nodeIndices, nestedField.scopeKind)
        ) {
          return null;
        }
      } else if (
        nestedMesh &&
        !isValidFemTopologyForField(nestedMesh, nestedField.pointCount, nestedField.nodeIndices, nestedField.scopeKind)
      ) {
        return null;
      }
      return spatialFieldFromDecodedRealVector(nestedField, nestedMesh ?? null, {
        label: ref?.label,
        frequencyHz: ref?.frequencyHz,
        fieldView: nestedFieldView,
      });
    }
  }

  if (ref?.modeVolume3D) {
    return resolveTrajectoryGrid(ref.modeVolume3D, ref.label);
  }
  if (ref?.modeSlice2D) {
    return resolveTrajectoryGrid(ref.modeSlice2D, ref.label);
  }
  return null;
}

export function toComplexMode3DSource(field: SpatialModeFieldData): ComplexMode3DSource {
  if (field.kind === "fdm-grid") {
    return {
      kind: "grid3d",
      nx: field.nx,
      ny: field.ny,
      nz: field.nz,
      bounds: field.bounds,
      supportMask: field.supportMask,
      vector: field.vector,
    };
  }
  return {
    kind: "unstructured",
    positions: field.positions,
    tetIndices: field.tetIndices ?? null,
    vector: field.vector,
  };
}

/**
 * Detects whether a field represents a circular nanodisk / square symmetric dot
 * that requires a strict `1:1` viewport aspect ratio (zero elliptical distortion).
 */
export function isCircularNanodiskGeometry(
  field: SpatialModeFieldData | null,
  slice?: ComplexModeSlice2D | null,
): boolean {
  if (!field) return false;
  if (field.circularDisk === true) return true;
  if (field.circularDisk === false) return false;

  if (field.label && /\b(?:disk|nanodisk|dot|cylinder|circle)\b/i.test(field.label)) {
    return true;
  }

  // Nodal corners in a mode's support carry no information about the specimen shape.
  if (slice && !(field.kind === "fdm-grid" && field.supportMask)) {
    const du = Math.abs(slice.uMax - slice.uMin);
    const dv = Math.abs(slice.vMax - slice.vMin);
    const ratio = dv > 1e-12 ? du / dv : 1;
    if (Math.abs(ratio - 1) <= 0.08 && slice.nu >= 4 && slice.nv >= 4) {
      const c00 = slice.occupancyMask[0] ?? 1;
      const c10 = slice.occupancyMask[slice.nu - 1] ?? 1;
      const c01 = slice.occupancyMask[(slice.nv - 1) * slice.nu] ?? 1;
      const c11 = slice.occupancyMask[slice.nv * slice.nu - 1] ?? 1;
      if (c00 === 0 && c10 === 0 && c01 === 0 && c11 === 0) {
        return true;
      }
    }
  }

  if (field.kind === "fem-surface" && field.positions.length >= 9) {
    const n = Math.floor(field.positions.length / 3);
    let minX = Number.POSITIVE_INFINITY;
    let maxX = Number.NEGATIVE_INFINITY;
    let minY = Number.POSITIVE_INFINITY;
    let maxY = Number.NEGATIVE_INFINITY;
    for (let i = 0; i < n; i++) {
      const x = field.positions[3 * i]!;
      const y = field.positions[3 * i + 1]!;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    const dx = maxX - minX;
    const dy = maxY - minY;
    if (dx > 1e-12 && dy > 1e-12 && Math.abs(dx / dy - 1) <= 0.08) {
      const cx = 0.5 * (minX + maxX);
      const cy = 0.5 * (minY + maxY);
      const rx = 0.5 * dx;
      const ry = 0.5 * dy;
      let cornerNodes = 0;
      for (let i = 0; i < n; i++) {
        const nx = Math.abs((field.positions[3 * i]! - cx) / rx);
        const ny = Math.abs((field.positions[3 * i + 1]! - cy) / ry);
        if (nx > 0.85 && ny > 0.85) {
          cornerNodes += 1;
        }
      }
      if (cornerNodes === 0) return true;
    }
  }

  return false;
}

/**
 * Computes a centered canvas viewport box preserving physical aspect ratio,
 * or enforcing strict `width === height` (`1:1`) when `forceSquare` is true
 * (e.g. circular nanodisks in `Analyze 2D` and `Mode A vs B`).
 */
export function computeAspectFittedViewport(
  canvasWidth: number,
  canvasHeight: number,
  domainWidth: number,
  domainHeight: number,
  forceSquare = false,
  padding = 10,
): AspectViewportBox {
  const safeW = Math.max(1, canvasWidth);
  const safeH = Math.max(1, canvasHeight);
  const pad = Math.min(padding, Math.floor(Math.min(safeW, safeH) * 0.2));
  const availW = Math.max(1, safeW - pad * 2);
  const availH = Math.max(1, safeH - pad * 2);

  if (forceSquare) {
    const side = Math.max(1, Math.floor(Math.min(availW, availH)));
    return {
      x: Math.floor((safeW - side) * 0.5),
      y: Math.floor((safeH - side) * 0.5),
      width: side,
      height: side,
    };
  }

  const safeDomW = Math.abs(domainWidth) > 1e-12 ? Math.abs(domainWidth) : 1;
  const safeDomH = Math.abs(domainHeight) > 1e-12 ? Math.abs(domainHeight) : 1;
  const targetAspect = safeDomW / safeDomH;
  const availAspect = availW / availH;

  let width: number;
  let height: number;
  if (availAspect >= targetAspect) {
    height = Math.floor(availH);
    width = Math.max(1, Math.floor(height * targetAspect));
  } else {
    width = Math.floor(availW);
    height = Math.max(1, Math.floor(width / targetAspect));
  }

  return {
    x: Math.floor((safeW - width) * 0.5),
    y: Math.floor((safeH - height) * 0.5),
    width,
    height,
  };
}

/**
 * Maps a pointer drag rectangle in canvas pixels to an end-exclusive grid ROI box
 * `[x0, x1, y0, y1]` matching Rust `TrajectoryPipelineSpec.roi_box`.
 */
export function mapCanvasDragToRoiBox(
  startPx: readonly [number, number],
  endPx: readonly [number, number],
  viewport: AspectViewportBox,
  nx: number,
  ny: number,
  minDragPixels = 4,
): [number, number, number, number] | null {
  if (nx < 1 || ny < 1 || viewport.width <= 0 || viewport.height <= 0) return null;
  const dxPx = Math.abs(endPx[0] - startPx[0]);
  const dyPx = Math.abs(endPx[1] - startPx[1]);
  if (dxPx < minDragPixels || dyPx < minDragPixels) return null;

  const clamp01 = (v: number) => Math.max(0, Math.min(1, v));
  const uA = clamp01((startPx[0] - viewport.x) / viewport.width);
  const uB = clamp01((endPx[0] - viewport.x) / viewport.width);
  // Canvas Y increases downward, while slice `v` (y-index) increases upward
  const vA = clamp01(1 - (startPx[1] - viewport.y) / viewport.height);
  const vB = clamp01(1 - (endPx[1] - viewport.y) / viewport.height);

  const uMin = Math.min(uA, uB);
  const uMax = Math.max(uA, uB);
  const vMin = Math.min(vA, vB);
  const vMax = Math.max(vA, vB);

  let x0 = Math.floor(uMin * nx);
  let x1 = Math.ceil(uMax * nx);
  let y0 = Math.floor(vMin * ny);
  let y1 = Math.ceil(vMax * ny);

  x0 = Math.max(0, Math.min(nx - 1, x0));
  x1 = Math.max(x0 + 1, Math.min(nx, x1));
  y0 = Math.max(0, Math.min(ny - 1, y0));
  y1 = Math.max(y0 + 1, Math.min(ny, y1));

  return [x0, x1, y0, y1];
}

/**
 * Samples any scientific scalar palette (all `SCALAR_COLOR_PALETTE_ITEMS` plus cyclic `twilight`)
 * in display sRGB `[0..255]`, applying amplitude masking for cyclic `twilight` phase so nodal
 * zones fade cleanly to backdrop.
 */
export function sampleModeColorRgb(
  t: number,
  colormap: string,
  amplitudeMask = 1,
  backdropRgb: readonly [number, number, number] = DEFAULT_SPATIAL_THEME_COLORS.backdropRgb,
): [number, number, number] {
  const clamped = Number.isFinite(t) ? Math.max(0, Math.min(1, t)) : 0.5;
  const [sr, sg, sb] = scalarColorSrgb(clamped, colormap);
  let r = sr * 255;
  let g = sg * 255;
  let b = sb * 255;

  if (colormap.trim().toLowerCase() === "twilight") {
    const mask = Number.isFinite(amplitudeMask) ? Math.max(0, Math.min(1, amplitudeMask)) : 1;
    r = backdropRgb[0] + mask * (r - backdropRgb[0]);
    g = backdropRgb[1] + mask * (g - backdropRgb[1]);
    b = backdropRgb[2] + mask * (b - backdropRgb[2]);
  }

  return [
    Math.max(0, Math.min(255, Math.round(r))),
    Math.max(0, Math.min(255, Math.round(g))),
    Math.max(0, Math.min(255, Math.round(b))),
  ];
}

function normalizeModeScalar(
  value: number,
  repr: ModeScalarRepresentation,
  min: number,
  max: number,
  explicitRange?: readonly [number, number] | null,
  rangeMode?: "auto" | "symmetric" | "manual",
): number {
  if (repr === "phase") {
    return (value + Math.PI) / (2 * Math.PI);
  }
  if (repr === "chirality") {
    return 0.5 + 0.5 * Math.max(-1, Math.min(1, value));
  }
  if (explicitRange && explicitRange[1] > explicitRange[0]) {
    return (value - explicitRange[0]) / (explicitRange[1] - explicitRange[0]);
  }
  if (rangeMode === "symmetric" || (rangeMode == null && repr === "phasor")) {
    const maxAbs = Math.max(Math.abs(min), Math.abs(max), 1e-12);
    return 0.5 + 0.5 * (value / maxAbs);
  }
  const span = max - min;
  if (span <= 1e-15) return max > 0 ? 1 : 0;
  return (value - min) / span;
}

/**
 * Pure Canvas2D renderer for `Analyze 2D`:
 *   - 4 scalar representations (`amplitude`, amplitude-masked `phase`, `phasor`, `chirality`)
 *   - Shared viewport palettes (`SCALAR_COLOR_PALETTE_ITEMS`) + mumax3 HSL direction coloring
 *   - Marching Squares nodal lines (`extractModeNodalLines`)
 *   - Configurable vector arrows (budget, scale, opacity, thickness, length & color modes)
 *   - Docked chord cut guide & active `roiBox` overlay
 *   - Flat rendering with zero WebGL contexts
 */
export function renderSpatialMode2DToCanvas(
  ctx: Canvas2DRenderSurfaceLike,
  slice: ComplexModeSlice2D,
  options: Spatial2DRenderOptions,
): Spatial2DRenderSummary {
  const theme = options.theme ?? DEFAULT_SPATIAL_THEME_COLORS;
  const m0Dir = options.m0Dir ?? [0, 0, 1];
  const scalarField = computeModeScalarField(
    slice.vector,
    options.representation,
    options.phaseRad,
    m0Dir,
    {
      component: options.component ?? "transverse_1",
      phasorConvention: options.phasorConvention ?? "exp_minus_i_omega_t",
    },
  );

  const du = Math.max(1e-9, slice.uMax - slice.uMin);
  const dv = Math.max(1e-9, slice.vMax - slice.vMin);
  const viewport = computeAspectFittedViewport(
    options.width,
    options.height,
    du,
    dv,
    options.forceSquare === true,
  );

  ctx.clearRect(0, 0, options.width, options.height);
  ctx.fillStyle = theme.backdropCss;
  ctx.fillRect(0, 0, options.width, options.height);

  const cellW = viewport.width / Math.max(1, slice.nu);
  const cellH = viewport.height / Math.max(1, slice.nv);
  const showColor = options.showColor !== false;
  const rasterOpacity = Math.max(0, Math.min(1, options.rasterOpacity ?? 1));
  const useDirectionColor = isDirectionColormap(options.colormap);
  const activeColormap =
    options.colormap && !useDirectionColor
      ? options.colormap
      : scalarField.recommendedColormap;
  const { cosP, sinP } = resolvePhasorTrig(
    options.phaseRad,
    options.phasorConvention ?? "exp_minus_i_omega_t",
  );
  let drawnCells = 0;

  if (showColor && rasterOpacity > 0.001) {
    const alphaArg = rasterOpacity < 0.999 ? rasterOpacity : undefined;
    for (let iv = 0; iv < slice.nv; iv++) {
      // Flip v so mathematical +v points upward on screen
      const py = viewport.y + (slice.nv - 1 - iv) * cellH;
      for (let iu = 0; iu < slice.nu; iu++) {
        const idx = iv * slice.nu + iu;
        if (slice.occupancyMask[idx] === 0) continue;

        let r: number;
        let g: number;
        let b: number;
        if (useDirectionColor) {
          const rx = (slice.vector.reX[idx] ?? 0) * cosP - (slice.vector.imX[idx] ?? 0) * sinP;
          const ry = (slice.vector.reY[idx] ?? 0) * cosP - (slice.vector.imY[idx] ?? 0) * sinP;
          const rz = (slice.vector.reZ[idx] ?? 0) * cosP - (slice.vector.imZ[idx] ?? 0) * sinP;
          const [dr, dg, db] = directionHslSrgb(rx, ry, rz);
          r = dr * 255;
          g = dg * 255;
          b = db * 255;
        } else {
          const val = scalarField.values[idx] ?? 0;
          const t = normalizeModeScalar(
            val,
            options.representation,
            scalarField.min,
            scalarField.max,
            options.explicitRange,
            options.rangeMode,
          );
          const mask = scalarField.amplitudeMask[idx] ?? 1;
          [r, g, b] = sampleModeColorRgb(t, activeColormap, mask, theme.backdropRgb);
        }
        ctx.fillStyle = formatCssRgb(r, g, b, alphaArg);
        const px = viewport.x + iu * cellW;
        ctx.fillRect(px, py, cellW + 0.6, cellH + 0.6);
        drawnCells += 1;
      }
    }
  }

  let nodalSegmentCount = 0;
  if (options.showNodes) {
    const segments = extractModeNodalLines(slice, options.phaseRad, m0Dir, {
      component: options.component,
      phasorConvention: options.phasorConvention,
    });
    nodalSegmentCount = segments.length;
    if (segments.length > 0) {
      ctx.strokeStyle = theme.nodalStrokeCss;
      ctx.lineWidth = 1.25;
      ctx.beginPath();
      for (let i = 0; i < segments.length; i++) {
        const seg = segments[i]!;
        const x1 = viewport.x + ((seg.a[0] - slice.uMin) / du) * viewport.width;
        const y1 = viewport.y + (1 - (seg.a[1] - slice.vMin) / dv) * viewport.height;
        const x2 = viewport.x + ((seg.b[0] - slice.uMin) / du) * viewport.width;
        const y2 = viewport.y + (1 - (seg.b[1] - slice.vMin) / dv) * viewport.height;
        ctx.moveTo(x1, y1);
        ctx.lineTo(x2, y2);
      }
      ctx.stroke();
    }
  }

  if (options.showArrows && scalarField.maxAmplitude > 1e-30) {
    const targetPerAxis =
      options.vectorBudget != null
        ? Math.max(4, Math.min(36, Math.round(Math.sqrt(Math.max(16, options.vectorBudget)))))
        : 14;
    const strideU = Math.max(1, Math.ceil(slice.nu / targetPerAxis));
    const strideV = Math.max(1, Math.ceil(slice.nv / targetPerAxis));
    const vecScale = Math.max(0.2, Math.min(3, options.vectorScale ?? 1));
    const vecOpacity = Math.max(0.05, Math.min(1, options.vectorOpacity ?? 0.85));
    const vecThickness = Math.max(0.4, Math.min(4, options.vectorThickness ?? 1.1));
    const lengthMode = options.vectorLengthMode ?? "magnitude";
    const colorMode = options.vectorColorMode ?? "monochrome";
    const arrowBaseLen = Math.min(cellW * strideU, cellH * strideV) * 0.44 * vecScale;
    const invMax = 1 / scalarField.maxAmplitude;

    const monoChannels = options.vectorMonochromeColor
      ? parseCssColorChannels(options.vectorMonochromeColor)
      : null;
    const monoStroke = monoChannels
      ? formatCssRgb(monoChannels[0], monoChannels[1], monoChannels[2], vecOpacity)
      : theme.arrowStrokeCss;

    ctx.lineWidth = vecThickness;
    if (colorMode === "monochrome") {
      ctx.strokeStyle = monoStroke;
      ctx.beginPath();
    }

    const magPalette =
      activeColormap === "twilight" || isDirectionColormap(activeColormap)
        ? "viridis"
        : activeColormap;

    for (let iv = Math.floor(strideV / 2); iv < slice.nv; iv += strideV) {
      const cy = viewport.y + (slice.nv - 0.5 - iv) * cellH;
      for (let iu = Math.floor(strideU / 2); iu < slice.nu; iu += strideU) {
        const idx = iv * slice.nu + iu;
        if (slice.occupancyMask[idx] === 0) continue;
        const rx = (slice.vector.reX[idx] ?? 0) * cosP - (slice.vector.imX[idx] ?? 0) * sinP;
        const ry = (slice.vector.reY[idx] ?? 0) * cosP - (slice.vector.imY[idx] ?? 0) * sinP;
        const rz = (slice.vector.reZ[idx] ?? 0) * cosP - (slice.vector.imZ[idx] ?? 0) * sinP;
        // Project instantaneous vector onto the active slice plane's (u, v) axes
        const compU = slice.plane === "yz" ? ry : rx;
        const compV = slice.plane === "xy" ? ry : rz;
        const mag = Math.hypot(compU, compV);
        if (mag * invMax < 0.05) continue;

        const normLen = lengthMode === "uniform" ? 1 : Math.min(1, mag * invMax);
        const ux = compU / mag;
        const uy = -compV / mag;
        const dx = ux * arrowBaseLen * normLen;
        const dy = uy * arrowBaseLen * normLen;
        const cx = viewport.x + (iu + 0.5) * cellW;
        const tipX = cx + dx * 0.5;
        const tipY = cy + dy * 0.5;
        const tailX = cx - dx * 0.5;
        const tailY = cy - dy * 0.5;

        if (colorMode !== "monochrome") {
          if (colorMode === "orientation") {
            const [ar, ag, ab] = directionHslSrgb(rx, ry, rz);
            ctx.strokeStyle = formatCssRgb(ar * 255, ag * 255, ab * 255, vecOpacity);
          } else {
            const [ar, ag, ab] = sampleModeColorRgb(
              Math.min(1, Math.hypot(rx, ry, rz) * invMax),
              magPalette,
            );
            ctx.strokeStyle = formatCssRgb(ar, ag, ab, vecOpacity);
          }
          ctx.beginPath();
        }

        ctx.moveTo(tailX, tailY);
        ctx.lineTo(tipX, tipY);
        const headLen = Math.min(5, arrowBaseLen * normLen * 0.34);
        if (headLen >= 1.4) {
          const px = -uy;
          const py = ux;
          ctx.moveTo(tipX, tipY);
          ctx.lineTo(tipX - ux * headLen + px * headLen * 0.55, tipY - uy * headLen + py * headLen * 0.55);
          ctx.moveTo(tipX, tipY);
          ctx.lineTo(tipX - ux * headLen - px * headLen * 0.55, tipY - uy * headLen - py * headLen * 0.55);
        }

        if (colorMode !== "monochrome") {
          ctx.stroke();
        }
      }
    }
    if (colorMode === "monochrome") {
      ctx.stroke();
    }
  }

  // Chord cut guide line
  if (options.chordAxis && options.chordFraction != null) {
    const frac = Math.max(0, Math.min(1, options.chordFraction));
    ctx.save?.();
    ctx.setLineDash?.([4, 3]);
    ctx.strokeStyle = theme.chordAxisStrokeCss;
    ctx.lineWidth = 1;
    ctx.beginPath();
    if (options.chordAxis === "u") {
      const y = viewport.y + (1 - frac) * viewport.height;
      ctx.moveTo(viewport.x, y);
      ctx.lineTo(viewport.x + viewport.width, y);
    } else {
      const x = viewport.x + frac * viewport.width;
      ctx.moveTo(x, viewport.y);
      ctx.lineTo(x, viewport.y + viewport.height);
    }
    ctx.stroke();
    ctx.restore?.();
  }

  // Active ROI box overlay
  if (options.roiBox) {
    const [x0, x1, y0, y1] = options.roiBox;
    const rx = viewport.x + (x0 / Math.max(1, slice.nu)) * viewport.width;
    const rw = ((x1 - x0) / Math.max(1, slice.nu)) * viewport.width;
    const ry = viewport.y + (1 - y1 / Math.max(1, slice.nv)) * viewport.height;
    const rh = ((y1 - y0) / Math.max(1, slice.nv)) * viewport.height;
    ctx.save?.();
    ctx.fillStyle = theme.roiFillCss;
    ctx.fillRect(rx, ry, rw, rh);
    ctx.setLineDash?.([5, 3]);
    ctx.strokeStyle = theme.roiStrokeCss;
    ctx.lineWidth = 1.5;
    ctx.strokeRect(rx, ry, rw, rh);
    ctx.restore?.();
  }

  return {
    viewport,
    scalarField,
    nodalSegmentCount,
    drawnCells,
  };
}

/**
 * Computes pointwise difference between two 2D complex mode slices matched strictly in
 * physical world coordinates `(u, v)` over the INTERSECTION of their physical bounds and
 * occupancy masks. Disjoint domains or mismatched slice planes report `compatible: false`
 * with `rmsDiff = NaN` rather than silently aligning unrelated index grids.
 */
export function computeModeSliceDifference(
  sliceA: ComplexModeSlice2D,
  sliceB: ComplexModeSlice2D,
  repr: ModeScalarRepresentation,
  phaseRad = 0,
  m0Dir: readonly [number, number, number] = [0, 0, 1],
  options: {
    readonly component?: ModeComponentSelector;
    readonly phasorConvention?: PhasorConvention;
    readonly m0DirB?: readonly [number, number, number];
    readonly phasorConventionB?: PhasorConvention;
    /**
     * When true (complex eigenmode comparisons), aligns Mode B's arbitrary global U(1)
     * eigenvector phase to Mode A by maximizing Re<A, e^{i theta} B> over overlapping cells.
     * Keep false for static real magnetization states (e.g. hysteresis) where -m is physical.
     */
    readonly alignGlobalPhase?: boolean;
  } = {},
): ModeSliceDifferenceResult {
  const nu = sliceA.nu;
  const nv = sliceA.nv;
  const total = nu * nv;
  const values = new Float64Array(total);
  const occupancyMask = new Uint8Array(total);

  if (sliceA.plane !== sliceB.plane) {
    return {
      values,
      occupancyMask,
      nu,
      nv,
      maxAbsDiff: Number.NaN,
      rmsDiff: Number.NaN,
      compatible: false,
      overlapCellCount: 0,
      incompatibilityReason: `Slice plane mismatch (${sliceA.plane.toUpperCase()} vs ${sliceB.plane.toUpperCase()}).`,
    };
  }

  const coordTol = Math.max(
    1e-10,
    1e-5 * Math.max(Math.abs(sliceA.sliceCoordinate), Math.abs(sliceB.sliceCoordinate)),
  );
  if (
    Number.isFinite(sliceA.sliceCoordinate) &&
    Number.isFinite(sliceB.sliceCoordinate) &&
    Math.abs(sliceA.sliceCoordinate - sliceB.sliceCoordinate) > coordTol
  ) {
    const axisName = sliceA.plane === "xy" ? "z" : sliceA.plane === "xz" ? "y" : "x";
    return {
      values,
      occupancyMask,
      nu,
      nv,
      maxAbsDiff: Number.NaN,
      rmsDiff: Number.NaN,
      compatible: false,
      overlapCellCount: 0,
      incompatibilityReason: `Slice ${axisName}-coordinate mismatch (${(sliceA.sliceCoordinate * 1e9).toFixed(2)} nm vs ${(sliceB.sliceCoordinate * 1e9).toFixed(2)} nm).`,
    };
  }

  const uOverlapLo = Math.max(sliceA.uMin, sliceB.uMin);
  const uOverlapHi = Math.min(sliceA.uMax, sliceB.uMax);
  const vOverlapLo = Math.max(sliceA.vMin, sliceB.vMin);
  const vOverlapHi = Math.min(sliceA.vMax, sliceB.vMax);
  const epsBounds = 1e-15;

  if (uOverlapHi < uOverlapLo - epsBounds || vOverlapHi < vOverlapLo - epsBounds) {
    return {
      values,
      occupancyMask,
      nu,
      nv,
      maxAbsDiff: Number.NaN,
      rmsDiff: Number.NaN,
      compatible: false,
      overlapCellCount: 0,
      incompatibilityReason: "Disjoint physical coordinate bounds — slices do not overlap.",
    };
  }

  const duA = sliceA.uMax - sliceA.uMin;
  const dvA = sliceA.vMax - sliceA.vMin;
  const duB = sliceB.uMax - sliceB.uMin;
  const dvB = sliceB.vMax - sliceB.vMin;

  // Optional U(1) global phase-gauge alignment for complex eigenmodes: find theta* = arg(<A, B>)
  // over overlapping occupied cells and rotate B -> e^{+i theta*} B before evaluating scalars.
  let effectiveVectorB = sliceB.vector;
  let appliedGlobalPhaseGaugeRad: number | null = null;
  if (options.alignGlobalPhase === true) {
    let innerRe = 0;
    let innerIm = 0;
    const vA = sliceA.vector;
    const vB = sliceB.vector;
    for (let iv = 0; iv < nv; iv++) {
      const vCoord =
        nv > 1 ? sliceA.vMin + (iv / (nv - 1)) * dvA : 0.5 * (sliceA.vMin + sliceA.vMax);
      if (vCoord < sliceB.vMin - epsBounds || vCoord > sliceB.vMax + epsBounds) continue;
      const vNormB = dvB > 1e-15 ? (vCoord - sliceB.vMin) / dvB : 0.5;
      const ivB = Math.max(0, Math.min(sliceB.nv - 1, Math.round(vNormB * Math.max(0, sliceB.nv - 1))));
      for (let iu = 0; iu < nu; iu++) {
        const uCoord =
          nu > 1 ? sliceA.uMin + (iu / (nu - 1)) * duA : 0.5 * (sliceA.uMin + sliceA.uMax);
        if (uCoord < sliceB.uMin - epsBounds || uCoord > sliceB.uMax + epsBounds) continue;
        const uNormB = duB > 1e-15 ? (uCoord - sliceB.uMin) / duB : 0.5;
        const iuB = Math.max(0, Math.min(sliceB.nu - 1, Math.round(uNormB * Math.max(0, sliceB.nu - 1))));
        const idxA = iv * nu + iu;
        const idxB = ivB * sliceB.nu + iuB;
        if (sliceA.occupancyMask[idxA] === 0 || sliceB.occupancyMask[idxB] === 0) continue;
        const aRx = vA.reX[idxA] ?? 0;
        const aIx = vA.imX[idxA] ?? 0;
        const aRy = vA.reY[idxA] ?? 0;
        const aIy = vA.imY[idxA] ?? 0;
        const aRz = vA.reZ[idxA] ?? 0;
        const aIz = vA.imZ[idxA] ?? 0;
        const bRx = vB.reX[idxB] ?? 0;
        const bIx = vB.imX[idxB] ?? 0;
        const bRy = vB.reY[idxB] ?? 0;
        const bIy = vB.imY[idxB] ?? 0;
        const bRz = vB.reZ[idxB] ?? 0;
        const bIz = vB.imZ[idxB] ?? 0;
        // C = sum A_c * conj(B_c)
        innerRe += aRx * bRx + aIx * bIx + aRy * bRy + aIy * bIy + aRz * bRz + aIz * bIz;
        innerIm += aIx * bRx - aRx * bIx + aIy * bRy - aRy * bIy + aIz * bRz - aRz * bIz;
      }
    }
    const normC = Math.hypot(innerRe, innerIm);
    if (normC > 1e-15) {
      const theta = Math.atan2(innerIm, innerRe);
      appliedGlobalPhaseGaugeRad = theta;
      effectiveVectorB = rotateModeVectorPhase(vB, theta);
    }
  }

  const fA = computeModeScalarField(sliceA.vector, repr, phaseRad, m0Dir, {
    component: options.component ?? "transverse_1",
    phasorConvention: options.phasorConvention ?? "exp_minus_i_omega_t",
  });
  const fB = computeModeScalarField(
    effectiveVectorB,
    repr,
    phaseRad,
    options.m0DirB ?? m0Dir,
    {
      component: options.component ?? "transverse_1",
      phasorConvention:
        options.phasorConventionB ?? options.phasorConvention ?? "exp_minus_i_omega_t",
    },
  );

  let maxAbsDiff = 0;
  let sumSq = 0;
  let validCount = 0;

  for (let iv = 0; iv < nv; iv++) {
    const vCoord =
      nv > 1 ? sliceA.vMin + (iv / (nv - 1)) * dvA : 0.5 * (sliceA.vMin + sliceA.vMax);
    if (vCoord < sliceB.vMin - epsBounds || vCoord > sliceB.vMax + epsBounds) continue;
    const vNormB = dvB > 1e-15 ? (vCoord - sliceB.vMin) / dvB : 0.5;
    const ivB = Math.max(0, Math.min(sliceB.nv - 1, Math.round(vNormB * Math.max(0, sliceB.nv - 1))));

    for (let iu = 0; iu < nu; iu++) {
      const uCoord =
        nu > 1 ? sliceA.uMin + (iu / (nu - 1)) * duA : 0.5 * (sliceA.uMin + sliceA.uMax);
      if (uCoord < sliceB.uMin - epsBounds || uCoord > sliceB.uMax + epsBounds) continue;
      const uNormB = duB > 1e-15 ? (uCoord - sliceB.uMin) / duB : 0.5;
      const iuB = Math.max(0, Math.min(sliceB.nu - 1, Math.round(uNormB * Math.max(0, sliceB.nu - 1))));

      const idxA = iv * nu + iu;
      const idxB = ivB * sliceB.nu + iuB;
      // Strict intersection of occupied cells — never invent difference where one domain is absent
      if (sliceA.occupancyMask[idxA] === 0 || sliceB.occupancyMask[idxB] === 0) continue;

      occupancyMask[idxA] = 1;
      const a = fA.values[idxA] ?? 0;
      const b = fB.values[idxB] ?? 0;
      let d = a - b;
      if (repr === "phase") {
        // Wrap cyclic phase difference into [-pi, pi]
        d = (((d + Math.PI) % (2 * Math.PI)) + 2 * Math.PI) % (2 * Math.PI) - Math.PI;
      }
      values[idxA] = d;
      const ad = Math.abs(d);
      if (ad > maxAbsDiff) maxAbsDiff = ad;
      sumSq += d * d;
      validCount += 1;
    }
  }

  if (validCount === 0) {
    return {
      values,
      occupancyMask,
      nu,
      nv,
      maxAbsDiff: Number.NaN,
      rmsDiff: Number.NaN,
      compatible: false,
      overlapCellCount: 0,
      incompatibilityReason: "No overlapping occupied cells between Mode A and Mode B.",
    };
  }

  return {
    values,
    occupancyMask,
    nu,
    nv,
    maxAbsDiff,
    rmsDiff: Math.sqrt(sumSq / validCount),
    compatible: true,
    overlapCellCount: validCount,
    incompatibilityReason: null,
    appliedGlobalPhaseGaugeRad,
  };
}

/**
 * Computes a shared quantitative color range across two slices so side-by-side Mode A
 * and Mode B maps use identical color mapping in `auto` mode instead of independent scales.
 */
export function computeSharedCompareColorRange(
  sliceA: ComplexModeSlice2D,
  sliceB: ComplexModeSlice2D,
  repr: ModeScalarRepresentation,
  phaseRad: number,
  m0DirA: readonly [number, number, number],
  options: {
    readonly componentA?: ModeComponentSelector;
    readonly componentB?: ModeComponentSelector;
    readonly phasorConventionA?: PhasorConvention;
    readonly phasorConventionB?: PhasorConvention;
    readonly m0DirB?: readonly [number, number, number];
  } = {},
): readonly [number, number] | null {
  if (repr === "phase") return [-Math.PI, Math.PI];
  const fA = computeModeScalarField(sliceA.vector, repr, phaseRad, m0DirA, {
    component: options.componentA ?? "transverse_1",
    phasorConvention: options.phasorConventionA ?? "exp_minus_i_omega_t",
  });
  const fB = computeModeScalarField(
    sliceB.vector,
    repr,
    phaseRad,
    options.m0DirB ?? m0DirA,
    {
      component: options.componentB ?? options.componentA ?? "transverse_1",
      phasorConvention:
        options.phasorConventionB ?? options.phasorConventionA ?? "exp_minus_i_omega_t",
    },
  );
  let lo = Number.POSITIVE_INFINITY;
  let hi = Number.NEGATIVE_INFINITY;
  for (let i = 0; i < fA.values.length; i += 1) {
    if (sliceA.occupancyMask[i] === 0) continue;
    const v = fA.values[i]!;
    if (Number.isFinite(v)) {
      if (v < lo) lo = v;
      if (v > hi) hi = v;
    }
  }
  for (let i = 0; i < fB.values.length; i += 1) {
    if (sliceB.occupancyMask[i] === 0) continue;
    const v = fB.values[i]!;
    if (Number.isFinite(v)) {
      if (v < lo) lo = v;
      if (v > hi) hi = v;
    }
  }
  if (!Number.isFinite(lo) || !Number.isFinite(hi)) return null;
  if (repr === "amplitude") {
    return [0, Math.max(1e-12, hi)];
  }
  const maxAbs = Math.max(1e-12, Math.abs(lo), Math.abs(hi));
  return [-maxAbs, maxAbs];
}

/**
 * Pure Canvas2D renderer for the `Diff (A − B)` pane in `Mode A vs B`.
 */
export function renderModeDifferenceToCanvas(
  ctx: Canvas2DRenderSurfaceLike,
  diff: ModeSliceDifferenceResult,
  options: {
    readonly width: number;
    readonly height: number;
    readonly domainWidth?: number;
    readonly domainHeight?: number;
    readonly forceSquare?: boolean;
    readonly theme?: SpatialCanvasThemeColors;
  },
): AspectViewportBox {
  const theme = options.theme ?? DEFAULT_SPATIAL_THEME_COLORS;
  const viewport = computeAspectFittedViewport(
    options.width,
    options.height,
    options.domainWidth ?? diff.nu,
    options.domainHeight ?? diff.nv,
    options.forceSquare === true,
  );
  ctx.clearRect(0, 0, options.width, options.height);
  ctx.fillStyle = theme.backdropCss;
  ctx.fillRect(0, 0, options.width, options.height);

  const scale = Math.max(diff.maxAbsDiff, 1e-12);
  const cellW = viewport.width / Math.max(1, diff.nu);
  const cellH = viewport.height / Math.max(1, diff.nv);

  for (let iv = 0; iv < diff.nv; iv++) {
    const py = viewport.y + (diff.nv - 1 - iv) * cellH;
    for (let iu = 0; iu < diff.nu; iu++) {
      const idx = iv * diff.nu + iu;
      if (diff.occupancyMask[idx] === 0) continue;
      const t = 0.5 + 0.5 * ((diff.values[idx] ?? 0) / scale);
      const [r, g, b] = sampleModeColorRgb(t, "rdbu", 1, theme.backdropRgb);
      ctx.fillStyle = formatCssRgb(r, g, b);
      ctx.fillRect(viewport.x + iu * cellW, py, cellW + 0.6, cellH + 0.6);
    }
  }
  return viewport;
}

/**
 * Pure Canvas2D renderer for the docked 1D chord cut (`Re[m̃]`, `Im[m̃]`, `|m̃|`).
 */
export function renderModeChordCutToCanvas(
  ctx: Canvas2DRenderSurfaceLike,
  chord: ModeChordCutResult,
  width: number,
  height: number,
  theme: SpatialCanvasThemeColors = DEFAULT_SPATIAL_THEME_COLORS,
): void {
  ctx.clearRect(0, 0, width, height);
  ctx.fillStyle = theme.backdropCss;
  ctx.fillRect(0, 0, width, height);

  const n = chord.coords.length;
  if (n < 2) return;

  let maxAbs = 1e-12;
  for (let i = 0; i < n; i++) {
    const a = Math.abs(chord.amplitude[i] ?? 0);
    const r = Math.abs(chord.re[i] ?? 0);
    const im = Math.abs(chord.im[i] ?? 0);
    if (a > maxAbs) maxAbs = a;
    if (r > maxAbs) maxAbs = r;
    if (im > maxAbs) maxAbs = im;
  }

  const padX = 8;
  const padY = 8;
  const plotW = Math.max(1, width - padX * 2);
  const plotH = Math.max(1, height - padY * 2);
  const midY = padY + plotH * 0.5;
  const halfH = plotH * 0.45;

  // Zero reference line
  ctx.save?.();
  ctx.setLineDash?.([3, 3]);
  ctx.strokeStyle = theme.chordAxisStrokeCss;
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(padX, midY);
  ctx.lineTo(padX + plotW, midY);
  ctx.stroke();
  ctx.restore?.();

  const traceSeries = (
    values: readonly number[],
    strokeCss: string,
    lineWidth: number,
    dash?: number[],
  ) => {
    ctx.save?.();
    if (dash) ctx.setLineDash?.(dash);
    ctx.strokeStyle = strokeCss;
    ctx.lineWidth = lineWidth;
    ctx.beginPath();
    const count = chord.support?.count ?? n;
    let previous: number | null = null;
    for (let i = 0; i < n; i++) {
      const index = chord.support?.indices[i] ?? i;
      const x = padX + (index / (count - 1)) * plotW;
      const y = midY - ((values[i] ?? 0) / maxAbs) * halfH;
      if (previous !== null && index === previous + 1) ctx.lineTo(x, y);
      else ctx.moveTo(x, y);
      previous = index;
    }
    ctx.stroke();
    ctx.restore?.();
  };

  traceSeries(chord.amplitude, theme.chordEnvStrokeCss, 1.1);
  traceSeries(chord.im, theme.chordImStrokeCss, 1.2, [4, 3]);
  traceSeries(chord.re, theme.chordReStrokeCss, 1.6);
}

interface ProjectedTriangle {
  readonly x0: number;
  readonly y0: number;
  readonly x1: number;
  readonly y1: number;
  readonly x2: number;
  readonly y2: number;
  readonly depth: number;
  readonly fillStyle: string;
}

/**
 * Pure Canvas2D Z-sorted (painter's algorithm) 3D renderer for `Analyze 3D`:
 *   - Supports regular FDM/Zarr grids (amplitude-relief surface mesh, capped to `<= 128×128`)
 *   - Supports unstructured FEM `FMMT v2/v3` / `FMVP v5` surface triangles (decimated cleanly when large)
 *   - Supports 4 scalar views (`amplitude | phase (twilight masked) | phasor | chirality`),
 *     interactive orbit camera, clip plane, and subtle Lambertian shading
 *   - Zero WebGL contexts, flat shaded triangles
 */
export function renderSpatialMode3DToCanvas(
  ctx: Canvas2DRenderSurfaceLike,
  field: SpatialModeFieldData,
  options: Spatial3DRenderOptions,
): Spatial3DRenderSummary {
  const theme = options.theme ?? DEFAULT_SPATIAL_THEME_COLORS;
  const m0Dir = options.m0Dir ?? [0, 0, 1];
  const scalarField = computeModeScalarField(
    field.vector,
    options.representation,
    options.phaseRad,
    m0Dir,
    {
      component: options.component ?? "transverse_1",
      phasorConvention: options.phasorConvention ?? "exp_minus_i_omega_t",
    },
  );

  const viewport = computeAspectFittedViewport(
    options.width,
    options.height,
    options.width,
    options.height,
    options.forceSquare === true,
    8,
  );

  ctx.clearRect(0, 0, options.width, options.height);
  ctx.fillStyle = theme.backdropCss;
  ctx.fillRect(0, 0, options.width, options.height);

  const cosAz = Math.cos(options.camera.azimuthRad);
  const sinAz = Math.sin(options.camera.azimuthRad);
  const cosEl = Math.cos(options.camera.elevationRad);
  const sinEl = Math.sin(options.camera.elevationRad);
  const zoom = Math.max(0.35, Math.min(3.5, options.camera.zoom));
  const cx = viewport.x + viewport.width * 0.5;
  const cy = viewport.y + viewport.height * 0.5;
  const scale = Math.min(viewport.width, viewport.height) * 0.38 * zoom;

  const project = (nx: number, ny: number, nz: number): readonly [number, number, number] => {
    const rx = nx * cosAz - ny * sinAz;
    const ry = nx * sinAz + ny * cosAz;
    const pz = ry * cosEl - nz * sinEl;
    const py = ry * sinEl + nz * cosEl;
    const persp = 3.2 / Math.max(1.15, 3.2 - pz * 0.42);
    return [cx + rx * scale * persp, cy - py * scale * persp, pz];
  };

  const clipAxis = options.clipAxis ?? "z";
  const clipFraction = Math.max(0, Math.min(1, options.clipFraction ?? 1));
  const clipEnabled = options.clipEnabled ?? clipFraction < 0.999;
  const clipFlipped = options.clipFlipped === true;
  const clipThreshold = -1 + 2 * clipFraction;
  const reliefScale = options.reliefScale ?? 0.34;
  const useDirectionColor = isDirectionColormap(options.colormap);
  const activeColormap =
    options.colormap && !useDirectionColor
      ? options.colormap
      : scalarField.recommendedColormap;
  const renderMode = options.renderMode ?? "presentation";
  const rasterOpacity = Math.max(0, Math.min(1, options.rasterOpacity ?? 1));
  const alphaArg = rasterOpacity < 0.999 ? rasterOpacity : undefined;
  const { cosP, sinP } = resolvePhasorTrig(
    options.phaseRad,
    options.phasorConvention ?? "exp_minus_i_omega_t",
  );
  const triangles: ProjectedTriangle[] = [];
  let totalSourceTriangles = 0;

  const isClippedCoord = (coord: number): boolean =>
    clipEnabled &&
    (clipFlipped ? coord < clipThreshold - 1e-6 : coord > clipThreshold + 1e-6);

  const shadeColor = (
    val: number,
    mask: number,
    nx: number,
    ny: number,
    nz: number,
    vx = 0,
    vy = 0,
    vz = 0,
  ): string => {
    let r0: number;
    let g0: number;
    let b0: number;
    if (useDirectionColor) {
      const [dr, dg, db] = directionHslSrgb(vx, vy, vz);
      r0 = dr * 255;
      g0 = dg * 255;
      b0 = db * 255;
    } else {
      const t = normalizeModeScalar(
        val,
        options.representation,
        scalarField.min,
        scalarField.max,
        options.explicitRange,
        options.rangeMode,
      );
      [r0, g0, b0] = sampleModeColorRgb(t, activeColormap, mask, theme.backdropRgb);
    }
    const shade =
      renderMode === "scientific"
        ? 1.0
        : (() => {
            const nLen = Math.hypot(nx, ny, nz) || 1;
            // Fixed soft key light from top-front-left
            const ndotl = Math.abs((nx * 0.38 + ny * 0.32 + nz * 0.87) / nLen);
            return 0.64 + 0.36 * ndotl;
          })();
    const r = Math.max(0, Math.min(255, Math.round(r0 * shade)));
    const g = Math.max(0, Math.min(255, Math.round(g0 * shade)));
    const b = Math.max(0, Math.min(255, Math.round(b0 * shade)));
    return formatCssRgb(r, g, b, alphaArg);
  };

  if (field.kind === "fdm-grid") {
    const maxDim = Math.max(8, Math.min(128, options.maxGridDim ?? 48));
    const stepX = Math.max(1, Math.ceil(field.nx / maxDim));
    const stepY = Math.max(1, Math.ceil(field.ny / maxDim));
    const iz =
      clipEnabled && clipAxis === "z" && field.nz > 1
        ? Math.min(field.nz - 1, Math.max(0, Math.floor((field.nz - 1) * clipFraction)))
        : Math.floor((field.nz - 1) * 0.5);
    const invMaxAmp = scalarField.maxAmplitude > 1e-30 ? 1 / scalarField.maxAmplitude : 0;

    const gridIdx = (ix: number, iy: number) => (iz * field.ny + iy) * field.nx + ix;

    const samplePoint = (ix: number, iy: number): {
      px: number;
      py: number;
      pz: number;
      val: number;
      mask: number;
      vx: number;
      vy: number;
      vz: number;
      clipped: boolean;
    } => {
      const idx = gridIdx(ix, iy);
      const u = field.nx > 1 ? (ix / (field.nx - 1)) * 2 - 1 : 0;
      const v = field.ny > 1 ? (iy / (field.ny - 1)) * 2 - 1 : 0;
      const val = scalarField.values[idx] ?? 0;
      const mask = scalarField.amplitudeMask[idx] ?? 0;
      const vx = (field.vector.reX[idx] ?? 0) * cosP - (field.vector.imX[idx] ?? 0) * sinP;
      const vy = (field.vector.reY[idx] ?? 0) * cosP - (field.vector.imY[idx] ?? 0) * sinP;
      const vz = (field.vector.reZ[idx] ?? 0) * cosP - (field.vector.imZ[idx] ?? 0) * sinP;
      const ampNorm =
        options.representation === "amplitude"
          ? Math.max(0, Math.min(1, val * invMaxAmp))
          : mask;
      const z = (ampNorm - 0.35) * reliefScale;
      const clipped =
        (clipAxis === "x" && isClippedCoord(u)) ||
        (clipAxis === "y" && isClippedCoord(v)) ||
        (clipAxis === "z" && field.nz === 1 && isClippedCoord(ampNorm * 2 - 1));
      return { px: u, py: v, pz: z, val, mask, vx, vy, vz, clipped };
    };

    for (let iy = 0; iy < field.ny - 1; iy += stepY) {
      const iyNext = Math.min(field.ny - 1, iy + stepY);
      for (let ix = 0; ix < field.nx - 1; ix += stepX) {
        const ixNext = Math.min(field.nx - 1, ix + stepX);
        totalSourceTriangles += 2;
        const p00 = samplePoint(ix, iy);
        const p10 = samplePoint(ixNext, iy);
        const p11 = samplePoint(ixNext, iyNext);
        const p01 = samplePoint(ix, iyNext);
        if (p00.clipped && p10.clipped && p11.clipped && p01.clipped) continue;

        const q00 = project(p00.px, p00.py, p00.pz);
        const q10 = project(p10.px, p10.py, p10.pz);
        const q11 = project(p11.px, p11.py, p11.pz);
        const q01 = project(p01.px, p01.py, p01.pz);

        const pushTri = (
          a: typeof p00,
          b: typeof p00,
          c: typeof p00,
          pa: readonly [number, number, number],
          pb: readonly [number, number, number],
          pc: readonly [number, number, number],
        ) => {
          const ux = b.px - a.px;
          const uy = b.py - a.py;
          const uz = b.pz - a.pz;
          const vx = c.px - a.px;
          const vy = c.py - a.py;
          const vz = c.pz - a.pz;
          const nx = uy * vz - uz * vy;
          const ny = uz * vx - ux * vz;
          const nz = ux * vy - uy * vx;
          const avgVal = (a.val + b.val + c.val) / 3;
          const avgMask = (a.mask + b.mask + c.mask) / 3;
          triangles.push({
            x0: pa[0],
            y0: pa[1],
            x1: pb[0],
            y1: pb[1],
            x2: pc[0],
            y2: pc[1],
            depth: (pa[2] + pb[2] + pc[2]) / 3,
            fillStyle: shadeColor(
              avgVal,
              avgMask,
              nx,
              ny,
              nz,
              (a.vx + b.vx + c.vx) / 3,
              (a.vy + b.vy + c.vy) / 3,
              (a.vz + b.vz + c.vz) / 3,
            ),
          });
        };

        pushTri(p00, p10, p11, q00, q10, q11);
        pushTri(p00, p11, p01, q00, q11, q01);
      }
    }
  } else {
    // Unstructured FEM FMMT v2/v3 / FMVP v5 surface triangle projector
    const nNodes = Math.floor(field.positions.length / 3);
    const triCount = Math.floor(field.triangles.length / 3);
    totalSourceTriangles = triCount;

    if (nNodes > 0 && triCount > 0) {
      let minX = Number.POSITIVE_INFINITY;
      let maxX = Number.NEGATIVE_INFINITY;
      let minY = Number.POSITIVE_INFINITY;
      let maxY = Number.NEGATIVE_INFINITY;
      let minZ = Number.POSITIVE_INFINITY;
      let maxZ = Number.NEGATIVE_INFINITY;

      for (let i = 0; i < nNodes; i++) {
        const x = field.positions[3 * i]!;
        const y = field.positions[3 * i + 1]!;
        const z = field.positions[3 * i + 2]!;
        if (x < minX) minX = x;
        if (x > maxX) maxX = x;
        if (y < minY) minY = y;
        if (y > maxY) maxY = y;
        if (z < minZ) minZ = z;
        if (z > maxZ) maxZ = z;
      }

      const cxW = 0.5 * (minX + maxX);
      const cyW = 0.5 * (minY + maxY);
      const czW = 0.5 * (minZ + maxZ);
      const halfSpan = Math.max(
        1e-12,
        0.5 * Math.max(maxX - minX, maxY - minY, maxZ - minZ),
      );

      const maxTris = Math.max(100, options.maxFemTriangles ?? 5000);
      const stride = Math.max(1, Math.ceil(triCount / maxTris));

      for (let t = 0; t < triCount; t += stride) {
        const i0 = field.triangles[3 * t]!;
        const i1 = field.triangles[3 * t + 1]!;
        const i2 = field.triangles[3 * t + 2]!;
        if (i0 >= nNodes || i1 >= nNodes || i2 >= nNodes) continue;

        const ax = (field.positions[3 * i0]! - cxW) / halfSpan;
        const ay = (field.positions[3 * i0 + 1]! - cyW) / halfSpan;
        const az = (field.positions[3 * i0 + 2]! - czW) / halfSpan;
        const bx = (field.positions[3 * i1]! - cxW) / halfSpan;
        const by = (field.positions[3 * i1 + 1]! - cyW) / halfSpan;
        const bz = (field.positions[3 * i1 + 2]! - czW) / halfSpan;
        const cx3 = (field.positions[3 * i2]! - cxW) / halfSpan;
        const cy3 = (field.positions[3 * i2 + 1]! - cyW) / halfSpan;
        const cz3 = (field.positions[3 * i2 + 2]! - czW) / halfSpan;

        const centCoord =
          clipAxis === "x"
            ? (ax + bx + cx3) / 3
            : clipAxis === "y"
              ? (ay + by + cy3) / 3
              : (az + bz + cz3) / 3;
        if (isClippedCoord(centCoord)) continue;

        const pa = project(ax, ay, az);
        const pb = project(bx, by, bz);
        const pc = project(cx3, cy3, cz3);

        const ux = bx - ax;
        const uy = by - ay;
        const uz = bz - az;
        const vx = cx3 - ax;
        const vy = cy3 - ay;
        const vz = cz3 - az;
        const nx = uy * vz - uz * vy;
        const ny = uz * vx - ux * vz;
        const nz = ux * vy - uy * vx;

        const v0 = scalarField.values[i0] ?? 0;
        const v1 = scalarField.values[i1] ?? 0;
        const v2 = scalarField.values[i2] ?? 0;
        // A face crossing the branch cut near ±π must not appear in phase.
        const avgVal = options.representation === "phase"
          ? Math.atan2(
              Math.sin(v0) + Math.sin(v1) + Math.sin(v2),
              Math.cos(v0) + Math.cos(v1) + Math.cos(v2),
            )
          : (v0 + v1 + v2) / 3;
        const avgMask =
          ((scalarField.amplitudeMask[i0] ?? 1) +
            (scalarField.amplitudeMask[i1] ?? 1) +
            (scalarField.amplitudeMask[i2] ?? 1)) /
          3;
        const avgVx =
          (((field.vector.reX[i0] ?? 0) + (field.vector.reX[i1] ?? 0) + (field.vector.reX[i2] ?? 0)) *
            cosP -
            ((field.vector.imX[i0] ?? 0) +
              (field.vector.imX[i1] ?? 0) +
              (field.vector.imX[i2] ?? 0)) *
              sinP) /
          3;
        const avgVy =
          (((field.vector.reY[i0] ?? 0) + (field.vector.reY[i1] ?? 0) + (field.vector.reY[i2] ?? 0)) *
            cosP -
            ((field.vector.imY[i0] ?? 0) +
              (field.vector.imY[i1] ?? 0) +
              (field.vector.imY[i2] ?? 0)) *
              sinP) /
          3;
        const avgVz =
          (((field.vector.reZ[i0] ?? 0) + (field.vector.reZ[i1] ?? 0) + (field.vector.reZ[i2] ?? 0)) *
            cosP -
            ((field.vector.imZ[i0] ?? 0) +
              (field.vector.imZ[i1] ?? 0) +
              (field.vector.imZ[i2] ?? 0)) *
              sinP) /
          3;

        triangles.push({
          x0: pa[0],
          y0: pa[1],
          x1: pb[0],
          y1: pb[1],
          x2: pc[0],
          y2: pc[1],
          depth: (pa[2] + pb[2] + pc[2]) / 3,
          fillStyle: shadeColor(avgVal, avgMask, nx, ny, nz, avgVx, avgVy, avgVz),
        });
      }
    }
  }

  // Painter's algorithm: draw farthest depth first, nearest last
  triangles.sort((a, b) => a.depth - b.depth);

  const surfaceStyle =
    options.surfaceStyle ?? (options.showWireframe ? "surface+edges" : "surface");
  const drawFill = surfaceStyle !== "wireframe";
  const drawWireframe =
    surfaceStyle === "wireframe" ||
    surfaceStyle === "surface+edges" ||
    options.showWireframe === true;
  ctx.lineWidth = surfaceStyle === "wireframe" ? 0.85 : 0.6;
  ctx.strokeStyle =
    surfaceStyle === "wireframe" ? theme.nodalStrokeCss : theme.wireframeStrokeCss;

  for (let i = 0; i < triangles.length; i++) {
    const tri = triangles[i]!;
    ctx.beginPath();
    ctx.moveTo(tri.x0, tri.y0);
    ctx.lineTo(tri.x1, tri.y1);
    ctx.lineTo(tri.x2, tri.y2);
    ctx.closePath();
    if (drawFill) {
      ctx.fillStyle = tri.fillStyle;
      ctx.fill();
    }
    if (drawWireframe) {
      if (surfaceStyle === "wireframe") {
        ctx.strokeStyle = tri.fillStyle;
      }
      ctx.stroke();
    }
  }

  return {
    kind: field.kind,
    viewport,
    scalarField,
    drawnTriangles: triangles.length,
    totalSourceTriangles,
  };
}

export function buildSpatialSliceAndChord(
  field: SpatialModeFieldData,
  plane: ActiveResultFieldPlane,
  sliceFraction: number,
  chordAxis: "u" | "v",
  chordFraction: number,
  phaseRad: number,
  resolution = 48,
  options: {
    readonly component?: ModeComponentSelector;
    readonly phasorConvention?: PhasorConvention;
  } = {},
): { readonly slice: ComplexModeSlice2D; readonly chord: ModeChordCutResult } {
  const slice = sliceComplexMode2D(
    toComplexMode3DSource(field),
    plane,
    sliceFraction,
    resolution,
  );
  const chord = extractModeChordCut(
    slice,
    chordAxis,
    chordFraction,
    phaseRad,
    field.m0Dir ?? [0, 0, 1],
    options,
  );
  return { slice, chord };
}
