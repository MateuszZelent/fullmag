import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  Box,
  CheckCircle2,
  Code2,
  Columns2,
  Cpu,
  FileCode2,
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
import {
  createDefaultStudyVariants,
  getWizardSteps,
  resolveComparePairSelection,
  resolveWizardSourceSwitch,
} from "../model/v3Helpers";
import { FullmagCodeEditor } from "./FullmagCodeEditor";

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

const PRESET_ANISENERGY_PY = `"""Uniaxial Anisotropy Energy Conservation (canonical Fullmag Python DSL).

Matches MuMax3 anisenergy.mx3 (32 x 32 x 1, 4 nm cells):
- Stage 1: m = (1, 0, 0.1), alpha = 1.0, run 1 ns
- Stage 2: reset m = (1, 0, 0.1), alpha = 0.0, run 1 ns
"""

import fullmag as fm

DT = 20.0e-15

study = fm.study("anisenergy_study")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(128.0e-9, 128.0e-9, 4.0e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(4.0e-9, 4.0e-9, 4.0e-9)

film = study.geometry(fm.Box(128.0e-9, 128.0e-9, 4.0e-9), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.Ku1 = 500.0e3
film.anisU = (0.0, 0.0, 1.0)
film.alpha = 1.0
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.1))

study.exchange()
study.disable_demag()
study.solver(integrator="rk4", fix_dt=DT)

study.save("E_total", every=20.0e-12)
study.save("E_ani", every=20.0e-12)
study.save("m", every=20.0e-12)

study.stages.add_run(1.0e-9, stage_id="stage_1_damped")

film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.1))
film.alpha = 0.0
study.stages.add_run(1.0e-9, stage_id="stage_2_undamped")
`;

const PRESET_REGIONAL_EXCHANGE_PY = `"""Regional Exchange Spatial Convergence (FDM & FEM vs Exact Analytical Decay).

Matches \`scripts/benchmarks/regional_fdm_fem_convergence.py\`:
- Two-region rod: L = 64 nm, cross-section W x W = 4 nm x 4 nm, Neumann x, periodic y/z
- Left half  (x < L/2):  Ms1 = 800 kA/m,  A1 = 13 pJ/m
- Right half (x >= L/2): Ms2 = 1600 kA/m, A2 = 26 pJ/m (equal diffusivity D)
- Pure-damping analytical decay: a(t) = 0.2 * exp(-D * k^2 * t), k = 2*pi/L
- Analytical observables evaluation lives in companion \`observables.py\`.
"""

from math import cos, pi, sin

import fullmag as fm

L = 64.0e-9
W = 4.0e-9
NX = 16
DX = L / NX

MS1, A1 = 800.0e3, 13.0e-12
MS2, A2 = 1_600.0e3, 26.0e-12
ALPHA = 0.5
GAMMA = 2.211e5
DT = 10.0e-15
STEPS = 100
T_END = DT * STEPS
K = 2.0 * pi / L
A0 = 0.2

study = fm.study("regional_exchange_spatial_convergence")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(L, W, W),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(DX, W, W)
study.pbc(x=False, y=True, z=True, demag="open")

rod = study.geometry(fm.Box(L, W, W), name="rod")
rod.Ms = MS1
rod.Aex = A1
rod.alpha = ALPHA
rod.m = fm.init.SampledMagnetization(
    [(cos(A0 * cos(K * (i + 0.5) * DX)), sin(A0 * cos(K * (i + 0.5) * DX)), 0.0) for i in range(NX)]
)

right_half = rod.add_region(
    "right_half",
    fm.Box(L / 2.0, W, W).translate((L / 4.0, 0.0, 0.0)),
)
right_half.material.Ms = MS2
right_half.material.Aex = A2

study.exchange()
study.disable_demag()
study.solver(gamma=GAMMA, integrator="rk4", fix_dt=DT)
study.save("E_ex", every=DT)
study.save("m", every=DT)

study.stages.add_run(T_END, stage_id="exchange_decay")
`;

const PRESET_REGIONAL_EXCHANGE_OBSERVABLES_PY = `"""Analytical observables evaluator for Regional Exchange Spatial Convergence."""

from math import atan2, cos, exp, pi, sin, sqrt

MU0 = 4.0e-7 * pi


def _read_float(ctx: dict | None, name: str, default: float) -> float:
    if isinstance(ctx, dict) and name in ctx:
        try:
            return float(ctx[name])
        except (TypeError, ValueError):
            pass
    return default


def compute_observables(results: list[dict], script_globals: dict | None = None) -> dict:
    length = _read_float(script_globals, "L", 64.0e-9)
    width = _read_float(script_globals, "W", 4.0e-9)
    ms1 = _read_float(script_globals, "MS1", 800.0e3)
    a1 = _read_float(script_globals, "A1", 13.0e-12)
    ms2 = _read_float(script_globals, "MS2", 1_600.0e3)
    a2 = _read_float(script_globals, "A2", 26.0e-12)
    alpha = _read_float(script_globals, "ALPHA", 0.5)
    gamma = _read_float(script_globals, "GAMMA", 2.211e5)
    a0 = _read_float(script_globals, "A0", 0.2)
    k = 2.0 * pi / length
    diffusivity = alpha * gamma / (1.0 + alpha * alpha) * 2.0 * a1 / (MU0 * ms1)

    def exact_amp(t_s: float) -> float:
        return a0 * exp(-diffusivity * k * k * t_s)

    def exact_en(t_s: float) -> float:
        amp = exact_amp(t_s)
        return width * width * length / 4.0 * (a1 + a2) * amp * amp * k * k

    res = results[-1]["result"]
    steps = results[-1]["steps"]
    times = [float(st.time) for st in steps]
    energies = [float(st.e_ex) for st in steps]
    t_final = times[-1]
    e_exact = exact_en(t_final)
    a_exact = exact_amp(t_final)
    energy_relative = abs(energies[-1] - e_exact) / abs(e_exact)

    m_raw = list(getattr(res, "final_magnetization", ()) or ())
    nx = int(round(_read_float(script_globals, "NX", float(max(len(m_raw), 16)))))
    dx = length / max(nx, 1)
    n_pts = max(len(m_raw), 1)
    sample_dx = length / n_pts
    xs = [(i + 0.5) * sample_dx for i in range(n_pts)]
    m_vecs = [(float(v[0]), float(v[1]), float(v[2])) for v in m_raw]

    amplitude_relative = 0.0
    field_relative_l2 = 0.0
    norm_error = 0.0
    if len(m_vecs) >= 2:
        norm_error = max(abs(sqrt(v[0] ** 2 + v[1] ** 2 + v[2] ** 2) - 1.0) for v in m_vecs)
        num = sum(cos(k * x) * atan2(m[1], m[0]) for x, m in zip(xs, m_vecs))
        den = sum(cos(k * x) ** 2 for x in xs)
        amp_final = num / max(den, 1.0e-30)
        amplitude_relative = abs(amp_final - a_exact) / abs(a_exact)

        a_vals = [a1 if x < length / 2.0 else a2 for x in xs]
        ms_vals = [ms1 if x < length / 2.0 else ms2 for x in xs]
        faces = [2.0 * a_vals[i] * a_vals[i + 1] / (a_vals[i] + a_vals[i + 1]) for i in range(len(xs) - 1)]
        pref_exact = 2.0 * a1 / (MU0 * ms1)
        err_num, err_den = 0.0, 0.0
        for i, (x, m) in enumerate(zip(xs, m_vecs)):
            acc = [0.0, 0.0, 0.0]
            if i > 0:
                for c in range(3):
                    acc[c] += faces[i - 1] * (m_vecs[i - 1][c] - m[c])
            if i + 1 < len(xs):
                for c in range(3):
                    acc[c] += faces[i] * (m_vecs[i + 1][c] - m[c])
            scale = 2.0 / (sample_dx * sample_dx * MU0 * ms_vals[i])
            hs = (scale * acc[0], scale * acc[1], scale * acc[2])
            ck, sk = cos(k * x), sin(k * x)
            th = a_exact * ck
            ct, st_v = cos(th), sin(th)
            c1, c2 = -a_exact * k * k * ck, -a_exact * a_exact * k * k * sk * sk
            he = (pref_exact * (-c1 * st_v + c2 * ct), pref_exact * (c1 * ct + c2 * st_v), 0.0)
            err_num += sum((hs[c] - he[c]) ** 2 for c in range(3))
            err_den += sum(he[c] ** 2 for c in range(3))
        field_relative_l2 = sqrt(err_num / max(err_den, 1.0e-30))

    return {
        "observables": {
            "energy_relative": energy_relative,
            "field_relative_l2": field_relative_l2,
            "amplitude_relative": amplitude_relative,
            "nx": nx,
            "dx_nm": dx * 1.0e9,
            "e_ex_final": energies[-1],
            "e_ex_exact_final": e_exact,
            "norm_error": norm_error,
        },
        "series": {
            "x_label": "t",
            "x_unit": "s",
            "x": times,
            "channels": {
                "e_ex": {"unit": "J", "values": energies},
                "e_ex_exact": {"unit": "J", "values": [exact_en(t) for t in times]},
            },
        },
    }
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
  const [observablesPy, setObservablesPy] = useState("");
  const [showStep1CompareMx3, setShowStep1CompareMx3] = useState(false);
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
  const [wizardScriptViewMode, setWizardScriptViewMode] = useState<"single" | "compare">("single");
  const [wizardCompareLeft, setWizardCompareLeft] = useState<string>("");
  const [wizardCompareRight, setWizardCompareRight] = useState<string>("");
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
    const next = resolveWizardSourceSwitch({
      nextKind: kind,
      currentMx3Source: mx3Source,
      currentStudyPy: studyPy,
      defaultPythonStarter: PRESET_ANISENERGY_PY,
      defaultMx3Starter: PRESET_ANISENERGY_MX3,
    });
    setSourceKind(next.sourceKind);
    setMx3Source(next.mx3Source);
    setStudyPy(next.studyPy);
    setIncludeMumax3Oracle(next.includeMumax3Oracle);
    setStepIdx(0);
    setRenderedPlan(null);
    setTranslateError(null);
    if (next.sourceKind === "mx3") {
      setShowStep1CompareMx3(false);
    }
  };

  const applyPreset = (preset: "anisenergy" | "regional_exchange") => {
    setRenderedPlan(null);
    setTranslateError(null);
    setShowStep1CompareMx3(false);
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
      setObservablesPy("");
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
      setObservablesPy(PRESET_REGIONAL_EXCHANGE_OBSERVABLES_PY);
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
      if (sourceKind === "mx3" && mx3Source.trim()) {
        packageFiles["reference.mx3"] = mx3Source;
      }
      if (observablesPy.trim()) {
        packageFiles["observables.py"] = observablesPy;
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

  const wizardCompareSources = useMemo(() => {
    const items: Array<{
      readonly key: string;
      readonly label: string;
      readonly kind: "mx3" | "base_py" | "variant";
      readonly variant: StudyVariantConfigRecord | null;
    }> = [];
    if (sourceKind === "mx3" && mx3Source.trim().length > 0) {
      items.push({
        key: "__mumax3_oracle__",
        label: includeMumax3Oracle ? "MuMax3 Oracle (.mx3)" : "Oryginał MuMax3 (.mx3)",
        kind: "mx3",
        variant: null,
      });
    }
    for (const v of variants) {
      if (v.enabled) {
        items.push({
          key: v.variant_id,
          label: v.label,
          kind: "variant",
          variant: v,
        });
      }
    }
    if (studyPy.trim().length > 0) {
      items.push({
        key: "__base_study__",
        label: "Bazowy Fullmag (scenario.py)",
        kind: "base_py",
        variant: null,
      });
    }
    return items;
  }, [sourceKind, mx3Source, includeMumax3Oracle, studyPy, variants]);

  const wizardComparePair = resolveComparePairSelection(
    wizardCompareSources,
    wizardCompareLeft,
    wizardCompareRight,
    sourceKind === "mx3" && mx3Source.trim().length > 0
      ? "__mumax3_oracle__"
      : (variants.find((v) => v.enabled)?.variant_id ?? "__base_study__"),
  );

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
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  flexWrap: "wrap",
                  gap: 8,
                  marginBottom: 6,
                }}
              >
                <label className="tl-label" htmlFor="wiz-code-source" style={{ margin: 0 }}>
                  {sourceKind === "mx3"
                    ? "Edytor skryptu MuMax3 (reference.mx3)"
                    : showStep1CompareMx3 && mx3Source.trim().length > 0
                      ? "Porównanie obok siebie: MuMax3 (reference.mx3) ↔ Python Fullmag (scenario.py)"
                      : "Edytor skryptu Python Fullmag (scenario.py)"}
                </label>
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                  {observablesPy.trim().length > 0 ? (
                    <span className="tl-pill tl-pill--mono" title="Analityczna ewaluacja obserwabli jest rozdzielona do osobnego pliku observables.py">
                      + observables.py (ewaluacja)
                    </span>
                  ) : null}
                  {sourceKind === "fullmag_python" && mx3Source.trim().length > 0 ? (
                    <>
                      <button
                        type="button"
                        className="fm-button fm-button--secondary"
                        style={{ fontSize: 11.5, minHeight: 26, paddingInline: 9 }}
                        onClick={() => setShowStep1CompareMx3((prev) => !prev)}
                        data-testid="wizard-step1-compare-mx3-btn"
                      >
                        <Columns2 size={12} aria-hidden="true" />
                        <span>
                          {showStep1CompareMx3
                            ? "Ukryj podgląd .mx3"
                            : "Porównaj z .mx3 obok siebie"}
                        </span>
                      </button>
                      <button
                        type="button"
                        className="fm-button fm-button--ghost"
                        style={{ fontSize: 11.5, minHeight: 26, paddingInline: 9 }}
                        onClick={() => handleSelectSourceKind("mx3")}
                        data-testid="wizard-return-mx3-btn"
                      >
                        <Wand2 size={12} aria-hidden="true" />
                        <span>Wróć do trybu MuMax3 (.mx3)</span>
                      </button>
                    </>
                  ) : null}
                </div>
              </div>

              {sourceKind === "fullmag_python" && showStep1CompareMx3 && mx3Source.trim().length > 0 ? (
                <div className="tl-split-editor" data-testid="wizard-step1-split-editor">
                  <div className="tl-field">
                    <span className="tl-label">
                      Zachowany skrypt MuMax3 (<code>reference.mx3</code>)
                    </span>
                    <FullmagCodeEditor
                      id="wiz-step1-mx3-compare"
                      language="mx3"
                      fileLabel="reference.mx3"
                      ariaLabel="Zachowany skrypt MuMax3 (reference.mx3)"
                      minHeight={290}
                      maxHeight={500}
                      value={mx3Source}
                      onChange={(nextVal) => {
                        setMx3Source(nextVal);
                        setTranslation(null);
                      }}
                      testId="wizard-step1-mx3-editor"
                    />
                  </div>
                  <div className="tl-field">
                    <span className="tl-label">
                      Skrypt Python Fullmag (<code>scenario.py</code>)
                    </span>
                    <FullmagCodeEditor
                      id="wiz-code-source"
                      language="python"
                      fileLabel="scenario.py"
                      ariaLabel="Edytor skryptu Python Fullmag (scenario.py)"
                      minHeight={290}
                      maxHeight={500}
                      value={studyPy}
                      onChange={setStudyPy}
                      testId="wizard-source-editor"
                    />
                  </div>
                </div>
              ) : (
                <FullmagCodeEditor
                  id="wiz-code-source"
                  language={sourceKind === "mx3" ? "mx3" : "python"}
                  fileLabel={sourceKind === "mx3" ? "reference.mx3" : "scenario.py"}
                  ariaLabel={
                    sourceKind === "mx3"
                      ? "Edytor skryptu MuMax3 (reference.mx3)"
                      : "Edytor skryptu Python Fullmag (scenario.py)"
                  }
                  minHeight={290}
                  maxHeight={500}
                  value={sourceKind === "mx3" ? mx3Source : studyPy}
                  onChange={(nextVal) => {
                    if (sourceKind === "mx3") {
                      setMx3Source(nextVal);
                      setTranslation(null);
                    } else {
                      setStudyPy(nextVal);
                    }
                  }}
                  testId="wizard-source-editor"
                />
              )}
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
                <FullmagCodeEditor
                  id="wiz-tr-mx3"
                  language="mx3"
                  fileLabel="reference.mx3"
                  ariaLabel="Oryginał MuMax3 (reference.mx3)"
                  minHeight={360}
                  maxHeight={560}
                  value={mx3Source}
                  onChange={setMx3Source}
                  testId="wizard-tr-mx3-editor"
                />
              </div>
              <div className="tl-field">
                <label className="tl-label" htmlFor="wiz-tr-py">
                  Wygenerowany skrypt Fullmag (<code>scenario.py</code> — pełna edycja)
                </label>
                <FullmagCodeEditor
                  id="wiz-tr-py"
                  language="python"
                  fileLabel="scenario.py"
                  ariaLabel="Wygenerowany skrypt Fullmag (scenario.py)"
                  minHeight={360}
                  maxHeight={560}
                  value={studyPy}
                  onChange={setStudyPy}
                  testId="wizard-tr-py-editor"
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
                      step="any"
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
                      step="any"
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
                      step="any"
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
                      step="any"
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

            {/* Per-variant auto-generated & user-editable script editor + side-by-side compare */}
            <fieldset className="tl-fieldset" style={{ marginTop: 12 }}>
              <legend className="tl-fieldset__legend">
                Podgląd, porównanie i edycja wygenerowanych skryptów (FDM / FEM / MuMax3)
              </legend>
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  flexWrap: "wrap",
                  gap: 8,
                  marginBottom: 8,
                }}
              >
                {wizardCompareSources.length >= 2 ? (
                  <div className="tl-segmented" role="group" aria-label="Tryb podglądu skryptów kreatora">
                    <button
                      type="button"
                      className="tl-segmented__btn"
                      aria-pressed={wizardScriptViewMode === "single"}
                      onClick={() => setWizardScriptViewMode("single")}
                      data-testid="wizard-variants-single-btn"
                    >
                      <FileCode2 size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                      Pojedynczy skrypt
                    </button>
                    <button
                      type="button"
                      className="tl-segmented__btn"
                      aria-pressed={wizardScriptViewMode === "compare"}
                      onClick={() => setWizardScriptViewMode("compare")}
                      data-testid="wizard-variants-compare-btn"
                    >
                      <Columns2 size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                      Porównaj obok siebie
                    </button>
                  </div>
                ) : (
                  <span />
                )}
              </div>

              {wizardScriptViewMode === "compare" && wizardCompareSources.length >= 2 ? (
                <div className="tl-split-editor" data-testid="wizard-variants-split-editor">
                  {(
                    [
                      {
                        side: "left" as const,
                        selectedKey: wizardComparePair.leftKey,
                        onSelect: setWizardCompareLeft,
                        selectTestId: "wizard-compare-left-select",
                        editorTestId: "wizard-compare-left-editor",
                        paneLabel: "Lewy skrypt",
                      },
                      {
                        side: "right" as const,
                        selectedKey: wizardComparePair.rightKey,
                        onSelect: setWizardCompareRight,
                        selectTestId: "wizard-compare-right-select",
                        editorTestId: "wizard-compare-right-editor",
                        paneLabel: "Prawy skrypt",
                      },
                    ] as const
                  ).map((pane) => {
                    const entry =
                      wizardCompareSources.find((src) => src.key === pane.selectedKey) ??
                      wizardCompareSources[0] ??
                      null;
                    const job =
                      entry?.kind === "mx3"
                        ? renderedPlan?.jobs.find((j) => j.spec.engine === "mumax3")
                        : entry?.variant
                          ? renderedPlan?.jobs.find((j) => j.variant_id === entry.variant!.variant_id)
                          : null;
                    return (
                      <div key={pane.side} className="tl-field">
                        <div className="tl-split-pane-header">
                          <select
                            className="tl-select tl-input--mono"
                            aria-label={`Wybierz ${pane.paneLabel.toLowerCase()} do porównania`}
                            value={entry?.key ?? ""}
                            onChange={(e) => pane.onSelect(e.target.value)}
                            data-testid={pane.selectTestId}
                          >
                            {wizardCompareSources.map((src) => (
                              <option key={src.key} value={src.key}>
                                {src.label}
                              </option>
                            ))}
                          </select>
                          {entry?.variant?.override_script ? (
                            <button
                              type="button"
                              className="fm-button fm-button--ghost"
                              style={{ fontSize: 11, paddingInline: 8, minHeight: 24, flex: "none", whiteSpace: "nowrap" }}
                              onClick={() => setVariantOverrideScript(entry.variant!.variant_id, null)}
                            >
                              <RotateCcw size={11} aria-hidden="true" />
                              <span>Przywróć auto</span>
                            </button>
                          ) : null}
                        </div>
                        {entry?.kind === "mx3" ? (
                          <FullmagCodeEditor
                            language="mx3"
                            fileLabel={job?.script_filename ?? "reference.mx3"}
                            readOnly
                            ariaLabel={`${pane.paneLabel}: ${entry.label}`}
                            minHeight={300}
                            maxHeight={520}
                            value={job?.effective_script ?? mx3Source}
                            testId={pane.editorTestId}
                          />
                        ) : entry?.kind === "base_py" ? (
                          <FullmagCodeEditor
                            language="python"
                            fileLabel="scenario.py"
                            readOnly
                            ariaLabel={`${pane.paneLabel}: ${entry.label}`}
                            minHeight={300}
                            maxHeight={520}
                            value={studyPy}
                            testId={pane.editorTestId}
                          />
                        ) : entry?.variant ? (
                          <FullmagCodeEditor
                            language="python"
                            fileLabel={job?.script_filename ?? `variants/${entry.variant.variant_id}.py`}
                            statusBadge={entry.variant.override_script ? "User Override" : null}
                            ariaLabel={`${pane.paneLabel}: ${entry.label}`}
                            minHeight={300}
                            maxHeight={520}
                            value={entry.variant.override_script ?? job?.effective_script ?? studyPy}
                            onChange={(nextVal) => setVariantOverrideScript(entry.variant!.variant_id, nextVal)}
                            testId={pane.editorTestId}
                          />
                        ) : null}
                      </div>
                    );
                  })}
                </div>
              ) : (
                <>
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
                  <FullmagCodeEditor
                    language="python"
                    fileLabel={activeRenderedJob?.script_filename ?? `variants/${activeVariantObj.variant_id}.py`}
                    statusBadge={activeVariantObj.override_script ? "User Override" : null}
                    ariaLabel={`Skrypt wariantu ${activeVariantObj.label}`}
                    minHeight={300}
                    maxHeight={520}
                    value={
                      activeVariantObj.override_script ??
                      activeRenderedJob?.effective_script ??
                      studyPy
                    }
                    onChange={(nextVal) => setVariantOverrideScript(activeVariantObj.variant_id, nextVal)}
                    testId="wizard-variant-script-editor"
                  />
                </>
              )}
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
