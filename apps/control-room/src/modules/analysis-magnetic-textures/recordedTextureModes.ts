import type { AnalysisSource } from "@/kernel/analysis";
import type { TextureSupportWireV2 } from "@/kernel/api/apiTypes";
import type { MagneticTextureTrackSeries } from "./magneticTexturesTypes";

interface RecordedModeInputs {
  readonly source: AnalysisSource | null;
  readonly discretization: "fdm" | "fem" | "unknown";
  readonly support: TextureSupportWireV2 | null;
  readonly tracks: readonly MagneticTextureTrackSeries[];
  readonly baseTrackParameters: Readonly<Record<string, unknown>> | null;
}

function axisIs(axis: readonly number[] | undefined, expected: readonly number[]): boolean {
  return !!axis && axis.length === 3 && axis.every((v, i) => Math.abs(v - expected[i]) < 1e-10);
}

/** Require a saved field, a known xy orientation and a measured, continuous core track. */
export function recordedModeAvailability(input: RecordedModeInputs): string | null {
  const {source, support, tracks, baseTrackParameters} = input;
  if (!source || (source.kind !== "standalone-file" && source.kind !== "saved-run"))
    return "Select a saved multiframe field and run Track first.";
  if (source.kind === "standalone-file" && !["zarr_v2", "zarr_v3", "zarr_zip", "hdf5"].includes(source.format))
    return "Recorded profiles currently require a saved FDM field.";
  if (source.kind === "saved-run" && source.studyStageResult)
    return "Select a saved run with full field history. A single Study stage result is insufficient.";
  if (input.discretization !== "fdm" || !support?.object_id ||
      !support.cell_size_m?.every(v => Number.isFinite(v) && v > 0) ||
      support.plane !== "xy" || !axisIs(support.u_axis, [1, 0, 0]) ||
      !axisIs(support.v_axis, [0, 1, 0]) || !axisIs(support.normal, [0, 0, 1]) ||
      typeof support.slice_offset_m !== "number" || !Number.isFinite(support.slice_offset_m))
    return "Recorded profiles require a confirmed FDM xy slice with positive normal and physical coordinates.";
  if (!baseTrackParameters || !tracks.length) return "Run Track on this field before measuring profiles.";
  if (!tracks.some(t => usableTrack(t, support.object_id!)))
    return "A continuous physical core track is required. Check frame times and track gaps.";
  return null;
}

export function usableTrack(track: MagneticTextureTrackSeries, objectId: string): boolean {
  if (track.objectId !== objectId || track.points.length < 2) return false;
  return track.points.every((p, i) => p.sequence === i && !!p.frameId &&
    p.qualityCode === "ok" && p.xM !== null && Number.isFinite(p.xM) &&
    p.yM !== null && Number.isFinite(p.yM) && Number.isFinite(p.timeS) &&
    (i === 0 || p.timeS > track.points[i - 1].timeS));
}

/** The form accepts GHz and converts to SI exactly once at the request boundary. */
export function parseRecordedFrequencies(raw: string): readonly number[] {
  const tokens = raw.trim().split(/[\s,]+/).filter(Boolean);
  if (!tokens.length || tokens.length > 8) throw new Error("Enter 1 to 8 frequencies in GHz.");
  const frequencies = tokens.map(token => {
    if (!/^(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(token))
      throw new Error("Frequencies must be positive numbers in GHz. Use a decimal point.");
    const hz = Number(token) * 1e9;
    if (!Number.isFinite(hz) || hz <= 0) throw new Error("Frequencies must be finite and positive.");
    return hz;
  });
  if (new Set(frequencies).size !== frequencies.length) throw new Error("Frequency values must be unique.");
  return frequencies;
}

/** Check the measured clock before submitting; the worker independently verifies the full field clock. */
export function validateRecordedClock(track: MagneticTextureTrackSeries, frequencies: readonly number[]): void {
  const times = track.points.map(p => p.timeS);
  const dt = times[1] - times[0];
  if (!Number.isFinite(dt) || dt <= 0 || times.some((t, i) =>
      i > 0 && Math.abs((t - times[i - 1]) - dt) > Math.max(1e-20, dt * 1e-5)))
    throw new Error("Recorded profiles require uniformly sampled physical times.");
  if (Math.max(...frequencies) * dt > 0.2 * (1 + 1e-12))
    throw new Error("At least five samples per period are required for every frequency.");
  const duration = times[times.length - 1] - times[0];
  if (duration * Math.min(...frequencies) < 4 * (1 - 1e-12))
    throw new Error("The observation must cover at least four periods of the lowest frequency.");
  const sorted = [...frequencies].sort((a,b) => a-b);
  if (sorted.some((f,i) => i > 0 && (f - sorted[i-1]) * duration < 2 * (1 - 1e-12)))
    throw new Error("Frequency separation must be at least twice the inverse observation time.");
}

export function recordedModeRequest(input: RecordedModeInputs, trackId: string, frameId: string, rawGHz: string):
    Readonly<Record<string, unknown>> {
  const reason = recordedModeAvailability(input);
  if (reason) throw new Error(reason);
  const support = input.support!;
  const track = input.tracks.find(t => t.trackId === trackId && usableTrack(t, support.object_id!));
  const frame = track?.points.find(p => p.frameId === frameId);
  if (!track || !frame || frame.sequence == null) throw new Error("Select a measured core and reference frame.");
  const frequencies = parseRecordedFrequencies(rawGHz);
  validateRecordedClock(track, frequencies);
  const priorSupport = input.baseTrackParameters?.support;
  const previous = priorSupport && typeof priorSupport === "object" && !Array.isArray(priorSupport)
    ? priorSupport as Record<string, unknown> : {};
  // Keep the original ROI and other supported options from the tracking request.
  const {layer_index: _layer, ...rest} = previous;
  return {...input.baseTrackParameters, object_id:support.object_id, track_id:trackId, frame_id:frameId,
    support:{...rest, plane:"xy", slice_mode:"coordinate", slice_coordinate_m:support.slice_offset_m, flip_normal:false},
    recorded_modes:{frequencies_hz:frequencies, equilibrium_frame_index:frame.sequence}};
}
