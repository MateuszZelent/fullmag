import type {
  DomainMetaResource,
  PlanarFieldMetaResource,
  VisualizationStatePatch,
  VisualizationStateResource,
} from "@/kernel/api/apiTypes";

export type PlanarSectionPlane = "xy" | "xz" | "yz";
export type PlanarSectionAxis = "x" | "y" | "z";
type DefaultSlice = NonNullable<VisualizationStateResource["planar"]>["default_slice"];
type DefaultOperator = DefaultSlice["operator"];

const AXIS_INDEX = { x: 0, y: 1, z: 2 } as const;
const PLANE_AXES: Record<PlanarSectionPlane, {
  normal: PlanarSectionAxis;
  u: PlanarSectionAxis;
  v: PlanarSectionAxis;
}> = {
  xy: { normal: "z", u: "x", v: "y" },
  xz: { normal: "y", u: "x", v: "z" },
  yz: { normal: "x", u: "y", v: "z" },
};

/** Raster limits accepted by the planar data-plane query. */
export const PLANAR_MIN_RESOLUTION = 16;
export const PLANAR_MAX_RESOLUTION = 2048;

/**
 * Factor applied to the domain extent for the "average over the full
 * thickness" slab. The default slice centre may sit anywhere inside the
 * domain (FDM snaps it to a cell centre), so twice the extent always covers
 * the whole domain; empty volume does not enter the occupied-measure mean.
 */
const FULL_THICKNESS_SLAB_FACTOR = 2;

/** Matches the caption tolerance for "shown" vs. "requested" coordinates. */
const STOP_SNAP_RELATIVE_WINDOW = 1e-6;

export interface PlanarSectionGeometry {
  plane: PlanarSectionPlane;
  normal: PlanarSectionAxis;
  u: PlanarSectionAxis;
  v: PlanarSectionAxis;
  normalMin: number;
  normalMax: number;
  normalExtent: number;
  /** FDM cell layers along the normal; null for unstructured domains. */
  layerCount: number | null;
  layerSpacing: number | null;
  /** Native FDM cell counts along u and v; null when the source does not publish them. */
  nativeResolution: readonly [number, number] | null;
  /** Native FDM cell spacing (du, dv) in metres; null when unavailable. */
  cellSpacing?: readonly [number, number] | null;
  /**
   * Discrete node-plane coordinates of a swept FEM mesh along the normal
   * (from the sample metadata section); null when the section is continuous.
   */
  stops?: readonly number[] | null;
  /**
   * Navigation step of a continuous FEM section: the median normal extent of
   * the elements cut by the current plane (`eq-planar-navigation-step`). A
   * navigation aid, not a data layer.
   */
  navigationStepM?: number | null;
}

/** Adaptive SI display unit for section coordinates, ticks and crop inputs. */
export interface PlanarAdaptiveLengthUnit {
  scale: number;
  symbol: "nm" | "µm" | "mm" | "m";
}

/** Cross-section display aspect mode (fixes extreme thin-film slivers in XZ/YZ). */
export type PlanarAspectMode = "1:1" | "2x" | "5x" | "8x" | "fill";
export const PLANAR_ASPECT_MODES: readonly PlanarAspectMode[] = ["1:1", "2x", "5x", "8x", "fill"];
/** Ratio beyond which thin-film aspect exaggeration is suggested in the 2D HUD. */
export const THIN_FILM_ASPECT_THRESHOLD = 8;

/** Raster interpolation mode (default: nearest for FDM, smooth for FEM). */
export type PlanarRasterSmoothingMode = "auto" | "nearest" | "smooth";

/** Multi-level iso-contour bounds shared by the 2D HUD and Inspector. */
export const PLANAR_CONTOUR_LEVELS_DEFAULT = 7;
export const PLANAR_CONTOUR_LEVELS_MIN = 3;
export const PLANAR_CONTOUR_LEVELS_MAX = 15;

export function clampContourLevels(value: number): number {
  if (!Number.isFinite(value)) return PLANAR_CONTOUR_LEVELS_DEFAULT;
  return Math.min(PLANAR_CONTOUR_LEVELS_MAX, Math.max(PLANAR_CONTOUR_LEVELS_MIN, Math.round(value)));
}

export function resolveEffectiveRasterSmoothing(
  mode: PlanarRasterSmoothingMode,
  discretization: string | null | undefined,
): "nearest" | "smooth" {
  if (mode === "nearest" || mode === "smooth") return mode;
  return discretization?.trim().toLowerCase() === "fem" ? "smooth" : "nearest";
}

export function shouldSuggestThinFilmAspect(naturalAspect: number): boolean {
  if (!Number.isFinite(naturalAspect) || naturalAspect <= 0) return false;
  return naturalAspect > THIN_FILM_ASPECT_THRESHOLD || 1 / naturalAspect > THIN_FILM_ASPECT_THRESHOLD;
}

export function formatPlanarAspectModeLabel(mode: PlanarAspectMode): string {
  switch (mode) {
    case "1:1": return "1:1";
    case "2x": return "2×";
    case "5x": return "5×";
    case "8x": return "8×";
    case "fill": return "Fill";
  }
}

/**
 * Effective display u:v aspect ratio for a given aspect mode.
 * Exaggeration factors (`2x`, `5x`, `8x`) expand the thinner axis toward 1:1
 * without overshooting past square.
 */
export function resolvePlanarAspectFactor(
  mode: PlanarAspectMode,
  naturalAspect: number,
  containerAspect?: number,
): number {
  const safeNatural = Number.isFinite(naturalAspect) && naturalAspect > 0 ? naturalAspect : 1;
  if (mode === "fill") {
    return containerAspect && Number.isFinite(containerAspect) && containerAspect > 0
      ? containerAspect
      : 1;
  }
  const factor = mode === "2x" ? 2 : mode === "5x" ? 5 : mode === "8x" ? 8 : 1;
  if (factor === 1) return safeNatural;
  return safeNatural >= 1
    ? Math.max(1, safeNatural / factor)
    : Math.min(1, safeNatural * factor);
}

/** Resolve in-plane native FDM grid resolution `[nu, nv]` from `domain.grid`. */
export function resolveFdmNativeResolution(
  domain: DomainMetaResource | null | undefined,
  plane: PlanarSectionPlane,
): readonly [number, number] | null {
  if (!domain) return null;
  const fdm = typeof domain.discretization === "string" &&
    domain.discretization.trim().toLowerCase() === "fdm";
  const shape = fdm ? domain.grid?.shape : null;
  if (!shape || shape.length < 3) return null;
  const axes = PLANE_AXES[plane];
  const nativeU = positiveInteger(shape[AXIS_INDEX[axes.u]]);
  const nativeV = positiveInteger(shape[AXIS_INDEX[axes.v]]);
  return nativeU !== null && nativeV !== null ? [nativeU, nativeV] : null;
}

/** Resolve in-plane FDM cell spacing `[du, dv]` in metres from `domain.grid`. */
export function resolveFdmCellSpacing(
  domain: DomainMetaResource | null | undefined,
  plane: PlanarSectionPlane,
): readonly [number, number] | null {
  if (!domain) return null;
  const fdm = typeof domain.discretization === "string" &&
    domain.discretization.trim().toLowerCase() === "fdm";
  const spacing = fdm ? domain.grid?.spacing : null;
  if (!spacing || spacing.length < 3) return null;
  const axes = PLANE_AXES[plane];
  const du = spacing[AXIS_INDEX[axes.u]];
  const dv = spacing[AXIS_INDEX[axes.v]];
  return typeof du === "number" && Number.isFinite(du) && du > 0 &&
    typeof dv === "number" && Number.isFinite(dv) && dv > 0
    ? [du, dv]
    : null;
}

/** Attach FDM native resolution and cell spacing from `domain` to a section geometry. */
export function withDomainNativeResolution(
  geometry: PlanarSectionGeometry | null,
  domain: DomainMetaResource | null | undefined,
): PlanarSectionGeometry | null {
  if (!geometry || !domain || geometry.layerCount === null) return geometry;
  const nativeResolution = geometry.nativeResolution ?? resolveFdmNativeResolution(domain, geometry.plane);
  const cellSpacing = geometry.cellSpacing ?? resolveFdmCellSpacing(domain, geometry.plane);
  if (nativeResolution === geometry.nativeResolution && cellSpacing === geometry.cellSpacing) {
    return geometry;
  }
  return { ...geometry, cellSpacing, nativeResolution };
}

/** Attach the navigation stops or step published by the backend section. */
export function withSectionStops(
  geometry: PlanarSectionGeometry | null,
  section: {
    layer_stops_m?: number[] | null;
    navigation_step_kind?: string | null;
    navigation_step_m?: number | null;
    plane: string;
  } | null | undefined,
): PlanarSectionGeometry | null {
  if (!geometry || geometry.layerCount !== null || section?.plane !== geometry.plane) return geometry;
  const stops = section.layer_stops_m ?? [];
  if (stops.length >= 2) return { ...geometry, stops };
  const step = section.navigation_step_m;
  return (section.navigation_step_kind === "median_element_height" ||
    section.navigation_step_kind === "fdm_cell") &&
    typeof step === "number" && Number.isFinite(step) && step > 0
    ? { ...geometry, navigationStepM: step }
    : geometry;
}

/**
 * Resolve common section geometry from the current base planar sample.
 * Its section identity is authoritative for Airbox bounds and normal layers;
 * when the FDM `domain` metadata is supplied as the optional 3rd argument,
 * in-plane native resolution (`[nu, nv]`) and cell spacing (`[du, dv]`) are
 * derived from `domain.grid` so 1:1 / 1/2 / 1/4 presets stay live.
 */
export function resolvePlanarSectionGeometryFromMeta(
  section: PlanarFieldMetaResource["section"] | null | undefined,
  plane: PlanarSectionPlane,
  domain?: DomainMetaResource | null,
): PlanarSectionGeometry | null {
  if (!section || section.plane !== plane) return null;
  const axes = PLANE_AXES[plane];
  if (section.normal_axis !== axes.normal) return null;
  const { normal_min_m: normalMin, normal_max_m: normalMax } = section;
  if (
    !Number.isFinite(normalMin) ||
    !Number.isFinite(normalMax) ||
    normalMax <= normalMin
  ) {
    return null;
  }

  const fdmLayers = section.stops_kind === "fdm_cell_layers";
  const publishedLayerCount = fdmLayers
    ? positiveInteger(section.layer_count)
    : null;
  const publishedLayerSpacing = fdmLayers &&
    typeof section.layer_spacing_m === "number" &&
    Number.isFinite(section.layer_spacing_m) &&
    section.layer_spacing_m > 0
    ? section.layer_spacing_m
    : null;
  const hasDiscreteFdmLayers =
    publishedLayerCount !== null && publishedLayerSpacing !== null;
  if (fdmLayers && !hasDiscreteFdmLayers) return null;
  // Derive in-plane native resolution from `domain.grid` only when the section's
  // layer count matches the magnetic domain grid along the normal (so expanded
  // Airbox carriers never inherit the smaller magnetic grid's cell counts).
  const normalGridCount = domain?.grid?.shape
    ? positiveInteger(domain.grid.shape[AXIS_INDEX[axes.normal]])
    : null;
  const matchesMagneticGrid = hasDiscreteFdmLayers &&
    normalGridCount !== null &&
    normalGridCount === publishedLayerCount;
  const nativeResolution = matchesMagneticGrid && domain
    ? resolveFdmNativeResolution(domain, plane)
    : null;
  const cellSpacing = hasDiscreteFdmLayers && domain
    ? resolveFdmCellSpacing(domain, plane)
    : null;
  const geometry: PlanarSectionGeometry = {
    plane,
    ...axes,
    normalMin,
    normalMax,
    normalExtent: normalMax - normalMin,
    layerCount: hasDiscreteFdmLayers ? publishedLayerCount : null,
    layerSpacing: hasDiscreteFdmLayers ? publishedLayerSpacing : null,
    nativeResolution,
    ...(cellSpacing ? { cellSpacing } : {}),
  };
  return withSectionStops(geometry, section);
}

/** Number of discrete layers (FDM cells or FEM node planes), or null if continuous. */
export function sectionLayerCount(geometry: PlanarSectionGeometry | null): number | null {
  if (!geometry) return null;
  return geometry.stops?.length ?? geometry.layerCount;
}

/** Discrete layer index for a position fraction (nearest node plane for FEM). */
export function sectionLayerIndex(geometry: PlanarSectionGeometry, fraction: number): number | null {
  if (geometry.stops?.length) {
    const coordinate = geometry.normalMin + clampFraction(fraction) * geometry.normalExtent;
    let best = 0;
    geometry.stops.forEach((stop, index) => {
      if (Math.abs(stop - coordinate) < Math.abs(geometry.stops![best]! - coordinate)) best = index;
    });
    return best;
  }
  return geometry.layerCount !== null ? layerIndexFromFraction(fraction, geometry.layerCount) : null;
}

/**
 * Requested coordinate relative to the FEM node planes. The backend snaps a
 * request to a plane only within a relative window and otherwise samples the
 * requested coordinate between planes (`fem_node_planes_between`).
 */
export function sectionStopPosition(
  geometry: PlanarSectionGeometry,
  fraction: number,
): { coordinate: number; index: number; onStop: boolean } {
  const coordinate = geometry.normalMin + clampFraction(fraction) * geometry.normalExtent;
  const index = sectionLayerIndex(geometry, fraction) ?? 0;
  const stop = geometry.stops?.[index];
  const onStop = stop !== undefined &&
    Math.abs(stop - coordinate) <= STOP_SNAP_RELATIVE_WINDOW * geometry.normalExtent;
  return { coordinate, index, onStop };
}

/** Position fraction that resolves to exactly layer `index`. */
export function sectionLayerFraction(geometry: PlanarSectionGeometry, index: number): number {
  if (geometry.stops?.length) {
    const clamped = Math.min(Math.max(Math.round(index), 0), geometry.stops.length - 1);
    return clampFraction((geometry.stops[clamped]! - geometry.normalMin) / geometry.normalExtent);
  }
  return geometry.layerCount !== null
    ? fractionFromLayerIndex(index, geometry.layerCount)
    : clampFraction(index);
}

export function planarSectionAxes(plane: PlanarSectionPlane) {
  return PLANE_AXES[plane];
}

function positiveInteger(value: unknown): number | null {
  return typeof value === "number" && Number.isInteger(value) && value > 0
    ? value
    : null;
}

export function resolvePlanarSectionGeometry(
  domain: DomainMetaResource | null | undefined,
  plane: PlanarSectionPlane,
): PlanarSectionGeometry | null {
  if (!domain) return null;
  const { min, max } = domain.bounds;
  if (min.length !== 3 || max.length !== 3) return null;
  const axes = PLANE_AXES[plane];
  const n = AXIS_INDEX[axes.normal];
  const normalMin = min[n];
  const normalMax = max[n];
  if (!Number.isFinite(normalMin) || !Number.isFinite(normalMax) || normalMax <= normalMin) {
    return null;
  }
  const fdm = typeof domain.discretization === "string" &&
    domain.discretization.trim().toLowerCase() === "fdm";
  const grid = fdm ? domain.grid : null;
  const shape = grid?.shape ?? [];
  const spacing = grid?.spacing ?? [];
  const layerCount = grid ? positiveInteger(shape[n]) : null;
  const layerSpacing =
    layerCount !== null && Number.isFinite(spacing[n]) && spacing[n] > 0 ? spacing[n] : null;
  const nativeU = grid ? positiveInteger(shape[AXIS_INDEX[axes.u]]) : null;
  const nativeV = grid ? positiveInteger(shape[AXIS_INDEX[axes.v]]) : null;
  return {
    plane,
    ...axes,
    normalMin,
    normalMax,
    normalExtent: normalMax - normalMin,
    layerCount: layerSpacing === null ? null : layerCount,
    layerSpacing,
    nativeResolution:
      nativeU !== null && nativeV !== null ? [nativeU, nativeV] : null,
  };
}

function clampFraction(fraction: number): number {
  return Number.isFinite(fraction) ? Math.min(1, Math.max(0, fraction)) : 0.5;
}

/** Mirrors the backend FDM snap: `index = ceil(f * N) - 1`, clamped. */
export function layerIndexFromFraction(fraction: number, layerCount: number): number {
  const scaled = clampFraction(fraction) * layerCount;
  const index = scaled <= 0 ? 0 : Math.ceil(scaled) - 1;
  return Math.min(Math.max(index, 0), layerCount - 1);
}

/** Fraction at the centre of a layer; it snaps back to exactly that layer. */
export function fractionFromLayerIndex(index: number, layerCount: number): number {
  const clamped = Math.min(Math.max(Math.round(index), 0), layerCount - 1);
  return (clamped + 0.5) / layerCount;
}

/** Normal coordinate actually sampled by the backend for this fraction. */
export function resolvedSectionCoordinate(
  geometry: PlanarSectionGeometry,
  fraction: number,
): number {
  if (geometry.stops?.length) {
    const position = sectionStopPosition(geometry, fraction);
    return position.onStop ? geometry.stops[position.index]! : position.coordinate;
  }
  if (geometry.layerCount !== null && geometry.layerSpacing !== null) {
    const index = layerIndexFromFraction(fraction, geometry.layerCount);
    return geometry.normalMin + (index + 0.5) * geometry.layerSpacing;
  }
  return geometry.normalMin + clampFraction(fraction) * geometry.normalExtent;
}

export function fullThicknessSlabOperator(
  geometry: PlanarSectionGeometry,
): Extract<DefaultOperator, { kind: "slab_average" }> {
  return {
    kind: "slab_average",
    thickness_m: FULL_THICKNESS_SLAB_FACTOR * geometry.normalExtent,
  };
}

/** True when the slab covers the whole domain along the normal. */
export function isFullThicknessOperator(
  operator: DefaultOperator,
  geometry: PlanarSectionGeometry | null,
): boolean {
  if (operator.kind !== "slab_average" || !geometry) return false;
  return operator.thickness_m >= FULL_THICKNESS_SLAB_FACTOR * geometry.normalExtent * (1 - 1e-9);
}

export type PlanarSectionReduction = "single" | "average";

export function sectionReduction(
  operator: DefaultOperator,
  geometry: PlanarSectionGeometry | null,
): PlanarSectionReduction {
  return isFullThicknessOperator(operator, geometry) ? "average" : "single";
}

function clampResolution(value: number): number {
  return Math.min(PLANAR_MAX_RESOLUTION, Math.max(PLANAR_MIN_RESOLUTION, Math.round(value)));
}

/** Native FDM raster (one pixel per cell) within the accepted query limits. */
export function nativePlanarResolution(
  geometry: PlanarSectionGeometry | null,
): readonly [number, number] | null {
  const native = geometry?.nativeResolution;
  return native ? [clampResolution(native[0]), clampResolution(native[1])] : null;
}

export interface PlanarResolutionPreset {
  label: string;
  width: number;
  height: number;
}

/**
 * FDM raster presets: the native grid and its integer reductions. When the
 * factor divides the cell counts every pixel covers whole cells, so the area
 * average is exact; sizes are clamped to the accepted query limits.
 */
export function planarGridResolutionPresets(
  geometry: PlanarSectionGeometry | null,
): PlanarResolutionPreset[] {
  const native = geometry?.nativeResolution;
  if (!native) return [];
  const presets: PlanarResolutionPreset[] = [];
  for (const factor of [1, 2, 4, 8, 16, 32]) {
    if (factor > 1 && native[0] / factor < PLANAR_MIN_RESOLUTION) break;
    const width = clampResolution(native[0] / factor);
    const height = clampResolution(native[1] / factor);
    if (presets.some((preset) => preset.width === width && preset.height === height)) continue;
    presets.push({
      label: factor === 1 ? `Native grid (${width} × ${height})` : `1/${factor} grid (${width} × ${height})`,
      width,
      height,
    });
  }
  return presets;
}

export function resolveAdaptiveLengthUnit(extentMeters: number): PlanarAdaptiveLengthUnit {
  const abs = Number.isFinite(extentMeters) ? Math.abs(extentMeters) : 0;
  if (abs >= 1) return { scale: 1, symbol: "m" };
  if (abs >= 1e-3) return { scale: 1e3, symbol: "mm" };
  if (abs >= 1e-6) return { scale: 1e6, symbol: "µm" };
  return { scale: 1e9, symbol: "nm" };
}

export function formatSectionLength(meters: number): string {
  if (!Number.isFinite(meters)) return "—";
  const absM = Math.abs(meters);
  if (absM >= 1) {
    return `${meters.toFixed(absM >= 100 ? 0 : absM >= 10 ? 1 : 2)} m`;
  }
  if (absM >= 1e-3) {
    const mm = meters * 1e3;
    const absMm = Math.abs(mm);
    return `${mm.toFixed(absMm >= 100 ? 0 : absMm >= 10 ? 1 : 2)} mm`;
  }
  const nm = meters * 1e9;
  const abs = Math.abs(nm);
  if (abs >= 1000) return `${(nm / 1000).toFixed(abs >= 10000 ? 1 : 2)} µm`;
  if (abs >= 100) return `${nm.toFixed(0)} nm`;
  if (abs >= 10) return `${nm.toFixed(1)} nm`;
  return `${nm.toFixed(2)} nm`;
}

/** Fraction step used for continuous (unstructured) sections: 1 % of the extent. */
const CONTINUOUS_SECTION_STEP = 0.01;

/**
 * Move the default slice by `delta` layers (FDM) or `delta` navigation steps
 * (continuous sections). The result always lands on a layer centre when the
 * section has discrete layers, so it snaps back to exactly that layer.
 */
export function stepSectionFraction(
  fraction: number,
  geometry: PlanarSectionGeometry | null,
  delta: number,
): number {
  const steps = Math.round(delta);
  if (geometry?.stops?.length) {
    const position = sectionStopPosition(geometry, fraction);
    if (position.onStop || steps === 0) {
      return sectionLayerFraction(geometry, position.index + steps);
    }
    // Between node planes: the first step lands on the adjacent plane in the
    // direction of travel, so no plane is skipped.
    const stops = geometry.stops;
    const adjacent = steps > 0
      ? stops.findIndex((stop) => stop > position.coordinate)
      : stops.findLastIndex((stop) => stop < position.coordinate);
    if (adjacent < 0) return clampFraction(fraction);
    return sectionLayerFraction(geometry, adjacent + steps - Math.sign(steps));
  }
  const count = sectionLayerCount(geometry);
  if (geometry && count !== null) {
    const index = sectionLayerIndex(geometry, fraction) ?? 0;
    return sectionLayerFraction(geometry, index + steps);
  }
  const step = geometry?.navigationStepM && geometry.normalExtent > 0
    ? geometry.navigationStepM / geometry.normalExtent
    : CONTINUOUS_SECTION_STEP;
  return clampFraction(clampFraction(fraction) + delta * step);
}

/** Extent of one realized object along the section normal (a named layer). */
export interface ObjectSectionLayer {
  objectId: string;
  name: string;
  min: number;
  max: number;
}

interface RealizedBodyBounds {
  bounds_max: number[];
  bounds_min: number[];
  object_id: string;
  object_name: string;
}

/**
 * Named layers along `axis` from the realized geometry bodies, merged per
 * object and ordered along the normal (note 0970, object layers).
 */
export function objectSectionLayers(
  bodies: readonly RealizedBodyBounds[] | null | undefined,
  axis: PlanarSectionAxis,
): ObjectSectionLayer[] {
  const index = AXIS_INDEX[axis];
  const layers = new Map<string, ObjectSectionLayer>();
  for (const body of bodies ?? []) {
    const min = body.bounds_min[index];
    const max = body.bounds_max[index];
    if (typeof min !== "number" || typeof max !== "number" ||
      !Number.isFinite(min) || !Number.isFinite(max) || max <= min) continue;
    const previous = layers.get(body.object_id);
    layers.set(body.object_id, previous
      ? { ...previous, max: Math.max(previous.max, max), min: Math.min(previous.min, min) }
      : { max, min, name: body.object_name || body.object_id, objectId: body.object_id });
  }
  return [...layers.values()].sort((left, right) => left.min - right.min || left.max - right.max);
}

/** Default slice of a named layer: a slab of the object's thickness centred on it. */
export function objectLayerSlice(
  geometry: PlanarSectionGeometry,
  layer: ObjectSectionLayer,
): { operator: Extract<DefaultOperator, { kind: "slab_average" }>; position_fraction: number } {
  return {
    operator: { kind: "slab_average", thickness_m: layer.max - layer.min },
    position_fraction: clampFraction(((layer.min + layer.max) / 2 - geometry.normalMin) / geometry.normalExtent),
  };
}

/** The named layer the current default slice selects, if any. */
export function matchObjectLayer(
  slice: { operator: DefaultOperator; position_fraction: number },
  geometry: PlanarSectionGeometry | null,
  layers: readonly ObjectSectionLayer[],
): ObjectSectionLayer | null {
  if (!geometry || slice.operator.kind !== "slab_average") return null;
  const tolerance = STOP_SNAP_RELATIVE_WINDOW * geometry.normalExtent;
  const thickness = slice.operator.thickness_m;
  const centre = geometry.normalMin + clampFraction(slice.position_fraction) * geometry.normalExtent;
  return layers.find((layer) =>
    Math.abs(layer.max - layer.min - thickness) <= tolerance &&
    Math.abs((layer.min + layer.max) / 2 - centre) <= tolerance) ?? null;
}

/**
 * Section-plane patch of the whole 2D view, shared by the 2D toolbar plane
 * commands and the Inspector. A slab average or object section belongs to the
 * previous normal and a crop to the previous frame, so both reset.
 */
export function planarSectionPlanePatch(
  defaultSlice: DefaultSlice,
  plane: PlanarSectionPlane,
): NonNullable<VisualizationStatePatch["planar"]> {
  return {
    default_slice: {
      ...defaultSlice,
      plane,
      ...(defaultSlice.operator.kind === "plane_sample" ? {} : { operator: { kind: "plane_sample" as const } }),
    },
    crop: null,
  };
}
