import type {
  DraftCriteriaEvalItem,
  ExecutionStatusKind,
  FidelityCheckRecord,
  FidelityStatusKind,
  PhysicsVerdictKind,
  ResolvedSolverSpec,
  ScenarioAssertion,
  SolverExecutionSpec,
  Verdict,
} from "@testlab/contracts";
import { evaluateNumericClose } from "./index.js";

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
    if (parts.length < colDefs.length) continue;
    const rowNums: number[] = [];
    let valid = true;
    for (let c = 0; c < colDefs.length; c += 1) {
      const n = Number(parts[c]);
      if (!Number.isFinite(n)) {
        valid = false;
        break;
      }
      rowNums.push(n);
    }
    if (!valid) continue;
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
    if (parts.length < colDefs.length) continue;
    const parsed: number[] = [];
    let ok = true;
    for (let c = 0; c < colDefs.length; c += 1) {
      const n = Number(parts[c]);
      if (!Number.isFinite(n)) {
        ok = false;
        break;
      }
      parsed.push(n);
    }
    if (!ok) continue;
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
      const xValues = xRaw.map(Number);
      if (xValues.some((v) => !Number.isFinite(v))) return null;

      const columns: Record<string, number[]> = {};
      const units: Record<string, string> = {};
      const rawUnits =
        obj.units && typeof obj.units === "object"
          ? (obj.units as Record<string, unknown>)
          : {};

      // Support canonical { x, channels: { mz: { unit, values } } } as well as { x_values, series: { mz: [...] } }
      if (obj.channels && typeof obj.channels === "object" && !Array.isArray(obj.channels)) {
        for (const [k, rawChan] of Object.entries(obj.channels as Record<string, unknown>)) {
          if (Array.isArray(rawChan) && rawChan.length === xValues.length) {
            const nums = rawChan.map(Number);
            if (nums.every((n) => Number.isFinite(n))) {
              columns[k] = nums;
              units[k] = CANONICAL_COLUMN_MAP[k]?.defaultUnit ?? "1";
            }
          } else if (rawChan && typeof rawChan === "object" && !Array.isArray(rawChan)) {
            const chObj = rawChan as { values?: unknown; unit?: unknown };
            if (Array.isArray(chObj.values) && chObj.values.length === xValues.length) {
              const nums = chObj.values.map(Number);
              if (nums.every((n) => Number.isFinite(n))) {
                columns[k] = nums;
                units[k] =
                  typeof chObj.unit === "string" && chObj.unit.trim()
                    ? chObj.unit.trim()
                    : CANONICAL_COLUMN_MAP[k]?.defaultUnit ?? "1";
              }
            }
          }
        }
      }

      const seriesMap =
        obj.series && typeof obj.series === "object" && !Array.isArray(obj.series)
          ? (obj.series as Record<string, unknown>)
          : obj;

      for (const [k, v] of Object.entries(seriesMap)) {
        if (
          k === "x_values" ||
          k === "x" ||
          k === "x_label" ||
          k === "x_unit" ||
          k === "units" ||
          k === "series" ||
          k === "channels" ||
          columns[k]
        ) {
          continue;
        }
        if (Array.isArray(v) && v.length === xValues.length) {
          const nums = v.map(Number);
          if (nums.every((n) => Number.isFinite(n))) {
            columns[k] = nums;
            const u = rawUnits[k];
            units[k] = typeof u === "string" && u.trim() ? u.trim() : CANONICAL_COLUMN_MAP[k]?.defaultUnit ?? "1";
          }
        }
      }

      if (Object.keys(columns).length === 0) return null;
      return {
        xKey: typeof obj.x_key === "string" ? obj.x_key : "time_s",
        xLabel: typeof obj.x_label === "string" ? obj.x_label : "t",
        xUnit: typeof obj.x_unit === "string" ? obj.x_unit : "s",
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

function sortAndDedupePairs(
  xs: readonly number[],
  ys: readonly number[],
): { x: number[]; y: number[] } {
  const n = Math.min(xs.length, ys.length);
  const pairs: Array<{ x: number; y: number }> = [];
  for (let i = 0; i < n; i += 1) {
    const xv = xs[i]!;
    const yv = ys[i]!;
    if (Number.isFinite(xv) && Number.isFinite(yv)) {
      pairs.push({ x: xv, y: yv });
    }
  }
  pairs.sort((a, b) => a.x - b.x);
  const outX: number[] = [];
  const outY: number[] = [];
  for (const p of pairs) {
    if (outX.length > 0 && Math.abs(outX[outX.length - 1]! - p.x) <= 1e-18) {
      outY[outY.length - 1] = p.y;
    } else {
      outX.push(p.x);
      outY.push(p.y);
    }
  }
  return { x: outX, y: outY };
}

/**
 * Aligns candidate series onto the baseline X grid (using linear interpolation on the
 * overlapping domain when adaptive timesteps differ), computing L_inf, L2, relative L2,
 * RMS error, and tolerance budget percentage.
 */
export function alignAndCompareSeries(
  baseline: { readonly x: readonly number[]; readonly y: readonly number[] },
  candidate: { readonly x: readonly number[]; readonly y: readonly number[] },
  options: SeriesComparisonOptions = {},
): SeriesComparisonOutput | null {
  const base = sortAndDedupePairs(baseline.x, baseline.y);
  const cand = sortAndDedupePairs(candidate.x, candidate.y);
  if (base.x.length === 0 || cand.x.length === 0) return null;

  const domainStart = Math.max(base.x[0]!, cand.x[0]!);
  const domainEnd = Math.min(base.x[base.x.length - 1]!, cand.x[cand.x.length - 1]!);
  if (!Number.isFinite(domainStart) || !Number.isFinite(domainEnd) || domainEnd < domainStart) {
    return null;
  }

  // Evaluate norms, tolerance budget, worstIndex, and pass/fail over the FULL overlapping grid
  // BEFORE downsampling points for chart display.
  let fullXGrid = base.x.filter((x) => x >= domainStart - 1e-18 && x <= domainEnd + 1e-18);
  if (fullXGrid.length === 0) {
    fullXGrid = [domainStart];
  }

  const fullBaselineY: number[] = [];
  const fullCandidateY: number[] = [];
  const fullDeltaValues: number[] = [];

  let maxAbsError = 0;
  let worstIndex: number | null = null;
  let sumSqErr = 0;
  let sumSqBase = 0;
  let maxBudgetRatio: number | null = null;
  let passed: boolean | null =
    options.atol !== undefined && options.atol !== null ? true : null;

  const atol = options.atol ?? null;
  const rtol = options.rtol ?? 0;

  for (let i = 0; i < fullXGrid.length; i += 1) {
    const x = fullXGrid[i]!;
    const by = interpolateLinear(base.x, base.y, x);
    const cy = interpolateLinear(cand.x, cand.y, x);
    const delta = cy - by;
    const absErr = Math.abs(delta);
    fullBaselineY.push(by);
    fullCandidateY.push(cy);
    fullDeltaValues.push(delta);

    if (worstIndex === null || absErr > maxAbsError) {
      maxAbsError = absErr;
      worstIndex = i;
    }
    sumSqErr += absErr * absErr;
    sumSqBase += by * by;

    if (atol !== null && Number.isFinite(atol) && atol >= 0 && Number.isFinite(rtol) && rtol >= 0) {
      const allowed = atol + rtol * Math.abs(by);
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

  const l2Error = Math.sqrt(sumSqErr);
  const baseL2 = Math.sqrt(sumSqBase);
  const relL2Error = baseL2 > 0 ? l2Error / baseL2 : null;
  const rmsError = Math.sqrt(sumSqErr / fullXGrid.length);
  const toleranceBudgetPct =
    maxBudgetRatio === null
      ? null
      : Number.isFinite(maxBudgetRatio)
        ? Math.round(maxBudgetRatio * 1000) / 10
        : 999.9;

  // Downsample only the chart display arrays if the full grid exceeds maxPoints
  const maxPoints = Math.max(2, options.maxPoints ?? 400);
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
 * Computes observed convergence order p from (paramValue, error) points where smaller
 * paramValue represents finer resolution (e.g. dt = 40 -> 20 -> 10 fs or h = 1/8 -> 1/16 -> 1/32).
 * Uses least-squares slope in log10-log10 space and detects roundoff plateaus cleanly.
 */
export function computeObservedConvergenceOrder(
  points: readonly ConvergenceInputPoint[],
): ConvergenceOrderOutput {
  const valid = points
    .filter(
      (p) =>
        Number.isFinite(p.paramValue) &&
        p.paramValue > 0 &&
        Number.isFinite(p.error) &&
        p.error >= 0,
    )
    .sort((a, b) => b.paramValue - a.paramValue); // Coarsest -> finest

  if (valid.length < 2) {
    return { observedOrderP: null, segmentOrders: [], plateauDetected: false };
  }

  const FLOOR = 1e-16;
  const segmentOrders: number[] = [];
  for (let i = 0; i < valid.length - 1; i += 1) {
    const coarse = valid[i]!;
    const fine = valid[i + 1]!;
    const logH = Math.log(coarse.paramValue / fine.paramValue);
    if (logH <= 1e-12) continue;
    const eCoarse = Math.max(coarse.error, FLOOR);
    const eFine = Math.max(fine.error, FLOOR);
    const p = Math.log(eCoarse / eFine) / logH;
    if (Number.isFinite(p)) {
      segmentOrders.push(Math.round(p * 1000) / 1000);
    }
  }

  // Ordinary least squares slope of log(error) vs log(paramValue)
  const xs = valid.map((pt) => Math.log(pt.paramValue));
  const ys = valid.map((pt) => Math.log(Math.max(pt.error, FLOOR)));
  const meanX = xs.reduce((a, b) => a + b, 0) / xs.length;
  const meanY = ys.reduce((a, b) => a + b, 0) / ys.length;
  let num = 0;
  let den = 0;
  for (let i = 0; i < xs.length; i += 1) {
    const dx = xs[i]! - meanX;
    num += dx * (ys[i]! - meanY);
    den += dx * dx;
  }
  const slope = den > 1e-15 ? num / den : null;
  const observedOrderP =
    slope !== null && Number.isFinite(slope) ? Math.round(slope * 1000) / 1000 : null;

  const lastSeg = segmentOrders.length > 0 ? segmentOrders[segmentOrders.length - 1]! : null;
  const plateauDetected =
    lastSeg !== null &&
    lastSeg < 0.35 &&
    valid[valid.length - 1]!.error > FLOOR * 10;

  return {
    observedOrderP,
    segmentOrders,
    plateauDetected,
  };
}

export interface ThreePartVerdictInput {
  readonly baseExecutionStatus: ExecutionStatusKind;
  readonly basePhysicsVerdict: Verdict;
  readonly requestedSpec: SolverExecutionSpec | null;
  readonly resolvedSpec: ResolvedSolverSpec | null;
  readonly fidelityChecks: readonly FidelityCheckRecord[];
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
};

/**
 * Evaluates the 3 orthogonal verdict dimensions (Execution / Experiment Fidelity / Physics).
 * Enforces zero silent fallback and blocks false-green parity when experiment conditions diverge.
 */
export function evaluateThreePartVerdict(input: ThreePartVerdictInput): ThreePartVerdictResult {
  const reasons: string[] = [];
  let executionStatus: ExecutionStatusKind = input.baseExecutionStatus;
  let missingResolvedSpec = false;

  if (input.unsupportedReason && input.unsupportedReason.trim().length > 0) {
    executionStatus = "unsupported_combination";
    reasons.push("UNSUPPORTED_COMBINATION");
  }

  // Enforce zero silent fallback & complete solver provenance when requestedSpec is specified
  if (input.requestedSpec && executionStatus === "completed") {
    if (!input.resolvedSpec) {
      missingResolvedSpec = true;
      reasons.push("MISSING_RESOLVED_SOLVER_SPEC");
    } else {
      if (
        input.requestedSpec.engine &&
        input.resolvedSpec.engine !== input.requestedSpec.engine
      ) {
        executionStatus = "failed";
        reasons.push("ENGINE_MISMATCH");
      }
      if (
        input.requestedSpec.precision &&
        input.resolvedSpec.precision !== input.requestedSpec.precision
      ) {
        executionStatus = "failed";
        reasons.push("PRECISION_MISMATCH");
      }
      if (
        input.requestedSpec.device &&
        input.resolvedSpec.device !== input.requestedSpec.device
      ) {
        executionStatus = "failed";
        reasons.push("DEVICE_MISMATCH");
      }
      if (
        input.requestedSpec.discretization &&
        input.resolvedSpec.discretization !== input.requestedSpec.discretization
      ) {
        executionStatus = "failed";
        reasons.push("DISCRETIZATION_MISMATCH");
      }
      if (
        input.requestedSpec.fem_demag &&
        input.requestedSpec.fem_demag !== "auto" &&
        input.resolvedSpec.fem_demag !== input.requestedSpec.fem_demag
      ) {
        executionStatus = "failed";
        reasons.push("FEM_DEMAG_MISMATCH");
      }
    }
  }

  // Evaluate Experiment Fidelity: ALWAYS take the strictest status across explicitFidelityStatus and fidelityChecks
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
    input.explicitFidelityStatus &&
    FIDELITY_STATUS_RANK[input.explicitFidelityStatus] > FIDELITY_STATUS_RANK[checksFidelityStatus]
  ) {
    fidelityStatus = input.explicitFidelityStatus;
  }

  if (fidelityStatus === "diverged") {
    reasons.push("EXPERIMENT_FIDELITY_DIVERGED");
  }
  if (input.commitMismatch) {
    reasons.push("COMMIT_MISMATCH");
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
      assertion.kind === "numeric.close" &&
      assertion.expected_value !== undefined &&
      assertion.expected_value !== null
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

    const res = evaluateNumericClose({
      actual: obs.value,
      reference: expectedVal,
      atol: assertion.atol,
      rtol: assertion.rtol,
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
