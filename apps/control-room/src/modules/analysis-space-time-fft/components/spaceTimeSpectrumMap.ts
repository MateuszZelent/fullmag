import type { SpaceTimeFftPublishedOutput } from "../spaceTimeFftModel";

export type SpectrumView = "power" | "folded" | "ridge";

export interface SpectrumCell {
  readonly x: number;
  readonly y: number;
  readonly value: number;
}

export interface SpectrumMap {
  readonly xTicks: number[];
  readonly yTicks: number[];
  readonly cells: SpectrumCell[];
  readonly peakIndex: number;
  readonly frequencyBins: readonly number[];
  readonly reduced: boolean;
}

// The API publishes a single frequency slice. Zero requests automatic focus on
// native backends, so an unreported bin must not be presented as a DC slice.
export function sliceFrequencyHz(
  output: SpaceTimeFftPublishedOutput,
  focus = output.result.surface_3d_freq_hz?.focus_frequency_hz,
): number | null {
  if (!focus || !Number.isFinite(focus) || focus < 0) return null;
  let nearest: number | null = null;
  for (const hz of output.frequenciesHz) {
    if (!Number.isFinite(hz)) continue;
    if (nearest === null || Math.abs(hz - focus) <= Math.abs(nearest - focus)) nearest = hz;
  }
  return nearest;
}

export function buildSpectrumMap(output: SpaceTimeFftPublishedOutput, view: SpectrumView): SpectrumMap | null {
  const { result } = output;
  const plane = output.outputKind === "dsf_3d";
  if (result.synthetic_fallback || result.operation !== (plane ? "dispersion_3d" : "dispersion_1d")) return null;
  if (plane ? view === "folded" : view === "ridge") return null;

  const x = view === "folded" ? result.folded_k_axis_rad_per_m : output.k1AxisRadPerM;
  const y = plane ? output.k2AxisRadPerM : output.frequenciesHz;
  const surface = result.surface_3d_freq_hz;
  const map = view === "ridge" ? surface : view === "folded" ? result.folded_heatmap_2d : result.heatmap_2d;
  // Some stored results carry the slice only on the surface. The surface's
  // own values are ridge frequencies, while psd is integrated over k.
  const slice = plane && !map && view === "power" ? surface : undefined;
  const values = map?.values ?? slice?.ifc_slice_values;
  const shape = map?.shape ?? slice?.shape;
  if (!values || !shape || !x?.length || !y.length || !x.every(Number.isFinite) || !y.every(Number.isFinite)) return null;
  if (shape[0] !== (plane ? x.length : y.length) || shape[1] !== (plane ? y.length : x.length)
    || values.length !== x.length * y.length) return null;

  // Bound the canvas workload without losing narrow peaks. Each displayed
  // block keeps its strongest sample and the exact coordinates of that bin.
  const width = Math.min(256, x.length);
  const height = Math.min(192, y.length);
  const xEdge = (i: number) => Math.floor(i * x.length / width);
  const yEdge = (i: number) => Math.floor(i * y.length / height);
  const xAt = (i: number) => x[i] / 1e6;
  const yAt = (i: number) => y[i] / (plane ? 1e6 : 1e9);
  const cells: SpectrumCell[] = [];
  const frequencyBins: number[] = [];
  let peakIndex = 0;
  for (let j = 0; j < height; j++) {
    for (let i = 0; i < width; i++) {
      let best = -Infinity;
      let bx = 0;
      let by = 0;
      for (let iy = yEdge(j); iy < yEdge(j + 1); iy++) {
        for (let ix = xEdge(i); ix < xEdge(i + 1); ix++) {
          // Row-major [f, k] for a line and [kx, ky] for a plane.
          const value = values[plane ? ix * y.length + iy : iy * x.length + ix];
          if (!Number.isFinite(value)) return null;
          if (value > best) {
            best = value;
            bx = ix;
            by = iy;
          }
        }
      }
      const value = view === "ridge" ? best / 1e9 : best;
      if (value > (cells[peakIndex]?.value ?? -Infinity)) peakIndex = cells.length;
      if (!plane) frequencyBins.push(by);
      cells.push({ x: xAt(bx), y: yAt(by), value });
    }
  }

  return {
    xTicks: Array.from({ length: width }, (_, i) => (xAt(xEdge(i)) + xAt(xEdge(i + 1) - 1)) / 2),
    yTicks: Array.from({ length: height }, (_, i) => (yAt(yEdge(i)) + yAt(yEdge(i + 1) - 1)) / 2),
    cells,
    frequencyBins,
    peakIndex,
    reduced: width < x.length || height < y.length,
  };
}
