import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import type {
  ExecutionLane,
  FemAirboxConfig,
  FidelityStatusKind,
  ImporterDiagnosticItem,
  LlgIntegratorChoice,
  Mx3CharacteristicLengthsNm,
  Mx3ExpectExpression,
  Mx3TranslateResponse,
  Mx3ValidBridgeOutput,
  NumericCloseAssertion,
  ParityCloseAssertion,
  PlannerCapabilityCell,
  RenderedVariantJobPreview,
  RenderVariantsRequest,
  RenderVariantsResponse,
  RunnerNodeRecord,
  SolverExecutionSpec,
} from "@testlab/contracts";

const DEFAULT_AIRBOX: FemAirboxConfig = {
  mode: "auto",
  padding_factor: 3.0,
  boundary: "poisson_robin",
  hmax_nm: 8.0,
  hmin_nm: 2.0,
  growth_rate: 1.35,
  field_atol: null,
  field_rtol: null,
  max_dofs: null,
  force: false,
  optimize: "Netgen",
  optimize_iterations: null,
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

const SUPPORTED_FEM_MESH_OPTIMIZERS = new Set<string>([
  "Netgen",
  "Gmsh",
  "None",
]);

const SUPPORTED_RELAXATION_ALGORITHMS = new Set<string>([
  "llg_overdamped",
  "projected_gradient_bb",
  "nonlinear_cg",
  "tangent_plane_implicit",
]);

export type CoupledAirboxBoundaryInput =
  | "robin"
  | "dirichlet"
  | "poisson_robin"
  | "poisson_dirichlet";

export interface CoupledAirboxConfigInput {
  readonly mode?: "auto" | "manual";
  readonly padding_factor: number;
  readonly boundary?: CoupledAirboxBoundaryInput | null;
  readonly hmax_nm?: number | null;
  readonly h_max_nm?: number | null;
  readonly hmin_nm?: number | null;
  readonly h_min_nm?: number | null;
  readonly growth_rate?: number | null;
}

export interface CoupledAirboxSweepParams {
  readonly hBodyM: number;
  readonly hAirM: number;
  readonly paddingFactor: number;
}

export function computeCoupledAirboxSweepParams(
  baseCfg: CoupledAirboxConfigInput,
  refinementFactor: number,
  boundary?: CoupledAirboxBoundaryInput | null,
): CoupledAirboxSweepParams {
  if (!Number.isFinite(refinementFactor) || refinementFactor <= 0) {
    throw new Error(
      `Invalid spatial refinement factor s_k=${String(refinementFactor)}; expected finite s_k > 0.`,
    );
  }
  const rawBoundary = String(boundary ?? baseCfg.boundary ?? "robin")
    .trim()
    .toLowerCase();
  const isDirichlet = rawBoundary === "dirichlet" || rawBoundary === "poisson_dirichlet";
  const beta = isDirichlet ? 2 / 3 : 0.5;

  const rawHAirNm = baseCfg.h_max_nm ?? baseCfg.hmax_nm ?? DEFAULT_AIRBOX.hmax_nm;
  const hAir0Nm = safePositiveNumber(rawHAirNm, DEFAULT_AIRBOX.hmax_nm);
  const fallbackHBodyNm = Math.min(DEFAULT_AIRBOX.hmin_nm ?? 2.0, hAir0Nm);
  const rawHBodyNm = baseCfg.h_min_nm ?? baseCfg.hmin_nm ?? fallbackHBodyNm;
  const hBody0Nm = safePositiveNumber(rawHBodyNm, fallbackHBodyNm);
  const basePadding = safePositiveNumber(
    baseCfg.padding_factor,
    DEFAULT_AIRBOX.padding_factor,
  );

  return {
    hBodyM: (hBody0Nm * 1.0e-9) / refinementFactor,
    hAirM: (hAir0Nm * 1.0e-9) / refinementFactor,
    paddingFactor: basePadding * Math.pow(Math.max(1.0, refinementFactor), beta),
  };
}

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
      cell_id: "fdm-multilayer-cpu-fp64",
      engine: "fullmag",
      label: "Fullmag FDM Multilayer CPU FP64",
      discretization: "fdm_multilayer",
      device: "cpu",
      precision: "double",
      fem_demag: null,
      requires_airbox: false,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Tor wielowarstwowy CPU FDM (multilayer_convolution) w pelnej podwojnej precyzji (full_double.v1).",
    },
    {
      cell_id: "fdm-multilayer-cpu-fp32",
      engine: "fullmag",
      label: "Fullmag FDM Multilayer CPU FP32",
      discretization: "fdm_multilayer",
      device: "cpu",
      precision: "single",
      fem_demag: null,
      requires_airbox: false,
      supported: false,
      precision_policy_id: null,
      reason:
        "Planner (crates/fullmag-plan/src/fdm.rs:2639): execution_precision='single' wymaga urzadzenia CUDA; tor CPU fdm_multilayer obsluguje wylacznie FP64.",
    },
    {
      cell_id: "fdm-multilayer-gpu-fp64",
      engine: "fullmag",
      label: "Fullmag FDM Multilayer GPU FP64",
      discretization: "fdm_multilayer",
      device: "gpu",
      precision: "double",
      fem_demag: null,
      requires_airbox: false,
      supported: true,
      precision_policy_id: "full_double.v1",
      reason: "Tor wielowarstwowy CUDA FDM FP64 w pelnej podwojnej precyzji (full_double.v1).",
    },
    {
      cell_id: "fdm-multilayer-gpu-fp32",
      engine: "fullmag",
      label: "Fullmag FDM Multilayer GPU FP32",
      discretization: "fdm_multilayer",
      device: "gpu",
      precision: "single",
      fem_demag: null,
      requires_airbox: false,
      supported: true,
      precision_policy_id: FDM_CUDA_FP32_PRECISION_POLICY_ID,
      reason:
        `Tor wielowarstwowy CUDA FDM FP32: storage/FFT w FP32, redukcje energii w FP64 (${FDM_CUDA_FP32_PRECISION_POLICY_ID}).`,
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

  if (
    spec.relaxation !== undefined &&
    spec.relaxation !== null &&
    !SUPPORTED_RELAXATION_ALGORITHMS.has(String(spec.relaxation))
  ) {
    return {
      supported: false,
      reason:
        `Nieobslugiwany algorytm relaksacji '${String(spec.relaxation)}'; dozwolone: llg_overdamped, projected_gradient_bb, nonlinear_cg, tangent_plane_implicit.`,
      precisionPolicyId: null,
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
  if (
    spec.fem_airbox != null &&
    spec.fem_airbox.mode !== undefined &&
    spec.fem_airbox.mode !== "auto" &&
    spec.fem_airbox.mode !== "manual"
  ) {
    return {
      supported: false,
      reason:
        `Planner (crates/fullmag-plan/src/fem.rs): nieobslugiwany tryb Airbox '${String(spec.fem_airbox.mode)}'; dozwolone: auto, manual.`,
      precisionPolicyId: null,
    };
  }
  if (spec.fem_airbox != null) {
    if (
      spec.fem_airbox.field_atol !== undefined &&
      spec.fem_airbox.field_atol !== null &&
      (!Number.isFinite(spec.fem_airbox.field_atol) || spec.fem_airbox.field_atol <= 0)
    ) {
      return {
        supported: false,
        reason: "study.airbox.auto wymaga dodatniej wartosci field_atol (A/m).",
        precisionPolicyId: null,
      };
    }
    if (
      spec.fem_airbox.field_rtol !== undefined &&
      spec.fem_airbox.field_rtol !== null &&
      (!Number.isFinite(spec.fem_airbox.field_rtol) || spec.fem_airbox.field_rtol < 0)
    ) {
      return {
        supported: false,
        reason: "study.airbox.auto wymaga nieujemnej wartosci field_rtol.",
        precisionPolicyId: null,
      };
    }
    if (
      spec.fem_airbox.max_dofs !== undefined &&
      spec.fem_airbox.max_dofs !== null &&
      (!Number.isSafeInteger(spec.fem_airbox.max_dofs) || spec.fem_airbox.max_dofs <= 0)
    ) {
      return {
        supported: false,
        reason: "study.airbox.auto wymaga dodatniej calkowitej wartosci max_dofs.",
        precisionPolicyId: null,
      };
    }
    if (
      spec.fem_airbox.optimize !== undefined &&
      spec.fem_airbox.optimize !== null &&
      !SUPPORTED_FEM_MESH_OPTIMIZERS.has(String(spec.fem_airbox.optimize))
    ) {
      return {
        supported: false,
        reason:
          `Nieobslugiwana metoda optymalizacji siatki FEM '${String(spec.fem_airbox.optimize)}'; dozwolone: Netgen, Gmsh, None.`,
        precisionPolicyId: null,
      };
    }
    if (
      spec.fem_airbox.optimize_iterations !== undefined &&
      spec.fem_airbox.optimize_iterations !== null &&
      (!Number.isSafeInteger(spec.fem_airbox.optimize_iterations) ||
        spec.fem_airbox.optimize_iterations <= 0)
    ) {
      return {
        supported: false,
        reason: "optimize_iterations musi byc dodatnia liczba calkowita.",
        precisionPolicyId: null,
      };
    }
  }
  return {
    supported: true,
    reason: `FEM ${spec.device.toUpperCase()} FP64${spec.fem_demag ? " (" + spec.fem_demag + ")" : ""}.`,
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
          mode: spec.fem_airbox.mode ?? "manual",
          padding_factor: spec.fem_airbox.padding_factor,
          boundary: spec.fem_airbox.boundary,
          hmax_nm: spec.fem_airbox.hmax_nm,
          hmin_nm: spec.fem_airbox.hmin_nm ?? null,
          growth_rate: spec.fem_airbox.growth_rate,
          field_atol: spec.fem_airbox.field_atol ?? null,
          field_rtol: spec.fem_airbox.field_rtol ?? null,
          max_dofs: spec.fem_airbox.max_dofs ?? null,
          ...(spec.fem_airbox.force ? { force: true } : {}),
          ...(spec.fem_airbox.optimize && spec.fem_airbox.optimize !== "Netgen"
            ? { optimize: spec.fem_airbox.optimize }
            : {}),
          ...(spec.fem_airbox.optimize_iterations && spec.fem_airbox.optimize_iterations > 1
            ? { optimize_iterations: spec.fem_airbox.optimize_iterations }
            : {}),
        }
      : spec.discretization === "fem" &&
          spec.fem_demag !== "fredkin_koehler" &&
          spec.fem_airbox === undefined
        ? "default_automatic"
        : null,
    integrator: spec.integrator ?? null,
    relaxation: spec.relaxation ?? null,
    sweep_param_name: spec.sweep_param_name ?? null,
    sweep_param_value: spec.sweep_param_value ?? null,
    ...(spec.sweep_param_numeric != null ? { sweep_param_numeric: spec.sweep_param_numeric } : {}),
    ...(spec.sweep_param_unit ? { sweep_param_unit: spec.sweep_param_unit } : {}),
    ...(spec.variant_id ? { variant_id: spec.variant_id } : {}),
    ...(spec.effective_script_source ? { effective_script_source: spec.effective_script_source } : {}),
    ...(spec.script_path && !(effectiveScriptSha256 ?? spec.effective_script_sha256)
      ? { script_path: spec.script_path } : {}),
    effective_script_sha256: effectiveScriptSha256 ?? spec.effective_script_sha256 ?? null,
  };
  return createHash("sha256").update(JSON.stringify(canonical)).digest("hex").slice(0, 24);
}

function parseSimpleNumberExpr(
  expr: string,
  vars?: ReadonlyMap<string, number>,
): number | null {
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
    const identMatch = rest.match(/^[A-Za-z_][A-Za-z0-9_]*/);
    if (identMatch) {
      const ident = identMatch[0];
      const lower = ident.toLowerCase();
      let resolved: number | undefined;
      if (lower === "pi") {
        resolved = Math.PI;
      } else if (lower === "mu0") {
        resolved = 4 * Math.PI * 1e-7;
      } else if (vars) {
        resolved = vars.get(ident) ?? vars.get(lower);
      }
      if (resolved !== undefined && Number.isFinite(resolved)) {
        tokens.push({ kind: "num", value: resolved });
        pos += ident.length;
        continue;
      }
      // Fail-closed: reject any unknown identifier.
      return null;
    }
    // Fail-closed: reject any quote, semicolon, or non-numeric construct.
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
  let parenDepth = 0;
  let bracketDepth = 0;
  let quote: string | null = null;
  let start = 0;
  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i]!;
    if (quote !== null) {
      if (ch === "\\") {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === "(") {
      parenDepth += 1;
    } else if (ch === ")") {
      parenDepth -= 1;
      if (parenDepth < 0) return null;
    } else if (ch === "[") {
      bracketDepth += 1;
    } else if (ch === "]") {
      bracketDepth -= 1;
      if (bracketDepth < 0) return null;
    } else if (ch === "," && parenDepth === 0 && bracketDepth === 0) {
      args.push(inner.slice(start, i).trim());
      start = i + 1;
    }
  }
  if (quote !== null || parenDepth !== 0 || bracketDepth !== 0) return null;
  args.push(inner.slice(start).trim());
  return args;
}

function unquoteMx3String(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed.length < 2) return null;
  const q = trimmed[0];
  if ((q !== '"' && q !== "'") || trimmed[trimmed.length - 1] !== q) return null;
  return trimmed.slice(1, -1).replace(/\\(["'\\])/g, "$1").trim();
}

function extractCallInner(expr: string, prefixPattern: RegExp): string | null {
  const trimmed = expr.trim();
  const match = trimmed.match(prefixPattern);
  if (!match || !trimmed.endsWith(")")) return null;
  return trimmed.slice(match[0].length, -1);
}

function parseMx3Vector3(
  expr: string,
  vars?: ReadonlyMap<string, number>,
  vectorVars?: ReadonlyMap<string, [number, number, number]>,
): [number, number, number] | null {
  const trimmed = expr.trim();
  if (vectorVars && /^[A-Za-z_][A-Za-z0-9_]*$/.test(trimmed)) {
    const bound = vectorVars.get(trimmed) ?? vectorVars.get(trimmed.toLowerCase());
    if (bound) return [bound[0], bound[1], bound[2]];
  }
  const inner = extractCallInner(trimmed, /^(?:vector\s*)?\(/i);
  if (inner === null) return null;
  const parts = splitTopLevelArgs(inner);
  if (!parts || parts.length !== 3) return null;
  const x = parseSimpleNumberExpr(parts[0]!, vars);
  const y = parseSimpleNumberExpr(parts[1]!, vars);
  const z = parseSimpleNumberExpr(parts[2]!, vars);
  if (x === null || y === null || z === null) return null;
  return [x, y, z];
}

function parseMx3UniformInit(
  expr: string,
  vars?: ReadonlyMap<string, number>,
): [number, number, number] | null {
  const inner = extractCallInner(expr, /^uniform\s*\(/i);
  if (inner === null) return null;
  const parts = splitTopLevelArgs(inner);
  if (!parts || parts.length !== 3) return null;
  const x = parseSimpleNumberExpr(parts[0]!, vars);
  const y = parseSimpleNumberExpr(parts[1]!, vars);
  const z = parseSimpleNumberExpr(parts[2]!, vars);
  if (x === null || y === null || z === null) return null;
  if (x === 0 && y === 0 && z === 0) return null;
  return [x, y, z];
}

function stripMx3LineComments(rawLine: string, state: { inBlock: boolean; inRaw: boolean }): string {
  let out = "";
  let quote: string | null = null;
  for (let i = 0; i < rawLine.length; i += 1) {
    const ch = rawLine[i]!;
    const next = i + 1 < rawLine.length ? rawLine[i + 1] : "";
    if (state.inBlock) {
      if (ch === "*" && next === "/") {
        state.inBlock = false;
        i += 1;
      }
      continue;
    }
    if (quote !== null) {
      out += ch;
      if (ch === "\\" && i + 1 < rawLine.length) {
        out += rawLine[i + 1]!;
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (state.inRaw || ch === "`") {
      const end = rawLine.indexOf("`", state.inRaw ? i : i + 1);
      if (end === -1) {
        state.inRaw = true;
        out += " ";
        break;
      }
      out += state.inRaw ? " " : rawLine.slice(i, end + 1);
      state.inRaw = false;
      i = end;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      out += ch;
      continue;
    }
    if (ch === "/" && next === "/") {
      break;
    }
    if (ch === "/" && next === "*") {
      state.inBlock = true;
      out += " ";
      i += 1;
      continue;
    }
    out += ch;
  }
  return out;
}

// Keep the line of each command while reading arguments that span lines.
function* mx3PhysicsStatements(lines: readonly string[]): Generator<{ line: number; statement: string }> {
  let statement = "";
  let line = 0;
  let depth = 0;
  for (const [index, rawLine] of lines.entries()) {
    const code = rawLine.replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`[^`]*`/g, " ");
    for (const ch of code + "\n") {
      if (depth === 0 && ";{}\n".includes(ch)) {
        if (line > 0) yield { line, statement: statement.trim() };
        statement = "";
        line = 0;
        continue;
      }
      if (line === 0 && ch.trim()) line = index + 1;
      if (ch === "(" || ch === "[") depth += 1;
      if (ch === ")" || ch === "]") depth = Math.max(0, depth - 1);
      if (line > 0) statement += ch;
    }
  }
  if (line > 0) yield { line, statement: statement.trim() };
}

function isMx3LiteralZero(expr: string): boolean {
  return /^[+-]?\s*(?:0+(?:\.0*)?|\.0+)(?:[eE][+-]?\d+)?$/.test(unwrapOuterParens(expr));
}

function unwrapOuterParens(expr: string): string {
  let current = expr.trim();
  while (current.startsWith("(") && current.endsWith(")")) {
    let depth = 0;
    let wrapsWhole = true;
    for (let i = 0; i < current.length; i += 1) {
      const ch = current[i]!;
      if (ch === "(") depth += 1;
      else if (ch === ")") {
        depth -= 1;
        if (depth === 0 && i < current.length - 1) {
          wrapsWhole = false;
          break;
        }
      }
    }
    if (!wrapsWhole || depth !== 0) break;
    current = current.slice(1, -1).trim();
  }
  return current;
}

function resolveMx3Sample(
  expr: string,
  aliases: ReadonlyMap<string, string>,
  aliasLines: ReadonlyMap<string, number>,
  line: number,
): { expression: string; sampledAt: number } {
  const expression = unwrapOuterParens(expr);
  const reference = expression.match(/^([A-Za-z_][A-Za-z0-9_]*)\s*(\[\s*[012]\s*\]|(?:\.\s*comp\s*\(\s*[012]\s*\))?\.\s*average\s*\(\s*\)|\.\s*get\s*\(\s*\))?$/i);
  if (reference) {
    const name = reference[1]!.toLowerCase();
    const bound = aliases.get(name);
    if (bound !== undefined) {
      return { expression: bound + (reference[2] ?? ""), sampledAt: aliasLines.get(name) ?? line };
    }
  }
  return { expression, sampledAt: line };
}

type TotalEnergyDifference = { kind: "difference"; before: number; after: number };
type TotalEnergyExpression =
  | { kind: "measurement"; line: number }
  | TotalEnergyDifference
  | { kind: "ratio"; numerator: TotalEnergyDifference; denominator: TotalEnergyDifference };

// Record the measurements used at assignment time. Reassigning E0 and E1 for the
// second run must not change the already computed first difference.
function totalEnergyExpression(
  source: string, line: number, values: ReadonlyMap<string, TotalEnergyExpression>,
): TotalEnergyExpression | undefined {
  const expr = unwrapOuterParens(source).toLowerCase();
  if (/^e_total\s*\.\s*get\s*\(\s*\)$/.test(expr)) return { kind: "measurement", line };
  if (/^[a-z_]\w*$/.test(expr)) return values.get(expr);
  const difference = expr.match(/^([a-z_]\w*)\s*-\s*([a-z_]\w*)$/);
  if (difference) {
    const after = values.get(difference[1]!);
    const before = values.get(difference[2]!);
    if (after?.kind === "measurement" && before?.kind === "measurement") {
      return { kind: "difference", before: before.line, after: after.line };
    }
  }
  const ratio = expr.match(/^abs\s*\(\s*([a-z_]\w*)\s*\/\s*([a-z_]\w*)\s*\)$/);
  if (ratio) {
    const numerator = values.get(ratio[1]!);
    const denominator = values.get(ratio[2]!);
    if (numerator?.kind === "difference" && denominator?.kind === "difference") {
      return { kind: "ratio", numerator, denominator };
    }
  }
  return undefined;
}

function inferFullmagObservableFromMx3Expect(
  label: string,
  expression: string,
  component: "x" | "y" | "z" | null,
  hasDmi: boolean,
): Pick<Mx3ExpectExpression, "observable_key" | "unit" | "comparison_issue"> {
  const actual = expression.replace(/\s+/g, "").toLowerCase();
  const rawKey = label.trim().replace(/[^a-zA-Z0-9_]+/g, "_").replace(/^_+|_+$/g, "") || "expect";
  const manualKey = /_final$/i.test(rawKey) ? "expect:" + label : rawKey;
  if (component !== null) {
    if (actual === "m" || actual === "m.average()") {
      return { observable_key: "m" + component + "_final", unit: "1" };
    }
  } else {
    const axis = actual.match(/^m\.average\(\)\[([012])\]$/)
      ?? actual.match(/^m\.comp\(([012])\)\.average\(\)$/);
    if (axis) return { observable_key: "m" + "xyz"[Number(axis[1])] + "_final", unit: "1" };

    const energy = actual.match(/^e_(total|anis|exch|demag|zeeman)(?:\.get\(\))?$/)?.[1];
    if (energy === "exch" && hasDmi) {
      return {
        observable_key: manualKey,
        unit: "J",
        comparison_issue: "MuMax3 E_exch obejmuje wymianę i DMI. Fullmag zapisuje te energie oddzielnie.",
      };
    }
    const energyKeys: Record<string, string> = {
      total: "e_total_final", anis: "e_ani_final", exch: "e_ex_final",
      demag: "e_demag_final", zeeman: "e_ext_final",
    };
    if (energy) return { observable_key: energyKeys[energy]!, unit: "J" };
  }

  return {
    observable_key: component === null ? manualKey : manualKey + "_" + component,
    unit: /^b_\w+(?:\.average\(\))?(?:\[[012]\])?$/.test(actual) ? "T"
      : /^h_\w+(?:\.average\(\))?(?:\[[012]\])?$/.test(actual) ? "A/m" : "1",
    comparison_issue: "Brak odpowiadającej obserwabli Fullmaga dla tego wyrażenia MuMax3.",
  };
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

// null means there is no time sweep. An invalid time coordinate must fail
// verification instead of silently turning into an unswept measurement.
export function requestedStudyTimestepSeconds(spec: SolverExecutionSpec | null): number | null {
  if (!spec || !/^(?:dt|fixdt|fix_dt)$/i.test(spec.sweep_param_name?.trim() ?? "")) return null;
  const unit = spec.sweep_param_unit?.trim() || extractTrailingUnitSuffix(spec.sweep_param_value);
  if (unit && !/^(?:[fpnuµμm]?s)$/i.test(unit)) return Number.NaN;
  return resolveSweepNumericSi(spec) ?? Number.NaN;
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

const TIME_STEP_PARAMETER = /^(?:dt|fix_?dt)$/i;

function injectMumax3SweepParam(mx3Input: string, spec: SolverExecutionSpec): string {
  if (!spec.sweep_param_name || !spec.sweep_param_value) {
    return mx3Input;
  }
  let mx3 = mx3Input.trimEnd();
  const pname = spec.sweep_param_name.trim();
  const pval = spec.sweep_param_value.trim();
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(pname)) {
    return `${mx3}\n`;
  }

  if (TIME_STEP_PARAMETER.test(pname)) {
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
      const assignExact = new RegExp(`^(\\s*)(${pname})(\\s*)(:?=)\\s*(.+)$`, "m");
      const assignInsensitive = new RegExp(`^(\\s*)(${axisMatch[1]!})(\\s*)(:?=)\\s*(.+)$`, "im");

      // Capture original grid dimension BEFORE updating SetGridsize/variable so we can
      // preserve the physical magnet length L = N * cell when SetCellsize uses a numeric literal.
      let oldDim: number | null = null;
      const origGridMatch = mx3.match(/SetGridsize\s*\(([^)]+)\)/i);
      const origGridParts = origGridMatch?.[1] ? splitTopLevelArgs(origGridMatch[1]) : null;
      if (origGridParts && origGridParts.length === 3) {
        const rawAxisArg = origGridParts[axisIdx]!.trim();
        const directDim = parseSimpleNumberExpr(rawAxisArg);
        if (directDim !== null && directDim > 0) {
          oldDim = directDim;
        } else if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(rawAxisArg)) {
          const varDefMatch = mx3.match(
            new RegExp(`^\\s*${rawAxisArg}\\s*:?=\\s*([^\\n/]+)`, "m"),
          );
          if (varDefMatch?.[1]) {
            const varDim = parseSimpleNumberExpr(varDefMatch[1].replace(/;.*$/, "").trim());
            if (varDim !== null && varDim > 0) {
              oldDim = varDim;
            }
          }
        }
      }
      if (oldDim === null) {
        const varFallback = mx3.match(assignExact) ?? mx3.match(assignInsensitive);
        if (varFallback?.[5]) {
          const parsedFallback = parseSimpleNumberExpr(
            varFallback[5].replace(/\/\/.*$/, "").replace(/;.*$/, "").trim(),
          );
          if (parsedFallback !== null && parsedFallback > 0) {
            oldDim = parsedFallback;
          }
        }
      }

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

      // Keep physical magnet length L = oldDim * oldCell identical to Fullmag when SetCellsize
      // specifies a numeric literal (not already a dynamic expression like L/nx).
      if (oldDim !== null && oldDim > 0 && oldDim !== dimVal) {
        const axisTokenRe = new RegExp(`\\b(?:${pname}|${axisMatch[1]!})\\b`, "i");
        mx3 = mx3.replace(/SetCellsize\s*\(([^)]+)\)/i, (fullMatch, innerArgs: string) => {
          const parts = splitTopLevelArgs(innerArgs);
          if (!parts || parts.length !== 3) return fullMatch;
          const cellArg = parts[axisIdx]!.trim();
          if (axisTokenRe.test(cellArg)) {
            return fullMatch;
          }
          const oldCell = parseSimpleNumberExpr(cellArg);
          if (oldCell === null || oldCell <= 0) {
            return fullMatch;
          }
          const newCell = (oldDim * oldCell) / dimVal;
          if (!Number.isFinite(newCell) || newCell <= 0) {
            return fullMatch;
          }
          parts[axisIdx] = formatScaledNumber(newCell);
          return `SetCellsize(${parts[0]}, ${parts[1]}, ${parts[2]})`;
        });
      }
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

type ProbeDirection = readonly [number, number, number];
type StaticDemagCommand =
  | "grid" | "cell" | "msat" | "constant"
  | { kind: "state"; m: ProbeDirection }
  | { kind: "expect"; expression: string; sampledAt: number; literalLabel: boolean };

function invalidMx3Target(item: Mx3ExpectExpression): string | undefined {
  if (!Number.isFinite(item.expected_value)) return "Nie określono liczbowej wartości oczekiwanej.";
  if (item.tolerance === null || !Number.isFinite(item.tolerance) || item.tolerance < 0) {
    return "Nie określono nieujemnej tolerancji liczbowej.";
  }
  return undefined;
}

// MuMax3 exports every expect:<label> and a normalized legacy alias. Only use
// the short alias if it is unambiguous and cannot replace a native observable.
function staticObservableKeys(expects: readonly Mx3ExpectExpression[]): Map<string, string> {
  const normalized = (name: string) => name.replace(/[^a-zA-Z0-9_]+/g, "_").replace(/^_+|_+$/g, "");
  const counts = new Map<string, number>();
  const names = new Map<string, number>();
  for (const { label } of expects) {
    const key = normalized(label);
    counts.set(key, (counts.get(key) ?? 0) + 1);
    names.set(label, (names.get(label) ?? 0) + 1);
  }
  const keys = new Map<string, string>();
  const nativeChannel = /^(?:m[xyz]|m_norm|time_s|e_(?:total|anis?|ex(?:ch)?|demag|dmi|zeeman|ext))$/i;
  const reserved = /^(?:energy_ratio_R|dE[01]|E[12]_[01]|stages_executed|prototype|constructor)$|_final$|^ovf_/i;
  for (const [label, count] of names) {
    if (count !== 1) continue;
    const simple = normalized(label) === label && counts.get(label) === 1 &&
      !nativeChannel.test(label) && !reserved.test(label) && !Object.hasOwn(Object.prototype, label);
    keys.set(label, simple ? label : "expect:" + label);
  }
  return keys;
}

function planStaticDemagProbes(
  lines: readonly string[],
  commands: ReadonlyMap<number, StaticDemagCommand>,
  expects: readonly Mx3ExpectExpression[],
  diagnostics: ImporterDiagnosticItem[],
) {
  // A state is a particular assignment, even when two directions are equal.
  // A saved Average() belongs to its measurement, not to the subsequent expect().
  const states: ProbeDirection[] = [];
  const stateAt = new Map<number, ProbeDirection>();
  const setup = new Set<string>();
  const reject = (line: number, message: string) => diagnostics.push({
    line, symbol: "B_demag", construct: "unsupported_static_probe", severity: "unsupported", message,
  });
  for (const [i, source] of lines.entries()) {
    if (diagnostics.length) break;
    if (!source.trim()) continue;
    const line = i + 1;
    const command = commands.get(line);
    if (!command) {
      reject(line, "Nie można potwierdzić stanu sondy B_demag po poleceniu z linii " + line + ".");
      break;
    }
    if (typeof command === "string") {
      if (command !== "constant") {
        if (states.length !== 0) {
          reject(line, "Zmiana siatki lub Msat po ustawieniu magnetyzacji nie jest obsługiwana dla sond B_demag.");
          break;
        }
        setup.add(command);
      }
    } else if (command.kind === "state") {
      if (!setup.has("grid") || !setup.has("cell") || !setup.has("msat")) {
        reject(line, "Sonda B_demag wymaga jawnej siatki, rozmiaru komórki i dodatniego Msat.");
        break;
      }
      states.push(command.m);
    }
    const current = states.at(-1);
    if (current) stateAt.set(line, current);
  }

  const keys = staticObservableKeys(expects);
  const bindings = new Map<string, { m: ProbeDirection; axis: number }>();
  const sampled = new Set<ProbeDirection>();
  const assessed = expects.map((item): Mx3ExpectExpression => {
    const command = commands.get(item.line);
    const unsupported = (issue: string) => ({ ...item, comparison_issue: issue });
    if (diagnostics[0]) return unsupported(diagnostics[0].message);
    if (!command || typeof command === "string" || command.kind !== "expect") {
      return unsupported("Wymagany jest odczyt składowej B_demag.Average().");
    }
    const axisMatch = command.expression.match(/^B_demag\s*\.\s*Average\s*\(\s*\)\s*\[\s*([012])\s*\]$/i);
    if (!axisMatch) return unsupported("Sonda obsługuje wyłącznie B_demag.Average()[0], [1] lub [2].");
    const m = stateAt.get(command.sampledAt);
    if (!m) return unsupported("Przed odczytem B_demag trzeba jawnie ustawić m = uniform(...).");
    const key = keys.get(item.label);
    if (!command.literalLabel || !key) return unsupported("Wymagana jest niepusta, unikalna etykieta tekstowa expect.");
    const invalid = invalidMx3Target(item);
    if (invalid) return unsupported(invalid);
    const axis = Number(axisMatch[1]);
    bindings.set(key, { m, axis });
    sampled.add(m);
    return {
      line: item.line, label: item.label, actual_expr: item.actual_expr,
      expected_value: item.expected_value, tolerance: item.tolerance,
      kind: "scalar", component: (["x", "y", "z"] as const)[axis]!, observable_key: key, unit: "T",
    };
  });
  const probes = new Map(states.filter(m => sampled.has(m)).map((m, i) => [m, "probe_" + (i + 1)] as const));
  return { assessed, probes, bindings };
}

export interface AnalyzeMx3SourceOptions {
  readonly studyName?: string;
  readonly includeFallbackUnverifiedDiagnostic?: boolean;
}

interface AnalyzeMx3DetailedResult {
  readonly response: Mx3TranslateResponse;
  readonly characteristicLengthsNm: Mx3CharacteristicLengthsNm;
}

function analyzeMx3SourceDetailed(
  mx3Source: string,
  opts: AnalyzeMx3SourceOptions = {},
): AnalyzeMx3DetailedResult {
  const lines = mx3Source.split(/\r?\n/);
  let grid: [number, number, number] | null = null;
  let cell: [number, number, number] | null = null;
  let msatVal = 800e3;
  let aexVal = 0.0;
  let ku1Val = 0.0;
  let anisUVal: [number, number, number] = [0, 0, 1];
  let dindVal = 0.0;
  let dbulkVal = 0.0;
  let gammaLLVal = 1.7595e11;
  let solverCode: number | null = null;
  let initialBExt: [number, number, number] | null = null;
  let pendingBExt: [number, number, number] | null = null;
  let enableDemag = true;
  let fixDtVal: number | null = null;
  const adaptiveRk4Issue = "FixDt=0 wymaga kroku adaptacyjnego. Wygenerowany RK4 Fullmaga obsługuje wyłącznie krok stały.";
  let stepIssue: string | null = null;
  let trajectoryIssue: string | null = null;
  let omittedPhysicsIssue: string | null = null;
  let hasUnresolvedDmi = false;
  const samplesWithDmi = new Set<number>();
  let tableAutoSaveS: number | null = null;

  const diagnostics: ImporterDiagnosticItem[] = [];
  const extractedExpects: Mx3ExpectExpression[] = [];
  const scalarVars = new Map<string, number>([
    ["pi", Math.PI],
    ["mu0", 4 * Math.PI * 1e-7],
  ]);
  const vectorVars = new Map<string, [number, number, number]>();
  const energyValues = new Map<string, TotalEnergyExpression>();
  const exprAliases = new Map<string, string>();
  const exprAliasLines = new Map<string, number>();
  const expectSampledAt = new Map<Mx3ExpectExpression, number>();
  const addExpect = (expectation: Mx3ExpectExpression, sampledAt: number): void => {
    const item = trajectoryIssue && !expectation.comparison_issue
      ? { ...expectation, comparison_issue: trajectoryIssue } : expectation;
    extractedExpects.push(item);
    expectSampledAt.set(item, sampledAt);
  };
  const commentState = { inBlock: false, inRaw: false };
  const executableLines = lines.map((line) => stripMx3LineComments(line, commentState));

  type StagePlan = ({
    readonly kind: "run";
    readonly durationS: number;
  } | {
    readonly kind: "relax" | "minimize";
    readonly durationS: null;
  }) & {
    readonly alpha: number;
    readonly fixDt: number | null;
    readonly stepIssue: string | null;
    readonly resetM: [number, number, number] | null;
    readonly bExt: [number, number, number] | null;
    readonly line: number;
  };

  const stages: StagePlan[] = [];
  let currentAlpha = 0.0;
  let pendingMReset: [number, number, number] | null = null;
  let seenStage = false;
  let initialMVec: [number, number, number] = [1, 0, 0];
  let initialMLine = 0;
  let resetLine = 0;

  const matchesAnisenergy = (expr: TotalEnergyExpression | undefined): boolean => {
    if (expr?.kind !== "ratio" || stages.length !== 2) return false;
    const damped = stages[0]!;
    const free = stages[1]!;
    const matches = (v: readonly number[] | null, wanted: readonly number[]) =>
      v?.length === wanted.length && v.every((x, i) => Math.abs(x - wanted[i]!) <= 1e-12 * Math.abs(wanted[i]!));
    const { denominator: loss, numerator: drift } = expr;
    return (
      initialMLine > 0 && initialMLine < loss.before && loss.before < damped.line &&
      damped.line < loss.after && loss.after < resetLine && resetLine < drift.before &&
      drift.before < free.line && free.line < drift.after &&
      damped.kind === "run" && damped.alpha === 1 && damped.durationS === 1e-9 &&
      free.kind === "run" && free.alpha === 0 && free.durationS === 1e-9 &&
      matches(initialMVec, [1, 0, 0.1]) && matches(free.resetM, [1, 0, 0.1]) &&
      matches(grid, [32, 10, 2]) && matches(cell, [1e-9, 2e-9, 3e-9]) &&
      matches([msatVal, aexVal, ku1Val], [1e6, 1e-20, 1e6]) && matches(anisUVal, [0, 0, 1]) &&
      !enableDemag && !dindVal && !dbulkVal && !hasUnresolvedDmi &&
      !initialBExt?.some(Boolean) && !free.bExt?.some(Boolean)
    );
  };

  const recordUnsupportedExpr = (
    line: number,
    symbol: string,
    construct: string,
    rawExpr: string,
    fallbackNote: string,
  ): void => {
    const safeSnippet = sanitizeCommentText(rawExpr).slice(0, 80);
    const message = `Nieobslugiwane lub nienumeryczne wyrazenie '${symbol} = ${safeSnippet}' (linia ${line}). ` +
      `Zastosowano bezpieczna wartosc domyslna (${fallbackNote}) zamiast interpolacji surowego kodu.`;
    diagnostics.push({ line, construct, symbol, message, severity: "unsupported" });
    omittedPhysicsIssue ??= message;
  };

  const recordOmittedPhysics = (line: number, symbol: string): void => {
    const message = `Tłumacz Fullmaga pomija ${symbol} (linia ${line}). ` +
      "Automatyczne porównanie wymaga równoważnego modelu.";
    diagnostics.push({ line, construct: "omitted_physics", symbol, message, severity: "unsupported" });
    omittedPhysicsIssue ??= message;
  };

  let probeCommands: Map<number, StaticDemagCommand> | undefined;
  for (const { line, statement } of mx3PhysicsStatements(executableLines)) {
    if (/\bB_demag\b/i.test(statement)) probeCommands ??= new Map();
    if (/^SetPBC\s*\(/i.test(statement)) {
      const inner = extractCallInner(statement, /^SetPBC\s*\(/i);
      const parts = inner === null ? null : splitTopLevelArgs(inner.replace(/,\s*$/, ""));
      // A mutable script variable may have changed in a block or on the same line.
      if (parts?.length !== 3 || !parts.every(isMx3LiteralZero)) {
        recordOmittedPhysics(line, "SetPBC");
      }
      continue;
    }
    // SetMesh replaces the grid and cell dimensions even without periodic replicas.
    for (const symbol of ["SetMesh", "SetGeom", "AddFieldTerm", "AddEdensTerm"]) {
      if (new RegExp(`^${symbol}\\s*\\(`, "i").test(statement)) recordOmittedPhysics(line, symbol);
    }
    const setting = statement.match(/^(Kc[123]|Ku2|Temp|FrozenSpins|J|GammaLL|DoPrecess)\s*(=(?!=)|\+=|-=|\*=|\/=|\+\+|--|\.\s*(?:Set|SetRegion|Add)\s*\()([\s\S]*)$/i);
    if (setting) {
      const key = setting[1]!.toLowerCase();
      const value = setting[3]!.trim();
      const unchanged = key === "gammall" ? parseSimpleNumberExpr(value) === 1.7595e11
        : key === "doprecess" ? value.toLowerCase() === "true"
        : key === "j" ? parseMx3Vector3(value)?.every(x => x === 0)
        : isMx3LiteralZero(value);
      if (setting[2] !== "=" || !unchanged) recordOmittedPhysics(line, setting[1]!);
    }
    const regionalField = statement.match(/^B_ext\s*\.\s*(Add|SetRegion)\s*\(/i);
    if (regionalField) recordOmittedPhysics(line, `B_ext.${regionalField[1]}`);
    const partialReset = statement.match(/^(?:m|alpha)\s*\.\s*(?:SetRegion|SetInShape|LoadFile)\s*(?=\()/i);
    if (partialReset) recordOmittedPhysics(line, partialReset[0].trim());
    const openBoundary = statement.match(/^OpenBC\s*=(?!=)\s*([\s\S]*)$/i);
    if (openBoundary && openBoundary[1]?.trim().toLowerCase() !== "false") {
      recordOmittedPhysics(line, "OpenBC");
    }
  }

  for (const [i, executable] of executableLines.entries()) {
    const lineNo = i + 1;
    const stripped = executable.trim();
    if (!stripped) continue;
    if (/^SetPBC\s*\(\s*0\s*,\s*0\s*,\s*0\s*\)\s*;?$/i.test(stripped)) {
      probeCommands?.set(lineNo, "constant");
    }
    if (hasUnresolvedDmi || dindVal !== 0 || dbulkVal !== 0) samplesWithDmi.add(lineNo);
    if (seenStage && /^Set(?:Grid|Cell)size\s*\(/i.test(stripped)) {
      recordOmittedPhysics(lineNo, stripped.split("(")[0]!.trim());
      continue;
    }

    if (/^SetGridsize\s*\(/i.test(stripped)) {
      const inner = extractCallInner(stripped.replace(/;$/, ""), /^SetGridsize\s*\(/i);
      const parts = inner !== null ? splitTopLevelArgs(inner) : null;
      if (parts && parts.length === 3) {
        const nx = parseSimpleNumberExpr(parts[0]!, scalarVars);
        const ny = parseSimpleNumberExpr(parts[1]!, scalarVars);
        const nz = parseSimpleNumberExpr(parts[2]!, scalarVars);
        if (nx !== null && ny !== null && nz !== null && nx > 0 && ny > 0 && nz > 0) {
          grid = [Math.round(nx), Math.round(ny), Math.round(nz)];
          if ([nx, ny, nz].every(Number.isSafeInteger)) probeCommands?.set(lineNo, "grid");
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
        const dx = parseSimpleNumberExpr(parts[0]!, scalarVars);
        const dy = parseSimpleNumberExpr(parts[1]!, scalarVars);
        const dz = parseSimpleNumberExpr(parts[2]!, scalarVars);
        if (dx !== null && dy !== null && dz !== null && dx > 0 && dy > 0 && dz > 0) {
          cell = [dx, dy, dz];
          probeCommands?.set(lineNo, "cell");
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
      const parsed = inner !== null ? parseSimpleNumberExpr(inner, scalarVars) : null;
      if (parsed !== null && parsed > 0) {
        tableAutoSaveS = parsed;
      }
      continue;
    }

    if (/^(?:Dind|Dbulk)\s*\.|^ext_(?:Inter|Scale)(?:Dind|Dbulk)\s*\(/i.test(stripped)) {
      hasUnresolvedDmi = true;
    }
    if (/^SetSolver\s*\(/i.test(stripped)) {
      const mode = extractCallInner(stripped.replace(/;$/, ""), /^SetSolver\s*\(/i);
      const parsedMode = mode ? parseSimpleNumberExpr(mode, scalarVars) : null;
      if (parsedMode !== null && Number.isFinite(parsedMode)) {
        solverCode = Math.round(parsedMode);
      }
      if (parsedMode === 4 && fixDtVal === null && !stepIssue) {
        stepIssue = adaptiveRk4Issue;
      }
      continue;
    }
    const mutation = stripped.match(/^([A-Za-z_]\w*)\s*(\+=|-=|\+\+|--)\s*(.*?)\s*;?$/);
    const setMagnetization = extractCallInner(stripped.replace(/;$/, ""), /^m\s*\.\s*set\s*\(/i);
    const assignment = setMagnetization !== null ? "m = " + setMagnetization : mutation
      ? mutation[1] + " = " + mutation[1] + mutation[2]![0] + "(" + (mutation[3] || "1") + ")"
      : stripped;
    const assignMatch = assignment.match(/^([A-Za-z_][A-Za-z0-9_]*)\s*(:?=)\s*(.+)$/);
    if (assignMatch) {
      const lhs = assignMatch[1] ?? "";
      const op = assignMatch[2] ?? "=";
      const lhsLower = lhs.toLowerCase();
      const rhs = (assignMatch[3] ?? "").replace(/;$/, "").trim();
      const numVal = parseSimpleNumberExpr(rhs, scalarVars);
      const vecVal = parseMx3Vector3(rhs, scalarVars, vectorVars);
      const uniform = lhsLower === "m" ? parseMx3UniformInit(rhs, scalarVars) : null;
      const sample = resolveMx3Sample(rhs, exprAliases, exprAliasLines, lineNo);
      if (probeCommands) {
        // Opt commands into the static protocol only after parsing them. Unknown
        // statements (including control flow) could change a later measurement.
        if (op === "=" && lhsLower === "m" && uniform) {
          probeCommands.set(lineNo, { kind: "state", m: uniform });
        } else if (op === "=" && lhsLower === "msat" && numVal !== null && numVal > 0) {
          probeCommands.set(lineNo, "msat");
        } else if (op === "=" && (
          (lhsLower === "enabledemag" && /^(?:true|1)$/i.test(rhs)) ||
          (lhsLower === "aex" && numVal === 0) ||
          (lhsLower === "alpha" && numVal !== null && numVal >= 0)
        )) {
          probeCommands.set(lineNo, "constant");
        } else if (
          !/^(?:m|msat|aex|enabledemag|alpha|pi|mu0|b_demag)$/.test(lhsLower) &&
          (op === ":=" || scalarVars.has(lhsLower) || exprAliases.has(lhsLower)) &&
          (numVal !== null || /^B_demag\s*\.\s*Average\s*\(\s*\)(?:\s*\[\s*[012]\s*\])?$/i.test(sample.expression))
        ) {
          probeCommands.set(lineNo, "constant");
        }
      }
      const energy = totalEnergyExpression(rhs, lineNo, energyValues);
      if (energy) energyValues.set(lhsLower, energy);
      else energyValues.delete(lhsLower);
      if (seenStage && ["msat", "aex", "ku1", "anisu", "enabledemag", "dind", "dbulk"].includes(lhsLower)) {
        recordOmittedPhysics(lineNo, lhs);
      }
      scalarVars.delete(lhsLower);
      vectorVars.delete(lhsLower);
      exprAliases.delete(lhsLower);
      exprAliasLines.delete(lhsLower);
      if (op === "=" && lhsLower === "msat") {
        const parsed = numVal;
        if (parsed !== null && parsed >= 0) {
          msatVal = parsed;
          scalarVars.set(lhsLower, parsed);
        } else {
          recordUnsupportedExpr(lineNo, "Msat", "unsupported_numeric_expression", rhs, `${msatVal}`);
        }
      } else if (op === "=" && lhsLower === "aex") {
        const parsed = numVal;
        if (parsed !== null && parsed >= 0) {
          aexVal = parsed;
          scalarVars.set(lhsLower, parsed);
        } else {
          recordUnsupportedExpr(lineNo, "Aex", "unsupported_numeric_expression", rhs, `${aexVal}`);
        }
      } else if (op === "=" && lhsLower === "gammall") {
        if (numVal !== null && numVal > 0) {
          gammaLLVal = numVal;
          scalarVars.set(lhsLower, numVal);
        } else {
          recordUnsupportedExpr(lineNo, "GammaLL", "unsupported_numeric_expression", rhs, `${gammaLLVal}`);
        }
      } else if (op === "=" && lhsLower === "ku1") {
        const parsed = numVal;
        if (parsed !== null) {
          ku1Val = parsed;
          scalarVars.set(lhsLower, parsed);
        } else {
          recordUnsupportedExpr(lineNo, "Ku1", "unsupported_numeric_expression", rhs, `${ku1Val}`);
        }
      } else if (op === "=" && lhsLower === "dind") {
        const parsed = numVal;
        if (parsed !== null) {
          dindVal = parsed;
          scalarVars.set(lhsLower, parsed);
        } else {
          hasUnresolvedDmi = true;
          recordUnsupportedExpr(lineNo, lhs, "unsupported_numeric_expression", rhs, String(dindVal));
        }
      } else if (op === "=" && lhsLower === "dbulk") {
        const parsed = numVal;
        if (parsed !== null) {
          dbulkVal = parsed;
          scalarVars.set(lhsLower, parsed);
        } else {
          hasUnresolvedDmi = true;
          recordUnsupportedExpr(lineNo, lhs, "unsupported_numeric_expression", rhs, String(dbulkVal));
        }
      } else if (op === "=" && lhsLower === "b_ext") {
        const parsedVec = vecVal;
        if (parsedVec === null) {
          recordUnsupportedExpr(lineNo, "B_ext", "unsupported_vector_expression", rhs, "(0, 0, 0)");
        } else if (!seenStage) {
          initialBExt = parsedVec;
        } else {
          pendingBExt = parsedVec;
          diagnostics.push({
            line: lineNo,
            construct: "mid_stage_field_change",
            symbol: "B_ext",
            message:
              `Zmiana pola zewnetrznego 'B_ext = vector(${parsedVec.join(", ")})' po wczesniejszym etapie (linia ${lineNo}). ` +
              "Wygenerowany skrypt Fullmaga aktualizuje study.b_ext(...) dokladnie przed kolejnym etapem.",
            severity: "unsupported",
          });
        }
      } else if (op === "=" && lhsLower === "anisu") {
        const parsedVec = vecVal;
        if (parsedVec !== null && (parsedVec[0] !== 0 || parsedVec[1] !== 0 || parsedVec[2] !== 0)) {
          anisUVal = parsedVec;
        } else {
          recordUnsupportedExpr(lineNo, "anisU", "unsupported_vector_expression", rhs, "(0, 0, 1)");
        }
      } else if (op === "=" && lhsLower === "enabledemag") {
        const lower = rhs.toLowerCase();
        if (lower === "true" || lower === "1") {
          enableDemag = true;
        } else if (lower === "false" || lower === "0") {
          enableDemag = false;
        } else {
          recordUnsupportedExpr(lineNo, "EnableDemag", "unsupported_boolean_expression", rhs, String(enableDemag));
        }
      } else if (op === "=" && lhsLower === "fixdt") {
        const parsed = numVal;
        if (parsed !== null && parsed > 0) {
          fixDtVal = parsed;
          stepIssue = null;
          scalarVars.set(lhsLower, parsed);
        } else if (parsed === 0) {
          fixDtVal = null;
          stepIssue = adaptiveRk4Issue;
          scalarVars.set(lhsLower, 0);
        } else {
          fixDtVal = null;
          stepIssue = "Nie ustalono kroku czasowego MuMax3 dla tego etapu.";
          recordUnsupportedExpr(lineNo, "FixDt", "unsupported_numeric_expression", rhs, "None");
        }
      } else if (op === "=" && lhsLower === "alpha") {
        const parsed = numVal;
        if (parsed === null || parsed < 0) {
          recordUnsupportedExpr(lineNo, "alpha", "unsupported_numeric_expression", rhs, `${currentAlpha}`);
        } else {
          currentAlpha = parsed;
          scalarVars.set(lhsLower, parsed);
        }
      } else if (op === "=" && lhsLower === "m") {
        const parsedVec = uniform;
        if (parsedVec === null || !parsedVec.some(Boolean)) {
          recordUnsupportedExpr(lineNo, "m", "unsupported_initial_magnetization", rhs, "uniform(1, 0, 0)");
        } else if (!seenStage) {
          initialMVec = parsedVec;
          initialMLine = lineNo;
        } else {
          pendingMReset = parsedVec;
          resetLine = lineNo;
        }
      } else if (numVal !== null) {
        scalarVars.set(lhsLower, numVal);
      } else if (vecVal !== null) {
        vectorVars.set(lhsLower, vecVal);
      } else {
        exprAliases.set(lhsLower, sample.expression);
        if (/\.\s*(?:get|average)\s*\(/i.test(sample.expression)) {
          exprAliasLines.set(lhsLower, sample.sampledAt);
        }
      }
      continue;
    }

    if (/^Run\s*\(/i.test(stripped)) {
      const inner = extractCallInner(stripped.replace(/;$/, ""), /^Run\s*\(/i);
      const durationS = inner !== null ? parseSimpleNumberExpr(inner, scalarVars) : null;
      if (durationS === null || durationS <= 0) {
        const message = "Nie ustalono dodatniego czasu Run w linii " + lineNo + ". Pominięto etap.";
        diagnostics.push({
          line: lineNo, construct: "unsupported_numeric_expression", symbol: "Run", severity: "unsupported", message,
        });
        omittedPhysicsIssue ??= message;
        continue;
      }
      seenStage = true;
      if (stepIssue) {
        trajectoryIssue ??= stepIssue;
        diagnostics.push({
          line: lineNo, construct: stepIssue === adaptiveRk4Issue
            ? "unsupported_adaptive_rk4" : "unsupported_timestep",
          symbol: "Run", severity: "unsupported", message: stepIssue,
        });
      }
      stages.push({
        kind: "run",
        durationS,
        alpha: currentAlpha,
        fixDt: fixDtVal,
        stepIssue,
        resetM: pendingMReset,
        bExt: pendingBExt,
        line: lineNo,
      });
      pendingMReset = null;
      pendingBExt = null;
      continue;
    }

    if (/^Relax\s*\(\s*\)/i.test(stripped)) {
      seenStage = true;
      stages.push({
        kind: "relax",
        durationS: null,
        alpha: currentAlpha,
        fixDt: fixDtVal,
        stepIssue,
        resetM: pendingMReset,
        bExt: pendingBExt,
        line: lineNo,
      });
      pendingMReset = null;
      pendingBExt = null;
      continue;
    }

    if (/^Minimize\s*\(\s*\)/i.test(stripped)) {
      seenStage = true;
      stages.push({
        kind: "minimize",
        durationS: null,
        alpha: currentAlpha,
        fixDt: fixDtVal,
        stepIssue,
        resetM: pendingMReset,
        bExt: pendingBExt,
        line: lineNo,
      });
      pendingMReset = null;
      pendingBExt = null;
      continue;
    }

    if (/^expectv?\s*\(/i.test(stripped)) {
      const vector = /^expectv/i.test(stripped);
      const inner = extractCallInner(stripped.replace(/;$/, ""), /^expectv?\s*\(/i);
      const parts = inner !== null ? splitTopLevelArgs(inner) : null;
      if (parts?.length !== 4) {
        diagnostics.push({
          line: lineNo, construct: "unsupported_expectation", symbol: vector ? "expectv" : "expect",
          severity: "unsupported", message: "Nie rozpoznano czterech argumentów porównania w linii " + lineNo + ".",
        });
        continue;
      }
      const rawLabel = unquoteMx3String(parts[0]!) ?? parts[0]!.trim();
      const actualExpr = parts[1]!.trim();
      const sample = resolveMx3Sample(actualExpr, exprAliases, exprAliasLines, lineNo);
      const tol = parseSimpleNumberExpr(parts[3]!, scalarVars);
      if (vector) {
        const wantVec = parseMx3Vector3(parts[2]!, scalarVars, vectorVars);
        probeCommands?.set(lineNo, "constant");
        const components: readonly ("x" | "y" | "z")[] = ["x", "y", "z"];
        for (let c = 0; c < 3; c += 1) {
          const comp = components[c]!;
          const mapped = inferFullmagObservableFromMx3Expect(
            rawLabel, sample.expression, comp, samplesWithDmi.has(sample.sampledAt) || samplesWithDmi.has(lineNo),
          );
          addExpect({
            line: lineNo,
            label: `${rawLabel || "expectv"}[${c}]`,
            actual_expr: `${actualExpr}[${c}]`,
            expected_value: wantVec ? wantVec[c]! : null,
            tolerance: tol,
            kind: "vector_component",
            component: comp,
            ...mapped,
          }, sample.sampledAt);
        }
      } else {
        const expectedVal = parseSimpleNumberExpr(parts[2]!, scalarVars);
        probeCommands?.set(lineNo, {
          kind: "expect", ...sample,
          literalLabel: !!rawLabel && /^"(?:[^"\\\x00-\x1f]|\\["\\])*"$/.test(parts[0]!),
        });
        const energy = totalEnergyExpression(actualExpr, lineNo, energyValues);
        const mapped = matchesAnisenergy(energy)
          ? { observable_key: "energy_ratio_R", unit: "1" }
          : inferFullmagObservableFromMx3Expect(
              rawLabel, sample.expression, null, samplesWithDmi.has(sample.sampledAt) || samplesWithDmi.has(lineNo),
            );
        addExpect({
          line: lineNo,
          label: rawLabel || "expect",
          actual_expr: actualExpr,
          expected_value: expectedVal,
          tolerance: tol,
          kind: "scalar",
          component: null,
          ...mapped,
        }, sample.sampledAt);
      }
      continue;
    }
  }

  const g = grid ?? [32, 32, 1];
  const c = cell ?? [4e-9, 4e-9, 4e-9];
  const lx = g[0] * c[0];
  const ly = g[1] * c[1];
  const lz = g[2] * c[2];
  if (!stages.length && probeCommands && ![lx, ly, lz].every(Number.isFinite)) {
    diagnostics.push({
      line: 1, construct: "unsupported_static_probe", symbol: "SetCellsize", severity: "unsupported",
      message: "Wymiary domeny sondy statycznej muszą być skończone.",
    });
  }
  const staticPlan = !stages.length && probeCommands
    ? planStaticDemagProbes(executableLines, probeCommands, extractedExpects, diagnostics)
    : null;

  if (pendingMReset) {
    diagnostics.push({
      line: resetLine, construct: "mid_stage_state_reset", symbol: "m", severity: "unsupported",
      message: "Reset magnetyzacji po ostatnim etapie nie ma odpowiadającego mu wyniku Fullmaga.",
    });
  }
  diagnostics.sort((left, right) => (left.line ?? 0) - (right.line ?? 0));
  const lastStage = stages.at(-1);
  const unappliedStateChange = lastStage && diagnostics.find((diagnostic) =>
    (diagnostic.line ?? 0) > lastStage.line &&
      (diagnostic.construct === "mid_stage_state_reset" || diagnostic.construct === "mid_stage_field_change"),
  );
  const assessedExpects = staticPlan?.assessed ?? extractedExpects.map((expectation): Mx3ExpectExpression => {
    if (expectation.comparison_issue) return expectation;
    const invalid = invalidMx3Target(expectation);
    if (invalid) return { ...expectation, comparison_issue: invalid };
    if (!lastStage) {
      return { ...expectation, comparison_issue: "Źródło nie wykonuje etapu odpowiadającego końcowemu wynikowi Fullmaga." };
    }
    const sampledAt = expectSampledAt.get(expectation) ?? expectation.line;
    if (sampledAt < lastStage.line) {
      return { ...expectation, comparison_issue: "Odczyt pochodzi sprzed ostatniego etapu i wymaga wyniku z tamtego etapu." };
    }
    if (unappliedStateChange && sampledAt > (unappliedStateChange.line ?? 0)) {
      return { ...expectation, comparison_issue: "Odczyt następuje po zmianie stanu, której nie obejmuje ostatni wynik Fullmaga." };
    }
    return omittedPhysicsIssue ? { ...expectation, comparison_issue: omittedPhysicsIssue } : expectation;
  });

  const translation = (script: readonly string[], integrator: LlgIntegratorChoice | null = null): AnalyzeMx3DetailedResult => {
    if (opts.includeFallbackUnverifiedDiagnostic) {
      diagnostics.push({
        code: "STATIC_FALLBACK_UNVERIFIED",
        construct: "static_analyzer_fallback",
        message:
          "Translacja wykonana w trybie podglądu offline (static_analyzer) bez natywnego mostka AST Pythona fullmag.importers.mx3 — zablokowana przed kwalifikacją.",
        severity: "unsupported",
      });
    }
    const mu0 = 4 * Math.PI * 1e-7;
    const lExNm =
      !staticPlan && enableDemag && msatVal > 0 && aexVal > 0 ? Math.sqrt((2 * aexVal) / (mu0 * msatVal * msatVal)) * 1e9 : null;
    const deltaWNm = Math.abs(ku1Val) > 0 && aexVal > 0 ? Math.sqrt(aexVal / Math.abs(ku1Val)) * 1e9 : null;
    const studyPy = script.join("\n") + "\n";
    // Saved versions persist diagnostics, but not the live expectation preview.
    // Keep individual omissions without repeating a single unsupported operation
    // for every affected component of the same field.
    const reported = new Set(diagnostics.map(d => d.message));
    const skipped: ImporterDiagnosticItem[] = [];
    for (const item of assessedExpects) {
      if (!item.comparison_issue || reported.has(item.comparison_issue)) continue;
      skipped.push({
        line: item.line, construct: "unsupported_expectation", symbol: item.label || "expect",
        message: item.comparison_issue, severity: "partial",
      });
    }
    const issues = [...diagnostics, ...skipped].sort((a, b) => (a.line ?? 0) - (b.line ?? 0));
    const response: Mx3TranslateResponse = {
      translator_source: "static_analyzer",
      study_py: studyPy,
      fem_study_py: generateVariantScript(studyPy, {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: enableDemag ? "poisson_robin" : "auto",
        fem_airbox: enableDemag ? { ...DEFAULT_AIRBOX, mode: "auto" } : null,
        integrator,
      }),
      diagnostics: issues,
      fidelity_status: opts.includeFallbackUnverifiedDiagnostic ? "blocked_by_fidelity" : issues.length ? "warning" : "verified",
      extracted_expects: assessedExpects,
      detected_grid: grid,
      detected_cell_m: cell,
      stages_detected: staticPlan?.probes.size ?? stages.length,
      ...(staticPlan && {
        static_probes_detected: staticPlan.probes.size,
        static_demag_bindings: Array.from(staticPlan.bindings, ([key, { m, axis }]) => ({
          key, stage_id: staticPlan.probes.get(m)!, axis, m,
        })),
      }),
    };
    return { response, characteristicLengthsNm: { l_ex_nm: lExNm, delta_w_nm: deltaWNm } };
  };
  if (!stages.length && !staticPlan?.probes.size) {
    if (!diagnostics.length) {
      diagnostics.push({
        line: assessedExpects[0]?.line ?? 1, construct: "missing_stage", symbol: "stage", severity: "unsupported",
        message: assessedExpects[0]?.comparison_issue ?? "Brak rozpoznanego etapu lub obsługiwanej sondy statycznej.",
      });
    }
    return translation(['raise ValueError("No supported MuMax3 stage or static probe. Review the translation diagnostics.")']);
  }

  const fmtVec3 = (v: readonly [number, number, number]): string =>
    `(${formatPythonFloat(v[0])}, ${formatPythonFloat(v[1])}, ${formatPythonFloat(v[2])})`;

  const expectKeys = new Set(assessedExpects.filter((e) => !e.comparison_issue).map((e) => e.observable_key));
  const anisenergy = expectKeys.has("energy_ratio_R");
  const studySlug = opts.studyName?.trim() || "mx3_translated_study";
  const outLines: string[] = [
    '"""Auto-translated Fullmag physical study from MuMax3 (.mx3).',
    "",
    `Grid: ${g[0]} x ${g[1]} x ${g[2]} cells (${formatScaledNumber(c[0])} x ${formatScaledNumber(c[1])} x ${formatScaledNumber(c[2])} m),`,
    `domain: ${formatScaledNumber(lx)} x ${formatScaledNumber(ly)} x ${formatScaledNumber(lz)} m.`,
    '"""',
    "",
    "import math",
    "import fullmag as fm",
    "",
    `study = fm.study(${pyStringLiteral(studySlug)})`,
    'study.engine("fdm")',
    'study.device("auto", precision="double")',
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
    `film.Ms = ${staticPlan ? formatPythonFloat(msatVal) : formatScaledNumber(msatVal)}`,
    aexVal > 0
      ? `film.Aex = ${formatScaledNumber(aexVal)}`
      : "film.Aex = 1e-12  # placeholder required by Material; exchange disabled",
  ];

  if (staticPlan) {
    outLines.push(
      "study.disable_exchange()",
      "study.demag()",
    );
    for (const [m, id] of staticPlan.probes) {
      outLines.push(
        "",
        `film.m = fm.texture.uniform${fmtVec3(m)}`,
        `study.stages.add_static_probe(stage_id=${pyStringLiteral(id)}, quantity="B_demag")`,
      );
    }
    outLines.push(
      "", "",
      "def compute_observables(results):",
      '    by_id = {stage["stage_id"]: stage for stage in results}',
      '    return {"observables": {',
    );
    for (const [key, { m, axis }] of staticPlan.bindings) {
      const id = staticPlan.probes.get(m)!;
      outLines.push(`        ${pyStringLiteral(key)}: by_id[${pyStringLiteral(id)}]["field_averages"]["B_demag"][${axis}],`);
    }
    outLines.push("    }}");
    return translation(outLines);
  }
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
  outLines.push(`film.alpha = ${formatPythonFloat(stages[0]!.alpha)}`);
  // MuMax3 uniform() specifies a direction. The public texture preset normalizes
  // it before dispatch, including on devices that upload raw vectors unchanged.
  outLines.push(`film.m = fm.texture.uniform${fmtVec3(initialMVec)}`);
  outLines.push("");

  if (initialBExt !== null && (initialBExt[0] !== 0 || initialBExt[1] !== 0 || initialBExt[2] !== 0)) {
    outLines.push(
      `study.b_ext(${formatScaledNumber(initialBExt[0])}, ${formatScaledNumber(initialBExt[1])}, ${formatScaledNumber(initialBExt[2])})`,
    );
  }
  if (aexVal > 0) {
    outLines.push("study.exchange()");
  } else {
    outLines.push("study.disable_exchange()");
  }
  if (enableDemag) {
    outLines.push("study.demag()");
  } else {
    outLines.push("study.disable_demag()");
  }

  // Use the reference study's RK4 step only when anisenergy leaves the step unspecified.
  let configuredFixDt = stages[0]!.fixDt ?? (anisenergy ? 20e-15 : null);
  const resolvedIntegrator: LlgIntegratorChoice =
    solverCode === 2
      ? configuredFixDt !== null
        ? "heun"
        : "rk23"
      : solverCode === 3
        ? "rk23"
        : solverCode === 4
          ? "rk4"
          : solverCode === 5
            ? "rk45"
            : anisenergy && stages[0]!.fixDt === null
              ? "rk4"
              : "rk45";
  const initialTimestep =
    configuredFixDt !== null
      ? ", fix_dt=" + formatScaledNumber(configuredFixDt)
      : resolvedIntegrator === "rk45" || resolvedIntegrator === "rk23"
        ? ", max_err=1e-5, dt_max=1e-11"
        : "";
  const gammaLLText =
    Math.abs(gammaLLVal - 1.7595e11) <= 1e-3 ? "1.7595e11" : formatScaledNumber(gammaLLVal);
  const gamma = `, gamma=${gammaLLText} * 4e-7 * math.pi`;
  outLines.push(`study.solver(integrator="${resolvedIntegrator}"${initialTimestep}${gamma})`);

  const saveEvery = tableAutoSaveS ?? (anisenergy ? 1e-12 : 20.0e-12);
  outLines.push("");
  outLines.push(`study.save("E_total", every=${formatScaledNumber(saveEvery)})`);
  if (ku1Val !== 0.0 || expectKeys.has("e_ani_final")) {
    outLines.push(`study.save("E_ani", every=${formatScaledNumber(saveEvery)})`);
  }
  if (aexVal > 0 && expectKeys.has("e_ex_final")) {
    outLines.push(`study.save("E_ex", every=${formatScaledNumber(saveEvery)})`);
  }
  if (enableDemag && expectKeys.has("e_demag_final")) {
    outLines.push(`study.save("E_demag", every=${formatScaledNumber(saveEvery)})`);
  }
  if (
    expectKeys.has("e_ext_final") &&
    (initialBExt !== null || stages.some((st) => st.bExt !== null))
  ) {
    outLines.push(`study.save("E_ext", every=${formatScaledNumber(saveEvery)})`);
  }
  outLines.push(`study.save("m", every=${formatScaledNumber(saveEvery)})`);
  if (anisenergy) {
    // FEM exposes the measured initialization row in the physical-time table.
    outLines.push(`study.tableautosave(${formatScaledNumber(saveEvery)}, quantities=["step", "t", "mx", "my", "mz", "e_total", "e_ani", "e_ex", "e_demag", "e_ext"])`);
  }

  let prevAlpha = stages[0]!.alpha;
  for (let idx = 0; idx < stages.length; idx += 1) {
    const st = stages[idx]!;
    const stageNum = idx + 1;
    outLines.push("");
    const hasReset = st.resetM !== null;
    const hasAlphaChange = idx > 0 && Math.abs(st.alpha - prevAlpha) > 1e-15;
    const hasBExtChange = st.bExt !== null;
    if (hasReset || hasAlphaChange || hasBExtChange) {
      outLines.push(
        `# Stage ${stageNum} (.mx3 line ${formatPythonInt(st.line)}) — FIDELITY FIX: explicit state/parameter update`,
      );
    } else {
      outLines.push(`# Stage ${stageNum} (.mx3 line ${formatPythonInt(st.line)})`);
    }
    if (st.resetM !== null) {
      outLines.push(`film.m = fm.texture.uniform${fmtVec3(st.resetM)}`);
    }
    if (hasAlphaChange) {
      outLines.push(`film.alpha = ${formatPythonFloat(st.alpha)}`);
    }
    if (st.bExt !== null) {
      outLines.push(
        `study.b_ext(${formatScaledNumber(st.bExt[0])}, ${formatScaledNumber(st.bExt[1])}, ${formatScaledNumber(st.bExt[2])})`,
      );
    }
    prevAlpha = st.alpha;

    if (st.kind === "run") {
      if (st.stepIssue) {
        outLines.push("raise ValueError(" + pyStringLiteral(st.stepIssue) + ")");
      } else if (st.fixDt !== null && st.fixDt !== configuredFixDt) {
        outLines.push("study.solver(fix_dt=" + formatScaledNumber(st.fixDt) + ")");
        configuredFixDt = st.fixDt;
      }
      outLines.push(
        `study.stages.add_run(${formatScaledNumber(st.durationS)}, stage_id="stage_${formatPythonInt(stageNum)}")`,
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

  return translation(outLines, resolvedIntegrator);
}

export function analyzeMx3Source(
  mx3Source: string,
  opts: AnalyzeMx3SourceOptions = {},
): Mx3TranslateResponse {
  return analyzeMx3SourceDetailed(mx3Source, opts).response;
}

const HETEROGENEOUS_MS_OBSERVABLE_REMAP: Readonly<Record<string, string>> = {
  mx_final: "mx_volume_weighted",
  my_final: "my_volume_weighted",
  mz_final: "mz_volume_weighted",
};

function remapHeterogeneousMsObservableKey(key: string, heterogeneousMs: boolean): string {
  if (!heterogeneousMs) return key;
  return HETEROGENEOUS_MS_OBSERVABLE_REMAP[key] ?? key;
}

function generateFemPreviewFromCanonicalScript(canonicalStudyPy: string): string | null {
  if (!/\bfm\.study\s*\(/.test(canonicalStudyPy)) return null;
  const studyMatch = canonicalStudyPy.match(/^\s*([A-Za-z_]\w*)\s*=\s*fm\.study\s*\(/m);
  const studyVar = studyMatch?.[1] ?? "study";
  const demagDisabled = isDemagExplicitlyDisabled(canonicalStudyPy, studyVar);
  return generateVariantScript(canonicalStudyPy, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    execution_mode: "strict",
    fem_demag: demagDisabled ? "auto" : "poisson_robin",
    fem_airbox: demagDisabled ? null : { ...DEFAULT_AIRBOX, mode: "auto" },
  });
}

function deriveBridgeFidelityStatus(
  diagnostics: readonly ImporterDiagnosticItem[],
): FidelityStatusKind {
  if (diagnostics.some((d) => d.severity === "unsupported" || d.severity === "diverged")) {
    return "blocked_by_fidelity";
  }
  if (diagnostics.length > 0) {
    return "warning";
  }
  return "verified";
}

function normalizeMx3BridgeOutput(raw: Mx3ValidBridgeOutput): Mx3ValidBridgeOutput {
  const heterogeneousMs = Boolean(raw.heterogeneous_ms);
  const diagnostics = Array.isArray(raw.fidelity_diagnostics) ? raw.fidelity_diagnostics : [];
  const extractedExpects = (Array.isArray(raw.extracted_expects) ? raw.extracted_expects : []).map(
    (ex): Mx3ExpectExpression => {
      if (!ex.observable_key || !heterogeneousMs) return ex;
      const mappedKey = remapHeterogeneousMsObservableKey(ex.observable_key, true);
      return mappedKey === ex.observable_key ? ex : { ...ex, observable_key: mappedKey };
    },
  );
  const femScript =
    raw.fem_python_script !== undefined
      ? raw.fem_python_script
      : generateFemPreviewFromCanonicalScript(raw.canonical_python_script);
  return {
    ...raw,
    fem_python_script: femScript,
    extracted_expects: extractedExpects,
    fidelity_diagnostics: diagnostics,
    fidelity_status: raw.fidelity_status ?? deriveBridgeFidelityStatus(diagnostics),
    heterogeneous_ms: heterogeneousMs,
  };
}

function resolveFullmagRepoRootForBridge(explicitRoot?: string | null): string | null {
  if (explicitRoot && explicitRoot.trim()) {
    const resolvedExplicit = path.resolve(explicitRoot.trim());
    return existsSync(
      path.join(resolvedExplicit, "packages", "fullmag-py", "src", "fullmag", "importers", "mx3", "valid_bridge.py"),
    )
      ? resolvedExplicit
      : null;
  }
  const candidates: string[] = [];
  if (process.env.FULLMAG_MAIN_REPO && process.env.FULLMAG_MAIN_REPO.trim()) {
    candidates.push(path.resolve(process.env.FULLMAG_MAIN_REPO.trim()));
  }
  let cursor = path.dirname(fileURLToPath(import.meta.url));
  for (let depth = 0; depth < 7; depth += 1) {
    candidates.push(cursor);
    const parent = path.dirname(cursor);
    if (parent === cursor) break;
    cursor = parent;
  }
  candidates.push(process.cwd());
  for (const cand of candidates) {
    if (
      existsSync(
        path.join(cand, "packages", "fullmag-py", "src", "fullmag", "importers", "mx3", "valid_bridge.py"),
      )
    ) {
      return cand;
    }
  }
  return null;
}

function resolveStandaloneBridgePythonRoot(explicitRoot?: string | null): string | null {
  const candidates: string[] = [];
  if (explicitRoot && explicitRoot.trim()) {
    const resolvedExplicit = path.resolve(explicitRoot.trim());
    candidates.push(
      path.join(resolvedExplicit, "workers", "solver", "python"),
      path.join(resolvedExplicit, "testlab", "workers", "solver", "python"),
    );
  }
  candidates.push(
    fileURLToPath(new URL("../../../workers/solver/python", import.meta.url)),
    fileURLToPath(new URL("../../../../workers/solver/python", import.meta.url)),
  );
  let cursor = path.dirname(fileURLToPath(import.meta.url));
  for (let depth = 0; depth < 7; depth += 1) {
    candidates.push(
      path.join(cursor, "workers", "solver", "python"),
      path.join(cursor, "testlab", "workers", "solver", "python"),
    );
    const parent = path.dirname(cursor);
    if (parent === cursor) break;
    cursor = parent;
  }
  for (const cand of candidates) {
    if (existsSync(path.join(cand, "mx3", "valid_bridge.py"))) {
      return cand;
    }
  }
  return null;
}

function execLocalPythonBridgeModule(params: {
  readonly pythonBin: string;
  readonly moduleName: string;
  readonly studyName: string;
  readonly mx3Source: string;
  readonly cwd: string;
  readonly pythonPath: string;
}): Promise<{ readonly exitCode: number; readonly stdout: string; readonly stderr: string }> {
  return new Promise((resolve) => {
    const child = execFile(
      params.pythonBin,
      ["-B", "-m", params.moduleName, `--study-name=${params.studyName}`],
      {
        cwd: params.cwd,
        env: {
          ...process.env,
          ...(params.pythonPath ? { PYTHONPATH: params.pythonPath } : {}),
          PYTHONUNBUFFERED: "1",
        },
        timeout: 12_000,
        maxBuffer: 4 * 1024 * 1024,
      },
      (err, stdout, stderr) => {
        if (err) {
          const code = typeof (err as NodeJS.ErrnoException).code === "number" ? Number(err.code) : 1;
          resolve({
            exitCode: code,
            stdout: String(stdout ?? ""),
            stderr: String(stderr ?? err.message ?? ""),
          });
          return;
        }
        resolve({
          exitCode: 0,
          stdout: String(stdout ?? ""),
          stderr: String(stderr ?? ""),
        });
      },
    );
    child.stdin?.end(params.mx3Source, "utf8");
  });
}

export interface TranslateMx3AstBridgeOptions {
  readonly studyName?: string;
  readonly dispatchFastRpc?: (payload: {
    rpc_kind: "translate_mx3";
    mx3_source: string;
    study_name?: string;
  }) => Promise<Mx3ValidBridgeOutput | null>;
  readonly pythonExecutable?: string | null;
  readonly repoRoot?: string | null;
}

export async function translateMx3WithAstBridge(
  mx3Source: string,
  opts: TranslateMx3AstBridgeOptions = {},
): Promise<Mx3ValidBridgeOutput> {
  const studyName = opts.studyName?.trim() || "mx3_import";

  // 1. Local Python AST bridge (`mx3.valid_bridge` for stdlib-only hosts, falling back to installed `fullmag.importers.mx3.valid_bridge`)
  if (opts.pythonExecutable !== null) {
    const explicitBin = opts.pythonExecutable?.trim() || process.env.TESTLAB_PYTHON_BIN?.trim() || "";
    const pythonBins = explicitBin
      ? [explicitBin]
      : process.platform === "win32"
        ? ["python3", "python"]
        : ["python3"];
    const repoRoot = resolveFullmagRepoRootForBridge(opts.repoRoot);
    const standalonePyRoot = resolveStandaloneBridgePythonRoot(opts.repoRoot);
    const pyPaths: string[] = [];
    if (repoRoot) {
      const importersDir = path.join(repoRoot, "packages", "fullmag-py", "src", "fullmag", "importers");
      const srcDir = path.join(repoRoot, "packages", "fullmag-py", "src");
      if (existsSync(importersDir)) pyPaths.push(importersDir);
      if (existsSync(srcDir)) pyPaths.push(srcDir);
    }
    if (standalonePyRoot && !pyPaths.includes(standalonePyRoot)) {
      pyPaths.push(standalonePyRoot);
    }
    if (process.env.PYTHONPATH) {
      pyPaths.push(process.env.PYTHONPATH);
    }
    const pythonPath = pyPaths.join(path.delimiter);
    const standaloneTestlabRoot = standalonePyRoot ? path.resolve(standalonePyRoot, "../../..") : null;
    const explicitDir =
      opts.repoRoot?.trim() && existsSync(path.resolve(opts.repoRoot.trim()))
        ? path.resolve(opts.repoRoot.trim())
        : null;
    const cwd =
      repoRoot ??
      explicitDir ??
      (standaloneTestlabRoot && existsSync(standaloneTestlabRoot) ? standaloneTestlabRoot : process.cwd());

    for (const pythonBin of pythonBins) {
      let localRes = await execLocalPythonBridgeModule({
        pythonBin,
        moduleName: "mx3.valid_bridge",
        studyName,
        mx3Source,
        cwd,
        pythonPath,
      });
      if (localRes.exitCode !== 0 && /No module named/i.test(localRes.stderr)) {
        localRes = await execLocalPythonBridgeModule({
          pythonBin,
          moduleName: "fullmag.importers.mx3.valid_bridge",
          studyName,
          mx3Source,
          cwd,
          pythonPath,
        });
      }
      if (localRes.exitCode === 0 && localRes.stdout.trim()) {
        try {
          const parsed = JSON.parse(localRes.stdout) as Mx3ValidBridgeOutput;
          if (parsed && typeof parsed.canonical_python_script === "string") {
            return normalizeMx3BridgeOutput(parsed);
          }
        } catch {
          // Fall through to fast_rpc / static fallback
        }
      }
    }
  }

  // 2. Provisioner outbound long-poll `fast_rpc` (`rpc_kind: "translate_mx3"`)
  if (typeof opts.dispatchFastRpc === "function") {
    try {
      const rpcRes = await opts.dispatchFastRpc({
        rpc_kind: "translate_mx3",
        mx3_source: mx3Source,
        ...(opts.studyName ? { study_name: studyName } : {}),
      });
      if (rpcRes && typeof rpcRes.canonical_python_script === "string") {
        return normalizeMx3BridgeOutput(rpcRes);
      }
    } catch {
      // Fall through to offline static fallback
    }
  }

  // 3. Offline static analyzer fallback (explicitly marked `STATIC_FALLBACK_UNVERIFIED` -> `blocked_by_fidelity`)
  const detailed = analyzeMx3SourceDetailed(mx3Source, {
    ...(opts.studyName ? { studyName } : {}),
    includeFallbackUnverifiedDiagnostic: true,
  });
  return {
    translator_source: "static_analyzer",
    canonical_python_script: detailed.response.study_py,
    fem_python_script: detailed.response.fem_study_py ?? null,
    extracted_expects: detailed.response.extracted_expects,
    fidelity_diagnostics: detailed.response.diagnostics,
    fidelity_status: detailed.response.fidelity_status,
    geometry_summary: {
      grid_size: detailed.response.detected_grid,
      cell_size_m: detailed.response.detected_cell_m,
      stages_detected: detailed.response.stages_detected,
      ...(detailed.response.static_probes_detected != null && { static_probes_detected: detailed.response.static_probes_detected }),
    },
    ...(detailed.response.static_demag_bindings && { static_demag_bindings: detailed.response.static_demag_bindings }),
    characteristic_lengths_nm: detailed.characteristicLengthsNm,
    heterogeneous_ms: false,
  };
}

function asNumericTriple(val: unknown): readonly [number, number, number] | null {
  if (
    Array.isArray(val) &&
    val.length === 3 &&
    val.every((item) => typeof item === "number" && Number.isFinite(item))
  ) {
    return [val[0] as number, val[1] as number, val[2] as number];
  }
  return null;
}

export function bridgeOutputToTranslateResponse(
  bridge: Mx3ValidBridgeOutput,
): Mx3TranslateResponse {
  const normalized = normalizeMx3BridgeOutput(bridge);
  const geom = (normalized.geometry_summary ?? {}) as Record<string, unknown>;
  const stagesDetected =
    typeof geom.stages_detected === "number" && Number.isFinite(geom.stages_detected)
      ? Math.max(0, Math.round(geom.stages_detected))
      : 0;
  return {
    translator_source: normalized.translator_source,
    study_py: normalized.canonical_python_script,
    ...(normalized.fem_python_script ? { fem_study_py: normalized.fem_python_script } : {}),
    diagnostics: normalized.fidelity_diagnostics,
    fidelity_status:
      normalized.fidelity_status ?? deriveBridgeFidelityStatus(normalized.fidelity_diagnostics),
    extracted_expects: normalized.extracted_expects,
    detected_grid: asNumericTriple(geom.grid_size),
    detected_cell_m: asNumericTriple(geom.cell_size_m),
    stages_detected: stagesDetected,
    ...(typeof geom.static_probes_detected === "number" && Number.isInteger(geom.static_probes_detected)
      && geom.static_probes_detected >= 0 && geom.static_probes_detected <= stagesDetected
      && { static_probes_detected: geom.static_probes_detected }),
    ...(normalized.static_demag_bindings && { static_demag_bindings: normalized.static_demag_bindings }),
  };
}

export function buildAssertionsFromMx3BridgeOutput(
  bridge: Pick<Mx3ValidBridgeOutput, "extracted_expects" | "heterogeneous_ms">,
  opts: {
    readonly stepId?: string;
    readonly mode?: "numeric" | "oracle_mumax3";
  } = {},
): (NumericCloseAssertion | ParityCloseAssertion)[] {
  const stepId = opts.stepId?.trim() || "solve";
  const mode = opts.mode ?? "numeric";
  const heterogeneousMs = Boolean(bridge.heterogeneous_ms);
  const usedIds = new Set<string>();

  const allocateId = (base: string, line?: number | null, idx = 0): string => {
    const clean = base.replace(/[^a-zA-Z0-9_.-]+/g, "_").replace(/^_+|_+$/g, "") || "metric";
    if (!usedIds.has(clean)) {
      usedIds.add(clean);
      return clean;
    }
    if (line != null && Number.isFinite(line)) {
      const withLine = `${clean}_l${Math.round(line)}`;
      if (!usedIds.has(withLine)) {
        usedIds.add(withLine);
        return withLine;
      }
    }
    let n = idx + 1;
    while (usedIds.has(`${clean}_${n}`)) n += 1;
    const id = `${clean}_${n}`;
    usedIds.add(id);
    return id;
  };

  const validExpects = (bridge.extracted_expects ?? []).filter((ex) => {
    if (ex.comparison_issue) return false;
    if (!ex.observable_key?.trim() || !ex.unit?.trim()) return false;
    if (ex.tolerance == null || !Number.isFinite(ex.tolerance) || ex.tolerance < 0) return false;
    if (mode === "numeric" && (ex.expected_value == null || !Number.isFinite(ex.expected_value))) {
      return false;
    }
    return true;
  });

  if (!bridge.extracted_expects.length && mode === "oracle_mumax3") {
    const magFields = heterogeneousMs
      ? (["mx_volume_weighted", "my_volume_weighted", "mz_volume_weighted"] as const)
      : (["mx_final", "my_final", "mz_final"] as const);
    return magFields.map((field) => ({
      assertion_id: allocateId(field),
      step_id: stepId,
      kind: "parity.close" as const,
      actual: { artifact: "observables.json", field },
      baseline: { source: "oracle_mumax3" as const, field },
      atol: 1e-3,
      rtol: 0,
      unit: "1",
      description: `Parytet ${field} względem MuMax3 Oracle`,
    }));
  }

  return validExpects.map((ex, index) => {
    const field = remapHeterogeneousMsObservableKey(ex.observable_key!.trim(), heterogeneousMs);
    const assertionId = allocateId(field, ex.line, index);
    const atol = Number(ex.tolerance);
    const unit = ex.unit!.trim();
    if (mode === "oracle_mumax3") {
      return {
        assertion_id: assertionId,
        step_id: stepId,
        kind: "parity.close" as const,
        actual: { artifact: "observables.json", field },
        baseline: { source: "oracle_mumax3" as const, field },
        atol,
        rtol: 0,
        unit,
        ...(ex.line != null ? { source_line: ex.line } : {}),
        description: `Parytet ${field} względem MuMax3 Oracle`,
      };
    }
    return {
      assertion_id: assertionId,
      step_id: stepId,
      kind: "numeric.close" as const,
      actual: { artifact: "observables.json", field },
      reference: { field },
      expected_value: Number(ex.expected_value),
      atol,
      rtol: 0,
      unit,
      ...(ex.line != null ? { source_line: ex.line } : {}),
      description: `Wykryto z reference.mx3:${ex.line} (${ex.label})`,
    };
  });
}

function stripPythonInlineComment(line: string): string {
  let quote: string | null = null;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i]!;
    if (quote) {
      if (ch === "\\") {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
    } else if (ch === "'" || ch === '"') {
      quote = ch;
    } else if (ch === "#") {
      return line.slice(0, i);
    }
  }
  return line;
}

function scanPythonStatementEnd(lines: readonly string[], startLine: number): number {
  let depth = 0;
  let started = false;
  let quote: string | null = null;
  for (let i = startLine; i < lines.length; i += 1) {
    const line = lines[i]!;
    for (let pos = 0; pos < line.length; pos += 1) {
      const ch = line[pos]!;
      if (quote) {
        if (ch === "\\") {
          pos += 1;
          continue;
        }
        if (ch === quote) quote = null;
        continue;
      }
      if (ch === "#") break;
      if (ch === "'" || ch === '"') {
        quote = ch;
        continue;
      }
      if (ch === "(" || ch === "[" || ch === "{") {
        depth += 1;
        started = true;
      } else if (ch === ")" || ch === "]" || ch === "}") {
        depth = Math.max(0, depth - 1);
      }
    }
    if (started && depth === 0) {
      return i;
    }
    if (!started && i === startLine && !/\\\s*$/.test(stripPythonInlineComment(line))) {
      return i;
    }
  }
  return startLine;
}

interface PythonCallSpan {
  readonly startLine: number;
  readonly endLine: number;
  readonly indent: string;
  readonly fullText: string;
  readonly innerArgs: string;
}

function findPythonCallSpan(source: string, callRegex: RegExp): PythonCallSpan | null {
  const lines = source.split("\n");
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i]!;
    if (!callRegex.test(line)) continue;
    const endLine = scanPythonStatementEnd(lines, i);
    const fullText = lines.slice(i, endLine + 1).join("\n");
    const indent = (line.match(/^(\s*)/)?.[1]) ?? "";
    const openIdx = fullText.indexOf("(");
    if (openIdx === -1) return null;
    // Locate the closing ')' matching openIdx (respecting strings and comments).
    let depth = 0;
    let quote: string | null = null;
    let inComment = false;
    let closeIdx = -1;
    for (let pos = openIdx; pos < fullText.length; pos += 1) {
      const ch = fullText[pos]!;
      if (inComment) {
        if (ch === "\n") inComment = false;
        continue;
      }
      if (quote) {
        if (ch === "\\") {
          pos += 1;
          continue;
        }
        if (ch === quote) quote = null;
        continue;
      }
      if (ch === "#") {
        inComment = true;
        continue;
      }
      if (ch === "'" || ch === '"') {
        quote = ch;
        continue;
      }
      if (ch === "(") {
        depth += 1;
      } else if (ch === ")") {
        depth -= 1;
        if (depth === 0) {
          closeIdx = pos;
          break;
        }
      }
    }
    if (closeIdx === -1) return null;
    return {
      startLine: i,
      endLine,
      indent,
      fullText,
      innerArgs: fullText.slice(openIdx + 1, closeIdx),
    };
  }
  return null;
}

function stripPythonArgComments(piece: string): string {
  return piece
    .split("\n")
    .map((line) => stripPythonInlineComment(line).trimEnd())
    .filter((line) => line.trim().length > 0)
    .join("\n")
    .trim();
}

function splitPythonTopLevelArgs(inner: string): string[] | null {
  const args: string[] = [];
  let depth = 0;
  let quote: string | null = null;
  let inComment = false;
  let start = 0;
  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i]!;
    if (inComment) {
      if (ch === "\n") inComment = false;
      continue;
    }
    if (quote) {
      if (ch === "\\") {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "#") {
      inComment = true;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === "(" || ch === "[" || ch === "{") {
      depth += 1;
    } else if (ch === ")" || ch === "]" || ch === "}") {
      depth -= 1;
      if (depth < 0) return null;
    } else if (ch === "," && depth === 0) {
      const piece = stripPythonArgComments(inner.slice(start, i));
      if (piece) args.push(piece);
      start = i + 1;
    }
  }
  if (depth !== 0 || quote !== null) return null;
  const tail = stripPythonArgComments(inner.slice(start));
  if (tail) args.push(tail);
  return args;
}

function stripCallStatement(source: string, callRegex: RegExp): string {
  const lines = source.split("\n");
  const out: string[] = [];
  let i = 0;
  while (i < lines.length) {
    if (callRegex.test(lines[i]!)) {
      const endLine = scanPythonStatementEnd(lines, i);
      i = endLine + 1;
      continue;
    }
    out.push(lines[i]!);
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
      const endIdx = scanPythonStatementEnd(lines, i);
      const next = [...lines.slice(0, i), ...replacement.split("\n"), ...lines.slice(endIdx + 1)];
      return next.join("\n");
    }
  }

  for (let i = 0; i < lines.length; i += 1) {
    if (anchorRegex.test(lines[i]!)) {
      const endIdx = scanPythonStatementEnd(lines, i);
      const insertAt = position === "after" ? endIdx + 1 : i;
      const next = [...lines.slice(0, insertAt), ...replacement.split("\n"), ...lines.slice(insertAt)];
      return next.join("\n");
    }
  }
  return `${source.trimEnd()}\n${replacement}\n`;
}

function extractNumericConstantsFromPython(source: string): Map<string, number> {
  const constants = new Map<string, number>([["pi", Math.PI]]);
  const lines = source.split("\n");
  for (const rawLine of lines) {
    const clean = stripPythonInlineComment(rawLine).trim();
    if (!clean || clean.startsWith("def ") || clean.startsWith("class ") || clean.startsWith("import ") || clean.startsWith("from ")) {
      continue;
    }
    const eqIdx = clean.indexOf("=");
    if (eqIdx <= 0 || clean[eqIdx + 1] === "=" || /[<>!+\-*/]/.test(clean[eqIdx - 1]!)) {
      continue;
    }
    const lhsRaw = clean.slice(0, eqIdx).trim();
    const rhsRaw = clean.slice(eqIdx + 1).trim();
    const lhsNames = lhsRaw.split(",").map((s) => s.trim());
    if (!lhsNames.every((n) => /^[A-Za-z_][A-Za-z0-9_]*$/.test(n))) {
      continue;
    }
    const rhsParts = lhsNames.length > 1 ? splitPythonTopLevelArgs(rhsRaw) : [rhsRaw];
    if (!rhsParts || rhsParts.length !== lhsNames.length) continue;
    for (let k = 0; k < lhsNames.length; k += 1) {
      const evaluated = evalNumericExprWithConstants(rhsParts[k]!, constants);
      if (evaluated !== null && Number.isFinite(evaluated)) {
        constants.set(lhsNames[k]!, evaluated);
      }
    }
  }
  return constants;
}

function evalNumericExprWithConstants(expr: string, constants: ReadonlyMap<string, number>): number | null {
  const substituted = expr
    .replace(/(\d)_(\d)/g, "$1$2")
    .replace(/\b([A-Za-z_][A-Za-z0-9_]*)\b/g, (token) => {
      const val = constants.get(token);
      return val !== undefined ? `(${String(val)})` : token;
    });
  return parseSimpleNumberExpr(substituted);
}

function extractBalancedInnerFromOffset(source: string, openParenIdx: number): string | null {
  if (openParenIdx < 0 || source[openParenIdx] !== "(") return null;
  let depth = 0;
  let quote: string | null = null;
  let inComment = false;
  for (let i = openParenIdx; i < source.length; i += 1) {
    const ch = source[i]!;
    if (inComment) {
      if (ch === "\n") inComment = false;
      continue;
    }
    if (quote) {
      if (ch === "\\") {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "#") {
      inComment = true;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === "(") {
      depth += 1;
    } else if (ch === ")") {
      depth -= 1;
      if (depth === 0) {
        return source.slice(openParenIdx + 1, i);
      }
    }
  }
  return null;
}

function parseTripleFromArgs(
  args: readonly string[],
  constants: ReadonlyMap<string, number>,
): [number, number, number] | null {
  if (args.length < 3) return null;
  const x = evalNumericExprWithConstants(args[0]!, constants);
  const y = evalNumericExprWithConstants(args[1]!, constants);
  const z = evalNumericExprWithConstants(args[2]!, constants);
  if (x !== null && y !== null && z !== null && x > 0 && y > 0 && z > 0) {
    return [x, y, z];
  }
  return null;
}

interface StudyGeometryInfo {
  readonly kind: "box" | "cylinder" | "sphere" | "ellipsoid" | "universe";
  readonly dims: [number, number, number];
}

interface StudyBodyHandleInfo {
  readonly varName: string;
  readonly geomInfo: StudyGeometryInfo | null;
  readonly center: [number, number, number];
}

interface ParsedTupleTripleConst {
  readonly exprs: [string, string, string];
  readonly dims: [number, number, number];
}

function escapeRegExpLiteral(raw: string): string {
  return raw.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function extractTupleConstantsFromPython(
  source: string,
  constants: ReadonlyMap<string, number>,
): Map<string, ParsedTupleTripleConst> {
  const out = new Map<string, ParsedTupleTripleConst>();
  for (const rawLine of source.split("\n")) {
    const clean = stripPythonInlineComment(rawLine).trim();
    const m = clean.match(/^([A-Za-z_]\w*)\s*=\s*\((.*)\)\s*$/);
    if (!m) continue;
    const parts = splitPythonTopLevelArgs(m[2]!);
    if (!parts || parts.length !== 3) continue;
    const parsed = parseTripleFromArgs(parts, constants);
    if (parsed) {
      out.set(m[1]!, { exprs: [parts[0]!, parts[1]!, parts[2]!], dims: parsed });
    }
  }
  return out;
}

function parseCellExprsFromValue(
  rawValue: string,
  tupleConsts?: ReadonlyMap<string, ParsedTupleTripleConst>,
): [string, string, string] | null {
  const trimmed = rawValue.trim().replace(/^\*\s*/, "");
  if (trimmed.startsWith("(")) {
    const tupleInner = extractBalancedInnerFromOffset(trimmed, 0);
    const tupleParts = tupleInner !== null ? splitPythonTopLevelArgs(tupleInner) : null;
    if (tupleParts && tupleParts.length === 3) {
      return [tupleParts[0]!, tupleParts[1]!, tupleParts[2]!];
    }
  }
  if (tupleConsts && /^[A-Za-z_]\w*$/.test(trimmed)) {
    return tupleConsts.get(trimmed)?.exprs ?? null;
  }
  return null;
}

function parseTupleTripleArg(
  rawArg: string,
  constants: ReadonlyMap<string, number>,
): [number, number, number] | null {
  const tupleOpen = rawArg.indexOf("(");
  const tupleInner = tupleOpen >= 0 ? extractBalancedInnerFromOffset(rawArg, tupleOpen) : null;
  const tupleParts = tupleInner ? splitPythonTopLevelArgs(tupleInner) : null;
  if (!tupleParts || tupleParts.length < 3) return null;
  const x = evalNumericExprWithConstants(tupleParts[0]!, constants);
  const y = evalNumericExprWithConstants(tupleParts[1]!, constants);
  const z = evalNumericExprWithConstants(tupleParts[2]!, constants);
  if (x === null || y === null || z === null) return null;
  return [x, y, z];
}

function extractKwargValue(parts: readonly string[], key: string): string | null {
  const re = new RegExp(`^${key}\\s*=\\s*`);
  const found = parts.find((p) => re.test(p));
  return found ? found.replace(re, "").trim() : null;
}

function parseShapeWithCenterFromSnippet(
  snippet: string,
  env: ReadonlyMap<string, number>,
): { readonly geomInfo: StudyGeometryInfo; readonly center: [number, number, number] } | null {
  let center: [number, number, number] = [0.0, 0.0, 0.0];
  const translateRe = /\.translate\s*\(/g;
  let trMatch: RegExpExecArray | null;
  while ((trMatch = translateRe.exec(snippet)) !== null) {
    const trOpen = trMatch.index + trMatch[0].length - 1;
    const trInner = extractBalancedInnerFromOffset(snippet, trOpen);
    if (!trInner) continue;
    const trParts = splitPythonTopLevelArgs(trInner);
    if (!trParts) continue;
    const vec =
      trParts.length === 1 && trParts[0]!.startsWith("(")
        ? parseTupleTripleArg(trParts[0]!, env)
        : trParts.length >= 3
          ? (() => {
              const tx = evalNumericExprWithConstants(trParts[0]!, env);
              const ty = evalNumericExprWithConstants(trParts[1]!, env);
              const tz = evalNumericExprWithConstants(trParts[2]!, env);
              return tx !== null && ty !== null && tz !== null
                ? ([tx, ty, tz] as [number, number, number])
                : null;
            })()
          : null;
    if (vec) {
      center = [center[0] + vec[0], center[1] + vec[1], center[2] + vec[2]];
    }
  }

  const addCenterArg = (parts: readonly string[]) => {
    const centerRaw = extractKwargValue(parts, "center");
    const cVec = centerRaw ? parseTupleTripleArg(centerRaw, env) : null;
    if (cVec) {
      center = [center[0] + cVec[0], center[1] + cVec[1], center[2] + cVec[2]];
    }
  };

  let match: RegExpExecArray | null;
  const boxRe = /\bfm\.Box\s*\(/g;
  while ((match = boxRe.exec(snippet)) !== null) {
    const openIdx = match.index + match[0].length - 1;
    const inner = extractBalancedInnerFromOffset(snippet, openIdx);
    if (!inner) continue;
    const parts = splitPythonTopLevelArgs(inner);
    if (!parts) continue;
    addCenterArg(parts);
    const sizeArg = parts.find((p) => /^size\s*=/.test(p));
    if (sizeArg) {
      const tupleOpen = sizeArg.indexOf("(");
      const tupleInner = tupleOpen >= 0 ? extractBalancedInnerFromOffset(sizeArg, tupleOpen) : null;
      const tupleParts = tupleInner ? splitPythonTopLevelArgs(tupleInner) : null;
      const parsed = tupleParts ? parseTripleFromArgs(tupleParts, env) : null;
      if (parsed) return { geomInfo: { kind: "box", dims: parsed }, center };
    }
    const positional = parts.filter((p) => !/^[A-Za-z_]\w*\s*=/.test(p));
    if (positional.length === 1 && positional[0]!.startsWith("(")) {
      const tupleInner = extractBalancedInnerFromOffset(positional[0]!, 0);
      const tupleParts = tupleInner ? splitPythonTopLevelArgs(tupleInner) : null;
      const parsed = tupleParts ? parseTripleFromArgs(tupleParts, env) : null;
      if (parsed) return { geomInfo: { kind: "box", dims: parsed }, center };
    }
    const parsedPos = parseTripleFromArgs(positional, env);
    if (parsedPos) return { geomInfo: { kind: "box", dims: parsedPos }, center };
  }

  const cylRe = /\bfm\.Cylinder\s*\(/g;
  while ((match = cylRe.exec(snippet)) !== null) {
    const openIdx = match.index + match[0].length - 1;
    const inner = extractBalancedInnerFromOffset(snippet, openIdx);
    if (!inner) continue;
    const parts = splitPythonTopLevelArgs(inner);
    if (!parts) continue;
    addCenterArg(parts);
    const positional = parts.filter((p) => !/^[A-Za-z_]\w*\s*=/.test(p));
    const rExpr = extractKwargValue(parts, "radius") ?? positional[0] ?? null;
    const hExpr = extractKwargValue(parts, "height") ?? positional[1] ?? null;
    const r = rExpr !== null ? evalNumericExprWithConstants(rExpr, env) : null;
    const h = hExpr !== null ? evalNumericExprWithConstants(hExpr, env) : null;
    if (r !== null && h !== null && r > 0 && h > 0) {
      const d = 2.0 * r;
      const axisRaw = extractKwargValue(parts, "axis");
      const axisVec = axisRaw ? parseTupleTripleArg(axisRaw, env) : null;
      if (axisVec) {
        const ax = Math.abs(axisVec[0]);
        const ay = Math.abs(axisVec[1]);
        const az = Math.abs(axisVec[2]);
        if (ax > ay && ax > az) return { geomInfo: { kind: "cylinder", dims: [h, d, d] }, center };
        if (ay > ax && ay > az) return { geomInfo: { kind: "cylinder", dims: [d, h, d] }, center };
      }
      return { geomInfo: { kind: "cylinder", dims: [d, d, h] }, center };
    }
  }

  const sphereRe = /\bfm\.Sphere\s*\(/g;
  while ((match = sphereRe.exec(snippet)) !== null) {
    const openIdx = match.index + match[0].length - 1;
    const inner = extractBalancedInnerFromOffset(snippet, openIdx);
    if (!inner) continue;
    const parts = splitPythonTopLevelArgs(inner);
    if (!parts) continue;
    addCenterArg(parts);
    const positional = parts.filter((p) => !/^[A-Za-z_]\w*\s*=/.test(p));
    const rExpr = extractKwargValue(parts, "radius") ?? positional[0] ?? null;
    const r = rExpr !== null ? evalNumericExprWithConstants(rExpr, env) : null;
    if (r !== null && r > 0) {
      const d = 2.0 * r;
      return { geomInfo: { kind: "sphere", dims: [d, d, d] }, center };
    }
  }

  const ellipsoidRe = /\bfm\.Ellipsoid\s*\(/g;
  while ((match = ellipsoidRe.exec(snippet)) !== null) {
    const openIdx = match.index + match[0].length - 1;
    const inner = extractBalancedInnerFromOffset(snippet, openIdx);
    if (!inner) continue;
    const parts = splitPythonTopLevelArgs(inner);
    if (!parts) continue;
    addCenterArg(parts);
    const positional = parts.filter((p) => !/^[A-Za-z_]\w*\s*=/.test(p));
    const rxExpr = extractKwargValue(parts, "rx") ?? positional[0] ?? null;
    const ryExpr = extractKwargValue(parts, "ry") ?? positional[1] ?? null;
    const rzExpr = extractKwargValue(parts, "rz") ?? positional[2] ?? null;
    const rx = rxExpr !== null ? evalNumericExprWithConstants(rxExpr, env) : null;
    const ry = ryExpr !== null ? evalNumericExprWithConstants(ryExpr, env) : null;
    const rz = rzExpr !== null ? evalNumericExprWithConstants(rzExpr, env) : null;
    if (rx !== null && ry !== null && rz !== null && rx > 0 && ry > 0 && rz > 0) {
      return { geomInfo: { kind: "ellipsoid", dims: [2.0 * rx, 2.0 * ry, 2.0 * rz] }, center };
    }
  }
  return null;
}

function extractStudyGeometryBodies(
  source: string,
  studyVar: string,
  constants?: ReadonlyMap<string, number>,
): StudyBodyHandleInfo[] {
  const env = constants ?? extractNumericConstantsFromPython(source);
  const escStudy = escapeRegExpLiteral(studyVar);
  const assignRe = new RegExp(`^\\s*([A-Za-z_]\\w*)\\s*=\\s*${escStudy}\\.geometry\\s*\\(`);
  const lines = source.split("\n");
  const seen = new Map<string, StudyBodyHandleInfo>();
  let i = 0;
  while (i < lines.length) {
    const clean = stripPythonInlineComment(lines[i]!);
    const m = clean.match(assignRe);
    if (!m) {
      i += 1;
      continue;
    }
    const varName = m[1]!;
    const endLine = scanPythonStatementEnd(lines, i);
    const fullStmt = lines.slice(i, endLine + 1).join("\n");
    const openIdx = m[0].length - 1;
    const inner = extractBalancedInnerFromOffset(fullStmt, openIdx);
    const args = inner !== null ? splitPythonTopLevelArgs(inner) : null;
    const shapeExpr = args && args.length > 0 ? args[0]! : (inner ?? "");
    const parsedShape = parseShapeWithCenterFromSnippet(shapeExpr, env);
    seen.set(varName, {
      varName,
      geomInfo: parsedShape?.geomInfo ?? null,
      center: parsedShape?.center ?? [0.0, 0.0, 0.0],
    });
    i = endLine + 1;
  }
  return [...seen.values()];
}

function extractGeometryInfoFromStudy(
  source: string,
  constants?: ReadonlyMap<string, number>,
  studyVar?: string,
): StudyGeometryInfo | null {
  const env = constants ?? extractNumericConstantsFromPython(source);
  const resolvedStudyVar =
    studyVar ?? source.match(/^\s*([A-Za-z_]\w*)\s*=\s*fm\.study\s*\(/m)?.[1] ?? "study";
  const bodies = extractStudyGeometryBodies(source, resolvedStudyVar, env).filter(
    (b): b is StudyBodyHandleInfo & { readonly geomInfo: StudyGeometryInfo } => b.geomInfo !== null,
  );
  if (bodies.length === 1) {
    return bodies[0]!.geomInfo;
  }
  if (bodies.length >= 2) {
    let minX = Number.POSITIVE_INFINITY;
    let maxX = Number.NEGATIVE_INFINITY;
    let minY = Number.POSITIVE_INFINITY;
    let maxY = Number.NEGATIVE_INFINITY;
    let minZ = Number.POSITIVE_INFINITY;
    let maxZ = Number.NEGATIVE_INFINITY;
    for (const b of bodies) {
      const [dx, dy, dz] = b.geomInfo.dims;
      const [cx, cy, cz] = b.center;
      minX = Math.min(minX, cx - 0.5 * dx);
      maxX = Math.max(maxX, cx + 0.5 * dx);
      minY = Math.min(minY, cy - 0.5 * dy);
      maxY = Math.max(maxY, cy + 0.5 * dy);
      minZ = Math.min(minZ, cz - 0.5 * dz);
      maxZ = Math.max(maxZ, cz + 0.5 * dz);
    }
    const uniCenterExpr = extractUniverseCenterExpr(source, resolvedStudyVar);
    const uniCenter = parseTupleTripleArg(uniCenterExpr, env);
    const spanForAxis = (lo: number, hi: number, refCenter: number | null): number => {
      if (refCenter !== null) {
        return Math.max(hi - lo, 2.0 * Math.max(Math.abs(lo - refCenter), Math.abs(hi - refCenter)));
      }
      return hi - lo;
    };
    return {
      kind: bodies.every((b) => b.geomInfo.kind === "box") ? "box" : "universe",
      dims: [
        spanForAxis(minX, maxX, uniCenter?.[0] ?? null),
        spanForAxis(minY, maxY, uniCenter?.[1] ?? null),
        spanForAxis(minZ, maxZ, uniCenter?.[2] ?? null),
      ],
    };
  }

  const fallbackShape = parseShapeWithCenterFromSnippet(source, env);
  if (fallbackShape) {
    return fallbackShape.geomInfo;
  }

  const uniSpan = findPythonCallSpan(source, /^\s*[A-Za-z_]\w*\.universe\s*\(/);
  if (uniSpan) {
    const parts = splitPythonTopLevelArgs(uniSpan.innerArgs);
    const sizeArg = parts?.find((p) => /^size\s*=/.test(p));
    if (sizeArg) {
      const tupleOpen = sizeArg.indexOf("(");
      const tupleInner = tupleOpen >= 0 ? extractBalancedInnerFromOffset(sizeArg, tupleOpen) : null;
      const tupleParts = tupleInner ? splitPythonTopLevelArgs(tupleInner) : null;
      const parsed = tupleParts ? parseTripleFromArgs(tupleParts, env) : null;
      if (parsed) return { kind: "universe", dims: parsed };
    }
  }
  return null;
}

function extractCellArgExprsFromStudy(
  source: string,
  studyVar: string,
  tupleConsts?: ReadonlyMap<string, ParsedTupleTripleConst>,
): [string, string, string] | null {
  const escStudy = escapeRegExpLiteral(studyVar);
  const cellSpan = findPythonCallSpan(source, new RegExp(`^\\s*${escStudy}\\.cell\\s*\\(`));
  if (cellSpan) {
    const parts = splitPythonTopLevelArgs(cellSpan.innerArgs);
    if (parts && parts.length === 3) {
      return [parts[0]!, parts[1]!, parts[2]!];
    }
    if (parts && parts.length === 1) {
      const resolved = parseCellExprsFromValue(parts[0]!, tupleConsts);
      if (resolved) return resolved;
    }
  }
  const fdmSpan = findPythonCallSpan(source, new RegExp(`^\\s*${escStudy}\\.fdm\\s*\\(`));
  if (fdmSpan) {
    const parts = splitPythonTopLevelArgs(fdmSpan.innerArgs);
    const defaultCellArg = parts?.find((p) => /^(?:default_cell|cell)\s*=/.test(p));
    if (defaultCellArg) {
      const rhs = defaultCellArg.replace(/^(?:default_cell|cell)\s*=\s*/, "");
      const resolved = parseCellExprsFromValue(rhs, tupleConsts);
      if (resolved) return resolved;
    }
  }
  // Fallback: inspect per-layer <bodyVar>.mesh(cell_size=...) if neither study.cell nor study.fdm(default_cell=...) is present
  const bodyMeshSpan = findPythonCallSpan(source, /^\s*[A-Za-z_]\w*\.mesh\s*\(/);
  if (bodyMeshSpan) {
    const parts = splitPythonTopLevelArgs(bodyMeshSpan.innerArgs);
    const cellSizeArg = parts?.find((p) => /^cell_size\s*=/.test(p));
    if (cellSizeArg) {
      const rhs = cellSizeArg.replace(/^cell_size\s*=\s*/, "");
      const resolved = parseCellExprsFromValue(rhs, tupleConsts);
      if (resolved) return resolved;
    }
  }
  return null;
}

function extractCellDimensionsFromStudy(
  source: string,
  studyVar: string,
  constants: ReadonlyMap<string, number>,
  tupleConsts?: ReadonlyMap<string, ParsedTupleTripleConst>,
): [number, number, number] | null {
  const resolvedTuples = tupleConsts ?? extractTupleConstantsFromPython(source, constants);
  const exprs = extractCellArgExprsFromStudy(source, studyVar, resolvedTuples);
  if (!exprs) return null;
  return parseTripleFromArgs(exprs, constants);
}

function extractBodyFdmCellDimensionsMap(
  source: string,
  bodyVars: readonly string[],
  constants: ReadonlyMap<string, number>,
  tupleConsts: ReadonlyMap<string, ParsedTupleTripleConst>,
): Map<string, [number, number, number]> {
  const out = new Map<string, [number, number, number]>();
  for (const bv of bodyVars) {
    const escBv = escapeRegExpLiteral(bv);
    const span = findPythonCallSpan(source, new RegExp(`^\\s*${escBv}\\.mesh\\s*\\(`));
    if (!span) continue;
    const parts = splitPythonTopLevelArgs(span.innerArgs);
    const cellArg = parts?.find((p) => /^cell_size\s*=/.test(p));
    if (!cellArg) continue;
    const exprs = parseCellExprsFromValue(cellArg.replace(/^cell_size\s*=\s*/, ""), tupleConsts);
    const dims = exprs ? parseTripleFromArgs(exprs, constants) : null;
    if (dims) {
      out.set(bv, dims);
    }
  }
  return out;
}

function extractFdmCommonCellDimensions(
  source: string,
  studyVar: string,
  constants: ReadonlyMap<string, number>,
  tupleConsts: ReadonlyMap<string, ParsedTupleTripleConst>,
): [number, number, number] | null {
  const escStudy = escapeRegExpLiteral(studyVar);
  const uniMeshSpan = findPythonCallSpan(
    source,
    new RegExp(`^\\s*${escStudy}\\.universe\\.mesh\\s*\\(`),
  );
  if (uniMeshSpan) {
    const parts = splitPythonTopLevelArgs(uniMeshSpan.innerArgs);
    const cellArg = parts?.find((p) => /^cell_size\s*=/.test(p));
    if (cellArg) {
      const exprs = parseCellExprsFromValue(cellArg.replace(/^cell_size\s*=\s*/, ""), tupleConsts);
      const dims = exprs ? parseTripleFromArgs(exprs, constants) : null;
      if (dims) return dims;
    }
  }
  const fdmSpan = findPythonCallSpan(source, new RegExp(`^\\s*${escStudy}\\.fdm\\s*\\(`));
  if (fdmSpan) {
    const parts = splitPythonTopLevelArgs(fdmSpan.innerArgs);
    const demagArg = parts?.find((p) => /^demag\s*=/.test(p));
    if (demagArg) {
      const callMatch = demagArg.match(/^demag\s*=\s*(?:fm\.)?FDMDemag\s*\(/);
      if (callMatch) {
        const inner = extractBalancedInnerFromOffset(demagArg, callMatch[0].length - 1);
        const demagParts = inner !== null ? splitPythonTopLevelArgs(inner) : null;
        const commonArg = demagParts?.find((p) => /^common_cell_size\s*=/.test(p));
        if (commonArg) {
          const exprs = parseCellExprsFromValue(
            commonArg.replace(/^common_cell_size\s*=\s*/, ""),
            tupleConsts,
          );
          const dims = exprs ? parseTripleFromArgs(exprs, constants) : null;
          if (dims) return dims;
        }
      }
    }
  }
  return null;
}

function extractUniverseCenterExpr(source: string, studyVar: string): string {
  const uniSpan = findPythonCallSpan(source, new RegExp(`^\\s*${studyVar}\\.universe\\s*\\(`));
  if (!uniSpan) return "(0.0, 0.0, 0.0)";
  const parts = splitPythonTopLevelArgs(uniSpan.innerArgs);
  const centerArg = parts?.find((p) => /^center\s*=/.test(p));
  if (!centerArg) return "(0.0, 0.0, 0.0)";
  const val = centerArg.replace(/^center\s*=\s*/, "").trim();
  return val || "(0.0, 0.0, 0.0)";
}

function isDemagExplicitlyDisabled(source: string, studyVar: string): boolean {
  if (new RegExp(`^\\s*${studyVar}\\.disable_demag\\s*\\(`, "m").test(source)) {
    return true;
  }
  const demagSpan = findPythonCallSpan(source, new RegExp(`^\\s*${studyVar}\\.demag\\s*\\(`));
  if (!demagSpan) return false;
  const parts = splitPythonTopLevelArgs(demagSpan.innerArgs) ?? [];
  return parts.some(
    (arg) => /^enabled\s*=\s*False\b/.test(arg) || arg === "False",
  );
}

function hasPeriodicPbc(source: string, studyVar: string): boolean {
  const pattern = `^\\s*${studyVar}\\.pbc\\s*\\(`;
  const matches = source.match(new RegExp(pattern, "gm"));
  if (!matches) return false;
  // Expressions and repeated assignments cannot establish that all axes are open.
  if (matches.length !== 1) return true;
  const span = findPythonCallSpan(source, new RegExp(pattern));
  const parts = span && splitPythonTopLevelArgs(span.innerArgs);
  return !parts || parts.some((arg) => !/^(?:[xyz]\s*=\s*)?(?:False|0)$/.test(arg)
    && !/^demag\s*=\s*(?:"open"|'open')$/.test(arg)
    && !/^images\s*=\s*None$/.test(arg));
}

function hasUnsupportedAutomaticMeshInput(source: string): boolean {
  return /\b(?:ImportedGeometry|SampledMagnetization)\s*\(/.test(source);
}

function formatAutoAirboxCall(studyVar: string, airbox: FemAirboxConfig): string {
  const args: string[] = ["True"];
  if (airbox.force === true) {
    args.push("force=True");
  }
  if (
    airbox.field_atol !== null &&
    airbox.field_atol !== undefined &&
    Number.isFinite(airbox.field_atol) &&
    airbox.field_atol > 0
  ) {
    args.push(`field_atol=${formatScaledNumber(airbox.field_atol)}`);
  }
  if (
    airbox.field_rtol !== null &&
    airbox.field_rtol !== undefined &&
    Number.isFinite(airbox.field_rtol) &&
    airbox.field_rtol >= 0
  ) {
    args.push(`field_rtol=${formatPythonFloat(airbox.field_rtol)}`);
  }
  if (
    airbox.max_dofs !== null &&
    airbox.max_dofs !== undefined &&
    Number.isSafeInteger(airbox.max_dofs) &&
    airbox.max_dofs > 0
  ) {
    args.push(`max_dofs=${formatPythonInt(airbox.max_dofs)}`);
  }
  return `${studyVar}.airbox.auto(${args.join(", ")})`;
}

function resolveFemMeshOptimize(airbox: FemAirboxConfig | null): {
  readonly method: "Netgen" | "Gmsh" | null;
  readonly iterations: number | null;
} {
  const raw = airbox?.optimize;
  if (raw === "None") {
    return { method: null, iterations: null };
  }
  const method: "Netgen" | "Gmsh" = raw === "Gmsh" ? "Gmsh" : "Netgen";
  const rawIters = airbox?.optimize_iterations;
  const iterations =
    typeof rawIters === "number" && Number.isSafeInteger(rawIters) && rawIters > 1
      ? rawIters
      : null;
  return { method, iterations };
}

function formatBodyMeshOptimizeCall(
  bodyVar: string,
  method: "Netgen" | "Gmsh",
  iterations: number | null,
): string {
  const args = [pyStringLiteral(method)];
  if (iterations !== null) {
    args.push(`iterations=${formatPythonInt(iterations)}`);
  }
  return `${bodyVar}.mesh.optimize(${args.join(", ")})`;
}

function updateStudySolverCall(
  source: string,
  studyVar: string,
  integrator: string | null | undefined,
  sweepDtS: number | null,
  dtConstUpdated = false,
): string {
  const span = findPythonCallSpan(source, new RegExp(`^\\s*${studyVar}\\.solver\\s*\\(`));
  if (!span) {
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

  const parsedArgs = splitPythonTopLevelArgs(span.innerArgs);
  if (!parsedArgs) return source;
  const args = [...parsedArgs];

  if (integrator) {
    const intIdx = args.findIndex((a) => /^integrator\s*=/.test(a));
    const replacement = `integrator=${pyStringLiteral(integrator)}`;
    if (intIdx >= 0) {
      args[intIdx] = replacement;
    } else {
      args.push(replacement);
    }
  }

  if (sweepDtS !== null) {
    const dtLiteral = formatScaledNumber(sweepDtS);
    const fixDtIdx = args.findIndex((a) => /^(?:fix_dt|dt)\s*=/.test(a));
    if (fixDtIdx >= 0) {
      const existingVal = args[fixDtIdx]!.replace(/^(?:fix_dt|dt)\s*=\s*/, "").trim();
      if (!(dtConstUpdated && existingVal === "DT")) {
        args[fixDtIdx] = `fix_dt=${dtLiteral}`;
      }
    } else {
      args.push(`fix_dt=${dtLiteral}`);
    }
  }

  const isMultiline = span.endLine > span.startLine;
  const formattedCall = isMultiline
    ? [
        `${span.indent}${studyVar}.solver(`,
        ...args.map((a) => `${span.indent}    ${a},`),
        `${span.indent})`,
      ].join("\n")
    : `${span.indent}${studyVar}.solver(${args.join(", ")})`;

  const lines = source.split("\n");
  return [
    ...lines.slice(0, span.startLine),
    ...formattedCall.split("\n"),
    ...lines.slice(span.endLine + 1),
  ].join("\n");
}

function safePositiveNumber(val: unknown, fallback: number): number {
  const num = typeof val === "number" ? val : Number(val);
  return Number.isFinite(num) && num > 0 ? num : fallback;
}

export function hasOnlyStaticProbes(source: string): boolean {
  return /^\s*[A-Za-z_]\w*\s*\.\s*(?:stages\s*\.\s*add_)?static_probe\s*\(/m.test(source) &&
    !/^\s*[A-Za-z_]\w*\s*\.\s*(?:stages\s*\.\s*add_)?(?:run|relax|minimize)\s*\(/m.test(source);
}

const LLG_ONLY_RELAX_KWARG_RE =
  /^(?:solver|dt|max_error|dt_initial|max_err|dt_min|dt_max|adaptive_timestep|field_refresh|relax_alpha|max_relaxation_time_s|max_pseudotime_s|max_physical_time_s)\s*=/;

function rewriteRelaxationCalls(
  source: string,
  studyVar: string,
  relaxation: string | null | undefined,
  sweepDtS: number | null,
): string {
  const alg = (relaxation ?? "").trim();
  if (!alg || !SUPPORTED_RELAXATION_ALGORITHMS.has(alg)) {
    return source;
  }
  const escStudy = studyVar.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const callLineRe = new RegExp(
    `^(\\s*(?:[A-Za-z_]\\w*\\s*=\\s*)?)((?:${escStudy}\\.(?:stages\\.add_relax|relax)|fm\\.(?:relax_stage|relax)|relax_stage))\\s*\\(`,
  );

  const lines = source.split("\n");
  const out: string[] = [];
  let i = 0;
  while (i < lines.length) {
    const cleanFirst = stripPythonInlineComment(lines[i]!);
    const m = cleanFirst.match(callLineRe);
    if (!m) {
      out.push(lines[i]!);
      i += 1;
      continue;
    }

    const endLine = scanPythonStatementEnd(lines, i);
    const fullText = lines.slice(i, endLine + 1).join("\n");
    const openIdx = m[0].length - 1;
    const inner = extractBalancedInnerFromOffset(fullText, openIdx);
    const parsedArgs = inner !== null ? splitPythonTopLevelArgs(inner) : null;
    if (inner === null || parsedArgs === null) {
      out.push(...lines.slice(i, endLine + 1));
      i = endLine + 1;
      continue;
    }

    const closeIdx = openIdx + 1 + inner.length;
    const prefix = fullText.slice(0, openIdx);
    const suffix = fullText.slice(closeIdx + 1);
    const indent = lines[i]!.match(/^(\s*)/)?.[1] ?? "";
    const callee = m[2]!;

    let args = [...parsedArgs];
    if (alg !== "llg_overdamped") {
      args = args.filter(
        (a) => !LLG_ONLY_RELAX_KWARG_RE.test(a) && !/^\*\*relax(?:_llg)?_kwargs$/.test(a),
      );
    }

    const algLiteral = `algorithm=${pyStringLiteral(alg)}`;
    const algIdx = args.findIndex((a) => /^algorithm\s*=/.test(a));
    if (algIdx >= 0) {
      args[algIdx] = algLiteral;
    } else {
      const stageIdIdx = args.findIndex((a) => /^stage_id\s*=/.test(a));
      if (stageIdIdx >= 0) {
        args.splice(stageIdIdx + 1, 0, algLiteral);
      } else {
        args.unshift(algLiteral);
      }
    }

    if (alg === "llg_overdamped" && /(?:add_relax|relax_stage)$/.test(callee)) {
      const hasTimestepPolicy = args.some(
        (a) => /^(?:dt|dt_min|dt_max|adaptive_timestep)\s*=/.test(a) || /^\*\*/.test(a),
      );
      if (!hasTimestepPolicy) {
        if (sweepDtS !== null && sweepDtS > 0) {
          args.push(`dt=${formatScaledNumber(sweepDtS)}`);
        } else {
          if (!args.some((a) => /^solver\s*=/.test(a))) {
            args.push('solver="rk23"');
          }
          args.push("dt_min=1.0e-15", "dt_max=1.0e-11", "max_err=1.0e-5");
        }
      }
    }

    const isMultiline = endLine > i;
    const formatted = isMultiline
      ? [
          `${prefix}(`,
          ...args.map((a) => `${indent}    ${a},`),
          `${indent})${suffix}`,
        ]
      : [`${prefix}(${args.join(", ")})${suffix}`];
    out.push(...formatted);
    i = endLine + 1;
  }
  return out.join("\n");
}

function updateFdmDemagStrategyArg(
  demagArg: string,
  targetStrategy: string,
  scaledCommonCellTuple: [string, string, string] | null = null,
): string {
  const callMatch = demagArg.match(/^demag\s*=\s*((?:fm\.)?FDMDemag)\s*\(/);
  if (!callMatch) {
    return `demag=fm.FDMDemag(strategy=${pyStringLiteral(targetStrategy)})`;
  }
  const openIdx = callMatch[0].length - 1;
  const inner = extractBalancedInnerFromOffset(demagArg, openIdx);
  const parts = inner !== null ? splitPythonTopLevelArgs(inner) : null;
  if (parts === null) {
    return `demag=fm.FDMDemag(strategy=${pyStringLiteral(targetStrategy)})`;
  }
  const nextParts = [...parts];
  const stratLiteral = `strategy=${pyStringLiteral(targetStrategy)}`;
  const idx = nextParts.findIndex((p) => /^strategy\s*=/.test(p));
  if (idx >= 0) {
    nextParts[idx] = stratLiteral;
  } else {
    nextParts.unshift(stratLiteral);
  }
  if (scaledCommonCellTuple !== null) {
    const commonIdx = nextParts.findIndex((p) => /^common_cell_size\s*=/.test(p));
    if (commonIdx >= 0) {
      nextParts[commonIdx] = `common_cell_size=(${scaledCommonCellTuple.join(", ")})`;
    }
  }
  return `demag=${callMatch[1]!}(${nextParts.join(", ")})`;
}

function scaleFdmCellTripleForSweep(
  baseCell: [number, number, number],
  refGeomDims: [number, number, number] | null,
  spatialRefinementFactor: number | null,
  fallbackSpacingM: number | null = null,
): [string, string, string] | null {
  if (spatialRefinementFactor !== null && spatialRefinementFactor > 0) {
    return [0, 1, 2].map((axis) => {
      const c0 = baseCell[axis]!;
      const g0 = refGeomDims?.[axis];
      const isSingleCellAxis = g0 !== undefined && c0 >= g0 * (1.0 - 1.0e-6);
      return formatScaledNumber(isSingleCellAxis ? c0 : c0 / spatialRefinementFactor);
    }) as [string, string, string];
  }
  if (fallbackSpacingM !== null && fallbackSpacingM > 0) {
    const s = formatScaledNumber(fallbackSpacingM);
    return [s, s, s];
  }
  return null;
}

function isFdmCellSizeOnlyMeshArgs(args: readonly string[]): boolean {
  const hasCellSize = args.some((a) => /^cell_size\s*=/.test(a));
  if (!hasCellSize) return false;
  const hasFemArg = args.some((a) =>
    /^(?:minimum_element_size|maximum_element_size|hmin|hmax|growth_rate|maximum_element_growth_rate|order|algorithm_2d|algorithm_3d|optimize|optimize_iterations|calibrate_for|size_preset|narrow_regions|source)\s*=/.test(
      a,
    ),
  );
  return !hasFemArg;
}

function rewriteOrStripFdmMeshCallsForOwner(
  source: string,
  ownerExpr: string,
  keepFdmCellSize: boolean,
  scaledCellTuple: [string, string, string] | null,
): string {
  const escOwner = escapeRegExpLiteral(ownerExpr);
  const callRe = new RegExp(`^(\\s*)${escOwner}\\.mesh\\s*\\(`);
  const lines = source.split("\n");
  const out: string[] = [];
  let i = 0;
  while (i < lines.length) {
    const cleanFirst = stripPythonInlineComment(lines[i]!);
    const m = cleanFirst.match(callRe);
    if (!m) {
      out.push(lines[i]!);
      i += 1;
      continue;
    }
    const endLine = scanPythonStatementEnd(lines, i);
    if (!keepFdmCellSize) {
      i = endLine + 1;
      continue;
    }
    const fullStmt = lines.slice(i, endLine + 1).join("\n");
    const openIdx = m[0].length - 1;
    const inner = extractBalancedInnerFromOffset(fullStmt, openIdx);
    const args = inner !== null ? splitPythonTopLevelArgs(inner) : null;
    if (!args || !isFdmCellSizeOnlyMeshArgs(args)) {
      i = endLine + 1;
      continue;
    }
    if (scaledCellTuple !== null) {
      const indent = m[1] ?? "";
      const nextArgs = args.map((a) =>
        /^cell_size\s*=/.test(a) ? `cell_size=(${scaledCellTuple.join(", ")})` : a,
      );
      out.push(`${indent}${ownerExpr}.mesh(${nextArgs.join(", ")})`);
    } else {
      out.push(...lines.slice(i, endLine + 1));
    }
    i = endLine + 1;
  }
  return out.join("\n");
}

function insertOrReplaceBodyMeshCall(
  source: string,
  callRegex: RegExp,
  replacement: string,
  studyVar: string,
  bodyVar: string,
): string {
  const escBv = escapeRegExpLiteral(bodyVar);
  const escStudy = escapeRegExpLiteral(studyVar);
  const mAnchor = new RegExp(`^\\s*${escBv}\\.m\\s*=`);
  const lines = source.split("\n");
  if (lines.some((line) => callRegex.test(line) || mAnchor.test(line))) {
    return replaceOrInsertCall(source, callRegex, replacement, mAnchor, "after");
  }
  const fallbackAnchor = new RegExp(
    `^\\s*${escBv}(?:\\.[A-Za-z_]\\w*\\s*=|\\s*=\\s*${escStudy}\\.geometry\\s*\\()`,
  );
  let lastMatchLine = -1;
  for (let i = 0; i < lines.length; i += 1) {
    if (fallbackAnchor.test(stripPythonInlineComment(lines[i]!))) {
      lastMatchLine = i;
    }
  }
  if (lastMatchLine >= 0) {
    const insertAt = scanPythonStatementEnd(lines, lastMatchLine) + 1;
    return [
      ...lines.slice(0, insertAt),
      ...replacement.split("\n"),
      ...lines.slice(insertAt),
    ].join("\n");
  }
  return replaceOrInsertCall(source, callRegex, replacement, mAnchor, "after");
}

function applyFdmDiscretizationLayout(
  source: string,
  studyVar: string,
  isMultilayer: boolean,
  tupleConsts?: ReadonlyMap<string, ParsedTupleTripleConst>,
  scaledCommonCellTuple: [string, string, string] | null = null,
): string {
  let code = source;
  const escStudy = escapeRegExpLiteral(studyVar);
  const cellRe = new RegExp(`^\\s*${escStudy}\\.cell\\s*\\(`);
  const fdmRe = new RegExp(`^\\s*${escStudy}\\.fdm\\s*\\(`);
  const cellExprs = extractCellArgExprsFromStudy(code, studyVar, tupleConsts) ?? [
    "4.0e-9",
    "4.0e-9",
    "4.0e-9",
  ];
  const fdmSpan = findPythonCallSpan(code, fdmRe);

  if (isMultilayer) {
    if (fdmSpan) {
      const parsed = splitPythonTopLevelArgs(fdmSpan.innerArgs) ?? [];
      const nextArgs = [...parsed];
      if (!nextArgs.some((a) => /^(?:default_cell|cell)\s*=/.test(a))) {
        nextArgs.unshift(`default_cell=(${cellExprs.join(", ")})`);
      }
      const demagIdx = nextArgs.findIndex((a) => /^demag\s*=/.test(a));
      if (demagIdx >= 0) {
        nextArgs[demagIdx] = updateFdmDemagStrategyArg(
          nextArgs[demagIdx]!,
          "multilayer_convolution",
          scaledCommonCellTuple,
        );
      } else {
        nextArgs.push('demag=fm.FDMDemag(strategy="multilayer_convolution")');
      }
      const replacement = `${fdmSpan.indent}${studyVar}.fdm(${nextArgs.join(", ")})`;
      const lines = code.split("\n");
      code = [
        ...lines.slice(0, fdmSpan.startLine),
        replacement,
        ...lines.slice(fdmSpan.endLine + 1),
      ].join("\n");
      code = stripCallStatement(code, cellRe);
    } else {
      const fdmCall = `${studyVar}.fdm(default_cell=(${cellExprs.join(", ")}), demag=fm.FDMDemag(strategy="multilayer_convolution"))`;
      if (findPythonCallSpan(code, cellRe)) {
        code = replaceOrInsertCall(
          code,
          cellRe,
          fdmCall,
          new RegExp(`^\\s*${escStudy}\\.(?:universe|mode)\\s*\\(`),
          "after",
        );
      } else {
        code = replaceOrInsertCall(
          code,
          fdmRe,
          fdmCall,
          new RegExp(`^\\s*${escStudy}\\.(?:universe|mode)\\s*\\(`),
          "after",
        );
      }
    }
    return code;
  }

  // Standard single-grid FDM
  if (fdmSpan) {
    code = stripCallStatement(code, fdmRe);
  }

  if (!new RegExp(`^\\s*${escStudy}\\.cell\\s*\\(`, "m").test(code)) {
    code = replaceOrInsertCall(
      code,
      cellRe,
      `${studyVar}.cell(${cellExprs.join(", ")})`,
      new RegExp(`^\\s*${escStudy}\\.(?:universe|mode)\\s*\\(`),
      "after",
    );
  }
  return code;
}

function updateFdmCellTupleInStudy(
  source: string,
  studyVar: string,
  newTuple: [string, string, string],
): string {
  const escStudy = escapeRegExpLiteral(studyVar);
  let code = source;
  const cellSpan = findPythonCallSpan(code, new RegExp(`^\\s*${escStudy}\\.cell\\s*\\(`));
  if (cellSpan) {
    const lines = code.split("\n");
    code = [
      ...lines.slice(0, cellSpan.startLine),
      `${cellSpan.indent}${studyVar}.cell(${newTuple.join(", ")})`,
      ...lines.slice(cellSpan.endLine + 1),
    ].join("\n");
  }
  const fdmSpan = findPythonCallSpan(code, new RegExp(`^\\s*${escStudy}\\.fdm\\s*\\(`));
  if (fdmSpan) {
    const parsed = splitPythonTopLevelArgs(fdmSpan.innerArgs);
    if (parsed) {
      const nextArgs = [...parsed];
      const cellArg = `default_cell=(${newTuple.join(", ")})`;
      const idx = nextArgs.findIndex((a) => /^(?:default_cell|cell)\s*=/.test(a));
      if (idx >= 0) {
        nextArgs[idx] = cellArg;
      } else {
        nextArgs.unshift(cellArg);
      }
      const lines = code.split("\n");
      code = [
        ...lines.slice(0, fdmSpan.startLine),
        `${fdmSpan.indent}${studyVar}.fdm(${nextArgs.join(", ")})`,
        ...lines.slice(fdmSpan.endLine + 1),
      ].join("\n");
    }
  }
  return code;
}

function formatThinFilmMeshBlockPreservingAuthoredLayers(
  source: string,
  bodyVar: string,
  bodyHminM: number,
  bodyHmaxM: number,
  interfaceH: number,
): string {
  const escBv = escapeRegExpLiteral(bodyVar);
  const existingSpan = findPythonCallSpan(
    source,
    new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`),
  );
  const existingArgs = existingSpan ? splitPythonTopLevelArgs(existingSpan.innerArgs) ?? [] : [];
  const preservedExtras = existingArgs.filter(
    (a) =>
      !/^(?:minimum_element_size|maximum_element_size|interface_maximum_element_size|hmin|hmax|interface_hmax)\s*=/.test(
        a,
      ),
  );
  const hasLayers = preservedExtras.some((a) => /^layers\s*=/.test(a));
  const hasOrder = preservedExtras.some((a) => /^order\s*=/.test(a));
  const hasTopology = preservedExtras.some((a) => /^topology\s*=/.test(a));

  const lines: string[] = [
    `${bodyVar}.mesh.thin_film(`,
    `    minimum_element_size=${formatScaledNumber(bodyHminM)},`,
    `    maximum_element_size=${formatScaledNumber(bodyHmaxM)},`,
    `    interface_maximum_element_size=${formatScaledNumber(interfaceH)},`,
  ];
  if (!hasLayers) lines.push("    layers=1,");
  if (!hasOrder) lines.push("    order=1,");
  if (!hasTopology) lines.push('    topology="tetrahedral",');
  for (const extra of preservedExtras) {
    lines.push(`    ${extra},`);
  }
  lines.push(")");
  return lines.join("\n");
}

function transformCanonicalStudyScript(baseStudyPy: string, spec: SolverExecutionSpec): string {
  const studyMatch = baseStudyPy.match(/^\s*([A-Za-z_]\w*)\s*=\s*fm\.study\s*\(/m);
  const studyVar = studyMatch?.[1] ?? "study";
  const escStudy = escapeRegExpLiteral(studyVar);
  const staticOnly = hasOnlyStaticProbes(baseStudyPy);

  const disc = spec.discretization ?? "fdm";
  const isFem = disc === "fem";
  const isFdmMultilayer = disc === "fdm_multilayer";
  const demagStrategy = isFem ? (spec.fem_demag ?? "poisson_robin") : null;
  const requestedAirbox =
    isFem && demagStrategy !== "fredkin_koehler"
      ? spec.fem_airbox ?? ({
          ...DEFAULT_AIRBOX,
          boundary: demagStrategy === "poisson_dirichlet" ? "poisson_dirichlet" : DEFAULT_AIRBOX.boundary,
          mode: spec.fem_airbox === null ? "manual" : "auto",
        } satisfies FemAirboxConfig)
      : null;

  let code = baseStudyPy.replace(/\r\n/g, "\n").replace(/\r/g, "\n").trimEnd();

  // Strip any previous auto-generated variant banner comments to stay idempotent.
  code = code.replace(/^(?:# FullMagValid variant:.*\n|# Target:.*\n)+/m, "");

  // Capture baseline geometry and cell dimensions BEFORE sweep constant updates so s_k = h_0 / h_k is exact.
  const preConstants = extractNumericConstantsFromPython(code);
  const preTupleConsts = extractTupleConstantsFromPython(code, preConstants);
  const preBodyHandles = extractStudyGeometryBodies(code, studyVar, preConstants);
  const preBodyVars =
    preBodyHandles.length > 0 ? preBodyHandles.map((b) => b.varName) : ["film"];
  const preBodyGeomMap = new Map<string, [number, number, number]>(
    preBodyHandles
      .filter((b): b is StudyBodyHandleInfo & { readonly geomInfo: StudyGeometryInfo } => b.geomInfo !== null)
      .map((b) => [b.varName, b.geomInfo.dims]),
  );
  const preBodyCellMap = extractBodyFdmCellDimensionsMap(
    code,
    preBodyVars,
    preConstants,
    preTupleConsts,
  );
  const preCommonCellDims = extractFdmCommonCellDimensions(
    code,
    studyVar,
    preConstants,
    preTupleConsts,
  );
  const preGeomInfo = extractGeometryInfoFromStudy(code, preConstants, studyVar);
  const preGeomDims = preGeomInfo?.dims ?? null;
  const preCellDims = extractCellDimensionsFromStudy(code, studyVar, preConstants, preTupleConsts);
  const preCellExprs = extractCellArgExprsFromStudy(code, studyVar, preTupleConsts);

  const rawReqAirbox = requestedAirbox as CoupledAirboxConfigInput | null;
  const reqAirboxHAir0M = rawReqAirbox
    ? safePositiveNumber(
        rawReqAirbox.h_max_nm ?? rawReqAirbox.hmax_nm ?? DEFAULT_AIRBOX.hmax_nm,
        DEFAULT_AIRBOX.hmax_nm,
      ) * 1.0e-9
    : null;
  const reqAirboxHBody0M = rawReqAirbox
    ? safePositiveNumber(
        rawReqAirbox.h_min_nm ??
          rawReqAirbox.hmin_nm ??
          Math.min(
            DEFAULT_AIRBOX.hmin_nm ?? 2.0,
            safePositiveNumber(
              rawReqAirbox.h_max_nm ?? rawReqAirbox.hmax_nm ?? DEFAULT_AIRBOX.hmax_nm,
              DEFAULT_AIRBOX.hmax_nm,
            ),
          ),
        DEFAULT_AIRBOX.hmin_nm ?? 2.0,
      ) * 1.0e-9
    : null;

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

  // 2. Sweep parameter updates (dt, nx/ny/nz, isotropic spatial h / cell_size / s_k, or top-level constant)
  const sweepName = (spec.sweep_param_name ?? "").trim();
  const sweepSi = resolveSweepNumericSi(spec);
  let sweepDtS: number | null = null;
  let dtConstUpdated = false;
  let sweepSpatialAxis: 0 | 1 | 2 | null = null;
  let sweepSpatialCount: number | null = null;
  let sweepDirectMeshH: number | null = null;
  let spatialRefinementFactor: number | null = null;

  if (sweepName && sweepSi !== null) {
    if (TIME_STEP_PARAMETER.test(sweepName)) {
      sweepDtS = sweepSi;
      if (/^\s*DT\s*=\s*[^\n]+$/m.test(code)) {
        code = code.replace(/^(\s*DT\s*=\s*)[^\n]+$/m, `$1${formatScaledNumber(sweepSi)}`);
        dtConstUpdated = true;
      }
    } else if (/^(?:nx|ny|nz)$/i.test(sweepName)) {
      const dimInt = Math.max(1, Math.round(sweepSi));
      const axis = (sweepName.toLowerCase() === "nx" ? 0 : sweepName.toLowerCase() === "ny" ? 1 : 2) as 0 | 1 | 2;
      sweepSpatialAxis = axis;
      sweepSpatialCount = dimInt;
      const upperName = sweepName.toUpperCase();
      const preAxisConst =
        preConstants.get(upperName) ?? preConstants.get(sweepName) ?? preConstants.get(sweepName.toLowerCase());
      const hk = preGeomDims ? preGeomDims[axis]! / dimInt : null;
      const h0 =
        preCellDims?.[axis] ??
        (preAxisConst !== undefined && preAxisConst > 0 && preGeomDims
          ? preGeomDims[axis]! / preAxisConst
          : reqAirboxHBody0M);
      if (hk !== null && hk > 0 && h0 !== null && h0 > 0) {
        spatialRefinementFactor = h0 / hk;
      }

      const constRe = new RegExp(`^(\\s*(?:${upperName}|${sweepName})\\s*=\\s*)[^\\n]+$`, "m");
      const hadAxisConst = constRe.test(code);
      if (hadAxisConst) {
        code = code.replace(constRe, `$1${dimInt}`);
      }
      if (!isFem && preGeomDims && preCellExprs) {
        const nextTuple: [string, string, string] = [...preCellExprs];
        const axisTokenRe = new RegExp(`\\b(?:${upperName}|${sweepName}|D[XYZ])\\b`, "i");
        if (!hadAxisConst || !axisTokenRe.test(nextTuple[axis]!)) {
          nextTuple[axis] = formatScaledNumber(preGeomDims[axis]! / dimInt);
        }
        // Scale active multi-cell 3D axes isotropically while preserving 1-cell rod / thin-film thickness axes.
        if (spatialRefinementFactor !== null && spatialRefinementFactor > 0 && preCellDims) {
          for (const otherAxis of [0, 1, 2] as const) {
            if (otherAxis === axis) continue;
            const isMultiCell3dAxis =
              preCellDims[otherAxis]! < preGeomDims[otherAxis]! * (1.0 - 1.0e-6);
            if (isMultiCell3dAxis && !axisTokenRe.test(nextTuple[otherAxis]!)) {
              nextTuple[otherAxis] = formatScaledNumber(
                preCellDims[otherAxis]! / spatialRefinementFactor,
              );
            }
          }
        }
        code = updateFdmCellTupleInStudy(code, studyVar, nextTuple);
      }
    } else if (
      /^(?:n|n_?(?:cells|grid|pts|points)|cells|mesh_?n|grid_?size|resolution)$/i.test(sweepName)
    ) {
      const dimInt = Math.max(1, Math.round(sweepSi));
      sweepSpatialAxis = 0;
      sweepSpatialCount = dimInt;
      const upperName = sweepName.toUpperCase();
      const constRe = new RegExp(`^(\\s*(?:${upperName}|${sweepName})\\s*=\\s*)[^\\n]+$`, "m");
      if (constRe.test(code)) {
        code = code.replace(constRe, `$1${dimInt}`);
      }
      const hk = preGeomDims ? preGeomDims[0]! / dimInt : null;
      const h0 = preCellDims?.[0] ?? reqAirboxHBody0M;
      if (hk !== null && hk > 0 && h0 !== null && h0 > 0) {
        spatialRefinementFactor = h0 / hk;
      }
      if (!isFem && spatialRefinementFactor !== null && spatialRefinementFactor > 0 && preCellDims) {
        const nextTuple: [string, string, string] = [
          formatScaledNumber(preCellDims[0] / spatialRefinementFactor),
          formatScaledNumber(
            preGeomDims && preCellDims[1] >= preGeomDims[1] * (1.0 - 1.0e-6)
              ? preCellDims[1]
              : preCellDims[1] / spatialRefinementFactor,
          ),
          formatScaledNumber(
            preGeomDims && preCellDims[2] >= preGeomDims[2] * (1.0 - 1.0e-6)
              ? preCellDims[2]
              : preCellDims[2] / spatialRefinementFactor,
          ),
        ];
        code = updateFdmCellTupleInStudy(code, studyVar, nextTuple);
      }
    } else if (
      /^(?:s|s_k|refinement|refinement_factor)$/i.test(sweepName) &&
      sweepSi > 0
    ) {
      spatialRefinementFactor = sweepSi;
      const upperName = sweepName.toUpperCase();
      const constRe = new RegExp(`^(\\s*(?:${sweepName}|${upperName})\\s*=\\s*)[^\\n]+$`, "m");
      if (constRe.test(code)) {
        code = code.replace(constRe, `$1${formatScaledNumber(sweepSi)}`);
      }
      if (!isFem && preCellDims) {
        const nextTuple: [string, string, string] = [
          formatScaledNumber(preCellDims[0] / spatialRefinementFactor),
          formatScaledNumber(
            preGeomDims && preCellDims[1] >= preGeomDims[1] * (1.0 - 1.0e-6)
              ? preCellDims[1]
              : preCellDims[1] / spatialRefinementFactor,
          ),
          formatScaledNumber(
            preGeomDims && preCellDims[2] >= preGeomDims[2] * (1.0 - 1.0e-6)
              ? preCellDims[2]
              : preCellDims[2] / spatialRefinementFactor,
          ),
        ];
        code = updateFdmCellTupleInStudy(code, studyVar, nextTuple);
      }
    } else if (
      /^(?:h|h_?(?:body|min|max|air)(?:_nm)?|d[xyz]|cell_?size|mesh_?size|spacing)$/i.test(
        sweepName,
      ) &&
      sweepSi > 0
    ) {
      const hasExplicitUnit =
        Boolean(spec.sweep_param_unit?.trim()) ||
        Boolean(extractTrailingUnitSuffix(spec.sweep_param_value));
      const spacingM =
        !hasExplicitUnit && /_nm$/i.test(sweepName) && sweepSi >= 1.0e-3
          ? sweepSi * 1.0e-9
          : sweepSi;
      const isAirTarget = /^h_?(?:air|max)(?:_nm)?$/i.test(sweepName);
      const preCellRef = preCellDims ? Math.max(preCellDims[0], preCellDims[1]) : null;
      const h0 = isAirTarget
        ? (reqAirboxHAir0M ?? preCellRef)
        : (reqAirboxHBody0M ?? preCellRef);
      if (h0 !== null && h0 > 0) {
        spatialRefinementFactor = h0 / spacingM;
      }
      if (!isAirTarget) {
        sweepDirectMeshH = spacingM;
      }
      const upperName = sweepName.toUpperCase();
      const constRe = new RegExp(`^(\\s*(?:${sweepName}|${upperName})\\s*=\\s*)[^\\n]+$`, "m");
      if (constRe.test(code)) {
        code = code.replace(constRe, `$1${formatScaledNumber(sweepSi)}`);
      }
      if (!isFem && preCellDims) {
        const effSk =
          spatialRefinementFactor !== null && spatialRefinementFactor > 0
            ? spatialRefinementFactor
            : null;
        const nextTuple: [string, string, string] = effSk
          ? [
              formatScaledNumber(preCellDims[0] / effSk),
              formatScaledNumber(
                preGeomDims && preCellDims[1] >= preGeomDims[1] * (1.0 - 1.0e-6)
                  ? preCellDims[1]
                  : preCellDims[1] / effSk,
              ),
              formatScaledNumber(
                preGeomDims && preCellDims[2] >= preGeomDims[2] * (1.0 - 1.0e-6)
                  ? preCellDims[2]
                  : preCellDims[2] / effSk,
              ),
            ]
          : [
              formatScaledNumber(spacingM),
              formatScaledNumber(spacingM),
              formatScaledNumber(spacingM),
            ];
        code = updateFdmCellTupleInStudy(code, studyVar, nextTuple);
      }
    } else if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(sweepName)) {
      const upperName = sweepName.toUpperCase();
      const constRe = new RegExp(`^(\\s*(?:${sweepName}|${upperName})\\s*=\\s*)[^\\n]+$`, "m");
      if (constRe.test(code)) {
        code = code.replace(constRe, `$1${formatScaledNumber(sweepSi)}`);
      }
    }
  }

  // Resolve numeric constants, geometry dimensions (Box/Cylinder/Sphere/Ellipsoid), and cell dimensions AFTER sweep constant updates.
  const constants = extractNumericConstantsFromPython(code);
  const tupleConsts = extractTupleConstantsFromPython(code, constants);
  const parsedBodies = extractStudyGeometryBodies(code, studyVar, constants);
  const bodyHandles: readonly StudyBodyHandleInfo[] =
    parsedBodies.length > 0
      ? parsedBodies
      : [{ varName: "film", geomInfo: null, center: [0.0, 0.0, 0.0] }];
  const geomInfo = extractGeometryInfoFromStudy(code, constants, studyVar);
  const geomDims = geomInfo?.dims ?? null;
  const cellDims = extractCellDimensionsFromStudy(code, studyVar, constants, tupleConsts);
  const existingCenterExpr = extractUniverseCenterExpr(code, studyVar);

  // 3. Discretization-specific canonical Fullmag DSL blocks (FDM vs FDM Multilayer vs FEM Automesh vs FEM Manual Airbox vs FEM Fredkin-Koehler)
  const demagDisabled = isDemagExplicitlyDisabled(code, studyVar);
  const airbox =
    requestedAirbox !== null &&
      !(demagDisabled && (spec.fem_airbox == null || requestedAirbox.mode === "auto"))
      ? requestedAirbox
      : null;
  let usedAutoMesh = false;
  let effectiveAirboxPaddingForHeader: number | null = airbox?.padding_factor ?? null;

  if (isFem) {
    // FEM does not use study.cell(...) or study.fdm(...)
    code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.cell\\s*\\(`));
    code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.fdm\\s*\\(`));

    const airboxAsCoupled = airbox as CoupledAirboxConfigInput | null;
    const airboxHmaxM =
      safePositiveNumber(
        airboxAsCoupled?.h_max_nm ?? airbox?.hmax_nm ?? DEFAULT_AIRBOX.hmax_nm,
        DEFAULT_AIRBOX.hmax_nm,
      ) * 1.0e-9;
    const airboxHminM =
      safePositiveNumber(
        airboxAsCoupled?.h_min_nm ?? airbox?.hmin_nm ?? DEFAULT_AIRBOX.hmin_nm ?? 2.0,
        2.0,
      ) * 1.0e-9;
    const growth = safePositiveNumber(airbox?.growth_rate ?? DEFAULT_AIRBOX.growth_rate, DEFAULT_AIRBOX.growth_rate);
    const basePad = safePositiveNumber(airbox?.padding_factor ?? DEFAULT_AIRBOX.padding_factor, DEFAULT_AIRBOX.padding_factor);

    const isSpatialSweep =
      sweepSpatialAxis !== null ||
      spatialRefinementFactor !== null ||
      sweepDirectMeshH !== null;

    const periodicActive = hasPeriodicPbc(code, studyVar);
    const standaloneBox = demagDisabled && !airbox && !periodicActive && geomDims !== null;
    // Automatic FEM airbox + body sizing (`fullmag.automatic-fem-mesh.v10`) is qualified for
    // isolated open geometries when not running an explicit spatial refinement sweep.
    const useAutoMesh =
      airbox !== null &&
      airbox.mode === "auto" &&
      !demagDisabled &&
      !periodicActive &&
      !hasUnsupportedAutomaticMeshInput(code) &&
      !isSpatialSweep;

    const sweepMeshH =
      sweepDirectMeshH !== null && sweepDirectMeshH > 0
        ? sweepDirectMeshH
        : sweepSpatialAxis !== null && sweepSpatialCount !== null && geomDims
          ? geomDims[sweepSpatialAxis]! / sweepSpatialCount
          : null;

    const effectiveSk =
      spatialRefinementFactor !== null && spatialRefinementFactor > 0
        ? spatialRefinementFactor
        : 1.0;
    const effectiveBoundary: CoupledAirboxBoundaryInput =
      airbox?.boundary ??
      (demagStrategy === "poisson_dirichlet" ? "poisson_dirichlet" : "poisson_robin");
    const coupled =
      airboxAsCoupled !== null
        ? computeCoupledAirboxSweepParams(airboxAsCoupled, effectiveSk, effectiveBoundary)
        : null;
    const pad = coupled && !demagDisabled ? coupled.paddingFactor : basePad;
    effectiveAirboxPaddingForHeader = pad;

    // A body-only preset converts anisotropic cells to one isotropic Tet4 size.
    // Keep this target independent of dt. The strict FEM planner checks the actual shortest edge.
    const bodyOnlySize = standaloneBox && spec.fem_airbox === null && spec.fem_demag === null && cellDims
      ? [...cellDims].sort((a, b) => a - b)[1]!
      : null;

    let bodyHmaxM: number;
    let bodyHminM: number;
    if (demagDisabled || coupled === null) {
      if (sweepMeshH !== null && sweepMeshH > 0) {
        bodyHmaxM = sweepMeshH;
        bodyHminM = Math.min(airboxHminM, bodyHmaxM * 0.5);
      } else {
        const unscaledBodyHmaxM = airbox
          ? airboxHmaxM
          : cellDims
            ? bodyOnlySize ?? Math.min(cellDims[0], cellDims[1])
            : airboxHmaxM;
        bodyHmaxM = unscaledBodyHmaxM / effectiveSk;
        bodyHminM = Math.min(airboxHminM / effectiveSk, bodyHmaxM);
      }
    } else {
      bodyHmaxM =
        sweepMeshH !== null && sweepMeshH > 0
          ? sweepMeshH
          : // An explicit body size bounds the magnet. The air size must not coarsen it.
            isSpatialSweep || airbox?.hmin_nm != null
            ? coupled.hBodyM
            : airboxHmaxM;
      bodyHminM = Math.min(coupled.hBodyM, bodyHmaxM);
    }

    const meshOpt = resolveFemMeshOptimize(airbox);
    const forceAuto = airbox?.force === true;

    for (const body of bodyHandles) {
      const escBv = escapeRegExpLiteral(body.varName);
      code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.configure\\s*\\(`));
      // Strip any FDM cell_size=... mesh call on this body before inserting/replacing FEM mesh directives.
      const existingMeshSpan = findPythonCallSpan(code, new RegExp(`^\\s*${escBv}\\.mesh\\s*\\(`));
      if (existingMeshSpan) {
        const existingMeshArgs = splitPythonTopLevelArgs(existingMeshSpan.innerArgs) ?? [];
        if (existingMeshArgs.some((a) => /^cell_size\s*=/.test(a))) {
          code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\s*\\(`));
        }
      }
    }

    if (useAutoMesh) {
      usedAutoMesh = true;
      // Automatic FEM airbox + body sizing (`fullmag.automatic-fem-mesh.v10`): let Fullmag compute
      // the airbox extent, graded Tet4 mesh, and optional forced sizing / Netgen optimization.
      const pilotHmaxM = cellDims
        ? Math.min(airboxHmaxM, Math.max(cellDims[0], cellDims[1]))
        : airboxHmaxM;
      code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.universe\\.mesh\\s*\\(`));
      // Automatic FEM meshing prepares the shared domain mesh during problem.to_ir()/Prepare;
      // explicit study.build_domain_mesh() enforces manual study.universe.mesh(maximum_element_size=...).
      code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.build_domain_mesh\\s*\\(`));
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${escStudy}\\.universe\\s*\\(`),
        `${studyVar}.universe(mode="auto")`,
        new RegExp(`^\\s*${escStudy}\\.mode\\s*\\(`),
        "after",
      );
      for (const body of bodyHandles) {
        const bv = body.varName;
        const escBv = escapeRegExpLiteral(bv);
        const hasAuthoredThinFilm = new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`, "m").test(
          code,
        );
        if (hasAuthoredThinFilm) {
          // Preserve authored thin_film() layered recipe (supported by automatic-fem-mesh.v10).
          code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\s*\\(`));
          if (meshOpt.method !== null) {
            code = replaceOrInsertCall(
              code,
              new RegExp(`^\\s*${escBv}\\.mesh\\.optimize\\s*\\(`),
              formatBodyMeshOptimizeCall(bv, meshOpt.method, meshOpt.iterations),
              new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`),
              "after",
            );
          } else {
            code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.optimize\\s*\\(`));
          }
          code = replaceOrInsertCall(
            code,
            new RegExp(`^\\s*${escBv}\\.mesh\\.auto\\s*\\(`),
            forceAuto ? `${bv}.mesh.auto(True, force=True)` : `${bv}.mesh.auto(True)`,
            meshOpt.method !== null
              ? new RegExp(`^\\s*${escBv}\\.mesh\\.optimize\\s*\\(`)
              : new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`),
            "after",
          );
        } else {
          code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`));
          code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.optimize\\s*\\(`));
          const autoBodyMeshLines = [
            `${bv}.mesh(`,
            `    maximum_element_size=${formatScaledNumber(pilotHmaxM)},`,
            "    algorithm_3d=1,",
          ];
          if (meshOpt.method !== null) {
            autoBodyMeshLines.push(`    optimize=${pyStringLiteral(meshOpt.method)},`);
            if (meshOpt.iterations !== null) {
              autoBodyMeshLines.push(
                `    optimize_iterations=${formatPythonInt(meshOpt.iterations)},`,
              );
            }
          }
          autoBodyMeshLines.push("    order=1,", ")");
          const autoBodyMeshBlock = autoBodyMeshLines.join("\n");
          code = insertOrReplaceBodyMeshCall(
            code,
            new RegExp(`^\\s*${escBv}\\.mesh\\s*\\(`),
            autoBodyMeshBlock,
            studyVar,
            bv,
          );
          code = replaceOrInsertCall(
            code,
            new RegExp(`^\\s*${escBv}\\.mesh\\.auto\\s*\\(`),
            forceAuto ? `${bv}.mesh.auto(True, force=True)` : `${bv}.mesh.auto(True)`,
            new RegExp(`^\\s*${escBv}\\.mesh\\s*\\(`),
            "after",
          );
        }
      }

      const realization = airbox!.boundary ?? demagStrategy ?? "poisson_robin";
      const hasExplicitExchange = new RegExp(`^\\s*${escStudy}\\.exchange\\s*\\(`, "m").test(code);
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${escStudy}\\.demag\\s*\\(`),
        `${studyVar}.demag(realization=${pyStringLiteral(realization)})`,
        hasExplicitExchange
          ? new RegExp(`^\\s*${escStudy}\\.exchange\\s*\\(`)
          : new RegExp(`^\\s*${escStudy}\\.solver\\s*\\(`),
        hasExplicitExchange ? "after" : "before",
      );
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${escStudy}\\.fem_demag_solver\\s*\\(`),
        `${studyVar}.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-12, max_iterations=1000)`,
        new RegExp(`^\\s*${escStudy}\\.demag\\s*\\(`),
        "after",
      );
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${escStudy}\\.airbox\\.auto\\s*\\(`),
        formatAutoAirboxCall(studyVar, airbox!),
        new RegExp(`^\\s*${escStudy}\\.fem_demag_solver\\s*\\(`),
        "after",
      );
    } else {
      // Strip automesh calls when running manual airbox, spatial sweep, Fredkin-Koehler, periodic PBC, or no-demag FEM.
      code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.airbox\\.auto\\s*\\(`));
      for (const body of bodyHandles) {
        const escBv = escapeRegExpLiteral(body.varName);
        code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.auto\\s*\\(`));
      }

      // Coupled outer airbox scaling R_air(s_k) = R_air,0 * s_k^beta and h_air(s_k) = h_air,0 / s_k
      // without the legacy 30 nm / 0.25 * min(airboxDims) floor.
      const airboxDims: [number, number, number] | null = geomDims
        ? [
            geomDims[0] * pad,
            geomDims[1] * pad,
            // The stray field of a film extends over its width, not over its thickness.
            Math.max(geomDims[2], Math.min(geomDims[0], geomDims[1])) * pad,
          ]
        : null;
      const uniHmaxM = Math.max(coupled ? coupled.hAirM : airboxHmaxM, bodyHmaxM);

      if (airbox) {
        const universeBlock = airboxDims
          ? [
              `${studyVar}.universe(`,
              '    mode="manual",',
              `    size=(${formatScaledNumber(airboxDims[0])}, ${formatScaledNumber(airboxDims[1])}, ${formatScaledNumber(airboxDims[2])}),`,
              `    center=${existingCenterExpr},`,
              "    padding=(0.0, 0.0, 0.0),",
              ")",
            ].join("\n")
          : [
              `${studyVar}.universe(`,
              '    mode="auto",',
              `    center=${existingCenterExpr},`,
              `    padding=(${formatScaledNumber(uniHmaxM * pad)}, ${formatScaledNumber(uniHmaxM * pad)}, ${formatScaledNumber(uniHmaxM * pad)}),`,
              ")",
            ].join("\n");
        const universeMeshBlock = [
          `${studyVar}.universe.mesh(`,
          `    maximum_element_size=${formatScaledNumber(uniHmaxM)},`,
          `    growth_rate=${formatPythonFloat(growth)},`,
          '    grading="geometric",',
          ")",
        ].join("\n");

        code = replaceOrInsertCall(
          code,
          new RegExp(`^\\s*${escStudy}\\.universe\\s*\\(`),
          universeBlock,
          new RegExp(`^\\s*${escStudy}\\.mode\\s*\\(`),
          "after",
        );
        code = replaceOrInsertCall(
          code,
          new RegExp(`^\\s*${escStudy}\\.universe\\.mesh\\s*\\(`),
          universeMeshBlock,
          new RegExp(`^\\s*${escStudy}\\.universe\\s*\\(`),
          "after",
        );
      } else {
        // A periodic cell can be exactly the magnetic domain. Its shared
        // topology is needed to sample the initial state even without demag.
        const universe = new RegExp(`^\\s*${escStudy}\\.universe\\s*\\(`);
        const mesh = new RegExp(`^\\s*${escStudy}\\.universe\\.mesh\\s*\\(`);
        if (!demagDisabled || !periodicActive) {
          code = stripCallStatement(code, mesh);
          code = stripCallStatement(code, universe);
        } else if (findPythonCallSpan(code, universe) && !findPythonCallSpan(code, mesh)) {
          code = replaceOrInsertCall(
            code, mesh, `${studyVar}.universe.mesh(maximum_element_size=${formatScaledNumber(bodyHmaxM)})`,
            universe, "after",
          );
        }
        code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.fem_demag_solver\\s*\\(`));
      }

      // Apply FEM mesh directives across EVERY magnetic geometry handle in the study.
      for (const body of bodyHandles) {
        const bv = body.varName;
        const escBv = escapeRegExpLiteral(bv);
        const hasAuthoredThinFilm = new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`, "m").test(
          code,
        );
        const effectiveBodyGeom =
          body.geomInfo ?? (bodyHandles.length === 1 ? geomInfo : null);
        const sortedDims = effectiveBodyGeom
          ? [...effectiveBodyGeom.dims].sort((a, b) => b - a)
          : geomDims
            ? [...geomDims].sort((a, b) => b - a)
            : null;
        const isThinFilmBoxGeometry =
          effectiveBodyGeom?.kind === "box" &&
          sortedDims !== null &&
          sortedDims[2]! > 0 &&
          sortedDims[1]! >= 4.0 * sortedDims[2]!;
        const useThinFilmMesh =
          (hasAuthoredThinFilm && airbox !== null) || (isThinFilmBoxGeometry && airbox !== null);

        // Use Gmsh's standard Delaunay recipe. HXT with the Netgen post-pass can introduce
        // internal boundary triangles, and on graded airboxes it may not finish.
        const bodyMeshBlock = useThinFilmMesh
          ? (() => {
              const interfaceH =
                sortedDims !== null
                  ? Math.min(bodyHminM, 0.25 * sortedDims[1]!)
                  : bodyHminM;
              return formatThinFilmMeshBlockPreservingAuthoredLayers(
                code,
                bv,
                bodyHminM,
                bodyHmaxM,
                interfaceH,
              );
            })()
          : (() => {
              const lines = [
                `${bv}.mesh(`,
                `    minimum_element_size=${formatScaledNumber(bodyHminM)},`,
                `    maximum_element_size=${formatScaledNumber(bodyHmaxM)},`,
                "    algorithm_3d=1,",
              ];
              if (!standaloneBox && meshOpt.method !== null) {
                lines.push(`    optimize=${pyStringLiteral(meshOpt.method)},`);
                if (meshOpt.iterations !== null) {
                  lines.push(
                    `    optimize_iterations=${formatPythonInt(meshOpt.iterations)},`,
                  );
                }
              }
              lines.push("    order=1,", ")");
              return lines.join("\n");
            })();

        // Strip any alternate body mesh form before inserting/replacing so thin_film and mesh never duplicate.
        if (useThinFilmMesh) {
          code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\s*\\(`));
          code = insertOrReplaceBodyMeshCall(
            code,
            new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`),
            bodyMeshBlock,
            studyVar,
            bv,
          );
          if (meshOpt.method !== null) {
            code = replaceOrInsertCall(
              code,
              new RegExp(`^\\s*${escBv}\\.mesh\\.optimize\\s*\\(`),
              formatBodyMeshOptimizeCall(bv, meshOpt.method, meshOpt.iterations),
              new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`),
              "after",
            );
          } else {
            code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.optimize\\s*\\(`));
          }
        } else {
          code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`));
          code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.optimize\\s*\\(`));
          code = insertOrReplaceBodyMeshCall(
            code,
            new RegExp(`^\\s*${escBv}\\.mesh\\s*\\(`),
            bodyMeshBlock,
            studyVar,
            bv,
          );
        }
      }

      if (!demagDisabled) {
        const realization =
          demagStrategy === "fredkin_koehler"
            ? "fredkin_koehler"
            : (airbox?.boundary ?? demagStrategy ?? "poisson_robin");
        const hasExplicitExchange = new RegExp(`^\\s*${escStudy}\\.exchange\\s*\\(`, "m").test(code);
        code = replaceOrInsertCall(
          code,
          new RegExp(`^\\s*${escStudy}\\.demag\\s*\\(`),
          `${studyVar}.demag(realization=${pyStringLiteral(realization)})`,
          hasExplicitExchange
            ? new RegExp(`^\\s*${escStudy}\\.exchange\\s*\\(`)
            : new RegExp(`^\\s*${escStudy}\\.solver\\s*\\(`),
          hasExplicitExchange ? "after" : "before",
        );
        if (airbox) {
          code = replaceOrInsertCall(
            code,
            new RegExp(`^\\s*${escStudy}\\.fem_demag_solver\\s*\\(`),
            `${studyVar}.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-12, max_iterations=1000)`,
            new RegExp(`^\\s*${escStudy}\\.demag\\s*\\(`),
            "after",
          );
        }
      } else {
        // Preserve explicitly disabled demag (disable_demag() or demag(enabled=False)) untouched
        // and avoid injecting an unused FEM demag Poisson solver.
        code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.fem_demag_solver\\s*\\(`));
      }
    }

    if (!staticOnly) code = updateStudySolverCall(code, studyVar, spec.integrator, sweepDtS, dtConstUpdated);
    const explicitDomain = new RegExp(`^\\s*${escStudy}\\.domain_mesh\\s*\\(`, "m").test(code);
    if (!useAutoMesh && !explicitDomain) {
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${escStudy}\\.build_domain_mesh\\s*\\(`),
        `${studyVar}.build_domain_mesh()`,
        staticOnly ? new RegExp(`^\\s*${escStudy}\\.stages\\.add_static_probe\\s*\\(`)
          : new RegExp(`^\\s*${escStudy}\\.solver\\s*\\(`),
        staticOnly ? "before" : "after",
      );
    }
  } else {
    // FDM / FDM Multilayer structured grid: strip FEM-only mesh/airbox/automesh/solver directives
    // across ALL geometry handles while preserving per-layer <var>.mesh(cell_size=...) for fdm_multilayer.
    const isSpatialCellSweep =
      (spatialRefinementFactor !== null && spatialRefinementFactor > 0) ||
      (sweepDirectMeshH !== null && sweepDirectMeshH > 0);
    const scaledCommonCellTuple =
      isFdmMultilayer && isSpatialCellSweep && preCommonCellDims
        ? scaleFdmCellTripleForSweep(
            preCommonCellDims,
            preGeomDims,
            spatialRefinementFactor,
            sweepDirectMeshH,
          )
        : null;

    for (const body of bodyHandles) {
      const bv = body.varName;
      const escBv = escapeRegExpLiteral(bv);
      code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.configure\\s*\\(`));
      code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.auto\\s*\\(`));
      code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.optimize\\s*\\(`));
      code = stripCallStatement(code, new RegExp(`^\\s*${escBv}\\.mesh\\.thin_film\\s*\\(`));
      const baseBodyCell = preBodyCellMap.get(bv) ?? null;
      const refBodyGeom = preBodyGeomMap.get(bv) ?? preGeomDims;
      const scaledBodyCellTuple =
        isFdmMultilayer && isSpatialCellSweep && baseBodyCell
          ? scaleFdmCellTripleForSweep(
              baseBodyCell,
              refBodyGeom,
              spatialRefinementFactor,
              sweepDirectMeshH,
            )
          : null;
      code = rewriteOrStripFdmMeshCallsForOwner(
        code,
        bv,
        isFdmMultilayer,
        scaledBodyCellTuple,
      );
    }

    code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.airbox\\.auto\\s*\\(`));
    code = rewriteOrStripFdmMeshCallsForOwner(
      code,
      `${studyVar}.universe`,
      isFdmMultilayer,
      scaledCommonCellTuple,
    );
    code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.fem_demag_solver\\s*\\(`));
    code = stripCallStatement(code, new RegExp(`^\\s*${escStudy}\\.build_domain_mesh\\s*\\(`));

    code = applyFdmDiscretizationLayout(
      code,
      studyVar,
      isFdmMultilayer,
      tupleConsts,
      scaledCommonCellTuple,
    );
    if (!demagDisabled && new RegExp(`^\\s*${escStudy}\\.demag\\s*\\(`, "m").test(code)) {
      code = replaceOrInsertCall(
        code,
        new RegExp(`^\\s*${escStudy}\\.demag\\s*\\(`),
        `${studyVar}.demag()`,
        new RegExp(`^\\s*${escStudy}\\.exchange\\s*\\(`),
        "after",
      );
    }
    if (!staticOnly) code = updateStudySolverCall(code, studyVar, spec.integrator, sweepDtS, dtConstUpdated);
  }

  // 4. Rewrite study.relax / study.stages.add_relax / fm.relax / relax_stage according to spec.relaxation
  if (spec.relaxation) {
    code = rewriteRelaxationCalls(code, studyVar, spec.relaxation, sweepDtS);
  }

  // Collapse any runs of 3+ blank lines left by stripped blocks.
  code = code.replace(/\n{3,}/g, "\n\n").trimEnd();

  const safeLabel = sanitizeCommentText(spec.label ?? solverSpecToProfileKey(spec));
  const targetDetail = isFem
    ? `fem/${spec.device}/${spec.precision} (${demagDisabled ? "demag disabled" : demagStrategy}${
        airbox
          ? usedAutoMesh
            ? ", airbox automesh"
            : `, airbox ${formatScaledNumber(effectiveAirboxPaddingForHeader ?? airbox.padding_factor)}x`
          : ", body-only"
      })`
    : `${isFdmMultilayer ? "fdm_multilayer" : "fdm"}/${spec.device}/${spec.precision}`;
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

  // Fallback for non-canonical custom Python scripts (preserves script with header and optional relaxation rewrite).
  const rewrittenFallback = spec.relaxation
    ? rewriteRelaxationCalls(baseStudyPy, "study", spec.relaxation, null)
    : baseStudyPy;
  const disc = spec.discretization ?? "fdm";
  const safeLabel = sanitizeCommentText(spec.label ?? solverSpecToProfileKey(spec));
  const safeDisc = sanitizeCommentText(String(disc));
  const safeDevice = sanitizeCommentText(String(spec.device));
  const safePrecision = sanitizeCommentText(String(spec.precision));
  const header = [
    `# FullMagValid variant: ${safeLabel}`,
    `# Target: engine=${sanitizeCommentText(String(spec.engine))} discretization=${safeDisc} device=${safeDevice} precision=${safePrecision}`,
  ].join("\n");
  return injectPythonHeaderAfterFutureImports(rewrittenFallback, header);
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

function formatSweepPointTag(paramName: string, ptLabel: string): string {
  const cleanParam = paramName.trim();
  const cleanLabel = ptLabel.trim();
  if (cleanLabel.toLowerCase().startsWith(`${cleanParam.toLowerCase()}=`)) {
    return cleanLabel;
  }
  return `${cleanParam}=${cleanLabel}`;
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
  const timeSweep = hasSweep && TIME_STEP_PARAMETER.test(req.sweep_param_name!.trim());
  const staticSweepIssue = "Sondy statyczne nie korzystają z kroku czasu. Usuń przemiatanie dt.";

  const jobs: RenderedVariantJobPreview[] = [];
  let jobIndex = 0;

  if (req.include_mumax3_oracle) {
    const staticSweep = timeSweep && req.mumax3_include_sweep && (
      req.reference_mx3
        ? (analyzeMx3Source(req.reference_mx3).static_probes_detected ?? 0) > 0
        : hasOnlyStaticProbes(req.study_py)
    );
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
      const effectiveScript = staticSweep ? req.reference_mx3 ?? ""
        : generateVariantScript(req.study_py, spec, req.reference_mx3);
      const legality = checkSolverSpecLegality(spec);
      const blockReason = !legality.supported ? legality.reason : staticSweep ? staticSweepIssue : null;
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
        blocked: blockReason !== null,
        block_reason: blockReason,
        target_environment_id: "env-mumax3-oracle",
        preferred_worker_hint: chooseWorkerHint(spec, availableNodes),
        cache_policy: req.mumax3_force_rerun
          ? "Wymuszony rerun (bez cache)"
          : "Cache niezależny od commita Fullmaga (hash .mx3 + wersja MuMax3)",
      });
    }
  }

  for (const variant of req.variants) {
    if (!variant.enabled) continue;
    const staticSweep = timeSweep && hasOnlyStaticProbes(variant.override_script || req.study_py);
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
      const blockReason = !legality.supported ? legality.reason : staticSweep ? staticSweepIssue : null;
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
        blocked: blockReason !== null,
        block_reason: blockReason,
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
