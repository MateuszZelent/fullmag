import { createHash } from "node:crypto";
import type {
  ExecutionLane,
  FemAirboxConfig,
  FidelityStatusKind,
  ImporterDiagnosticItem,
  Mx3ExpectExpression,
  Mx3TranslateResponse,
  PlannerCapabilityCell,
  RenderedVariantJobPreview,
  RenderVariantsRequest,
  RenderVariantsResponse,
  RunnerNodeRecord,
  SolverExecutionSpec,
} from "@testlab/contracts";

const DEFAULT_AIRBOX: FemAirboxConfig = {
  padding_factor: 3.0,
  boundary: "poisson_robin",
  hmax_nm: 8.0,
  hmin_nm: 2.0,
  growth_rate: 1.35,
};

export const FDM_CUDA_FP32_PRECISION_POLICY_ID =
  "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1";

const SUPPORTED_FEM_DEMAG_STRATEGIES = new Set<string>([
  "auto",
  "poisson_robin",
  "poisson_dirichlet",
  "fredkin_koehler",
]);

const SUPPORTED_FEM_AIRBOX_BOUNDARIES = new Set<string>([
  "poisson_robin",
  "poisson_dirichlet",
]);

const MUMAX3_SI_UNIT_MULTIPLIERS: Readonly<Record<string, number>> = {
  fs: 1e-15,
  ps: 1e-12,
  ns: 1e-9,
  us: 1e-6,
  "\u00b5s": 1e-6,
  "\u03bcs": 1e-6,
  ms: 1e-3,
  s: 1,
  nm: 1e-9,
  um: 1e-6,
  "\u00b5m": 1e-6,
  "\u03bcm": 1e-6,
  mm: 1e-3,
  m: 1,
  GHz: 1e9,
  MHz: 1e6,
  kHz: 1e3,
  Hz: 1,
  mT: 1e-3,
  uT: 1e-6,
  "\u00b5T": 1e-6,
  "\u03bcT": 1e-6,
  T: 1,
};

const MUMAX3_SI_UNIT_MULTIPLIERS_LOWER: Readonly<Record<string, number>> = {
  fs: 1e-15,
  ps: 1e-12,
  ns: 1e-9,
  us: 1e-6,
  "\u00b5s": 1e-6,
  "\u03bcs": 1e-6,
  ms: 1e-3,
  s: 1,
  nm: 1e-9,
  um: 1e-6,
  "\u00b5m": 1e-6,
  "\u03bcm": 1e-6,
  mm: 1e-3,
  m: 1,
  ghz: 1e9,
  mhz: 1e6,
  khz: 1e3,
  hz: 1,
  mt: 1e-3,
  ut: 1e-6,
  "\u00b5t": 1e-6,
  "\u03bct": 1e-6,
  t: 1,
};

function lookupSiUnitMultiplier(unit: string | null | undefined): number | null {
  const trimmed = (unit ?? "").trim();
  if (!trimmed) return null;
  if (trimmed in MUMAX3_SI_UNIT_MULTIPLIERS) {
    return MUMAX3_SI_UNIT_MULTIPLIERS[trimmed]!;
  }
  const lower = trimmed.toLowerCase();
  if (lower in MUMAX3_SI_UNIT_MULTIPLIERS_LOWER) {
    return MUMAX3_SI_UNIT_MULTIPLIERS_LOWER[lower]!;
  }
  return null;
}

function sanitizeCommentText(value: string): string {
  return value.replace(/[\r\n\u2028\u2029]+/g, " ").trim();
}

function pyStringLiteral(value: string): string {
  return JSON.stringify(value)
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

function formatPythonFloat(val: number): string {
  if (!Number.isFinite(val)) {
    throw new Error(`Non-finite numeric value cannot be emitted to Python: ${String(val)}`);
  }
  const normalized = Object.is(val, -0) ? 0 : val;
  const text = String(normalized);
  if (!text.includes(".") && !text.includes("e") && !text.includes("E")) {
    return `${text}.0`;
  }
  return text;
}

function formatPythonInt(val: number): string {
  const rounded = Math.round(val);
  if (!Number.isFinite(rounded)) {
    throw new Error(`Non-finite integer value cannot be emitted to Python: ${String(val)}`);
  }
  return String(rounded);
}

function formatSafePythonNumber(val: unknown, fallback: number): string {
  const num = typeof val === "number" ? val : Number(val);
  const chosen = Number.isFinite(num) ? (Object.is(num, -0) ? 0 : num) : fallback;
  return String(chosen);
}

function formatScaledNumber(val: number): string {
  if (!Number.isFinite(val)) {
    throw new Error(`Non-finite scaled numeric value: ${String(val)}`);
  }
  const normalized = Object.is(val, -0) ? 0 : Number(val.toPrecision(12));
  return String(normalized);
}

export function getPlannerCapabilityMatrix(): readonly PlannerCapabilityCell[] {
  return [
    {
      cell_id: "mumax3-cuda-fp32",
      engine: "mumax3",
      label: "MuMax3 Oracle (CUDA FP32)",
      discretization: "fdm",
      device: "gpu",
      precision: "single",
      fem_demag: null,
      requires_airbox: false,
      supported: true,
      precision_policy_id: "mumax3_native_fp32",
      reason: "Referencyjny solver MuMax3 uruchamiany bezposrednio na GPU (CUDA FP32).",
    },
    {
      cell_id: "fdm-cpu-fp64",
      engine: "fullmag",
      label: "Fullmag FDM CPU FP64",
      discretization: "fdm",
      device: "cpu",
      precision: "double",
      fem_demag: null,
      requires_airbox: false,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Referencyjny tor CPU FDM w pelnej podwojnej precyzji (full_double.v1).",
    },
    {
      cell_id: "fdm-cpu-fp32",
      engine: "fullmag",
      label: "Fullmag FDM CPU FP32",
      discretization: "fdm",
      device: "cpu",
      precision: "single",
      fem_demag: null,
      requires_airbox: false,
      supported: false,
      precision_policy_id: null,
      reason:
        "Planner (crates/fullmag-plan/src/fdm.rs:2639): execution_precision='single' wymaga urzadzenia CUDA; tor CPU obsluguje wylacznie FP64.",
    },
    {
      cell_id: "fdm-gpu-fp64",
      engine: "fullmag",
      label: "Fullmag FDM GPU FP64",
      discretization: "fdm",
      device: "gpu",
      precision: "double",
      fem_demag: null,
      requires_airbox: false,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Tor CUDA FDM FP64 w pelnej podwojnej precyzji (full_double.v1).",
    },
    {
      cell_id: "fdm-gpu-fp32",
      engine: "fullmag",
      label: "Fullmag FDM GPU FP32",
      discretization: "fdm",
      device: "gpu",
      precision: "single",
      fem_demag: null,
      requires_airbox: false,
      supported: true,
      precision_policy_id: FDM_CUDA_FP32_PRECISION_POLICY_ID,
      reason:
        `Tor CUDA FDM FP32: storage/FFT w FP32, redukcje energii w FP64 (${FDM_CUDA_FP32_PRECISION_POLICY_ID}).`,
    },
    {
      cell_id: "fem-cpu-fp64-robin",
      engine: "fullmag",
      label: "Fullmag FEM CPU FP64 (Poisson-Robin + Airbox)",
      discretization: "fem",
      device: "cpu",
      precision: "double",
      fem_demag: "poisson_robin",
      requires_airbox: true,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Tor FEM CPU FP64 z demagnetyzacja MFEM Poisson-Robin i zewnetrznym Airboxem.",
    },
    {
      cell_id: "fem-gpu-fp64-robin",
      engine: "fullmag",
      label: "Fullmag FEM GPU FP64 (Poisson-Robin + Airbox)",
      discretization: "fem",
      device: "gpu",
      precision: "double",
      fem_demag: "poisson_robin",
      requires_airbox: true,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Tor FEM CUDA FP64 z demagnetyzacja MFEM Poisson-Robin i zewnetrznym Airboxem.",
    },
    {
      cell_id: "fem-cpu-fp64-dirichlet",
      engine: "fullmag",
      label: "Fullmag FEM CPU FP64 (Poisson-Dirichlet + Airbox)",
      discretization: "fem",
      device: "cpu",
      precision: "double",
      fem_demag: "poisson_dirichlet",
      requires_airbox: true,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Tor FEM CPU FP64 z demagnetyzacja MFEM Poisson-Dirichlet i zewnetrznym Airboxem.",
    },
    {
      cell_id: "fem-gpu-fp64-dirichlet",
      engine: "fullmag",
      label: "Fullmag FEM GPU FP64 (Poisson-Dirichlet + Airbox)",
      discretization: "fem",
      device: "gpu",
      precision: "double",
      fem_demag: "poisson_dirichlet",
      requires_airbox: true,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Tor FEM CUDA FP64 z demagnetyzacja MFEM Poisson-Dirichlet i zewnetrznym Airboxem.",
    },
    {
      cell_id: "fem-cpu-fp64-fk",
      engine: "fullmag",
      label: "Fullmag FEM CPU FP64 (Fredkin-Koehler, bez Airbox)",
      discretization: "fem",
      device: "cpu",
      precision: "double",
      fem_demag: "fredkin_koehler",
      requires_airbox: false,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Tor FEM CPU FP64 Fredkin-Koehler BEM-FEM (tylko siatka ciala, bez Airbox).",
    },
    {
      cell_id: "fem-gpu-fp64-fk",
      engine: "fullmag",
      label: "Fullmag FEM GPU FP64 (Fredkin-Koehler, bez Airbox)",
      discretization: "fem",
      device: "gpu",
      precision: "double",
      fem_demag: "fredkin_koehler",
      requires_airbox: false,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Tor FEM CUDA FP64 Fredkin-Koehler BEM-FEM (tylko siatka ciala, bez Airbox).",
    },
    {
      cell_id: "fem-cpu-fp32",
      engine: "fullmag",
      label: "Fullmag FEM CPU FP32",
      discretization: "fem",
      device: "cpu",
      precision: "single",
      fem_demag: "auto",
      requires_airbox: false,
      supported: false,
      precision_policy_id: null,
      reason:
        "Planner (crates/fullmag-plan/src/fem.rs:2831): backend FEM/MFEM obsluguje obecnie wylacznie FP64 (fem_single_precision_rejection).",
    },
    {
      cell_id: "fem-gpu-fp32",
      engine: "fullmag",
      label: "Fullmag FEM GPU FP32",
      discretization: "fem",
      device: "gpu",
      precision: "single",
      fem_demag: "auto",
      requires_airbox: false,
      supported: false,
      precision_policy_id: null,
      reason:
        "Planner (crates/fullmag-plan/src/fem.rs:2831): backend FEM/CUDA obsluguje obecnie wylacznie FP64 (fem_single_precision_rejection).",
    },
  ];
}

export interface SolverLegalityResult {
  readonly supported: boolean;
  readonly reason: string;
  readonly precisionPolicyId: string | null;
}

export function checkSolverSpecLegality(spec: SolverExecutionSpec): SolverLegalityResult {
  if (spec.engine === "mumax3") {
    if (spec.device !== "gpu") {
      return {
        supported: false,
        reason: "MuMax3 wymaga urzadzenia CUDA GPU (brak natywnego trybu CPU w MuMax3).",
        precisionPolicyId: null,
      };
    }
    if (spec.precision !== "single") {
      return {
        supported: false,
        reason: "MuMax3 wykonuje obliczenia natywnie w pojedynczej precyzji FP32.",
        precisionPolicyId: null,
      };
    }
    return {
      supported: true,
      reason: "MuMax3 Oracle (CUDA FP32).",
      precisionPolicyId: "mumax3_native_fp32",
    };
  }

  const disc = spec.discretization ?? "fdm";
  if (disc === "fdm" || disc === "fdm_multilayer") {
    if (spec.device === "cpu" && spec.precision === "single") {
      return {
        supported: false,
        reason:
          "Planner (crates/fullmag-plan/src/fdm.rs:2639): execution_precision='single' wymaga urzadzenia CUDA; tor CPU obsluguje wylacznie FP64.",
        precisionPolicyId: null,
      };
    }
    if (spec.device === "gpu" && spec.precision === "single") {
      return {
        supported: true,
        reason: `FDM CUDA FP32 (${FDM_CUDA_FP32_PRECISION_POLICY_ID}).`,
        precisionPolicyId: FDM_CUDA_FP32_PRECISION_POLICY_ID,
      };
    }
    return {
      supported: true,
      reason: `FDM ${spec.device.toUpperCase()} FP64 (full_double.v1).`,
      precisionPolicyId: "full_double.v1",
    };
  }

  if (String(disc) !== "fem") {
    return {
      supported: false,
      reason: `Nieobslugiwana dyskretyzacja '${String(disc)}'; dozwolone: fdm, fdm_multilayer, fem.`,
      precisionPolicyId: null,
    };
  }

  // FEM
  if (spec.precision === "single") {
    return {
      supported: false,
      reason:
        "Planner (crates/fullmag-plan/src/fem.rs:2831): backend FEM/MFEM obsluguje obecnie wylacznie FP64 (fem_single_precision_rejection).",
      precisionPolicyId: null,
    };
  }
  if (
    spec.fem_demag !== undefined &&
    spec.fem_demag !== null &&
    !SUPPORTED_FEM_DEMAG_STRATEGIES.has(String(spec.fem_demag))
  ) {
    return {
      supported: false,
      reason:
        `Planner (crates/fullmag-plan/src/fem.rs): nieobslugiwana strategia demagnetyzacji FEM '${String(spec.fem_demag)}'; dozwolone: auto, poisson_robin, poisson_dirichlet, fredkin_koehler.`,
      precisionPolicyId: null,
    };
  }
  if (spec.fem_demag === "fredkin_koehler" && spec.fem_airbox != null) {
    return {
      supported: false,
      reason:
        "Planner (crates/fullmag-ir/src/plan.rs:1740): strategia Fredkin-Koehler wymaga siatki ciala bez Airbox (usun fem_airbox lub wybierz Poisson-Robin/Dirichlet).",
      precisionPolicyId: null,
    };
  }
  if (
    spec.fem_airbox != null &&
    !SUPPORTED_FEM_AIRBOX_BOUNDARIES.has(String(spec.fem_airbox.boundary))
  ) {
    return {
      supported: false,
      reason:
        `Planner (crates/fullmag-plan/src/fem.rs): nieobslugiwany warunek brzegowy Airbox '${String(spec.fem_airbox.boundary)}'; dozwolone: poisson_robin, poisson_dirichlet.`,
      precisionPolicyId: null,
    };
  }
  return {
    supported: true,
    reason: `FEM ${spec.device.toUpperCase()} FP64 (${spec.fem_demag ?? "poisson_robin"}).`,
    precisionPolicyId: "full_double.v1",
  };
}

export function solverSpecToLane(spec: SolverExecutionSpec): ExecutionLane | null {
  if (spec.engine === "mumax3") {
    return "fdm_gpu";
  }
  const disc = spec.discretization ?? "fdm";
  if (disc === "fem") {
    return spec.device === "gpu" ? "fem_gpu" : "fem_cpu";
  }
  return spec.device === "gpu" ? "fdm_gpu" : "fdm_cpu";
}

export function solverSpecToEnvironmentId(spec: SolverExecutionSpec): string {
  if (spec.engine === "mumax3") {
    return "env-mumax3-oracle";
  }
  return spec.device === "gpu" ? "env-fullmag-solver-gpu" : "env-fullmag-solver";
}

export function solverSpecToProfileKey(spec: SolverExecutionSpec): string {
  if (spec.engine === "mumax3") {
    return "mumax3-cuda-fp32";
  }
  const disc = spec.discretization ?? "fdm";
  const prec = spec.precision === "single" ? "fp32" : "fp64";
  const demag = disc === "fem" && spec.fem_demag ? `-${spec.fem_demag}` : "";
  return `fullmag-${disc}-${spec.device}-${prec}${demag}`;
}

export function canonicalSolverSpecHash(
  spec: SolverExecutionSpec | null | undefined,
  effectiveScriptSha256?: string | null,
): string {
  if (!spec) return "default";
  const canonical = {
    engine: spec.engine,
    discretization: spec.discretization ?? "fdm",
    device: spec.device,
    precision: spec.precision,
    execution_mode: spec.execution_mode ?? "strict",
    fem_demag: spec.fem_demag ?? null,
    fem_airbox: spec.fem_airbox
      ? {
          padding_factor: spec.fem_airbox.padding_factor,
          boundary: spec.fem_airbox.boundary,
          hmax_nm: spec.fem_airbox.hmax_nm,
          hmin_nm: spec.fem_airbox.hmin_nm ?? null,
          growth_rate: spec.fem_airbox.growth_rate,
        }
      : null,
    integrator: spec.integrator ?? null,
    relaxation: spec.relaxation ?? null,
    sweep_param_name: spec.sweep_param_name ?? null,
    sweep_param_value: spec.sweep_param_value ?? null,
    effective_script_sha256: effectiveScriptSha256 ?? spec.effective_script_sha256 ?? null,
  };
  return createHash("sha256").update(JSON.stringify(canonical)).digest("hex").slice(0, 24);
}

function parseSimpleNumberExpr(expr: string): number | null {
  const input = expr.trim();
  if (!input || input.length > 256) return null;

  const tokens: Array<{ kind: "num"; value: number } | { kind: "op"; value: string }> = [];
  let pos = 0;
  while (pos < input.length) {
    const ch = input[pos]!;
    if (/\s/.test(ch)) {
      pos += 1;
      continue;
    }
    if ("+-*/()".includes(ch)) {
      tokens.push({ kind: "op", value: ch });
      pos += 1;
      continue;
    }
    const rest = input.slice(pos);
    const numMatch = rest.match(/^(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?/);
    if (numMatch) {
      const val = Number(numMatch[0]);
      if (!Number.isFinite(val)) return null;
      tokens.push({ kind: "num", value: val });
      pos += numMatch[0].length;
      continue;
    }
    const piMatch = rest.match(/^pi\b/i);
    if (piMatch) {
      tokens.push({ kind: "num", value: Math.PI });
      pos += piMatch[0].length;
      continue;
    }
    // Fail-closed: reject any identifier, quote, semicolon, or non-numeric construct.
    return null;
  }
  if (tokens.length === 0) return null;

  let idx = 0;
  let depth = 0;

  const parseExpr = (): number | null => {
    let left = parseTerm();
    if (left === null) return null;
    while (idx < tokens.length) {
      const tok = tokens[idx]!;
      if (tok.kind === "op" && (tok.value === "+" || tok.value === "-")) {
        idx += 1;
        const right = parseTerm();
        if (right === null) return null;
        left = tok.value === "+" ? left + right : left - right;
        if (!Number.isFinite(left)) return null;
      } else {
        break;
      }
    }
    return left;
  };

  const parseTerm = (): number | null => {
    let left = parseUnary();
    if (left === null) return null;
    while (idx < tokens.length) {
      const tok = tokens[idx]!;
      if (tok.kind === "op" && (tok.value === "*" || tok.value === "/")) {
        idx += 1;
        const right = parseUnary();
        if (right === null) return null;
        if (tok.value === "/") {
          if (right === 0) return null;
          left = left / right;
        } else {
          left = left * right;
        }
        if (!Number.isFinite(left)) return null;
      } else {
        break;
      }
    }
    return left;
  };

  const parseUnary = (): number | null => {
    if (idx >= tokens.length) return null;
    const tok = tokens[idx]!;
    if (tok.kind === "op" && (tok.value === "+" || tok.value === "-")) {
      idx += 1;
      const val = parseUnary();
      if (val === null) return null;
      return tok.value === "-" ? -val : val;
    }
    if (tok.kind === "op" && tok.value === "(") {
      depth += 1;
      if (depth > 32) return null;
      idx += 1;
      const val = parseExpr();
      if (val === null || idx >= tokens.length) return null;
      const close = tokens[idx]!;
      if (close.kind !== "op" || close.value !== ")") return null;
      idx += 1;
      depth -= 1;
      return val;
    }
    if (tok.kind === "num") {
      idx += 1;
      return tok.value;
    }
    return null;
  };

  const result = parseExpr();
  if (result === null || idx !== tokens.length || !Number.isFinite(result)) {
    return null;
  }
  return result;
}

function splitTopLevelArgs(inner: string): string[] | null {
  const args: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i]!;
    if (ch === "(") {
      depth += 1;
    } else if (ch === ")") {
      depth -= 1;
      if (depth < 0) return null;
    } else if (ch === "," && depth === 0) {
      args.push(inner.slice(start, i).trim());
      start = i + 1;
    }
  }
  if (depth !== 0) return null;
  args.push(inner.slice(start).trim());
  return args;
}

function extractCallInner(expr: string, prefixPattern: RegExp): string | null {
  const trimmed = expr.trim();
  const match = trimmed.match(prefixPattern);
  if (!match || !trimmed.endsWith(")")) return null;
  return trimmed.slice(match[0].length, -1);
}

function parseMx3Vector3(expr: string): [number, number, number] | null {
  const inner = extractCallInner(expr, /^(?:vector\s*)?\(/i);
  if (inner === null) return null;
  const parts = splitTopLevelArgs(inner);
  if (!parts || parts.length !== 3) return null;
  const x = parseSimpleNumberExpr(parts[0]!);
  const y = parseSimpleNumberExpr(parts[1]!);
  const z = parseSimpleNumberExpr(parts[2]!);
  if (x === null || y === null || z === null) return null;
  return [x, y, z];
}

function parseMx3UniformInit(expr: string): [number, number, number] | null {
  const inner = extractCallInner(expr, /^uniform\s*\(/i);
  if (inner === null) return null;
  const parts = splitTopLevelArgs(inner);
  if (!parts || parts.length !== 3) return null;
  const x = parseSimpleNumberExpr(parts[0]!);
  const y = parseSimpleNumberExpr(parts[1]!);
  const z = parseSimpleNumberExpr(parts[2]!);
  if (x === null || y === null || z === null) return null;
  if (x === 0 && y === 0 && z === 0) return null;
  return [x, y, z];
}

function parseSiNumberWithOptionalUnit(raw: string): number | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const match = trimmed.match(/^([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)\s*([A-Za-z\u00b5\u03bc]*)$/);
  if (!match) {
    return parseSimpleNumberExpr(trimmed);
  }
  const num = Number(match[1]);
  if (!Number.isFinite(num)) return null;
  const unit = match[2] ?? "";
  if (!unit) return num;
  const mult = lookupSiUnitMultiplier(unit);
  if (mult === null) return null;
  const scaled = num * mult;
  return Number.isFinite(scaled) ? scaled : null;
}

function extractTrailingUnitSuffix(raw: string | null | undefined): string | null {
  const trimmed = (raw ?? "").trim();
  if (!trimmed) return null;
  const match = trimmed.match(/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?\s*([A-Za-z\u00b5\u03bc]+)$/);
  return match?.[1] ?? null;
}

function resolveSweepNumericSi(spec: SolverExecutionSpec): number | null {
  const rawVal = spec.sweep_param_value?.trim() ?? "";
  if (
    spec.sweep_param_numeric !== null &&
    spec.sweep_param_numeric !== undefined &&
    Number.isFinite(spec.sweep_param_numeric)
  ) {
    const unitFromSpec = spec.sweep_param_unit?.trim() || extractTrailingUnitSuffix(rawVal);
    if (unitFromSpec) {
      const mult = lookupSiUnitMultiplier(unitFromSpec);
      if (mult !== null) {
        const scaled = spec.sweep_param_numeric * mult;
        return Number.isFinite(scaled) ? scaled : null;
      }
    }
    return spec.sweep_param_numeric;
  }
  return parseSiNumberWithOptionalUnit(rawVal);
}

function findPythonPrologueEndLine(lines: readonly string[]): number {
  let idx = 0;
  let commitIdx = 0;

  if (idx < lines.length && lines[idx]!.startsWith("#!")) {
    idx += 1;
    commitIdx = idx;
  }

  while (idx < lines.length && idx < 2 && /^\s*#.*coding[:=]\s*[-\w.]+/.test(lines[idx]!)) {
    idx += 1;
    commitIdx = idx;
  }

  const skipBlanksAndComments = (start: number): number => {
    let k = start;
    while (k < lines.length && (/^\s*$/.test(lines[k]!) || /^\s*#/.test(lines[k]!))) {
      k += 1;
    }
    return k;
  };

  const docStart = skipBlanksAndComments(idx);
  if (docStart < lines.length) {
    const line = lines[docStart]!;
    const tripleMatch = line.match(/^\s*[rRuUbB]{0,2}("""|''')/);
    if (tripleMatch) {
      const delim = tripleMatch[1]!;
      let curLine = docStart;
      let curCol = line.indexOf(delim) + 3;
      let closed = false;
      while (curLine < lines.length) {
        const text = lines[curLine]!;
        for (let pos = curCol; pos < text.length; pos += 1) {
          if (text[pos] === "\\") {
            pos += 1;
            continue;
          }
          if (text.startsWith(delim, pos)) {
            closed = true;
            break;
          }
        }
        curLine += 1;
        if (closed) break;
        curCol = 0;
      }
      if (closed) {
        idx = curLine;
        commitIdx = curLine;
      }
    } else if (/^\s*[rRuUbB]{0,2}(?:"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')\s*(?:#.*)?$/.test(line)) {
      idx = docStart + 1;
      commitIdx = idx;
    }
  }

  let scan = skipBlanksAndComments(idx);
  while (scan < lines.length && /^\s*from\s+__future__\s+import\b/.test(lines[scan]!)) {
    let parenDepth = 0;
    let cur = scan;
    while (cur < lines.length) {
      const text = lines[cur]!;
      const codePart = text.replace(/#.*$/, "");
      for (const ch of codePart) {
        if (ch === "(") parenDepth += 1;
        else if (ch === ")") parenDepth = Math.max(0, parenDepth - 1);
      }
      const continued = /\\\s*$/.test(codePart);
      cur += 1;
      if (parenDepth === 0 && !continued) {
        break;
      }
    }
    commitIdx = cur;
    scan = skipBlanksAndComments(cur);
  }

  return commitIdx;
}

function injectPythonHeaderAfterFutureImports(baseStudyPy: string, headerBlock: string): string {
  const normalized = baseStudyPy.replace(/\r\n/g, "\n").replace(/\r/g, "\n").trimEnd();
  if (!normalized) {
    return `${headerBlock}\n`;
  }
  const lines = normalized.split("\n");
  const insertIdx = findPythonPrologueEndLine(lines);
  const prologue = lines.slice(0, insertIdx);
  const rest = lines.slice(insertIdx);
  while (prologue.length > 0 && /^\s*$/.test(prologue[prologue.length - 1]!)) {
    prologue.pop();
  }
  while (rest.length > 0 && /^\s*$/.test(rest[0]!)) {
    rest.shift();
  }

  const parts: string[] = [];
  if (prologue.length > 0) {
    parts.push(prologue.join("\n"));
  }
  parts.push(headerBlock);
  if (rest.length > 0) {
    parts.push(rest.join("\n"));
  }
  return `${parts.join("\n\n")}\n`;
}

function injectMumax3SweepParam(mx3Input: string, spec: SolverExecutionSpec): string {
  let mx3 = mx3Input.trimEnd();
  if (!spec.sweep_param_name || !spec.sweep_param_value) {
    return `${mx3}\n`;
  }
  const pname = spec.sweep_param_name.trim();
  const pval = spec.sweep_param_value.trim();
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(pname)) {
    return `${mx3}\n`;
  }

  if (/^(?:dt|FixDt)$/i.test(pname)) {
    const secondsVal = resolveSweepNumericSi(spec);
    if (secondsVal !== null && secondsVal > 0) {
      const secondsExpr = formatScaledNumber(secondsVal);
      if (/^\s*FixDt\s*=/im.test(mx3)) {
        mx3 = mx3.replace(/^\s*FixDt\s*=.*$/im, `FixDt = ${secondsExpr}`);
      } else {
        mx3 = `FixDt = ${secondsExpr}\n${mx3}`;
      }
    }
    return `${mx3}\n`;
  }

  const axisMatch = pname.match(/^(nx|ny|nz)$/i);
  if (axisMatch) {
    const rawNum =
      spec.sweep_param_numeric !== null &&
      spec.sweep_param_numeric !== undefined &&
      Number.isFinite(spec.sweep_param_numeric)
        ? spec.sweep_param_numeric
        : parseSimpleNumberExpr(pval);
    const dimVal = rawNum !== null ? Math.round(rawNum) : Number.NaN;
    if (Number.isFinite(dimVal) && dimVal > 0) {
      const axisIdx = axisMatch[1]!.toLowerCase() === "nx" ? 0 : axisMatch[1]!.toLowerCase() === "ny" ? 1 : 2;
      const assignExact = new RegExp(`^(\\s*)(${pname})(\\s*)(:?=)\\s*.*$`, "m");
      const assignInsensitive = new RegExp(`^(\\s*)(${axisMatch[1]!})(\\s*)(:?=)\\s*.*$`, "im");
      let updatedVarAssignment = false;
      if (assignExact.test(mx3)) {
        mx3 = mx3.replace(assignExact, `$1$2$3$4 ${dimVal}`);
        updatedVarAssignment = true;
      } else if (assignInsensitive.test(mx3)) {
        mx3 = mx3.replace(assignInsensitive, `$1$2$3$4 ${dimVal}`);
        updatedVarAssignment = true;
      }
      mx3 = mx3.replace(/SetGridsize\s*\(([^)]+)\)/i, (fullMatch, innerArgs: string) => {
        const parts = splitTopLevelArgs(innerArgs);
        if (!parts || parts.length !== 3) return fullMatch;
        if (updatedVarAssignment && parts[axisIdx]!.trim().toLowerCase() === pname.toLowerCase()) {
          return fullMatch;
        }
        parts[axisIdx] = String(dimVal);
        return `SetGridsize(${parts[0]}, ${parts[1]}, ${parts[2]})`;
      });
    }
    return `${mx3}\n`;
  }

  // Generic safe numeric parameter assignment in .mx3
  const genericVal = resolveSweepNumericSi(spec);
  if (genericVal !== null) {
    const valExpr = formatScaledNumber(genericVal);
    const assignRegex = new RegExp(`^(\\s*)(${pname})(\\s*)(:?=)\\s*.*$`, "m");
    if (assignRegex.test(mx3)) {
      mx3 = mx3.replace(assignRegex, `$1$2$3$4 ${valExpr}`);
    } else {
      mx3 = `${pname} = ${valExpr}\n${mx3}`;
    }
  }
  return `${mx3}\n`;
}

export function analyzeMx3Source(mx3Source: string): Mx3TranslateResponse {
  const lines = mx3Source.split(/\r?\n/);
  let grid: [number, number, number] | null = null;
  let cell: [number, number, number] | null = null;
  let msatVal = 800e3;
  let aexVal = 13e-12;
  let ku1Val = 0.0;
  let anisUVal: [number, number, number] = [0, 0, 1];
  let enableDemag = true;
  let initialAlpha = 0.02;
  let fixDtVal: number | null = null;

  const diagnostics: ImporterDiagnosticItem[] = [];
  const extractedExpects: Mx3ExpectExpression[] = [];

  interface StagePlan {
    readonly kind: "run" | "relax" | "minimize";
    readonly durationS: number | null;
    readonly alpha: number;
    readonly resetM: [number, number, number] | null;
    readonly line: number;
  }

  const stages: StagePlan[] = [];
  let currentAlpha = initialAlpha;
  let pendingMReset: [number, number, number] | null = null;
  let seenInitialM = false;
  let seenStage = false;
  let initialMVec: [number, number, number] = [1, 0, 0];

  const recordUnsupportedExpr = (
    line: number,
    symbol: string,
    construct: string,
    rawExpr: string,
    fallbackNote: string,
  ): void => {
    const safeSnippet = sanitizeCommentText(rawExpr).slice(0, 80);
    diagnostics.push({
      line,
      construct,
      symbol,
      message:
        `Nieobslugiwane lub nienumeryczne wyrazenie '${symbol} = ${safeSnippet}' (linia ${line}). ` +
        `Zastosowano bezpieczna wartosc domyslna (${fallbackNote}) zamiast interpolacji surowego kodu.`,
      severity: "unsupported",
    });
  };

  for (let i = 0; i < lines.length; i += 1) {
    const lineNo = i + 1;
    const rawLine = lines[i] ?? "";
    const stripped = rawLine.replace(/\/\/.*$/, "").trim();
    if (!stripped) continue;

    if (/^SetGridsize\s*\(/i.test(stripped)) {
      const inner = extractCallInner(stripped.replace(/;$/, ""), /^SetGridsize\s*\(/i);
      const parts = inner !== null ? splitTopLevelArgs(inner) : null;
      if (parts && parts.length === 3) {
        const nx = parseSimpleNumberExpr(parts[0]!);
        const ny = parseSimpleNumberExpr(parts[1]!);
        const nz = parseSimpleNumberExpr(parts[2]!);
        if (nx !== null && ny !== null && nz !== null && nx > 0 && ny > 0 && nz > 0) {
          grid = [Math.round(nx), Math.round(ny), Math.round(nz)];
        } else {
          recordUnsupportedExpr(lineNo, "SetGridsize", "unsupported_numeric_expression", stripped, "32, 32, 1");
        }
      } else {
        recordUnsupportedExpr(lineNo, "SetGridsize", "unsupported_numeric_expression", stripped, "32, 32, 1");
      }
      continue;
    }

    if (/^SetCellsize\s*\(/i.test(stripped)) {
      const inner = extractCallInner(stripped.replace(/;$/, ""), /^SetCellsize\s*\(/i);
      const parts = inner !== null ? splitTopLevelArgs(inner) : null;
      if (parts && parts.length === 3) {
        const dx = parseSimpleNumberExpr(parts[0]!);
        const dy = parseSimpleNumberExpr(parts[1]!);
        const dz = parseSimpleNumberExpr(parts[2]!);
        if (dx !== null && dy !== null && dz !== null && dx > 0 && dy > 0 && dz > 0) {
          cell = [dx, dy, dz];
        } else {
          recordUnsupportedExpr(lineNo, "SetCellsize", "unsupported_numeric_expression", stripped, "4e-9, 4e-9, 4e-9");
        }
      } else {
        recordUnsupportedExpr(lineNo, "SetCellsize", "unsupported_numeric_expression", stripped, "4e-9, 4e-9, 4e-9");
      }
      continue;
    }

    const assignMatch = stripped.match(/^([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+)$/);
    if (assignMatch) {
      const lhs = assignMatch[1] ?? "";
      const rhs = (assignMatch[2] ?? "").replace(/;$/, "").trim();
      if (lhs === "Msat") {
        const parsed = parseSimpleNumberExpr(rhs);
        if (parsed !== null && parsed >= 0) {
          msatVal = parsed;
        } else {
          recordUnsupportedExpr(lineNo, "Msat", "unsupported_numeric_expression", rhs, `${msatVal}`);
        }
      } else if (lhs === "Aex") {
        const parsed = parseSimpleNumberExpr(rhs);
        if (parsed !== null && parsed >= 0) {
          aexVal = parsed;
        } else {
          recordUnsupportedExpr(lineNo, "Aex", "unsupported_numeric_expression", rhs, `${aexVal}`);
        }
      } else if (lhs === "Ku1") {
        const parsed = parseSimpleNumberExpr(rhs);
        if (parsed !== null) {
          ku1Val = parsed;
        } else {
          recordUnsupportedExpr(lineNo, "Ku1", "unsupported_numeric_expression", rhs, `${ku1Val}`);
        }
      } else if (lhs === "anisU") {
        const parsedVec = parseMx3Vector3(rhs);
        if (parsedVec !== null && (parsedVec[0] !== 0 || parsedVec[1] !== 0 || parsedVec[2] !== 0)) {
          anisUVal = parsedVec;
        } else {
          recordUnsupportedExpr(lineNo, "anisU", "unsupported_vector_expression", rhs, "(0, 0, 1)");
        }
      } else if (lhs === "EnableDemag") {
        const lower = rhs.toLowerCase();
        if (lower === "true" || lower === "1") {
          enableDemag = true;
        } else if (lower === "false" || lower === "0") {
          enableDemag = false;
        } else {
          recordUnsupportedExpr(lineNo, "EnableDemag", "unsupported_boolean_expression", rhs, String(enableDemag));
        }
      } else if (lhs === "FixDt") {
        const parsed = parseSimpleNumberExpr(rhs);
        if (parsed !== null && parsed > 0) {
          fixDtVal = parsed;
        } else {
          recordUnsupportedExpr(lineNo, "FixDt", "unsupported_numeric_expression", rhs, "None");
        }
      } else if (lhs === "alpha") {
        const parsed = parseSimpleNumberExpr(rhs);
        if (parsed === null || parsed < 0) {
          recordUnsupportedExpr(lineNo, "alpha", "unsupported_numeric_expression", rhs, `${currentAlpha}`);
        } else {
          currentAlpha = parsed;
          if (!seenStage) {
            initialAlpha = parsed;
          } else {
            diagnostics.push({
              line: lineNo,
              construct: "mid_stage_parameter_mutation",
              symbol: "alpha",
              message:
                `Zmiana tlumienia 'alpha = ${formatPythonFloat(parsed)}' po wczesniejszym etapie (linia ${lineNo}). ` +
                "Standardowy emitter.py:722 oznacza mutacje miedzy etapami jako nieobslugiwane; wygenerowany study.py wymusza jawna aktualizacje alpha.",
              severity: "unsupported",
            });
          }
        }
      } else if (lhs === "m") {
        const parsedVec = parseMx3UniformInit(rhs);
        if (parsedVec === null) {
          recordUnsupportedExpr(lineNo, "m", "unsupported_initial_magnetization", rhs, "uniform(1, 0, 0)");
        } else if (!seenStage && !seenInitialM) {
          initialMVec = parsedVec;
          seenInitialM = true;
        } else if (seenStage) {
          pendingMReset = parsedVec;
          diagnostics.push({
            line: lineNo,
            construct: "mid_stage_state_reset",
            symbol: "m",
            message:
              `Ponowne ustawienie magnetyzacji 'm = uniform(${parsedVec.join(", ")})' miedzy etapami (linia ${lineNo}). ` +
              "Standardowy emitter.py:722 pomija reset m miedzy etapami, powodujac rozbieznosc warunkow poczatkowych; wygenerowany study.py wymusza jawny reset stanu m.",
            severity: "unsupported",
          });
        }
      }
      continue;
    }

    if (/^Run\s*\(/i.test(stripped)) {
      seenStage = true;
      const inner = extractCallInner(stripped.replace(/;$/, ""), /^Run\s*\(/i);
      const parsedDur = inner !== null ? parseSimpleNumberExpr(inner) : null;
      let durationS = 1e-9;
      if (parsedDur !== null && parsedDur > 0) {
        durationS = parsedDur;
      } else {
        recordUnsupportedExpr(lineNo, "Run", "unsupported_numeric_expression", stripped, "1e-9");
      }
      stages.push({
        kind: "run",
        durationS,
        alpha: currentAlpha,
        resetM: pendingMReset,
        line: lineNo,
      });
      pendingMReset = null;
      continue;
    }

    if (/^Relax\s*\(\s*\)/i.test(stripped)) {
      seenStage = true;
      stages.push({
        kind: "relax",
        durationS: null,
        alpha: currentAlpha,
        resetM: pendingMReset,
        line: lineNo,
      });
      pendingMReset = null;
      continue;
    }

    if (/^Minimize\s*\(\s*\)/i.test(stripped)) {
      seenStage = true;
      stages.push({
        kind: "minimize",
        durationS: null,
        alpha: currentAlpha,
        resetM: pendingMReset,
        line: lineNo,
      });
      pendingMReset = null;
      continue;
    }

    const expectMatch = stripped.match(
      /^expect\s*\(\s*"([^"]+)"\s*,\s*([^,]+)\s*,\s*([^,]+)\s*,\s*([^)]+)\)/i,
    );
    if (expectMatch) {
      extractedExpects.push({
        line: lineNo,
        label: (expectMatch[1] ?? "expect").trim(),
        actual_expr: (expectMatch[2] ?? "").trim(),
        expected_value: parseSimpleNumberExpr(expectMatch[3] ?? ""),
        tolerance: parseSimpleNumberExpr(expectMatch[4] ?? ""),
      });
    }
  }

  const g = grid ?? [32, 32, 1];
  const c = cell ?? [4e-9, 4e-9, 4e-9];
  const effectiveStages: readonly StagePlan[] =
    stages.length > 0
      ? stages
      : [{ kind: "run", durationS: 1e-9, alpha: initialAlpha, resetM: null, line: 1 }];

  const fmtVec3 = (v: readonly [number, number, number]): string =>
    `(${formatPythonFloat(v[0])}, ${formatPythonFloat(v[1])}, ${formatPythonFloat(v[2])})`;

  const stageLines = effectiveStages
    .map((stage, idx) => {
      const stageIdx = idx + 1;
      const linesOut: string[] = [`    # Stage ${stageIdx} (source .mx3 line ${formatPythonInt(stage.line)})`];
      if (stage.resetM !== null) {
        linesOut.push(
          `    # FIDELITY FIX: explicit mid-stage m reset from .mx3 line ${formatPythonInt(stage.line)}`,
        );
      }
      const kindLiteral = stage.kind === "run" ? pyStringLiteral("llg") : pyStringLiteral(stage.kind);
      const durationField =
        stage.kind === "run"
          ? formatPythonFloat(stage.durationS ?? 1e-9)
          : "None";
      const resetMField =
        stage.resetM !== null ? `_normalize_vec3(${fmtVec3(stage.resetM)})` : "None";
      linesOut.push(
        `    stages_spec.append({`,
        `        "stage_index": ${formatPythonInt(stageIdx)},`,
        `        "kind": ${kindLiteral},`,
        `        "duration_s": ${durationField},`,
        `        "alpha": ${formatPythonFloat(stage.alpha)},`,
        `        "reset_m": ${resetMField},`,
        `        "source_line": ${formatPythonInt(stage.line)},`,
        `    })`,
      );
      return linesOut.join("\n");
    })
    .join("\n\n");

  const studyPy = `"""Auto-translated Fullmag Physical Study (from MuMax3 .mx3 source).

Edit this script freely. FullMagValid passes solver variant configuration via
FULLMAGVALID_SOLVER_SPEC_JSON and records execution provenance + fidelity checks.
Requires the real Fullmag Python runtime (\`import fullmag\`); raises RuntimeError
if unavailable (no synthetic fallback).
"""
from __future__ import annotations

import math
import os
from pathlib import Path
from typing import Any

from fullmagvalid_harness import load_solver_spec, record_fidelity_check, save_study_results


def _normalize_vec3(vec: tuple[float, float, float]) -> tuple[float, float, float]:
    norm = math.sqrt(vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2])
    if not math.isfinite(norm) or norm <= 0.0:
        return (1.0, 0.0, 0.0)
    return (vec[0] / norm, vec[1] / norm, vec[2] / norm)


def _vec_close(a: tuple[float, float, float], b: tuple[float, float, float], tol: float = 1e-12) -> bool:
    return all(abs(float(x) - float(y)) <= tol for x, y in zip(a, b))


def build_study_config() -> dict[str, Any]:
    spec = load_solver_spec()
    return {
        "grid": (${formatPythonInt(g[0])}, ${formatPythonInt(g[1])}, ${formatPythonInt(g[2])}),
        "cell_m": ${fmtVec3(c)},
        "Msat": ${formatPythonFloat(msatVal)},
        "Aex": ${formatPythonFloat(aexVal)},
        "Ku1": ${formatPythonFloat(ku1Val)},
        "anisU": ${fmtVec3(anisUVal)},
        "enable_demag": ${enableDemag ? "True" : "False"},
        "initial_m": _normalize_vec3(${fmtVec3(initialMVec)}),
        "fix_dt_s": ${fixDtVal !== null ? formatPythonFloat(fixDtVal) : "None"},
        "solver_spec": spec,
    }


def _build_runtime_and_discretization(fm: Any, cfg: dict[str, Any]) -> tuple[Any, Any, dict[str, object]]:
    spec = cfg["solver_spec"]
    disc = str(spec.get("discretization") or "fdm").strip().lower()
    device = str(spec.get("device") or "cpu").strip().lower()
    precision = str(spec.get("precision") or "double").strip().lower()
    exec_mode = str(spec.get("execution_mode") or "strict").strip().lower()

    is_fem = disc == "fem"
    rt = fm.backend.engine("fem" if is_fem else "fdm").mode(exec_mode).precision(precision)
    rt = rt.gpu(1) if device == "gpu" else rt.cpu()

    runtime_metadata: dict[str, object] = {}
    if is_fem:
        airbox_cfg = spec.get("fem_airbox") if isinstance(spec.get("fem_airbox"), dict) else None
        cell_m = cfg["cell_m"]
        hmax_m = float(airbox_cfg["hmax_nm"]) * 1.0e-9 if airbox_cfg and "hmax_nm" in airbox_cfg else max(cell_m)
        disc_hints = fm.DiscretizationHints(fem=fm.FEM(order=1, maximum_element_size=hmax_m))
        if airbox_cfg is not None:
            runtime_metadata["fem_airbox"] = dict(airbox_cfg)
    else:
        if device == "gpu" and precision == "single":
            rt = rt.precision_policy(fm.FdmPrecisionPolicy.SINGLE_STORAGE_FP64_REDUCTION)
        else:
            rt = rt.precision_policy(fm.FdmPrecisionPolicy.FULL_DOUBLE)
        disc_hints = fm.DiscretizationHints(fdm=fm.FDM(default_cell=cfg["cell_m"]))

    return rt, disc_hints, runtime_metadata


def main() -> None:
    cfg = build_study_config()
    spec = cfg["solver_spec"]
    out_dir = Path(os.environ.get("TESTLAB_OUTPUT_DIR") or Path.cwd())

    try:
        import fullmag as fm
    except ImportError as exc:
        raise RuntimeError(
            "Fullmag Python API ('fullmag') is not installed or not on PYTHONPATH. "
            "Auto-translated study requires the real Fullmag runtime (no synthetic fallback)."
        ) from exc

    disc = str(spec.get("discretization") or "fdm").strip().lower()
    device = str(spec.get("device") or "cpu").strip().lower()
    precision = str(spec.get("precision") or "double").strip().lower()
    exec_mode = str(spec.get("execution_mode") or "strict").strip().lower()
    integrator = str(spec.get("integrator") or "rk4").strip().lower()
    runtime, disc_hints, runtime_metadata = _build_runtime_and_discretization(fm, cfg)

    nx, ny, nz = cfg["grid"]
    dx, dy, dz = cfg["cell_m"]
    sample_geom = fm.Box(size=(nx * dx, ny * dy, nz * dz), name="sample")
    energy_terms = [fm.Exchange()] + ([fm.Demag()] if cfg["enable_demag"] else [])

    fidelity_checks: list[dict[str, Any]] = []
    stages_spec: list[dict[str, Any]] = []

${stageLines}

    dt_s = cfg["fix_dt_s"]
    sweep_name = str(spec.get("sweep_param_name") or "").strip().lower()
    if sweep_name in ("dt", "fixdt") and spec.get("sweep_param_si") is not None:
        dt_s = float(spec["sweep_param_si"])

    current_m0 = cfg["initial_m"]
    x_t: list[float] = []
    mx_vals: list[float] = []
    my_vals: list[float] = []
    mz_vals: list[float] = []
    e_total_vals: list[float] = []
    t_offset_s = 0.0
    last_result: Any = None

    for st_cfg in stages_spec:
        idx = int(st_cfg["stage_index"])
        alpha = float(st_cfg["alpha"])
        if st_cfg["reset_m"] is not None:
            current_m0 = st_cfg["reset_m"]

        mat = fm.Material(
            name=f"stage_{idx}_mat",
            Ms=cfg["Msat"],
            A=cfg["Aex"],
            alpha=alpha,
            Ku1=cfg["Ku1"],
            anisU=cfg["anisU"],
        )
        magnet = fm.Ferromagnet(
            name="sample",
            object_id="sample",
            geometry=sample_geom,
            material=mat,
            m0=fm.init.UniformMagnetization(current_m0),
        )

        if st_cfg["kind"] == "llg":
            duration_s = float(st_cfg["duration_s"])
            sample_every = max(dt_s or 1e-12, duration_s / 50.0)
            llg_kwargs: dict[str, Any] = {"integrator": integrator}
            if dt_s is not None:
                llg_kwargs["fixed_timestep"] = dt_s
            study: Any = fm.TimeEvolution(
                dynamics=fm.LLG(**llg_kwargs),
                outputs=[
                    fm.SaveScalar("E_total", every=sample_every),
                    fm.SaveScalar("mx", every=sample_every),
                    fm.SaveScalar("my", every=sample_every),
                    fm.SaveScalar("mz", every=sample_every),
                ],
            )
        else:
            study = fm.Relaxation()

        prob = fm.Problem(
            name=f"mx3_stage_{idx}",
            magnets=[magnet],
            energy=energy_terms,
            study=study,
            discretization=disc_hints,
            runtime=runtime,
            runtime_metadata=dict(runtime_metadata),
        )

        obs_m0 = tuple(float(c) for c in prob.magnets[0].m0.value)
        obs_alpha = float(prob.magnets[0].material.alpha)
        if st_cfg["reset_m"] is not None:
            record_fidelity_check(
                fidelity_checks,
                check_id=f"stage_{idx}_m_reset",
                label=f"Stage {idx} explicit magnetization reset",
                expected=list(current_m0),
                observed=list(obs_m0),
                passed=_vec_close(obs_m0, current_m0),
                severity="error",
                source_line=int(st_cfg["source_line"]),
            )
        record_fidelity_check(
            fidelity_checks,
            check_id=f"stage_{idx}_alpha",
            label=f"Stage {idx} damping alpha",
            expected=alpha,
            observed=obs_alpha,
            passed=math.isclose(obs_alpha, alpha, rel_tol=0.0, abs_tol=1e-12),
            severity="error",
            source_line=int(st_cfg["source_line"]),
        )

        run_kwargs: dict[str, Any] = {"output_dir": str(out_dir / f"stage_{idx}")}
        if st_cfg["kind"] == "llg":
            run_kwargs["until"] = float(st_cfg["duration_s"])
        res = fm.Simulation(prob).run(**run_kwargs)
        if getattr(res, "status", None) == "not-executable" or not getattr(res, "steps", None):
            notes = "; ".join(str(n) for n in getattr(res, "notes", ()))
            raise RuntimeError(
                f"Fullmag native solver runtime unavailable for stage {idx} "
                f"(status={getattr(res, 'status', None)!r}, notes={notes!r}). "
                "Silent fallback or synthetic results are strictly forbidden."
            )

        resolved_prec = getattr(res.precision, "value", str(getattr(res, "precision", precision))).lower()
        if resolved_prec != precision:
            raise RuntimeError(
                f"Precision fallback detected in stage {idx}: "
                f"requested={precision!r}, resolved={resolved_prec!r}."
            )

        for step in res.steps:
            t_val = t_offset_s + float(step.time)
            if x_t and t_val <= x_t[-1]:
                continue
            x_t.append(t_val)
            mx_vals.append(float(step.mx))
            my_vals.append(float(step.my))
            mz_vals.append(float(step.mz))
            e_total_vals.append(float(step.e_total))

        if st_cfg["kind"] == "llg":
            t_offset_s += float(st_cfg["duration_s"])
        elif res.steps:
            t_offset_s += float(res.steps[-1].time)
        last_result = res

    if last_result is None or not last_result.steps:
        raise RuntimeError("No simulation steps were produced by Fullmag runtime.")

    final_step = last_result.steps[-1]
    observables: dict[str, Any] = {
        "stages_executed": len(stages_spec),
        "mx_final": float(final_step.mx),
        "my_final": float(final_step.my),
        "mz_final": float(final_step.mz),
        "e_total_final": float(final_step.e_total),
    }
    series: dict[str, Any] = {
        "x_label": "t",
        "x_unit": "s",
        "x": x_t,
        "channels": {
            "mx": {"unit": "1", "values": mx_vals},
            "my": {"unit": "1", "values": my_vals},
            "mz": {"unit": "1", "values": mz_vals},
            "e_total": {"unit": "J", "values": e_total_vals},
        },
    }
    resolved_spec: dict[str, Any] = {
        "engine": "fullmag",
        "discretization": disc,
        "device": device,
        "precision": getattr(last_result.precision, "value", precision),
        "execution_mode": getattr(last_result.mode, "value", exec_mode),
        "integrator": integrator,
        **({"fem_demag": spec.get("fem_demag")} if disc == "fem" and spec.get("fem_demag") else {}),
    }
    save_study_results(
        out_dir=out_dir,
        spec=spec,
        observables=observables,
        series=series,
        fidelity_checks=fidelity_checks,
        resolved_spec=resolved_spec,
    )


if __name__ == "__main__":
    main()
`;

  const fidelityStatus: FidelityStatusKind =
    diagnostics.length > 0 ? "warning" : "verified";

  return {
    translator_source: "static_analyzer",
    study_py: studyPy,
    diagnostics,
    fidelity_status: fidelityStatus,
    extracted_expects: extractedExpects,
    detected_grid: grid,
    detected_cell_m: cell,
    stages_detected: effectiveStages.length,
  };
}

export function generateVariantScript(
  baseStudyPy: string,
  spec: SolverExecutionSpec,
  referenceMx3?: string | null,
): string {
  if (spec.engine === "mumax3") {
    const mx3 = referenceMx3 ?? "// MuMax3 reference script\n";
    return injectMumax3SweepParam(mx3, spec);
  }

  const disc = spec.discretization ?? "fdm";
  const isFem = disc === "fem";
  const demagStrategy = isFem ? (spec.fem_demag ?? "poisson_robin") : null;
  const airbox =
    isFem && demagStrategy !== "fredkin_koehler"
      ? (spec.fem_airbox ?? DEFAULT_AIRBOX)
      : null;

  const femBlock = isFem
    ? airbox
      ? [
          "# ── FEM Geometry, Gmsh Mesh & Airbox Configuration (editable) ──",
          `FEM_DEMAG_STRATEGY = ${pyStringLiteral(String(demagStrategy))}`,
          "FEM_AIRBOX_CONFIG = {",
          `    "padding_factor": ${formatSafePythonNumber(airbox.padding_factor, DEFAULT_AIRBOX.padding_factor)},`,
          `    "boundary": ${pyStringLiteral(String(airbox.boundary))},`,
          `    "hmax_nm": ${formatSafePythonNumber(airbox.hmax_nm, DEFAULT_AIRBOX.hmax_nm)},`,
          `    "hmin_nm": ${formatSafePythonNumber(airbox.hmin_nm ?? 2.0, 2.0)},`,
          `    "growth_rate": ${formatSafePythonNumber(airbox.growth_rate, DEFAULT_AIRBOX.growth_rate)},`,
          "}",
          "# Fullmag FEM uses fm.Airbox(padding_factor=..., boundary=...) + fm.GmshMesh(hmax=...)",
        ].join("\n")
      : [
          "# ── FEM Fredkin-Koehler Configuration (body-only mesh, NO Airbox) ──",
          'FEM_DEMAG_STRATEGY = "fredkin_koehler"',
          "FEM_AIRBOX_CONFIG = None",
          "# Fredkin-Koehler BEM-FEM requires body-only Gmsh mesh without Airbox.",
        ].join("\n")
    : [
        "# ── FDM Structured Grid Configuration ──",
        `FDM_PRECISION_POLICY = ${pyStringLiteral(
          spec.device === "gpu" && spec.precision === "single"
            ? FDM_CUDA_FP32_PRECISION_POLICY_ID
            : "full_double.v1",
        )}`,
      ].join("\n");

  const safeLabel = sanitizeCommentText(spec.label ?? solverSpecToProfileKey(spec));
  const safeEngine = sanitizeCommentText(String(spec.engine));
  const safeDisc = sanitizeCommentText(String(disc));
  const safeDevice = sanitizeCommentText(String(spec.device));
  const safePrecision = sanitizeCommentText(String(spec.precision));

  const header = [
    `# Auto-generated FullMagValid v3 variant script`,
    `# Variant: ${safeLabel}`,
    `# Target: engine=${safeEngine} discretization=${safeDisc} device=${safeDevice} precision=${safePrecision}`,
    "import os",
    "import json",
    "",
    `VARIANT_DEFAULT_SPEC = json.loads(${pyStringLiteral(JSON.stringify(spec))})`,
    'os.environ.setdefault("FULLMAGVALID_SOLVER_SPEC_JSON", json.dumps(VARIANT_DEFAULT_SPEC))',
    "",
    femBlock,
    "",
    "# ── Base Physical Study Script ──",
  ].join("\n");

  return injectPythonHeaderAfterFutureImports(baseStudyPy, header);
}

function chooseWorkerHint(
  spec: SolverExecutionSpec,
  availableNodes: readonly RunnerNodeRecord[],
): string {
  if (spec.engine === "mumax3") {
    const mumaxNode = availableNodes.find(
      (node) => node.gpu_available && node.capabilities.includes("mumax3"),
    );
    if (mumaxNode) return `${mumaxNode.display_name} (${mumaxNode.gpu_label ?? "CUDA GPU"})`;
    const gpuNode = availableNodes.find((node) => node.gpu_available);
    if (gpuNode) return `${gpuNode.display_name} (${gpuNode.gpu_label ?? "CUDA GPU"})`;
    return "MuMax3 Oracle GPU Worker (env-mumax3-oracle)";
  }
  if (spec.device === "gpu") {
    const gpuNode = availableNodes.find((node) => node.gpu_available);
    if (gpuNode) return `${gpuNode.display_name} (${gpuNode.gpu_label ?? "CUDA GPU"})`;
    return "Fullmag Solver GPU Worker (env-fullmag-solver-gpu)";
  }
  const cpuNode = availableNodes.find((node) => !node.gpu_available) ?? availableNodes[0];
  if (cpuNode) return `${cpuNode.display_name} (CPU)`;
  return "Fullmag Solver CPU Worker (env-fullmag-solver)";
}

export function renderVariantPlan(
  req: RenderVariantsRequest,
  availableNodes: readonly RunnerNodeRecord[] = [],
): RenderVariantsResponse {
  const capabilities = getPlannerCapabilityMatrix();
  const sweepPoints =
    req.sweep_points && req.sweep_points.length > 0
      ? req.sweep_points
      : [{ label: "baseline", value: Number.NaN }];
  const hasSweep = Boolean(req.sweep_param_name && req.sweep_points && req.sweep_points.length > 0);

  const jobs: RenderedVariantJobPreview[] = [];
  let jobIndex = 0;

  if (req.include_mumax3_oracle) {
    const oraclePoints =
      hasSweep && req.mumax3_include_sweep ? sweepPoints : [sweepPoints[0]!];
    for (const pt of oraclePoints) {
      jobIndex += 1;
      const spec: SolverExecutionSpec = {
        engine: "mumax3",
        variant_id: "mumax3-oracle",
        label: hasSweep && req.mumax3_include_sweep
          ? `MuMax3 Oracle (${req.sweep_param_name}=${pt.label})`
          : "MuMax3 Oracle (CUDA FP32)",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        oracle_cache_policy: req.mumax3_force_rerun ? "force_rerun" : "reuse_by_script_hash",
        sweep_param_name: hasSweep && req.mumax3_include_sweep ? req.sweep_param_name ?? null : null,
        sweep_param_value: hasSweep && req.mumax3_include_sweep ? pt.label : null,
        sweep_param_numeric:
          hasSweep && req.mumax3_include_sweep && Number.isFinite(pt.value) ? pt.value : null,
        sweep_param_unit: hasSweep && req.mumax3_include_sweep ? req.sweep_param_unit ?? null : null,
      };
      const effectiveScript = generateVariantScript(req.study_py, spec, req.reference_mx3);
      const legality = checkSolverSpecLegality(spec);
      jobs.push({
        job_index: jobIndex,
        node_id: `oracle-${jobIndex}`,
        variant_id: "mumax3-oracle",
        label: spec.label ?? "MuMax3 Oracle",
        spec,
        script_filename: hasSweep && req.mumax3_include_sweep
          ? `variants/oracle_${jobIndex}.mx3`
          : "reference.mx3",
        script_source: "reference_mx3",
        effective_script: effectiveScript,
        blocked: !legality.supported,
        block_reason: legality.supported ? null : legality.reason,
        target_environment_id: "env-mumax3-oracle",
        preferred_worker_hint: chooseWorkerHint(spec, availableNodes),
        cache_policy: req.mumax3_force_rerun
          ? "Wymuszony rerun (bez cache)"
          : "Cache niezalezny od commita Fullmaga (hash .mx3 + wersja MuMax3)",
      });
    }
  }

  for (const variant of req.variants) {
    if (!variant.enabled) continue;
    for (const pt of sweepPoints) {
      jobIndex += 1;
      const sweepActive = hasSweep && Number.isFinite(pt.value);
      const mergedSpec: SolverExecutionSpec = {
        ...variant.spec,
        variant_id: variant.variant_id,
        label: sweepActive
          ? `${variant.label} (${req.sweep_param_name}=${pt.label})`
          : variant.label,
        sweep_param_name: sweepActive ? req.sweep_param_name ?? null : null,
        sweep_param_value: sweepActive ? pt.label : null,
        sweep_param_numeric: sweepActive ? pt.value : null,
        sweep_param_unit: sweepActive ? req.sweep_param_unit ?? null : null,
        effective_script_source: variant.override_script ? "user_override" : "auto_generated",
      };
      const legality = checkSolverSpecLegality(mergedSpec);
      const effectiveScript = variant.override_script
        ? variant.override_script
        : generateVariantScript(req.study_py, mergedSpec, req.reference_mx3);
      const safeVariantSlug = variant.variant_id.replace(/[^a-zA-Z0-9_-]/g, "_");
      const safePtSlug = sweepActive ? `_${pt.label.replace(/[^a-zA-Z0-9_-]/g, "_")}` : "";
      jobs.push({
        job_index: jobIndex,
        node_id: `node-${safeVariantSlug}${safePtSlug}-${jobIndex}`,
        variant_id: variant.variant_id,
        label: mergedSpec.label ?? variant.label,
        spec: mergedSpec,
        script_filename: `variants/${safeVariantSlug}${safePtSlug}.py`,
        script_source: variant.override_script ? "user_override" : "auto_generated",
        effective_script: effectiveScript,
        blocked: !legality.supported,
        block_reason: legality.supported ? null : legality.reason,
        target_environment_id: solverSpecToEnvironmentId(mergedSpec),
        preferred_worker_hint: chooseWorkerHint(mergedSpec, availableNodes),
        cache_policy: `Klucz: commit + spec (${mergedSpec.discretization ?? "fdm"}/${mergedSpec.device}/${mergedSpec.precision}) + skrypt`,
      });
    }
  }

  const runnable = jobs.filter((j) => !j.blocked);
  const blocked = jobs.filter((j) => j.blocked);

  const workerMap = new Map<
    string,
    { worker_hint: string; environment_id: string; job_count: number }
  >();
  for (const job of runnable) {
    const key = `${job.target_environment_id}::${job.preferred_worker_hint}`;
    const existing = workerMap.get(key);
    if (existing) {
      existing.job_count += 1;
    } else {
      workerMap.set(key, {
        worker_hint: job.preferred_worker_hint,
        environment_id: job.target_environment_id,
        job_count: 1,
      });
    }
  }

  return {
    total_simulations: jobs.length,
    runnable_simulations: runnable.length,
    blocked_simulations: blocked.length,
    jobs,
    worker_summary: [...workerMap.values()],
    capabilities,
  };
}
