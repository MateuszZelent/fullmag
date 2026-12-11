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
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Server,
  Sparkles,
  Trash2,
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
  appendWizardOraclePreset,
  autoAirboxIssue,
  buildAssertionsFromWizardCriteria,
  createFemPreviewRequest,
  createDefaultStudyVariants,
  DEFAULT_STUDY_AIRBOX,
  getWizardSteps,
  createMx3TranslationScope,
  presentFemPreview,
  replaceWizardMx3Criteria,
  wizardCriterionIssue,
  resolveComparePairSelection,
  resolveWizardSourceSwitch,
  watchFemPreview,
  type FemPreviewResult,
  type WizardCriterionDraft,
} from "../model/v3Helpers";
import { FullmagCodeEditor } from "./FullmagCodeEditor";
import { Mx3ExpectReview } from "./Mx3ExpectReview";
import { formatPolishCount } from "../model/studyStudioModel";

export interface StudyWizardProps {
  readonly targetRevision: TargetRevisionSelection;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly onCancel: () => void;
  readonly onCreated: (
    scenario: ScenarioDetailRecord,
    campaign: ComparisonCampaignRecord | null,
  ) => void;
}

const STARTER_CLEAN_MX3 = `// Wklej swój skrypt MuMax3 (.mx3) — przykład minimalnej relaksacji:
SetGridsize(16, 16, 1)
SetCellsize(4e-9, 4e-9, 4e-9)

Msat = 800e3
Aex = 13e-12
alpha = 0.5
B_ext = vector(0.05, 0, 0)
m = uniform(0.8, 0.6, 0)

Relax()
Save(m)
`;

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

const PRESET_REGIONAL_EXCHANGE_PY = `"""Spatial errors of a two-material pure-damping rod against its continuum solution.

The public FEM path uses lumped-moment P1 exchange. The separate native CPU
benchmark in scripts/benchmarks/regional_fdm_fem_convergence.py uses consistent mass.
"""

from math import cos, pi, sin

import fullmag as fm

MU0 = 4.0e-7 * pi
L = 64.0e-9
W = 4.0e-9
NX = 32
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
study.device("auto", precision="double")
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
rod.m = (1, 0, 0)

right_half = rod.add_region(
    "right_half",
    fm.Box(L / 2.0, W, W).translate((L / 4.0, 0.0, 0.0)),
    realization_policy="conformal",
)
right_half.material_transition(kind="sharp")
right_half.material.Ms = MS2
right_half.material.Aex = A2

study.exchange()
study.disable_demag()
study.solver(gamma=GAMMA, integrator="rk4", fix_dt=DT)

# The variant renderer has installed the selected discretization and FEM mesh here.
authored_mesh = None
if study.to_problem().runtime.backend_target == fm.BackendTarget.FEM:
    domain_asset = study.to_ir()["geometry_assets"]["fem_domain_mesh_asset"]
    authored_mesh = domain_asset["mesh"]
    if not authored_mesh:
        raise ValueError("Regional FEM initialization requires the realized inline domain topology")
    initial_x = [node[0] + L / 2.0 for node in authored_mesh["nodes"]]
else:
    initial_x = [(i + 0.5) * DX for i in range(NX)]

rod.m = fm.init.SampledMagnetization([
    (cos(A0 * cos(K * x)), sin(A0 * cos(K * x)), 0.0) for x in initial_x
])
study.save("E_ex", every=DT)
study.save("H_ex", every=T_END)
study.stages.add_relax(
    stage_id="exchange_decay",
    algorithm="llg_overdamped",
    relax_alpha=ALPHA,
    solver="rk4",
    dt=DT,
    stop=fm.RelaxStop(torque_tolerance_apm=None, energy_tolerance_j=None,
                      max_steps=STEPS, max_physical_time_s=T_END),
)
`;

const PRESET_REGIONAL_EXCHANGE_OBSERVABLES_PY = `"""Evaluate the regional exchange Study using native fields and its executed topology."""

import json
from math import cos, exp, isclose, sin
from pathlib import Path

import numpy as np


FINEST_LIMITS = {"energy_relative": 0.03, "field_relative_l2": 0.05, "amplitude_relative": 0.01}


def exact_amplitude(t_s: float, parameters: dict) -> float:
    alpha, gamma, aex, mu0, ms = (
        parameters[name] for name in ("ALPHA", "GAMMA", "A1", "MU0", "MS1")
    )
    diffusivity = alpha * gamma / (1.0 + alpha * alpha) * 2.0 * aex / (mu0 * ms)
    return parameters["A0"] * exp(-diffusivity * parameters["K"]**2 * t_s)


def exact_energy(t_s: float, parameters: dict) -> float:
    width, length, a1, a2, k = (parameters[name] for name in ("W", "L", "A1", "A2", "K"))
    a = exact_amplitude(t_s, parameters)
    return width * width * length / 4.0 * (a1 + a2) * a * a * k * k


def _fem_quadrature(mesh, parts, ms_by_cell, a_by_cell, parameters):
    """Lump each magnetic Tet4's physical volume onto its four P1 nodes."""
    L, W, MS1, MS2, A1, A2 = (
        parameters[name] for name in ("L", "W", "MS1", "MS2", "A1", "A2")
    )
    nodes = np.asarray(mesh["nodes"], dtype=float)
    cells = mesh["cells"]
    count = len(cells["types"])
    if (nodes.ndim != 2 or nodes.shape[1] != 3 or not np.isfinite(nodes).all()
            or not count or cells["types"] != ["tet4"] * count
            or cells["offsets"] != list(range(0, 4 * count + 1, 4))):
        raise ValueError("Regional FEM measurement requires a finite P1 Tet4 mesh")
    tets = np.asarray(cells["nodes"])
    if (tets.shape != (4 * count,) or not np.issubdtype(tets.dtype, np.integer)
            or tets.min() < 0 or tets.max() >= len(nodes)):
        raise ValueError("Invalid FEM cell connectivity")
    tets = tets.reshape(-1, 4)
    magnetic = np.zeros(count, dtype=bool)
    for part in parts:
        if part["role"] != "magnetic_object":
            continue
        selector = part["element_selector"]
        if selector["kind"] == "element_marker_set":
            markers = mesh["element_markers"]
            if len(markers) != count or not selector["markers"]:
                raise ValueError("Invalid magnetic element markers")
            magnetic |= np.isin(markers, selector["markers"])
        elif selector["kind"] == "element_range":
            start, length = selector["start"], selector["count"]
            if not (0 <= start < count and 0 < length <= count - start):
                raise ValueError("Invalid magnetic element range")
            magnetic[start:start + length] = True
        else:
            raise ValueError("Unknown selector for magnetic elements")
    if not magnetic.any():
        raise ValueError("Missing magnetic FEM cells")
    active = tets[magnetic]
    coords = nodes[active]
    volumes = np.abs(np.linalg.det(coords[:, 1:] - coords[:, :1])) / 6.0
    if not np.all(np.isfinite(volumes) & (volumes > 0)):
        raise ValueError("Invalid magnetic tetrahedron volume")
    x = coords[:, :, 0]
    if np.any((x.min(axis=1) < -1e-15) & (x.max(axis=1) > 1e-15)):
        raise ValueError("Magnetic cells cross the sharp material interface")
    left = x.mean(axis=1) < 0
    for field, values in ((ms_by_cell, (MS1, MS2)), (a_by_cell, (A1, A2))):
        coefficients = np.asarray(field)
        if coefficients.shape != (count,) or not np.allclose(
            coefficients[magnetic], np.where(left, *values), rtol=1e-12, atol=0
        ):
            raise ValueError("Executed FEM coefficients differ from the sharp material halves")
    for half in (left, ~left):
        if not isclose(float(volumes[half].sum()), W * W * L / 2, rel_tol=1e-6):
            raise ValueError("Magnetic half-volume does not match the rod")
    weights = np.zeros(len(nodes))
    np.add.at(weights, active.ravel(), np.repeat(volumes / 4.0, 4))
    return nodes[:, 0] + L / 2.0, weights


def _vectors(frame, quantity, step, time_s, layout, metadata):
    """Read the named native frame with its unit, step, mesh and producing execution."""
    if (frame["observable"] != quantity or frame["unit"] != {"m": "1", "H_ex": "A/m"}[quantity]
            or frame["step"] != step or not isclose(frame["time"], time_s, rel_tol=1e-12, abs_tol=1e-25)):
        raise ValueError(f"{quantity} frame has the wrong quantity, unit, step or time")
    if any(frame["layout"].get(key) != value for key, value in layout.items()):
        raise ValueError(f"{quantity} frame layout differs from the executed plan")
    provenance = frame["provenance"]
    if (provenance["problem_name"] != metadata["problem_name"]
            or provenance["execution_engine"] != metadata["execution_provenance"]["execution_engine"]
            or provenance["build_identity"] != metadata["build_identity"]
            or provenance.get("source_hash") != metadata.get("source_hash")):
        raise ValueError(f"{quantity} frame provenance differs from the executed plan")
    values = np.asarray(frame["values"], dtype=float)
    if quantity == "H_ex":
        if frame["component_count"] != 3 or frame["component_order"] != "xyz":
            raise ValueError("Exchange field is not an xyz vector")
        if values.ndim == 1 and values.size % 3 == 0:
            values = values.reshape(-1, 3)
    if values.ndim != 2 or values.shape[1] != 3 or not np.isfinite(values).all():
        raise ValueError(f"{quantity} has invalid native vector values")
    return values


def _field_errors(x, weights, m, h, time_s, parameters):
    K, A1, MU0, MS1 = (parameters[name] for name in ("K", "A1", "MU0", "MS1"))
    if len(x) != len(weights) or m.shape != (len(x), 3) or h.shape != m.shape:
        raise ValueError("Magnetization, exchange field and mesh sample counts differ")
    active = weights > 0
    x, weights, m, h = x[active], weights[active], m[active], h[active]
    a = exact_amplitude(time_s, parameters)
    ck, sk = np.cos(K * x), np.sin(K * x)
    theta = a * ck
    em = np.column_stack((np.cos(theta), np.sin(theta), np.zeros_like(theta)))
    tangent = np.column_stack((-em[:, 1], em[:, 0], np.zeros_like(theta)))
    h_exact = 2 * A1 / (MU0 * MS1) * (
        (-a * K**2 * ck)[:, None] * tangent - (a * K * sk)[:, None]**2 * em
    )
    fit = np.dot(weights * ck, np.arctan2(m[:, 1], m[:, 0])) / np.dot(weights, ck**2)
    error = np.sum(weights[:, None] * (h - h_exact)**2)
    scale = np.sum(weights[:, None] * h_exact**2)
    return float(fit), float(np.sqrt(error / scale)), float(np.max(abs(np.linalg.norm(m, axis=1) - 1)))


def _finest_checks(nx, errors):
    if nx != 32:
        return []
    return [
        {"check_id": f"finest_{key}", "label": f"NX=32 {key} <= {limit}",
         "expected": limit, "observed": errors[key], "passed": errors[key] <= limit, "severity": "error"}
        for key, limit in FINEST_LIMITS.items()
    ]


def compute_observables(results: list[dict], script_globals: dict) -> dict:
    # Read the executed variant's grid and physical parameters, including swept NX.
    L, W, NX, DX = (script_globals[name] for name in ("L", "W", "NX", "DX"))
    MS1, A1, MS2, A2 = (script_globals[name] for name in ("MS1", "A1", "MS2", "A2"))
    ALPHA, GAMMA, DT, STEPS, T_END, K, A0 = (
        script_globals[name] for name in ("ALPHA", "GAMMA", "DT", "STEPS", "T_END", "K", "A0")
    )


    stage = results[-1]
    result = stage["result"]
    steps = stage["steps"]
    times = [float(st.time) for st in steps]
    energies = [float(st.e_ex) for st in steps]
    accepted = [int(st.step) for st in steps]
    if (not accepted or accepted != list(range(accepted[0], STEPS + 1)) or accepted[0] not in (0, 1)
            or any(not isclose(t, n * DT, rel_tol=1e-12, abs_tol=1e-25) for n, t in zip(accepted, times))
            or not np.isfinite(energies).all()):
        raise ValueError("Expected 100 accepted fixed physical RK4 steps at 10 fs")
    root = Path(result.output_dir)
    def read(name):
        return json.loads((root / name).read_text(encoding="utf-8"))

    metadata = read("metadata.json")
    plan = metadata["execution_plan"]["backend_plan"]
    layout = metadata["artifact_layout"]
    backend = layout["backend"]
    native = stage.get("provenance", {})
    stored_run = metadata.get("problem_meta", {}).get("runtime_metadata", {}).get("resolved_output_storage", {}).get("run_id")
    if (native.get("backend") is not None and native["backend"] != backend
            or native.get("run_id") and stored_run and native["run_id"] != stored_run):
        raise ValueError("Result provenance differs from the native artifact directory")
    if (metadata["problem_name"] != "regional_exchange_spatial_convergence"
            or plan["kind"] != backend or plan["relaxation"]["algorithm"] != "llg_overdamped"
            or plan["integrator"] != "rk4" or plan["enable_demag"] or not plan["enable_exchange"]
            or not isclose(plan["material"]["damping"], ALPHA, rel_tol=1e-12)
            or not isclose(plan["gyromagnetic_ratio"], GAMMA, rel_tol=1e-12)
            or metadata["pbc"]["axes"] != ["open", "periodic", "periodic"]):
        raise RuntimeError("Executed plan differs from the exchange-only pure-damping RK4 study")
    final = read("m_final.json")
    initial = _vectors(read("m_initial.json"), "m", 0, 0.0, layout, metadata)
    m = _vectors(final, "m", STEPS, T_END, layout, metadata)
    h = _vectors(read(f"fields/H_ex/step_{STEPS:06d}.json"), "H_ex", STEPS, T_END, layout, metadata)
    if backend == "fem":
        mesh = plan["mesh"]
        if (authored_mesh is None or any(mesh[key] != authored_mesh[key] for key in ("cells", "element_markers"))
                or np.shape(mesh["nodes"]) != np.shape(authored_mesh["nodes"])
                or not np.allclose(mesh["nodes"], authored_mesh["nodes"], rtol=2e-14, atol=1e-24)
                or metadata["mesh"]["topology_fingerprint"] != layout["topology_fingerprint"]
                or plan.get("use_consistent_mass") is True):
            raise ValueError("Executed FEM topology or exchange mass differs from authored geometry")
        boundary_axes = {pair["axis_hint"] for pair in mesh["periodic_boundary_pairs"]}
        node_pairs = {pair["pair_id"] for pair in mesh["periodic_node_pairs"]}
        if boundary_axes != {"y", "z"} or node_pairs != {p["pair_id"] for p in mesh["periodic_boundary_pairs"]}:
            raise ValueError("Executed FEM mesh lacks both transverse periodic constraints")
        x, weights = _fem_quadrature(mesh, plan["mesh_parts"], plan["ms_element_field"], plan["a_element_field"], script_globals)
        if final["layout"]["field_semantics"]["active_node_mask"] != (weights > 0).tolist():
            raise ValueError("Magnetization support differs from the magnetic FEM cells")
    elif backend == "fdm":
        origin, cell_size = layout["origin_m"], layout["cell_size"]
        if (layout["grid_cells"] != [NX, 1, 1] or not np.allclose(cell_size, [DX, W, W], rtol=1e-12, atol=0)
                or not isclose(origin[0], -L / 2.0, abs_tol=1e-15)
                or layout["active_cell_count"] != NX):
            raise ValueError("Executed FDM grid differs from the rod")
        x = origin[0] + L / 2.0 + (np.arange(NX) + 0.5) * cell_size[0]
        weights = np.full(NX, np.prod(cell_size))
        for key, values in (("ms_field", (MS1, MS2)), ("a_field", (A1, A2))):
            coefficients = np.asarray(plan["material"][key])
            if coefficients.shape != (NX,) or not np.allclose(coefficients, np.where(x < L / 2, *values), rtol=1e-12, atol=0):
                raise ValueError(f"Executed FDM {key} differs from the sharp material halves")
    else:
        raise ValueError(f"Unsupported regional exchange backend {backend!r}")
    active = weights > 0
    theta0 = A0 * np.cos(K * x[active])
    expected_initial = np.column_stack((np.cos(theta0), np.sin(theta0), np.zeros_like(theta0)))
    if initial.shape != (len(x), 3) or not np.allclose(initial[active], expected_initial, atol=1e-13, rtol=0):
        raise ValueError("Native initial state does not match the analytic rod on the executed nodes")
    fitted_amplitude, field_relative_l2, norm_error = _field_errors(x, weights, m, h, T_END, script_globals)
    a_exact = exact_amplitude(T_END, script_globals)
    e_exact = exact_energy(T_END, script_globals)
    errors = {
        "energy_relative": abs(energies[-1] - e_exact) / abs(e_exact),
        "field_relative_l2": field_relative_l2,
        "amplitude_relative": abs(fitted_amplitude - a_exact) / abs(a_exact),
    }

    monotonic_ok = all(e2 <= e1 + 1.0e-10 * abs(e1) for e1, e2 in zip(energies, energies[1:]))
    fidelity_checks = [
        {
            "check_id": "energy_monotonic_decay",
            "label": "Pure-damping exchange energy monotonically non-increasing",
            "expected": True,
            "observed": monotonic_ok,
            "passed": monotonic_ok,
            "severity": "error",
        },
        {
            "check_id": "magnetization_norm",
            "label": "Unit magnetization norm constraint | ||m|| - 1 | <= 1e-10",
            "expected": 1.0e-10,
            "observed": norm_error,
            "passed": norm_error <= 1.0e-10,
            "severity": "error",
        },
    ] + _finest_checks(NX, errors)

    return {
        "observables": {
            **errors,
            "amplitude_fitted": fitted_amplitude,
            "amplitude_exact": a_exact,
            "nx": NX,
            "h_nm": DX * 1.0e9,
            "dx_nm": DX * 1.0e9,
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
                "e_ex_exact": {"unit": "J", "values": [exact_energy(t, script_globals) for t in times]},
            },
        },
        "fidelity_checks": fidelity_checks,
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

const DEFAULT_REGIONAL_EXCHANGE_CRITERIA: readonly WizardCriterionDraft[] = [
  {
    id: "energy_relative",
    metricKey: "energy_relative",
    expectedValue: "0",
    atol: "0.03",
    rtol: "0",
    unit: "1",
    description: "Względny błąd energii wymiennej względem rozwiązania analitycznego <= 0.03",
  },
  {
    id: "field_relative_l2",
    metricKey: "field_relative_l2",
    expectedValue: "0",
    atol: "0.05",
    rtol: "0",
    unit: "1",
    description: "Względny błąd L2 pola wymiennego H_ex względem rozwiązania analitycznego <= 0.05",
  },
  {
    id: "amplitude_relative",
    metricKey: "amplitude_relative",
    expectedValue: "0",
    atol: "0.01",
    rtol: "0",
    unit: "1",
    description: "Względny błąd amplitudy fali spinowej względem rozwiązania analitycznego <= 0.01",
  },
];

export function StudyWizard(props: StudyWizardProps) {
  const [sourceKind, setSourceKind] = useState<StudySourceKind>("mx3");
  const [stepIdx, setStepIdx] = useState(0);

  // Step 1 fields — clean starter (user can load canonical presets with 1 click)
  const [scenarioId, setScenarioId] = useState("");
  const [title, setTitle] = useState("");
  const [goal, setGoal] = useState("");
  const [studyFamily, setStudyFamily] = useState("mumax_parity");
  const [mx3Source, setMx3Source] = useState(STARTER_CLEAN_MX3);
  const [studyPy, setStudyPy] = useState("");
  const [observablesPy, setObservablesPy] = useState("");
  const [showStep1CompareMx3, setShowStep1CompareMx3] = useState(false);
  const [includeMumax3Oracle, setIncludeMumax3Oracle] = useState(true);
  const [mumax3IncludeSweep, setMumax3IncludeSweep] = useState(false);
  const [mumax3ForceRerun, setMumax3ForceRerun] = useState(false);

  // Expected assertion criteria (supports multiple expect() / expectv() entries and MuMax3 Oracle)
  const [criteria, setCriteria] = useState<WizardCriterionDraft[]>(() =>
    appendWizardOraclePreset([], "m_average", STARTER_CLEAN_MX3),
  );

  const showCriterionSource = sourceKind === "mx3" || criteria.some((row) => row.mode === "oracle_mumax3");

  // Step 2: Translation state
  const [translation, setTranslation] = useState<Mx3TranslateResponse | null>(null);
  const [translating, setTranslating] = useState(false);
  const [translationScope] = useState(createMx3TranslationScope);
  useEffect(() => () => translationScope.invalidate(), [translationScope]);
  const [translateError, setTranslateError] = useState<string | null>(null);
  const [translateRightView, setTranslateRightView] = useState<"fdm" | "fem">("fdm");
  const [femPreviewResult, setFemPreviewResult] = useState<FemPreviewResult | null>(null);

  // Step 3: Solver variants, Planner capabilities, Airbox & Sweep
  const [capabilities, setCapabilities] = useState<PlannerCapabilityCell[]>([]);
  const [variants, setVariants] = useState<StudyVariantConfigRecord[]>(createDefaultStudyVariants);
  const [sweepPreset, setSweepPreset] = useState<SweepPresetId>("single");
  const [airbox, setAirbox] = useState<FemAirboxConfig>(DEFAULT_STUDY_AIRBOX);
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
  const airboxIssue = hasEnabledAirboxFem ? autoAirboxIssue(airbox) : null;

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

  const runMx3Translation = useCallback(async (current = translationScope.begin()): Promise<Mx3TranslateResponse | null> => {
    setTranslating(true);
    setTranslateError(null);
    try {
      const tr = await testlabApi.translateMx3(mx3Source);
      if (!current()) return null;
      setTranslation(tr);
      setStudyPy(tr.study_py);
      setCriteria(prev => replaceWizardMx3Criteria(prev, tr.extracted_expects));
      return tr;
    } catch (err) {
      if (current()) setTranslateError(err instanceof Error ? err.message : String(err));
      return null;
    } finally {
      if (current()) setTranslating(false);
    }
  }, [mx3Source, translationScope]);

  const refreshVariantPlan = useCallback(async () => {
    const reqSeq = ++planReqSeqRef.current;
    if (airboxIssue || (sourceKind === "mx3" && !studyPy.trim())) {
      setRenderedPlan(null);
      setRenderingPlan(false);
      return;
    }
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
    airboxIssue,
    includeMumax3Oracle,
    mumax3ForceRerun,
    mumax3IncludeSweep,
    mx3Source,
    sourceKind,
    studyPy,
    sweepPreset,
    variants,
  ]);

  const femPreviewRequest = useMemo(() => (
    currentStep.id === "translate" && translateRightView === "fem"
      ? createFemPreviewRequest(studyPy, sourceKind === "mx3" ? mx3Source : null, airbox, translation)
      : null
  ), [currentStep.id, translateRightView, studyPy, sourceKind, mx3Source, airbox, translation]);
  useEffect(() => watchFemPreview(femPreviewRequest, testlabApi.renderStudyVariants, setFemPreviewResult), [femPreviewRequest]);
  const femPreview = presentFemPreview(femPreviewRequest, femPreviewResult);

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

  const invalidateTranslation = () => {
    translationScope.invalidate();
    setTranslating(false);
    setTranslateError(null);
  };
  const handleEditMx3 = (next: string) => {
    if (next === mx3Source) return;
    invalidateTranslation();
    setTranslation(null);
    setCriteria(prev => replaceWizardMx3Criteria(prev, []));
    setMx3Source(next);
  };
  const handleEditStudyPy = (next: string) => {
    if (next === studyPy) return;
    invalidateTranslation();
    setStudyPy(next);
  };
  const handleSelectSourceKind = (kind: StudySourceKind) => {
    invalidateTranslation();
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

  const applyPreset = (preset: "clean" | "anisenergy" | "regional_exchange") => {
    invalidateTranslation();
    setStepIdx(0);
    setRenderedPlan(null);
    setTranslateError(null);
    setShowStep1CompareMx3(false);
    if (preset === "clean") {
      setSourceKind("mx3");
      setScenarioId("");
      setTitle("");
      setGoal("");
      setStudyFamily("mumax_parity");
      setMx3Source(STARTER_CLEAN_MX3);
      setStudyPy("");
      setObservablesPy("");
      setIncludeMumax3Oracle(true);
      setSweepPreset("single");
      setCriteria(appendWizardOraclePreset([], "m_average", STARTER_CLEAN_MX3));
      setTranslation(null);
    } else if (preset === "anisenergy") {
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
      setCriteria([]);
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
      setCriteria([...DEFAULT_REGIONAL_EXCHANGE_CRITERIA]);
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
    if (targetStep.id === "queue" && airboxIssue) {
      setSubmitError(airboxIssue);
      return;
    }
    if (sourceKind === "mx3" && targetStep.id !== "source" && !translation) {
      const current = translationScope.begin();
      const tr = await runMx3Translation(current);
      if (!current()) return;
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

  const updateCriterion = (index: number, patch: Partial<WizardCriterionDraft>) => {
    setCriteria((prev) =>
      prev.map((row, i) => (i === index ? { ...row, ...patch } : row)),
    );
  };

  const addCriterion = () => {
    setCriteria((prev) => [
      ...prev,
      {
        id: `metric_${prev.length + 1}`,
        metricKey: "",
        expectedValue: "",
        atol: "",
        rtol: "0",
        unit: "1",
      },
    ]);
  };

  const removeCriterion = (index: number) => {
    setCriteria((prev) => prev.filter((_, i) => i !== index));
  };

  const handleFinish = async (launchCampaign: boolean) => {
    const current = translationScope.begin();
    setSubmitting(true);
    setSubmitError(null);
    try {
      if (airboxIssue) throw new Error(airboxIssue);
      const rawIdSource = scenarioId.trim() || title.trim();
      const cleanId = rawIdSource
        .normalize("NFKD")
        .replace(/[\u0300-\u036f]/g, "")
        .toLowerCase()
        .replace(/[^a-z0-9_-]+/g, "-")
        .replace(/^-+|-+$/g, "");
      if (!cleanId) {
        throw new Error("Podaj identyfikator badania (scenario_id) lub jego tytuł w kroku Źródło.");
      }

      let effectiveStudyPy = studyPy;
      let effectiveDiagnostics = translation?.diagnostics ?? [];
      let effectiveCriteria = criteria;
      if (sourceKind === "mx3" && !translation) {
        const tr = await runMx3Translation(current);
        if (!current()) return;
        if (!tr) {
          throw new Error(
            "Translacja skryptu .mx3 nie powiodła się — popraw skrypt przed utworzeniem badania.",
          );
        }
        effectiveStudyPy = tr.study_py;
        effectiveDiagnostics = tr.diagnostics;
        effectiveCriteria = replaceWizardMx3Criteria(criteria, tr.extracted_expects);
      }

      const numericAssertions = buildAssertionsFromWizardCriteria(effectiveCriteria, "run_study", ["solver_ok"], sourceKind);
      if (numericAssertions.length === 0) {
        throw new Error("Dodaj co najmniej jedno porównywalne kryterium liczbowe lub wzorzec MuMax3 Oracle w kroku Źródło.");
      }
      const needsOracleByCriteria =
        sourceKind === "mx3" && effectiveCriteria.some((c) => c.mode === "oracle_mumax3");
      const effectiveIncludeOracle =
        sourceKind === "mx3" && (includeMumax3Oracle || needsOracleByCriteria);
      const sw = SWEEP_PRESETS[sweepPreset];
      const plan = await testlabApi.renderStudyVariants({
        study_py: effectiveStudyPy,
        reference_mx3: sourceKind === "mx3" ? mx3Source : null,
        variants,
        include_mumax3_oracle: effectiveIncludeOracle,
        mumax3_include_sweep: effectiveIncludeOracle && mumax3IncludeSweep,
        mumax3_force_rerun: mumax3ForceRerun,
        sweep_param_name: sw.paramName,
        sweep_param_unit: sw.unit,
        sweep_points: sw.points,
      });
      if (!current()) return;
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


      const hasFem = variants.some((v) => v.enabled && v.spec.discretization === "fem");
      const hasGpu = variants.some((v) => v.enabled && v.spec.device === "gpu");

      const created = await testlabApi.createScenarioDraft({
        scenario_id: cleanId,
        title: title.trim() || cleanId,
        goal: goal.trim() || "Badanie fizyczne FullMagValid v3",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: hasGpu ? "fullmag-solver-gpu" : "fullmag-solver-cpu",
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
          ...numericAssertions,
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
          include_mumax3_oracle: effectiveIncludeOracle,
          mumax3_include_sweep: effectiveIncludeOracle && mumax3IncludeSweep,
          mumax3_force_rerun: mumax3ForceRerun,
          baseline_mode:
            effectiveIncludeOracle ? "oracle_mumax3" : "baseline_variant",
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
              className="fm-button fm-button--ghost"
              style={{ fontSize: 11.5, paddingInline: 9 }}
              disabled={submitting}
              onClick={() => applyPreset("clean")}
              data-testid="wizard-preset-clean"
            >
              <RotateCcw size={12} aria-hidden="true" />
              <span>Czysty szablon</span>
            </button>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 11.5, paddingInline: 10 }}
              disabled={submitting}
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
              disabled={submitting}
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
                    <span>{st.shortLabel.replace(/^\d+\.\s*/, "")}</span>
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
                  disabled={submitting}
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
                  disabled={submitting}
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
                      checked={includeMumax3Oracle || criteria.some((c) => c.mode === "oracle_mumax3")}
                      disabled={criteria.some((c) => c.mode === "oracle_mumax3")}
                      onChange={(e) => setIncludeMumax3Oracle(e.target.checked)}
                      data-testid="wizard-opt-mumax3-oracle"
                    />
                    <span>
                      <strong>
                        Uruchom referencyjną symulację w MuMax3
                        {criteria.some((c) => c.mode === "oracle_mumax3") ? " (wymagane przez kryteria)" : ""}
                      </strong>
                      <small>
                        Uruchamia <code>reference.mx3</code> w MuMax3 (CUDA FP32), automatycznie
                        odczytuje końcowe <code>.ovf</code>, <code>table.txt</code> i energie jako
                        wartości oczekiwane dla Fullmaga.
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
                  placeholder="np. mx3-relax-parity-demo"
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
                  placeholder="np. Relaksacja 16×16×1 — parytet MuMax3 vs Fullmag FDM/FEM"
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
                  placeholder="np. Porównanie końcowej magnetyzacji m.average() z MuMax3 Oracle dla FDM/FEM"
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
                      onChange={handleEditMx3}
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
                      onChange={handleEditStudyPy}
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
                  onChange={sourceKind === "mx3" ? handleEditMx3 : handleEditStudyPy}
                  testId="wizard-source-editor"
                />
              )}
            </div>

            <fieldset className="tl-fieldset" style={{ marginTop: 12 }} data-testid="wizard-criteria-fieldset">
              <legend className="tl-fieldset__legend">
                Oczekiwane kryteria liczbowe ({criteria.length})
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
                <span style={{ fontSize: 11.5, color: "var(--fm-text-secondary)" }}>
                  {sourceKind === "mx3"
                    ? "Możesz wpisać stałe wartości, pobrać je z expect() w kroku 2 albo zaznaczyć, że wartości końcowe ma wyznaczyć MuMax3 Oracle (z .ovf / table.txt)."
                    : "Wszystkie poniższe kryteria zostaną zapisane jako asercje numeric.close w pakiecie badania."}
                </span>
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                  {sourceKind === "mx3" ? (
                    <>
                      <button
                        type="button"
                        className="fm-button fm-button--secondary"
                        style={{ fontSize: 11.5, minHeight: 26, paddingInline: 9 }}
                        onClick={() => {
                          setIncludeMumax3Oracle(true);
                          setCriteria((prev) => appendWizardOraclePreset(prev, "m_average", mx3Source));
                        }}
                        data-testid="wizard-preset-oracle-m-avg-btn"
                      >
                        <Plus size={12} aria-hidden="true" />
                        <span>m.average() z MuMax3</span>
                      </button>
                      <button
                        type="button"
                        className="fm-button fm-button--secondary"
                        style={{ fontSize: 11.5, minHeight: 26, paddingInline: 9 }}
                        onClick={() => {
                          setIncludeMumax3Oracle(true);
                          setCriteria((prev) => appendWizardOraclePreset(prev, "energies", mx3Source));
                        }}
                        data-testid="wizard-preset-oracle-energies-btn"
                      >
                        <Plus size={12} aria-hidden="true" />
                        <span>Energie z MuMax3</span>
                      </button>
                    </>
                  ) : null}
                  <button
                    type="button"
                    className="fm-button fm-button--secondary"
                    style={{ fontSize: 11.5, minHeight: 26, paddingInline: 9 }}
                    onClick={addCriterion}
                    data-testid="wizard-add-criterion-btn"
                  >
                    <Plus size={12} aria-hidden="true" />
                    <span>Dodaj kryterium</span>
                  </button>
                </div>
              </div>
              {criteria.length === 0 ? (
                <p style={{ margin: 0, fontSize: 11.5, color: "var(--fm-text-muted)" }}>
                  Dodaj co najmniej jedno kryterium liczbowe (np. kliknij „m.average() z MuMax3” powyżej)
                  albo użyj <code>expect(...)</code> w skrypcie <code>.mx3</code>.
                </p>
              ) : (
                <div className="tl-criteria-table-wrap" tabIndex={0} role="region" aria-label="Kryteria liczbowe badania">
                  <table className="tl-table tl-criteria-table">
                    <thead>
                      <tr>
                        {showCriterionSource ? <th scope="col">Źródło wzorca</th> : null}
                        <th scope="col">Obserwabla (pole)</th>
                        <th scope="col">Wartość oczekiwana</th>
                        <th scope="col">atol</th>
                        <th scope="col">rtol</th>
                        <th scope="col">Jedn. SI</th>
                        <th scope="col" aria-label="Akcje" />
                      </tr>
                    </thead>
                    <tbody>
                      {criteria.map((row, idx) => (
                        <tr key={`${row.id}-${idx}`} data-testid={`wizard-criterion-row-${idx}`}>
                          {showCriterionSource ? (
                            <td data-label="Źródło wzorca">
                              <select
                                aria-label={`Źródło kryterium ${idx + 1}`}
                                className="tl-select"
                                style={{ height: 28, fontSize: 11.5 }}
                                value={row.mode ?? "fixed"}
                                onChange={(e) => {
                                  const nextMode = e.target.value as "fixed" | "oracle_mumax3";
                                  if (nextMode === "oracle_mumax3") {
                                    setIncludeMumax3Oracle(true);
                                  }
                                  updateCriterion(idx, {
                                    mode: nextMode,
                                    ...(nextMode === "oracle_mumax3" ? { expectedValue: "" } : {}),
                                  });
                                }}
                                data-testid={`wizard-criterion-mode-${idx}`}
                              >
                                <option value="fixed">Stała wartość</option>
                                <option value="oracle_mumax3" disabled={sourceKind !== "mx3"}>MuMax3 Oracle</option>
                              </select>
                            </td>
                          ) : null}
                          <td data-label="Obserwabla (pole)">
                            <input
                              aria-label={`Obserwabla kryterium ${idx + 1}`}
                              className="tl-input tl-input--mono"
                              style={{ height: 28, fontSize: 11.5 }}
                              value={row.metricKey}
                              onChange={(e) =>
                                updateCriterion(idx, {
                                  metricKey: e.target.value,
                                })
                              }
                            />
                            {wizardCriterionIssue(row, sourceKind) ? <div className="tl-field-help">{wizardCriterionIssue(row, sourceKind)}</div> : null}
                            {row.sourceLine ? (
                              <div style={{ fontSize: 10.5, color: "var(--fm-text-muted)", marginTop: 2 }}>
                                <code>reference.mx3:{row.sourceLine}</code>
                                {row.sourceLabel ? ` · ${row.sourceLabel}` : ""}
                              </div>
                            ) : null}
                          </td>
                          <td data-label="Wartość oczekiwana">
                            {row.mode === "oracle_mumax3" ? (
                              <span className="tl-pill tl-pill--solver" style={{ fontSize: 10.5 }}>
                                Z MuMax3 (.ovf)
                              </span>
                            ) : (
                              <input
                                aria-label={`Wartość oczekiwana kryterium ${idx + 1}`}
                                className="tl-input tl-input--mono tl-input--numeric"
                                style={{ height: 28, fontSize: 11.5 }}
                                value={row.expectedValue}
                                onChange={(e) => updateCriterion(idx, { expectedValue: e.target.value })}
                              />
                            )}
                          </td>
                          <td data-label="atol">
                            <input
                              aria-label={`atol kryterium ${idx + 1}`}
                              className="tl-input tl-input--mono tl-input--numeric"
                              style={{ height: 28, fontSize: 11.5 }}
                              value={row.atol}
                              onChange={(e) => updateCriterion(idx, { atol: e.target.value })}
                            />
                          </td>
                          <td data-label="rtol">
                            <input
                              aria-label={`rtol kryterium ${idx + 1}`}
                              className="tl-input tl-input--mono tl-input--numeric"
                              style={{ height: 28, fontSize: 11.5 }}
                              value={row.rtol}
                              onChange={(e) => updateCriterion(idx, { rtol: e.target.value })}
                            />
                          </td>
                          <td data-label="Jedn. SI">
                            <input
                              aria-label={`Jednostka kryterium ${idx + 1}`}
                              className="tl-input tl-input--mono"
                              style={{ height: 28, fontSize: 11.5 }}
                              value={row.unit}
                              onChange={(e) => updateCriterion(idx, { unit: e.target.value })}
                            />
                          </td>
                          <td data-label="Akcje" className="tl-criteria-actions-cell">
                            <button
                              type="button"
                              className="fm-button fm-button--ghost"
                              style={{ padding: 4, minHeight: 24 }}
                              aria-label={`Usuń kryterium ${row.metricKey || idx + 1}`}
                              onClick={() => removeCriterion(idx)}
                            >
                              <Trash2 size={12} aria-hidden="true" />
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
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

            {translation && translation.extracted_expects.length > 0 ? (
              <div
                className="tl-fidelity-banner"
                style={{ marginBottom: 10 }}
                data-testid="wizard-extracted-expects"
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    flexWrap: "wrap",
                    marginBottom: 6,
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                    <CheckCircle2 size={14} style={{ color: "var(--fm-ok, #a6e3a1)" }} aria-hidden="true" />
                    <strong>
                      Wykryto {translation.extracted_expects.length} oczekiwań w{" "}
                      <code>reference.mx3</code> (<code>expect</code> / <code>expectv</code>)
                    </strong>
                    <span className="tl-pill">
                      Aktywne z .mx3: {criteria.filter(row => row.sourceLine != null && !wizardCriterionIssue(row, sourceKind)).length}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="fm-button fm-button--ghost"
                    style={{ fontSize: 11, minHeight: 24, paddingInline: 8 }}
                    onClick={() => setCriteria(prev => replaceWizardMx3Criteria(prev, translation.extracted_expects))}
                  >
                    <RotateCcw size={11} aria-hidden="true" />
                    <span>Przywróć wszystkie z .mx3</span>
                  </button>
                </div>
                <Mx3ExpectReview expects={translation.extracted_expects} />
                <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Edytowalne kryteria liczbowe">
                  <table className="tl-table">
                    <thead>
                      <tr>
                        <th scope="col">Linia</th>
                        <th scope="col">Wywołanie .mx3</th>
                        <th scope="col">Obserwabla Fullmag</th>
                        <th scope="col">Wartość oczekiwana</th>
                        <th scope="col">Tolerancja (atol)</th>
                        <th scope="col">Jedn.</th>
                        <th scope="col" aria-label="Akcje" />
                      </tr>
                    </thead>
                    <tbody>
                      {criteria.map((row, idx) => (
                        <tr key={`${row.id}-${idx}`}>
                          <td className="tl-mono">
                            {row.sourceLine ? `L${row.sourceLine}` : "—"}
                          </td>
                          <td className="tl-mono" style={{ fontSize: 11 }}>
                            {row.sourceLabel ?? row.id}
                            {wizardCriterionIssue(row, sourceKind) ? <div className="tl-field-help">{wizardCriterionIssue(row, sourceKind)}</div> : null}
                          </td>
                          <td data-label="Obserwabla (pole)">
                            <input
                              aria-label={`Obserwabla kroku translacji ${idx + 1}`}
                              className="tl-input tl-input--mono"
                              style={{ height: 26, fontSize: 11.5 }}
                              value={row.metricKey}
                              onChange={(e) => updateCriterion(idx, { metricKey: e.target.value })}
                            />
                          </td>
                          <td style={{ width: 120 }}>
                            {row.mode === "oracle_mumax3" ? <span>MuMax3 Oracle</span> : (
                            <input
                              aria-label={`Wartość oczekiwana kroku translacji ${idx + 1}`}
                              className="tl-input tl-input--mono"
                              style={{ height: 26, fontSize: 11.5 }}
                              value={row.expectedValue}
                              onChange={(e) => updateCriterion(idx, { expectedValue: e.target.value })}
                            />
                            )}
                          </td>
                          <td style={{ width: 96 }}>
                            <input
                              aria-label={`Tolerancja kroku translacji ${idx + 1}`}
                              className="tl-input tl-input--mono"
                              style={{ height: 26, fontSize: 11.5 }}
                              value={row.atol}
                              onChange={(e) => updateCriterion(idx, { atol: e.target.value })}
                            />
                          </td>
                          <td className="tl-mono" style={{ width: 56 }}>
                            {row.unit}
                          </td>
                          <td style={{ width: 32 }}>
                            <button
                              type="button"
                              className="fm-button fm-button--ghost"
                              style={{ padding: 3, minHeight: 22 }}
                              aria-label={`Usuń wykryte kryterium ${row.metricKey}`}
                              onClick={() => removeCriterion(idx)}
                            >
                              <Trash2 size={11} aria-hidden="true" />
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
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
                  onChange={handleEditMx3}
                  testId="wizard-tr-mx3-editor"
                />
              </div>
              <div className="tl-field">
                <div
                  className="tl-split-pane-header"
                  style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}
                >
                  <label className="tl-label" htmlFor="wiz-tr-py" style={{ margin: 0 }}>
                    {translateRightView === "fem" ? (
                      <>
                        Wariant Fullmag FEM (podgląd na żywo)
                      </>
                    ) : (
                      <>
                        Wygenerowany skrypt Fullmag FDM (<code>scenario.py</code> — pełna edycja)
                      </>
                    )}
                  </label>
                  <div className="tl-segmented" role="group" aria-label="Przełącz wariant FDM i FEM">
                    <button
                      type="button"
                      className="tl-segmented__btn"
                      aria-pressed={translateRightView === "fdm"}
                      onClick={() => setTranslateRightView("fdm")}
                      data-testid="wizard-tr-fdm-btn"
                    >
                      FDM (scenario.py)
                    </button>
                    <button
                      type="button"
                      className="tl-segmented__btn"
                      aria-pressed={translateRightView === "fem"}
                      onClick={() => setTranslateRightView("fem")}
                      data-testid="wizard-tr-fem-btn"
                    >
                      FEM
                    </button>
                  </div>
                </div>
                {translateRightView === "fem" ? (
                  <FullmagCodeEditor
                    id="wiz-tr-py"
                    language="python"
                    fileLabel="variants/fem.py"
                    statusBadge={femPreview.badge}
                    readOnly
                    ariaLabel="Wygenerowany skrypt Fullmag FEM"
                    minHeight={360}
                    maxHeight={560}
                    value={femPreview.text}
                    testId="wizard-tr-fem-editor"
                  />
                ) : (
                  <FullmagCodeEditor
                    id="wiz-tr-py"
                    language="python"
                    fileLabel="scenario.py"
                    ariaLabel="Wygenerowany skrypt Fullmag (scenario.py)"
                    minHeight={360}
                    maxHeight={560}
                    value={studyPy}
                    onChange={handleEditStudyPy}
                    testId="wizard-tr-py-editor"
                  />
                )}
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
                Zaplanowano:{" "}
                <strong>
                  {formatPolishCount(
                    renderingPlan
                      ? variants.filter((v) => v.enabled).length *
                          Math.max(1, SWEEP_PRESETS[sweepPreset].points.length) +
                          (sourceKind === "mx3" && (includeMumax3Oracle || criteria.some((c) => c.mode === "oracle_mumax3"))
                            ? mumax3IncludeSweep
                              ? Math.max(1, SWEEP_PRESETS[sweepPreset].points.length)
                              : 1
                            : 0)
                      : (renderedPlan?.runnable_simulations ?? variants.filter((v) => v.enabled).length),
                    ["symulację", "symulacje", "symulacji"],
                  )}
                </strong>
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
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    flexWrap: "wrap",
                    gap: 8,
                    marginBottom: 10,
                  }}
                >
                  <div className="tl-segmented" role="group" aria-label="Tryb FEM Airbox i siatki">
                    <button
                      type="button"
                      className="tl-segmented__btn"
                      aria-pressed={airbox.mode === "auto"}
                      onClick={() => updateAirbox({ mode: "auto" })}
                      data-testid="wizard-airbox-mode-auto"
                    >
                      Automatyczny (automesh — zalecany)
                    </button>
                    <button
                      type="button"
                      className="tl-segmented__btn"
                      aria-pressed={airbox.mode === "manual"}
                      onClick={() => updateAirbox({ mode: "manual" })}
                      data-testid="wizard-airbox-mode-manual"
                    >
                      Ręczny (manual padding / Gmsh)
                    </button>
                  </div>
                  <span style={{ fontSize: 11.5, color: "var(--fm-text-secondary)" }}>
                    {airbox.mode === "auto"
                      ? "Automatyczny dobór dotyczy izolowanych geometrii z demagnetyzacją Poissona i analitycznym stanem początkowym. Przy przemiataniach NX/NY/NZ siatkę określa wariant przestrzenny."
                      : "Ręczne wymiary Airboxa (padding × rozmiar obiektu) oraz jawna gradacja Gmsh."}
                  </span>
                </div>
                {airbox.mode === "auto" ? (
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
                      <label className="tl-label" htmlFor="wiz-ab-hmax">Limit pilota h_max (nm)</label>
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
                      <label className="tl-label" htmlFor="wiz-ab-atol">field_atol (A/m, opc.)</label>
                      <input
                        id="wiz-ab-atol"
                        type="number"
                        step="any"
                        min={Number.MIN_VALUE}
                        placeholder="domyślnie 1000"
                        className="tl-input tl-input--mono"
                        value={airbox.field_atol ?? ""}
                        onChange={(e) => updateAirbox({ field_atol: e.target.value === "" ? null : e.target.valueAsNumber })}
                      />
                    </div>
                    <div className="tl-field">
                      <label className="tl-label" htmlFor="wiz-ab-rtol">field_rtol (opc.)</label>
                      <input
                        id="wiz-ab-rtol"
                        type="number"
                        step="any"
                        min="0"
                        placeholder="domyślnie 0.02"
                        className="tl-input tl-input--mono"
                        value={airbox.field_rtol ?? ""}
                        onChange={(e) => updateAirbox({ field_rtol: e.target.value === "" ? null : e.target.valueAsNumber })}
                      />
                    </div>
                    <div className="tl-field">
                      <label className="tl-label" htmlFor="wiz-ab-dofs">max_dofs (opc.)</label>
                      <input
                        id="wiz-ab-dofs"
                        type="number"
                        step="1"
                        min="1"
                        max={Number.MAX_SAFE_INTEGER}
                        placeholder="bez limitu P2"
                        className="tl-input tl-input--mono"
                        value={airbox.max_dofs ?? ""}
                        onChange={(e) => updateAirbox({ max_dofs: e.target.value === "" ? null : e.target.valueAsNumber })}
                      />
                    </div>
                  </div>
                ) : (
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
                )}
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    flexWrap: "wrap",
                    gap: 14,
                    marginTop: 10,
                    paddingTop: 10,
                    borderTop: "1px solid var(--fm-border-subtle)",
                  }}
                >
                  <div className="tl-field" style={{ minWidth: 190, margin: 0 }}>
                    <label className="tl-label" htmlFor="wiz-ab-opt">Optymalizacja siatki Gmsh</label>
                    <select
                      id="wiz-ab-opt"
                      className="tl-select"
                      data-testid="wizard-airbox-optimize"
                      value={airbox.optimize ?? "Netgen"}
                      onChange={(e) =>
                        updateAirbox({
                          optimize: e.target.value as NonNullable<FemAirboxConfig["optimize"]>,
                        })
                      }
                    >
                      <option value="Netgen">Netgen (zalecana · HXT + Netgen)</option>
                      <option value="Gmsh">Gmsh (lokalna optymalizacja)</option>
                      <option value="None">Wyłączona (bez optymalizacji)</option>
                    </select>
                  </div>
                  {airbox.mode === "auto" ? (
                    <label
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 8,
                        fontSize: 12,
                        color: "var(--fm-text-primary)",
                        cursor: "pointer",
                        paddingTop: 16,
                      }}
                    >
                      <input
                        type="checkbox"
                        data-testid="wizard-airbox-force"
                        checked={Boolean(airbox.force)}
                        onChange={(e) => updateAirbox({ force: e.target.checked })}
                      />
                      <span>
                        <strong>Wymuś auto-sizing (<code>force=True</code>)</strong> — pozwala <code>automesh</code> i <code>airbox.auto</code> nadpisać limity rozmiaru, gradacji i warstw thin-film
                      </span>
                    </label>
                  ) : null}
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
                  {renderedPlan?.worker_summary.length ?? 0} grup(y) · {criteria.filter((row) => !wizardCriterionIssue(row, sourceKind)).length} kryt.
                </span>
              </div>
            </div>

            {renderedPlan && renderedPlan.worker_summary.length > 0 ? (
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8, marginBottom: 12 }}>
                {renderedPlan.worker_summary.map((ws) => (
                  <span key={`${ws.environment_id}-${ws.worker_hint}`} className="tl-pill">
                    <Server size={12} aria-hidden="true" />
                    <span>
                      {ws.worker_hint}:{" "}
                      <strong>{formatPolishCount(ws.job_count, ["zadanie", "zadania", "zadań"])}</strong>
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
