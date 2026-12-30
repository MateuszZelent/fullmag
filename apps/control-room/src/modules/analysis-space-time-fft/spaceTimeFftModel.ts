import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisTargetScope,
  type TargetDiscretizationKind,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  defaultWavevectorAngleDeg,
  effectiveSpaceTimeGridShape,
  inspectTimeSamplingUniformity,
  serializeTargetScopeForPipeline,
  type TargetScopeWirePayload,
} from "@/shared/domain/analysis/stage2SignalPipeline";
import type { TrajectoryTargetCatalogWire } from "@/shared/domain/analysis/targetScopeModel";
import type {
  TrajectoryBaseline,
  TrajectoryComponent,
  TrajectoryComputeDevice,
  TrajectoryDetrend,
  TrajectoryFoldAgg,
  TrajectoryOrthAvgMode,
  TrajectoryPipelineSpec,
  TrajectoryPostprocessResult,
  TrajectoryWindow,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

/**
 * Pure per-instance domain model for `Space-Time FFT` (`analysis.space-time-fft`),
 * migrating `dispersion_1d` (S(k, f)) and `dispersion_3d` (S(kx, ky, f)) out of
 * monolithic `analysis-postprocess` (spec 36 §4, masterplan Stage 2).
 */

export type SpaceTimeFftMode = "dispersion_1d" | "dispersion_3d";

export interface SpaceTimeFftInstanceParams {
  readonly mode: SpaceTimeFftMode;
  readonly path: string;
  readonly arrayName?: string;
  readonly tStartS: number | null;
  readonly tEndS: number | null;
  readonly component: TrajectoryComponent;
  readonly baseline: TrajectoryBaseline;
  readonly detrend: TrajectoryDetrend;
  readonly window: TrajectoryWindow;
  readonly windowParam?: number;
  readonly zeroPadFactor: 1 | 2 | 4;
  readonly spaceWindow: TrajectoryWindow;
  readonly spaceWindowParam?: number;
  readonly kZeroPadFactor: 1 | 2 | 4;
  /** Omit to use the first sampled in-plane axis of the selected target. */
  readonly axisAngleDeg?: number;
  readonly orthAvgMode: TrajectoryOrthAvgMode;
  readonly foldPeriodM: number | null;
  readonly foldAgg: TrajectoryFoldAgg;
  readonly focusFrequencyHz: number | null;
  readonly fMinHz: number | null;
  readonly fMaxHz: number | null;
  readonly targetScope: AnalysisTargetScope;
  readonly computeDevice: TrajectoryComputeDevice;
}

export const DEFAULT_SPACE_TIME_FFT_PARAMS: Readonly<SpaceTimeFftInstanceParams> = Object.freeze({
  mode: "dispersion_1d",
  path: "",
  tStartS: null,
  tEndS: null,
  component: "mz",
  baseline: "initial",
  detrend: "none",
  window: "hann",
  zeroPadFactor: 2,
  spaceWindow: "hann",
  kZeroPadFactor: 2,
  orthAvgMode: "coherent_magnetization",
  foldPeriodM: null,
  foldAgg: "sum",
  focusFrequencyHz: null,
  fMinHz: null,
  fMaxHz: null,
  targetScope: ENTIRE_DOMAIN_TARGET_SCOPE,
  computeDevice: "auto",
});

export interface SpaceTimeFftPreflightInput {
  readonly discretization: TargetDiscretizationKind;
  readonly gridShape: readonly [number, number, number];
  readonly targetCatalog?: TrajectoryTargetCatalogWire | null;
  readonly timeSamplesS?: readonly number[];
  readonly uniformSamplingHint?: boolean;
}

export type SpaceTimeFftSpecBuildResult =
  | {
      readonly ok: true;
      readonly spec: TrajectoryPipelineSpec & { readonly target_scope: TargetScopeWirePayload };
      readonly effectiveGridShape: readonly [number, number, number];
      readonly outputKind: "dsf_1d" | "dsf_3d";
    }
  | {
      readonly ok: false;
      readonly code:
        | "missing_trajectory_path"
        | "fem_nodal_unsupported"
        | "irregular_time_sampling"
        | "insufficient_spatial_axes"
        | "invalid_target_scope"
        | "invalid_wavevector_angle"
        | "invalid_time_window";
      readonly message: string;
    };

/**
 * Validates all scientific & structural preconditions and builds the wire
 * `TrajectoryPipelineSpec` + `target_scope` for `Space-Time FFT`.
 */
export function buildSpaceTimeFftSpec(
  params: SpaceTimeFftInstanceParams,
  preflight: SpaceTimeFftPreflightInput,
): SpaceTimeFftSpecBuildResult {
  if (!params.path.trim()) {
    return {
      ok: false,
      code: "missing_trajectory_path",
      message: "Select a spatial trajectory (.zarr / .h5) before running Space-Time FFT.",
    };
  }
  if (preflight.discretization === "fem_nodal" || preflight.discretization === "sample_only") {
    return {
      ok: false,
      code: "fem_nodal_unsupported",
      message:
        "Regular-grid Space-Time FFT requires an FDM / FDM Multilayer spatial grid; FEM nodal trajectories require FEM wavevector projection.",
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

  // Enforce uniform time sampling before running regular-grid temporal+spatial FFT.
  if (preflight.uniformSamplingHint === false) {
    return {
      ok: false,
      code: "irregular_time_sampling",
      message:
        "Trajectory timestamps are non-uniform. Space-Time FFT requires uniform time sampling.",
    };
  }
  if (preflight.timeSamplesS && preflight.timeSamplesS.length > 0) {
    const uniformity = inspectTimeSamplingUniformity(preflight.timeSamplesS);
    if (uniformity.status !== "uniform") {
      return {
        ok: false,
        code: "irregular_time_sampling",
        message: uniformity.refusalReason ?? "Non-uniform time sampling is unsupported for Space-Time FFT.",
      };
    }
  }

  const grid = effectiveSpaceTimeGridShape(preflight.gridShape, params.targetScope, preflight.targetCatalog);
  if (!grid || (preflight.discretization === "fdm_multilayer" &&
      preflight.targetCatalog?.discretization !== "fdm_multilayer")) {
    return {
      ok: false,
      code: "invalid_target_scope",
      message: preflight.discretization === "fdm_multilayer"
        ? "Select one ferromagnet or region with a verified native layer grid."
        : "Select non-empty integer ROI and Z intervals that overlap the trajectory grid.",
    };
  }
  const [nx, ny] = grid;
  const activeInPlaneAxes = (nx > 1 ? 1 : 0) + (ny > 1 ? 1 : 0);
  if (params.mode === "dispersion_3d" && activeInPlaneAxes < 2) {
    return {
      ok: false,
      code: "insufficient_spatial_axes",
      message:
        "3D Space-Time FFT S(kx, ky, f) requires at least two spatial axes with > 1 cell (nx > 1 and ny > 1).",
    };
  }
  if (params.mode === "dispersion_1d" && activeInPlaneAxes < 1) {
    return {
      ok: false,
      code: "insufficient_spatial_axes",
      message: "1D Space-Time FFT S(k, f) requires at least one spatial axis with > 1 cell.",
    };
  }

  const axisAngleDeg = params.axisAngleDeg ?? defaultWavevectorAngleDeg(grid);
  if (params.mode === "dispersion_1d") {
    const angle = (axisAngleDeg * Math.PI) / 180;
    // The native cardinal-axis FFT uses increasing coordinates. A reversed
    // cardinal direction would silently report the opposite sign of k.
    const alongX = Math.abs(Math.sin(angle)) < 1e-5;
    const alongY = Math.abs(Math.cos(angle)) < 1e-5;
    if (!Number.isFinite(angle) || (alongX && Math.cos(angle) < 0) || (alongY && Math.sin(angle) < 0) ||
        (nx === 1 && !alongY) || (ny === 1 && !alongX)) {
      return {
        ok: false,
        code: "invalid_wavevector_angle",
        message: nx === 1 ? "Select 90° for a grid sampled only along Y."
          : ny === 1 ? "Select 0° for a grid sampled only along X."
          : "Use 0° or 90° for a signed spectrum along a grid axis, or select a finite oblique angle.",
      };
    }
  }

  const serializedTarget = serializeTargetScopeForPipeline(
    params.targetScope,
    preflight.discretization,
    preflight.targetCatalog,
  );
  if (!serializedTarget.ok) {
    return {
      ok: false,
      code: "invalid_target_scope",
      message: serializedTarget.message,
    };
  }

  const spec: TrajectoryPipelineSpec & { readonly target_scope: TargetScopeWirePayload } = {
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
    space_window: params.spaceWindow,
    ...(params.spaceWindowParam !== undefined ? { space_window_param: params.spaceWindowParam } : {}),
    k_zero_pad_factor: params.kZeroPadFactor,
    component: params.component,
    operation: params.mode,
    axis_angle_deg: axisAngleDeg,
    orth_avg_mode: params.orthAvgMode,
    ...(params.foldPeriodM !== null && params.foldPeriodM > 0
      ? { fold_period_m: params.foldPeriodM, fold_agg: params.foldAgg }
      : {}),
    ...(params.focusFrequencyHz !== null ? { focus_frequency_hz: params.focusFrequencyHz } : {}),
    ...(params.fMinHz !== null ? { f_min_hz: params.fMinHz } : {}),
    ...(params.fMaxHz !== null ? { f_max_hz: params.fMaxHz } : {}),
    compute_device: params.computeDevice,
    persist_to_results: false,
    ...(serializedTarget.roi_box ? { roi_box: [...serializedTarget.roi_box] as [number, number, number, number] } : {}),
    ...(serializedTarget.z_range ? { z_range: [...serializedTarget.z_range] as [number, number] } : {}),
    target_scope: serializedTarget.target_scope,
  };

  return {
    ok: true,
    spec,
    effectiveGridShape: grid,
    outputKind: params.mode === "dispersion_3d" ? "dsf_3d" : "dsf_1d",
  };
}

export function assertSpaceTimeResultGrid(
  result: TrajectoryPostprocessResult,
  expected: readonly [number, number, number],
): void {
  const actual = result.effective_grid_shape;
  if (actual && (actual.length !== 3 || expected.some((n, axis) => actual[axis] !== n))) {
    throw new Error("The returned FFT grid does not match the selected layer and ROI.");
  }
}

export interface SpaceTimeFftComputeRunner {
  runPipeline(
    spec: TrajectoryPipelineSpec & { readonly target_scope?: TargetScopeWirePayload },
    options?: { readonly signal?: AbortSignal },
  ): Promise<TrajectoryPostprocessResult>;
}

export interface SpaceTimeFftPublishedOutput {
  readonly outputKind: "dsf_1d" | "dsf_3d";
  readonly cacheKey: string;
  readonly frequenciesHz: readonly number[];
  readonly k1AxisRadPerM: readonly number[];
  readonly k2AxisRadPerM: readonly number[];
  readonly hasTwoWavevectorAxes: boolean;
  readonly result: TrajectoryPostprocessResult;
  readonly appliedTargetScope: TargetScopeWirePayload;
}

/**
 * Executes Space-Time FFT strictly on explicit user Compute (0 implicit calls).
 */
export async function executeSpaceTimeFftCompute(
  params: SpaceTimeFftInstanceParams,
  preflight: SpaceTimeFftPreflightInput,
  runner: SpaceTimeFftComputeRunner,
  signal?: AbortSignal,
): Promise<SpaceTimeFftPublishedOutput> {
  const built = buildSpaceTimeFftSpec(params, preflight);
  if (!built.ok) {
    throw new Error(`${built.code}: ${built.message}`);
  }
  const result = await runner.runPipeline(built.spec, { signal });
  assertSpaceTimeResultGrid(result, built.effectiveGridShape);
  return {
    outputKind: built.outputKind,
    cacheKey: result.cache_key,
    frequenciesHz: result.frequencies_hz,
    k1AxisRadPerM: result.k_axis_rad_per_m,
    k2AxisRadPerM: result.k2_axis_rad_per_m,
    hasTwoWavevectorAxes: built.outputKind === "dsf_3d" && result.k2_axis_rad_per_m.length > 1,
    result,
    appliedTargetScope: built.spec.target_scope,
  };
}

export function generateSpaceTimeFftPythonScript(
  params: SpaceTimeFftInstanceParams,
  targetScopeWire: TargetScopeWirePayload,
): string {
  return [
    "# Reproducible Fullmag Space-Time FFT script (SI units: s, Hz, rad/m)",
    `OPERATION = ${JSON.stringify(params.mode)}`,
    `TRAJECTORY_PATH = ${JSON.stringify(params.path)}`,
    `COMPONENT = ${JSON.stringify(params.component)}`,
    `BASELINE = ${JSON.stringify(params.baseline)}`,
    `DETREND = ${JSON.stringify(params.detrend)}`,
    `TIME_WINDOW = ${JSON.stringify(params.window)}`,
    `SPACE_WINDOW = ${JSON.stringify(params.spaceWindow)}`,
    `ZERO_PAD_FACTOR = ${params.zeroPadFactor}`,
    `K_ZERO_PAD_FACTOR = ${params.kZeroPadFactor}`,
    `AXIS_ANGLE_DEG = ${params.axisAngleDeg ?? "None"}`,
    `TARGET_SCOPE = ${JSON.stringify(targetScopeWire)}`,
    `COMPUTE_DEVICE = ${JSON.stringify(params.computeDevice)}`,
    "",
  ].join("\n");
}
