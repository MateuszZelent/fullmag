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
  const range = signalRangeProblem(params, meta?.nyquist_hz);
  if (range) return range;
  const shape = effectiveSpaceTimeGridShape(meta?.grid_shape, target, inspection?.targetCatalog ?? meta?.target_catalog);
  if (meta?.grid_shape && !shape && (target.kind === "spatial_roi" || target.kind === "custom_selection")
      && !inspection?.isFemNodalTrajectory && meta.axis_order !== "fem_nodal") {
    return "Choose non-empty index ranges that overlap the recorded grid.";
  }
  const start = params.tStartS;
  const end = params.tEndS;
  const frames = meta?.total_frames;
  // Only count samples when inspection returned the full time axis.
  const times = meta?.time_s_preview;
  const count = frames && times?.length === frames
    ? times.filter(t => (typeof start !== "number" || t >= start - 1e-18) &&
        (typeof end !== "number" || t <= end + 1e-18)).length
    : start == null && end == null ? frames : undefined;
  if (count != null && count < 2) return "Choose at least two recorded frames.";
  if (count === 2 && (params.window ?? "hann") === "hann") {
    return "Hann is zero for two frames. Select more frames, Hamming or Rectangular.";
  }
  if (op === "stft") {
    const win = params.stftWindowSamples;
    const hop = params.stftHopSamples;
    if ((count != null && count < 4) || (typeof win === "number" &&
        (!Number.isSafeInteger(win) || win < 4 || (count != null && win > count)))) {
      return "STFT needs a window of at least four frames within the selected time range.";
    }
    if (typeof hop === "number" && (!Number.isSafeInteger(hop) || hop < 1)) {
      return "The STFT hop must be a positive number of frames.";
    }
  }
  if (op === "dispersion_1d" || op === "dispersion_3d") {
    const angle = typeof params.axisAngleDeg === "number" ? params.axisAngleDeg : defaultWavevectorAngleDeg(shape);
    return dispersionGridProblem(shape, op, angle, params.spaceWindow ?? "hann");
  }
  return null;
}
