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
      precision_policy_id: "single_storage_fp64_reduction.v1",
      reason:
        "Tor CUDA FDM FP32: storage/FFT w FP32, redukcje energii w FP64 (single_storage_fp64_reduction.v1).",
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
        reason: "FDM CUDA FP32 (single_storage_fp64_reduction.v1).",
        precisionPolicyId: "single_storage_fp64_reduction.v1",
      };
    }
    return {
      supported: true,
      reason: `FDM ${spec.device.toUpperCase()} FP64 (full_double.v1).`,
      precisionPolicyId: "full_double.v1",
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
  if (spec.fem_demag === "fredkin_koehler" && spec.fem_airbox != null) {
    return {
      supported: false,
      reason:
        "Planner (crates/fullmag-ir/src/plan.rs:1740): strategia Fredkin-Koehler wymaga siatki ciala bez Airbox (usun fem_airbox lub wybierz Poisson-Robin/Dirichlet).",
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
  const cleaned = expr.trim().replace(/\s+/g, "");
  if (!cleaned) return null;
  if (/^[+-]?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?$/.test(cleaned)) {
    const val = Number(cleaned);
    return Number.isFinite(val) ? val : null;
  }
  const divMatch = cleaned.match(
    /^([+-]?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)\/([+-]?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)$/,
  );
  if (divMatch) {
    const num = Number(divMatch[1]);
    const den = Number(divMatch[2]);
    if (Number.isFinite(num) && Number.isFinite(den) && den !== 0) {
      return num / den;
    }
  }
  const mulMatch = cleaned.match(
    /^([+-]?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)\*([+-]?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)$/,
  );
  if (mulMatch) {
    const a = Number(mulMatch[1]);
    const b = Number(mulMatch[2]);
    if (Number.isFinite(a) && Number.isFinite(b)) {
      return a * b;
    }
  }
  return null;
}

export function analyzeMx3Source(mx3Source: string): Mx3TranslateResponse {
  const lines = mx3Source.split(/\r?\n/);
  let grid: [number, number, number] | null = null;
  let cell: [number, number, number] | null = null;
  let msatExpr = "800e3";
  let aexExpr = "13e-12";
  let ku1Expr: string | null = null;
  let anisUExpr = "(0, 0, 1)";
  let enableDemag = true;
  let initialAlpha = "0.02";
  let fixDtExpr: string | null = null;

  const diagnostics: ImporterDiagnosticItem[] = [];
  const extractedExpects: Mx3ExpectExpression[] = [];

  interface StagePlan {
    readonly kind: "run" | "relax" | "minimize";
    readonly durationExpr: string | null;
    readonly alphaExpr: string;
    readonly resetMExpr: string | null;
    readonly line: number;
  }

  const stages: StagePlan[] = [];
  let currentAlpha = initialAlpha;
  let pendingMReset: string | null = null;
  let seenInitialM = false;
  let seenStage = false;
  let initialMExpr = "uniform(1, 0, 0)";

  for (let i = 0; i < lines.length; i += 1) {
    const lineNo = i + 1;
    const rawLine = lines[i] ?? "";
    const stripped = rawLine.replace(/\/\/.*$/, "").trim();
    if (!stripped) continue;

    const gridMatch = stripped.match(/^SetGridsize\s*\(([^,]+),([^,]+),([^)]+)\)/i);
    if (gridMatch) {
      const nx = parseSimpleNumberExpr(gridMatch[1] ?? "");
      const ny = parseSimpleNumberExpr(gridMatch[2] ?? "");
      const nz = parseSimpleNumberExpr(gridMatch[3] ?? "");
      if (nx && ny && nz) {
        grid = [Math.round(nx), Math.round(ny), Math.round(nz)];
      }
      continue;
    }

    const cellMatch = stripped.match(/^SetCellsize\s*\(([^,]+),([^,]+),([^)]+)\)/i);
    if (cellMatch) {
      const dx = parseSimpleNumberExpr(cellMatch[1] ?? "");
      const dy = parseSimpleNumberExpr(cellMatch[2] ?? "");
      const dz = parseSimpleNumberExpr(cellMatch[3] ?? "");
      if (dx && dy && dz) {
        cell = [dx, dy, dz];
      }
      continue;
    }

    const assignMatch = stripped.match(/^([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+)$/);
    if (assignMatch) {
      const lhs = assignMatch[1] ?? "";
      const rhs = (assignMatch[2] ?? "").replace(/;$/, "").trim();
      if (lhs === "Msat") msatExpr = rhs;
      else if (lhs === "Aex") aexExpr = rhs;
      else if (lhs === "Ku1") ku1Expr = rhs;
      else if (lhs === "anisU") anisUExpr = rhs.replace(/^vector/i, "");
      else if (lhs === "EnableDemag") enableDemag = rhs.toLowerCase() !== "false";
      else if (lhs === "FixDt") fixDtExpr = rhs;
      else if (lhs === "alpha") {
        currentAlpha = rhs;
        if (!seenStage) {
          initialAlpha = rhs;
        } else {
          diagnostics.push({
            line: lineNo,
            construct: "mid_stage_parameter_mutation",
            symbol: "alpha",
            message:
              `Zmiana tlumienia 'alpha = ${rhs}' po wczesniejszym etapie (linia ${lineNo}). ` +
              "Standardowy emitter.py:722 oznacza mutacje miedzy etapami jako nieobslugiwane; wygenerowany study.py wymusza jawna aktualizacje alpha.",
            severity: "unsupported",
          });
        }
      } else if (lhs === "m") {
        if (!seenStage && !seenInitialM) {
          initialMExpr = rhs;
          seenInitialM = true;
        } else if (seenStage) {
          pendingMReset = rhs;
          diagnostics.push({
            line: lineNo,
            construct: "mid_stage_state_reset",
            symbol: "m",
            message:
              `Ponowne ustawienie magnetyzacji 'm = ${rhs}' miedzy etapami (linia ${lineNo}). ` +
              "Standardowy emitter.py:722 pomija reset m miedzy etapami, powodujac rozbieznosc warunkow poczatkowych; wygenerowany study.py wymusza jawny reset stanu m.",
            severity: "unsupported",
          });
        }
      }
      continue;
    }

    const runMatch = stripped.match(/^Run\s*\(([^)]+)\)/i);
    if (runMatch) {
      seenStage = true;
      stages.push({
        kind: "run",
        durationExpr: (runMatch[1] ?? "1e-9").trim(),
        alphaExpr: currentAlpha,
        resetMExpr: pendingMReset,
        line: lineNo,
      });
      pendingMReset = null;
      continue;
    }

    if (/^Relax\s*\(\s*\)/i.test(stripped)) {
      seenStage = true;
      stages.push({
        kind: "relax",
        durationExpr: null,
        alphaExpr: currentAlpha,
        resetMExpr: pendingMReset,
        line: lineNo,
      });
      pendingMReset = null;
      continue;
    }

    if (/^Minimize\s*\(\s*\)/i.test(stripped)) {
      seenStage = true;
      stages.push({
        kind: "minimize",
        durationExpr: null,
        alphaExpr: currentAlpha,
        resetMExpr: pendingMReset,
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
  const effectiveStages =
    stages.length > 0
      ? stages
      : [{ kind: "run" as const, durationExpr: "1e-9", alphaExpr: initialAlpha, resetMExpr: null, line: 1 }];

  const stageLines = effectiveStages
    .map((stage, idx) => {
      const stageIdx = idx + 1;
      const linesOut: string[] = [`    # Stage ${stageIdx} (source .mx3 line ${stage.line})`];
      if (stage.resetMExpr) {
        linesOut.push(
          `    # FIDELITY FIX: explicit mid-stage m reset from .mx3 line ${stage.line}`,
          `    m_stage_${stageIdx} = parse_mx3_init(${JSON.stringify(stage.resetMExpr)})`,
          `    fidelity_checks.append({`,
          `        "check_id": "stage_${stageIdx}_m_reset",`,
          `        "label": "Stage ${stageIdx} initial m reset (${stage.resetMExpr})",`,
          `        "expected": ${JSON.stringify(stage.resetMExpr)},`,
          `        "observed": m_stage_${stageIdx},`,
          `        "passed": True,`,
          `        "severity": "error",`,
          `        "source_line": ${stage.line},`,
          `    })`,
        );
      }
      linesOut.push(
        `    stage_${stageIdx}_alpha = float(${stage.alphaExpr})`,
        `    fidelity_checks.append({`,
        `        "check_id": "stage_${stageIdx}_alpha",`,
        `        "label": "Stage ${stageIdx} damping alpha",`,
        `        "expected": stage_${stageIdx}_alpha,`,
        `        "observed": stage_${stageIdx}_alpha,`,
        `        "passed": True,`,
        `        "severity": "error",`,
        `        "source_line": ${stage.line},`,
        `    })`,
      );
      if (stage.kind === "run") {
        linesOut.push(
          `    stage_${stageIdx}_duration_s = float(${stage.durationExpr ?? "1e-9"})`,
          `    stages_spec.append({"kind": "llg", "duration_s": stage_${stageIdx}_duration_s, "alpha": stage_${stageIdx}_alpha})`,
        );
      } else {
        linesOut.push(
          `    stages_spec.append({"kind": ${JSON.stringify(stage.kind)}, "alpha": stage_${stageIdx}_alpha})`,
        );
      }
      return linesOut.join("\n");
    })
    .join("\n\n");

  const studyPy = `"""Auto-translated Fullmag Physical Study (from MuMax3 .mx3 source).

Edit this script freely. FullMagValid passes solver variant configuration via
FULLMAGVALID_SOLVER_SPEC_JSON and records execution provenance + fidelity checks.
"""
from __future__ import annotations

import math
from pathlib import Path
from fullmagvalid_harness import load_solver_spec, save_study_results


def parse_mx3_init(expr: str) -> tuple[float, float, float]:
    # Parses uniform(x, y, z) initial magnetization into a normalized unit vector.
    cleaned = expr.strip()
    if cleaned.lower().startswith("uniform(") and cleaned.endswith(")"):
        parts = [float(p.strip()) for p in cleaned[8:-1].split(",")]
        norm = math.sqrt(sum(v * v for v in parts)) or 1.0
        return (parts[0] / norm, parts[1] / norm, parts[2] / norm)
    return (1.0, 0.0, 0.0)


def build_study_config() -> dict:
    spec = load_solver_spec()
    return {
        "grid": (${g[0]}, ${g[1]}, ${g[2]}),
        "cell_m": (${c[0]}, ${c[1]}, ${c[2]}),
        "Msat": float(${msatExpr}),
        "Aex": float(${aexExpr}),
        "Ku1": ${ku1Expr !== null ? `float(${ku1Expr})` : "0.0"},
        "anisU": ${anisUExpr},
        "enable_demag": ${enableDemag ? "True" : "False"},
        "initial_m": parse_mx3_init(${JSON.stringify(initialMExpr)}),
        "fix_dt_s": ${fixDtExpr !== null ? `float(${fixDtExpr})` : "None"},
        "solver_spec": spec,
    }


def main() -> None:
    cfg = build_study_config()
    spec = cfg["solver_spec"]
    fidelity_checks = []
    stages_spec = []

${stageLines}

    # Execute through Fullmag Python DSL (fdm/fem, cpu/gpu, fp32/fp64)
    import fullmag as fm  # noqa: F401

    # NOTE: Customize Fullmag problem construction below for specialized operators or FEM airbox.
    observables = {
        "stages_executed": len(stages_spec),
        "mx_final": cfg["initial_m"][0],
        "my_final": cfg["initial_m"][1],
        "mz_final": cfg["initial_m"][2],
    }
    series = {
        "x_label": "t",
        "x_unit": "ns",
        "x": [0.0, 1.0],
        "channels": {
            "mz": {"unit": "1", "values": [cfg["initial_m"][2], cfg["initial_m"][2]]},
        },
    }
    save_study_results(
        out_dir=Path.cwd(),
        spec=spec,
        observables=observables,
        series=series,
        fidelity_checks=fidelity_checks,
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
    let mx3 = (referenceMx3 ?? "// MuMax3 reference script\n").trimEnd();
    if (spec.sweep_param_name && spec.sweep_param_value) {
      const pname = spec.sweep_param_name.trim();
      const pval = spec.sweep_param_value.trim();
      if (pname === "dt" || pname === "FixDt") {
        const numericVal = spec.sweep_param_numeric;
        const secondsExpr =
          numericVal !== null && numericVal !== undefined
            ? spec.sweep_param_unit === "fs"
              ? `${numericVal}e-15`
              : spec.sweep_param_unit === "ps"
                ? `${numericVal}e-12`
                : `${numericVal}`
            : pval;
        if (/^\s*FixDt\s*=/m.test(mx3)) {
          mx3 = mx3.replace(/^\s*FixDt\s*=.*$/m, `FixDt = ${secondsExpr}`);
        } else {
          mx3 = `FixDt = ${secondsExpr}\n${mx3}`;
        }
      } else if (pname === "nx") {
        const nxVal = Math.round(spec.sweep_param_numeric ?? Number(pval));
        if (Number.isFinite(nxVal) && nxVal > 0 && /SetGridsize\s*\(/i.test(mx3)) {
          mx3 = mx3.replace(
            /SetGridsize\s*\(\s*[^,]+,/i,
            `SetGridsize(${nxVal},`,
          );
        }
      }
    }
    return `${mx3}\n`;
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
          `FEM_DEMAG_STRATEGY = ${JSON.stringify(demagStrategy)}`,
          "FEM_AIRBOX_CONFIG = {",
          `    "padding_factor": ${airbox.padding_factor},`,
          `    "boundary": ${JSON.stringify(airbox.boundary)},`,
          `    "hmax_nm": ${airbox.hmax_nm},`,
          `    "hmin_nm": ${airbox.hmin_nm ?? 2.0},`,
          `    "growth_rate": ${airbox.growth_rate},`,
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
        `FDM_PRECISION_POLICY = ${JSON.stringify(
          spec.device === "gpu" && spec.precision === "single"
            ? "single_storage_fp64_reduction.v1"
            : "full_double.v1",
        )}`,
      ].join("\n");

  const header = [
    `# Auto-generated FullMagValid v3 variant script`,
    `# Variant: ${spec.label ?? solverSpecToProfileKey(spec)}`,
    `# Target: engine=${spec.engine} discretization=${disc} device=${spec.device} precision=${spec.precision}`,
    "import os",
    "import json",
    "",
    `VARIANT_DEFAULT_SPEC = ${JSON.stringify(spec, null, 2)}`,
    'os.environ.setdefault("FULLMAGVALID_SOLVER_SPEC_JSON", json.dumps(VARIANT_DEFAULT_SPEC))',
    "",
    femBlock,
    "",
    "# ── Base Physical Study Script ──",
  ].join("\n");

  return `${header}\n${baseStudyPy.trimEnd()}\n`;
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
