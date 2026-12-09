import type {
  DecodedSpatialFftField,
  MtjSpatialFftMetadataResource,
} from "@/kernel/api/apiTypes";
import {
  buildFieldMapRenderModel,
  type FieldMapRenderModel,
  type PlanarFrame,
} from "./fieldMapRenderModel";
import { PLANAR_OCCUPANCY } from "./planarOccupancy";

export type SpatialFftPlanarDisplayMode = "amplitude" | "phase_rad";

export function buildSpatialFftPlanarRenderModel(
  field: DecodedSpatialFftField | null | undefined,
  options: {
    readonly bounds: readonly [number, number, number, number];
    readonly displayMode?: SpatialFftPlanarDisplayMode;
    readonly meta?: MtjSpatialFftMetadataResource | null;
    readonly zSliceIndex?: number;
    readonly colormap?: string;
    readonly frame?: PlanarFrame;
    readonly rasterOpacity?: number;
  },
): FieldMapRenderModel | null {
  if (!field) return null;
  const [nx, ny, nz] = field.grid;
  if (nx <= 0 || ny <= 0 || nz <= 0) return null;

  const displayMode = options.displayMode ?? "amplitude";
  const zIndex = Math.max(0, Math.min(nz - 1, Math.trunc(options.zSliceIndex ?? 0)));
  const planeSize = nx * ny;
  const source = displayMode === "phase_rad" ? field.phasesRad : field.amplitudes;
  const offset = zIndex * planeSize;
  if (offset + planeSize > source.length) return null;

  const scalar = new Float64Array(planeSize);
  for (let i = 0; i < planeSize; i += 1) {
    const val = source[offset + i];
    scalar[i] = val !== undefined && Number.isFinite(val) ? val : 0;
  }

  const mask = new Uint8Array(planeSize);
  mask.fill(PLANAR_OCCUPANCY.occupied);

  const frame: PlanarFrame = options.frame ?? {
    normal: [0, 0, 1],
    origin: [0, 0, 0],
    uAxis: [1, 0, 0],
    vAxis: [0, 1, 0],
  };

  return buildFieldMapRenderModel({
    bounds: options.bounds,
    canonicalUnit: displayMode === "phase_rad" ? "rad" : "1",
    colormap: options.colormap ?? "viridis",
    component: displayMode,
    frame,
    layers: {
      boundaries: false,
      bounds: true,
      contours: false,
      mesh: false,
      points: false,
      probes: true,
      raster: true,
      streamlines: false,
      vectors: false,
    },
    mask,
    meshOverlayDescriptor: {
      available: false,
      boundaryClassification: "none",
      codec: "fmfg.v1",
    },
    range:
      displayMode === "phase_rad"
        ? { mode: "manual", min: -Math.PI, max: Math.PI }
        : { mode: "auto" },
    rasterOpacity: options.rasterOpacity ?? 0.85,
    resolution: [nx, ny],
    sampleIdentity: `mtj-spatial-fft:${options.meta?.stage_id ?? "stage"}:${options.meta?.point_index ?? 0}:z${zIndex}:${displayMode}`,
    scalar,
    visible: true,
  });
}
