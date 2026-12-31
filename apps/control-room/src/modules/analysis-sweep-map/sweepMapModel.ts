import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisTargetScope,
  type TargetDiscretizationKind,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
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
 * Pure domain model for `Run on multiple sources` & `Parameter Sweep Map`
 * (`analysis.sweep-map`), migrated from Folder Batch in monolithic `analysis-postprocess`
 * (spec 36 §4, masterplan Stage 2).
 *
 * Handles every Stage 2 edge case explicitly and fail-closed:
 * - Per-item stable `itemId`, shared params, and per-item overrides round-tripped cleanly.
 * - Duplicate parameter values preserved without overwriting (flagged in diagnostics).
 * - Mixed compatible SI units normalized canonically; incompatible dimensions refused.
 * - Missing / failed items emit explicit gap rows without shifting remaining coordinates.
 * - Cancellation stops remaining work without corrupting committed state.
 * - Synthetic fallback previews (`isSynthetic` / `synthetic_fallback`) strictly blocked
 *   from comparison, fitting, validation, export, and pinned references.
 */

export interface SweepSharedParams {
  readonly component: TrajectoryComponent;
  readonly baseline: TrajectoryBaseline;
  readonly detrend: TrajectoryDetrend;
  readonly window: TrajectoryWindow;
  readonly zeroPadFactor: 1 | 2 | 4;
  readonly tStartS: number | null;
  readonly tEndS: number | null;
  readonly targetScope: AnalysisTargetScope;
  readonly computeDevice: TrajectoryComputeDevice;
}

export const DEFAULT_SWEEP_SHARED_PARAMS: Readonly<SweepSharedParams> = Object.freeze({
  component: "mz",
  baseline: "initial",
  detrend: "none",
  window: "hann",
  zeroPadFactor: 2,
  tStartS: null,
  tEndS: null,
  targetScope: ENTIRE_DOMAIN_TARGET_SCOPE,
  computeDevice: "auto",
});

export type SweepItemParamOverrides = Partial<
  Pick<
    SweepSharedParams,
    "component" | "baseline" | "detrend" | "window" | "zeroPadFactor" | "tStartS" | "tEndS" | "targetScope"
  >
>;

export interface SweepSourceMemberInput {
  readonly itemId: string;
  readonly sourceId: string;
  readonly path: string;
  readonly label: string;
  readonly discretization?: TargetDiscretizationKind;
  readonly parameterValue: number | null;
  readonly parameterUnit: string;
  readonly included?: boolean;
  readonly overrides?: SweepItemParamOverrides;
}

export interface SweepMapInstanceConfig {
  readonly sweepParameterName: string;
  readonly sharedParams: SweepSharedParams;
  readonly items: readonly SweepSourceMemberInput[];
}

export interface NormalizedSweepUnit {
  readonly dimension: "magnetic_field" | "length" | "time" | "frequency" | "temperature" | "angle" | "dimensionless";
  readonly siUnit: string;
  readonly toSiFactor: number;
}

const KNOWN_SWEEP_UNITS: Readonly<Record<string, NormalizedSweepUnit>> = {
  T: { dimension: "magnetic_field", siUnit: "T", toSiFactor: 1 },
  mT: { dimension: "magnetic_field", siUnit: "T", toSiFactor: 1e-3 },
  uT: { dimension: "magnetic_field", siUnit: "T", toSiFactor: 1e-6 },
  "µT": { dimension: "magnetic_field", siUnit: "T", toSiFactor: 1e-6 },
  Oe: { dimension: "magnetic_field", siUnit: "T", toSiFactor: 1e-4 },
  kOe: { dimension: "magnetic_field", siUnit: "T", toSiFactor: 0.1 },
  m: { dimension: "length", siUnit: "m", toSiFactor: 1 },
  mm: { dimension: "length", siUnit: "m", toSiFactor: 1e-3 },
  um: { dimension: "length", siUnit: "m", toSiFactor: 1e-6 },
  "µm": { dimension: "length", siUnit: "m", toSiFactor: 1e-6 },
  nm: { dimension: "length", siUnit: "m", toSiFactor: 1e-9 },
  s: { dimension: "time", siUnit: "s", toSiFactor: 1 },
  ms: { dimension: "time", siUnit: "s", toSiFactor: 1e-3 },
  us: { dimension: "time", siUnit: "s", toSiFactor: 1e-6 },
  ns: { dimension: "time", siUnit: "s", toSiFactor: 1e-9 },
  ps: { dimension: "time", siUnit: "s", toSiFactor: 1e-12 },
  Hz: { dimension: "frequency", siUnit: "Hz", toSiFactor: 1 },
  kHz: { dimension: "frequency", siUnit: "Hz", toSiFactor: 1e3 },
  MHz: { dimension: "frequency", siUnit: "Hz", toSiFactor: 1e6 },
  GHz: { dimension: "frequency", siUnit: "Hz", toSiFactor: 1e9 },
  K: { dimension: "temperature", siUnit: "K", toSiFactor: 1 },
  rad: { dimension: "angle", siUnit: "rad", toSiFactor: 1 },
  deg: { dimension: "angle", siUnit: "rad", toSiFactor: Math.PI / 180 },
  "1": { dimension: "dimensionless", siUnit: "1", toSiFactor: 1 },
  "": { dimension: "dimensionless", siUnit: "1", toSiFactor: 1 },
};

export function resolveSweepUnit(unit: string): NormalizedSweepUnit | null {
  const trimmed = unit.trim();
  return KNOWN_SWEEP_UNITS[trimmed] ?? null;
}

export interface SweepMemberExecutionRow {
  readonly itemId: string;
  readonly sourceId: string;
  readonly path: string;
  readonly label: string;
  readonly originalParameterValue: number | null;
  readonly originalParameterUnit: string;
  readonly parameterValueSi: number | null;
  readonly status: "ready" | "missing" | "failed" | "cancelled";
  readonly isGap: boolean;
  readonly isSynthetic: boolean;
  readonly errorReason: string | null;
  readonly effectiveParams: SweepSharedParams;
  readonly appliedTargetScope: TargetScopeWirePayload | null;
  readonly frequenciesHz: readonly number[];
  readonly psd: readonly number[];
  readonly peakFrequencyHz: number | null;
}

export interface SweepMapRunResult {
  readonly ok: boolean;
  readonly blockedReason: string | null;
  readonly sweepParameterName: string;
  readonly canonicalUnitSi: string;
  readonly rows: readonly SweepMemberExecutionRow[];
  readonly frequencyAxisHz: readonly number[];
  /** Row-major `[rows.length, frequencyAxisHz.length]` map; gap/missing/failed rows hold `NaN`. */
  readonly matrixValues: Float64Array;
  readonly shape: readonly [number, number];
  readonly duplicateParameterValuesSi: readonly number[];
  readonly gapItemIds: readonly string[];
  readonly cancelled: boolean;
  readonly containsSyntheticPreview: boolean;
  readonly allowedForComparisonOrExport: boolean;
  readonly warnings: readonly string[];
}

export interface SweepBatchRunner {
  runPipeline(
    spec: TrajectoryPipelineSpec & { readonly target_scope?: TargetScopeWirePayload },
    options?: { readonly signal?: AbortSignal },
  ): Promise<TrajectoryPostprocessResult>;
}

export function resolveEffectiveMemberParams(
  shared: SweepSharedParams,
  overrides?: SweepItemParamOverrides,
): SweepSharedParams {
  if (!overrides) return shared;
  return {
    ...shared,
    ...overrides,
  };
}

/**
 * Executes `Run on multiple sources` and assembles a `Parameter Sweep Map` with
 * canonical SI unit conversion, duplicate detection, explicit gap preservation,
 * cancellation handling, and synthetic-preview quarantine.
 */
export async function executeMultiSourceSweepMap(
  config: SweepMapInstanceConfig,
  runner: SweepBatchRunner,
  options: { readonly signal?: AbortSignal } = {},
): Promise<SweepMapRunResult> {
  const activeItems = config.items.filter((item) => item.included !== false);
  const warnings: string[] = [];

  if (activeItems.length === 0) {
    return {
      ok: false,
      blockedReason: "Select at least one source item to run Parameter Sweep Map.",
      sweepParameterName: config.sweepParameterName,
      canonicalUnitSi: "1",
      rows: [],
      frequencyAxisHz: [],
      matrixValues: new Float64Array(0),
      shape: [0, 0],
      duplicateParameterValuesSi: [],
      gapItemIds: [],
      cancelled: false,
      containsSyntheticPreview: false,
      allowedForComparisonOrExport: false,
      warnings,
    };
  }

  // 1. Validate & harmonize units across all items BEFORE running any compute!
  let canonicalDimension: NormalizedSweepUnit["dimension"] | null = null;
  let canonicalUnitSi = "1";
  const resolvedUnits = new Map<string, NormalizedSweepUnit>();
  const distinctOriginalUnits = new Set<string>();

  for (const item of activeItems) {
    const u = resolveSweepUnit(item.parameterUnit);
    if (!u) {
      return {
        ok: false,
        blockedReason: `Item "${item.itemId}" declares unrecognized parameter unit "${item.parameterUnit}".`,
        sweepParameterName: config.sweepParameterName,
        canonicalUnitSi: "1",
        rows: [],
        frequencyAxisHz: [],
        matrixValues: new Float64Array(0),
        shape: [0, 0],
        duplicateParameterValuesSi: [],
        gapItemIds: [],
        cancelled: false,
        containsSyntheticPreview: false,
        allowedForComparisonOrExport: false,
        warnings,
      };
    }
    if (canonicalDimension === null) {
      canonicalDimension = u.dimension;
      canonicalUnitSi = u.siUnit;
    } else if (u.dimension !== canonicalDimension) {
      return {
        ok: false,
        blockedReason: `Incompatible parameter units across sweep series: "${item.parameterUnit}" (${u.dimension}) cannot be combined with ${canonicalDimension} (${canonicalUnitSi}).`,
        sweepParameterName: config.sweepParameterName,
        canonicalUnitSi,
        rows: [],
        frequencyAxisHz: [],
        matrixValues: new Float64Array(0),
        shape: [0, 0],
        duplicateParameterValuesSi: [],
        gapItemIds: [],
        cancelled: false,
        containsSyntheticPreview: false,
        allowedForComparisonOrExport: false,
        warnings,
      };
    }
    distinctOriginalUnits.add(item.parameterUnit.trim());
    resolvedUnits.set(item.itemId, u);
  }

  if (distinctOriginalUnits.size > 1) {
    warnings.push(
      `Mixed compatible units (${Array.from(distinctOriginalUnits).join(", ")}) were normalized to SI unit "${canonicalUnitSi}".`,
    );
  }

  // 2. Detect duplicate SI parameter values without dropping or merging any item.
  const seenValues = new Map<string, number>();
  const duplicateSet = new Set<number>();
  for (const item of activeItems) {
    if (item.parameterValue !== null && Number.isFinite(item.parameterValue)) {
      const valSi = item.parameterValue * resolvedUnits.get(item.itemId)!.toSiFactor;
      const key = valSi.toPrecision(12);
      const count = (seenValues.get(key) ?? 0) + 1;
      seenValues.set(key, count);
      if (count > 1) duplicateSet.add(valSi);
    }
  }
  const duplicateParameterValuesSi = Array.from(duplicateSet);
  if (duplicateParameterValuesSi.length > 0) {
    warnings.push(
      `Duplicate parameter value(s) detected (${duplicateParameterValuesSi.length}); all items are preserved independently by itemId.`,
    );
  }

  // 3. Execute each item sequentially / cooperatively respecting AbortSignal,
  // preserving exact coordinate order and emitting explicit gap rows on missing/failed items.
  const rows: SweepMemberExecutionRow[] = [];
  let cancelled = false;
  let containsSyntheticPreview = false;

  for (const item of activeItems) {
    const unitInfo = resolvedUnits.get(item.itemId)!;
    const paramValueSi =
      item.parameterValue !== null && Number.isFinite(item.parameterValue)
        ? item.parameterValue * unitInfo.toSiFactor
        : null;
    const effectiveParams = resolveEffectiveMemberParams(config.sharedParams, item.overrides);

    if (options.signal?.aborted) {
      cancelled = true;
      rows.push({
        itemId: item.itemId,
        sourceId: item.sourceId,
        path: item.path,
        label: item.label,
        originalParameterValue: item.parameterValue,
        originalParameterUnit: item.parameterUnit,
        parameterValueSi: paramValueSi,
        status: "cancelled",
        isGap: true,
        isSynthetic: false,
        errorReason: "Cancelled by user.",
        effectiveParams,
        appliedTargetScope: null,
        frequenciesHz: [],
        psd: [],
        peakFrequencyHz: null,
      });
      continue;
    }

    if (!item.path.trim()) {
      rows.push({
        itemId: item.itemId,
        sourceId: item.sourceId,
        path: item.path,
        label: item.label,
        originalParameterValue: item.parameterValue,
        originalParameterUnit: item.parameterUnit,
        parameterValueSi: paramValueSi,
        status: "missing",
        isGap: true,
        isSynthetic: false,
        errorReason: "Series item file path is missing.",
        effectiveParams,
        appliedTargetScope: null,
        frequenciesHz: [],
        psd: [],
        peakFrequencyHz: null,
      });
      continue;
    }

    const serializedTarget = serializeTargetScopeForPipeline(
      effectiveParams.targetScope,
      item.discretization ?? "fdm",
    );
    if (!serializedTarget.ok) {
      rows.push({
        itemId: item.itemId,
        sourceId: item.sourceId,
        path: item.path,
        label: item.label,
        originalParameterValue: item.parameterValue,
        originalParameterUnit: item.parameterUnit,
        parameterValueSi: paramValueSi,
        status: "failed",
        isGap: true,
        isSynthetic: false,
        errorReason: serializedTarget.message,
        effectiveParams,
        appliedTargetScope: null,
        frequenciesHz: [],
        psd: [],
        peakFrequencyHz: null,
      });
      continue;
    }

    try {
      const result = await runner.runPipeline(
        {
          path: item.path,
          ...(effectiveParams.tStartS !== null ? { t_start_s: effectiveParams.tStartS } : {}),
          ...(effectiveParams.tEndS !== null ? { t_end_s: effectiveParams.tEndS } : {}),
          baseline: effectiveParams.baseline,
          detrend: effectiveParams.detrend,
          roi_crop_absorber: false,
          window: effectiveParams.window,
          zero_pad_factor: effectiveParams.zeroPadFactor,
          component: effectiveParams.component,
          operation: "temporal_fft",
          compute_device: effectiveParams.computeDevice,
          persist_to_results: false,
          ...(serializedTarget.roi_box
            ? { roi_box: [...serializedTarget.roi_box] as [number, number, number, number] }
            : {}),
          ...(serializedTarget.z_range
            ? { z_range: [...serializedTarget.z_range] as [number, number] }
            : {}),
          target_scope: serializedTarget.target_scope,
        },
        { signal: options.signal },
      );

      const isSynthetic = result.synthetic_fallback === true;
      if (isSynthetic) {
        containsSyntheticPreview = true;
      }

      rows.push({
        itemId: item.itemId,
        sourceId: item.sourceId,
        path: item.path,
        label: item.label,
        originalParameterValue: item.parameterValue,
        originalParameterUnit: item.parameterUnit,
        parameterValueSi: paramValueSi,
        status: "ready",
        isGap: false,
        isSynthetic,
        errorReason: null,
        effectiveParams,
        appliedTargetScope: serializedTarget.target_scope,
        frequenciesHz: result.frequencies_hz,
        psd: result.psd,
        peakFrequencyHz: result.peaks[0]?.frequency_hz ?? null,
      });
    } catch (error) {
      const aborted =
        options.signal?.aborted ||
        (error instanceof Error && error.name === "AbortError");
      if (aborted) cancelled = true;
      rows.push({
        itemId: item.itemId,
        sourceId: item.sourceId,
        path: item.path,
        label: item.label,
        originalParameterValue: item.parameterValue,
        originalParameterUnit: item.parameterUnit,
        parameterValueSi: paramValueSi,
        status: aborted ? "cancelled" : "failed",
        isGap: true,
        isSynthetic: false,
        errorReason: error instanceof Error ? error.message : String(error),
        effectiveParams,
        appliedTargetScope: serializedTarget.target_scope,
        frequenciesHz: [],
        psd: [],
        peakFrequencyHz: null,
      });
    }
  }

  // 4. Assemble common frequency grid & row-major matrix keeping explicit NaN rows for gaps.
  let frequencyAxisHz: readonly number[] = [];
  for (const row of rows) {
    if (!row.isGap && row.frequenciesHz.length > frequencyAxisHz.length) {
      frequencyAxisHz = row.frequenciesHz;
    }
  }
  const nRows = rows.length;
  const nCols = frequencyAxisHz.length;
  const matrixValues = new Float64Array(nRows * nCols);
  matrixValues.fill(Number.NaN);

  for (let r = 0; r < nRows; r += 1) {
    const row = rows[r]!;
    if (row.isGap || row.psd.length === 0 || nCols === 0) continue;
    const len = Math.min(nCols, row.psd.length);
    for (let c = 0; c < len; c += 1) {
      matrixValues[r * nCols + c] = row.psd[c]!;
    }
  }

  const gapItemIds = rows.filter((r) => r.isGap).map((r) => r.itemId);
  if (gapItemIds.length > 0) {
    warnings.push(
      `${gapItemIds.length} series item(s) missing/failed/cancelled; rendered as explicit gaps without shifting remaining coordinates.`,
    );
  }
  if (containsSyntheticPreview) {
    warnings.push(
      "Synthetic preview rows detected (synthetic_fallback). Excluded from Comparison, fitting, validation, export, and pinned references.",
    );
  }

  return {
    ok: true,
    blockedReason: null,
    sweepParameterName: config.sweepParameterName,
    canonicalUnitSi,
    rows,
    frequencyAxisHz,
    matrixValues,
    shape: [nRows, nCols],
    duplicateParameterValuesSi,
    gapItemIds,
    cancelled,
    containsSyntheticPreview,
    allowedForComparisonOrExport: !containsSyntheticPreview && !cancelled && rows.some((r) => !r.isGap),
    warnings,
  };
}

/**
 * Serializes & restores `SweepMapInstanceConfig` cleanly preserving every item's
 * stable `itemId`, shared settings, and individual per-item overrides (masterplan Stage 2).
 */
export function serializeSweepMapConfig(
  config: SweepMapInstanceConfig,
): Readonly<Record<string, unknown>> {
  return {
    schema_version: "analysis.sweep-map.config.v1",
    sweep_parameter_name: config.sweepParameterName,
    shared_params: { ...config.sharedParams },
    items: config.items.map((item) => ({
      item_id: item.itemId,
      source_id: item.sourceId,
      path: item.path,
      label: item.label,
      ...(item.discretization ? { discretization: item.discretization } : {}),
      parameter_value: item.parameterValue,
      parameter_unit: item.parameterUnit,
      included: item.included !== false,
      ...(item.overrides ? { overrides: { ...item.overrides } } : {}),
    })),
  };
}

export function deserializeSweepMapConfig(
  raw: Readonly<Record<string, unknown>>,
): SweepMapInstanceConfig {
  const sweepParameterName =
    typeof raw.sweep_parameter_name === "string" ? raw.sweep_parameter_name : "B_ext";
  const sharedRaw =
    raw.shared_params && typeof raw.shared_params === "object"
      ? (raw.shared_params as Partial<SweepSharedParams>)
      : {};
  const sharedParams: SweepSharedParams = {
    ...DEFAULT_SWEEP_SHARED_PARAMS,
    ...sharedRaw,
  };
  const itemsRaw = Array.isArray(raw.items) ? raw.items : [];
  const items: SweepSourceMemberInput[] = itemsRaw
    .filter((entry): entry is Record<string, unknown> => Boolean(entry) && typeof entry === "object")
    .map((entry, idx) => ({
      itemId: typeof entry.item_id === "string" && entry.item_id.trim() ? entry.item_id : `item-${idx}`,
      sourceId: typeof entry.source_id === "string" ? entry.source_id : "",
      path: typeof entry.path === "string" ? entry.path : "",
      label: typeof entry.label === "string" ? entry.label : `Item ${idx + 1}`,
      ...(typeof entry.discretization === "string"
        ? { discretization: entry.discretization as TargetDiscretizationKind }
        : {}),
      parameterValue: typeof entry.parameter_value === "number" ? entry.parameter_value : null,
      parameterUnit: typeof entry.parameter_unit === "string" ? entry.parameter_unit : "1",
      included: entry.included !== false,
      ...(entry.overrides && typeof entry.overrides === "object"
        ? { overrides: { ...(entry.overrides as SweepItemParamOverrides) } }
        : {}),
    }));
  return { sweepParameterName, sharedParams, items };
}
