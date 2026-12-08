import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  Box,
  CheckCircle2,
  Code2,
  Cpu,
  FlaskConical,
  Layers,
  Lock,
  Play,
  RefreshCw,
  RotateCcw,
  Save,
  Server,
  Sparkles,
  Wand2,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type {
  ComparisonCampaignRecord,
  FemAirboxConfig,
  Mx3TranslateResponse,
  PlannerCapabilityCell,
  ProvisionerCheckoutInfo,
  RenderVariantsResponse,
  ScenarioDetailRecord,
  StudySourceKind,
  StudyVariantConfigRecord,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import { buildTargetRevisionPayload, type TargetRevisionSelection } from "../model/v2Helpers";
import { createDefaultStudyVariants, getWizardSteps } from "../model/v3Helpers";

export interface StudyWizardProps {
  readonly targetRevision: TargetRevisionSelection;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly onCancel: () => void;
  readonly onCreated: (
    scenario: ScenarioDetailRecord,
    campaign: ComparisonCampaignRecord | null,
  ) => void;
}

const PRESET_ANISENERGY_MX3 = `// MuMax3 canonical anisotropy energy conservation test (anisenergy.mx3)
SetGridsize(32, 32, 1)
SetCellsize(4e-9, 4e-9, 4e-9)

Msat = 800e3
Aex = 13e-12
Ku1 = 5e5
anisU = vector(0, 0, 1)
EnableDemag = false

// Stage 1: damped relaxation (alpha = 1)
m = uniform(1, 0, 0.1)
alpha = 1
Run(1e-9)

// Stage 2: reset magnetization & zero damping (alpha = 0)
m = uniform(1, 0, 0.1)
alpha = 0
Run(1e-9)

expect("energy_ratio_R", dE0/dE1, 0, 1e-6)
`;

const PRESET_REGIONAL_EXCHANGE_PY = `"""Fullmag regional exchange spatial convergence study (nx = 8/16/32).

Two-region ferromagnetic rod (L=64 nm, W=4 nm):
  - Left half  (x < L/2):  A1 = 13e-12 J/m, Ms1 = 8e5 A/m
  - Right half (x >= L/2): A2 = 26e-12 J/m, Ms2 = 1.6e6 A/m
  - Equal spin-wave diffusivity D = alpha*gamma/(1+alpha^2) * 2*A1/(mu0*Ms1)
  - Pure-damping analytical decay: a(t) = 0.2 * exp(-D * k^2 * t), k = 2*pi/L

Requires the real Fullmag Python runtime ('import fullmag' + native runner).
Raises an explicit RuntimeError when unavailable — zero synthetic/mock fallback.
"""
from __future__ import annotations

import math
import os
from pathlib import Path
from typing import Any

from fullmagvalid_harness import load_solver_spec, record_fidelity_check, save_study_results

MU0 = 4.0e-7 * math.pi
L = 64.0e-9
W = 4.0e-9
A1 = 13.0e-12
A2 = 26.0e-12
MS1 = 8.0e5
MS2 = 1.6e6
ALPHA = 0.5
GAMMA = 2.211e5
DT = 10.0e-15
STEPS = 100
T_END = DT * STEPS
K = 2.0 * math.pi / L
A0 = 0.2
D = ALPHA * GAMMA / (1.0 + ALPHA * ALPHA) * 2.0 * A1 / (MU0 * MS1)


def exact_amplitude(t_s: float) -> float:
    return A0 * math.exp(-D * K * K * t_s)


def exact_energy(t_s: float) -> float:
    a = exact_amplitude(t_s)
    return W * W * L / 4.0 * (A1 + A2) * a * a * K * K


def exact_m_and_h_at(x: float, t_s: float) -> tuple[tuple[float, float, float], tuple[float, float, float]]:
    a = exact_amplitude(t_s)
    ck = math.cos(K * x)
    sk = math.sin(K * x)
    theta = a * ck
    ct = math.cos(theta)
    st = math.sin(theta)
    m = (ct, st, 0.0)
    tangent = (-st, ct, 0.0)
    pref = 2.0 * A1 / (MU0 * MS1)
    c1 = -a * K * K * ck
    c2 = -a * a * K * K * sk * sk
    h = (
        pref * (c1 * tangent[0] + c2 * m[0]),
        pref * (c1 * tangent[1] + c2 * m[1]),
        0.0,
    )
    return m, h


def _discrete_face_exchange_field(
    m_vecs: list[tuple[float, float, float]],
    xs: list[float],
    dx: float,
) -> list[tuple[float, float, float]]:
    n = len(m_vecs)
    a_vals = [A1 if x < L / 2.0 else A2 for x in xs]
    ms_vals = [MS1 if x < L / 2.0 else MS2 for x in xs]
    faces = [2.0 * a_vals[i] * a_vals[i + 1] / (a_vals[i] + a_vals[i + 1]) for i in range(n - 1)]
    inv_dx2 = 1.0 / (dx * dx)
    h_out: list[tuple[float, float, float]] = []
    for i in range(n):
        acc = [0.0, 0.0, 0.0]
        if i > 0:
            for c in range(3):
                acc[c] += faces[i - 1] * (m_vecs[i - 1][c] - m_vecs[i][c])
        if i + 1 < n:
            for c in range(3):
                acc[c] += faces[i] * (m_vecs[i + 1][c] - m_vecs[i][c])
        scale = 2.0 * inv_dx2 / (MU0 * ms_vals[i])
        h_out.append((scale * acc[0], scale * acc[1], scale * acc[2]))
    return h_out


def main() -> None:
    spec = load_solver_spec()
    disc = str(spec.get("discretization") or "fdm").strip().lower()
    device = str(spec.get("device") or "cpu").strip().lower()
    precision = str(spec.get("precision") or "double").strip().lower()
    exec_mode = str(spec.get("execution_mode") or "strict").strip().lower()
    integrator = str(spec.get("integrator") or "rk4").strip().lower()

    if disc in ("fdm", "fdm_multilayer") and device == "cpu" and precision == "single":
        raise ValueError("Planner legality error: FDM CPU supports FP64 ('double') only.")
    if disc == "fem" and precision == "single":
        raise ValueError("Planner legality error: FEM/MFEM supports FP64 ('double') only.")
    if disc == "fem" and spec.get("fem_demag") == "fredkin_koehler" and spec.get("fem_airbox") is not None:
        raise ValueError("Planner legality error: Fredkin-Koehler requires body-only mesh without fem_airbox.")

    raw_nx = spec.get("sweep_param_numeric")
    nx = int(round(float(raw_nx))) if raw_nx is not None else 16
    if nx < 4 or nx % 2 != 0:
        raise ValueError(f"Regional interface at x=L/2 requires even nx >= 4, got {nx}.")
    dx = L / nx
    out_dir = Path(os.environ.get("TESTLAB_OUTPUT_DIR") or Path.cwd())

    try:
        import fullmag as fm
    except ImportError as exc:
        raise RuntimeError(
            "Fullmag Python runtime ('fullmag') is unavailable; "
            "synthetic or analytical fallback results are strictly forbidden."
        ) from exc

    checks: list[dict[str, Any]] = []
    record_fidelity_check(
        checks,
        check_id="regional_diffusivity_invariance",
        label="Two-region diffusivity match A1/Ms1 == A2/Ms2 across x=L/2",
        expected=A1 / MS1,
        observed=A2 / MS2,
        passed=abs((A2 / MS2) - (A1 / MS1)) / (A1 / MS1) <= 1.0e-12,
        severity="error",
    )

    is_fem = disc == "fem"
    rt = fm.backend.engine("fem" if is_fem else "fdm").mode(exec_mode).precision(precision)
    rt = rt.gpu(1) if device == "gpu" else rt.cpu()

    rod_geom = fm.Box(size=(L, W, W), name="rod")
    xs = [(i + 0.5) * dx for i in range(nx)]
    runtime_metadata: dict[str, object] = {
        "benchmark_id": "regional-exchange-spatial-convergence",
        "precession_enabled": False,
        "nx": nx,
    }
    pbc_spec: Any = None

    if is_fem:
        fem_demag = str(spec.get("fem_demag") or "poisson_robin").strip().lower()
        raw_airbox = spec.get("fem_airbox") if isinstance(spec.get("fem_airbox"), dict) else None
        hmax_m = min(dx, float(raw_airbox["hmax_nm"]) * 1.0e-9) if raw_airbox and "hmax_nm" in raw_airbox else dx
        if fem_demag != "fredkin_koehler":
            airbox_policy = fm.AirBoxPolicy(
                grading=max(1.05, float(raw_airbox.get("growth_rate", 1.35)) if raw_airbox else 1.35),
                robin_beta_mode="local_dipole" if fem_demag == "poisson_robin" else None,
                shape="bbox",
            )
            runtime_metadata["air_box_policy"] = airbox_policy.to_ir()
            if raw_airbox:
                runtime_metadata["fem_airbox"] = dict(raw_airbox)
        disc_hints = fm.DiscretizationHints(fem=fm.FEM(order=1, maximum_element_size=hmax_m))
        right_half = fm.Box(size=(L / 2.0, W, W), name="rod_right_region").translate((L / 4.0, 0.0, 0.0))
        right_region = fm.ObjectRegion(
            owner_object="rod",
            name="right_half",
            shape=right_half,
            material_overrides=[
                fm.RegionMaterialOverride("Ms", fm.MaterialParameterField.constant(MS2, unit="A/m")),
                fm.RegionMaterialOverride("Aex", fm.MaterialParameterField.constant(A2, unit="J/m")),
            ],
        )
        magnet = fm.Ferromagnet(
            name="rod",
            object_id="rod",
            geometry=rod_geom,
            material=fm.Material(name="rod_left", Ms=MS1, A=A1, alpha=ALPHA),
            m0=fm.init.UniformMagnetization(exact_m_and_h_at(0.0, 0.0)[0]),
            object_regions=(right_region,),
        )
    else:
        rt = rt.precision_policy(
            fm.FdmPrecisionPolicy.SINGLE_STORAGE_FP64_REDUCTION
            if (device == "gpu" and precision == "single")
            else fm.FdmPrecisionPolicy.FULL_DOUBLE
        )
        disc_hints = fm.DiscretizationHints(fdm=fm.FDM(default_cell=(dx, W, W)))
        pbc_spec = fm.FdmPbc((False, True, True), demag="open")
        magnet = fm.Ferromagnet(
            name="rod",
            object_id="rod",
            geometry=rod_geom,
            material=fm.Material(
                name="rod_regional",
                Ms=MS1,
                A=A1,
                alpha=ALPHA,
                Ms_field=[MS1 if x < L / 2.0 else MS2 for x in xs],
                A_field=[A1 if x < L / 2.0 else A2 for x in xs],
            ),
            m0=fm.init.SampledMagnetization([exact_m_and_h_at(x, 0.0)[0] for x in xs]),
        )

    study = fm.TimeEvolution(
        dynamics=fm.LLG(gamma=GAMMA, integrator=integrator, fixed_timestep=DT),
        outputs=[
            fm.SaveScalar("E_ex", every=DT),
            fm.SaveScalar("mx", every=DT),
            fm.SaveScalar("my", every=DT),
            fm.SaveScalar("mz", every=DT),
        ],
    )
    problem = fm.Problem(
        name=f"regional_exchange_nx{nx}",
        magnets=[magnet],
        energy=[fm.Exchange()],
        study=study,
        discretization=disc_hints,
        runtime=rt,
        runtime_metadata=runtime_metadata,
        pbc=pbc_spec,
    )

    result = fm.Simulation(problem).run(until=T_END, output_dir=str(out_dir / f"sim_nx{nx}"))
    if result.status == "not-executable" or not result.steps:
        notes = "; ".join(str(n) for n in getattr(result, "notes", ()))
        raise RuntimeError(
            f"Fullmag native solver runtime unavailable (nx={nx}, status={result.status!r}, notes={notes!r}). "
            "No synthetic fallback is permitted."
        )

    resolved_prec = getattr(result.precision, "value", str(result.precision)).lower()
    if resolved_prec != precision:
        raise RuntimeError(f"Precision fallback detected: requested={precision!r}, resolved={resolved_prec!r}.")

    energies = [float(st.e_ex) for st in result.steps]
    times = [float(st.time) for st in result.steps]
    monotonic_ok = all(e2 <= e1 + 1.0e-10 * abs(e1) for e1, e2 in zip(energies, energies[1:]))
    record_fidelity_check(
        checks,
        check_id="energy_monotonic_decay",
        label="Pure-damping exchange energy monotonically non-increasing",
        expected=True,
        observed=monotonic_ok,
        passed=monotonic_ok,
        severity="error",
    )

    t_final = times[-1]
    e_exact_final = exact_energy(t_final)
    a_exact_final = exact_amplitude(t_final)
    energy_relative = abs(energies[-1] - e_exact_final) / abs(e_exact_final)

    final_m_raw = result.final_magnetization
    if not final_m_raw or len(final_m_raw) < 2:
        raise RuntimeError("Fullmag result missing final_magnetization field vectors.")

    n_pts = len(final_m_raw)
    sample_dx = L / n_pts
    sample_xs = [(i + 0.5) * sample_dx for i in range(n_pts)]
    sample_weights = [sample_dx * W * W for _ in range(n_pts)]
    m_vecs = [(float(v[0]), float(v[1]), float(v[2])) for v in final_m_raw]

    norm_error = max(abs(math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) - 1.0) for v in m_vecs)
    record_fidelity_check(
        checks,
        check_id="magnetization_norm",
        label="Unit magnetization norm constraint | ||m|| - 1 | <= 1e-10",
        expected=1.0e-10,
        observed=norm_error,
        passed=norm_error <= 1.0e-10,
        severity="error",
    )

    num_proj = sum(w * math.cos(K * x) * math.atan2(m[1], m[0]) for w, x, m in zip(sample_weights, sample_xs, m_vecs))
    den_proj = sum(w * math.cos(K * x) ** 2 for w, x in zip(sample_weights, sample_xs))
    amp_final = num_proj / den_proj
    amplitude_relative = abs(amp_final - a_exact_final) / abs(a_exact_final)

    h_sim = _discrete_face_exchange_field(m_vecs, sample_xs, sample_dx)
    h_exact = [exact_m_and_h_at(x, t_final)[1] for x in sample_xs]
    err_num = sum(w * sum((hs[c] - he[c]) ** 2 for c in range(3)) for w, hs, he in zip(sample_weights, h_sim, h_exact))
    err_den = sum(w * sum(he[c] ** 2 for c in range(3)) for w, he in zip(sample_weights, h_exact))
    field_relative_l2 = math.sqrt(err_num / max(err_den, 1.0e-30))

    exact_energies = [exact_energy(t) for t in times]
    save_study_results(
        out_dir=out_dir,
        spec=spec,
        observables={
            "energy_relative": energy_relative,
            "field_relative_l2": field_relative_l2,
            "amplitude_relative": amplitude_relative,
            "nx": float(nx),
            "h_nm": dx * 1.0e9,
            "norm_error": norm_error,
        },
        series={
            "x_label": "t",
            "x_unit": "s",
            "x": times,
            "channels": {
                "e_ex": {"unit": "J", "values": energies},
                "e_ex_exact": {"unit": "J", "values": exact_energies},
            },
        },
        fidelity_checks=checks,
        resolved_spec={
            "engine": "fullmag",
            "discretization": disc,
            "device": device,
            "precision": resolved_prec,
            "execution_mode": getattr(result.mode, "value", exec_mode),
            "integrator": integrator,
            **({"fem_demag": spec.get("fem_demag") or "poisson_robin"} if is_fem else {}),
        },
    )


if __name__ == "__main__":
    main()
`;

type SweepPresetId = "single" | "dt_fs" | "nx_spatial";

const SWEEP_PRESETS: Record<
  SweepPresetId,
  {
    label: string;
    paramName: string | null;
    unit: string | null;
    points: readonly { label: string; value: number }[];
  }
> = {
  single: {
    label: "Pojedynczy punkt (bez sweepu)",
    paramName: null,
    unit: null,
    points: [],
  },
  dt_fs: {
    label: "Zbieżność czasowa Δt: 40 / 20 / 10 fs",
    paramName: "dt",
    unit: "fs",
    points: [
      { label: "40fs", value: 40 },
      { label: "20fs", value: 20 },
      { label: "10fs", value: 10 },
    ],
  },
  nx_spatial: {
    label: "Zbieżność przestrzenna siatki nx: 8 / 16 / 32",
    paramName: "nx",
    unit: "cells",
    points: [
      { label: "nx=8", value: 8 },
      { label: "nx=16", value: 16 },
      { label: "nx=32", value: 32 },
    ],
  },
};

export function StudyWizard(props: StudyWizardProps) {
  const [sourceKind, setSourceKind] = useState<StudySourceKind>("mx3");
  const [stepIdx, setStepIdx] = useState(0);

  // Step 1 fields
  const [scenarioId, setScenarioId] = useState("mx3-anisenergy-study");
  const [title, setTitle] = useState("Anisenergy — parytet MuMax3 vs Fullmag i zbieżność Δt");
  const [goal, setGoal] = useState(
    "Weryfikacja zachowania energii anizotropii (α=1 → α=0) i parytetu MuMax3 względem FDM/FEM.",
  );
  const [studyFamily, setStudyFamily] = useState("anisotropy_energy");
  const [mx3Source, setMx3Source] = useState(PRESET_ANISENERGY_MX3);
  const [studyPy, setStudyPy] = useState("");
  const [includeMumax3Oracle, setIncludeMumax3Oracle] = useState(true);
  const [mumax3IncludeSweep, setMumax3IncludeSweep] = useState(false);
  const [mumax3ForceRerun, setMumax3ForceRerun] = useState(false);

  // Expected assertion criteria
  const [expectedMetricKey, setExpectedMetricKey] = useState("energy_ratio_R");
  const [expectedValue, setExpectedValue] = useState("0");
  const [expectedAtol, setExpectedAtol] = useState("1e-6");
  const [expectedRtol, setExpectedRtol] = useState("0");
  const [expectedUnit, setExpectedUnit] = useState("1");

  // Step 2: Translation state
  const [translation, setTranslation] = useState<Mx3TranslateResponse | null>(null);
  const [translating, setTranslating] = useState(false);
  const [translateError, setTranslateError] = useState<string | null>(null);

  // Step 3: Solver variants, Planner capabilities, Airbox & Sweep
  const [capabilities, setCapabilities] = useState<PlannerCapabilityCell[]>([]);
  const [variants, setVariants] = useState<StudyVariantConfigRecord[]>(createDefaultStudyVariants);
  const [sweepPreset, setSweepPreset] = useState<SweepPresetId>("dt_fs");
  const [airbox, setAirbox] = useState<FemAirboxConfig>({
    padding_factor: 3.0,
    boundary: "poisson_robin",
    hmax_nm: 8.0,
    hmin_nm: 2.0,
    growth_rate: 1.35,
  });
  const [activeScriptVariantId, setActiveScriptVariantId] = useState<string>("fdm-cpu-fp64");
  const [renderedPlan, setRenderedPlan] = useState<RenderVariantsResponse | null>(null);
  const [renderingPlan, setRenderingPlan] = useState(false);
  const planReqSeqRef = useRef(0);

  // Submission state
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);

  const steps = useMemo(() => getWizardSteps(sourceKind), [sourceKind]);
  const currentStep = steps[Math.min(stepIdx, steps.length - 1)]!;

  // Load planner capabilities once
  useEffect(() => {
    void testlabApi
      .getPlannerCapabilities()
      .then(setCapabilities)
      .catch(() => setCapabilities([]));
  }, []);

  const hasEnabledAirboxFem = useMemo(
    () =>
      variants.some(
        (v) =>
          v.enabled &&
          v.spec.discretization === "fem" &&
          v.spec.fem_demag !== "fredkin_koehler",
      ),
    [variants],
  );

  // Sync Airbox parameters into enabled FEM Airbox variants (pure state updaters)
  const updateAirbox = useCallback(
    (patch: Partial<FemAirboxConfig>) => {
      const next: FemAirboxConfig = { ...airbox, ...patch };
      setAirbox(next);
      setVariants((prevVars) =>
        prevVars.map((v) =>
          v.spec.discretization === "fem" && v.spec.fem_demag !== "fredkin_koehler"
            ? {
                ...v,
                spec: {
                  ...v.spec,
                  fem_demag: next.boundary,
                  fem_airbox: next,
                },
              }
            : v,
        ),
      );
    },
    [airbox],
  );

  const runMx3Translation = useCallback(async (): Promise<Mx3TranslateResponse | null> => {
    setTranslating(true);
    setTranslateError(null);
    try {
      const tr = await testlabApi.translateMx3(mx3Source);
      setTranslation(tr);
      setStudyPy(tr.study_py);
      if (tr.extracted_expects.length > 0) {
        const ex = tr.extracted_expects[0]!;
        setExpectedMetricKey(ex.label.replace(/[^a-zA-Z0-9_]+/g, "_"));
        if (ex.expected_value !== null) setExpectedValue(String(ex.expected_value));
        if (ex.tolerance !== null) setExpectedAtol(String(ex.tolerance));
      }
      return tr;
    } catch (err) {
      setTranslateError(err instanceof Error ? err.message : String(err));
      return null;
    } finally {
      setTranslating(false);
    }
  }, [mx3Source]);

  const refreshVariantPlan = useCallback(async () => {
    if (sourceKind === "mx3" && !studyPy.trim()) {
      return;
    }
    const reqSeq = ++planReqSeqRef.current;
    setRenderingPlan(true);
    try {
      const sw = SWEEP_PRESETS[sweepPreset];
      const plan = await testlabApi.renderStudyVariants({
        study_py: studyPy,
        reference_mx3: sourceKind === "mx3" ? mx3Source : null,
        variants,
        include_mumax3_oracle: sourceKind === "mx3" && includeMumax3Oracle,
        mumax3_include_sweep: sourceKind === "mx3" && includeMumax3Oracle && mumax3IncludeSweep,
        mumax3_force_rerun: mumax3ForceRerun,
        sweep_param_name: sw.paramName,
        sweep_param_unit: sw.unit,
        sweep_points: sw.points,
      });
      if (reqSeq === planReqSeqRef.current) {
        setRenderedPlan(plan);
      }
    } catch {
      // Keep last plan preview on transient error.
    } finally {
      if (reqSeq === planReqSeqRef.current) {
        setRenderingPlan(false);
      }
    }
  }, [
    includeMumax3Oracle,
    mumax3ForceRerun,
    mumax3IncludeSweep,
    mx3Source,
    sourceKind,
    studyPy,
    sweepPreset,
    variants,
  ]);

  // Auto-refresh variant preview when entering Variants or Queue step or when parameters change
  useEffect(() => {
    if (currentStep.id === "variants" || currentStep.id === "queue") {
      const timer = setTimeout(() => {
        void refreshVariantPlan();
      }, 180);
      return () => clearTimeout(timer);
    }
    return undefined;
  }, [currentStep.id, refreshVariantPlan]);

  const handleSelectSourceKind = (kind: StudySourceKind) => {
    setSourceKind(kind);
    setStepIdx(0);
    setRenderedPlan(null);
    setTranslateError(null);
    if (kind === "fullmag_python") {
      setIncludeMumax3Oracle(false);
      if (!studyPy.trim() || translation !== null) {
        setStudyPy(PRESET_REGIONAL_EXCHANGE_PY);
      }
      setTranslation(null);
    } else {
      if (studyPy === PRESET_REGIONAL_EXCHANGE_PY) {
        setStudyPy("");
      }
      setTranslation(null);
    }
  };

  const applyPreset = (preset: "anisenergy" | "regional_exchange") => {
    setRenderedPlan(null);
    setTranslateError(null);
    if (preset === "anisenergy") {
      setSourceKind("mx3");
      setScenarioId("mx3-anisenergy-study");
      setTitle("Anisenergy — parytet MuMax3 vs Fullmag i zbieżność Δt");
      setGoal(
        "Weryfikacja zachowania energii anizotropii (α=1 → α=0) i parytetu MuMax3 względem FDM/FEM.",
      );
      setStudyFamily("anisotropy_energy");
      setMx3Source(PRESET_ANISENERGY_MX3);
      setStudyPy("");
      setIncludeMumax3Oracle(true);
      setSweepPreset("dt_fs");
      setExpectedMetricKey("energy_ratio_R");
      setExpectedValue("0");
      setExpectedAtol("1e-6");
      setExpectedRtol("0");
      setExpectedUnit("1");
      setTranslation(null);
    } else {
      setSourceKind("fullmag_python");
      setScenarioId("regional-exchange-study");
      setTitle("Niejednorodna fala wymienna — zbieżność przestrzenna FDM vs FEM");
      setGoal(
        "Porównanie rzędu zbieżności przestrzennej (nx = 8/16/32) względem rozwiązania analitycznego.",
      );
      setStudyFamily("exchange_convergence");
      setStudyPy(PRESET_REGIONAL_EXCHANGE_PY);
      setIncludeMumax3Oracle(false);
      setSweepPreset("nx_spatial");
      setExpectedMetricKey("energy_relative");
      setExpectedValue("0");
      setExpectedAtol("0.03");
      setExpectedRtol("0");
      setExpectedUnit("1");
      setTranslation(null);
      setVariants((prev) =>
        prev.map((v) =>
          v.variant_id === "fem-cpu-robin" || v.variant_id === "fdm-gpu-fp64"
            ? { ...v, enabled: true }
            : v,
        ),
      );
    }
  };

  const handleSelectStep = async (targetIdx: number) => {
    if (translating || submitting) return;
    const targetStep = steps[targetIdx];
    if (!targetStep) return;
    if (sourceKind === "mx3" && targetStep.id !== "source" && !translation) {
      const tr = await runMx3Translation();
      if (!tr) {
        const translateIdx = steps.findIndex((s) => s.id === "translate");
        if (translateIdx !== -1) {
          setStepIdx(translateIdx);
        }
        return;
      }
    }
    setStepIdx(targetIdx);
  };

  const handleNext = async () => {
    const nextIdx = Math.min(steps.length - 1, stepIdx + 1);
    await handleSelectStep(nextIdx);
  };

  const handleBack = () => {
    setStepIdx((prev) => Math.max(0, prev - 1));
  };

  const toggleVariant = (variantId: string) => {
    setVariants((prev) =>
      prev.map((v) => (v.variant_id === variantId ? { ...v, enabled: !v.enabled } : v)),
    );
    setActiveScriptVariantId(variantId);
  };

  const setVariantOverrideScript = (variantId: string, script: string | null) => {
    setVariants((prev) =>
      prev.map((v) => (v.variant_id === variantId ? { ...v, override_script: script } : v)),
    );
  };

  const handleFinish = async (launchCampaign: boolean) => {
    setSubmitting(true);
    setSubmitError(null);
    try {
      const cleanId = scenarioId.trim().toLowerCase().replace(/[^a-z0-9_-]+/g, "-");
      if (!cleanId) {
        throw new Error("Podaj poprawny identyfikator badania (scenario_id).");
      }

      let effectiveStudyPy = studyPy;
      let effectiveDiagnostics = translation?.diagnostics ?? [];
      if (sourceKind === "mx3" && !translation) {
        const tr = await runMx3Translation();
        if (!tr) {
          throw new Error(
            "Translacja skryptu .mx3 nie powiodła się — popraw skrypt przed utworzeniem badania.",
          );
        }
        effectiveStudyPy = tr.study_py;
        effectiveDiagnostics = tr.diagnostics;
      }

      const sw = SWEEP_PRESETS[sweepPreset];
      const plan = await testlabApi.renderStudyVariants({
        study_py: effectiveStudyPy,
        reference_mx3: sourceKind === "mx3" ? mx3Source : null,
        variants,
        include_mumax3_oracle: sourceKind === "mx3" && includeMumax3Oracle,
        mumax3_include_sweep: sourceKind === "mx3" && includeMumax3Oracle && mumax3IncludeSweep,
        mumax3_force_rerun: mumax3ForceRerun,
        sweep_param_name: sw.paramName,
        sweep_param_unit: sw.unit,
        sweep_points: sw.points,
      });
      setRenderedPlan(plan);

      const packageFiles: Record<string, string> = {};
      if (sourceKind === "mx3") {
        packageFiles["reference.mx3"] = mx3Source;
      }
      for (const job of plan.jobs) {
        if (!job.blocked && job.script_filename && job.script_filename !== "scenario.py") {
          packageFiles[job.script_filename] = job.effective_script;
        }
      }

      const expNum = Number(expectedValue);
      const atolNum = Number(expectedAtol);
      const rtolNum = Number(expectedRtol);
      const hasFem = variants.some((v) => v.enabled && v.spec.discretization === "fem");

      const created = await testlabApi.createScenarioDraft({
        scenario_id: cleanId,
        title: title.trim() || cleanId,
        goal: goal.trim() || "Badanie fizyczne FullMagValid v3",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        timeout_s: 600,
        test_level: "physics_validation",
        purposes: ["parity", "convergence", "regression"],
        product_area: hasFem ? "fem" : "fdm",
        evidence_tier: "runtime_solver",
        execution_adapter: "fullmag_solver",
        source_kind: sourceKind,
        study_family: studyFamily,
        default_variants: variants,
        fidelity_diagnostics: effectiveDiagnostics,
        entrypoint_source: effectiveStudyPy,
        package_files: packageFiles,
        steps: [
          {
            step_id: "run_study",
            action: "Wykonaj warianty solverowe (FDM/FEM/MuMax3) i zbierz obserwable oraz serie czasowe.",
          },
        ],
        assertions: [
          {
            assertion_id: "solver_ok",
            step_id: "run_study",
            kind: "solver.completed",
            description: "Wykonanie solvera zakończone zgodnie z żądaną specyfikacją bez cichego fallbacku.",
          },
          {
            assertion_id: expectedMetricKey.trim() || "primary_metric",
            step_id: "run_study",
            kind: "numeric.close",
            actual: {
              artifact: "observables.json",
              field: expectedMetricKey.trim() || "energy_ratio_R",
            },
            reference: {
              field: expectedMetricKey.trim() || "energy_ratio_R",
            },
            expected_value: Number.isFinite(expNum) ? expNum : 0,
            atol: Number.isFinite(atolNum) && atolNum >= 0 ? atolNum : 1e-6,
            rtol: Number.isFinite(rtolNum) && rtolNum >= 0 ? rtolNum : 0,
            unit: expectedUnit.trim() || "1",
            description: `Oczekiwana wartość ${expectedMetricKey} = ${expectedValue} ± ${expectedAtol}`,
          },
        ],
      });

      let campaign: ComparisonCampaignRecord | null = null;
      if (launchCampaign && plan.runnable_simulations > 0) {
        const rev = buildTargetRevisionPayload(props.targetRevision, props.checkouts);
        campaign = await testlabApi.createStudyCampaign(created.scenario_id, {
          version_id: created.latest_version_id,
          title: `${created.title} (${plan.runnable_simulations} symulacji)`,
          target_ref_kind: rev.target_ref_kind,
          target_ref: rev.target_ref,
          target_checkout: rev.target_checkout,
          target_commit: rev.target_commit,
          target_node_id: rev.target_node_id,
          force_rerun: rev.force_rerun,
          include_mumax3_oracle: sourceKind === "mx3" && includeMumax3Oracle,
          mumax3_include_sweep: sourceKind === "mx3" && includeMumax3Oracle && mumax3IncludeSweep,
          mumax3_force_rerun: mumax3ForceRerun,
          baseline_mode:
            sourceKind === "mx3" && includeMumax3Oracle ? "oracle_mumax3" : "baseline_variant",
          variants,
          sweep_param_name: sw.paramName,
          sweep_param_unit: sw.unit,
          sweep_points: sw.points,
        });
      }

      props.onCreated(created, campaign);
    } catch (err) {
      setSubmitError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const activeVariantObj =
    variants.find((v) => v.variant_id === activeScriptVariantId) ??
    variants.find((v) => v.enabled) ??
    variants[0]!;
  const activeRenderedJob = renderedPlan?.jobs.find(
    (j) => j.variant_id === activeVariantObj.variant_id,
  );
  const blockedCells = capabilities.filter((c) => !c.supported);

  return (
    <div className="tl-wizard" data-testid="study-wizard">
      <div className="tl-surface-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 14 }}>
          <div>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <FlaskConical size={16} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
              <h2 className="tl-surface-card__title" style={{ margin: 0 }}>
                Kreator badania fizycznego (Solvery bez UI)
              </h2>
            </div>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 4 }}>
              Dynamiczne drzewo budowy: źródło (.mx3 z MuMax3 Oracle lub Python Fullmag) → warianty
              FDM/FEM/Airbox → kolejkowanie i agregacja wyników.
            </p>
          </div>
          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 11.5, paddingInline: 10 }}
              onClick={() => applyPreset("anisenergy")}
              data-testid="wizard-preset-anisenergy"
            >
              <Sparkles size={12} aria-hidden="true" />
              <span>Wzorzec: anisenergy.mx3</span>
            </button>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 11.5, paddingInline: 10 }}
              onClick={() => applyPreset("regional_exchange")}
              data-testid="wizard-preset-regional"
            >
              <Sparkles size={12} aria-hidden="true" />
              <span>Wzorzec: Regional Exchange (Python)</span>
            </button>
          </div>
        </div>

        {/* Dynamic Accessible Stepper */}
        <nav aria-label="Etapy kreatora badania fizycznego" className="tl-wizard-stepper">
          <ol className="tl-wizard-stepper__list">
            {steps.map((st, idx) => {
              const isCurrent = idx === stepIdx;
              const isDone = idx < stepIdx;
              return (
                <li key={st.id} className="tl-wizard-stepper__item">
                  <button
                    type="button"
                    className={`tl-wizard-step-btn ${isCurrent ? "tl-wizard-step-btn--active" : ""} ${isDone ? "tl-wizard-step-btn--done" : ""}`}
                    aria-current={isCurrent ? "step" : undefined}
                    disabled={translating || submitting}
                    onClick={() => void handleSelectStep(idx)}
                    data-testid={`wizard-step-${st.id}`}
                  >
                    <span className="tl-wizard-step-num">
                      {isDone ? <CheckCircle2 size={13} aria-hidden="true" /> : st.number}
                    </span>
                    <span>{st.shortLabel}</span>
                  </button>
                </li>
              );
            })}
          </ol>
        </nav>

        {submitError ? (
          <div className="tl-alert tl-alert--danger" role="alert" style={{ marginTop: 12 }}>
            {submitError}
          </div>
        ) : null}

        {/* STEP 1: SOURCE & MUMAX3 ORACLE OPTIONS */}
        {currentStep.id === "source" ? (
          <div className="tl-wizard-body" data-testid="wizard-panel-source">
            <fieldset className="tl-fieldset">
              <legend className="tl-fieldset__legend">1. Wybierz źródło definicji problemu</legend>
              <div className="tl-mode-grid">
                <button
                  type="button"
                  className={`tl-mode-tile ${sourceKind === "mx3" ? "tl-mode-tile--selected" : ""}`}
                  data-tone="physics"
                  aria-pressed={sourceKind === "mx3"}
                  onClick={() => handleSelectSourceKind("mx3")}
                  data-testid="wizard-source-mx3"
                >
                  <span className="tl-mode-tile__icon" aria-hidden="true">
                    <Wand2 size={18} />
                  </span>
                  <span>
                    <span className="tl-mode-tile__title">Skrypt MuMax3 (.mx3) — ścieżka 4-etapowa</span>
                    <span className="tl-mode-tile__desc">
                      Edytor <code>.mx3</code> + opcjonalny <strong>MuMax3 Oracle GPU</strong> +
                      auto-translacja na Fullmaga z diagnostyką wierności.
                    </span>
                  </span>
                </button>

                <button
                  type="button"
                  className={`tl-mode-tile ${sourceKind === "fullmag_python" ? "tl-mode-tile--selected" : ""}`}
                  data-tone="ui"
                  aria-pressed={sourceKind === "fullmag_python"}
                  onClick={() => handleSelectSourceKind("fullmag_python")}
                  data-testid="wizard-source-python"
                >
                  <span className="tl-mode-tile__icon" aria-hidden="true">
                    <Code2 size={18} />
                  </span>
                  <span>
                    <span className="tl-mode-tile__title">Skrypt Python Fullmag — ścieżka 3-etapowa</span>
                    <span className="tl-mode-tile__desc">
                      Natywny skrypt <code>study.py</code> w Python DSL Fullmaga — pomija translację
                      i przechodzi prosto do macierzy FDM/FEM.
                    </span>
                  </span>
                </button>
              </div>
            </fieldset>

            {sourceKind === "mx3" ? (
              <fieldset className="tl-fieldset tl-fieldset--oracle" data-testid="wizard-mumax3-options">
                <legend className="tl-fieldset__legend">
                  Symulacja referencyjna MuMax3 Oracle (CUDA GPU)
                </legend>
                <div className="tl-checkbox-grid">
                  <label className="tl-check-card">
                    <input
                      type="checkbox"
                      checked={includeMumax3Oracle}
                      onChange={(e) => setIncludeMumax3Oracle(e.target.checked)}
                      data-testid="wizard-opt-mumax3-oracle"
                    />
                    <span>
                      <strong>Uruchom referencyjną symulację w MuMax3</strong>
                      <small>
                        Uruchamia skrypt <code>reference.mx3</code> bezpośrednio w MuMax3 (CUDA FP32),
                        normalizuje <code>table.txt</code> i ustawia jako baseline parytetu.
                      </small>
                    </span>
                  </label>
                  <label className="tl-check-card">
                    <input
                      type="checkbox"
                      checked={mumax3IncludeSweep}
                      disabled={!includeMumax3Oracle}
                      onChange={(e) => setMumax3IncludeSweep(e.target.checked)}
                    />
                    <span>
                      <strong>Uruchom MuMax3 dla wszystkich punktów sweepu</strong>
                      <small>
                        Generuje referencję MuMax3 dla każdego kroku Δt / nx (zamiast tylko punktu
                        bazowego).
                      </small>
                    </span>
                  </label>
                  <label className="tl-check-card">
                    <input
                      type="checkbox"
                      checked={mumax3ForceRerun}
                      disabled={!includeMumax3Oracle}
                      onChange={(e) => setMumax3ForceRerun(e.target.checked)}
                    />
                    <span>
                      <strong>Wymuś przeliczenie MuMax3 (pomiń cache po hashu .mx3)</strong>
                      <small>
                        Domyślnie wynik MuMax3 jest reużywany między commitami Fullmaga dopóki skrypt
                        <code>.mx3</code> się nie zmieni.
                      </small>
                    </span>
                  </label>
                </div>
              </fieldset>
            ) : null}

            <div className="tl-form-grid">
              <div className="tl-field">
                <label className="tl-label" htmlFor="wiz-id">
                  Identyfikator badania (scenario_id)
                </label>
                <input
                  id="wiz-id"
                  className="tl-input tl-input--mono"
                  value={scenarioId}
                  onChange={(e) => setScenarioId(e.target.value)}
                />
              </div>
              <div className="tl-field">
                <label className="tl-label" htmlFor="wiz-family">
                  Rodzina badania (grupowanie w katalogu)
                </label>
                <select
                  id="wiz-family"
                  className="tl-select"
                  value={studyFamily}
                  onChange={(e) => setStudyFamily(e.target.value)}
                >
                  <option value="anisotropy_energy">Anizotropia i zachowanie energii</option>
                  <option value="exchange_convergence">Wymiana i zbieżność przestrzenna</option>
                  <option value="mumax_parity">Parytet MuMax3 / Fullmag</option>
                  <option value="demag_fem">Demagnetyzacja i FEM / Airbox</option>
                  <option value="dynamics_llg">Dynamika LLG i relaksacja</option>
                </select>
              </div>
              <div className="tl-field tl-field--full">
                <label className="tl-label" htmlFor="wiz-title">
                  Tytuł badania fizycznego
                </label>
                <input
                  id="wiz-title"
                  className="tl-input"
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                />
              </div>
              <div className="tl-field tl-field--full">
                <label className="tl-label" htmlFor="wiz-goal">
                  Cel naukowy i kryterium poprawności
                </label>
                <input
                  id="wiz-goal"
                  className="tl-input"
                  value={goal}
                  onChange={(e) => setGoal(e.target.value)}
                />
              </div>
            </div>

            <div className="tl-field" style={{ marginTop: 12 }}>
              <label className="tl-label" htmlFor="wiz-code-source">
                {sourceKind === "mx3"
                  ? "Edytor skryptu MuMax3 (reference.mx3)"
                  : "Edytor skryptu Python Fullmag (scenario.py)"}
              </label>
              <textarea
                id="wiz-code-source"
                className="tl-textarea tl-code-editor"
                rows={13}
                spellCheck={false}
                value={sourceKind === "mx3" ? mx3Source : studyPy}
                onChange={(e) => {
                  if (sourceKind === "mx3") {
                    setMx3Source(e.target.value);
                    setTranslation(null);
                    setStudyPy("");
                  } else {
                    setStudyPy(e.target.value);
                  }
                }}
              />
            </div>

            <fieldset className="tl-fieldset" style={{ marginTop: 12 }}>
              <legend className="tl-fieldset__legend">Główne oczekiwane kryterium liczbowe</legend>
              <div className="tl-form-grid tl-form-grid--5">
                <div className="tl-field">
                  <label className="tl-label" htmlFor="wiz-mkey">Obserwabla (pole)</label>
                  <input
                    id="wiz-mkey"
                    className="tl-input tl-input--mono"
                    value={expectedMetricKey}
                    onChange={(e) => setExpectedMetricKey(e.target.value)}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="wiz-mexp">Wartość oczekiwana</label>
                  <input
                    id="wiz-mexp"
                    className="tl-input tl-input--mono"
                    value={expectedValue}
                    onChange={(e) => setExpectedValue(e.target.value)}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="wiz-matol">atol</label>
                  <input
                    id="wiz-matol"
                    className="tl-input tl-input--mono"
                    value={expectedAtol}
                    onChange={(e) => setExpectedAtol(e.target.value)}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="wiz-mrtol">rtol</label>
                  <input
                    id="wiz-mrtol"
                    className="tl-input tl-input--mono"
                    value={expectedRtol}
                    onChange={(e) => setExpectedRtol(e.target.value)}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="wiz-munit">Jednostka SI</label>
                  <input
                    id="wiz-munit"
                    className="tl-input tl-input--mono"
                    value={expectedUnit}
                    onChange={(e) => setExpectedUnit(e.target.value)}
                  />
                </div>
              </div>
            </fieldset>
          </div>
        ) : null}

        {/* STEP 2 (MuMax3 path only): TRANSLATION & FIDELITY DIAGNOSTICS */}
        {currentStep.id === "translate" ? (
          <div className="tl-wizard-body" data-testid="wizard-panel-translate">
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8, marginBottom: 10 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <span className="tl-pill tl-pill--solver">
                  Etapów wykrytych: {translation?.stages_detected ?? "—"}
                </span>
                {translation?.detected_grid ? (
                  <span className="tl-pill tl-pill--mono">
                    Siatka: {translation.detected_grid.join("×")}
                  </span>
                ) : null}
                {translation ? (
                  <span
                    className={`tl-pill ${
                      translation.diagnostics.length > 0 ? "tl-pill--warn" : "tl-pill--ok"
                    }`}
                  >
                    {translation.diagnostics.length > 0
                      ? `Wykryto ${translation.diagnostics.length} mutacje międzyetapowe (naprawione w study.py)`
                      : "Czysta translacja 1:1"}
                  </span>
                ) : null}
              </div>
              <button
                type="button"
                className="fm-button fm-button--secondary"
                disabled={translating}
                onClick={() => void runMx3Translation()}
              >
                <RefreshCw size={13} className={translating ? "tl-spin" : undefined} aria-hidden="true" />
                <span>{translating ? "Konwertowanie…" : "Przelicz translację .mx3 → Fullmag"}</span>
              </button>
            </div>

            {translateError ? (
              <div className="tl-alert tl-alert--danger" role="alert">
                {translateError}
              </div>
            ) : null}

            {translation && translation.diagnostics.length > 0 ? (
              <div className="tl-fidelity-banner tl-fidelity-banner--warn" data-testid="wizard-fidelity-diagnostics">
                <div style={{ display: "flex", alignItems: "center", gap: 8, fontWeight: 600 }}>
                  <AlertTriangle size={15} aria-hidden="true" />
                  <span>
                    Diagnostyka wierności eksperymentu (importer.py / emitter.py:722)
                  </span>
                </div>
                <ul className="tl-fidelity-list">
                  {translation.diagnostics.map((d, idx) => (
                    <li key={`${d.line}-${d.symbol}-${idx}`}>
                      <strong>Linia {d.line}</strong> (<code>{d.symbol}</code>): {d.message}
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}

            <div className="tl-split-editor">
              <div className="tl-field">
                <label className="tl-label" htmlFor="wiz-tr-mx3">
                  Oryginał MuMax3 (<code>reference.mx3</code>)
                </label>
                <textarea
                  id="wiz-tr-mx3"
                  className="tl-textarea tl-code-editor"
                  rows={18}
                  spellCheck={false}
                  value={mx3Source}
                  onChange={(e) => setMx3Source(e.target.value)}
                />
              </div>
              <div className="tl-field">
                <label className="tl-label" htmlFor="wiz-tr-py">
                  Wygenerowany skrypt Fullmag (<code>scenario.py</code> — pełna edycja)
                </label>
                <textarea
                  id="wiz-tr-py"
                  className="tl-textarea tl-code-editor"
                  rows={18}
                  spellCheck={false}
                  value={studyPy}
                  onChange={(e) => setStudyPy(e.target.value)}
                />
              </div>
            </div>
          </div>
        ) : null}

        {/* STEP 3: PLANNER MATRIX, FEM AIRBOX, SWEEP & PER-VARIANT OVERRIDE SCRIPTS */}
        {currentStep.id === "variants" ? (
          <div className="tl-wizard-body" data-testid="wizard-panel-variants">
            <div className="tl-wizard-summary-strip">
              <span className="tl-pill tl-pill--solver" data-testid="wizard-sim-counter">
                <Layers size={12} aria-hidden="true" />
                Zaplanowano symulacji:{" "}
                <strong>{renderedPlan?.runnable_simulations ?? variants.filter((v) => v.enabled).length}</strong>
              </span>
              {sourceKind === "mx3" && includeMumax3Oracle ? (
                <span className="tl-pill tl-pill--warn">MuMax3 Oracle aktywny</span>
              ) : null}
              {hasEnabledAirboxFem ? (
                <span className="tl-pill tl-pill--ui">
                  <Box size={12} aria-hidden="true" />
                  FEM + Airbox aktywny
                </span>
              ) : null}
              {renderingPlan ? <span className="tl-pill">Przeliczanie planera…</span> : null}
            </div>

            <fieldset className="tl-fieldset">
              <legend className="tl-fieldset__legend">
                Macierz realizacji solverów (FDM / FEM · CPU / GPU · FP32 / FP64)
              </legend>
              <div className="tl-variant-grid">
                {variants.map((v) => {
                  const isFem = v.spec.discretization === "fem";
                  return (
                    <label
                      key={v.variant_id}
                      className={`tl-variant-card ${v.enabled ? "tl-variant-card--active" : ""}`}
                      data-testid={`wizard-variant-${v.variant_id}`}
                    >
                      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                        <input
                          type="checkbox"
                          checked={v.enabled}
                          onChange={() => toggleVariant(v.variant_id)}
                        />
                        <strong style={{ fontSize: 12.5 }}>{v.label}</strong>
                      </div>
                      <div style={{ display: "flex", flexWrap: "wrap", gap: 4, marginTop: 6 }}>
                        <span className="tl-pill tl-pill--mono">
                          {(v.spec.discretization ?? "fdm").toUpperCase()}
                        </span>
                        <span className="tl-pill tl-pill--mono">{v.spec.device.toUpperCase()}</span>
                        <span className="tl-pill tl-pill--mono">
                          {v.spec.precision === "single" ? "FP32" : "FP64"}
                        </span>
                        {isFem && v.spec.fem_demag ? (
                          <span className="tl-pill">{v.spec.fem_demag}</span>
                        ) : null}
                        {v.override_script ? (
                          <span className="tl-pill tl-pill--warn">User Override</span>
                        ) : null}
                      </div>
                    </label>
                  );
                })}
              </div>

              {blockedCells.length > 0 ? (
                <div className="tl-locked-cells" data-testid="wizard-locked-capabilities">
                  <span className="tl-label" style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                    <Lock size={12} aria-hidden="true" />
                    Kombinacje zablokowane przez planner (brak cichego fallbacku):
                  </span>
                  <div className="tl-locked-cells__grid">
                    {blockedCells.map((cell) => (
                      <div key={cell.cell_id} className="tl-locked-cell" title={cell.reason}>
                        <strong>{cell.label}</strong>
                        <span>{cell.reason}</span>
                      </div>
                    ))}
                  </div>
                </div>
              ) : null}
            </fieldset>

            {/* Convergence Sweep Selector */}
            <fieldset className="tl-fieldset" style={{ marginTop: 12 }}>
              <legend className="tl-fieldset__legend">Sweep zbieżności (Δt lub zagęszczenie siatki h)</legend>
              <div className="tl-sweep-row">
                {(Object.keys(SWEEP_PRESETS) as SweepPresetId[]).map((pid) => (
                  <label key={pid} className="tl-radio-pill">
                    <input
                      type="radio"
                      name="wizard-sweep"
                      checked={sweepPreset === pid}
                      onChange={() => setSweepPreset(pid)}
                      data-testid={`wizard-sweep-${pid}`}
                    />
                    <span>{SWEEP_PRESETS[pid].label}</span>
                  </label>
                ))}
              </div>
            </fieldset>

            {/* Dynamic FEM Airbox & Gmsh panel (shown ONLY when FEM Poisson-Robin/Dirichlet is enabled) */}
            {hasEnabledAirboxFem ? (
              <fieldset className="tl-fieldset tl-fieldset--fem" style={{ marginTop: 12 }} data-testid="wizard-fem-airbox-panel">
                <legend className="tl-fieldset__legend">
                  Konfiguracja FEM Airbox i siatki Gmsh (aktualizuje skrypt FEM na żywo)
                </legend>
                <div className="tl-form-grid tl-form-grid--5">
                  <div className="tl-field">
                    <label className="tl-label" htmlFor="wiz-ab-bound">Warunek brzegowy</label>
                    <select
                      id="wiz-ab-bound"
                      className="tl-select"
                      value={airbox.boundary}
                      onChange={(e) =>
                        updateAirbox({
                          boundary: e.target.value as FemAirboxConfig["boundary"],
                        })
                      }
                    >
                      <option value="poisson_robin">Poisson-Robin (MFEM)</option>
                      <option value="poisson_dirichlet">Poisson-Dirichlet (MFEM)</option>
                    </select>
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor="wiz-ab-pad">Airbox padding (× rozmiar)</label>
                    <input
                      id="wiz-ab-pad"
                      type="number"
                      step="0.5"
                      min="1.5"
                      max="10"
                      className="tl-input tl-input--mono"
                      value={airbox.padding_factor}
                      onChange={(e) => updateAirbox({ padding_factor: Number(e.target.value) || 3 })}
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor="wiz-ab-hmax">Gmsh h_max (nm)</label>
                    <input
                      id="wiz-ab-hmax"
                      type="number"
                      step="0.5"
                      min="0.5"
                      className="tl-input tl-input--mono"
                      value={airbox.hmax_nm}
                      onChange={(e) => updateAirbox({ hmax_nm: Number(e.target.value) || 8 })}
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor="wiz-ab-hmin">Gmsh h_min (nm)</label>
                    <input
                      id="wiz-ab-hmin"
                      type="number"
                      step="0.5"
                      min="0.2"
                      className="tl-input tl-input--mono"
                      value={airbox.hmin_nm ?? 2}
                      onChange={(e) => updateAirbox({ hmin_nm: Number(e.target.value) || 2 })}
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor="wiz-ab-grow">Growth rate</label>
                    <input
                      id="wiz-ab-grow"
                      type="number"
                      step="0.05"
                      min="1.05"
                      max="2.5"
                      className="tl-input tl-input--mono"
                      value={airbox.growth_rate}
                      onChange={(e) => updateAirbox({ growth_rate: Number(e.target.value) || 1.35 })}
                    />
                  </div>
                </div>
              </fieldset>
            ) : null}

            {/* Per-variant auto-generated & user-editable script editor */}
            <fieldset className="tl-fieldset" style={{ marginTop: 12 }}>
              <legend className="tl-fieldset__legend">
                Podgląd i edycja wygenerowanych skryptów wariantów (FDM / FEM)
              </legend>
              <div className="tl-variant-script-tabs" role="tablist" aria-label="Skrypty wariantów">
                {variants
                  .filter((v) => v.enabled)
                  .map((v) => (
                    <button
                      key={v.variant_id}
                      type="button"
                      role="tab"
                      aria-selected={activeVariantObj.variant_id === v.variant_id}
                      className="tl-center-tab"
                      onClick={() => setActiveScriptVariantId(v.variant_id)}
                    >
                      <Cpu size={12} aria-hidden="true" />
                      <span>{v.label}</span>
                      {v.override_script ? (
                        <span className="tl-pill tl-pill--warn" style={{ fontSize: 10 }}>
                          Override
                        </span>
                      ) : null}
                    </button>
                  ))}
              </div>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", margin: "8px 0 6px" }}>
                <span style={{ fontSize: 11.5, color: "var(--fm-text-secondary)" }}>
                  Plik: <code>{activeRenderedJob?.script_filename ?? `variants/${activeVariantObj.variant_id}.py`}</code> · Tryb:{" "}
                  <strong>
                    {activeVariantObj.override_script
                      ? "User Override (edytowany ręcznie)"
                      : "Auto-generowany (live)"}
                  </strong>
                </span>
                {activeVariantObj.override_script ? (
                  <button
                    type="button"
                    className="fm-button fm-button--ghost"
                    style={{ fontSize: 11, paddingInline: 8, minHeight: 24 }}
                    onClick={() => setVariantOverrideScript(activeVariantObj.variant_id, null)}
                  >
                    <RotateCcw size={11} aria-hidden="true" />
                    <span>Przywróć auto-generowany</span>
                  </button>
                ) : null}
              </div>
              <textarea
                className="tl-textarea tl-code-editor"
                rows={12}
                spellCheck={false}
                aria-label={`Skrypt wariantu ${activeVariantObj.label}`}
                value={
                  activeVariantObj.override_script ??
                  activeRenderedJob?.effective_script ??
                  studyPy
                }
                onChange={(e) => setVariantOverrideScript(activeVariantObj.variant_id, e.target.value)}
                data-testid="wizard-variant-script-editor"
              />
            </fieldset>
          </div>
        ) : null}

        {/* STEP 4: PLANNED QUEUE, WORKER ROUTING & LAUNCH */}
        {currentStep.id === "queue" ? (
          <div className="tl-wizard-body" data-testid="wizard-panel-queue">
            <div className="tl-card-meta-grid" style={{ marginTop: 0, marginBottom: 14 }}>
              <div className="tl-fact-tile">
                <span className="tl-fact-tile__label">Symulacje do zakolejkowania</span>
                <span className="tl-fact-tile__value" style={{ fontSize: 20 }}>
                  {renderedPlan?.runnable_simulations ?? 0}
                </span>
              </div>
              <div className="tl-fact-tile">
                <span className="tl-fact-tile__label">Zablokowane przez planner</span>
                <span className="tl-fact-tile__value" style={{ fontSize: 20 }}>
                  {renderedPlan?.blocked_simulations ?? 0}
                </span>
              </div>
              <div className="tl-fact-tile">
                <span className="tl-fact-tile__label">Rewizja docelowa Fullmag</span>
                <span className="tl-fact-tile__value" style={{ fontFamily: "var(--fm-font-mono)" }}>
                  {props.targetRevision.kind === "commit_sha"
                    ? props.targetRevision.commitSha.slice(0, 10) || "SHA"
                    : props.targetRevision.refName || "origin/master"}
                </span>
              </div>
              <div className="tl-fact-tile">
                <span className="tl-fact-tile__label">Dystrybucja na workery</span>
                <span className="tl-fact-tile__value">
                  {renderedPlan?.worker_summary.length ?? 0} grup(y)
                </span>
              </div>
            </div>

            {renderedPlan && renderedPlan.worker_summary.length > 0 ? (
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8, marginBottom: 12 }}>
                {renderedPlan.worker_summary.map((ws) => (
                  <span key={`${ws.environment_id}-${ws.worker_hint}`} className="tl-pill">
                    <Server size={12} aria-hidden="true" />
                    <span>
                      {ws.worker_hint}: <strong>{ws.job_count}</strong> zadań
                    </span>
                  </span>
                ))}
              </div>
            ) : null}

            <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Lista zaplanowanych symulacji">
              <table className="tl-table">
                <thead>
                  <tr>
                    <th scope="col">#</th>
                    <th scope="col">Wariant / Punkt</th>
                    <th scope="col">Silnik &amp; Precyzja</th>
                    <th scope="col">Skrypt</th>
                    <th scope="col">Worker / Środowisko</th>
                    <th scope="col">Polityka cache</th>
                  </tr>
                </thead>
                <tbody>
                  {(renderedPlan?.jobs ?? []).map((job) => (
                    <tr key={job.node_id} style={{ opacity: job.blocked ? 0.55 : 1 }}>
                      <td className="tl-mono">{job.job_index}</td>
                      <td>
                        <strong>{job.label}</strong>
                        {job.blocked ? (
                          <div style={{ fontSize: 11, color: "var(--fm-danger-text, #f38ba8)" }}>
                            Zablokowane: {job.block_reason}
                          </div>
                        ) : null}
                      </td>
                      <td>
                        <span className="tl-pill tl-pill--mono">
                          {job.spec.engine === "mumax3"
                            ? "MuMax3 CUDA FP32"
                            : `${(job.spec.discretization ?? "fdm").toUpperCase()} ${job.spec.device.toUpperCase()} ${job.spec.precision === "single" ? "FP32" : "FP64"}`}
                        </span>
                      </td>
                      <td>
                        <code style={{ fontSize: 11 }}>{job.script_filename}</code>{" "}
                        {job.script_source === "user_override" ? (
                          <span className="tl-pill tl-pill--warn">Override</span>
                        ) : null}
                      </td>
                      <td style={{ fontSize: 11.5 }}>{job.preferred_worker_hint}</td>
                      <td style={{ fontSize: 11, color: "var(--fm-text-secondary)" }}>
                        {job.cache_policy}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        ) : null}

        {/* Wizard Footer Navigation */}
        <div className="tl-wizard-footer">
          <button type="button" className="fm-button fm-button--ghost" onClick={props.onCancel}>
            Anuluj
          </button>
          <div style={{ display: "flex", gap: 8 }}>
            {stepIdx > 0 ? (
              <button type="button" className="fm-button fm-button--secondary" onClick={handleBack}>
                <ArrowLeft size={14} aria-hidden="true" />
                <span>Wstecz</span>
              </button>
            ) : null}
            {stepIdx < steps.length - 1 ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                disabled={translating}
                onClick={() => void handleNext()}
                data-testid="wizard-next-btn"
              >
                <span>{translating ? "Translacja…" : "Dalej"}</span>
                <ArrowRight size={14} aria-hidden="true" />
              </button>
            ) : (
              <>
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  disabled={submitting}
                  onClick={() => void handleFinish(false)}
                  data-testid="wizard-save-only-btn"
                >
                  <Save size={14} aria-hidden="true" />
                  <span>Zapisz bez uruchamiania</span>
                </button>
                <button
                  type="button"
                  className="fm-button fm-button--primary"
                  disabled={submitting || (renderedPlan?.runnable_simulations ?? 0) === 0}
                  onClick={() => void handleFinish(true)}
                  data-testid="wizard-launch-campaign-btn"
                >
                  <Play size={14} aria-hidden="true" />
                  <span>
                    {submitting
                      ? "Tworzenie kolejki…"
                      : `Zapisz badanie i uruchom kolejkę (${renderedPlan?.runnable_simulations ?? 0})`}
                  </span>
                </button>
              </>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
