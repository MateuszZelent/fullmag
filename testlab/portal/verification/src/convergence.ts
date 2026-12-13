import type {
  DraftCriteriaEvalItem,
  ExecutionStatusKind,
  FemGpuExecutionReceiptV1,
  FidelityCheckRecord,
  FidelityStatusKind,
  PhysicsVerdictKind,
  ResolvedSolverSpec,
  ScenarioAssertion,
  SolverExecutionSpec,
  StageProvenanceRecord,
  Verdict,
} from "@testlab/contracts";
import { evaluateNumericClose, extractMicromagneticEnergyScaleInUnit } from "./index.js";

export interface ParsedSeriesTable {
  readonly xKey: string;
  readonly xLabel: string;
  readonly xUnit: string;
  readonly xValues: readonly number[];
  readonly columns: Record<string, readonly number[]>;
  readonly units: Record<string, string>;
}

export interface SeriesComparisonOptions {
  readonly atol?: number | null;
  readonly rtol?: number | null;
  readonly maxPoints?: number;
}

export interface SeriesComparisonOutput {
  readonly xValues: readonly number[];
  readonly baselineY: readonly number[];
  readonly candidateY: readonly number[];
  readonly deltaValues: readonly number[];
  readonly maxAbsError: number;
  readonly l2Error: number;
  readonly relL2Error: number | null;
  readonly rmsError: number;
  readonly toleranceBudgetPct: number | null;
  readonly passed: boolean | null;
  readonly worstIndex: number | null;
  readonly fullPointCount: number;
}

export interface ConvergenceInputPoint {
  readonly paramValue: number;
  readonly error: number;
}

export interface ConvergenceOrderOutput {
  readonly observedOrderP: number | null;
  readonly segmentOrders: readonly number[];
  readonly plateauDetected: boolean;
}

const CANONICAL_COLUMN_MAP: Record<string, { key: string; defaultUnit: string }> = {
  t: { key: "time_s", defaultUnit: "s" },
  time: { key: "time_s", defaultUnit: "s" },
  time_s: { key: "time_s", defaultUnit: "s" },
  mx: { key: "mx", defaultUnit: "1" },
  my: { key: "my", defaultUnit: "1" },
  mz: { key: "mz", defaultUnit: "1" },
  m_norm: { key: "m_norm", defaultUnit: "1" },
  e_exch: { key: "e_ex", defaultUnit: "J" },
  e_ex: { key: "e_ex", defaultUnit: "J" },
  e_demag: { key: "e_demag", defaultUnit: "J" },
  e_zeeman: { key: "e_ext", defaultUnit: "J" },
  e_ext: { key: "e_ext", defaultUnit: "J" },
  e_drive: { key: "e_drive", defaultUnit: "J" },
  e_anis: { key: "e_anis", defaultUnit: "J" },
  e_ani: { key: "e_anis", defaultUnit: "J" },
  e_dmi: { key: "e_dmi", defaultUnit: "J" },
  e_total: { key: "e_total", defaultUnit: "J" },
};

function normalizeColumnHeader(rawHeader: string): { key: string; unit: string } {
  const trimmed = rawHeader.trim().replace(/^#\s*/, "");
  const unitMatch = trimmed.match(/^(.+?)\s*\(([^)]*)\)\s*$/);
  const baseRaw = (unitMatch?.[1] ?? trimmed).trim();
  const parsedUnit = (unitMatch?.[2] ?? "").trim();
  const lower = baseRaw.toLowerCase().replace(/[^a-z0-9_]+/g, "_").replace(/^_|_$/g, "");
  const mapped = CANONICAL_COLUMN_MAP[lower];
  if (mapped) {
    return {
      key: mapped.key,
      unit: parsedUnit || mapped.defaultUnit,
    };
  }
  return {
    key: lower || "col",
    unit: parsedUnit || "1",
  };
}

/**
 * Parses MuMax3 tab-separated `table.txt` into canonical SI columns.
 * Maps `E_zeeman` -> `e_ext` (while also preserving `e_zeeman` alias) matching
 * Fullmag's `compare_fdm_fem_mumax3_sinc_layer.py`.
 */
export function parseMumaxTableText(raw: string): ParsedSeriesTable | null {
  const lines = raw
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);
  if (lines.length < 2) return null;

  const headerLine = lines[0]!;
  if (!headerLine.startsWith("#")) return null;
  const rawHeaders = headerLine.replace(/^#\s*/, "").split(/\t+/);
  if (rawHeaders.length < 2) return null;

  const colDefs: Array<{ key: string; unit: string }> = [];
  const seen = new Map<string, number>();
  for (const h of rawHeaders) {
    const norm = normalizeColumnHeader(h);
    const count = seen.get(norm.key) ?? 0;
    seen.set(norm.key, count + 1);
    const finalKey = count === 0 ? norm.key : `${norm.key}__dup${count}`;
    colDefs.push({ key: finalKey, unit: norm.unit });
  }

  const arrays: Record<string, number[]> = {};
  const units: Record<string, string> = {};
  for (const def of colDefs) {
    arrays[def.key] = [];
    units[def.key] = def.unit;
  }

  for (let i = 1; i < lines.length; i += 1) {
    const line = lines[i]!;
    if (line.startsWith("#")) continue;
    const parts = line.split(/\s+/);
    if (parts.length !== colDefs.length) return null;
    const rowNums = parts.map(Number);
    if (!rowNums.every(Number.isFinite)) return null;
    for (let c = 0; c < colDefs.length; c += 1) {
      arrays[colDefs[c]!.key]!.push(rowNums[c]!);
    }
  }

  const xDef = colDefs[0]!;
  const xValues = arrays[xDef.key] ?? [];
  if (xValues.length === 0) return null;

  // Derive |<m>| if mx/my/mz present and m_norm absent
  if (!arrays.m_norm && arrays.mx && arrays.my && arrays.mz) {
    arrays.m_norm = arrays.mx.map((mx, idx) =>
      Math.hypot(mx, arrays.my![idx]!, arrays.mz![idx]!),
    );
    units.m_norm = "1";
  }

  return {
    xKey: xDef.key,
    xLabel: xDef.key === "time_s" ? "t" : xDef.key,
    xUnit: xDef.unit || "s",
    xValues,
    columns: arrays,
    units,
  };
}

/**
 * Parses Fullmag CSV scalar tables (`scalars.csv` / `table.csv`) into canonical SI columns.
 */
export function parseFullmagScalarsCsv(raw: string): ParsedSeriesTable | null {
  const lines = raw
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0 && !l.startsWith("#"));
  if (lines.length < 2) return null;

  const rawHeaders = lines[0]!.split(",").map((s) => s.trim());
  if (rawHeaders.length < 2) return null;

  const colDefs = rawHeaders.map((h) => normalizeColumnHeader(h));
  const arrays: Record<string, number[]> = {};
  const units: Record<string, string> = {};
  for (const def of colDefs) {
    if (!arrays[def.key]) {
      arrays[def.key] = [];
      units[def.key] = def.unit;
    }
  }

  for (let i = 1; i < lines.length; i += 1) {
    const parts = lines[i]!.split(",");
    if (parts.length !== colDefs.length || parts.some((value) => !value.trim())) return null;
    const parsed = parts.map(Number);
    if (!parsed.every(Number.isFinite)) return null;
    for (let c = 0; c < colDefs.length; c += 1) {
      arrays[colDefs[c]!.key]!.push(parsed[c]!);
    }
  }

  const xKey = arrays.time_s && arrays.time_s.length > 0 ? "time_s" : colDefs[0]!.key;
  const xValues = arrays[xKey] ?? [];
  if (xValues.length === 0) return null;

  if (!arrays.m_norm && arrays.mx && arrays.my && arrays.mz) {
    arrays.m_norm = arrays.mx.map((mx, idx) =>
      Math.hypot(mx, arrays.my![idx]!, arrays.mz![idx]!),
    );
    units.m_norm = "1";
  }

  return {
    xKey,
    xLabel: xKey === "time_s" ? "t" : xKey,
    xUnit: units[xKey] || "s",
    xValues,
    columns: arrays,
    units,
  };
}

/**
 * Parses `series.json`, `scalars.csv`, `table.csv`, or MuMax3 `table.txt`.
 */
export function parseSeriesArtifact(raw: string, filename: string): ParsedSeriesTable | null {
  const lower = filename.toLowerCase();
  if (lower.endsWith(".json")) {
    try {
      const obj = JSON.parse(raw) as Record<string, unknown>;
      if (!obj || typeof obj !== "object") return null;
      const xRaw =
        Array.isArray(obj.x_values)
          ? obj.x_values
          : Array.isArray(obj.x)
            ? obj.x
            : Array.isArray(obj.time_s)
              ? obj.time_s
              : Array.isArray(obj.t)
                ? obj.t
                : null;
      if (!xRaw || xRaw.length === 0) return null;
      if (!xRaw.every(Number.isFinite)) return null;
      const xValues: number[] = xRaw;

      const columns: Record<string, number[]> = {};
      const units: Record<string, string> = {};
      const rawUnits =
        obj.units && typeof obj.units === "object"
          ? (obj.units as Record<string, unknown>)
          : {};

      const addChannel = (key: string, values: unknown, explicitUnit?: unknown) => {
        if (!Array.isArray(values) || values.length !== xValues.length || !values.every(Number.isFinite)) return;
        const unit = explicitUnit ?? rawUnits[key];
        columns[key] = values;
        units[key] = typeof unit === "string" && unit.trim() ? unit.trim() : CANONICAL_COLUMN_MAP[key]?.defaultUnit ?? "1";
      };
      // Accept channel objects, arrays under channels/series, and legacy flat arrays.
      if (obj.channels && typeof obj.channels === "object" && !Array.isArray(obj.channels)) {
        for (const [k, ch] of Object.entries(obj.channels)) {
          if (Array.isArray(ch)) addChannel(k, ch);
          else if (ch && typeof ch === "object") {
            const { values, unit } = ch as { values?: unknown; unit?: unknown };
            addChannel(k, values, unit);
          }
        }
      }
      const seriesMap = obj.series && typeof obj.series === "object" && !Array.isArray(obj.series)
        ? obj.series : obj;
      for (const [k, v] of Object.entries(seriesMap)) {
        if (["x_values", "x", "units", "series", "channels", "stage_boundaries"].includes(k) ||
            v === xRaw || Object.hasOwn(columns, k)) continue;
        addChannel(k, v);
      }

      if (Object.keys(columns).length === 0) return null;
      const axis = (key: string, alias: string, fallback: string) => {
        const values = [obj[key], obj[alias]].filter(v => v !== undefined);
        const value = values[0] ?? fallback;
        if (typeof value !== "string" || !value.trim() || values.some(v => v !== value)) return null;
        return value.trim();
      };
      const xKey = axis("x_key", "xKey", "time_s");
      const xLabel = axis("x_label", "xLabel", "t");
      const xUnit = axis("x_unit", "xUnit", "s");
      if (!xKey || !xLabel || !xUnit) return null;
      return {
        xKey,
        xLabel,
        xUnit,
        xValues,
        columns,
        units,
      };
    } catch {
      return null;
    }
  }
  if (lower.endsWith(".csv")) {
    return parseFullmagScalarsCsv(raw);
  }
  if (lower.endsWith(".txt") || lower.endsWith(".tsv")) {
    return parseMumaxTableText(raw);
  }
  return parseFullmagScalarsCsv(raw) ?? parseMumaxTableText(raw);
}

function interpolateLinear(
  xs: readonly number[],
  ys: readonly number[],
  targetX: number,
): number {
  const n = xs.length;
  if (n === 0) return Number.NaN;
  if (n === 1) return ys[0]!;
  if (targetX <= xs[0]!) return ys[0]!;
  if (targetX >= xs[n - 1]!) return ys[n - 1]!;

  // Binary search for bracket [lo, hi]
  let lo = 0;
  let hi = n - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (xs[mid]! <= targetX) {
      lo = mid;
    } else {
      hi = mid;
    }
  }
  const x0 = xs[lo]!;
  const x1 = xs[hi]!;
  const y0 = ys[lo]!;
  const y1 = ys[hi]!;
  const span = x1 - x0;
  if (span <= 0) return y0;
  const frac = (targetX - x0) / span;
  return y0 + frac * (y1 - y0);
}

function validSamples({ x, y }: { readonly x: readonly number[]; readonly y: readonly number[] }): boolean {
  return x.length > 0 && x.length === y.length && y.every(Number.isFinite) &&
    x.every((v, i) => Number.isFinite(v) && (!i || v > x[i - 1]!));
}

/**
 * Compare on every knot of both piecewise-linear curves inside the common
 * domain. A fine-grid extremum may occur between consecutive reference times.
 */
export function alignAndCompareSeries(
  baseline: { readonly x: readonly number[]; readonly y: readonly number[] },
  candidate: { readonly x: readonly number[]; readonly y: readonly number[] },
  options: SeriesComparisonOptions = {},
): SeriesComparisonOutput | null {
  const base = baseline;
  const cand = candidate;
  if (!validSamples(base) || !validSamples(cand)) return null;
  const atol = options.atol ?? null;
  const rtol = options.rtol ?? 0;
  if ((atol !== null && (!Number.isFinite(atol) || atol < 0)) || !Number.isFinite(rtol) || rtol < 0) return null;
  const domainStart = Math.max(base.x[0]!, cand.x[0]!);
  const domainEnd = Math.min(base.x.at(-1)!, cand.x.at(-1)!);
  const scalar = base.x.length === 1 && cand.x.length === 1;
  if (domainEnd < domainStart || (!scalar && domainEnd === domainStart)) return null;

  // Linear merge preserves physically distinct times even below 1e-18 s.
  const fullXGrid: number[] = [];
  let iBase = 0;
  let iCand = 0;
  while (iBase < base.x.length || iCand < cand.x.length) {
    const x = Math.min(base.x[iBase] ?? Infinity, cand.x[iCand] ?? Infinity);
    if (x > domainEnd) break;
    if (x >= domainStart) fullXGrid.push(x);
    if (x === base.x[iBase]) iBase++;
    if (x === cand.x[iCand]) iCand++;
  }

  const fullBaselineY: number[] = [];
  const fullCandidateY: number[] = [];
  const fullDeltaValues: number[] = [];

  let maxAbsError = 0;
  let worstIndex: number | null = null;
  let l2Error = 0;
  let baseL2 = 0;
  let maxBudgetRatio: number | null = null;
  let passed: boolean | null = atol === null ? null : true;

  for (let i = 0; i < fullXGrid.length; i += 1) {
    const x = fullXGrid[i]!;
    const by = interpolateLinear(base.x, base.y, x);
    const cy = interpolateLinear(cand.x, cand.y, x);
    const delta = cy - by;
    if (!Number.isFinite(delta)) return null;
    const absErr = Math.abs(delta);
    fullBaselineY.push(by);
    fullCandidateY.push(cy);
    fullDeltaValues.push(delta);

    if (worstIndex === null || absErr > maxAbsError) {
      maxAbsError = absErr;
      worstIndex = i;
    }
    l2Error = Math.hypot(l2Error, absErr);
    baseL2 = Math.hypot(baseL2, by);

    if (atol !== null) {
      const allowed = atol + rtol * Math.abs(by);
      if (!Number.isFinite(allowed)) return null;
      if (absErr > allowed) {
        passed = false;
      }
      if (allowed > 0) {
        const ratio = absErr / allowed;
        if (maxBudgetRatio === null || ratio > maxBudgetRatio) {
          maxBudgetRatio = ratio;
        }
      } else if (absErr > 0) {
        maxBudgetRatio = Infinity;
      }
    }
  }

  if (!Number.isFinite(l2Error) || !Number.isFinite(baseL2)) return null;
  const relL2Error = baseL2 > 0 && Number.isFinite(l2Error / baseL2) ? l2Error / baseL2 : null;
  const rmsError = l2Error / Math.sqrt(fullXGrid.length);
  const toleranceBudgetPct = maxBudgetRatio !== null && Number.isFinite(maxBudgetRatio * 1000)
    ? Math.round(maxBudgetRatio * 1000) / 10 : null;

  // Downsample only the chart display arrays if the full grid exceeds maxPoints
  const maxPoints = Math.max(2, Math.floor(options.maxPoints ?? 400));
  let xValues: number[] = fullXGrid;
  let baselineY: number[] = fullBaselineY;
  let candidateY: number[] = fullCandidateY;
  let deltaValues: number[] = fullDeltaValues;

  if (fullXGrid.length > maxPoints) {
    const sampledIndices: number[] = [];
    const step = (fullXGrid.length - 1) / (maxPoints - 1);
    for (let i = 0; i < maxPoints; i += 1) {
      sampledIndices.push(Math.round(i * step));
    }
    if (
      worstIndex !== null &&
      worstIndex > 0 &&
      worstIndex < fullXGrid.length - 1 &&
      !sampledIndices.includes(worstIndex) &&
      sampledIndices.length >= 3
    ) {
      let bestSlot = 1;
      let bestDist = Infinity;
      for (let s = 1; s < sampledIndices.length - 1; s += 1) {
        const dist = Math.abs(sampledIndices[s]! - worstIndex);
        if (dist < bestDist) {
          bestDist = dist;
          bestSlot = s;
        }
      }
      sampledIndices[bestSlot] = worstIndex;
      sampledIndices.sort((a, b) => a - b);
    }
    xValues = sampledIndices.map((idx) => fullXGrid[idx]!);
    baselineY = sampledIndices.map((idx) => fullBaselineY[idx]!);
    candidateY = sampledIndices.map((idx) => fullCandidateY[idx]!);
    deltaValues = sampledIndices.map((idx) => fullDeltaValues[idx]!);
  }

  return {
    xValues,
    baselineY,
    candidateY,
    deltaValues,
    maxAbsError,
    l2Error,
    relL2Error,
    rmsError,
    toleranceBudgetPct,
    passed,
    worstIndex,
    fullPointCount: fullXGrid.length,
  };
}

/**
 * Fit log(error) against log(step) with one median per resolution.
 * Exact zeros are valid observations, but they have no logarithm.
 */
export function computeObservedConvergenceOrder(
  points: readonly ConvergenceInputPoint[],
): ConvergenceOrderOutput {
  const repeats = new Map<number, number[]>();
  for (const { paramValue, error } of points) {
    if (!Number.isFinite(paramValue) || paramValue <= 0 || !Number.isFinite(error) || error < 0) continue;
    const values = repeats.get(paramValue) ?? [];
    values.push(error);
    repeats.set(paramValue, values);
  }
  const resolutions = [...repeats].sort(([a], [b]) => b - a).map(([step, values]) => {
    values.sort((a, b) => a - b);
    const mid = Math.floor(values.length / 2);
    const lower = values[Math.floor((values.length - 1) / 2)]!;
    const error = lower + (values[mid]! - lower) / 2;
    return { x: Math.log(step), y: error > 0 ? Math.log(error) : null };
  });

  const segmentOrders: number[] = [];
  let lastSegment: number | null = null;
  for (let i = 1; i < resolutions.length; i++) {
    const coarse = resolutions[i - 1]!;
    const fine = resolutions[i]!;
    const logH = coarse.x - fine.x;
    lastSegment = coarse.y !== null && fine.y !== null && logH > 1e-12
      ? (coarse.y - fine.y) / logH : null;
    if (lastSegment !== null) segmentOrders.push(Math.round(lastSegment * 1000) / 1000);
  }

  const positive = resolutions.filter((p): p is { x: number; y: number } => p.y !== null);
  const meanX = positive.reduce((sum, p) => sum + p.x, 0) / (positive.length || 1);
  const meanY = positive.reduce((sum, p) => sum + p.y, 0) / (positive.length || 1);
  let num = 0;
  let den = 0;
  for (const p of positive) {
    const dx = p.x - meanX;
    num += dx * (p.y - meanY);
    den += dx * dx;
  }
  return {
    observedOrderP: den > 1e-15 ? Math.round((num / den) * 1000) / 1000 : null,
    segmentOrders,
    plateauDetected: lastSegment !== null && Math.abs(lastSegment) < 0.35,
  };
}

export interface ThreePartVerdictInput {
  readonly baseExecutionStatus: ExecutionStatusKind;
  readonly basePhysicsVerdict: Verdict;
  readonly requestedSpec: SolverExecutionSpec | null;
  readonly resolvedSpec: ResolvedSolverSpec | null;
  readonly fidelityChecks: readonly FidelityCheckRecord[];
  readonly stagesProvenance?: readonly StageProvenanceRecord[] | null;
  readonly explicitFidelityStatus?: FidelityStatusKind | null;
  readonly unsupportedReason?: string | null;
  readonly commitMismatch?: boolean;
}

export interface ThreePartVerdictResult {
  readonly executionStatus: ExecutionStatusKind;
  readonly fidelityStatus: FidelityStatusKind;
  readonly physicsVerdict: PhysicsVerdictKind;
  readonly overallVerdict: Verdict;
  readonly reasons: readonly string[];
}

const FIDELITY_STATUS_RANK: Readonly<Record<FidelityStatusKind, number>> = {
  not_applicable: 0,
  verified: 1,
  warning: 2,
  diverged: 3,
  blocked_by_fidelity: 4,
};

function pushUniqueReason(reasons: string[], code: string): void {
  if (!reasons.includes(code)) {
    reasons.push(code);
  }
}

function normalizeExecutionModeToken(mode: string | null | undefined): string | null {
  const cleaned = (mode ?? "").trim().toLowerCase();
  if (!cleaned) return null;
  if (cleaned === "strict" || cleaned === "strict_device" || cleaned === "device_resident") {
    return "strict";
  }
  return cleaned;
}

function isExecutionModeCompatible(
  requestedMode: string | null | undefined,
  observedMode: string | null | undefined,
): boolean {
  const req = normalizeExecutionModeToken(requestedMode);
  const obs = normalizeExecutionModeToken(observedMode);
  if (!req || !obs) return true;
  if (req === obs) return true;
  if (
    (req === "hybrid_cpu_poisson" || req === "hybrid") &&
    (obs === "hybrid_cpu_poisson" || obs === "hybrid" || obs === "strict")
  ) {
    return true;
  }
  return false;
}

function normalizeFdmPrecisionContract(raw: string | null | undefined): string | null {
  const cleaned = (raw ?? "").trim().toLowerCase();
  if (!cleaned) return null;
  if (cleaned === "full_double.v1" || cleaned === "fullmag.fdm.cuda.precision.full_double.v1") {
    return "full_double.v1";
  }
  if (
    cleaned === "single_storage_fp64_reduction.v1" ||
    cleaned === "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1"
  ) {
    return "single_storage_fp64_reduction.v1";
  }
  return cleaned;
}

function isCompliantFemGpuReceipt(
  receipt: FemGpuExecutionReceiptV1 | null | undefined,
  allowHybridCpuPoisson: boolean,
): boolean {
  if (!receipt || receipt.accounting_valid !== true) {
    return false;
  }
  if (
    (receipt.resolved_unknown_operator_mask ?? 0) !== 0 ||
    (receipt.executed_unknown_operator_mask ?? 0) !== 0
  ) {
    return false;
  }
  if (allowHybridCpuPoisson) {
    return (
      receipt.execution_class === "device_resident" ||
      receipt.execution_class === "hybrid_cpu_poisson"
    );
  }
  return (
    receipt.execution_class === "device_resident" &&
    receipt.resolved_host_operator_mask === 0 &&
    receipt.executed_host_operator_mask === 0 &&
    receipt.fallback_count === 0 &&
    receipt.hot_loop_compute_h2d_bytes === 0 &&
    receipt.hot_loop_compute_d2h_bytes === 0
  );
}

function normalizeStudyKindToken(kind: string | null | undefined): string {
  return (kind ?? "").trim().toLowerCase().replace(/[^a-z0-9]/g, "");
}

/**
 * Evaluates the 3 orthogonal verdict dimensions (Execution / Experiment Fidelity / Physics).
 * Enforces zero silent fallback and blocks false-green parity when experiment conditions diverge.
 */
export function evaluateThreePartVerdict(input: ThreePartVerdictInput): ThreePartVerdictResult {
  const reasons: string[] = [];
  let executionStatus: ExecutionStatusKind = input.baseExecutionStatus;
  let missingResolvedSpec = false;
  let receiptFidelityDiverged = false;

  if (input.unsupportedReason && input.unsupportedReason.trim().length > 0) {
    executionStatus = "unsupported_combination";
    pushUniqueReason(reasons, "UNSUPPORTED_COMBINATION");
  }

  const requestedModeRaw = (
    (input.requestedSpec?.execution_mode as string | null | undefined) ?? ""
  )
    .trim()
    .toLowerCase();
  const allowHybridCpuPoisson =
    requestedModeRaw === "hybrid_cpu_poisson" || requestedModeRaw === "hybrid";

  // Enforce zero silent fallback & complete solver provenance when requestedSpec is specified
  if (input.requestedSpec && executionStatus === "completed") {
    if (!input.resolvedSpec) {
      missingResolvedSpec = true;
      pushUniqueReason(reasons, "MISSING_RESOLVED_SOLVER_SPEC");
    } else {
      if (
        input.requestedSpec.engine &&
        input.resolvedSpec.engine !== input.requestedSpec.engine
      ) {
        executionStatus = "failed";
        pushUniqueReason(reasons, "ENGINE_MISMATCH");
      }
      if (
        input.requestedSpec.precision &&
        input.resolvedSpec.precision !== input.requestedSpec.precision
      ) {
        executionStatus = "failed";
        pushUniqueReason(reasons, "PRECISION_MISMATCH");
      }
      if (
        input.requestedSpec.device &&
        input.resolvedSpec.device !== input.requestedSpec.device
      ) {
        executionStatus = "failed";
        pushUniqueReason(reasons, "DEVICE_MISMATCH");
      }
      if (
        input.requestedSpec.discretization &&
        input.resolvedSpec.discretization !== input.requestedSpec.discretization
      ) {
        executionStatus = "failed";
        pushUniqueReason(reasons, "DISCRETIZATION_MISMATCH");
      }
      if (
        input.requestedSpec.fem_demag &&
        input.requestedSpec.fem_demag !== "auto" &&
        input.resolvedSpec.fem_demag !== input.requestedSpec.fem_demag
      ) {
        executionStatus = "failed";
        pushUniqueReason(reasons, "FEM_DEMAG_MISMATCH");
      }
      if (
        input.requestedSpec.integrator &&
        input.resolvedSpec.integrator &&
        input.resolvedSpec.integrator.trim().toLowerCase() !==
          input.requestedSpec.integrator.trim().toLowerCase()
      ) {
        executionStatus = "failed";
        pushUniqueReason(reasons, "INTEGRATOR_MISMATCH");
      }
      if (
        input.requestedSpec.relaxation &&
        input.resolvedSpec.relaxation &&
        input.resolvedSpec.relaxation.trim().toLowerCase() !==
          input.requestedSpec.relaxation.trim().toLowerCase()
      ) {
        executionStatus = "failed";
        pushUniqueReason(reasons, "RELAXATION_MISMATCH");
      }
      if (
        input.requestedSpec.execution_mode &&
        input.resolvedSpec.execution_mode &&
        !isExecutionModeCompatible(
          input.requestedSpec.execution_mode,
          input.resolvedSpec.execution_mode,
        )
      ) {
        executionStatus = "failed";
        pushUniqueReason(reasons, "EXECUTION_MODE_MISMATCH");
      }
      if (
        input.requestedSpec.engine === "fullmag" &&
        input.resolvedSpec.engine === "fullmag" &&
        (input.requestedSpec.discretization === "fdm" ||
          input.requestedSpec.discretization === "fdm_multilayer") &&
        input.requestedSpec.device === "gpu" &&
        input.resolvedSpec.fdm_precision_policy
      ) {
        const expectedContract =
          input.requestedSpec.precision === "single"
            ? "single_storage_fp64_reduction.v1"
            : "full_double.v1";
        const observedContract = normalizeFdmPrecisionContract(
          input.resolvedSpec.fdm_precision_policy,
        );
        if (observedContract && observedContract !== expectedContract) {
          executionStatus = "failed";
          receiptFidelityDiverged = true;
          pushUniqueReason(reasons, "FDM_GPU_PRECISION_CONTRACT_MISMATCH");
        }
      }
    }
  }

  // Enforce per-stage provenance & hardware GPU execution receipts across all stages 1..N
  if (
    input.stagesProvenance &&
    input.stagesProvenance.length > 0 &&
    input.baseExecutionStatus === "completed" &&
    executionStatus !== "unsupported_combination"
  ) {
    const reqSpec = input.requestedSpec;
    for (const stage of input.stagesProvenance) {
      if (stage.fallback_occurred) {
        executionStatus = "failed";
        pushUniqueReason(reasons, "STAGE_FALLBACK_OCCURRED");
      }

      if (reqSpec) {
        if (reqSpec.discretization && stage.discretization !== reqSpec.discretization) {
          executionStatus = "failed";
          pushUniqueReason(reasons, "DISCRETIZATION_MISMATCH");
        }
        if (reqSpec.device && stage.device !== reqSpec.device) {
          executionStatus = "failed";
          pushUniqueReason(reasons, "DEVICE_MISMATCH");
        }
        if (reqSpec.precision && stage.precision !== reqSpec.precision) {
          executionStatus = "failed";
          pushUniqueReason(reasons, "PRECISION_MISMATCH");
        }
        if (
          reqSpec.fem_demag &&
          reqSpec.fem_demag !== "auto" &&
          stage.discretization === "fem" &&
          stage.fem_demag !== reqSpec.fem_demag
        ) {
          executionStatus = "failed";
          pushUniqueReason(reasons, "FEM_DEMAG_MISMATCH");
        }

        const kindTok = normalizeStudyKindToken(stage.study_kind);
        if (reqSpec.integrator && kindTok === "timeevolution") {
          const obsIntegrator = (stage.integrator ?? "").trim().toLowerCase();
          if (obsIntegrator !== reqSpec.integrator.trim().toLowerCase()) {
            executionStatus = "failed";
            pushUniqueReason(reasons, "INTEGRATOR_MISMATCH");
          }
        }
        if (reqSpec.relaxation && kindTok === "relaxation") {
          const obsRelaxation = (stage.relaxation ?? "").trim().toLowerCase();
          if (obsRelaxation !== reqSpec.relaxation.trim().toLowerCase()) {
            executionStatus = "failed";
            pushUniqueReason(reasons, "RELAXATION_MISMATCH");
          }
        }
        if (
          reqSpec.execution_mode &&
          !isExecutionModeCompatible(reqSpec.execution_mode, stage.execution_mode)
        ) {
          executionStatus = "failed";
          pushUniqueReason(reasons, "EXECUTION_MODE_MISMATCH");
        }
      }

      if (stage.discretization === "fem" && stage.device === "gpu") {
        if (!isCompliantFemGpuReceipt(stage.fem_gpu_receipt, allowHybridCpuPoisson)) {
          receiptFidelityDiverged = true;
          pushUniqueReason(reasons, "FEM_GPU_HYBRID_FALLBACK_FORBIDDEN");
        }
      }

      if (
        (stage.discretization === "fdm" || stage.discretization === "fdm_multilayer") &&
        stage.device === "gpu" &&
        stage.fdm_gpu_receipt
      ) {
        const expectedPrecision = reqSpec?.precision ?? stage.precision;
        const expectedContract =
          expectedPrecision === "single"
            ? "single_storage_fp64_reduction.v1"
            : "full_double.v1";
        const observedContract = normalizeFdmPrecisionContract(
          stage.fdm_gpu_receipt.precision_contract,
        );
        if (observedContract !== expectedContract) {
          executionStatus = "failed";
          receiptFidelityDiverged = true;
          pushUniqueReason(reasons, "FDM_GPU_PRECISION_CONTRACT_MISMATCH");
        }
        if (
          stage.fdm_gpu_receipt.accounting_valid === false ||
          (stage.fdm_gpu_receipt.fallback_count ?? 0) !== 0 ||
          (stage.fdm_gpu_receipt.hot_loop_full_vector_d2h_bytes ?? 0) !== 0
        ) {
          receiptFidelityDiverged = true;
          pushUniqueReason(reasons, "FDM_GPU_EXECUTION_RECEIPT_INVALID");
        }
      }
    }
  }

  // Evaluate Experiment Fidelity: ALWAYS take the strictest status across explicitFidelityStatus, fidelityChecks, and GPU receipts
  let checksFidelityStatus: FidelityStatusKind;
  if (input.fidelityChecks.length === 0) {
    checksFidelityStatus = "not_applicable";
  } else if (input.fidelityChecks.some((c) => !c.passed && c.severity !== "warning")) {
    checksFidelityStatus = "diverged";
  } else if (input.fidelityChecks.some((c) => !c.passed && c.severity === "warning")) {
    checksFidelityStatus = "warning";
  } else {
    checksFidelityStatus = "verified";
  }

  let fidelityStatus: FidelityStatusKind = checksFidelityStatus;
  if (
    receiptFidelityDiverged &&
    FIDELITY_STATUS_RANK.diverged > FIDELITY_STATUS_RANK[fidelityStatus]
  ) {
    fidelityStatus = "diverged";
  }
  if (
    input.explicitFidelityStatus &&
    FIDELITY_STATUS_RANK[input.explicitFidelityStatus] > FIDELITY_STATUS_RANK[fidelityStatus]
  ) {
    fidelityStatus = input.explicitFidelityStatus;
  }

  if (fidelityStatus === "diverged") {
    pushUniqueReason(reasons, "EXPERIMENT_FIDELITY_DIVERGED");
  } else if (fidelityStatus === "blocked_by_fidelity") {
    pushUniqueReason(reasons, "EXPERIMENT_BLOCKED_BY_FIDELITY");
  }
  if (input.commitMismatch) {
    pushUniqueReason(reasons, "COMMIT_MISMATCH");
  }

  // Evaluate Physics Verdict & Overall Verdict (strict fail-closed invariants)
  if (executionStatus === "unsupported_combination") {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "not_evaluated",
      overallVerdict: "incomplete",
      reasons,
    };
  }
  if (executionStatus === "cancelled") {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "not_evaluated",
      overallVerdict: "cancelled",
      reasons,
    };
  }
  if (executionStatus === "timed_out") {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "not_evaluated",
      overallVerdict: "timed_out",
      reasons,
    };
  }
  if (executionStatus === "infra_error") {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "not_evaluated",
      overallVerdict: "infra_error",
      reasons,
    };
  }
  if (executionStatus === "failed") {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "failed",
      overallVerdict: "failed",
      reasons,
    };
  }

  // Execution completed cleanly — now gate Physics Verdict by Fidelity, Commit identity, and Solver provenance
  if (fidelityStatus === "diverged") {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "blocked_by_fidelity",
      overallVerdict: "failed",
      reasons,
    };
  }

  if (fidelityStatus === "blocked_by_fidelity") {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "blocked_by_fidelity",
      overallVerdict: "incomplete",
      reasons,
    };
  }

  if (input.commitMismatch) {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "failed",
      overallVerdict: "failed",
      reasons,
    };
  }

  if (missingResolvedSpec) {
    if (input.basePhysicsVerdict === "failed") {
      return {
        executionStatus,
        fidelityStatus,
        physicsVerdict: "failed",
        overallVerdict: "failed",
        reasons,
      };
    }
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "incomplete",
      overallVerdict: "incomplete",
      reasons,
    };
  }

  if (input.basePhysicsVerdict === "passed") {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "passed",
      overallVerdict: "passed",
      reasons,
    };
  }
  if (input.basePhysicsVerdict === "failed") {
    return {
      executionStatus,
      fidelityStatus,
      physicsVerdict: "failed",
      overallVerdict: "failed",
      reasons,
    };
  }
  return {
    executionStatus,
    fidelityStatus,
    physicsVerdict: "incomplete",
    overallVerdict: input.basePhysicsVerdict,
    reasons,
  };
}

/**
 * Dry-run evaluates modified numeric.close / parity.close assertions against stored scalar
 * metrics from a past run without re-executing the solver.
 */
export function evaluateDraftCriteriaOnMetrics(
  assertions: readonly ScenarioAssertion[],
  observedByKey: Readonly<Record<string, { readonly value: number; readonly unit: string }>>,
  referenceValues: Readonly<Record<string, { readonly value: number; readonly unit: string }>>,
  options?: {
    readonly energyScaleSources?: {
      readonly observables?: unknown;
      readonly series?: unknown;
      readonly referencePayload?: unknown;
    };
  },
): { readonly wouldPass: boolean; readonly results: readonly DraftCriteriaEvalItem[] } {
  const results: DraftCriteriaEvalItem[] = [];
  let wouldPass = true;

  for (const assertion of assertions) {
    if (assertion.kind !== "numeric.close" && assertion.kind !== "parity.close") {
      continue;
    }
    const metricKey = assertion.actual.field;
    const obs = observedByKey[metricKey];
    const refField =
      assertion.kind === "numeric.close" ? assertion.reference.field : assertion.baseline.field;
    const refEntry = referenceValues[refField];
    const expectedVal =
      assertion.kind === "numeric.close" && typeof assertion.expected_value === "number"
        ? assertion.expected_value
        : (refEntry?.value ?? null);
    const refUnit = refEntry?.unit ?? assertion.unit;

    if (!obs) {
      wouldPass = false;
      results.push({
        assertion_id: assertion.assertion_id,
        kind: assertion.kind,
        metric_key: metricKey,
        observed: null,
        expected: expectedVal,
        unit: assertion.unit,
        deviation: null,
        allowed: null,
        passed: false,
        reason: "OBSERVED_METRIC_MISSING",
      });
      continue;
    }

    if (expectedVal === null) {
      wouldPass = false;
      results.push({
        assertion_id: assertion.assertion_id,
        kind: assertion.kind,
        metric_key: metricKey,
        observed: obs.value,
        expected: null,
        unit: assertion.unit,
        deviation: null,
        allowed: null,
        passed: false,
        reason: "REFERENCE_VALUE_MISSING",
      });
      continue;
    }

    const scaleFloor = options?.energyScaleSources
      ? extractMicromagneticEnergyScaleInUnit(assertion.unit, options.energyScaleSources)
      : null;

    const res = evaluateNumericClose({
      actual: obs.value,
      reference: expectedVal,
      atol: assertion.atol,
      rtol: assertion.rtol,
      norm: assertion.norm,
      toleranceProfile: assertion.tolerance_profile ?? null,
      scaleFloor,
      actualUnit: obs.unit,
      referenceUnit: refUnit,
      expectedUnit: assertion.unit,
    });
    if (!res.passed) wouldPass = false;

    results.push({
      assertion_id: assertion.assertion_id,
      kind: assertion.kind,
      metric_key: metricKey,
      observed: obs.value,
      expected: expectedVal,
      unit: assertion.unit,
      deviation: res.maxDeviation,
      allowed: res.allowedTolerance,
      passed: res.passed,
      reason: res.reason,
    });
  }

  return { wouldPass, results };
}
