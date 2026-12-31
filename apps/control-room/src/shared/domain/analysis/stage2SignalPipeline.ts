import type {
  AnalysisTargetScope,
  TargetCoordinateFrame,
  TargetDiscretizationKind,
  TargetWeightRule,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import type { TrajectoryTargetCatalogWire } from "@/shared/domain/analysis/targetScopeModel";
import type {
  TrajectoryBaseline,
  TrajectoryDetrend,
  TrajectoryWindow,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

/**
 * Shared Stage 2 pure signal-processing, irregular-sampling detection,
 * target-scope serialization, and FMR calibration classification utilities.
 *
 * Lives in `src/shared/domain/analysis/` so Stage 2 & Stage 3 Analyze modules
 * share exact numerical & contract semantics with zero cross-plugin imports.
 */

export function defaultWavevectorAngleDeg(gridShape?: readonly number[]): number {
  return gridShape?.[0] === 1 && gridShape[1] > 1 ? 90 : 0;
}

export function signalRangeProblem(
  input: {
    readonly tStartS?: unknown;
    readonly tEndS?: unknown;
    readonly fMinHz?: unknown;
    readonly fMaxHz?: unknown;
  },
  nyquistHz?: number,
): string | null {
  const { tStartS: start, tEndS: end, fMinHz: lo, fMaxHz: hi } = input;
  if ([start, end, lo, hi].some(v => v != null && !Number.isFinite(v))) return "Enter finite bounds.";
  if (typeof start === "number" && typeof end === "number" && start >= end) {
    return "End time must be later than start time.";
  }
  if ((typeof lo === "number" && lo < 0) || (typeof hi === "number" && hi <= 0) ||
      (typeof lo === "number" && typeof hi === "number" && lo >= hi)) {
    return "Choose a non-negative frequency band with maximum above minimum.";
  }
  if (nyquistHz && nyquistHz > 0 &&
      ((typeof lo === "number" && lo > nyquistHz) || (typeof hi === "number" && hi > nyquistHz))) {
    return `The recording supports frequencies up to ${Number((nyquistHz / 1e9).toPrecision(7))} GHz.`;
  }
  return null;
}

export function dispersionGridProblem(
  shape: readonly [number, number, number] | undefined,
  mode: string,
  angleDeg: number,
  spaceWindow: unknown,
): string | null {
  const angle = angleDeg * Math.PI / 180;
  const alongX = Math.abs(Math.sin(angle)) < 1e-5;
  const alongY = Math.abs(Math.cos(angle)) < 1e-5;
  const map = mode === "dispersion_3d";
  if (!map && (!Number.isFinite(angle) || (alongX && Math.cos(angle) < 0) ||
      (alongY && Math.sin(angle) < 0))) {
    return "Use 0° or 90° for a signed spectrum along a grid axis, or select a finite oblique angle.";
  }
  if (!shape) return null;
  const [nx, ny, nz] = shape;
  if (nx < 1 || ny < 1 || nz < 1) return "Choose non-empty index ranges inside the recorded grid.";
  if (nx === 1 && ny === 1) return "Select at least two cells along X or Y.";
  if (map && (nx === 1 || ny === 1)) return "S(kx, ky, f) requires multiple cells along both X and Y.";
  if (nx === 1 && !alongY) return "Select 90° for a grid sampled only along Y.";
  if (ny === 1 && !alongX) return "Select 0° for a grid sampled only along X.";
  if (spaceWindow === "hann" &&
      ((nx === 2 && (map || !alongY)) || (ny === 2 && (map || !alongX)))) {
    return "A two-cell Hann window is zero. Choose Hamming or Rectangular, or expand the region.";
  }
  return null;
}

/**
 * Lattice transformed by Space-Time FFT (unit strides, no absorber crop).
 * Index intervals crop the lattice. Physical bounds and sample masks only
 * change which cells contribute, leaving the sampled coordinates intact.
 */
export function effectiveSpaceTimeGridShape(
  gridShape: readonly [number, number, number] | undefined,
  scope: AnalysisTargetScope,
  catalog?: TrajectoryTargetCatalogWire | null,
): readonly [number, number, number] | undefined {
  if (catalog?.discretization === "fem_nodal") return undefined;
  let shape = gridShape;
  if (catalog?.discretization === "fdm_multilayer") {
    // The trajectory stores concatenated layers, each with its own native grid.
    if (scope.kind !== "ferromagnet" && scope.kind !== "region") return undefined;
    if (scope.kind === "ferromagnet" && !scope.objectId) return undefined;
    const regionOwners = scope.kind === "region"
      ? new Set(catalog.regions.filter((r) => r.region_id === scope.regionId).map((r) => r.object_id))
      : undefined;
    const layers = catalog.objects.filter((entry) =>
      (!scope.layerId || entry.layer_id === scope.layerId) &&
      (!scope.objectId || entry.object_id === scope.objectId) &&
      (!regionOwners || regionOwners.has(entry.object_id)));
    if (layers.length !== 1) return undefined;
    shape = layers[0]?.native_grid_shape ?? undefined;
  }
  if (!shape || shape.length !== 3 || !shape.every((n) => Number.isSafeInteger(n) && n > 0)) {
    return undefined;
  }
  if (scope.kind !== "spatial_roi" && scope.kind !== "custom_selection") return shape;

  const [nx, ny, nz] = shape;
  const [x0, x1, y0, y1] = scope.roiBox ?? [0, nx, 0, ny];
  const [z0, z1] = scope.zRange ?? [0, nz];
  if (![x0, x1, y0, y1, z0, z1].every((v) => Number.isSafeInteger(v) && v >= 0)) {
    return undefined;
  }
  // Match compute_spatial_roi: clip half-open intervals at the grid edge.
  const cropped = [Math.min(nx, x1) - x0, Math.min(ny, y1) - y0, Math.min(nz, z1) - z0] as const;
  return cropped.every((n) => n > 0) ? cropped : undefined;
}

export interface TimeSamplingUniformityReport {
  readonly status: "uniform" | "irregular" | "insufficient";
  readonly sampleCount: number;
  readonly dtMedianS: number;
  readonly dtMinS: number;
  readonly dtMaxS: number;
  readonly maxRelativeJitter: number;
  readonly nyquistHz: number;
  readonly nonMonotonicCount: number;
  readonly refusalReason: string | null;
}

/**
 * Inspects a timestamp sequence (in seconds) for uniform sampling required by
 * uniform-grid FFT, Space-Time FFT, and STFT methods (spec 36 §4, masterplan Stage 2).
 */
export function inspectTimeSamplingUniformity(
  timesS: readonly number[],
  relTol = 1e-3,
): TimeSamplingUniformityReport {
  if (timesS.length < 2) {
    return {
      status: "insufficient",
      sampleCount: timesS.length,
      dtMedianS: 0,
      dtMinS: 0,
      dtMaxS: 0,
      maxRelativeJitter: 0,
      nyquistHz: 0,
      nonMonotonicCount: 0,
      refusalReason: "At least 2 time samples are required to determine sampling interval dt.",
    };
  }

  const diffs: number[] = [];
  let nonMonotonicCount = 0;
  for (let i = 1; i < timesS.length; i += 1) {
    const tPrev = timesS[i - 1]!;
    const tCurr = timesS[i]!;
    if (!Number.isFinite(tPrev) || !Number.isFinite(tCurr)) {
      return {
        status: "irregular",
        sampleCount: timesS.length,
        dtMedianS: 0,
        dtMinS: 0,
        dtMaxS: 0,
        maxRelativeJitter: Number.POSITIVE_INFINITY,
        nyquistHz: 0,
        nonMonotonicCount: nonMonotonicCount + 1,
        refusalReason: "Timestamp axis contains non-finite values; uniform spectral transforms cannot run.",
      };
    }
    const dt = tCurr - tPrev;
    if (dt <= 0) {
      nonMonotonicCount += 1;
    }
    diffs.push(dt);
  }

  const sorted = [...diffs].sort((a, b) => a - b);
  const dtMinS = sorted[0]!;
  const dtMaxS = sorted[sorted.length - 1]!;
  const mid = Math.floor(sorted.length / 2);
  const dtMedianS =
    sorted.length % 2 === 1
      ? sorted[mid]!
      : 0.5 * (sorted[mid - 1]! + sorted[mid]!);

  if (nonMonotonicCount > 0 || dtMedianS <= 0) {
    return {
      status: "irregular",
      sampleCount: timesS.length,
      dtMedianS,
      dtMinS,
      dtMaxS,
      maxRelativeJitter: Number.POSITIVE_INFINITY,
      nyquistHz: 0,
      nonMonotonicCount,
      refusalReason:
        "Timestamps are not strictly increasing (duplicate or non-monotonic time steps detected).",
    };
  }

  let maxRelativeJitter = 0;
  for (const dt of diffs) {
    const rel = Math.abs(dt - dtMedianS) / dtMedianS;
    if (rel > maxRelativeJitter) {
      maxRelativeJitter = rel;
    }
  }

  if (maxRelativeJitter > relTol) {
    return {
      status: "irregular",
      sampleCount: timesS.length,
      dtMedianS,
      dtMinS,
      dtMaxS,
      maxRelativeJitter,
      nyquistHz: 0,
      nonMonotonicCount: 0,
      refusalReason: `Irregular time sampling detected (max relative step jitter ${(maxRelativeJitter * 100).toFixed(2)}% exceeds ${(relTol * 100).toFixed(2)}% tolerance). Uniform FFT/STFT requires uniformly sampled data or an explicit non-uniform method.`,
    };
  }

  return {
    status: "uniform",
    sampleCount: timesS.length,
    dtMedianS,
    dtMinS,
    dtMaxS,
    maxRelativeJitter,
    nyquistHz: 0.5 / dtMedianS,
    nonMonotonicCount: 0,
    refusalReason: null,
  };
}

function besselI0(x: number): number {
  let sum = 1.0;
  let term = 1.0;
  const halfX = 0.5 * x;
  for (let k = 1; k <= 20; k += 1) {
    term *= (halfX / k) * (halfX / k);
    sum += term;
    if (term < 1e-15 * sum) break;
  }
  return sum;
}

/**
 * Evaluates a standard spectral window of length `n` matching backend conventions.
 */
export function evaluateWindowWeights(
  n: number,
  window: TrajectoryWindow,
  param?: number,
): Float64Array {
  const out = new Float64Array(n);
  if (n === 0) return out;
  if (n === 1 || window === "rect") {
    out.fill(1.0);
    return out;
  }
  const denom = n - 1;
  const twoPi = 2 * Math.PI;
  switch (window) {
    case "hann":
      for (let i = 0; i < n; i += 1) {
        out[i] = 0.5 * (1 - Math.cos((twoPi * i) / denom));
      }
      return out;
    case "hamming":
      for (let i = 0; i < n; i += 1) {
        out[i] = 0.54 - 0.46 * Math.cos((twoPi * i) / denom);
      }
      return out;
    case "blackman_harris":
      for (let i = 0; i < n; i += 1) {
        const p = (twoPi * i) / denom;
        out[i] =
          0.35875 -
          0.48829 * Math.cos(p) +
          0.14128 * Math.cos(2 * p) -
          0.01168 * Math.cos(3 * p);
      }
      return out;
    case "flattop":
      for (let i = 0; i < n; i += 1) {
        const p = (twoPi * i) / denom;
        out[i] =
          0.21557895 -
          0.41663158 * Math.cos(p) +
          0.277263158 * Math.cos(2 * p) -
          0.083578947 * Math.cos(3 * p) +
          0.006947368 * Math.cos(4 * p);
      }
      return out;
    case "kaiser": {
      const beta = param !== undefined && Number.isFinite(param) && param >= 0 ? param : 6.0;
      const invI0 = 1.0 / besselI0(beta);
      for (let i = 0; i < n; i += 1) {
        const r = (2 * i) / denom - 1;
        const arg = beta * Math.sqrt(Math.max(0, 1 - r * r));
        out[i] = besselI0(arg) * invI0;
      }
      return out;
    }
    case "tukey": {
      const alpha =
        param !== undefined && Number.isFinite(param)
          ? Math.min(1, Math.max(0, param))
          : 0.5;
      if (alpha <= 0) {
        out.fill(1.0);
        return out;
      }
      const edge = 0.5 * alpha * denom;
      for (let i = 0; i < n; i += 1) {
        if (i < edge) {
          out[i] = 0.5 * (1 + Math.cos(Math.PI * (i / edge - 1)));
        } else if (i > denom - edge) {
          out[i] = 0.5 * (1 + Math.cos(Math.PI * ((i - (denom - edge)) / edge)));
        } else {
          out[i] = 1.0;
        }
      }
      return out;
    }
  }
}

export interface TimeSeriesPreprocessInput {
  readonly timesS: readonly number[];
  readonly values: readonly number[];
  readonly tStartS?: number | null;
  readonly tEndS?: number | null;
  readonly baseline?: TrajectoryBaseline;
  readonly detrend?: TrajectoryDetrend;
  readonly window?: TrajectoryWindow;
  readonly windowParam?: number;
  readonly referenceBaselineValue?: number;
}

export interface TimeSeriesPreprocessOutput {
  readonly timesS: readonly number[];
  readonly values: readonly number[];
  readonly originalIndices: readonly number[];
  readonly windowCoherentGain: number;
}

/**
 * Applies time-window slicing, baseline removal, detrending, and optional windowing
 * while preserving exact SI time coordinates and original row indices.
 */
export function preprocessTimeSeries(
  input: TimeSeriesPreprocessInput,
): TimeSeriesPreprocessOutput {
  const n = Math.min(input.timesS.length, input.values.length);
  const slicedT: number[] = [];
  const slicedV: number[] = [];
  const originalIndices: number[] = [];

  for (let i = 0; i < n; i += 1) {
    const t = input.timesS[i]!;
    const v = input.values[i]!;
    if (!Number.isFinite(t) || !Number.isFinite(v)) continue;
    if (input.tStartS != null && Number.isFinite(input.tStartS) && t < input.tStartS) continue;
    if (input.tEndS != null && Number.isFinite(input.tEndS) && t > input.tEndS) continue;
    slicedT.push(t);
    slicedV.push(v);
    originalIndices.push(i);
  }

  const m = slicedV.length;
  if (m === 0) {
    return { timesS: [], values: [], originalIndices: [], windowCoherentGain: 1 };
  }

  const baseline = input.baseline ?? "raw";
  const work = [...slicedV];

  if (baseline === "initial" || baseline === "initial_and_mean") {
    const v0 = work[0]!;
    for (let i = 0; i < m; i += 1) work[i] = work[i]! - v0;
  } else if (baseline === "reference_m0" && input.referenceBaselineValue !== undefined) {
    const ref = input.referenceBaselineValue;
    for (let i = 0; i < m; i += 1) work[i] = work[i]! - ref;
  }

  if (baseline === "mean" || baseline === "initial_and_mean") {
    let sum = 0;
    for (let i = 0; i < m; i += 1) sum += work[i]!;
    const mean = sum / m;
    for (let i = 0; i < m; i += 1) work[i] = work[i]! - mean;
  }

  const detrend = input.detrend ?? "none";
  if (detrend === "mean") {
    let sum = 0;
    for (let i = 0; i < m; i += 1) sum += work[i]!;
    const mean = sum / m;
    for (let i = 0; i < m; i += 1) work[i] = work[i]! - mean;
  } else if (detrend === "linear" && m >= 2) {
    let sumT = 0;
    let sumY = 0;
    for (let i = 0; i < m; i += 1) {
      sumT += slicedT[i]!;
      sumY += work[i]!;
    }
    const meanT = sumT / m;
    const meanY = sumY / m;
    let num = 0;
    let den = 0;
    for (let i = 0; i < m; i += 1) {
      const dt = slicedT[i]! - meanT;
      num += dt * (work[i]! - meanY);
      den += dt * dt;
    }
    const slope = den > 0 ? num / den : 0;
    const intercept = meanY - slope * meanT;
    for (let i = 0; i < m; i += 1) {
      work[i] = work[i]! - (slope * slicedT[i]! + intercept);
    }
  }

  let coherentGain = 1;
  if (input.window && input.window !== "rect") {
    const weights = evaluateWindowWeights(m, input.window, input.windowParam);
    let wSum = 0;
    for (let i = 0; i < m; i += 1) {
      wSum += weights[i]!;
      work[i] = work[i]! * weights[i]!;
    }
    coherentGain = wSum / m;
  }

  return {
    timesS: slicedT,
    values: work,
    originalIndices,
    windowCoherentGain: coherentGain,
  };
}

export interface TargetScopeWirePayload {
  readonly kind:
    | "entire_magnetic_domain"
    | "all_recorded_samples"
    | "ferromagnet"
    | "region"
    | "custom_selection";
  readonly object_id?: string;
  readonly region_id?: string;
  readonly layer_id?: string;
  readonly physical_roi_m?: {
    readonly min_m: readonly [number, number, number];
    readonly max_m: readonly [number, number, number];
    readonly coordinate_frame?: TargetCoordinateFrame;
    readonly reference_object_id?: string;
  };
  readonly coordinate_frame?: TargetCoordinateFrame;
  readonly topology_fingerprint?: string;
  readonly weight_rule?: TargetWeightRule;
  readonly custom_indices?: readonly number[];
}

export interface SerializedTargetScopeResult {
  readonly ok: true;
  readonly target_scope: TargetScopeWirePayload;
  readonly roi_box?: readonly [number, number, number, number];
  readonly z_range?: readonly [number, number];
}

export interface SerializedTargetScopeError {
  readonly ok: false;
  readonly code:
    | "fem_index_roi_unsupported"
    | "invalid_physical_roi"
    | "missing_topology_fingerprint"
    | "empty_custom_selection";
  readonly message: string;
}

/**
 * Maps frontend `AnalysisTargetScope` onto canonical Stage 1D backend `target_scope`
 * wire format (aligned with `@backend-target` #15), enforcing Carbon #3 fail-closed
 * rejection of index-based `roi_box` / `z_range` on `fem_nodal` trajectories.
 */
export function serializeTargetScopeForPipeline(
  scope: AnalysisTargetScope,
  discretization: TargetDiscretizationKind = "fdm",
  catalog?: TrajectoryTargetCatalogWire | null,
): SerializedTargetScopeResult | SerializedTargetScopeError {
  const isFem = discretization === "fem_nodal";

  const validatePhysicalBox = (
    minM: readonly [number, number, number],
    maxM: readonly [number, number, number],
  ): string | null => {
    for (let axis = 0; axis < 3; axis += 1) {
      const lo = minM[axis]!;
      const hi = maxM[axis]!;
      if (!Number.isFinite(lo) || !Number.isFinite(hi) || lo >= hi) {
        return `Physical ROI bounds must be finite with min_m < max_m along axis ${axis}.`;
      }
    }
    return null;
  };

  switch (scope.kind) {
    case "entire_domain":
    case "entire_magnetic_domain": {
      if (scope.physicalRoiM) {
        const err = validatePhysicalBox(scope.physicalRoiM.minM, scope.physicalRoiM.maxM);
        if (err) return { ok: false, code: "invalid_physical_roi", message: err };
      }
      return {
        ok: true,
        target_scope: {
          kind: "entire_magnetic_domain",
          ...(scope.physicalRoiM
            ? {
                physical_roi_m: {
                  min_m: scope.physicalRoiM.minM,
                  max_m: scope.physicalRoiM.maxM,
                  coordinate_frame:
                    scope.physicalRoiM.coordinateFrame ??
                    scope.coordinateFrame ??
                    "world_cartesian_m",
                  ...(scope.physicalRoiM.referenceObjectId
                    ? { reference_object_id: scope.physicalRoiM.referenceObjectId }
                    : {}),
                },
              }
            : {}),
          ...(scope.coordinateFrame ? { coordinate_frame: scope.coordinateFrame } : {}),
          ...(scope.topologyFingerprint ? { topology_fingerprint: scope.topologyFingerprint } : {}),
          ...(scope.weightRule ? { weight_rule: scope.weightRule } : {}),
        },
      };
    }

    case "all_recorded_samples":
      return {
        ok: true,
        target_scope: {
          kind: "all_recorded_samples",
          ...(scope.weightRule ? { weight_rule: scope.weightRule } : {}),
        },
      };

    case "ferromagnet": {
      if (scope.physicalRoiM) {
        const err = validatePhysicalBox(scope.physicalRoiM.minM, scope.physicalRoiM.maxM);
        if (err) return { ok: false, code: "invalid_physical_roi", message: err };
      }
      return {
        ok: true,
        target_scope: {
          kind: "ferromagnet",
          object_id: scope.objectId,
          ...(scope.layerId ? { layer_id: scope.layerId } : {}),
          ...(scope.physicalRoiM
            ? {
                physical_roi_m: {
                  min_m: scope.physicalRoiM.minM,
                  max_m: scope.physicalRoiM.maxM,
                  coordinate_frame:
                    scope.physicalRoiM.coordinateFrame ??
                    scope.coordinateFrame ??
                    "world_cartesian_m",
                  ...(scope.physicalRoiM.referenceObjectId
                    ? { reference_object_id: scope.physicalRoiM.referenceObjectId }
                    : {}),
                },
              }
            : {}),
          ...(scope.coordinateFrame ? { coordinate_frame: scope.coordinateFrame } : {}),
          ...(scope.topologyFingerprint ? { topology_fingerprint: scope.topologyFingerprint } : {}),
          ...(scope.weightRule ? { weight_rule: scope.weightRule } : {}),
        },
      };
    }

    case "region": {
      if (scope.physicalRoiM) {
        const err = validatePhysicalBox(scope.physicalRoiM.minM, scope.physicalRoiM.maxM);
        if (err) return { ok: false, code: "invalid_physical_roi", message: err };
      }
      return {
        ok: true,
        target_scope: {
          kind: "region",
          region_id: scope.regionId,
          ...(scope.objectId ? { object_id: scope.objectId } : {}),
          ...(scope.layerId ? { layer_id: scope.layerId } : {}),
          ...(scope.physicalRoiM
            ? {
                physical_roi_m: {
                  min_m: scope.physicalRoiM.minM,
                  max_m: scope.physicalRoiM.maxM,
                  coordinate_frame:
                    scope.physicalRoiM.coordinateFrame ??
                    scope.coordinateFrame ??
                    "world_cartesian_m",
                  ...(scope.physicalRoiM.referenceObjectId
                    ? { reference_object_id: scope.physicalRoiM.referenceObjectId }
                    : {}),
                },
              }
            : {}),
          ...(scope.coordinateFrame ? { coordinate_frame: scope.coordinateFrame } : {}),
          ...(scope.topologyFingerprint ? { topology_fingerprint: scope.topologyFingerprint } : {}),
          ...(scope.weightRule ? { weight_rule: scope.weightRule } : {}),
        },
      };
    }

    case "spatial_roi":
      if (isFem) {
        return {
          ok: false,
          code: "fem_index_roi_unsupported",
          message:
            "Index-based spatial ROI / z-slice is unsupported on FEM nodal meshes; specify a physical ROI box in meters.",
        };
      }
      return {
        ok: true,
        target_scope: {
          kind: catalog?.has_verified_magnetic_domain === false ? "all_recorded_samples" : "entire_magnetic_domain",
          ...(scope.topologyFingerprint ? { topology_fingerprint: scope.topologyFingerprint } : {}),
          ...(scope.weightRule ? { weight_rule: scope.weightRule } : {}),
        },
        roi_box: scope.roiBox,
        ...(scope.zRange ? { z_range: scope.zRange } : {}),
      };

    case "physical_box": {
      const err = validatePhysicalBox(scope.minM, scope.maxM);
      if (err) return { ok: false, code: "invalid_physical_roi", message: err };
      return {
        ok: true,
        target_scope: {
          kind: "entire_magnetic_domain",
          physical_roi_m: {
            min_m: scope.minM,
            max_m: scope.maxM,
            coordinate_frame: scope.coordinateFrame ?? "world_cartesian_m",
            ...(scope.referenceObjectId
              ? { reference_object_id: scope.referenceObjectId }
              : {}),
          },
          coordinate_frame: scope.coordinateFrame ?? "world_cartesian_m",
          ...(scope.topologyFingerprint ? { topology_fingerprint: scope.topologyFingerprint } : {}),
          ...(scope.weightRule ? { weight_rule: scope.weightRule } : {}),
        },
      };
    }

    case "custom_selection": {
      if (isFem && (scope.roiBox != null || scope.zRange != null)) {
        return {
          ok: false,
          code: "fem_index_roi_unsupported",
          message:
            "Index-based roi_box/z_range is unsupported on FEM nodal meshes; use physical_roi_m or custom_indices.",
        };
      }
      const indices = scope.customIndices ?? scope.nodeIndices;
      if (indices && indices.length === 0) {
        return {
          ok: false,
          code: "empty_custom_selection",
          message: "Custom selection must include at least one cell or node index.",
        };
      }
      if (indices && indices.length > 0 && !scope.topologyFingerprint) {
        return {
          ok: false,
          code: "missing_topology_fingerprint",
          message:
            "Custom index selection requires a verified topology_fingerprint matching the target mesh/grid.",
        };
      }
      const physBox =
        scope.physicalRoiM ??
        (scope.minM && scope.maxM
          ? {
              minM: scope.minM,
              maxM: scope.maxM,
              coordinateFrame: scope.coordinateFrame ?? "world_cartesian_m",
              referenceObjectId: scope.referenceObjectId,
            }
          : null);
      if (physBox) {
        const err = validatePhysicalBox(physBox.minM, physBox.maxM);
        if (err) return { ok: false, code: "invalid_physical_roi", message: err };
      }
      return {
        ok: true,
        target_scope: {
          kind: "custom_selection",
          ...(scope.objectId ? { object_id: scope.objectId } : {}),
          ...(scope.regionId ? { region_id: scope.regionId } : {}),
          ...(scope.layerId ? { layer_id: scope.layerId } : {}),
          ...(physBox
            ? {
                physical_roi_m: {
                  min_m: physBox.minM,
                  max_m: physBox.maxM,
                  coordinate_frame: physBox.coordinateFrame ?? "world_cartesian_m",
                  ...(physBox.referenceObjectId
                    ? { reference_object_id: physBox.referenceObjectId }
                    : {}),
                },
              }
            : {}),
          ...(scope.coordinateFrame ? { coordinate_frame: scope.coordinateFrame } : {}),
          ...(scope.topologyFingerprint ? { topology_fingerprint: scope.topologyFingerprint } : {}),
          ...(scope.weightRule ? { weight_rule: scope.weightRule } : {}),
          ...(indices ? { custom_indices: indices } : {}),
        },
        ...(scope.roiBox ? { roi_box: scope.roiBox } : {}),
        ...(scope.zRange ? { z_range: scope.zRange } : {}),
      };
    }
  }
}

export type FmrSpectrumCalibrationKind = "calibrated_susceptibility" | "raw_fft_power";

export interface FmrSpectrumCalibrationClassification {
  readonly kind: FmrSpectrumCalibrationKind;
  readonly quantityLabel: string;
  readonly unitLabel: string;
  readonly calibrated: boolean;
  readonly warning: string | null;
}

/**
 * Distinguishes calibrated dynamic susceptibility `χ(f)` responses from raw uncalibrated
 * FFT spectra strictly by metadata (spec 36 §4, masterplan Stage 2).
 */
export function classifyFmrSpectrumOrigin(metadata: {
  readonly spectrumQuantity?: string | null;
  readonly psdUnit?: string | null;
  readonly calibratedSusceptibility?: boolean;
  readonly excitationFieldAmplitudeT?: number | null;
  readonly sourceKind?: "response_sweep" | "temporal_fft" | "eigen_spectrum" | "imported" | null;
}): FmrSpectrumCalibrationClassification {
  const qty = (metadata.spectrumQuantity ?? "").toLowerCase();
  const hasCalibrationFlag = metadata.calibratedSusceptibility === true;
  const hasValidExcitationNorm =
    metadata.excitationFieldAmplitudeT != null &&
    Number.isFinite(metadata.excitationFieldAmplitudeT) &&
    metadata.excitationFieldAmplitudeT > 0;

  if (
    hasCalibrationFlag ||
    metadata.sourceKind === "response_sweep" ||
    (qty.includes("susceptibility") && hasValidExcitationNorm) ||
    (qty.includes("chi") && hasValidExcitationNorm)
  ) {
    return {
      kind: "calibrated_susceptibility",
      quantityLabel: "Calibrated dynamic susceptibility χ(f)",
      unitLabel: metadata.psdUnit || "1",
      calibrated: true,
      warning: null,
    };
  }

  return {
    kind: "raw_fft_power",
    quantityLabel: "Uncalibrated FFT spectrum (raw PSD / amplitude)",
    unitLabel: metadata.psdUnit || "arb. u.",
    calibrated: false,
    warning:
      "Raw temporal FFT spectrum without excitation-field normalization. Peak frequencies and FWHM linewidths remain physical, but amplitudes are NOT calibrated susceptibility χ(f).",
  };
}
