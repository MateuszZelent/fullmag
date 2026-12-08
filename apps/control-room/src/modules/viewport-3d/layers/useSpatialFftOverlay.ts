"use client";

import { useMemo } from "react";

import type {
  DecodedSpatialFftField,
  MtjSpatialFftMetadataResource,
  MtjSpatialFftQuery,
} from "@/kernel/api/apiTypes";
import {
  useMtjSpatialFftFieldResource,
  useMtjSpatialFftMetadataResource,
} from "@/kernel/resources/mtjAnalysisResources";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";

export type SpatialFftDisplayMode = "amplitude" | "phase_rad";

export interface SpatialFftOverlayModel {
  readonly id: string;
  readonly displayMode: SpatialFftDisplayMode;
  readonly positions: Float32Array;
  readonly normalizedValues: Float32Array;
  readonly rawValues: Float64Array;
  readonly minValue: number;
  readonly maxValue: number;
  readonly pointCount: number;
  readonly grid: readonly [number, number, number];
  readonly zSliceIndex: number;
  readonly frequencyGHz: number | null;
  readonly windowFunction: string | null;
  readonly sourceComponent: string | null;
}

export function buildSpatialFftOverlayModel(
  field: DecodedSpatialFftField | null | undefined,
  meta: MtjSpatialFftMetadataResource | null | undefined,
  options: {
    readonly id?: string;
    readonly bounds: readonly [number, number, number, number, number, number];
    readonly displayMode?: SpatialFftDisplayMode;
    readonly zSliceIndex?: number | null;
  },
): SpatialFftOverlayModel | null {
  if (!field) return null;
  const [nx, ny, nz] = field.grid;
  if (nx <= 0 || ny <= 0 || nz <= 0 || field.pointCount <= 0) return null;

  const displayMode = options.displayMode ?? "amplitude";
  const sliceZ =
    typeof options.zSliceIndex === "number" && Number.isInteger(options.zSliceIndex)
      ? Math.max(0, Math.min(nz - 1, options.zSliceIndex))
      : null;

  const zIndices: number[] =
    sliceZ !== null ? [sliceZ] : Array.from({ length: nz }, (_, idx) => idx);
  const maxSelected = zIndices.length * ny * nx;
  const [xmin, ymin, zmin, xmax, ymax, zmax] = options.bounds;
  const dx = xmax - xmin;
  const dy = ymax - ymin;
  const dz = zmax - zmin;

  const positions = new Float32Array(maxSelected * 3);
  const rawValues = new Float64Array(maxSelected);
  const sourceValues = displayMode === "phase_rad" ? field.phasesRad : field.amplitudes;

  let count = 0;
  for (const iz of zIndices) {
    for (let iy = 0; iy < ny; iy += 1) {
      for (let ix = 0; ix < nx; ix += 1) {
        const linearIdx = (iz * ny + iy) * nx + ix;
        if (linearIdx >= sourceValues.length || linearIdx >= field.pointCount) continue;
        const val = sourceValues[linearIdx];
        if (val === undefined || !Number.isFinite(val)) continue;
        positions[count * 3] = xmin + ((ix + 0.5) / nx) * dx;
        positions[count * 3 + 1] = ymin + ((iy + 0.5) / ny) * dy;
        positions[count * 3 + 2] = zmin + ((iz + 0.5) / nz) * dz;
        rawValues[count] = val;
        count += 1;
      }
    }
  }

  if (count === 0) return null;

  const slicedPositions = positions.subarray(0, count * 3);
  const slicedRaw = rawValues.subarray(0, count);
  const extrema =
    displayMode === "phase_rad"
      ? { min: -Math.PI, max: Math.PI }
      : minMaxFinite(slicedRaw) ?? { min: 0, max: 1 };
  const span = extrema.max - extrema.min;
  const normalizedValues = new Float32Array(count);
  for (let i = 0; i < count; i += 1) {
    const val = slicedRaw[i]!;
    normalizedValues[i] =
      span > 0 ? Math.max(0, Math.min(1, (val - extrema.min) / span)) : 0.5;
  }

  return {
    id:
      options.id ??
      `mtj-spatial-fft:${meta?.stage_id ?? "stage"}:${meta?.point_index ?? 0}:${displayMode}`,
    displayMode,
    positions: new Float32Array(slicedPositions),
    normalizedValues,
    rawValues: new Float64Array(slicedRaw),
    minValue: extrema.min,
    maxValue: extrema.max,
    pointCount: count,
    grid: field.grid,
    zSliceIndex: sliceZ ?? 0,
    frequencyGHz:
      meta && Number.isFinite(meta.frequency_hz) ? meta.frequency_hz * 1e-9 : null,
    windowFunction: meta?.window_function ?? null,
    sourceComponent: meta?.source_component ?? null,
  };
}

export function useSpatialFftOverlay(params: {
  readonly stageId: string | null | undefined;
  readonly query?: MtjSpatialFftQuery;
  readonly enabled?: boolean;
  readonly bounds: readonly [number, number, number, number, number, number] | null;
  readonly displayMode?: SpatialFftDisplayMode;
  readonly zSliceIndex?: number | null;
}) {
  const {
    stageId,
    query = {},
    enabled = true,
    bounds,
    displayMode = "amplitude",
    zSliceIndex = null,
  } = params;

  const metaResource = useMtjSpatialFftMetadataResource(stageId, query, enabled);
  const fieldResource = useMtjSpatialFftFieldResource(
    stageId,
    query,
    enabled && !metaResource.error,
  );

  const model = useMemo(() => {
    if (!enabled || !bounds || fieldResource.data?.status !== "ready") return null;
    return buildSpatialFftOverlayModel(fieldResource.data.data, metaResource.data, {
      bounds,
      displayMode,
      zSliceIndex,
    });
  }, [bounds, displayMode, enabled, fieldResource.data, metaResource.data, zSliceIndex]);

  return {
    model,
    meta: metaResource.data ?? null,
    loading: metaResource.status === "loading" || fieldResource.status === "loading",
    error: metaResource.error ?? fieldResource.error ?? null,
  };
}
