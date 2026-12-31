import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisTargetScope,
  type TargetDiscretizationKind,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  inspectTimeSamplingUniformity,
  serializeTargetScopeForPipeline,
  type TargetScopeWirePayload,
} from "@/shared/domain/analysis/stage2SignalPipeline";
import type {
  TrajectoryBaseline,
  TrajectoryComponent,
  TrajectoryComputeDevice,
  TrajectoryDetrend,
  TrajectoryPipelineSpec,
  TrajectoryPostprocessResult,
  TrajectoryWindow,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

/**
 * Pure per-instance domain model for `Spectrogram STFT` (`analysis.stft`),
 * migrated from `stft` in monolithic `analysis-postprocess` (spec 36 §4, masterplan Stage 2).
 */

export interface StftInstanceParams {
  readonly path: string;
  readonly arrayName?: string;
  readonly tStartS: number | null;
  readonly tEndS: number | null;
  readonly component: TrajectoryComponent;
  readonly baseline: TrajectoryBaseline;
  readonly detrend: TrajectoryDetrend;
  readonly window: TrajectoryWindow;
  readonly windowParam?: number;
  readonly stftWindowSamples: number;
  readonly stftHopSamples: number;
  readonly zeroPadFactor: 1 | 2 | 4;
  readonly fMinHz: number | null;
  readonly fMaxHz: number | null;
  readonly targetScope: AnalysisTargetScope;
  readonly computeDevice: TrajectoryComputeDevice;
}

export const DEFAULT_STFT_PARAMS: Readonly<StftInstanceParams> = Object.freeze({
  path: "",
  tStartS: null,
  tEndS: null,
  component: "mz",
  baseline: "initial",
  detrend: "none",
  window: "hann",
  stftWindowSamples: 128,
  stftHopSamples: 32,
  zeroPadFactor: 2,
  fMinHz: null,
  fMaxHz: null,
  targetScope: ENTIRE_DOMAIN_TARGET_SCOPE,
  computeDevice: "auto",
});

export interface StftPreflightInput {
  readonly discretization: TargetDiscretizationKind;
  readonly totalFrames: number;
  readonly timeSamplesS?: readonly number[];
  readonly uniformSamplingHint?: boolean;
}

export type StftSpecBuildResult =
  | {
      readonly ok: true;
      readonly spec: TrajectoryPipelineSpec & { readonly target_scope: TargetScopeWirePayload };
    }
  | {
      readonly ok: false;
      readonly code:
        | "missing_trajectory_path"
        | "irregular_time_sampling"
        | "invalid_stft_window"
        | "invalid_time_window"
        | "invalid_target_scope";
      readonly message: string;
    };

export function buildStftSpec(
  params: StftInstanceParams,
  preflight: StftPreflightInput,
): StftSpecBuildResult {
  if (!params.path.trim()) {
    return {
      ok: false,
      code: "missing_trajectory_path",
      message: "Select a time trajectory before running Spectrogram STFT.",
    };
  }
  if (
    params.tStartS !== null &&
    params.tEndS !== null &&
    params.tStartS >= params.tEndS
  ) {
    return {
      ok: false,
      code: "invalid_time_window",
      message: "Time window must satisfy t_start_s < t_end_s.",
    };
  }
  if (
    !Number.isInteger(params.stftWindowSamples) ||
    params.stftWindowSamples < 4 ||
    !Number.isInteger(params.stftHopSamples) ||
    params.stftHopSamples < 1 ||
    params.stftHopSamples > params.stftWindowSamples
  ) {
    return {
      ok: false,
      code: "invalid_stft_window",
      message:
        "STFT requires integer stftWindowSamples >= 4 and 1 <= stftHopSamples <= stftWindowSamples.",
    };
  }
  if (preflight.totalFrames > 0 && params.stftWindowSamples > preflight.totalFrames) {
    return {
      ok: false,
      code: "invalid_stft_window",
      message: `STFT window (${params.stftWindowSamples} samples) exceeds available trajectory frames (${preflight.totalFrames}).`,
    };
  }

  if (preflight.uniformSamplingHint === false) {
    return {
      ok: false,
      code: "irregular_time_sampling",
      message: "Irregular time sampling detected; uniform STFT requires constant Δt.",
    };
  }
  if (preflight.timeSamplesS && preflight.timeSamplesS.length > 0) {
    const report = inspectTimeSamplingUniformity(preflight.timeSamplesS);
    if (report.status !== "uniform") {
      return {
        ok: false,
        code: "irregular_time_sampling",
        message: report.refusalReason ?? "Irregular time sampling is unsupported for STFT.",
      };
    }
  }

  const serializedTarget = serializeTargetScopeForPipeline(
    params.targetScope,
    preflight.discretization,
  );
  if (!serializedTarget.ok) {
    return {
      ok: false,
      code: "invalid_target_scope",
      message: serializedTarget.message,
    };
  }

  return {
    ok: true,
    spec: {
      path: params.path,
      ...(params.arrayName ? { array_name: params.arrayName } : {}),
      ...(params.tStartS !== null ? { t_start_s: params.tStartS } : {}),
      ...(params.tEndS !== null ? { t_end_s: params.tEndS } : {}),
      baseline: params.baseline,
      detrend: params.detrend,
      roi_crop_absorber: false,
      window: params.window,
      ...(params.windowParam !== undefined ? { window_param: params.windowParam } : {}),
      zero_pad_factor: params.zeroPadFactor,
      component: params.component,
      operation: "stft",
      stft_window_samples: params.stftWindowSamples,
      stft_hop_samples: params.stftHopSamples,
      ...(params.fMinHz !== null ? { f_min_hz: params.fMinHz } : {}),
      ...(params.fMaxHz !== null ? { f_max_hz: params.fMaxHz } : {}),
      compute_device: params.computeDevice,
      persist_to_results: false,
      ...(serializedTarget.roi_box ? { roi_box: [...serializedTarget.roi_box] as [number, number, number, number] } : {}),
      ...(serializedTarget.z_range ? { z_range: [...serializedTarget.z_range] as [number, number] } : {}),
      target_scope: serializedTarget.target_scope,
    },
  };
}

export interface StftComputeRunner {
  runPipeline(
    spec: TrajectoryPipelineSpec & { readonly target_scope?: TargetScopeWirePayload },
    options?: { readonly signal?: AbortSignal },
  ): Promise<TrajectoryPostprocessResult>;
}

export interface StftPublishedOutput {
  readonly cacheKey: string;
  readonly timesS: readonly number[];
  readonly frequenciesHz: readonly number[];
  readonly result: TrajectoryPostprocessResult;
  readonly appliedTargetScope: TargetScopeWirePayload;
}

export async function executeStftCompute(
  params: StftInstanceParams,
  preflight: StftPreflightInput,
  runner: StftComputeRunner,
  signal?: AbortSignal,
): Promise<StftPublishedOutput> {
  const built = buildStftSpec(params, preflight);
  if (!built.ok) {
    throw new Error(`${built.code}: ${built.message}`);
  }
  const result = await runner.runPipeline(built.spec, { signal });
  return {
    cacheKey: result.cache_key,
    timesS: result.stft_times_s,
    frequenciesHz: result.frequencies_hz,
    result,
    appliedTargetScope: built.spec.target_scope,
  };
}

export function generateStftPythonScript(
  params: StftInstanceParams,
  targetScopeWire: TargetScopeWirePayload,
): string {
  return [
    "# Reproducible Fullmag Spectrogram STFT script (SI units: s, Hz)",
    `TRAJECTORY_PATH = ${JSON.stringify(params.path)}`,
    `COMPONENT = ${JSON.stringify(params.component)}`,
    `BASELINE = ${JSON.stringify(params.baseline)}`,
    `DETREND = ${JSON.stringify(params.detrend)}`,
    `WINDOW = ${JSON.stringify(params.window)}`,
    `STFT_WINDOW_SAMPLES = ${params.stftWindowSamples}`,
    `STFT_HOP_SAMPLES = ${params.stftHopSamples}`,
    `ZERO_PAD_FACTOR = ${params.zeroPadFactor}`,
    `TARGET_SCOPE = ${JSON.stringify(targetScopeWire)}`,
    "",
  ].join("\n");
}
