import type { AnalysisTargetScope, SourceInspectionRecord } from "@/kernel/analysis";
import {
  defaultWavevectorAngleDeg,
  dispersionGridProblem,
  effectiveSpaceTimeGridShape,
  signalRangeProblem,
} from "./stage2SignalPipeline";
import { validateTargetScope } from "./targetScopeModel";
import type { TrajectoryOperation } from "./trajectoryPostprocessingApi";

export type SignalParams = Readonly<Record<string, unknown>>;

export function isSignalAnalysis(moduleId: string): boolean {
  return moduleId === "analysis.fft-spectrum" || moduleId === "analysis.space-time-fft" ||
    moduleId === "analysis.stft";
}

export function signalOperation(moduleId: string, params: SignalParams): TrajectoryOperation {
  if (moduleId === "analysis.stft") return "stft";
  if (moduleId !== "analysis.space-time-fft") return "temporal_fft";
  return (params.methodId ?? params.operation) === "dispersion_3d" ? "dispersion_3d" : "dispersion_1d";
}

export function signalSettingsProblem(
  moduleId: string,
  params: SignalParams,
  target: AnalysisTargetScope,
  inspection?: SourceInspectionRecord | null,
): string | null {
  if (!isSignalAnalysis(moduleId)) return null;
  const meta = inspection?.trajectoryInspect;
  const op = signalOperation(moduleId, params);
  const scope = validateTargetScope(
    target, inspection?.targetCatalog ?? meta?.target_catalog, op,
    inspection?.isFemNodalTrajectory ? "fem_nodal" : meta?.axis_order,
  );
  if (!scope.valid) return scope.issues[0]?.message ?? "Select a supported target.";
  // An irregular tail does not disqualify an earlier uniform time window.
  // The backend checks the exact selected timestamps before any transform.
  const cropped = params.tStartS != null || params.tEndS != null ||
    params.frameStart != null || params.frameEnd != null;
  if (meta?.uniform_sampling === false && !cropped) {
    return "This recording has uneven time steps. Choose a uniformly sampled time range.";
  }
  const range = signalRangeProblem(params, meta?.uniform_sampling === false ? undefined : meta?.nyquist_hz);
  if (range) return range;
  const shape = effectiveSpaceTimeGridShape(meta?.grid_shape, target, inspection?.targetCatalog ?? meta?.target_catalog);
  if (meta?.grid_shape && !shape && (target.kind === "spatial_roi" || target.kind === "custom_selection")
      && !inspection?.isFemNodalTrajectory && meta.axis_order !== "fem_nodal") {
    return "Choose non-empty index ranges that overlap the recorded grid.";
  }
  const start = params.tStartS;
  const end = params.tEndS;
  const frames = meta?.total_frames;
  const fem = inspection?.isFemNodalTrajectory || meta?.axis_order === "fem_nodal" ||
    (inspection?.targetCatalog ?? meta?.target_catalog)?.discretization === "fem_nodal";
  if ((op === "stft" || fem) && params.computeDevice === "gpu") {
    return "This transform runs on CPU. Select CPU or Automatic.";
  }
  // The bounded preview always includes the first sample, even for long recordings.
  const times = meta?.time_s_preview;
  let count = start == null && end == null ? frames : undefined;
  if (frames && times?.length === frames) {
    count = times.filter(t => (typeof start !== "number" || t >= start - 1e-18) &&
      (typeof end !== "number" || t <= end + 1e-18)).length;
  } else if (frames && meta?.uniform_sampling && meta.dt_s > 0 && times?.length) {
    const first = typeof start === "number" ? Math.max(0, Math.ceil((start - times[0] - 1e-18) / meta.dt_s)) : 0;
    const last = typeof end === "number" ? Math.min(frames - 1, Math.floor((end - times[0] + 1e-18) / meta.dt_s)) : frames - 1;
    count = last - first + 1;
  }
  if (count != null && count < 2) return "Choose at least two recorded frames.";
  if (count === 2 && (params.window ?? "hann") === "hann") {
    return "Hann is zero for two frames. Select more frames, Hamming or Rectangular.";
  }
  if (op === "stft") {
    if (params.component != null && !["mx", "my", "mz", "transverse"].includes(String(params.component))) {
      return "Select mx, my, mz or the transverse signal for STFT.";
    }
    if (params.fftMethod === "incoherent_power") return "STFT requires a spatial mean of the signal.";
    const win = params.stftWindowSamples;
    const hop = params.stftHopSamples;
    if ((count != null && count < 4) || (typeof win === "number" &&
        (!Number.isSafeInteger(win) || win < 4 || (count != null && win > count)))) {
      return "STFT needs a window of at least four frames within the selected time range.";
    }
    const segment = typeof win === "number" ? win : count == null ? undefined
      : Math.min(count, 128, Math.max(8, Math.floor(count / 4)));
    if (typeof hop === "number" && (!Number.isSafeInteger(hop) || hop < 1 || (segment != null && hop > segment))) {
      return "The STFT hop must be a positive number of frames no longer than the segment.";
    }
  }
  if (op === "dispersion_1d" || op === "dispersion_3d") {
    const angle = typeof params.axisAngleDeg === "number" ? params.axisAngleDeg : defaultWavevectorAngleDeg(shape);
    return dispersionGridProblem(shape, op, angle, params.spaceWindow ?? "hann");
  }
  return null;
}
