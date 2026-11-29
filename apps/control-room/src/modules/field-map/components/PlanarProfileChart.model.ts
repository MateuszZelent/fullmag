import type { PlanarFieldProfileResource } from "@/kernel/api/apiTypes";
import type { ChartRenderModel, ChartRenderPoint, ChartRenderSeries } from "@/shared/analysis-charts/chartRenderer";
import { formatValueWithUnit } from "@/shared/domain/physics/displayUnits";

export interface PlanarProfileDisplay {
  lengthScale: number;
  lengthUnit: string;
  legendUnit: string;
  probeScale: number;
}

export interface PlanarProfileFaceCrossing {
  fraction: number;
  sDisplay: number;
  scalarDisplay: number | null;
}

export interface PlanarProfileCursorSample {
  fraction: number;
  sDisplay: number;
  scalarDisplay: number | null;
  vectorDisplay: readonly [number, number, number] | null;
  isElementFace: boolean;
}

const VECTOR_COMPONENTS = ["x", "y", "z"] as const;

/** Extracts normalized FEM `element_face` crossing coordinates along the profile segment. */
export function planarProfileElementFaceCrossings(
  profile: PlanarFieldProfileResource,
  display: PlanarProfileDisplay,
): PlanarProfileFaceCrossing[] {
  const length = profile.length_m;
  if (!Number.isFinite(length) || length <= 0) return [];
  const crossings: PlanarProfileFaceCrossing[] = [];
  for (const point of profile.points) {
    if (point.kind !== "element_face") continue;
    const fraction = Math.min(1, Math.max(0, point.s_m / length));
    crossings.push({
      fraction,
      sDisplay: point.s_m * display.lengthScale,
      scalarDisplay: typeof point.scalar === "number" && Number.isFinite(point.scalar)
        ? point.scalar * display.probeScale
        : null,
    });
  }
  return crossings;
}

/** Finds the nearest sampled profile point to a normalized arc-length fraction `0..1`. */
export function sampleProfileAtFraction(
  profile: PlanarFieldProfileResource,
  fraction: number,
  display: PlanarProfileDisplay,
): PlanarProfileCursorSample | null {
  const length = profile.length_m;
  if (!Number.isFinite(length) || length <= 0 || profile.points.length === 0) return null;
  const targetS = Math.min(1, Math.max(0, fraction)) * length;
  let best = profile.points[0]!;
  let bestDist = Math.abs(best.s_m - targetS);
  for (let index = 1; index < profile.points.length; index += 1) {
    const candidate = profile.points[index]!;
    const dist = Math.abs(candidate.s_m - targetS);
    if (dist < bestDist) {
      best = candidate;
      bestDist = dist;
    }
  }
  return {
    fraction: Math.min(1, Math.max(0, best.s_m / length)),
    isElementFace: best.kind === "element_face",
    sDisplay: best.s_m * display.lengthScale,
    scalarDisplay: typeof best.scalar === "number" && Number.isFinite(best.scalar)
      ? best.scalar * display.probeScale
      : null,
    vectorDisplay: best.vector && best.vector.length === 3 && best.vector.every(Number.isFinite)
      ? [
          best.vector[0]! * display.probeScale,
          best.vector[1]! * display.probeScale,
          best.vector[2]! * display.probeScale,
        ]
      : null,
  };
}

/**
 * Chart model of a line profile: the scalar of the selected component and, for
 * vector quantities, its three world components against the arc length. Points
 * without a value (outside the frame or the target) break the line.
 */
export function planarProfileChartModel(
  profile: PlanarFieldProfileResource,
  display: PlanarProfileDisplay,
  quantityLabel: string,
): ChartRenderModel {
  const series: ChartRenderSeries[] = [];
  const line = (
    id: string,
    label: string,
    value: (point: PlanarFieldProfileResource["points"][number]) => number | null | undefined,
  ): ChartRenderSeries => {
    const points: ChartRenderPoint[] = [];
    let gap = false;
    profile.points.forEach((point, rowIndex) => {
      const y = value(point);
      if (y === null || y === undefined || !Number.isFinite(y)) {
        gap = true;
        return;
      }
      points.push({
        breakBefore: gap && points.length > 0,
        rowIndex,
        x: point.s_m * display.lengthScale,
        y: y * display.probeScale,
      });
      gap = false;
    });
    return { id, kind: "line", label, points, unit: display.legendUnit, yAxis: 0 };
  };
  series.push(line("scalar", `${quantityLabel} (${profile.component})`, (point) => point.scalar));
  if (profile.points.some((point) => point.vector)) {
    VECTOR_COMPONENTS.forEach((axis, index) => {
      series.push(line(axis, `${quantityLabel} ${axis}`, (point) => point.vector?.[index]));
    });
  }
  const valued = series[0]!.points.length;
  return {
    ariaLabel: `Line profile of ${quantityLabel} along ${formatValueWithUnit(
      profile.length_m * display.lengthScale,
      display.lengthUnit,
    )}`,
    key: `planar-profile:${profile.sample_token}:${profile.u0_m}:${profile.v0_m}:${profile.u1_m}:${profile.v1_m}`,
    provenance: {
      dataRevision: profile.sample_token,
      decimation: "none",
      query: `u0=${profile.u0_m},v0=${profile.v0_m},u1=${profile.u1_m},v1=${profile.v1_m}`,
      resourceKey: profile.sample_token,
    },
    series,
    status: valued > 0 ? "ready" : "empty",
    statusMessage: valued > 0 ? undefined : "The segment does not cross the sampled target.",
    xAxis: { label: "Arc length s", unit: display.lengthUnit },
    yAxes: [{ label: quantityLabel, unit: display.legendUnit }],
  };
}
