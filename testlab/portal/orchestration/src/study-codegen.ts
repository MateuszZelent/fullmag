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
  let dindVal = 0.0;
  let dbulkVal = 0.0;
  let initialBExt: [number, number, number] | null = null;
  let currentBExt: [number, number, number] | null = null;
  let enableDemag = true;
  let initialAlpha = 0.02;
  let fixDtVal: number | null = null;
  let tableAutoSaveS: number | null = null;

  const diagnostics: ImporterDiagnosticItem[] = [];
  const extractedExpects: Mx3ExpectExpression[] = [];

  interface StagePlan {
    readonly kind: "run" | "relax" | "minimize";
    readonly durationS: number | null;
    readonly alpha: number;
    readonly resetM: [number, number, number] | null;
    readonly bExt: [number, number, number] | null;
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

    if (/^TableAutoSave\s*\(/i.test(stripped)) {
      const inner = extractCallInner(stripped.replace(/;$/, ""), /^TableAutoSave\s*\(/i);
      const parsed = inner !== null ? parseSimpleNumberExpr(inner) : null;
      if (parsed !== null && parsed > 0) {
        tableAutoSaveS = parsed;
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
      } else if (lhs === "Dind") {
        const parsed = parseSimpleNumberExpr(rhs);
        if (parsed !== null) dindVal = parsed;
      } else if (lhs === "Dbulk") {
        const parsed = parseSimpleNumberExpr(rhs);
        if (parsed !== null) dbulkVal = parsed;
      } else if (lhs === "B_ext") {
        const parsedVec = parseMx3Vector3(rhs);
        if (parsedVec !== null) {
          currentBExt = parsedVec;
          if (!seenStage) {
            initialBExt = parsedVec;
          }
        } else {
          recordUnsupportedExpr(lineNo, "B_ext", "unsupported_vector_expression", rhs, "(0, 0, 0)");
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
                "Standardowy emitter.py:722 oznacza mutacje miedzy etapami jako nieobslugiwane; wygenerowany skrypt Fullmaga aktualizuje film.alpha przed kolejnym etapem.",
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
              "Standardowy emitter.py:722 pomija reset m miedzy etapami, powodujac rozbieznosc warunkow poczatkowych; wygenerowany skrypt Fullmaga wykonuje jawny reset film.m przed kolejnym etapem.",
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
        bExt: currentBExt,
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
        bExt: currentBExt,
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
        bExt: currentBExt,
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
  const lx = g[0] * c[0];
  const ly = g[1] * c[1];
  const lz = g[2] * c[2];
  const effectiveStages: readonly StagePlan[] =
    stages.length > 0
      ? stages
      : [{ kind: "run", durationS: 1e-9, alpha: initialAlpha, resetM: null, bExt: initialBExt, line: 1 }];

  const fmtVec3 = (v: readonly [number, number, number]): string =>
    `(${formatPythonFloat(v[0])}, ${formatPythonFloat(v[1])}, ${formatPythonFloat(v[2])})`;

  const outLines: string[] = [
    '"""Auto-translated Fullmag physical study from MuMax3 (.mx3).',
    "",
    `Grid: ${g[0]} x ${g[1]} x ${g[2]} cells (${formatScaledNumber(c[0])} x ${formatScaledNumber(c[1])} x ${formatScaledNumber(c[2])} m),`,
    `domain: ${formatScaledNumber(lx)} x ${formatScaledNumber(ly)} x ${formatScaledNumber(lz)} m.`,
    '"""',
    "",
    "import fullmag as fm",
    "",
    'study = fm.study("mx3_translated_study")',
    'study.engine("fdm")',
    'study.device("gpu", precision="double")',
    'study.mode("strict")',
    "",
    "study.universe(",
    '    mode="manual",',
    `    size=(${formatScaledNumber(lx)}, ${formatScaledNumber(ly)}, ${formatScaledNumber(lz)}),`,
    "    center=(0.0, 0.0, 0.0),",
    "    padding=(0.0, 0.0, 0.0),",
    ")",
    `study.cell(${formatScaledNumber(c[0])}, ${formatScaledNumber(c[1])}, ${formatScaledNumber(c[2])})`,
    "",
    `film = study.geometry(fm.Box(${formatScaledNumber(lx)}, ${formatScaledNumber(ly)}, ${formatScaledNumber(lz)}), name="film")`,
    `film.Ms = ${formatScaledNumber(msatVal)}`,
    `film.Aex = ${formatScaledNumber(aexVal)}`,
  ];

  if (ku1Val !== 0.0) {
    outLines.push(`film.Ku1 = ${formatScaledNumber(ku1Val)}`);
    outLines.push(`film.anisU = ${fmtVec3(anisUVal)}`);
  }
  if (dindVal !== 0.0) {
    outLines.push(`film.Dind = ${formatScaledNumber(dindVal)}`);
  }
  if (dbulkVal !== 0.0) {
    outLines.push(`film.Dbulk = ${formatScaledNumber(dbulkVal)}`);
  }
  outLines.push(`film.alpha = ${formatPythonFloat(effectiveStages[0]!.alpha)}`);
  outLines.push(`film.m = fm.init.UniformMagnetization(${fmtVec3(initialMVec)})`);
  outLines.push("");

  const vec3Equal = (
    a: readonly [number, number, number] | null,
    b: readonly [number, number, number] | null,
  ): boolean => {
    const va = a ?? [0, 0, 0];
    const vb = b ?? [0, 0, 0];
    return (
      Math.abs(va[0] - vb[0]) <= 1e-18 &&
      Math.abs(va[1] - vb[1]) <= 1e-18 &&
      Math.abs(va[2] - vb[2]) <= 1e-18
    );
  };

  if (initialBExt !== null && (initialBExt[0] !== 0 || initialBExt[1] !== 0 || initialBExt[2] !== 0)) {
    outLines.push(
      `study.b_ext(${formatScaledNumber(initialBExt[0])}, ${formatScaledNumber(initialBExt[1])}, ${formatScaledNumber(initialBExt[2])})`,
    );
  }
  outLines.push("study.exchange()");
  if (enableDemag) {
    outLines.push("study.demag()");
  } else {
    outLines.push("study.disable_demag()");
  }

  const solverArgs: string[] = ['integrator="rk4"'];
  if (fixDtVal !== null) {
    solverArgs.push(`fix_dt=${formatScaledNumber(fixDtVal)}`);
  }
  outLines.push(`study.solver(${solverArgs.join(", ")})`);

  const saveEvery = tableAutoSaveS ?? 20.0e-12;
  outLines.push("");
  outLines.push(`study.save("E_total", every=${formatScaledNumber(saveEvery)})`);
  if (ku1Val !== 0.0) {
    outLines.push(`study.save("E_ani", every=${formatScaledNumber(saveEvery)})`);
  }
  outLines.push(`study.save("m", every=${formatScaledNumber(saveEvery)})`);

  let prevAlpha = effectiveStages[0]!.alpha;
  let prevBExt: [number, number, number] | null = initialBExt;
  for (let idx = 0; idx < effectiveStages.length; idx += 1) {
    const st = effectiveStages[idx]!;
    const stageNum = idx + 1;
    outLines.push("");
    const hasReset = st.resetM !== null;
    const hasAlphaChange = idx > 0 && Math.abs(st.alpha - prevAlpha) > 1e-15;
    const hasBExtChange = idx > 0 && !vec3Equal(st.bExt, prevBExt);
    if (hasReset || hasAlphaChange || hasBExtChange) {
      outLines.push(
        `# Stage ${stageNum} (.mx3 line ${formatPythonInt(st.line)}) — FIDELITY FIX: explicit state/parameter update`,
      );
    } else {
      outLines.push(`# Stage ${stageNum} (.mx3 line ${formatPythonInt(st.line)})`);
    }
    if (st.resetM !== null) {
      outLines.push(`film.m = fm.init.UniformMagnetization(${fmtVec3(st.resetM)})`);
    }
    if (hasAlphaChange) {
      outLines.push(`film.alpha = ${formatPythonFloat(st.alpha)}`);
    }
    if (hasBExtChange) {
      const nextB = st.bExt ?? [0, 0, 0];
      outLines.push(
        `study.b_ext(${formatScaledNumber(nextB[0])}, ${formatScaledNumber(nextB[1])}, ${formatScaledNumber(nextB[2])})`,
      );
    }
    prevAlpha = st.alpha;
    prevBExt = st.bExt;

    if (st.kind === "run") {
      outLines.push(
        `study.stages.add_run(${formatScaledNumber(st.durationS ?? 1e-9)}, stage_id="stage_${formatPythonInt(stageNum)}")`,
      );
    } else if (st.kind === "relax") {
      outLines.push(
        `study.stages.add_relax(stage_id="relax_${formatPythonInt(stageNum)}", algorithm="projected_gradient_bb", max_steps=6000, tolT=1.0e-6)`,
      );
    } else {
      outLines.push(
        `study.stages.add_minimize(stage_id="minimize_${formatPythonInt(stageNum)}", tolT=1.0e-6, max_steps=50000)`,
      );
    }
  }

  const studyPy = `${outLines.join("\n")}\n`;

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

function stripCallStatement(source: string, callRegex: RegExp): string {
  const lines = source.split("\n");
  const out: string[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i]!;
    if (callRegex.test(line)) {
      let depth = 0;
      let started = false;
      while (i < lines.length) {
        const cur = lines[i]!.replace(/#.*$/, "");
        for (const ch of cur) {
          if (ch === "(") {
            depth += 1;
            started = true;
          } else if (ch === ")") {
            depth = Math.max(0, depth - 1);
          }
        }
        i += 1;
        if (started && depth === 0) break;
      }
      continue;
    }
    out.push(line);
    i += 1;
  }
  return out.join("\n");
}

function replaceOrInsertCall(
  source: string,
  callRegex: RegExp,
  replacement: string,
  anchorRegex: RegExp,
  position: "after" | "before" = "after",
): string {
  const lines = source.split("\n");
  for (let i = 0; i < lines.length; i += 1) {
    if (callRegex.test(lines[i]!)) {
      let endIdx = i;
      let depth = 0;
      let started = false;
      while (endIdx < lines.length) {
        const cur = lines[endIdx]!.replace(/#.*$/, "");
        for (const ch of cur) {
          if (ch === "(") {
            depth += 1;
            started = true;
          } else if (ch === ")") {
            depth = Math.max(0, depth - 1);
          }
        }
        if (started && depth === 0) break;
        endIdx += 1;
      }
      const next = [...lines.slice(0, i), ...replacement.split("\n"), ...lines.slice(endIdx + 1)];
      return next.join("\n");
    }
  }

  for (let i = 0; i < lines.length; i += 1) {
    if (anchorRegex.test(lines[i]!)) {
      let endIdx = i;
      let depth = 0;
      let started = false;
      while (endIdx < lines.length) {
        const cur = lines[endIdx]!.replace(/#.*$/, "");
        for (const ch of cur) {
          if (ch === "(") {
            depth += 1;
            started = true;
          } else if (ch === ")") {
            depth = Math.max(0, depth - 1);
          }
        }
        if (started && depth === 0) break;
        endIdx += 1;
      }
      const insertAt = position === "after" ? endIdx + 1 : i;
      const next = [...lines.slice(0, insertAt), ...replacement.split("\n"), ...lines.slice(insertAt)];
      return next.join("\n");
    }
  }
  return `${source.trimEnd()}\n${replacement}\n`;
}

function extractBoxSizeExprsFromStudy(source: string): [string, string, string] | null {
  const boxMatch = source.match(/fm\.Box\s*\(([^)]+)\)/);
  if (boxMatch?.[1]) {
    const inner = boxMatch[1].replace(/size\s*=\s*\(([^)]+)\)/, "$1");
    const parts = splitTopLevelArgs(inner);
    if (parts && parts.length >= 3) {
      const exprs = parts.slice(0, 3).map((p) => p.replace(/^[A-Za-z_]\w*\s*=\s*/, "").trim());
      if (exprs.every((e) => e.length > 0 && !/[\r\n;#]/.test(e))) {
        return [exprs[0]!, exprs[1]!, exprs[2]!];
      }
    }
  }
  const uniMatch = source.match(/size\s*=\s*\(\s*([^,()]+)\s*,\s*([^,()]+)\s*,\s*([^,()]+)\s*\)/);
  if (uniMatch) {
    const exprs = [uniMatch[1]!.trim(), uniMatch[2]!.trim(), uniMatch[3]!.trim()];
    if (exprs.every((e) => e.length > 0 && !/[\r\n;#]/.test(e))) {
      return [exprs[0]!, exprs[1]!, exprs[2]!];
    }
  }
  return null;
}

function formatSweepPointTag(paramName: string, ptLabel: string): string {
  const cleanParam = paramName.trim();
  const cleanLabel = ptLabel.trim();
  if (cleanLabel.toLowerCase().startsWith(`${cleanParam.toLowerCase()}=`)) {
    return cleanLabel;
  }
  return `${cleanParam}=${cleanLabel}`;
}

function updateStudySolverCall(
  source: string,
  studyVar: string,
  integrator: string | null | undefined,
  sweepDtS: number | null,
): string {
  const solverRe = new RegExp(`^(\\s*)${studyVar}\\.solver\\(([^\\n)]*)\\)`, "m");
  const match = source.match(solverRe);
  if (!match) {
    const parts: string[] = [];
    if (integrator) parts.push(`integrator=${pyStringLiteral(integrator)}`);
    if (sweepDtS !== null) parts.push(`fix_dt=${formatScaledNumber(sweepDtS)}`);
    if (parts.length === 0) return source;
    return replaceOrInsertCall(
      source,
      new RegExp(`^\\s*${studyVar}\\.solver\\(`),
      `${studyVar}.solver(${parts.join(", ")})`,
      new RegExp(`^\\s*${studyVar}\\.(?:demag|disable_demag|exchange)\\(`),
      "after",
    );
  }

  let argsText = (match[2] ?? "").trim();
  if (integrator) {
    if (/\bintegrator\s*=/.test(argsText)) {
      argsText = argsText.replace(/\bintegrator\s*=\s*(?:"[^"]*"|'[^']*')/, `integrator=${pyStringLiteral(integrator)}`);
    } else {
      argsText = argsText ? `${argsText}, integrator=${pyStringLiteral(integrator)}` : `integrator=${pyStringLiteral(integrator)}`;
    }
  }
  if (sweepDtS !== null) {
    const dtLiteral = formatScaledNumber(sweepDtS);
    if (/\bfix_dt\s*=/.test(argsText)) {
      argsText = argsText.replace(/\bfix_dt\s*=\s*[^,)]+/, `fix_dt=${dtLiteral}`);
    } else {
      argsText = argsText ? `${argsText}, fix_dt=${dtLiteral}` : `fix_dt=${dtLiteral}`;
    }
  }
  return source.replace(solverRe, `$1${studyVar}.solver(${argsText})`);
}

function safePositiveNumber(val: unknown, fallback: number): number {
  const num = typeof val === "number" ? val : Number(val);
  return Number.isFinite(num) && num > 0 ? num : fallback;
}

function transformCanonicalStudyScript(baseStudyPy: string, spec: SolverExecutionSpec): string {
  const studyMatch = baseStudyPy.match(/^\s*([A-Za-z_]\w*)\s*=\s*fm\.study\s*\(/m);
  const studyVar = studyMatch?.[1] ?? "study";
  const bodyMatch = baseStudyPy.match(
    new RegExp(`^\\s*([A-Za-z_]\\w*)\\s*=\\s*${studyVar}\\.geometry\\s*\\(`, "m"),
  );
  const bodyVar = bodyMatch?.[1] ?? "film";

  const disc = spec.discretization ?? "fdm";
  const isFem = disc === "fem";
  const demagStrategy = isFem ? (spec.fem_demag ?? "poisson_robin") : null;
  const airbox =
    isFem && demagStrategy !== "fredkin_koehler"
      ? (spec.fem_airbox ?? DEFAULT_AIRBOX)
      : null;

  const boxSizeExprs = extractBoxSizeExprsFromStudy(baseStudyPy);
  const boxDims: [number, number, number] | null = (() => {
    if (!boxSizeExprs) return null;
    const lx = parseSimpleNumberExpr(boxSizeExprs[0]);
    const ly = parseSimpleNumberExpr(boxSizeExprs[1]);
    const lz = parseSimpleNumberExpr(boxSizeExprs[2]);
    if (lx !== null && ly !== null && lz !== null && lx > 0 && ly > 0 && lz > 0) {
      return [lx, ly, lz];
    }
    return null;
  })();
  let code = baseStudyPy.replace(/\r\n/g, "\n").replace(/\r/g, "\n").trimEnd();

  // Strip any previous auto-generated variant banner comments to stay idempotent.
  code = code.replace(/^(?:# FullMagValid variant:.*\n|# Target:.*\n)+/m, "");

  // 1. Engine, Device + Precision, Execution Mode
  code = replaceOrInsertCall(
    code,
    new RegExp(`^\\s*${studyVar}\\.engine\\(`),
    `${studyVar}.engine(${pyStringLiteral(isFem ? "fem" : "fdm")})`,
    new RegExp(`^\\s*${studyVar}\\s*=\\s*fm\\.study\\(`),
    "after",
  );
  code = replaceOrInsertCall(
    code,
    new RegExp(`^\\s*${studyVar}\\.device\\(`),
    `${studyVar}.device(${pyStringLiteral(spec.device)}, precision=${pyStringLiteral(spec.precision)})`,
    new RegExp(`^\\s*${studyVar}\\.engine\\(`),
    "after",
  );
  code = replaceOrInsertCall(
    code,
    new RegExp(`^\\s*${studyVar}\\.mode\\(`),
    `${studyVar}.mode(${pyStringLiteral(spec.execution_mode ?? "strict")})`,
    new RegExp(`^\\s*${studyVar}\\.device\\(`),
    "after",
  );

  // 2. Sweep parameter updates (dt, nx/ny/nz, or matching top-level numeric constant)
  const sweepName = (spec.sweep_param_name ?? "").trim();
  const sweepSi = resolveSweepNumericSi(spec);
  let sweepDtS: number | null = null;
  if (sweepName && sweepSi !== null) {
    if (/^(?:dt|fix_dt|fixdt)$/i.test(sweepName)) {
      sweepDtS = sweepSi;
      if (/^\s*DT\s*=\s*[^\n]+$/m.test(code)) {
        code = code.replace(/^(\s*DT\s*=\s*)[^\n]+$/m, `$1${formatScaledNumber(sweepSi)}`);
      }
    } else if (/^(?:nx|ny|nz)$/i.test(sweepName)) {
      const dimInt = Math.max(1, Math.round(sweepSi));
      const upperName = sweepName.toUpperCase();
      const constRe = new RegExp(`^(\\s*(?:${upperName}|${sweepName})\\s*=\\s*)[^\\n]+$`, "m");
      if (constRe.test(code)) {
        code = code.replace(constRe, `$1${dimInt}`);
      } else if (!isFem && boxDims) {
        const axis = sweepName.toLowerCase() === "nx" ? 0 : sweepName.toLowerCase() === "ny" ? 1 : 2;
        const cellMatch = code.match(new RegExp(`${studyVar}\\.cell\\(([^)]+)\\)`));
        const cellParts = cellMatch?.[1] ? splitTopLevelArgs(cellMatch[1]) : null;
        if (cellParts && cellParts.length === 3) {
          cellParts[axis] = formatScaledNumber(boxDims[axis]! / dimInt);
          code = code.replace(
            new RegExp(`${studyVar}\\.cell\\([^)]+\\)`),
            `${studyVar}.cell(${cellParts.join(", ")})`,
          );
        }
      }
    } else if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(sweepName)) {
      const upperName = sweepName.toUpperCase();
      const constRe = new RegExp(`^(\\s*(?:${sweepName}|${upperName})\\s*=\\s*)[^\\n]+$`, "m");
      if (constRe.test(code)) {
        code = code.replace(constRe, `$1${formatScaledNumber(sweepSi)}`);
      }
    }
  }

  // 3. Discretization-specific canonical Fullmag DSL blocks (FDM vs FEM Airbox vs FEM Fredkin-Koehler)
  const demagDisabled = new RegExp(`^\\s*${studyVar}\\.disable_demag\\s*\\(`, "m").test(code);

  if (isFem) {
    // FEM does not use study.cell(...)
    code = stripCallStatement(code, new RegExp(`^\\s*${studyVar}\\.cell\\(`));
    code = stripCallStatement(code, new RegExp(`^\\s*${bodyVar}\\.mesh\\.thin_film\\(`));

    const hmaxM = safePositiveNumber(airbox?.hmax_nm ?? DEFAULT_AIRBOX.hmax_nm, DEFAULT_AIRBOX.hmax_nm) * 1.0e-9;
    const rawHminM = safePositiveNumber(airbox?.hmin_nm ?? DEFAULT_AIRBOX.hmin_nm ?? 2.0, 2.0) * 1.0e-9;
    const hminM = Math.min(rawHminM, hmaxM);
    const growth = safePositiveNumber(airbox?.growth_rate ?? DEFAULT_AIRBOX.growth_rate, DEFAULT_AIRBOX.growth_rate);
    const pad = safePositiveNumber(airbox?.padding_factor ?? DEFAULT_AIRBOX.padding_factor, DEFAULT_AIRBOX.padding_factor);

    if (airbox) {
      const padLiteral = formatPythonFloat(pad);
      const uniSizeExpr = boxDims
        ? `(${formatScaledNumber(boxDims[0] * pad)}, ${formatScaledNumber(boxDims[1] * pad)}, ${formatScaledNumber(Math.max(boxDims[2] * pad, Math.min(boxDims[0], boxDims[1])))})`
        : boxSizeExprs
          ? `(${padLiteral} * (${boxSizeExprs[0]}), ${padLiteral} * (${boxSizeExprs[1]}), ${padLiteral} * (${boxSizeExprs[2]}))`
          : `(3.0e-7, 3.0e-7, 3.0e-7)`;
      const universeBlock = [
        `${studyVar}.universe(`,
        '    mode="manual",',
        `    size=${uniSizeExpr},`,
        "    center=(0.0, 0.0, 0.0),",
        "    padding=(0.0, 0.0, 0.0),",
        ")",
      ].join("\n");
      const universeMeshBlock = [
        `${studyVar}.universe.mesh(`,
        `    maximum_element_size=${formatScaledNumber(hmaxM)},`,
        `    growth_rate=${formatPythonFloat(growth)},`,
        '    grading="geometric",',
        ")",
      ].join("\n");

      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${studyVar}\\.universe\\(`),
        universeBlock,
        new RegExp(`^\\s*${studyVar}\\.mode\\(`),
        "after",
      );
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${studyVar}\\.universe\\.mesh\\(`),
        universeMeshBlock,
        new RegExp(`^\\s*${studyVar}\\.universe\\(`),
        "after",
      );
    } else {
      // Fredkin-Koehler BEM-FEM uses body-only mesh (NO airbox universe).
      code = stripCallStatement(code, new RegExp(`^\\s*${studyVar}\\.universe\\.mesh\\(`));
      code = stripCallStatement(code, new RegExp(`^\\s*${studyVar}\\.universe\\(`));
      code = stripCallStatement(code, new RegExp(`^\\s*${studyVar}\\.fem_demag_solver\\(`));
    }

    // Use universal body.mesh.configure(...) so thin films, narrow rods, and arbitrary 3D bodies
    // all mesh cleanly without hitting thin_film perimeter edge_thickness constraints.
    const bodyMeshBlock = [
      `${bodyVar}.mesh.configure(`,
      `    minimum_element_size=${formatScaledNumber(hminM)},`,
      `    maximum_element_size=${formatScaledNumber(hmaxM)},`,
      "    order=1,",
      ")",
    ].join("\n");
    code = replaceOrInsertCall(
      code,
      new RegExp(`^\\s*${bodyVar}\\.mesh\\.configure\\(`),
      bodyMeshBlock,
      new RegExp(`^\\s*${bodyVar}\\.m\\s*=`),
      "after",
    );

    if (!demagDisabled) {
      const realization = demagStrategy === "fredkin_koehler" ? "fredkin_koehler" : (airbox?.boundary ?? demagStrategy ?? "poisson_robin");
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${studyVar}\\.demag\\(`),
        `${studyVar}.demag(realization=${pyStringLiteral(realization)})`,
        new RegExp(`^\\s*${studyVar}\\.exchange\\(`),
        "after",
      );
      if (airbox) {
        code = replaceOrInsertCall(
          code,
          new RegExp(`^\\s*${studyVar}\\.fem_demag_solver\\(`),
          `${studyVar}.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-12, max_iterations=1000)`,
          new RegExp(`^\\s*${studyVar}\\.demag\\(`),
          "after",
        );
      }
    } else {
      code = stripCallStatement(code, new RegExp(`^\\s*${studyVar}\\.fem_demag_solver\\(`));
    }

    code = updateStudySolverCall(code, studyVar, spec.integrator, sweepDtS);
    code = replaceOrInsertCall(
      code,
      new RegExp(`^\\s*${studyVar}\\.build_domain_mesh\\(`),
      `${studyVar}.build_domain_mesh()`,
      new RegExp(`^\\s*${studyVar}\\.solver\\(`),
      "after",
    );
  } else {
    // FDM structured grid: strip FEM-only mesh/airbox/solver directives cleanly.
    code = stripCallStatement(code, new RegExp(`^\\s*${studyVar}\\.universe\\.mesh\\(`));
    code = stripCallStatement(code, new RegExp(`^\\s*${bodyVar}\\.mesh\\.thin_film\\(`));
    code = stripCallStatement(code, new RegExp(`^\\s*${bodyVar}\\.mesh\\.configure\\(`));
    code = stripCallStatement(code, new RegExp(`^\\s*${studyVar}\\.fem_demag_solver\\(`));
    code = stripCallStatement(code, new RegExp(`^\\s*${studyVar}\\.build_domain_mesh\\(`));

    if (!new RegExp(`^\\s*${studyVar}\\.cell\\(`, "m").test(code)) {
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${studyVar}\\.cell\\(`),
        `${studyVar}.cell(4.0e-9, 4.0e-9, 4.0e-9)`,
        new RegExp(`^\\s*${studyVar}\\.(?:universe|mode)\\(`),
        "after",
      );
    }
    if (!demagDisabled && new RegExp(`^\\s*${studyVar}\\.demag\\(`, "m").test(code)) {
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${studyVar}\\.demag\\(`),
        `${studyVar}.demag()`,
        new RegExp(`^\\s*${studyVar}\\.exchange\\(`),
        "after",
      );
    }
    code = updateStudySolverCall(code, studyVar, spec.integrator, sweepDtS);
  }

  // Collapse any runs of 3+ blank lines left by stripped blocks.
  code = code.replace(/\n{3,}/g, "\n\n").trimEnd();

  const safeLabel = sanitizeCommentText(spec.label ?? solverSpecToProfileKey(spec));
  const targetDetail = isFem
    ? `fem/${spec.device}/${spec.precision} (${demagStrategy}${airbox ? `, airbox ${airbox.padding_factor}x` : ", body-only"})`
    : `fdm/${spec.device}/${spec.precision}`;
  const header = `# FullMagValid variant: ${safeLabel}\n# Target: ${targetDetail}`;
  return injectPythonHeaderAfterFutureImports(code, header);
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

  if (/\bfm\.study\s*\(/.test(baseStudyPy)) {
    return transformCanonicalStudyScript(baseStudyPy, spec);
  }

  // Fallback for non-canonical custom Python scripts (preserves script untouched with a concise header).
  const disc = spec.discretization ?? "fdm";
  const safeLabel = sanitizeCommentText(spec.label ?? solverSpecToProfileKey(spec));
  const safeDisc = sanitizeCommentText(String(disc));
  const safeDevice = sanitizeCommentText(String(spec.device));
  const safePrecision = sanitizeCommentText(String(spec.precision));
  const header = [
    `# FullMagValid variant: ${safeLabel}`,
    `# Target: engine=${sanitizeCommentText(String(spec.engine))} discretization=${safeDisc} device=${safeDevice} precision=${safePrecision}`,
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
          ? `MuMax3 Oracle (${formatSweepPointTag(req.sweep_param_name!, pt.label)})`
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
          ? `${variant.label} (${formatSweepPointTag(req.sweep_param_name!, pt.label)})`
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
