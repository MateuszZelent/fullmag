"""Unit and physics-gate tests for nonlinear spin-texture spectroscopy (Task 18 / Note 1080)."""

from __future__ import annotations

import hashlib
import json
import math
from pathlib import Path

import numpy as np
import pytest

from fullmag.analysis.nonlinear_spectroscopy import (
    BicoherenceConfig,
    ThreeMagnonBicoherenceResult,
    analyze_driven_frc_backbone,
    compute_hilbert_instantaneous_frequency,
    compute_three_magnon_bicoherence,
    correlate_core_energy_and_polarity_events,
    load_floquet_stability_overlay,
    resample_to_uniform_grid,
    validate_uniform_time_axis,
)


# ── 1. Uniform Time-Axis Gate & Explicit Resampling ──────────────────────────


def test_uniform_time_validation_and_explicit_resampling_nyquist_bound() -> None:
    dt = 5.0e-12
    t_uni = np.arange(200, dtype=np.float64) * dt
    info = validate_uniform_time_axis(t_uni)
    assert info.dt_s == pytest.approx(dt, rel=1e-12)
    assert info.nyquist_hz == pytest.approx(0.5 / dt, rel=1e-12)

    t_jit = t_uni.copy()
    t_jit[50] += 2e-5 * dt  # 20x above 1e-6 jitter bound
    with pytest.raises(ValueError, match="nonuniform"):
        validate_uniform_time_axis(t_jit)

    # Explicit resampling creates a flagged resampled dataset without claiming lost bandwidth
    t_adapt = np.cumsum(np.where(np.arange(200) % 2 == 0, 4e-12, 8e-12))
    sig = np.sin(2.0 * math.pi * 10e9 * t_adapt)
    resampled = resample_to_uniform_grid(t_adapt, sig, dt_s=2e-12)
    assert resampled.is_resampled is True
    # Worst gap in source was 8 ps => source-limited Nyquist is 0.5 / 8 ps = 62.5 GHz (not 250 GHz!)
    assert resampled.effective_nyquist_hz == pytest.approx(0.5 / 8e-12, rel=1e-12)


# ── 2. Hilbert Envelope, Instantaneous Frequency & Ring-Down Backbone ────────


def test_hilbert_instantaneous_frequency_ringdown_backbone_and_masking() -> None:
    """Nonlinear ring-down with omega(p) = omega_0 + N * A(t)^2 recovers f_inst(t), masks low-amp tail, and fits N."""
    dt = 2.0e-12
    nt = 4000  # 8 ns
    t = np.arange(nt, dtype=np.float64) * dt
    f0_hz = 4.0e9
    omega_0 = 2.0 * math.pi * f0_hz
    n_shift = 2.0 * math.pi * 1.2e9  # +1.2 GHz at unit amplitude A=1
    tau_decay = 2.0e-9

    amp_true = np.exp(-t / tau_decay)
    # Exact analytical phase: int_0^t (omega_0 + N * exp(-2 u / tau)) du
    phase_true = omega_0 * t + n_shift * (0.5 * tau_decay) * (
        1.0 - np.exp(-2.0 * t / tau_decay)
    )
    signal = amp_true * np.cos(phase_true)

    res = compute_hilbert_instantaneous_frequency(
        t,
        signal,
        min_amplitude_rel=0.08,
        edge_trim_fraction=0.04,
        fit_slavin_tiberkevich=True,
    )
    # Edges and decayed tail (where exp(-t/2ns) < 0.08 => t > 5.05 ns) must be masked out!
    assert not bool(res.valid_mask[0])
    assert not bool(res.valid_mask[-1])
    assert not bool(res.valid_mask[-200])  # late small-amplitude tail masked
    assert math.isnan(float(res.f_inst_masked_hz[-200]))

    # Inside high-SNR interior window, f_inst matches analytical (omega_0 + N * A^2)/(2*pi) within < 0.2%
    mid = slice(300, 1500)
    assert np.all(res.valid_mask[mid])
    f_expected_mid = f0_hz + (n_shift / (2.0 * math.pi)) * (amp_true[mid] ** 2)
    assert np.allclose(res.f_inst_hz[mid], f_expected_mid, rtol=2e-3)

    # Slavin-Tiberkevich backbone fit recovers omega_0 and N
    assert res.backbone_fit is not None
    assert res.backbone_fit.omega_0_rad_s == pytest.approx(omega_0, rel=3e-3)
    assert res.backbone_fit.nonlinear_shift_n_rad_s == pytest.approx(n_shift, rel=1e-2)


# ── 3. Driven-FRC Foldover & Slavin–Tiberkevich Fit (0843) ───────────────────


def test_driven_frc_foldover_limit_points_and_no_unverified_instability_claim() -> None:
    """PALC Driven-FRC curve detects foldover limit points LP, fits omega_0 + N*p only with documented p, and never invents stability without Floquet."""
    omega_0 = 2.0 * math.pi * 5.0e9
    n_coeff = 2.0 * math.pi * 2.5e9  # blue-shift foldover
    gamma_d = 2.0 * math.pi * 0.08e9
    drive_f = 2.0 * math.pi * 0.16e9

    # Exact Slavin-Tiberkevich steady-state PALC curve: (omega - omega_0 - N*p)^2 + gamma^2 = F^2 / p
    # Sweeping s from -1.5 -> +1.5 takes p from 0.035 -> p_max=4.0 -> 0.035 across both saddle-node LPs!
    s = np.linspace(-1.5, 1.5, 301, dtype=np.float64)
    max_p = (drive_f ** 2) / (gamma_d ** 2)
    p_curve = max_p / (1.0 + 50.0 * (s * s))
    detuning = np.sign(s) * np.sqrt(np.maximum(0.0, (drive_f ** 2) / p_curve - gamma_d ** 2))
    omega_curve = omega_0 + n_coeff * p_curve + detuning
    freqs_hz = omega_curve / (2.0 * math.pi)

    # Refuses backbone fit if power_definition is undocumented/empty
    with pytest.raises(ValueError, match="power_definition"):
        analyze_driven_frc_backbone(
            frequencies_hz=freqs_hz,
            power_p=p_curve,
            power_definition="",
        )

    frc = analyze_driven_frc_backbone(
        frequencies_hz=freqs_hz,
        power_p=p_curve,
        power_definition="normalized_krein_action_p = |c_0|^2",
    )
    assert len(frc.limit_point_indices) == 2  # Two saddle-node foldover turning points!
    # Without Floquet data, stability status MUST remain 'unverified_no_floquet' (never guessed from foldover!)
    assert all(st == "unverified_no_floquet" for st in frc.point_stability)
    assert frc.backbone_fit.omega_0_rad_s == pytest.approx(omega_0, rel=0.03)
    assert frc.backbone_fit.nonlinear_shift_n_rad_s == pytest.approx(n_coeff, rel=0.05)


# ── 4. Three-Magnon Splitting (3MS) Welch Bicoherence & Common-Drive Guard ───


def test_three_magnon_bicoherence_phase_locked_vs_random_phase_and_common_drive_guard() -> None:
    """Gate 1080 §10.5: phase-locked triad yields b^2 > 0.90, random-phase control yields b^2 < 0.15, and common-drive harmonics do not auto-confirm 3MS."""
    seg_len = 256
    dt = 10.0e-12  # fs = 100 GHz, df_seg = 390.625 MHz
    df = 1.0 / (seg_len * dt)
    f1 = 16.0 * df   # 6.25 GHz (exact bin)
    f2 = 24.0 * df   # 9.375 GHz (exact bin)
    fp = f1 + f2     # 40 * df = 15.625 GHz (pump = f1 + f2)

    n_segs = 32
    nt = n_segs * seg_len
    t = np.arange(nt, dtype=np.float64) * dt
    rng = np.random.default_rng(20261225)

    # Build multi-segment signals with per-segment independent carrier phases phi_1, phi_2:
    # - Phase-locked 3MS triad: phi_3 = phi_1 + phi_2 + const => b^2(f1, f2) -> 1.0!
    # - Independent random-phase control: phi_3 independent uniform[-pi, pi) => b^2(f1, f2) -> ~ 1/N_segs < 0.15!
    sig_locked = np.zeros(nt, dtype=np.float64)
    sig_random = np.zeros(nt, dtype=np.float64)
    phi_lock_offset = 0.42

    for k in range(n_segs):
        sl = slice(k * seg_len, (k + 1) * seg_len)
        tk = t[sl]
        p1 = float(rng.uniform(-math.pi, math.pi))
        p2 = float(rng.uniform(-math.pi, math.pi))
        p3_rand = float(rng.uniform(-math.pi, math.pi))

        c1 = np.cos(2.0 * math.pi * f1 * tk + p1)
        c2 = np.cos(2.0 * math.pi * f2 * tk + p2)
        sig_locked[sl] = (
            c1
            + c2
            + np.cos(2.0 * math.pi * fp * tk + p1 + p2 + phi_lock_offset)
            + rng.normal(0.0, 0.05, size=seg_len)
        )
        sig_random[sl] = (
            c1
            + c2
            + np.cos(2.0 * math.pi * fp * tk + p3_rand)
            + rng.normal(0.0, 0.05, size=seg_len)
        )

    # Non-overlapping segments match the independent block realizations cleanly
    cfg = BicoherenceConfig(
        segment_samples=seg_len,
        overlap_fraction=0.0,
        window="hann",
        rng_seed=1080,
    )

    res_locked = compute_three_magnon_bicoherence(
        t,
        sig_locked,
        config=cfg,
        drive_frequencies_hz=[fp],
        axisymmetric_symmetry_verified=True,
        mode_m_by_frequency_hz={f1: +3, f2: -3, fp: 0},
    )
    res_random = compute_three_magnon_bicoherence(
        t,
        sig_random,
        config=cfg,
    )

    assert isinstance(res_locked, ThreeMagnonBicoherenceResult)
    i1 = int(np.argmin(np.abs(res_locked.f_axis_hz - f1)))
    i2 = int(np.argmin(np.abs(res_locked.f_axis_hz - f2)))
    n_f = res_locked.f_axis_hz.size

    b2_locked = float(res_locked.bicoherence_sq[i1 * n_f + i2])
    b2_random = float(res_random.bicoherence_sq[i1 * n_f + i2])
    assert b2_locked > 0.90
    assert b2_random < 0.15

    # Scalar phase locking and declared indices alone cannot confirm spatial modes.
    assert not any(ch.confirmed_3ms for ch in res_locked.detected_channels)
    confirmed = [ch for ch in res_locked.detected_channels if ch.channel_kind == "phase_coupled_candidate"]
    assert any(
        abs(ch.f_pump_hz - fp) < 0.5 * df
        and {round(ch.f_1_hz, 1), round(ch.f_2_hz, 1)} == {round(f1, 1), round(f2, 1)}
        and ch.m_pump == 0
        and (ch.m_1 or 0) + (ch.m_2 or 0) == 0
        for ch in confirmed
    )
    # Random-phase control detects zero confirmed 3MS channels at (f1, f2)
    assert not any(
        ch.confirmed_3ms and abs(ch.f_pump_hz - fp) < 0.5 * df
        for ch in res_random.detected_channels
    )

    # Common-drive false-positive guard:
    # Suppose an external pulse/multi-harmonic drive directly drives f1, f2, and f1+f2 in phase!
    drive_sig = (
        np.cos(2.0 * math.pi * f1 * t)
        + np.cos(2.0 * math.pi * f2 * t)
        + 0.5 * np.cos(2.0 * math.pi * fp * t)
    )
    resp_common_drive = 0.8 * drive_sig + rng.normal(0.0, 0.02, size=nt)
    res_common = compute_three_magnon_bicoherence(
        t,
        resp_common_drive,
        drive_signal=drive_sig,
        drive_frequencies_hz=[f1, f2],
        config=cfg,
    )
    # Must NOT auto-confirm spontaneous 3MS when daughters are directly driven by external RF!
    assert not any(ch.confirmed_3ms for ch in res_common.detected_channels)
    assert any(
        ch.channel_kind == "driven_harmonic_artifact"
        for ch in res_common.detected_channels
    )

    # Single-daughter driven guard (1080 §2.8: f_1 OR f_2 present in H_drive(t)):
    # Case A: single-tone drive at f0 without drive_frequencies_hz generating nonlinear 2*f0, 3*f0
    f0 = 5 * df
    single_tone_drive = np.cos(2.0 * math.pi * f0 * t)
    resp_harmonic_nl = (
        np.cos(2.0 * math.pi * f0 * t)
        + 0.7 * np.cos(2.0 * math.pi * (2.0 * f0) * t)
        + 0.5 * np.cos(2.0 * math.pi * (3.0 * f0) * t)
        + rng.normal(0.0, 0.02, size=nt)
    )
    res_single_tone_harm = compute_three_magnon_bicoherence(
        t,
        resp_harmonic_nl,
        drive_signal=single_tone_drive,
        config=cfg,
        mode_m_by_frequency_hz={f0: +1, 2.0 * f0: -1, 3.0 * f0: 0},
    )
    assert not any(ch.confirmed_3ms for ch in res_single_tone_harm.detected_channels)
    assert any(
        ch.channel_kind == "driven_harmonic_artifact"
        for ch in res_single_tone_harm.detected_channels
    )

    # Case B: driven sideband mixing (f0 + f_free -> f0 + f_free) where ONLY f0 is in H_drive(t)
    f_free = 14 * df
    resp_sideband = np.zeros(nt, dtype=np.float64)
    for k in range(n_segs):
        sl = slice(k * seg_len, (k + 1) * seg_len)
        tk = t[sl]
        phi_free = float(rng.uniform(-math.pi, math.pi))
        resp_sideband[sl] = (
            np.cos(2.0 * math.pi * f0 * tk)
            + np.cos(2.0 * math.pi * f_free * tk + phi_free)
            + 0.8 * np.cos(2.0 * math.pi * (f0 + f_free) * tk + phi_free)
            + rng.normal(0.0, 0.02, size=seg_len)
        )
    res_sideband = compute_three_magnon_bicoherence(
        t,
        resp_sideband,
        drive_signal=single_tone_drive,
        config=cfg,
        mode_m_by_frequency_hz={f0: 0, f_free: +2, f0 + f_free: +2},
    )
    assert not any(ch.confirmed_3ms for ch in res_sideband.detected_channels)
    assert any(
        ch.channel_kind == "driven_harmonic_artifact"
        for ch in res_sideband.detected_channels
    )

    # Pump-only data still require spatial evidence for confirmation.
    pump_only_drive = np.cos(2.0 * math.pi * fp * t)
    res_spont_with_pump = compute_three_magnon_bicoherence(
        t,
        sig_locked,
        drive_signal=pump_only_drive,
        drive_frequencies_hz=[fp],
        config=cfg,
        axisymmetric_symmetry_verified=True,
        mode_m_by_frequency_hz={f1: +3, f2: -3, fp: 0},
    )
    assert not any(ch.confirmed_3ms for ch in res_spont_with_pump.detected_channels)


# ── 5. Certified Floquet Stability Integration (0844 / 0853) ─────────────────


def _sha(label: str) -> str:
    return hashlib.sha256(label.encode("utf-8")).hexdigest()


def test_floquet_stability_overlay_respects_growth_sign_resolution_and_crossings(
    tmp_path: Path,
) -> None:
    """Integrates floquet_stability_crossings and marks points inside +-growth_sign_resolution_per_s as unresolved."""
    omega = 2.0 * math.pi * 5.0e9
    hill_err = 1.0e-9
    orbit_err = 2.0e-9
    ref_err = 1.0e-7
    rep_err = 1.0e-7
    # Exact formula from parametric_stability._spectral_error_resolution:
    res_band = max(omega, 1.0) * (max(hill_err, orbit_err, ref_err, rep_err) + 1.0e-8)

    manifest = {
        "schema_version": "fullmag.floquet_stability.v1",
        "state": "completed",
        "spectra": "spectra.jsonl",
        "source_orbit_stage_id": "frc_vortex",
        "source_orbit_kind": "driven_frc",
        "goldstone_policy": "autonomous_source_only",
        "source_physics_sha256": _sha("phys"),
        "sample_count": 3,
        "parameters": {
            "modulation_q_grid": [[0.0, 0.0, 0.0]],
            "num_exponents": 2,
        },
        "source_orbit_parameters": {
            "llg_residual_rtol": 1.0e-4,
        },
    }
    (tmp_path / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")

    # 3 continuation points: stable (-5 * res_band) -> near_neutral (+0.3 * res_band) -> unstable (+6 * res_band)
    growths = [-5.0 * res_band, +0.3 * res_band, +6.0 * res_band]
    signs = ["negative", "near_neutral", "positive"]
    lines: list[str] = []
    for idx, (g_val, s_lbl) in enumerate(zip(growths, signs)):
        exps = [[g_val, 0.0], [-10.0 * res_band, 0.1 * omega]]
        mults = [
            [
                math.exp(2.0 * math.pi * e[0] / omega) * math.cos(2.0 * math.pi * e[1] / omega),
                math.exp(2.0 * math.pi * e[0] / omega) * math.sin(2.0 * math.pi * e[1] / omega),
            ]
            for e in exps
        ]
        rec = {
            "source_point_index": idx,
            "source_point_certificate_sha256": _sha(f"pt-{idx}"),
            "source_phase_samples_sha256": _sha(f"ph-{idx}"),
            "pump_angular_frequency_rad_s": omega,
            "modulation_q_rad_per_m": [0.0, 0.0, 0.0],
            "analysis": {
                "active_node_count": 4,
                "exponents_per_s": exps,
                "multipliers": mults,
                "max_growth_per_s": g_val,
                "growth_sign_resolution_per_s": res_band,
                "leading_exponent_sign": s_lbl,
                "max_backward_error": hill_err,
                "orbit_relative_gilbert_residual": orbit_err,
                "spectrum_refinement_relative_error": ref_err,
                "maximum_outer_harmonic_fraction": 1.0e-5,
                "replica_shift_relative_error": rep_err,
            },
        }
        lines.append(json.dumps(rec))
    (tmp_path / "spectra.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")

    overlay = load_floquet_stability_overlay(tmp_path)
    assert overlay.source_orbit_stage_id == "frc_vortex"
    assert len(overlay.crossings) == 1
    assert overlay.crossings[0].before.point_index == 0
    assert overlay.crossings[0].after.point_index == 2
    assert [pt.classified_stability for pt in overlay.points] == [
        "stable",
        "unresolved_within_band",
        "unstable",
    ]


# ── 6. Core-Local Energy E_core(t) & V-AV Polarity-Switch Correlation ────────


def test_core_energy_and_vav_polarity_switch_correlation() -> None:
    dt = 2.0e-12  # 2 ps (within <= 5 ps V-AV resolution gate)
    nt = 100
    t = np.arange(nt, dtype=np.float64) * dt
    # Core energy ramps up to V-AV nucleation peak at index 45, then drops sharply as polarity reverses +1 -> -1
    e_core = 1.2e-18 + 1.8e-18 * np.exp(-((t - 45 * dt) / (6 * dt)) ** 2)
    e_core[47:] -= 0.4e-18
    polarity = np.where(np.arange(nt) < 46, 1, -1)
    q_trace = 0.5 * polarity.astype(np.float64)
    core_counts = np.ones(nt, dtype=int)
    core_counts[44:47] = 3  # transient V + V_new + AV triplet!

    # Rejects passing whole-sample energy in place of moving-aperture E_core
    with pytest.raises(ValueError, match="aperture"):
        correlate_core_energy_and_polarity_events(
            t,
            e_core,
            polarity=polarity,
            q_trace=q_trace,
            energy_scope="whole_sample",  # type: ignore[arg-type]
        )

    corr = correlate_core_energy_and_polarity_events(
        t,
        e_core,
        polarity=polarity,
        q_trace=q_trace,
        core_counts=core_counts,
        aperture_radius_m=16.0e-9,
        energy_scope="core_aperture",
    )
    assert len(corr.switch_events) == 1
    ev = corr.switch_events[0]
    assert ev.polarity_before == 1
    assert ev.polarity_after == -1
    assert ev.vav_triplet_observed is True
    assert ev.peak_core_energy_j > 2.8e-18
    assert ev.energy_drop_j > 1.0e-18
