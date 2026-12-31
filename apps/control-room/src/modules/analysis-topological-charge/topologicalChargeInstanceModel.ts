import {
  validateTextureModuleInputs,
  type TextureInputDescriptor,
  type TextureInputValidationResult,
} from "@/shared/domain/analysis/magneticTextureInstances";
import { parseSkyrmionReport } from "@/shared/domain/analysis/skyrmionReport";
import type { TopologicalInvariantTrust } from "@/shared/domain/analysis/topologicalModes";

export interface TopologicalChargeTimeSample {
  readonly sampleId: string;
  readonly timeS: number;
  readonly qTop: number | null;
  readonly trust: TopologicalInvariantTrust;
  readonly status: "ok" | "topology_lost" | "under_resolved" | "invalid";
}

export interface TopologicalChargeLayerPoint {
  readonly layerId: string;
  readonly layerIndex: number;
  readonly zCoordinateM: number;
  readonly qLayer: number | null;
  readonly trust: TopologicalInvariantTrust;
}

export interface TopologicalChargeDataset {
  readonly sourceLabel: string;
  readonly datasetRevision: string;
  readonly origin: "spatial_trajectory" | "skyrmion_v1_report";
  readonly trust: TopologicalInvariantTrust;
  readonly trustReason: string | null;
  readonly timeSeries: readonly TopologicalChargeTimeSample[];
  readonly thicknessProfile: readonly TopologicalChargeLayerPoint[];
  readonly qZProfileAvailable: boolean;
  readonly validSampleCount: number;
  readonly gapCount: number;
  readonly meanQTop: number | null;
  readonly warnings: readonly string[];
}

export function validateTopologicalChargeInputs(
  inputs: readonly TextureInputDescriptor[],
): TextureInputValidationResult {
  return validateTextureModuleInputs("analysis.topological-charge", inputs);
}

/**
 * Aggregates a Q(t) time trace preserving `null` gaps (never turning `null` into `0`)
 * and explicitly tracking TopologicalChargeTrust (separate from resonator Q_factor).
 */
export function buildTopologicalChargeDataset(params: {
  readonly sourceLabel: string;
  readonly datasetRevision: string;
  readonly origin: "spatial_trajectory" | "skyrmion_v1_report";
  readonly trust: TopologicalInvariantTrust;
  readonly trustReason?: string | null;
  readonly timeSeries: readonly TopologicalChargeTimeSample[];
  readonly thicknessProfile?: readonly TopologicalChargeLayerPoint[];
  readonly warnings?: readonly string[];
}): TopologicalChargeDataset {
  let validSampleCount = 0;
  let gapCount = 0;
  let sumQ = 0;

  for (const sample of params.timeSeries) {
    if (sample.qTop !== null && Number.isFinite(sample.qTop) && sample.status === "ok") {
      validSampleCount += 1;
      sumQ += sample.qTop;
    } else {
      gapCount += 1;
    }
  }

  const thicknessProfile = params.thicknessProfile ?? [];
  return {
    sourceLabel: params.sourceLabel,
    datasetRevision: params.datasetRevision,
    origin: params.origin,
    trust: params.trust,
    trustReason: params.trustReason ?? null,
    timeSeries: params.timeSeries,
    thicknessProfile,
    qZProfileAvailable: thicknessProfile.length > 0,
    validSampleCount,
    gapCount,
    meanQTop: validSampleCount > 0 ? sumQ / validSampleCount : null,
    warnings: [...(params.warnings ?? [])],
  };
}

/**
 * Losslessly imports Q(t) from a portable `fullmag.skyrmion.v1` report without replacing
 * missing `null` values with `0`, and explicitly marks Q(z) thickness profile unavailable.
 */
export function importSkyrmionReportForTopologicalCharge(
  rawJsonText: string,
  options: { readonly datasetRevision?: string } = {},
): TopologicalChargeDataset {
  const report = parseSkyrmionReport(rawJsonText);
  const timeSeries: TopologicalChargeTimeSample[] = report.samples.map((sample, index) => ({
    sampleId: `q-layer-${report.layer}:sample-${index}`,
    timeS: sample.time_s,
    qTop: sample.q,
    trust:
      sample.status === "ok" && sample.q !== null
        ? "diagnostic"
        : "unavailable",
    status: sample.status,
  }));

  return buildTopologicalChargeDataset({
    sourceLabel: report.source,
    datasetRevision: options.datasetRevision ?? `skyrmion-v1:layer-${report.layer}`,
    origin: "skyrmion_v1_report",
    trust: "diagnostic",
    trustReason:
      "Portable fullmag.skyrmion.v1 report provides single-layer Q(t) without full 3D magnetization fields.",
    timeSeries,
    thicknessProfile: [],
    warnings: [
      `Imported single-layer Q(t) from layer ${report.layer}; 3D thickness profile Q(z) requires saved spatial fields.`,
    ],
  });
}

export function selectChargeSampleById(
  samples: readonly TopologicalChargeTimeSample[],
  sampleId: string | null,
): TopologicalChargeTimeSample | null {
  if (!sampleId) return null;
  return samples.find((sample) => sample.sampleId === sampleId) ?? null;
}

export function selectChargeLayerById(
  layers: readonly TopologicalChargeLayerPoint[],
  layerId: string | null,
): TopologicalChargeLayerPoint | null {
  if (!layerId) return null;
  return layers.find((layer) => layer.layerId === layerId) ?? null;
}
