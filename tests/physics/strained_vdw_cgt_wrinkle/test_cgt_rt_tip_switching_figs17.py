"""Task 8 qualification tests: 293 K room-temperature MFM tip-induced reversal (O'Neill et al. Fig. S17).

Reproduces room-temperature localized ferromagnetism and tip-polarity switching in a
highly strained CGT nanowrinkle (peak strain ~ 2.3%, Tc_crest ~ 331 K > 293 K):
1. At T = 293 K with zero tip field, the strained wrinkle crest sustains remanent
   ferromagnetic order while flat wings remain paramagnetic (|m_flank| < 0.02).
2. A closely scanned MFM tip (`DipolarTipField`) at lift = 30 nm reverses the weak
   room-temperature crest magnetization when its polarity is flipped (`down` -> `-z`,
   `up` -> `+z`), reversing the dual-pass MFM phase contrast sign (Fig. S17).
3. Control check at cryogenic T = 4 K (standard lift = 40 nm): the same tip moment
   does NOT reverse the stiff low-temperature wrinkle magnetization.
"""

from __future__ import annotations

import os
import sys
from pathlib import Path

import numpy as np
import pytest

from fullmag.analysis.mfm import evaluate_dipolar_tip_field

_THIS_DIR = str(Path(__file__).resolve().parent)
if _THIS_DIR not in sys.path:
    sys.path.insert(0, _THIS_DIR)

from scenario_cgt_wrinkle_pbc import (
    NM,
    build_cgt_wrinkle_study,
    figs17_rt_cgt_wrinkle_config,
    has_native_runtime_core,
    has_wrinkle_dsl_support,
    run_cgt_wrinkle_native,
    simulate_cgt_wrinkle_reduced_llb,
)


def test_figs17_strain_calibration_and_tip_field_reversal_symmetry():
    cfg_down = figs17_rt_cgt_wrinkle_config(temperature_K=293.0, tip_polarity="down")
    cfg_up = figs17_rt_cgt_wrinkle_config(temperature_K=293.0, tip_polarity="up")

    # Peak outer strain sits right at the ~2.3% room-temperature CGT regime (O'Neill et al. Fig. 4 / S17)
    assert 0.020 <= cfg_down.peak_outer_strain() <= 0.026
    assert cfg_down.tc_profile(np.array([0.0]))[0] > 293.0
    assert cfg_down.tc_profile(np.array([300.0 * NM]))[0] < 65.0

    assert cfg_down.tip_field is not None
    assert cfg_up.tip_field is not None
    crest_mid = np.array([0.0, 0.0, cfg_down.amplitude_m], dtype=np.float64)
    H_down = evaluate_dipolar_tip_field(
        crest_mid,
        cfg_down.tip_field.position_m,
        moment_Am2=cfg_down.tip_field.moment_Am2,
        monopole_Am=cfg_down.tip_field.monopole_Am,
    )
    H_up = evaluate_dipolar_tip_field(
        crest_mid,
        cfg_up.tip_field.position_m,
        moment_Am2=cfg_up.tip_field.moment_Am2,
        monopole_Am=cfg_up.tip_field.monopole_Am,
    )
    # Exact opposite stray fields along z at the wrinkle crest (> 200 kA/m, ~250-400 mT)
    assert H_down[2] < -2.0e5
    assert H_up[2] > +2.0e5
    np.testing.assert_allclose(H_down, -H_up, rtol=1e-14, atol=1e-20)


@pytest.mark.skipif(
    not has_wrinkle_dsl_support(),
    reason="Waiting for Task 1-6 Python DSL exports (WrinkleShell, LLBDynamics, DipolarTipField)",
)
def test_figs17_scenario_dsl_and_dipolar_tip_ir_contract():
    import fullmag.world as world

    cfg = figs17_rt_cgt_wrinkle_config(temperature_K=293.0, tip_polarity="down", engine="fem", device="gpu")
    _study, _body, shell = build_cgt_wrinkle_study(cfg, build_fem_mesh=False)

    eps_crest = shell.evaluate_strain(0.0, 0.0, cfg.crest_top_z_m)
    assert 0.020 <= eps_crest <= 0.026

    problem = world._build_problem(study_kind="time_evolution")
    ir = problem.to_ir(
        requested_backend="fem",
        execution_mode="strict",
        execution_precision="double",
    )

    assert ir["study"]["dynamics"]["kind"] == "llb"
    assert ir["study"]["dynamics"]["temperature_k"] == pytest.approx(293.0)
    tip_terms = [t for t in ir["energy_terms"] if t.get("kind") == "dipolar_tip_field"]
    assert len(tip_terms) == 1
    assert tip_terms[0]["moment_Am2"][2] < 0.0
    assert tip_terms[0]["monopole_Am"] > 0.0


def test_figs17_rt_remanence_and_tip_polarity_reversal_reduced_llb():
    """Full physics verification of 293 K localized remanence and MFM tip-induced reversal (Fig. S17)."""
    nx = 61

    # 1. Zero-tip remanence at T = 293 K: strained ridge stays polarized (+z), wings paramagnetic
    cfg_rem = figs17_rt_cgt_wrinkle_config(temperature_K=293.0, tip_polarity="none")
    _, m_rem, metrics_rem = simulate_cgt_wrinkle_reduced_llb(
        cfg_rem,
        nx=nx,
        n_steps=2000,
        dt_s=1.0e-13,
    )
    assert metrics_rem.mean_abs_m_flank < 0.02
    assert metrics_rem.mean_mz_crest > 0.30
    assert metrics_rem.peak_to_peak_phase_deg > 0.0

    # 2. Apply downward MFM tip above the +z remanent crest -> switches crest to -z!
    cfg_down = figs17_rt_cgt_wrinkle_config(temperature_K=293.0, tip_polarity="down", tip_lift_m=30.0 * NM)
    # Add small transverse perturbation on the remanent state to break exact collinearity
    m_seed_down = m_rem.copy()
    m_seed_down[:, 0] += 0.03
    _, m_after_down, metrics_down = simulate_cgt_wrinkle_reduced_llb(
        cfg_down,
        nx=nx,
        initial_m=m_seed_down,
        n_steps=3000,
        dt_s=1.0e-13,
    )
    assert metrics_down.mean_abs_m_flank < 0.03
    assert metrics_down.mean_mz_crest < -0.30
    # Dual-pass MFM crest phase flips sign upon magnetization reversal!
    assert metrics_down.crest_phase_deg * metrics_rem.crest_phase_deg < 0.0

    # 3. Flip tip polarity to upward above the -z crest -> switches crest back to +z!
    cfg_up = figs17_rt_cgt_wrinkle_config(temperature_K=293.0, tip_polarity="up", tip_lift_m=30.0 * NM)
    m_seed_up = m_after_down.copy()
    m_seed_up[:, 0] += 0.03
    _, _, metrics_up = simulate_cgt_wrinkle_reduced_llb(
        cfg_up,
        nx=nx,
        initial_m=m_seed_up,
        n_steps=4500,
        dt_s=1.0e-13,
    )
    assert metrics_up.mean_mz_crest > +0.30
    assert metrics_up.crest_phase_deg * metrics_down.crest_phase_deg < 0.0

    # 4. Control at cryogenic T = 4 K (65 nm non-invasive lift, inside Stoner-Wohlfarth asteroid):
    # downward tip does NOT switch the stiff cryogenic crest!
    cfg_4k_ctrl = figs17_rt_cgt_wrinkle_config(
        temperature_K=4.0,
        tip_polarity="down",
        tip_lift_m=65.0 * NM,
    )
    xs = np.linspace(-0.5 * cfg_4k_ctrl.width_m, 0.5 * cfg_4k_ctrl.width_m, nx, dtype=np.float64)
    n_hat = cfg_4k_ctrl.surface_normal(xs)
    m_4k_init = 0.05 * np.array([1.0, 0.0, 0.0])[None, :] + 0.99 * n_hat
    m_4k_init /= np.linalg.norm(m_4k_init, axis=-1, keepdims=True)
    _, _, metrics_4k_ctrl = simulate_cgt_wrinkle_reduced_llb(
        cfg_4k_ctrl,
        nx=nx,
        initial_m=m_4k_init,
        n_steps=1500,
        dt_s=1.0e-13,
    )
    assert metrics_4k_ctrl.mean_mz_crest > 0.85


@pytest.mark.skipif(
    not (has_wrinkle_dsl_support() and has_native_runtime_core()),
    reason="Requires compiled native runtime (_fullmag_core) and Task 1-6 DSL inside Docker dev",
)
@pytest.mark.parametrize(
    ("engine", "device"),
    [
        ("fem", os.environ.get("FULLMAG_CGT_TEST_DEVICE", "gpu")),
    ],
)
def test_figs17_native_runtime_rt_tip_switching_qualification(tmp_path: Path, engine: str, device: str):
    """End-to-end native Fullmag solver qualification for 293 K tip-induced switching (Fig. S17)."""
    # 1. Zero-tip remanence at 293 K
    cfg_rem = figs17_rt_cgt_wrinkle_config(
        temperature_K=293.0,
        tip_polarity="none",
        engine=engine,  # type: ignore[arg-type]
        device=device,  # type: ignore[arg-type]
    )
    res_rem, metrics_rem = run_cgt_wrinkle_native(
        cfg_rem,
        output_dir=tmp_path / f"figs17_{engine}_{device}_remanence",
        initial_m_dir=(0.05, 0.0, 0.998749217771909),
    )
    assert res_rem.status in {"completed", "converged", "ok"}
    assert metrics_rem.mean_abs_m_flank < 0.02
    assert metrics_rem.mean_mz_crest > 0.30

    # 2. Downward tip reverses crest from +z to -z
    cfg_down = figs17_rt_cgt_wrinkle_config(
        temperature_K=293.0,
        tip_polarity="down",
        tip_lift_m=30.0 * NM,
        engine=engine,  # type: ignore[arg-type]
        device=device,  # type: ignore[arg-type]
    )
    res_down, metrics_down = run_cgt_wrinkle_native(
        cfg_down,
        output_dir=tmp_path / f"figs17_{engine}_{device}_tip_down",
        initial_m_dir=(0.05, 0.0, 0.998749217771909),
    )
    assert res_down.status in {"completed", "converged", "ok"}
    assert metrics_down.mean_mz_crest < -0.30
    assert metrics_down.crest_phase_deg * metrics_rem.crest_phase_deg < 0.0

    # 3. Upward tip restores crest to +z from -z initial state
    cfg_up = figs17_rt_cgt_wrinkle_config(
        temperature_K=293.0,
        tip_polarity="up",
        tip_lift_m=30.0 * NM,
        engine=engine,  # type: ignore[arg-type]
        device=device,  # type: ignore[arg-type]
    )
    res_up, metrics_up = run_cgt_wrinkle_native(
        cfg_up,
        output_dir=tmp_path / f"figs17_{engine}_{device}_tip_up",
        initial_m_dir=(0.05, 0.0, -0.998749217771909),
    )
    assert res_up.status in {"completed", "converged", "ok"}
    assert metrics_up.mean_mz_crest > +0.30
    assert metrics_up.crest_phase_deg * metrics_down.crest_phase_deg < 0.0
