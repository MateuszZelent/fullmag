import type { DerivedDataset, DerivedDatasetRegistry } from "@/kernel/analysis";
import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import { sliceFrequencyHz, type WavevectorBins } from "./spaceTimeSpectrumMap";

export interface FieldSample {
  readonly sampleId: string;
  readonly frequencyHz: number;
  readonly kBins?: WavevectorBins;
}

export function dispersionSample(bin: number, frequencyHz: number, kBins?: WavevectorBins): FieldSample {
  const suffix = kBins ? `:k-bin:${kBins.join(":")}` : "";
  return { sampleId: `frequency-bin:${bin}${suffix}`, frequencyHz, kBins };
}

// Resolve the signed SI coordinates from the published axes, never from display strings.
export function resolveModeWavevector(
  registry: DerivedDatasetRegistry,
  parent: DerivedDataset,
  sample: FieldSample,
): number[] | null {
  const result = registry.getPayloadForDataset<TrajectoryPostprocessResult>(parent.id);
  const bins = sample.kBins;
  if (!bins || !result || result.synthetic_fallback || result.cache_key !== parent.cacheKey ||
      result.operation !== parent.recipe.spec.operation || !(sample.frequencyHz > 0) ||
      !Number.isFinite(sample.frequencyHz) || !bins.every(Number.isSafeInteger)) return null;
  const bin = result.frequencies_hz.indexOf(sample.frequencyHz);
  if (bin < 0 || sample.sampleId !== dispersionSample(bin, sample.frequencyHz, bins).sampleId) return null;
  const k = result.k_axis_rad_per_m[bins[0]];
  if (!Number.isFinite(k)) return null;
  if (bins.length === 1 && parent.datasetKind === "dsf_1d" && result.operation === "dispersion_1d") return [k];
  if (bins.length === 2 && parent.datasetKind === "dsf_3d" && result.operation === "dispersion_3d" &&
      sliceFrequencyHz({ outputKind: "dsf_3d", result }) === sample.frequencyHz) {
    const ky = result.k2_axis_rad_per_m[bins[1]];
    if (Number.isFinite(ky)) return [k, ky];
  }
  return null;
}

export function modeLabel(components: readonly number[], frequencyHz: number): string {
  const values = components.map((v) => Number((v / 1e6).toPrecision(6)));
  const k = values.length === 1 ? `k = ${values[0]}` : `(kₓ, kᵧ) = (${values.join(", ")})`;
  return `Mode · ${k} rad/µm · ${Number((frequencyHz / 1e9).toPrecision(6))} GHz`;
}
