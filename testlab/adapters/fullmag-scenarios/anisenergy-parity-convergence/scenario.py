#!/usr/bin/env python3
"""Canonical Fullmag acceptance benchmark: anisenergy parity & dt convergence.

Matches MuMax3 ``reference.mx3`` (32x32x1, 4 nm cells, Ms=800e3 A/m,
Aex=13e-12 J/m, Ku1=5e5 J/m^3, anisU=(0,0,1), EnableDemag=false):
  - Stage 1: m = uniform(1, 0, 0.1), alpha = 1.0, Run(1e-9 s)  -> E1_0, E1_1
  - Stage 2: explicit reset m = uniform(1, 0, 0.1), alpha = 0.0, Run(1e-9 s) -> E2_0, E2_1
  - Acceptance metric: energy_ratio_R = abs((E2_1 - E2_0) / (E1_1 - E1_0)) <= 1e-6

Requires the real Fullmag Python runtime (`import fullmag` + native runner).
Raises an explicit RuntimeError when unavailable — zero synthetic/mock fallback.
"""
from __future__ import annotations

import math
import os
from pathlib import Path
from typing import Any

from fullmagvalid_harness import (
    load_solver_spec,
    record_fidelity_check,
    save_study_results,
)

# Canonical physical constants (SI)
NX, NY, NZ = 32, 32, 1
CELL_M = 4.0e-9
LX, LY, LZ = NX * CELL_M, NY * CELL_M, NZ * CELL_M
MS = 800.0e3
AEX = 13.0e-12
KU1 = 5.0e5
ANIS_U = (0.0, 0.0, 1.0)
STAGE_DURATION_S = 1.0e-9
M0_RAW = (1.0, 0.0, 0.1)
_M0_NORM = math.sqrt(sum(c * c for c in M0_RAW))
M0_UNIT = (M0_RAW[0] / _M0_NORM, M0_RAW[1] / _M0_NORM, M0_RAW[2] / _M0_NORM)
ALPHA_STAGE1 = 1.0
ALPHA_STAGE2 = 0.0
DEFAULT_DT_FS = 20.0
SAMPLE_EVERY_S = 2.0e-11


def _resolve_dt_seconds(spec: dict[str, Any]) -> float:
    raw_num = spec.get("sweep_param_numeric")
    if raw_num is None:
        return DEFAULT_DT_FS * 1.0e-15
    val = float(raw_num)
    if not math.isfinite(val) or val <= 0.0:
        raise ValueError(f"Invalid sweep dt value: {raw_num!r}")
    # If fullmagvalid_harness already scaled the SI unit suffix to seconds (e.g. 2e-14),
    # avoid double-scaling: physical LLG timesteps are always <= 1e-6 s.
    if val <= 1.0e-6:
        return val
    unit = str(spec.get("sweep_param_unit") or "").strip().lower()
    raw_label = str(spec.get("sweep_param_value") or "").strip().lower()
    if unit == "ps" or raw_label.endswith("ps"):
        return val * 1.0e-12
    if unit == "ns" or raw_label.endswith("ns"):
        return val * 1.0e-9
    if unit in ("us", "µs") or raw_label.endswith(("us", "µs")):
        return val * 1.0e-6
    if unit == "ms" or raw_label.endswith("ms"):
        return val * 1.0e-3
    if unit == "s" or (raw_label.endswith("s") and not raw_label.endswith(("fs", "ps", "ns", "us", "µs", "ms"))):
        return val
    return val * 1.0e-15


def _validate_solver_spec(spec: dict[str, Any]) -> tuple[str, str, str, str, str]:
    disc = str(spec.get("discretization") or "fdm").strip().lower()
    device = str(spec.get("device") or "cpu").strip().lower()
    precision = str(spec.get("precision") or "double").strip().lower()
    exec_mode = str(spec.get("execution_mode") or "strict").strip().lower()
    integrator = str(spec.get("integrator") or "rk4").strip().lower()

    if disc not in ("fdm", "fdm_multilayer", "fem"):
        raise ValueError(f"Unsupported discretization '{disc}' for anisenergy benchmark.")
    if device not in ("cpu", "gpu"):
        raise ValueError(f"Unsupported device '{device}'; silent fallback is forbidden.")
    if precision not in ("double", "single"):
        raise ValueError(f"Unsupported precision '{precision}'.")
    if disc in ("fdm", "fdm_multilayer") and device == "cpu" and precision == "single":
        raise ValueError(
            "Planner legality error: FDM CPU supports FP64 ('double') only; "
            "execution_precision='single' requires CUDA GPU."
        )
    if disc == "fem" and precision == "single":
        raise ValueError(
            "Planner legality error: FEM/MFEM supports FP64 ('double') only "
            "(fem_single_precision_rejection)."
        )
    if disc == "fem" and spec.get("fem_demag") == "fredkin_koehler" and spec.get("fem_airbox") is not None:
        raise ValueError(
            "Planner legality error: Fredkin-Koehler requires body-only mesh without fem_airbox."
        )
    return disc, device, precision, exec_mode, integrator


def _build_runtime_and_discretization(
    fm: Any,
    spec: dict[str, Any],
    disc: str,
    device: str,
    precision: str,
    exec_mode: str,
) -> tuple[Any, Any, dict[str, object]]:
    is_fem = disc == "fem"
    rt = fm.backend.engine("fem" if is_fem else "fdm").mode(exec_mode).precision(precision)
    rt = rt.gpu(1) if device == "gpu" else rt.cpu()

    runtime_metadata: dict[str, object] = {}
    if is_fem:
        airbox_cfg = spec.get("fem_airbox") if isinstance(spec.get("fem_airbox"), dict) else None
        hmax_m = float(airbox_cfg["hmax_nm"]) * 1.0e-9 if airbox_cfg and "hmax_nm" in airbox_cfg else CELL_M
        disc_hints = fm.DiscretizationHints(fem=fm.FEM(order=1, maximum_element_size=hmax_m))
        if airbox_cfg is not None:
            runtime_metadata["fem_airbox"] = dict(airbox_cfg)
    else:
        if device == "gpu" and precision == "single":
            rt = rt.precision_policy(fm.FdmPrecisionPolicy.SINGLE_STORAGE_FP64_REDUCTION)
        else:
            rt = rt.precision_policy(fm.FdmPrecisionPolicy.FULL_DOUBLE)
        disc_hints = fm.DiscretizationHints(fdm=fm.FDM(default_cell=(CELL_M, CELL_M, CELL_M)))

    return rt, disc_hints, runtime_metadata


def _vec_close(actual: tuple[float, float, float], expected: tuple[float, float, float], tol: float = 1e-12) -> bool:
    return all(abs(float(a) - float(b)) <= tol for a, b in zip(actual, expected))


def _build_stage_problem(
    fm: Any,
    *,
    name: str,
    alpha: float,
    dt_s: float,
    integrator: str,
    runtime: Any,
    discretization: Any,
    runtime_metadata: dict[str, object],
) -> Any:
    film_geom = fm.Box(size=(LX, LY, LZ), name="film")
    mat = fm.Material(
        name=f"{name}_mat",
        Ms=MS,
        A=AEX,
        alpha=alpha,
        Ku1=KU1,
        anisU=ANIS_U,
    )
    magnet = fm.Ferromagnet(
        name="film",
        object_id="film",
        geometry=film_geom,
        material=mat,
        m0=fm.init.UniformMagnetization(M0_UNIT),
    )
    sample_every = max(dt_s, SAMPLE_EVERY_S)
    study = fm.TimeEvolution(
        dynamics=fm.LLG(integrator=integrator, fixed_timestep=dt_s),
        outputs=[
            fm.SaveScalar("E_total", every=sample_every),
            fm.SaveScalar("E_ani", every=sample_every),
            fm.SaveScalar("mx", every=sample_every),
            fm.SaveScalar("my", every=sample_every),
            fm.SaveScalar("mz", every=sample_every),
        ],
    )
    # EnableDemag = false: only Exchange + Material uniaxial anisotropy (Ku1, anisU).
    return fm.Problem(
        name=name,
        magnets=[magnet],
        energy=[fm.Exchange()],
        study=study,
        discretization=discretization,
        runtime=runtime,
        runtime_metadata=dict(runtime_metadata),
    )


def _assert_real_execution(result: Any, stage_label: str, requested_precision: str) -> None:
    if result.status == "not-executable" or not result.steps:
        notes = "; ".join(str(n) for n in getattr(result, "notes", ()))
        raise RuntimeError(
            f"Fullmag native solver runtime unavailable for {stage_label} "
            f"(status={result.status!r}, steps={len(getattr(result, 'steps', ()))}, notes={notes!r}). "
            "Silent fallback or mock results are strictly forbidden."
        )
    resolved_prec = getattr(result.precision, "value", str(result.precision)).lower()
    if resolved_prec != requested_precision:
        raise RuntimeError(
            f"Precision fallback detected in {stage_label}: "
            f"requested={requested_precision!r}, resolved={resolved_prec!r}."
        )


def main() -> None:
    spec = load_solver_spec()
    disc, device, precision, exec_mode, integrator = _validate_solver_spec(spec)
    dt_s = _resolve_dt_seconds(spec)
    out_dir = Path(os.environ.get("TESTLAB_OUTPUT_DIR") or Path.cwd())

    try:
        import fullmag as fm
    except ImportError as exc:
        raise RuntimeError(
            "Fullmag Python API ('fullmag') is not installed or not on PYTHONPATH. "
            "anisenergy-parity-convergence requires the real Fullmag runtime "
            "(no synthetic fallback is permitted)."
        ) from exc

    runtime, disc_hints, runtime_metadata = _build_runtime_and_discretization(
        fm, spec, disc, device, precision, exec_mode
    )

    fidelity_checks: list[dict[str, Any]] = []

    # Stage 1: alpha = 1.0, m0 = uniform(1, 0, 0.1), Run(1e-9)
    prob1 = _build_stage_problem(
        fm,
        name="anisenergy_stage1",
        alpha=ALPHA_STAGE1,
        dt_s=dt_s,
        integrator=integrator,
        runtime=runtime,
        discretization=disc_hints,
        runtime_metadata=runtime_metadata,
    )
    obs_m0_stage1 = tuple(float(c) for c in prob1.magnets[0].m0.value)
    obs_alpha_stage1 = float(prob1.magnets[0].material.alpha)

    record_fidelity_check(
        fidelity_checks,
        check_id="m0_stage1",
        label="Stage 1 initial magnetization m = uniform(1, 0, 0.1)",
        expected=list(M0_UNIT),
        observed=list(obs_m0_stage1),
        passed=_vec_close(obs_m0_stage1, M0_UNIT),
        severity="error",
        source_line=19,
    )
    record_fidelity_check(
        fidelity_checks,
        check_id="alpha_stage1",
        label="Stage 1 Gilbert damping alpha = 1.0",
        expected=ALPHA_STAGE1,
        observed=obs_alpha_stage1,
        passed=math.isclose(obs_alpha_stage1, ALPHA_STAGE1, rel_tol=0.0, abs_tol=1e-12),
        severity="error",
        source_line=20,
    )

    # Stage 2: explicit reset m0 = uniform(1, 0, 0.1), alpha = 0.0, Run(1e-9)
    prob2 = _build_stage_problem(
        fm,
        name="anisenergy_stage2",
        alpha=ALPHA_STAGE2,
        dt_s=dt_s,
        integrator=integrator,
        runtime=runtime,
        discretization=disc_hints,
        runtime_metadata=runtime_metadata,
    )
    obs_m0_stage2 = tuple(float(c) for c in prob2.magnets[0].m0.value)
    obs_alpha_stage2 = float(prob2.magnets[0].material.alpha)

    record_fidelity_check(
        fidelity_checks,
        check_id="m0_stage2",
        label="Stage 2 explicit magnetization reset m = uniform(1, 0, 0.1)",
        expected=list(M0_UNIT),
        observed=list(obs_m0_stage2),
        passed=_vec_close(obs_m0_stage2, M0_UNIT),
        severity="error",
        source_line=27,
    )
    record_fidelity_check(
        fidelity_checks,
        check_id="alpha_stage2",
        label="Stage 2 Gilbert damping alpha = 0.0 (undamped energy conservation)",
        expected=ALPHA_STAGE2,
        observed=obs_alpha_stage2,
        passed=math.isclose(obs_alpha_stage2, ALPHA_STAGE2, rel_tol=0.0, abs_tol=1e-12),
        severity="error",
        source_line=28,
    )
    demag_disabled = not any(isinstance(term, fm.Demag) for term in prob1.energy) and not any(
        isinstance(term, fm.Demag) for term in prob2.energy
    )
    record_fidelity_check(
        fidelity_checks,
        check_id="enable_demag",
        label="EnableDemag = false (anisotropy + exchange only)",
        expected=False,
        observed=not demag_disabled,
        passed=demag_disabled,
        severity="error",
        source_line=12,
    )
    record_fidelity_check(
        fidelity_checks,
        check_id="fixed_timestep_dt",
        label="Fixed LLG timestep dt (s)",
        expected=dt_s,
        observed=float(prob1.study.dynamics.fixed_timestep),
        passed=math.isclose(float(prob1.study.dynamics.fixed_timestep), dt_s, rel_tol=1e-12, abs_tol=0.0),
        severity="error",
    )

    res1 = fm.Simulation(prob1).run(until=STAGE_DURATION_S, output_dir=str(out_dir / "stage1"))
    _assert_real_execution(res1, "Stage 1 (alpha=1.0)", precision)

    res2 = fm.Simulation(prob2).run(until=STAGE_DURATION_S, output_dir=str(out_dir / "stage2"))
    _assert_real_execution(res2, "Stage 2 (alpha=0.0)", precision)

    E1_0 = float(res1.steps[0].e_total)
    E1_1 = float(res1.steps[-1].e_total)
    E2_0 = float(res2.steps[0].e_total)
    E2_1 = float(res2.steps[-1].e_total)

    dE1 = E1_1 - E1_0
    dE0 = E2_1 - E2_0
    if not all(math.isfinite(v) for v in (E1_0, E1_1, E2_0, E2_1)):
        raise RuntimeError(f"Non-finite energy encountered: E1=({E1_0}, {E1_1}), E2=({E2_0}, {E2_1})")
    if abs(dE1) <= 1.0e-30:
        raise RuntimeError(
            f"Stage 1 energy dissipation dE1={dE1} is effectively zero; cannot compute energy_ratio_R."
        )

    energy_ratio_R = abs(dE0 / dE1)
    energy_reset_rel = abs(E2_0 - E1_0) / max(abs(E1_0), 1.0e-30)
    record_fidelity_check(
        fidelity_checks,
        check_id="stage2_initial_energy_reset",
        label="Stage 2 starts from identical initial total energy E2_0 == E1_0",
        expected=E1_0,
        observed=E2_0,
        passed=energy_reset_rel <= 1.0e-6,
        severity="error",
        source_line=27,
        detail=f"relative difference |E2_0 - E1_0| / |E1_0| = {energy_reset_rel:.3e}",
    )

    # Combine Stage 1 (0..1 ns) and Stage 2 (1..2 ns) trajectories for MuMax3 series overlay.
    x_t: list[float] = []
    e_total_vals: list[float] = []
    e_anis_vals: list[float] = []
    mx_vals: list[float] = []
    my_vals: list[float] = []
    mz_vals: list[float] = []
    m_norm_vals: list[float] = []

    for offset_s, steps in ((0.0, res1.steps), (STAGE_DURATION_S, res2.steps)):
        for st in steps:
            t_val = offset_s + float(st.time)
            if x_t and t_val <= x_t[-1]:
                continue
            x_t.append(t_val)
            e_total_vals.append(float(st.e_total))
            e_anis_vals.append(float(st.e_ani))
            mx_vals.append(float(st.mx))
            my_vals.append(float(st.my))
            mz_vals.append(float(st.mz))
            m_norm_vals.append(math.sqrt(st.mx * st.mx + st.my * st.my + st.mz * st.mz))

    observables: dict[str, Any] = {
        "E1_0": E1_0,
        "E1_1": E1_1,
        "E2_0": E2_0,
        "E2_1": E2_1,
        "dE1": dE1,
        "dE0": dE0,
        "energy_ratio_R": energy_ratio_R,
        "dt_s": dt_s,
        "dt_fs": dt_s * 1.0e15,
        "mx_stage1_final": float(res1.steps[-1].mx),
        "mz_stage1_final": float(res1.steps[-1].mz),
        "mx_stage2_final": float(res2.steps[-1].mx),
        "mz_stage2_final": float(res2.steps[-1].mz),
    }

    series: dict[str, Any] = {
        "x_label": "t",
        "x_unit": "s",
        "x": x_t,
        "channels": {
            "e_total": {"unit": "J", "values": e_total_vals},
            "e_anis": {"unit": "J", "values": e_anis_vals},
            "mx": {"unit": "1", "values": mx_vals},
            "my": {"unit": "1", "values": my_vals},
            "mz": {"unit": "1", "values": mz_vals},
            "m_norm": {"unit": "1", "values": m_norm_vals},
        },
    }

    resolved_prec = getattr(res2.precision, "value", precision)
    resolved_spec: dict[str, Any] = {
        "engine": "fullmag",
        "discretization": disc,
        "device": device,
        "precision": resolved_prec,
        "fdm_precision_policy": (
            "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1"
            if disc != "fem" and device == "gpu" and resolved_prec == "single"
            else "fullmag.fdm.cuda.precision.full_double.v1"
        ),
        "execution_mode": getattr(res2.mode, "value", exec_mode),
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
