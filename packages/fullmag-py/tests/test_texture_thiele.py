"""Unit and physics-gate tests for massless & massive Thiele inverse trajectory fitting (Task 13 / Note 1080)."""

from __future__ import annotations

import math

import numpy as np
import pytest

from fullmag.analysis.thiele import (
    ThieleFitConfig,
    ThieleTrajectoryFitResult,
    fit_thiele_trajectory,
    predict_thiele_trajectory,
)


def _integrate_massive_thiele_rk4(
    timestamps_s: np.ndarray,
    *,
    r0_m: tuple[float, float],
    v0_m_s: tuple[float, float],
    g_z: float,
    mass_kg: float,
    d_eff_2x2: np.ndarray,
    kappa_2x2: np.ndarray,
    force_fn=None,
    u_s_m_s: tuple[float, float] = (0.0, 0.0),
) -> tuple[np.ndarray, np.ndarray]:
    """High-accuracy RK4 integrator for massive Thiele equation ground-truth generation."""
    nt = timestamps_s.size
    pos = np.zeros((nt, 2), dtype=np.float64)
    vel = np.zeros((nt, 2), dtype=np.float64)
    pos[0] = r0_m
    vel[0] = v0_m_s
    us = np.asarray(u_s_m_s, dtype=np.float64)

    def _acc(t: float, r: np.ndarray, v: np.ndarray) -> np.ndarray:
        f_ext = (
            np.asarray(force_fn(t), dtype=np.float64)
            if force_fn is not None
            else np.zeros(2, dtype=np.float64)
        )
        w = v - us
        # G x w = (-G_z * w_y, +G_z * w_x)
        g_cross_w = np.array([-g_z * w[1], g_z * w[0]], dtype=np.float64)
        rhs = f_ext - g_cross_w - (d_eff_2x2 @ w) - (kappa_2x2 @ r)
        return rhs / mass_kg

    # Use 8 substeps per output sample so ground-truth integration error is < 1e-12
    sub = 8
    for i in range(nt - 1):
        t_cur = float(timestamps_s[i])
        dt_full = float(timestamps_s[i + 1] - timestamps_s[i])
        h = dt_full / sub
        r = pos[i].copy()
        v = vel[i].copy()
        for s_idx in range(sub):
            ts = t_cur + s_idx * h
            k1_r = v
            k1_v = _acc(ts, r, v)
            k2_r = v + 0.5 * h * k1_v
            k2_v = _acc(ts + 0.5 * h, r + 0.5 * h * k1_r, v + 0.5 * h * k1_v)
            k3_r = v + 0.5 * h * k2_v
            k3_v = _acc(ts + 0.5 * h, r + 0.5 * h * k2_r, v + 0.5 * h * k2_v)
            k4_r = v + h * k3_v
            k4_v = _acc(ts + h, r + h * k3_r, v + h * k3_v)
            r = r + (h / 6.0) * (k1_r + 2.0 * k2_r + 2.0 * k3_r + k4_r)
            v = v + (h / 6.0) * (k1_v + 2.0 * k2_v + 2.0 * k3_v + k4_v)
        pos[i + 1] = r
        vel[i + 1] = v
    return pos, vel


def test_noiseless_driven_massive_thiele_recovers_all_parameters_under_1e3_and_predicts_independent_run() -> None:
    """Gate 1080 §10.4: noiseless identifiable massive Thiele fit recovers (G_z, M, D, kappa) within < 1e-3 relative error."""
    g_z_true = -2.85e-14          # N s / m
    mass_true = 4.20e-25          # kg (Büttner-scale effective skyrmion mass)
    d_eff_true = np.array([[3.60e-15, 0.0], [0.0, 3.60e-15]], dtype=np.float64)
    kappa_true = np.array([[1.10e-4, 0.15e-4], [0.15e-4, 1.45e-4]], dtype=np.float64)

    dt = 2.0e-12  # 2 ps uniform sampling
    nt = 1500     # 3 ns trajectory
    t = np.arange(nt, dtype=np.float64) * dt

    # Two-tone orthogonal external force exciting both gyrotropic and inertial frequencies
    f1 = 0.65e9
    f2 = 2.10e9
    f0 = 1.5e-12  # 1.5 pN

    def _drive_a(ts: float) -> tuple[float, float]:
        fx = f0 * (math.cos(2.0 * math.pi * f1 * ts) + 0.7 * math.sin(2.0 * math.pi * f2 * ts))
        fy = f0 * (0.8 * math.sin(2.0 * math.pi * f1 * ts) - 0.6 * math.cos(2.0 * math.pi * f2 * ts))
        return fx, fy

    forces = np.array([_drive_a(float(ti)) for ti in t], dtype=np.float64)
    pos, _ = _integrate_massive_thiele_rk4(
        t,
        r0_m=(12.0e-9, -8.0e-9),
        v0_m_s=(0.0, 0.0),
        g_z=g_z_true,
        mass_kg=mass_true,
        d_eff_2x2=d_eff_true,
        kappa_2x2=kappa_true,
        force_fn=_drive_a,
    )

    fit = fit_thiele_trajectory(
        t,
        pos,
        external_force_n=forces,
        config=ThieleFitConfig(
            model="massive",
            anisotropic_trap=True,
            anisotropic_dissipation=False,
            window_samples=11,
            polyorder=4,
        ),
    )
    assert isinstance(fit, ThieleTrajectoryFitResult)
    assert fit.schema_version == "thiele_fit.v1"
    assert fit.identifiable is True
    assert fit.absolute_scale_identifiable is True
    assert fit.r_squared > 0.999999

    assert fit.gyromagnetic_z == pytest.approx(g_z_true, rel=1e-3)
    assert fit.mass_kg == pytest.approx(mass_true, rel=1e-3)
    assert fit.dissipation_tensor_2x2 is not None
    assert fit.spring_tensor_2x2 is not None
    assert fit.dissipation_tensor_2x2[0, 0] == pytest.approx(d_eff_true[0, 0], rel=1e-3)
    assert fit.dissipation_tensor_2x2[1, 1] == pytest.approx(d_eff_true[1, 1], rel=1e-3)
    assert fit.spring_tensor_2x2[0, 0] == pytest.approx(kappa_true[0, 0], rel=1e-3)
    assert fit.spring_tensor_2x2[0, 1] == pytest.approx(kappa_true[0, 1], rel=1e-3)
    assert fit.spring_tensor_2x2[1, 1] == pytest.approx(kappa_true[1, 1], rel=1e-3)

    # Cross-validate prediction on an INDEPENDENT run with a different pulse drive!
    t_val = np.arange(400, dtype=np.float64) * dt
    f_val_fn = lambda ts: (1.2e-12 * math.sin(2.0 * math.pi * 1.1e9 * ts), 0.0)
    f_val_arr = np.array([f_val_fn(float(ti)) for ti in t_val], dtype=np.float64)
    pos_val_true, _ = _integrate_massive_thiele_rk4(
        t_val,
        r0_m=(5.0e-9, 5.0e-9),
        v0_m_s=(2.0, -1.5),
        g_z=g_z_true,
        mass_kg=mass_true,
        d_eff_2x2=d_eff_true,
        kappa_2x2=kappa_true,
        force_fn=f_val_fn,
    )
    pos_val_pred = predict_thiele_trajectory(
        fit,
        t_val,
        r0_xy_m=(5.0e-9, 5.0e-9),
        v0_xy_m_s=(2.0, -1.5),
        external_force_n=f_val_arr,
    )
    rms_err = float(np.sqrt(np.mean((pos_val_pred - pos_val_true) ** 2)))
    rms_sig = float(np.sqrt(np.mean(pos_val_true ** 2)))
    assert rms_err / rms_sig < 1e-3


def test_free_orbit_identifiability_with_and_without_topological_gz_scale() -> None:
    """Free dual-mode (gyrotropic + nutation) orbit: uncalibrated reports only ratios; topological G_z unlocks exact SI parameters."""
    g_z_true = 4.0e-14
    mass_true = 5.0e-25
    d_iso = 3.0e-15
    k_iso = 1.6e-4

    dt = 1.5e-12
    t = np.arange(1200, dtype=np.float64) * dt
    # Non-equilibrium initial velocity excites BOTH low-freq gyrotropic AND high-freq inertial nutation branches!
    pos, _ = _integrate_massive_thiele_rk4(
        t,
        r0_m=(20.0e-9, 0.0),
        v0_m_s=(15.0, -8.0),
        g_z=g_z_true,
        mass_kg=mass_true,
        d_eff_2x2=np.diag([d_iso, d_iso]),
        kappa_2x2=np.diag([k_iso, k_iso]),
    )

    # 1) Without force scale or G_z calibration: absolute kg / N/m NOT identifiable, ratios ARE identifiable!
    uncal = fit_thiele_trajectory(
        t,
        pos,
        config=ThieleFitConfig(model="massive", window_samples=11, polyorder=4),
    )
    assert uncal.absolute_scale_identifiable is False
    assert uncal.mass_kg is None
    assert uncal.gyromagnetic_z is None
    assert uncal.identifiable_ratios["mass_over_gz_s"] == pytest.approx(
        mass_true / g_z_true, rel=1e-3
    )
    assert uncal.identifiable_ratios["dissipation_over_gz"] == pytest.approx(
        d_iso / g_z_true, rel=1e-3
    )
    assert uncal.identifiable_ratios["spring_over_gz_per_s"] == pytest.approx(
        k_iso / g_z_true, rel=1e-3
    )

    # 2) Anchored by known topological G_z: unlocks full SI parameters to < 1e-3!
    cal = fit_thiele_trajectory(
        t,
        pos,
        known_gyrocoupling_z=g_z_true,
        config=ThieleFitConfig(model="massive", window_samples=11, polyorder=4),
    )
    assert cal.absolute_scale_identifiable is True
    assert cal.identifiable is True
    assert cal.gyromagnetic_z == pytest.approx(g_z_true, rel=1e-12)
    assert cal.mass_kg == pytest.approx(mass_true, rel=1e-3)
    assert cal.dissipation_tensor_2x2 is not None
    assert cal.spring_tensor_2x2 is not None
    assert cal.dissipation_tensor_2x2[0, 0] == pytest.approx(d_iso, rel=1e-3)
    assert cal.spring_tensor_2x2[0, 0] == pytest.approx(k_iso, rel=1e-3)


def test_steady_state_drift_skyrmion_hall_angle_and_noisy_confidence_intervals() -> None:
    """Steady current-driven drift recovers exact theta_SkHE and G_z/(alpha*D) with finite uncertainty."""
    # Steady state (M d2R/dt2 = 0, kappa = 0, F_ext = 0):
    # G x (v - u_s) + D_eff (v - u_s) = 0  =>  for u_s = (u0, 0):
    # Let ratio eta = D_eff / G_z. Solve:
    # -G_z v_y + D_eff (v_x - u0) = 0  and  G_z (v_x - u0) + D_eff v_y = 0 => Wait:
    # Wait: for Zhang-Li STT with non-adiabatic beta, F_stt gives steady drift at Hall angle!
    # Specifically, under constant driving force F_ext = (F0, 0) with kappa = 0, M = 0:
    # -G_z v_y + D_eff v_x = F0  and  G_z v_x + D_eff v_y = 0  =>  v_y / v_x = -G_z / D_eff!
    g_z = -3.0e-14
    d_eff = 1.5e-14  # -G_z / D_eff = +2.0 => theta_SkHE = atan2(2.0, 1.0)
    f0 = 7.5e-13
    denom = g_z * g_z + d_eff * d_eff
    vx_true = (d_eff * f0) / denom
    vy_true = (-g_z * f0) / denom
    expected_hall = math.atan2(vy_true, vx_true)

    dt = 10.0e-12
    t = np.arange(120, dtype=np.float64) * dt
    rng = np.random.default_rng(1080)
    pos = np.column_stack([vx_true * t, vy_true * t]) + rng.normal(0.0, 0.02e-9, size=(120, 2))
    forces = np.column_stack([np.full_like(t, f0), np.zeros_like(t)])

    fit = fit_thiele_trajectory(
        t,
        pos,
        external_force_n=forces,
        config=ThieleFitConfig(model="massless", include_trap=False, window_samples=11),
    )
    assert fit.fit_regime == "massless_steady_or_driven"
    assert fit.skyrmion_hall_angle_rad == pytest.approx(expected_hall, abs=2e-3)
    assert fit.gyromagnetic_z == pytest.approx(g_z, rel=0.02)
    assert fit.dissipation_tensor_2x2 is not None
    assert fit.dissipation_tensor_2x2[0, 0] == pytest.approx(d_eff, rel=0.02)
    assert "gyromagnetic_z" in fit.std_errors
    assert fit.std_errors["gyromagnetic_z"] > 0.0


def test_rejects_nonuniform_time_even_window_and_collision_or_topology_loss_windows() -> None:
    dt = 5.0e-12
    t = np.arange(60, dtype=np.float64) * dt
    pos = np.column_stack([10e-9 * np.cos(1e9 * t), 10e-9 * np.sin(1e9 * t)])

    # Even window_samples rejected per 1080 §5.2 & §7
    with pytest.raises(ValueError, match="window_samples"):
        ThieleFitConfig(window_samples=10)

    # Nonuniform timestamps rejected
    t_bad = t.copy()
    t_bad[20] += 1e-4 * dt
    with pytest.raises(ValueError, match="nonuniform"):
        fit_thiele_trajectory(t_bad, pos)

    # Topology loss status inside window rejected
    statuses = ["ok"] * 60
    statuses[30] = "topology_lost"
    with pytest.raises(ValueError, match="topology"):
        fit_thiele_trajectory(t, pos, statuses=statuses)

    # Core count change / collision event inside window rejected
    core_counts = np.ones(60, dtype=int)
    core_counts[25:] = 2
    with pytest.raises(ValueError, match="core"):
        fit_thiele_trajectory(t, pos, core_counts=core_counts)

    events = [{"kind": "pair_creation", "t_begin_s": float(t[15]), "t_end_s": float(t[18])}]
    with pytest.raises(ValueError, match="pair_creation"):
        fit_thiele_trajectory(t, pos, events=events)


def test_texture_track_sample_v1_quality_legacy_status_and_segment_continuity_gates() -> None:
    """Gate 1 honours real TextureTrackSampleV1 quality, legacy_status, and segment_id continuity."""
    from dataclasses import replace as dc_replace
    from fullmag.analysis.textures.models import TextureTrackSampleV1

    g_z_true = -3.0e-14
    k_true = 1.2e-4
    omega_g = k_true / abs(g_z_true)
    dt = 4.0e-12
    n_pts = 80

    samples_ok = [
        TextureTrackSampleV1(
            analysis_id="an-1",
            track_id="trk-0",
            segment_id="seg-0",
            frame_id=f"f-{i:03d}",
            sequence=i,
            time_s=i * dt,
            object_id="disk",
            detection_id=f"det-{i:03d}",
            texture_class="vortex",
            wrapped_m=(15e-9 * math.cos(omega_g * i * dt), -15e-9 * math.sin(omega_g * i * dt)),
            unwrapped_m=(15e-9 * math.cos(omega_g * i * dt), -15e-9 * math.sin(omega_g * i * dt)),
            q_local=0.5,
            polarity=1,
            winding=1,
            quality="ok",
        )
        for i in range(n_pts)
    ]

    fit_ok = fit_thiele_trajectory(
        samples_ok,
        known_gyrocoupling_z=g_z_true,
        config=ThieleFitConfig(model="massless", window_samples=11),
    )
    assert fit_ok.identifiable is True
    assert fit_ok.spring_tensor_2x2 is not None
    assert fit_ok.spring_tensor_2x2[0, 0] == pytest.approx(k_true, rel=1e-3)

    # Also accepts TextureTrackSampleV1.to_dict() payloads
    fit_dict = fit_thiele_trajectory(
        [s.to_dict() for s in samples_ok],
        known_gyrocoupling_z=g_z_true,
        config=ThieleFitConfig(model="massless", window_samples=11),
    )
    assert fit_dict.identifiable is True

    # Non-ok TextureTrackSampleV1.quality values MUST be rejected fail-closed!
    for bad_q in ("under_resolved", "not_identifiable", "ambiguous"):
        bad_samples = list(samples_ok)
        bad_samples[25] = dc_replace(bad_samples[25], quality=bad_q)
        with pytest.raises(ValueError, match=bad_q):
            fit_thiele_trajectory(bad_samples, known_gyrocoupling_z=g_z_true)
        with pytest.raises(ValueError, match=bad_q):
            fit_thiele_trajectory([s.to_dict() for s in bad_samples], known_gyrocoupling_z=g_z_true)

    # Non-ok legacy_status MUST be rejected even when quality == 'ok'
    bad_legacy = list(samples_ok)
    bad_legacy[30] = dc_replace(bad_legacy[30], legacy_status="topology_lost")
    with pytest.raises(ValueError, match="topology_lost"):
        fit_thiele_trajectory(bad_legacy, known_gyrocoupling_z=g_z_true)

    # Multi-segment tracks (segment_id changing across an ambiguity/gap break) MUST be rejected!
    multi_seg = [
        dc_replace(s, segment_id=("seg-0" if idx < 40 else "seg-1"))
        for idx, s in enumerate(samples_ok)
    ]
    with pytest.raises(ValueError, match="segment_id"):
        fit_thiele_trajectory(multi_seg, known_gyrocoupling_z=g_z_true)
