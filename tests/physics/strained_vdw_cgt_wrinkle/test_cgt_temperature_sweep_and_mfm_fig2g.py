"""Task 8 qualification tests: CGT temperature sweep (4-140 K) and Fig. 2g non-monotonic MFM contrast peak.

Reproduces O'Neill et al. (ACS Nano 17, 735-742, 2023) Fig. 2:
1. At T = 4 K (< Tc_bulk = 61 K): flat CGT flanks stabilize nonzero out-of-plane PMA stripe domains.
2. Above Tc_bulk = 61 K (T = 75-115 K, peak strain ~ 1.5%): flat flanks become paramagnetic
   (|m_flank| < 0.02) while the strained wrinkle crest remains strongly ferromagnetic (|m_crest| > 0.5).
3. Dual-pass terrain-following MFM phase contrast exhibits a non-monotonic peak right above
   Tc_bulk = 61 K (Delta_phi_pp(68-85 K) > Delta_phi_pp(4 K)) before vanishing above Tc'(crest).
"""

from __future__ import annotations

import math
import os
import sys
from pathlib import Path

import numpy as np
import pytest

_THIS_DIR = str(Path(__file__).resolve().parent)
if _THIS_DIR not in sys.path:
    sys.path.insert(0, _THIS_DIR)

from scenario_cgt_wrinkle_pbc import (
    CGT_BULK_TC_K,
    NM,
    build_cgt_wrinkle_study,
    fig2g_cgt_wrinkle_config,
    has_native_runtime_core,
    has_wrinkle_dsl_support,
    run_cgt_wrinkle_native,
    simulate_cgt_wrinkle_reduced_llb,
)


def test_fig2g_wrinkle_strain_calibration_and_geometry_regularity():
    cfg = fig2g_cgt_wrinkle_config(temperature_K=75.0)
    # Peak outer strain sits squarely in O'Neill et al. Fig. 2g window (~1.5%)
    assert 0.013 <= cfg.peak_outer_strain() <= 0.018
    # Focal caustic guard: (h/2) * max|kappa| < 1
    max_kappa = cfg.amplitude_m / (cfg.ridge_sigma_m**2)
    assert 0.5 * cfg.thickness_m * max_kappa < 0.1
    assert cfg.tc_profile(np.array([0.0]))[0] == pytest.approx(126.0, abs=1e-9)
    assert cfg.tc_profile(np.array([300.0 * NM]))[0] < 61.1


@pytest.mark.skipif(
    not has_wrinkle_dsl_support(),
    reason="Waiting for Task 1-5 Python DSL exports (WrinkleShell, LLBDynamics, StrainThermodynamicLaw)",
)
def test_fig2g_scenario_dsl_and_problem_ir_contract():
    import fullmag.world as world

    cfg = fig2g_cgt_wrinkle_config(temperature_K=85.0, engine="fem", device="gpu")
    _study, _body, shell = build_cgt_wrinkle_study(cfg, build_fem_mesh=False)

    eps_crest = shell.evaluate_strain(0.0, 0.0, cfg.crest_top_z_m)
    assert 0.013 <= eps_crest <= 0.020

    problem = world._build_problem(study_kind="time_evolution")
    ir = problem.to_ir(
        requested_backend="fem",
        execution_mode="strict",
        execution_precision="double",
    )

    entries = ir["geometry"]["entries"]
    assert any(entry.get("kind") == "wrinkle_shell" for entry in entries)
    mat = ir["materials"][0]
    assert mat["exchange_stiffness_perp"] == pytest.approx(cfg.a_perp_Jpm)
    param_fields = {f["parameter"]: f for f in ir.get("material_parameter_fields", [])}
    assert "tc" in param_fields
    assert "dind" in param_fields
    assert "anisotropy_axis" in param_fields
    assert ir["study"]["dynamics"]["kind"] == "llb"
    assert ir["study"]["dynamics"]["temperature_k"] == pytest.approx(85.0)
    assert ir["study"]["dynamics"]["spin_s"] == pytest.approx(1.5)
    assert ir["pbc"]["axes"] == ["open", "periodic", "open"]
    assert ir["pbc"]["demag"] == "periodic_airbox_k0"


def test_fig2g_4k_stripe_domains_and_nonmonotonic_mfm_contrast_peak_reduced_llb():
    """Full physics verification of 4 K PMA stripe stability, >61 K ridge localization, and Fig. 2g MFM peak."""
    nx = 61
    cfg_4k = fig2g_cgt_wrinkle_config(temperature_K=4.0)
    xs = np.linspace(-0.5 * cfg_4k.width_m, 0.5 * cfg_4k.width_m, nx, dtype=np.float64)
    n_hat = cfg_4k.surface_normal(xs)

    # 1. At T = 4 K (< Tc_bulk = 61 K): flat flanks stabilize multi-domain PMA stripes!
    # Seed alternating +n / -n domains with wavelength 120 nm on flat wings and +n on crest
    stripe_sign = np.where(np.abs(xs) < 90.0 * NM, 1.0, np.where(np.cos(2.0 * math.pi * xs / (120.0 * NM)) >= 0.0, 1.0, -1.0))
    m_stripe_seed = 0.95 * stripe_sign[:, None] * n_hat
    _, m_4k_stripe, metrics_4k_stripe = simulate_cgt_wrinkle_reduced_llb(
        cfg_4k,
        nx=nx,
        initial_m=m_stripe_seed,
        n_steps=1500,
        dt_s=1.0e-13,
    )
    assert metrics_4k_stripe.mean_abs_m_flank > 0.85
    assert metrics_4k_stripe.mean_abs_m_crest > 0.85
    # Both positive and negative PMA domains survive on the flat CGT flanks at 4 K
    assert metrics_4k_stripe.min_mz_flank < -0.5
    assert metrics_4k_stripe.max_mz_flank > 0.5
    assert np.all(np.isfinite(m_4k_stripe))

    # 2. Temperature sweep across Tc_bulk = 61 K up to above Tc_crest = 126 K
    # At T < 61 K, ferromagnetic flanks screen the stray-field contrast;
    # right above 61 K (68-85 K), flat flanks turn paramagnetic (|m_flank| < 0.02),
    # unscreening the strained wrinkle ridge (|m_crest| > 0.5) and producing the Fig. 2g MFM peak!
    sweep_temps = (4.0, 50.0, 68.0, 75.0, 85.0, 105.0, 120.0, 140.0)
    results = {}
    for temp_k in sweep_temps:
        cfg_t = fig2g_cgt_wrinkle_config(temperature_K=temp_k)
        _, _, metrics_t = simulate_cgt_wrinkle_reduced_llb(
            cfg_t,
            nx=nx,
            n_steps=2000,
            dt_s=1.0e-13,
        )
        results[temp_k] = metrics_t

    # Above Tc_bulk = 61 K (68-85 K): flanks paramagnetic, crest ferromagnetic
    for temp_k in (68.0, 75.0, 85.0):
        assert results[temp_k].mean_abs_m_flank < 0.02
        assert results[temp_k].mean_abs_m_crest > 0.50

    # Above Tc_crest = 126 K (140 K): entire sample paramagnetic
    assert results[140.0].mean_abs_m_crest < 0.02
    assert results[140.0].mean_abs_m_flank < 0.02

    # Non-monotonic Fig. 2g MFM contrast peak right above Tc_bulk = 61 K (both ridge-to-flank and peak-to-peak!)
    peak_above_tc = max(
        results[68.0].ridge_to_flank_contrast_deg,
        results[75.0].ridge_to_flank_contrast_deg,
        results[85.0].ridge_to_flank_contrast_deg,
    )
    peak_pp_above_tc = max(
        results[68.0].peak_to_peak_phase_deg,
        results[75.0].peak_to_peak_phase_deg,
        results[85.0].peak_to_peak_phase_deg,
    )
    assert peak_above_tc > results[4.0].ridge_to_flank_contrast_deg
    assert peak_above_tc > results[50.0].ridge_to_flank_contrast_deg
    assert peak_above_tc > results[120.0].ridge_to_flank_contrast_deg
    assert peak_pp_above_tc > results[4.0].peak_to_peak_phase_deg
    assert peak_pp_above_tc > results[50.0].peak_to_peak_phase_deg
    assert results[140.0].ridge_to_flank_contrast_deg < 0.05 * peak_above_tc
    assert CGT_BULK_TC_K == 61.0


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
def test_fig2g_native_runtime_temperature_sweep_and_mfm_peak(tmp_path: Path, engine: str, device: str):
    """End-to-end native Fullmag solver qualification for Fig. 2g (4 K, 75 K, 85 K, 140 K)."""
    metrics_by_t = {}
    for temp_k in (4.0, 75.0, 85.0, 140.0):
        cfg = fig2g_cgt_wrinkle_config(
            temperature_K=temp_k,
            engine=engine,  # type: ignore[arg-type]
            device=device,  # type: ignore[arg-type]
        )
        run_dir = tmp_path / f"fig2g_{engine}_{device}_{int(temp_k)}K"
        result, metrics = run_cgt_wrinkle_native(cfg, output_dir=run_dir)
        assert result.status in {"completed", "converged", "ok"}
        metrics_by_t[temp_k] = metrics

    # 4 K: both wings and crest are ferromagnetic
    assert metrics_by_t[4.0].mean_abs_m_flank > 0.75
    assert metrics_by_t[4.0].mean_abs_m_crest > 0.75

    # 75-85 K: flat wings collapse to paramagnetic while strained ridge stays ferromagnetic
    assert metrics_by_t[75.0].mean_abs_m_flank < 0.02
    assert metrics_by_t[75.0].mean_abs_m_crest > 0.50
    assert metrics_by_t[85.0].mean_abs_m_flank < 0.02
    assert metrics_by_t[85.0].mean_abs_m_crest > 0.50

    # Non-monotonic MFM contrast peak above Tc_bulk = 61 K
    peak_above_tc = max(
        metrics_by_t[75.0].ridge_to_flank_contrast_deg,
        metrics_by_t[85.0].ridge_to_flank_contrast_deg,
    )
    assert peak_above_tc > metrics_by_t[4.0].ridge_to_flank_contrast_deg
    assert metrics_by_t[140.0].mean_abs_m_crest < 0.05


@pytest.mark.skipif(
    not (has_wrinkle_dsl_support() and has_native_runtime_core()),
    reason="Requires compiled native runtime (_fullmag_core) and Task 1-6 DSL inside Docker dev",
)
def test_fig2g_native_fem_gpu_vs_cpu_fp64_parity(tmp_path: Path):
    """Task 8 Step 3: verify FEM GPU FP64 (cuDSS) vs FEM CPU FP64 parity on 85 K CGT wrinkle + MFM."""
    from dataclasses import replace

    # 200 fixed-step coupled 3D FEM LLB + vdW exchange + DMI + periodic Robin airbox steps (10 ps)
    # prove strict GPU FP64 (cuDSS) vs CPU FP64 parity without slow multi-thousand-step CPU solves.
    cfg_gpu = replace(
        fig2g_cgt_wrinkle_config(temperature_K=85.0, engine="fem", device="gpu"),
        integrator="heun",
        dt_s=5.0e-14,
        until_s=1.0e-11,
    )
    cfg_cpu = replace(
        fig2g_cgt_wrinkle_config(temperature_K=85.0, engine="fem", device="cpu"),
        integrator="heun",
        dt_s=5.0e-14,
        until_s=1.0e-11,
    )

    res_gpu, m_gpu = run_cgt_wrinkle_native(cfg_gpu, output_dir=tmp_path / "parity_fem_gpu_85K")
    res_cpu, m_cpu = run_cgt_wrinkle_native(cfg_cpu, output_dir=tmp_path / "parity_fem_cpu_85K")
    assert res_gpu.status in {"completed", "converged", "ok"}
    assert res_cpu.status in {"completed", "converged", "ok"}

    assert abs(m_gpu.mean_abs_m_crest - m_cpu.mean_abs_m_crest) < 1.0e-3
    assert abs(m_gpu.mean_abs_m_flank - m_cpu.mean_abs_m_flank) < 1.0e-3
    np.testing.assert_allclose(
        m_gpu.mfm_result.phase_deg,
        m_cpu.mfm_result.phase_deg,
        rtol=5.0e-3,
        atol=1.0e-2,
    )
