"""Unit tests for W0-W5 wave-texture backaction, comoving breathing check, and STFT collision gating (Task 15)."""

from __future__ import annotations

import math
import numpy as np
import pytest

from fullmag.analysis.textures.backaction import (
    WaveguideControlRun,
    align_waveguide_control_protocol,
    analyze_moving_texture_scattering,
    decompose_comoving_core_field,
)


def _analytic_neel_skyrmion_field(
    grid_x: np.ndarray,
    grid_y: np.ndarray,
    cx: float,
    cy: float,
    radius: float,
    wall_width: float,
) -> np.ndarray:
    """Smooth 2D Neel skyrmion magnetization profile (Ny, Nx, 3) with unit norm."""
    dx = grid_x[None, :] - cx
    dy = grid_y[:, None] - cy
    r = np.hypot(dx, dy)
    phi = np.arctan2(dy, dx)
    # Smooth 2*arctan(exp(...)) or tanh domain wall profile free of cusp at r=0:
    # Using smooth rational/soliton ansatz theta(r) = 2 * arctan((radius / max(r, eps))^2) -> Wait:
    # 2 * arctan(sinh(radius / w) / sinh(r / w)) is smooth C^infinity everywhere including r = 0!
    u = np.sinh(radius / wall_width) / np.maximum(np.sinh(r / wall_width), 1.0e-12)
    theta = np.where(r <= 1.0e-15, math.pi, 2.0 * np.arctan(u))
    sin_t = np.sin(theta)
    mx = sin_t * np.cos(phi)
    my = sin_t * np.sin(phi)
    mz = np.cos(theta)
    return np.stack([mx, my, mz], axis=-1)


def test_pure_rigid_translation_produces_zero_spurious_breathing() -> None:
    # 120 x 120 grid with 2 nm spacing (240 nm x 240 nm)
    dx_cell = 2.0e-9
    grid_x = np.arange(120, dtype=np.float64) * dx_cell
    grid_y = np.arange(120, dtype=np.float64) * dx_cell
    r0_sk = 22.0e-9
    w_sk = 7.0e-9

    # Sub-pixel non-grid-aligned rigid translation across 15 frames!
    nt = 15
    times = np.linspace(0.0, 1.4e-9, nt)
    centers = np.column_stack(
        [
            100.0e-9 + 28.37e-9 * (times / times[-1]),
            110.0e-9 - 14.61e-9 * (times / times[-1]),
        ]
    )
    snapshots_rigid = np.stack(
        [
            _analytic_neel_skyrmion_field(grid_x, grid_y, float(c[0]), float(c[1]), r0_sk, w_sk)
            for c in centers
        ],
        axis=0,
    )

    res_rigid = decompose_comoving_core_field(
        snapshots_rigid,
        centers,
        grid_x_m=grid_x,
        grid_y_m=grid_y,
        valid_aperture_radius_m=55.0e-9,
    )
    assert res_rigid.interpolation_method == "bicubic_spline"
    assert np.all(res_rigid.aperture_valid_mask)
    # Pure rigid subpixel translation MUST NOT produce spurious breathing!
    rel_radius_jitter = np.max(np.abs(res_rigid.comoving_radius_delta_m)) / r0_sk
    assert rel_radius_jitter < 5.0e-4
    assert float(np.max(np.abs(res_rigid.breathing_amplitude))) < 5.0e-4

    # Conversely, a genuine 8% breathing oscillation superimposed on the SAME translation IS detected!
    delta_r_true = 0.08 * r0_sk * np.sin(2.0 * math.pi * times / times[-1])
    snapshots_breath = np.stack(
        [
            _analytic_neel_skyrmion_field(
                grid_x, grid_y, float(c[0]), float(c[1]), float(r0_sk + dr), w_sk
            )
            for c, dr in zip(centers, delta_r_true)
        ],
        axis=0,
    )
    res_breath = decompose_comoving_core_field(
        snapshots_breath,
        centers,
        grid_x_m=grid_x,
        grid_y_m=grid_y,
        valid_aperture_radius_m=55.0e-9,
    )
    assert np.allclose(res_breath.comoving_radius_delta_m, delta_r_true, atol=0.15e-9)
    assert float(np.max(np.abs(res_breath.breathing_amplitude))) > 20.0 * float(
        np.max(np.abs(res_rigid.breathing_amplitude))
    )


def test_w0_w5_control_protocol_alignment_and_transient_velocity_reversal() -> None:
    times = np.linspace(0.0, 2.0e-9, 201)
    # Upstream probe at s = -200 nm, core initially at s = 0 nm, group velocity = 1000 m/s -> arrival at 0.2 ns + packet peak
    t_packet_probe = 0.30e-9
    vg = 1000.0
    expected_arrival = t_packet_probe + 200.0e-9 / vg  # 0.50 ns

    w0_probe = 1.0e-6 * np.ones_like(times)  # small static numerical drift
    packet_env = np.exp(-0.5 * ((times - t_packet_probe) / 0.08e-9) ** 2)
    w1_probe = w0_probe + packet_env * np.cos(2.0 * math.pi * 12.0e9 * times)

    # W2: skyrmion without wave has slight intrinsic thermal/boundary drift (+1 m/s)
    s_w2 = 1.0 * times
    # W4: free skyrmion with wave pulls backward (-x) initially, then reverses forward (+x)!
    tau = np.maximum(0.0, times - expected_arrival)
    s_w4 = s_w2 - 4.0e-9 * np.sin(2.0 * math.pi * tau / 1.2e-9) * np.exp(-tau / 1.5e-9)

    runs = {
        "W0": WaveguideControlRun(case_id="W0", times_s=times, upstream_probe_signal=w0_probe),
        "W1": WaveguideControlRun(case_id="W1", times_s=times, upstream_probe_signal=w1_probe),
        "W2": WaveguideControlRun(case_id="W2", times_s=times, trajectory_s_m=s_w2),
        "W3": WaveguideControlRun(
            case_id="W3",
            times_s=times,
            upstream_probe_signal=w1_probe,
            trajectory_s_m=np.zeros_like(times),
            has_pinning_trap=True,
        ),
        "W4": WaveguideControlRun(
            case_id="W4",
            times_s=times,
            upstream_probe_signal=w1_probe,
            trajectory_s_m=s_w4,
        ),
        "W5": WaveguideControlRun(
            case_id="W5",
            times_s=times,
            upstream_probe_signal=w1_probe,
            trajectory_s_m=-s_w4,
            drive_direction=-1,
        ),
    }

    aligned = align_waveguide_control_protocol(
        runs,
        core_initial_s_m=0.0,
        upstream_probe_s_m=-200.0e-9,
        group_velocity_m_s=vg,
    )
    assert aligned.wave_arrival_time_s == pytest.approx(expected_arrival, abs=0.02e-9)
    assert aligned.aligned_times_s[0] == pytest.approx(-aligned.wave_arrival_time_s)
    assert np.allclose(aligned.net_wave_displacement_s_m, s_w4 - s_w2, atol=1.0e-18)
    # Velocity exhibits both negative and positive values (no single-sign assumption!)
    assert float(np.min(aligned.net_wave_velocity_s_m_s)) < -5.0
    assert float(np.max(aligned.net_wave_velocity_s_m_s)) > 2.0
    # W3 used a pinning trap without W1_trap -> warning recorded, and quantitative magnonic force withheld!
    assert "unmatched_w3_pinning_trap" in aligned.warnings
    assert not aligned.magnonic_force_attributed
    missing_control = align_waveguide_control_protocol({"W4": runs["W4"]})
    assert missing_control.net_wave_displacement_s_m is None
    assert missing_control.net_wave_velocity_s_m_s is None
    assert "missing_w2_no_wave_drift_control" in missing_control.warnings


def test_moving_scattering_sidebands_and_probe_collision_window_rejection() -> None:
    nt = 1000
    dt = 4.0e-12  # 4 ns total, fs = 250 GHz
    times = np.arange(nt, dtype=np.float64) * dt
    f_in = 15.0e9
    f_mod = 2.5e9  # breathing/Doppler modulation sidebands at 12.5 GHz and 17.5 GHz!

    inc = np.cos(2.0 * math.pi * f_in * times)
    # Transmitted wave modulated by oscillating/moving texture -> elastic carrier + sidebands
    trans = (0.70 + 0.35 * np.cos(2.0 * math.pi * f_mod * times)) * np.cos(
        2.0 * math.pi * f_in * times - 0.4
    )
    refl = 0.25 * np.cos(2.0 * math.pi * f_in * times + 0.8)

    # Downstream probe is at s = +150 nm.
    # Core drifts from s = 0 nm to s = +145 nm near the end (t > 3.2 ns), colliding with probe margin!
    core_s = np.where(
        times < 3.0e-9,
        20.0 * times,  # 0 .. 60 nm (well clear of +150 nm)
        60.0e-9 + 95.0e-9 * ((times - 3.0e-9) / 1.0e-9),  # reaches 155 nm -> crosses probe!
    )
    core_r = np.full(nt, 18.0e-9, dtype=np.float64)

    res = analyze_moving_texture_scattering(
        times_s=times,
        incident_signal=inc,
        transmitted_signal=trans,
        reflected_signal=refl,
        core_s_m=core_s,
        core_radius_m=core_r,
        probe_positions_s_m=(-150.0e-9, 150.0e-9),
        window_duration_s=0.8e-9,
        window_step_s=0.4e-9,
        probe_exclusion_margin_m=12.0e-9,
        wave_separation_valid=np.ones(nt, dtype=bool),
        carrier_frequency_hz=f_in,
    )
    # Early windows are accepted, late windows colliding with s = +150 nm probe MUST be rejected!
    accepted_flags = [w.accepted for w in res.windows]
    assert any(accepted_flags)
    assert not all(accepted_flags)
    rejected_reasons = {w.reason_code for w in res.windows if not w.accepted}
    assert "probe_core_collision" in rejected_reasons

    # Sideband power around f_in = 15 GHz detects inelastic sidebands at +-2.5 GHz!
    assert res.sideband_power > 0.0
    assert res.sideband_ratio == pytest.approx(0.5 * (0.35**2) / (0.70**2 + 0.5 * (0.35**2)), rel=0.08)
    detected_offsets = np.abs(res.dominant_sideband_offsets_hz)
    assert np.any(np.abs(detected_offsets - f_mod) <= 0.6e9)


def test_non_stationary_transmission_withheld_and_backaction_config() -> None:
    from fullmag.analysis.textures.backaction import BackactionConfig

    cfg = BackactionConfig(comoving_aperture_m=45.0e-9)
    assert cfg.comoving_aperture_m == 45.0e-9
    with pytest.raises(ValueError, match="comoving_aperture_m"):
        BackactionConfig(comoving_aperture_m=-1.0)

    nt = 800
    dt = 5.0e-12
    times = np.arange(nt, dtype=np.float64) * dt
    f_in = 10.0e9
    inc = np.cos(2.0 * math.pi * f_in * times)
    # Strongly time-varying transmission envelope (0.2 -> 0.9) as skyrmion deforms
    env = 0.2 + 0.7 * (times / times[-1])
    trans = env * np.cos(2.0 * math.pi * f_in * times)
    refl = np.sqrt(1.0 - env**2) * np.cos(2.0 * math.pi * f_in * times)

    res = analyze_moving_texture_scattering(
        times_s=times,
        incident_signal=inc,
        transmitted_signal=trans,
        reflected_signal=refl,
        core_s_m=np.zeros(nt, dtype=np.float64),
        core_radius_m=15.0e-9,
        probe_positions_s_m=(-200.0e-9, 200.0e-9),
        wave_separation_valid=np.ones(nt, dtype=bool),
        window_duration_s=0.8e-9,
        window_step_s=0.4e-9,
        carrier_frequency_hz=f_in,
    )
    assert not res.is_stationary
    assert res.stationary_transmission is None
    assert res.stationary_reason_code == "non_stationary_scattering"

