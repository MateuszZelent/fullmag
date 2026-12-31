import type {
  TextureEventWireV2,
  ThieleTrajectoryFitResourceV2,
} from "@/kernel/api/apiTypes";
import {
  assessThieleFitIdentifiability,
  createTextureLiveSubscriptionState,
  validateTextureModuleInputs,
  type TextureInputDescriptor,
  type TextureInputValidationResult,
  type TextureLiveSubscriptionState,
  type ThieleIdentifiabilityAssessment,
} from "@/shared/domain/analysis/magneticTextureInstances";
import { parseSkyrmionReport } from "@/shared/domain/analysis/skyrmionReport";
import { adaptSkyrmionReportToTextureTracks } from "@/shared/domain/analysis/topologicalModes";

export interface CoreTrackPointRecord {
  readonly sampleId: string;
  readonly frameId: string;
  readonly trackId: string;
  readonly segmentId: string;
  readonly timeS: number;
  readonly xM: number | null;
  readonly yM: number | null;
  readonly unwrappedXM: number | null;
  readonly unwrappedYM: number | null;
  readonly imageShift: readonly [number, number];
  readonly vxMS: number | null;
  readonly vyMS: number | null;
  readonly qLocal: number | null;
  readonly energyJ: number | null;
  readonly qualityCode: string;
}

export interface CoreTrackSeriesRecord {
  readonly trackId: string;
  readonly label: string;
  readonly objectId: string;
  readonly textureClass: string;
  readonly points: readonly CoreTrackPointRecord[];
}

export interface CoreTrackPbcSegment {
  readonly trackId: string;
  readonly segmentKey: string;
  readonly imageShift: readonly [number, number];
  readonly points: readonly CoreTrackPointRecord[];
}

export interface CoreTrackingDraftParams {
  readonly savgolWindow: number;
  readonly savgolPolyOrder: number;
  readonly includeMassTerm: boolean;
  readonly calibratedForceScaleN: number | null;
  readonly useUnwrappedPbc: boolean;
  readonly followLiveMonitorId: string | null;
}

export const DEFAULT_CORE_TRACKING_PARAMS: CoreTrackingDraftParams = {
  savgolWindow: 9,
  savgolPolyOrder: 2,
  includeMassTerm: true,
  calibratedForceScaleN: null,
  useUnwrappedPbc: false,
  followLiveMonitorId: null,
};

export interface CoreTrackingEventAuditEntry {
  readonly event: TextureEventWireV2;
  readonly overriddenAfterTrackId: string | null;
}

export interface CoreTrackingDataset {
  readonly sourceLabel: string;
  readonly datasetRevision: string;
  readonly hasSavedFieldFrames: boolean;
  readonly origin: "spatial_trajectory" | "texture_monitor" | "skyrmion_v1_report";
  readonly tracks: readonly CoreTrackSeriesRecord[];
  readonly events: readonly TextureEventWireV2[];
  readonly eventLinkOverrides: Readonly<Record<string, string>>;
  readonly thieleFit: ThieleTrajectoryFitResourceV2 | null;
  readonly thieleAssessment: ThieleIdentifiabilityAssessment | null;
  readonly liveSubscription: TextureLiveSubscriptionState | null;
  readonly warnings: readonly string[];
}

export function validateCoreTrackingInputs(
  inputs: readonly TextureInputDescriptor[],
): TextureInputValidationResult {
  return validateTextureModuleInputs("analysis.core-tracking", inputs);
}

/**
 * Splits a multi-core track into continuous polyline segments across PBC seam
 * crossings and null-coordinate gaps so wrapped plots never draw false domain jumps.
 */
export function splitTrackAtPbcSeamsAndGaps(
  track: CoreTrackSeriesRecord,
): readonly CoreTrackPbcSegment[] {
  const segments: CoreTrackPbcSegment[] = [];
  let currentPoints: CoreTrackPointRecord[] = [];
  let currentShift: readonly [number, number] | null = null;
  let currentSegId: string | null = null;
  let counter = 0;

  const flush = (): void => {
    if (currentPoints.length > 0 && currentShift !== null) {
      counter += 1;
      segments.push({
        trackId: track.trackId,
        segmentKey: `${track.trackId}:pbc-${counter}`,
        imageShift: currentShift,
        points: currentPoints,
      });
    }
    currentPoints = [];
    currentShift = null;
    currentSegId = null;
  };

  for (const point of track.points) {
    const valid =
      point.xM !== null &&
      point.yM !== null &&
      Number.isFinite(point.xM) &&
      Number.isFinite(point.yM);
    if (!valid) {
      flush();
      continue;
    }

    const shiftChanged =
      currentShift !== null &&
      (point.imageShift[0] !== currentShift[0] || point.imageShift[1] !== currentShift[1]);
    const segmentChanged = currentSegId !== null && point.segmentId !== currentSegId;

    if (shiftChanged || segmentChanged) {
      flush();
    }

    currentShift = point.imageShift;
    currentSegId = point.segmentId;
    currentPoints.push(point);
  }

  flush();
  return segments;
}

/**
 * Losslessly imports a portable `fullmag.skyrmion.v1` JSON report for Core Tracking.
 * Missing measurements remain `null` (never converted to `0`), and `hasSavedFieldFrames`
 * stays `false`.
 */
export function importSkyrmionReportForCoreTracking(
  rawJsonText: string,
  options: { readonly trackId?: string; readonly datasetRevision?: string } = {},
): CoreTrackingDataset {
  const parsed = parseSkyrmionReport(rawJsonText);
  const adapted = adaptSkyrmionReportToTextureTracks(parsed, {
    trackId: options.trackId ?? "track-1",
  });

  const points: CoreTrackPointRecord[] = adapted.samples.map((sample) => ({
    sampleId: `${adapted.trackId}:sample-${sample.sampleIndex}`,
    frameId: sample.frameId,
    trackId: sample.trackId,
    segmentId: sample.segmentId,
    timeS: sample.timeS,
    xM: sample.xM,
    yM: sample.yM,
    unwrappedXM: sample.xM,
    unwrappedYM: sample.yM,
    imageShift: [0, 0],
    vxMS: sample.vxMS,
    vyMS: sample.vyMS,
    qLocal: sample.qLocal,
    energyJ: sample.energyJ,
    qualityCode: sample.qualityCode,
  }));

  return {
    sourceLabel: adapted.sourceLabel,
    datasetRevision: options.datasetRevision ?? `skyrmion-v1:layer-${adapted.layerIndex}`,
    hasSavedFieldFrames: false,
    origin: "skyrmion_v1_report",
    tracks: [
      {
        trackId: adapted.trackId,
        label: `${adapted.sourceLabel} (layer ${adapted.layerIndex})`,
        objectId: `layer-${adapted.layerIndex}`,
        textureClass: "Skyrmion (portable report)",
        points,
      },
    ],
    events: [],
    eventLinkOverrides: {},
    thieleFit: null,
    thieleAssessment: null,
    liveSubscription: null,
    warnings: [
      "Portable fullmag.skyrmion.v1 report imported: spatial magnetization frames are absent.",
    ],
  };
}

/**
 * Evaluates Thiele trajectory fit identifiability and attaches warnings/diagnostics
 * without mutating the original dataset.
 */
export function attachEvaluatedThieleFit(
  dataset: CoreTrackingDataset,
  fit: ThieleTrajectoryFitResourceV2,
  options: {
    readonly calibratedForceScaleN?: number | null;
    readonly timeStepRelativeJitter?: number | null;
    readonly assumedTimeAxis?: boolean;
  } = {},
): CoreTrackingDataset {
  const assessment = assessThieleFitIdentifiability({
    fit,
    calibratedForceScaleN: options.calibratedForceScaleN,
    timeStepRelativeJitter: options.timeStepRelativeJitter,
    assumedTimeAxis: options.assumedTimeAxis,
  });

  return {
    ...dataset,
    thieleFit: fit,
    thieleAssessment: assessment,
    warnings: [...dataset.warnings, ...assessment.warnings],
  };
}

/**
 * Resolves a selected track by stable `trackId` regardless of display ordering.
 */
export function selectCoreTrackById(
  tracks: readonly CoreTrackSeriesRecord[],
  trackId: string | null,
): CoreTrackSeriesRecord | null {
  if (!trackId) return null;
  return tracks.find((track) => track.trackId === trackId) ?? null;
}

/**
 * Applies an auditable topological event link override keyed by stable `event_id`.
 */
export function applyCoreEventLinkOverride(
  dataset: CoreTrackingDataset,
  eventId: string,
  targetTrackId: string,
): CoreTrackingDataset {
  const exists = dataset.events.some((event) => event.event_id === eventId);
  if (!exists) return dataset;
  return {
    ...dataset,
    eventLinkOverrides: {
      ...dataset.eventLinkOverrides,
      [eventId]: targetTrackId,
    },
  };
}

export function attachLiveCoreMonitor(
  dataset: CoreTrackingDataset,
  monitorId: string,
  subscriptionId: string,
): CoreTrackingDataset {
  return {
    ...dataset,
    origin: "texture_monitor",
    liveSubscription: createTextureLiveSubscriptionState(monitorId, subscriptionId),
  };
}
