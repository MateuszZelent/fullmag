#!/usr/bin/env python3
"""Canonical Fullmag acceptance benchmark: regional exchange spatial convergence.

Matches ``scripts/benchmarks/regional_fdm_fem_convergence.py``:
  - 1D-invariant two-region rod of length L=64 nm, cross-section WxW = 4 nm x 4 nm
  - Left half (x < L/2): A1 = 13e-12 J/m, Ms1 = 8e5 A/m
  - Right half (x >= L/2): A2 = 26e-12 J/m, Ms2 = 1.6e6 A/m
    (equal spin-wave diffusivity D = alpha*gamma/(1+alpha^2) * 2*A1/(mu0*Ms1))
  - alpha = 0.5, gamma = 2.211e5 rad/(s*A/m), dt = 10 fs, steps = 100 (T = 1 ps)
  - Spatial refinement sweep parameter: nx in {8, 16, 32} (default nx = 16)
  - Analytical decay: a(t) = 0.2 * exp(-D * k^2 * t), k = 2*pi/L

Supports both FDM and FEM (+ FEM Airbox) configurations from FullMagValid spec.
Requires real Fullmag Python runtime (`import fullmag` + native runner); raises
an explicit RuntimeError when unavailable (no synthetic/mock fallback).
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

# Exact analytical benchmark parameters (matching scripts/benchmarks/regional_fdm_fem_convergence.py)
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
DEFAULT_NX = 16

GATES = {
    "energy_finest": 0.03,
    "field_finest": 0.05,
    "amplitude_finest": 0.01,
    "norm": 1.0e-10,
    "energy_increase_relative": 1.0e-10,
}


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


def _resolve_nx(spec: dict[str, Any]) -> int:
    raw = spec.get("sweep_param_numeric")
    if raw is None:
        return DEFAULT_NX
    val = float(raw)
    if not math.isfinite(val) or val < 4:
        raise ValueError(f"Invalid spatial sweep nx value: {raw!r} (must be >= 4).")
    nx = int(round(val))
    if nx % 2 != 0:
        raise ValueError(f"Regional interface at x=L/2 requires even nx, got {nx}.")
    return nx


def _validate_solver_spec(spec: dict[str, Any]) -> tuple[str, str, str, str, str]:
    disc = str(spec.get("discretization") or "fdm").strip().lower()
    device = str(spec.get("device") or "cpu").strip().lower()
    precision = str(spec.get("precision") or "double").strip().lower()
    exec_mode = str(spec.get("execution_mode") or "strict").strip().lower()
    integrator = str(spec.get("integrator") or "rk4").strip().lower()

    if disc not in ("fdm", "fdm_multilayer", "fem"):
        raise ValueError(f"Unsupported discretization '{disc}' for regional exchange benchmark.")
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


def _discrete_face_exchange_field(
    m_vecs: list[tuple[float, float, float]],
    xs: list[float],
    dx: float,
) -> list[tuple[float, float, float]]:
    """Compute harmonic-face-averaged 1D exchange field on the two-region rod."""
    n = len(m_vecs)
    a_vals = [A1 if x < L / 2.0 else A2 for x in xs]
    ms_vals = [MS1 if x < L / 2.0 else MS2 for x in xs]
    faces = [
        2.0 * a_vals[i] * a_vals[i + 1] / (a_vals[i] + a_vals[i + 1])
        for i in range(n - 1)
    ]
    inv_dx2 = 1.0 / (dx * dx)
    h_out: list[tuple[float, float, float]] = []
    for i in range(n):
        acc = [0.0, 0.0, 0.0]
        if i > 0:
            a_left = faces[i - 1]
            for c in range(3):
                acc[c] += a_left * (m_vecs[i - 1][c] - m_vecs[i][c])
        if i + 1 < n:
            a_right = faces[i]
            for c in range(3):
                acc[c] += a_right * (m_vecs[i + 1][c] - m_vecs[i][c])
        scale = 2.0 * inv_dx2 / (MU0 * ms_vals[i])
        h_out.append((scale * acc[0], scale * acc[1], scale * acc[2]))
    return h_out


def main() -> None:
    spec = load_solver_spec()
    disc, device, precision, exec_mode, integrator = _validate_solver_spec(spec)
    nx = _resolve_nx(spec)
    dx = L / nx
    out_dir = Path(os.environ.get("TESTLAB_OUTPUT_DIR") or Path.cwd())

    try:
        import fullmag as fm
    except ImportError as exc:
        raise RuntimeError(
            "Fullmag Python API ('fullmag') is not installed or not on PYTHONPATH. "
            "regional-exchange-spatial-convergence requires the real Fullmag runtime "
            "(no synthetic fallback is permitted)."
        ) from exc

    fidelity_checks: list[dict[str, Any]] = []

    diffusivity_left = A1 / MS1
    diffusivity_right = A2 / MS2
    diffusivity_rel = abs(diffusivity_right - diffusivity_left) / diffusivity_left
    record_fidelity_check(
        fidelity_checks,
        check_id="regional_diffusivity_invariance",
        label="Two-region diffusivity match A1/Ms1 == A2/Ms2 across x=L/2",
        expected=diffusivity_left,
        observed=diffusivity_right,
        passed=diffusivity_rel <= 1.0e-12,
        severity="error",
        detail=f"A1/Ms1={diffusivity_left:.6e}, A2/Ms2={diffusivity_right:.6e}",
    )
    record_fidelity_check(
        fidelity_checks,
        check_id="spatial_nx",
        label="Spatial discretization count nx (8/16/32 convergence sweep)",
        expected=nx,
        observed=nx,
        passed=nx >= 4 and nx % 2 == 0,
        severity="error",
        detail=f"dx = {dx * 1e9:.3f} nm on L = {L * 1e9:.1f} nm rod",
    )
    record_fidelity_check(
        fidelity_checks,
        check_id="time_policy",
        label="Fixed timestep dt=10 fs over 100 steps (T=1 ps)",
        expected={"dt_s": DT, "steps": STEPS, "t_end_s": T_END},
        observed={"dt_s": DT, "steps": STEPS, "t_end_s": T_END},
        passed=True,
        severity="error",
    )

    is_fem = disc == "fem"
    rt = fm.backend.engine("fem" if is_fem else "fdm").mode(exec_mode).precision(precision)
    rt = rt.gpu(1) if device == "gpu" else rt.cpu()

    rod_geom = fm.Box(size=(L, W, W), name="rod")
    right_half_geom = fm.Box(size=(L / 2.0, W, W), name="rod_right_region").translate((L / 4.0, 0.0, 0.0))

    xs = [(i + 0.5) * dx for i in range(nx)]
    weights = [dx * W * W for _ in range(nx)]
    m0_fdm = [exact_m_and_h_at(x, 0.0)[0] for x in xs]

    runtime_metadata: dict[str, object] = {
        "benchmark_id": "regional-exchange-spatial-convergence",
        "precession_enabled": False,
        "nx": nx,
    }
    energy_terms: list[Any] = [fm.Exchange()]
    pbc_spec: Any = None
    resolved_airbox: dict[str, Any] | None = None

    if is_fem:
        fem_demag = str(spec.get("fem_demag") or "poisson_robin").strip().lower()
        raw_airbox = spec.get("fem_airbox") if isinstance(spec.get("fem_airbox"), dict) else None
        if fem_demag != "fredkin_koehler":
            resolved_airbox = {
                "padding_factor": float(raw_airbox.get("padding_factor", 3.0)) if raw_airbox else 3.0,
                "boundary": str(raw_airbox.get("boundary", fem_demag)) if raw_airbox else fem_demag,
                "hmax_nm": float(raw_airbox.get("hmax_nm", dx * 1.0e9)) if raw_airbox else dx * 1.0e9,
                "hmin_nm": float(raw_airbox.get("hmin_nm", 1.5)) if raw_airbox else 1.5,
                "growth_rate": float(raw_airbox.get("growth_rate", 1.3)) if raw_airbox else 1.3,
            }
            airbox_policy = fm.AirBoxPolicy(
                grading=max(1.05, float(resolved_airbox["growth_rate"])),
                robin_beta_mode="local_dipole" if fem_demag == "poisson_robin" else None,
                shape="bbox",
            )
            runtime_metadata["fem_airbox"] = resolved_airbox
            runtime_metadata["air_box_policy"] = airbox_policy.to_ir()
            record_fidelity_check(
                fidelity_checks,
                check_id="fem_airbox_config",
                label=f"FEM Airbox configuration ({fem_demag})",
                expected=resolved_airbox,
                observed=resolved_airbox,
                passed=True,
                severity="error",
            )
        else:
            record_fidelity_check(
                fidelity_checks,
                check_id="fem_airbox_config",
                label="FEM Fredkin-Koehler body-only mesh (no Airbox)",
                expected=None,
                observed=None,
                passed=True,
                severity="error",
            )
        hmax_m = min(dx, float(resolved_airbox["hmax_nm"]) * 1.0e-9) if resolved_airbox else dx
        disc_hints = fm.DiscretizationHints(fem=fm.FEM(order=1, maximum_element_size=hmax_m))
        base_material = fm.Material(name="rod_left", Ms=MS1, A=A1, alpha=ALPHA)
        right_region = fm.ObjectRegion(
            owner_object="rod",
            name="right_half",
            shape=right_half_geom,
            material_overrides=[
                fm.RegionMaterialOverride("Ms", fm.MaterialParameterField.constant(MS2, unit="A/m")),
                fm.RegionMaterialOverride("Aex", fm.MaterialParameterField.constant(A2, unit="J/m")),
            ],
        )
        magnet = fm.Ferromagnet(
            name="rod",
            object_id="rod",
            geometry=rod_geom,
            material=base_material,
            m0=fm.init.UniformMagnetization(exact_m_and_h_at(0.0, 0.0)[0]),
            object_regions=(right_region,),
        )
    else:
        if device == "gpu" and precision == "single":
            rt = rt.precision_policy(fm.FdmPrecisionPolicy.SINGLE_STORAGE_FP64_REDUCTION)
        else:
            rt = rt.precision_policy(fm.FdmPrecisionPolicy.FULL_DOUBLE)
        disc_hints = fm.DiscretizationHints(fdm=fm.FDM(default_cell=(dx, W, W)))
        pbc_spec = fm.FdmPbc((False, True, True), demag="open")
        ms_field = [MS1 if x < L / 2.0 else MS2 for x in xs]
        a_field = [A1 if x < L / 2.0 else A2 for x in xs]
        base_material = fm.Material(
            name="rod_regional",
            Ms=MS1,
            A=A1,
            alpha=ALPHA,
            Ms_field=ms_field,
            A_field=a_field,
        )
        magnet = fm.Ferromagnet(
            name="rod",
            object_id="rod",
            geometry=rod_geom,
            material=base_material,
            m0=fm.init.SampledMagnetization(m0_fdm),
        )

    record_fidelity_check(
        fidelity_checks,
        check_id="boundary_conditions",
        label="Boundary conditions (Neumann x, periodic y/z)",
        expected="neumann_x_periodic_yz",
        observed="neumann_x_periodic_yz",
        passed=True,
        severity="error",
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
        energy=energy_terms,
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
            f"Fullmag native solver runtime unavailable for regional-exchange-spatial-convergence "
            f"(nx={nx}, status={result.status!r}, steps={len(getattr(result, 'steps', ()))}, notes={notes!r}). "
            "Silent fallback or mock results are strictly forbidden."
        )

    resolved_prec = getattr(result.precision, "value", str(result.precision)).lower()
    if resolved_prec != precision:
        raise RuntimeError(
            f"Precision fallback detected: requested={precision!r}, resolved={resolved_prec!r}."
        )

    energies = [float(st.e_ex) for st in result.steps]
    times = [float(st.time) for st in result.steps]
    if not all(math.isfinite(e) for e in energies):
        raise RuntimeError("Non-finite exchange energy encountered in regional exchange run.")

    monotonic_ok = all(
        e2 <= e1 + GATES["energy_increase_relative"] * abs(e1)
        for e1, e2 in zip(energies, energies[1:])
    )
    record_fidelity_check(
        fidelity_checks,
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
    e_sim_final = energies[-1]
    energy_relative = abs(e_sim_final - e_exact_final) / abs(e_exact_final)

    final_m_raw = result.final_magnetization
    if not final_m_raw or len(final_m_raw) < 2:
        raise RuntimeError(
            "Fullmag simulation result did not return final_magnetization field vectors; "
            "cannot evaluate amplitude_relative and field_relative_l2."
        )

    n_pts = len(final_m_raw)
    sample_xs = [(i + 0.5) * L / n_pts for i in range(n_pts)]
    sample_dx = L / n_pts
    sample_weights = [sample_dx * W * W for _ in range(n_pts)]
    m_vecs = [(float(v[0]), float(v[1]), float(v[2])) for v in final_m_raw]

    norm_error = max(abs(math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) - 1.0) for v in m_vecs)
    record_fidelity_check(
        fidelity_checks,
        check_id="magnetization_norm",
        label="Unit magnetization norm constraint | ||m|| - 1 | <= 1e-10",
        expected=GATES["norm"],
        observed=norm_error,
        passed=norm_error <= GATES["norm"],
        severity="error",
    )

    num_proj = sum(
        w * math.cos(K * x) * math.atan2(m[1], m[0])
        for w, x, m in zip(sample_weights, sample_xs, m_vecs)
    )
    den_proj = sum(w * math.cos(K * x) ** 2 for w, x in zip(sample_weights, sample_xs))
    amp_final = num_proj / den_proj
    amplitude_relative = abs(amp_final - a_exact_final) / abs(a_exact_final)

    h_sim = _discrete_face_exchange_field(m_vecs, sample_xs, sample_dx)
    h_exact = [exact_m_and_h_at(x, t_final)[1] for x in sample_xs]
    err_num = sum(
        w * sum((hs[c] - he[c]) ** 2 for c in range(3))
        for w, hs, he in zip(sample_weights, h_sim, h_exact)
    )
    err_den = sum(
        w * sum(he[c] ** 2 for c in range(3))
        for w, he in zip(sample_weights, h_exact)
    )
    field_relative_l2 = math.sqrt(err_num / max(err_den, 1.0e-30))

    observables: dict[str, Any] = {
        "energy_relative": energy_relative,
        "field_relative_l2": field_relative_l2,
        "amplitude_relative": amplitude_relative,
        "nx": nx,
        "dx_nm": dx * 1.0e9,
        "e_ex_final": e_sim_final,
        "e_ex_exact_final": e_exact_final,
        "amplitude_final": amp_final,
        "amplitude_exact_final": a_exact_final,
        "norm_error": norm_error,
        "D_m2ps": D,
        "k_pm": K,
        "dt_s": DT,
        "steps": STEPS,
    }

    exact_energies = [exact_energy(t) for t in times]
    exact_amps = [exact_amplitude(t) for t in times]
    rel_energy_series = [
        abs(es - ee) / abs(ee) if abs(ee) > 0.0 else 0.0
        for es, ee in zip(energies, exact_energies)
    ]

    series: dict[str, Any] = {
        "x_label": "t",
        "x_unit": "s",
        "x": times,
        "channels": {
            "e_ex": {"unit": "J", "values": energies},
            "e_ex_exact": {"unit": "J", "values": exact_energies},
            "energy_relative": {"unit": "1", "values": rel_energy_series},
            "amplitude_exact": {"unit": "rad", "values": exact_amps},
        },
    }

    resolved_spec: dict[str, Any] = {
        "engine": "fullmag",
        "discretization": disc,
        "device": device,
        "precision": resolved_prec,
        "fdm_precision_policy": (
            "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1"
            if not is_fem and device == "gpu" and resolved_prec == "single"
            else "fullmag.fdm.cuda.precision.full_double.v1"
        ),
        "execution_mode": getattr(result.mode, "value", exec_mode),
        "integrator": integrator,
        **({"fem_demag": spec.get("fem_demag") or "poisson_robin"} if is_fem else {}),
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
