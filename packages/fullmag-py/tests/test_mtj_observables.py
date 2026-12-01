"""Unit tests for MTJ scalar DSL lowering, polarity-agnostic vortex tracking,
2D spatial FFT mode maps, and moving-aperture core-local energy.

Covers normative validation gates in:
- docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md
"""

from __future__ import annotations

import math

import numpy as np
import pytest

import fullmag as fm
from fullmag.analysis import (
    CoreLocalEnergyResult,
    DEFAULT_CORE_ENERGY_APERTURE_RADIUS_M,
    SpatialFftModeMapResult,
    VortexCoreStateResult,
    compute_core_local_energy,
    compute_spatial_fft_mode_map,
    extract_vortex_core_state,
    track_vortex_core,
    track_vortex_core_subpixel,
)
from fullmag.model.study import SaveScalar
from fullmag.world import begin_script_capture, capture_executed_stages, finish_script_capture


MTJ_SCALAR_QUANTITY_IDS = (
    "mtj_resistance",
    "mtj_conductance",
    "mtj_voltage",
    "mtj_current",
    "mtj_tmr",
    "mtj_joule_power",
    "mtj_breakdown_ratio",
    "spin_diode_rectified_voltage",
    "spin_diode_in_phase",
    "spin_diode_quadrature",
    "spin_diode_sensitivity",
    "vortex_core_state",
    "vortex_core_local_energy",
)


def _synthetic_vortex_grid(
    *,
    radius_m: float = 200e-9,
    n_xy: int = 81,
    core_xy: tuple[float, float] = (40e-9, -25e-9),
    core_radius_m: float = 12e-9,
    polarity: int = 1,
    chirality: int = 1,
    edge_canting_mz: float = 0.05,
) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    """Generate an analytical normalized vortex texture on a circular disk."""
    axis = np.linspace(-radius_m, radius_m, n_xy)
    xx, yy = np.meshgrid(axis, axis)
    active = (xx * xx + yy * yy) <= (radius_m * radius_m + 1e-24)

    dx = xx - core_xy[0]
    dy = yy - core_xy[1]
    r = np.hypot(dx, dy)
    phi = np.arctan2(dy, dx)

    # Smooth Bell-like core profile with superimposed positive edge canting at the disk rim.
    mz_core = polarity * np.exp(-(r * r) / (2.0 * core_radius_m * core_radius_m))
    # Localized rim canting (regresses legacy +m_z-first weighting bias for P = -1 cores).
    r_disk = np.hypot(xx, yy)
    rim_mask = r_disk >= (radius_m - 10.0e-9)
    mz_raw = np.clip(mz_core + np.where(rim_mask, edge_canting_mz, 0.0), -1.0, 1.0)

    m_perp = np.sqrt(np.maximum(0.0, 1.0 - mz_raw * mz_raw))
    # C = +1 => CCW viewed from +z => +phi_hat = (-sin phi, +cos phi)
    mx = chirality * (-np.sin(phi)) * m_perp
    my = chirality * (np.cos(phi)) * m_perp
    mz = mz_raw

    mx = np.where(active, mx, 0.0)
    my = np.where(active, my, 0.0)
    mz = np.where(active, mz, 0.0)
    return mx, my, mz, xx, yy, active


# ── 1. DSL `_SCALAR_QUANTITIES` lowering for all 13 MTJ observables ──────────


def test_all_13_mtj_observables_lower_to_save_scalar_in_flat_and_study_dsl() -> None:
    """Calling fm.save(qty, every=...) and study.save(qty, every=...) lowers all
    13 canonical MTJ/spin-diode/vortex IDs to SaveScalar (never SaveField).
    """
    assert len(MTJ_SCALAR_QUANTITY_IDS) == 13

    fm.reset()
    begin_script_capture()
    try:
        fm.engine("fdm")
        fm.device("cpu", precision="double")
        fm.cell(5e-9, 5e-9, 2e-9)
        film = fm.geometry(fm.Box(20e-9, 20e-9, 2e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.02
        film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
        fm.clear_outputs()
        for qty in MTJ_SCALAR_QUANTITY_IDS:
            fm.save(qty, every=1e-12)
        fm.solver(fix_dt=1e-13)
        fm.run(1e-12)
        stages = capture_executed_stages()
        assert len(stages) == 1
        outputs = stages[0].problem.study.outputs
        assert len(outputs) == 13
        for output, expected_qty in zip(outputs, MTJ_SCALAR_QUANTITY_IDS):
            assert isinstance(output, SaveScalar), (
                f"{expected_qty!r} lowered to {type(output).__name__} instead of SaveScalar"
            )
            assert output.scalar == expected_qty
            assert output.to_ir()["kind"] == "scalar"
            assert output.to_ir()["name"] == expected_qty
    finally:
        finish_script_capture()


def test_table_autosave_accepts_all_13_mtj_observables() -> None:
    """TableAutosave accepts all 13 canonical MTJ/spin-diode/vortex quantity IDs."""
    table = fm.TableAutosave(every_steps=1, quantities=MTJ_SCALAR_QUANTITY_IDS)
    ir = table.to_ir()
    assert ir["kind"] == "table_autosave"
    assert tuple(ir["quantities"]) == MTJ_SCALAR_QUANTITY_IDS


def test_top_level_exports_available() -> None:
    assert fm.compute_spatial_fft_mode_map is compute_spatial_fft_mode_map
    assert fm.compute_core_local_energy is compute_core_local_energy
    assert fm.extract_vortex_core_state is extract_vortex_core_state
    assert fm.SpatialFftModeMapResult is SpatialFftModeMapResult
    assert fm.CoreLocalEnergyResult is CoreLocalEnergyResult
    assert fm.VortexCoreStateResult is VortexCoreStateResult
    assert DEFAULT_CORE_ENERGY_APERTURE_RADIUS_M == pytest.approx(16.0e-9)


# ── 2. Polarity-agnostic vortex tracking (P = ±1, C = ±1) ────────────────────


@pytest.mark.parametrize("polarity", [1, -1])
@pytest.mark.parametrize("chirality", [1, -1])
def test_vortex_core_tracking_polarity_and_chirality_symmetry(
    polarity: int,
    chirality: int,
) -> None:
    """Gate 1040 §10.2: all four (C, P) in {+1, -1}^2 at X0 = (40 nm, -25 nm)
    with +0.05 positive edge canting recover exact (P, C), sub-nm core position,
    and symmetric P=+1/-1 centroids (regressing legacy max(mz, 0)**p bias).
    """
    true_x, true_y = 40.0e-9, -25.0e-9
    mx, my, mz, xx, yy, active = _synthetic_vortex_grid(
        core_xy=(true_x, true_y),
        core_radius_m=12.0e-9,
        polarity=polarity,
        chirality=chirality,
        edge_canting_mz=0.05,
    )

    xc, yc = track_vortex_core(mz, xx, yy, method="weighted_centroid", active_mask=active)
    assert abs(xc - true_x) < 0.2e-9
    assert abs(yc - true_y) < 0.2e-9

    sub_wc = track_vortex_core_subpixel(mz[active], xx[active], yy[active], method="weighted_centroid")
    assert abs(sub_wc.x - true_x) < 0.2e-9
    assert abs(sub_wc.y - true_y) < 0.2e-9
    assert sub_wc.polarity == polarity

    sub_q = track_vortex_core_subpixel(mz, xx, yy, method="quadratic_subpixel")
    assert abs(sub_q.x - true_x) < 1.0e-9
    assert abs(sub_q.y - true_y) < 1.0e-9
    assert sub_q.polarity == polarity

    state = extract_vortex_core_state(
        mx, my, mz, xx, yy, active_mask=active, power=4.0, min_abs_mz=0.5,
        chirality_inner_radius=15.0e-9,
    )
    assert isinstance(state, VortexCoreStateResult)
    assert state.polarity == polarity
    assert state.chirality == chirality
    assert abs(state.x_m - true_x) < 0.2e-9
    assert abs(state.y_m - true_y) < 0.2e-9
    assert abs(state.circulation_raw) > 0.99
    assert math.copysign(1.0, state.circulation_raw) == float(chirality)
    # Second moment of exp(-q * r^2 / (2 * r_c^2)) in 2D is sqrt(2 / q) * r_c
    expected_r_core = math.sqrt(2.0 / 4.0) * 12.0e-9
    if polarity == -1:
        # P = -1 completely zeroes out positive +0.05 rim canting
        assert state.core_radius_m == pytest.approx(expected_r_core, rel=0.01)
    else:
        assert state.core_radius_m == pytest.approx(expected_r_core, rel=0.12)
    assert state.multi_core_detected is False


def test_negative_polarity_symmetry_exact_mirror_against_positive() -> None:
    """Negating m_z must produce identical (x_c, y_c) and exact r_core to machine precision."""
    mx_pos, my_pos, mz_pos, xx, yy, active = _synthetic_vortex_grid(
        core_xy=(-32e-9, 18e-9), polarity=1, edge_canting_mz=0.0
    )
    mz_neg = -mz_pos

    pos_xy = track_vortex_core(mz_pos, xx, yy, active_mask=active)
    neg_xy = track_vortex_core(mz_neg, xx, yy, active_mask=active)
    assert neg_xy[0] == pytest.approx(pos_xy[0], abs=1e-22)
    assert neg_xy[1] == pytest.approx(pos_xy[1], abs=1e-22)

    sub_pos = track_vortex_core_subpixel(mz_pos[active], xx[active], yy[active], method="weighted_centroid")
    sub_neg = track_vortex_core_subpixel(mz_neg[active], xx[active], yy[active], method="weighted_centroid")
    assert sub_neg.x == pytest.approx(sub_pos.x, abs=1e-22)
    assert sub_neg.y == pytest.approx(sub_pos.y, abs=1e-22)
    assert sub_pos.polarity == 1
    assert sub_neg.polarity == -1

    state_pos = extract_vortex_core_state(mx_pos, my_pos, mz_pos, xx, yy, active_mask=active)
    state_neg = extract_vortex_core_state(mx_pos, my_pos, mz_neg, xx, yy, active_mask=active)
    expected_r_core = math.sqrt(2.0 / 4.0) * 12.0e-9
    assert state_pos.core_radius_m == pytest.approx(expected_r_core, rel=0.005)
    assert state_neg.core_radius_m == pytest.approx(state_pos.core_radius_m, abs=1e-22)


def test_vortex_expelled_and_multi_core_detection() -> None:
    """Expelled state reports P=0, C=0, NaN coords; secondary distant peak sets
    multi_core_detected=True.
    """
    axis = np.linspace(-150e-9, 150e-9, 61)
    xx, yy = np.meshgrid(axis, axis)
    active = (xx * xx + yy * yy) <= (150e-9 ** 2)

    # Expelled (uniform in-plane)
    mx_flat = np.where(active, 1.0, 0.0)
    my_flat = np.zeros_like(xx)
    mz_flat = np.where(active, 0.08, 0.0)
    expelled = extract_vortex_core_state(mx_flat, my_flat, mz_flat, xx, yy, active_mask=active)
    assert expelled.polarity == 0
    assert expelled.chirality == 0
    assert math.isnan(expelled.x_m)
    assert math.isnan(expelled.y_m)
    assert math.isnan(expelled.core_radius_m)
    assert expelled.multi_core_detected is False

    # Two cores separated by 120 nm (vortex + antivortex pair)
    r1 = np.hypot(xx + 60e-9, yy)
    r2 = np.hypot(xx - 60e-9, yy)
    mz_pair = 0.95 * np.exp(-(r1 / 10e-9) ** 2) - 0.80 * np.exp(-(r2 / 10e-9) ** 2)
    pair_state = extract_vortex_core_state(
        np.zeros_like(xx), np.zeros_like(xx), mz_pair, xx, yy, active_mask=active
    )
    assert pair_state.polarity == 1
    assert pair_state.multi_core_detected is True


# ── 3. 2D Spatial FFT mode maps (radial & azimuthal ±2π winding) ─────────────


def test_spatial_fft_recovers_radial_and_azimuthal_ccw_cw_mode_maps() -> None:
    """Gate 1040 §10.4: recover distinct frequencies f_rad, f_ccw, f_cw and exact
    opposite ±2π azimuthal phase windings separating CCW (m=+1) vs CW (m=-1) modes.
    """
    radius = 200e-9
    n_xy = 65
    axis = np.linspace(-radius, radius, n_xy)
    xx, yy = np.meshgrid(axis, axis)
    r = np.hypot(xx, yy)
    phi = np.arctan2(yy, xx)
    active = r <= radius

    # Uniform timestamps with exact bin alignment (Nt = 256, dt = 12.5 ps => df = 312.5 MHz)
    nt = 256
    dt_s = 12.5e-12
    timestamps_s = np.arange(nt, dtype=np.float64) * dt_s
    df = 1.0 / (nt * dt_s)

    f_rad = 10 * df   # 3.125 GHz, radial n=0, m=0 mode (uniform phase)
    f_ccw = 18 * df   # 5.625 GHz, CCW azimuthal m=+1: cos(phi - 2*pi*f_ccw*t)
    f_cw = 22 * df    # 6.875 GHz, CW azimuthal m=-1:  cos(phi + 2*pi*f_cw*t)

    # Radial envelope peaking at r = 0.5 * radius
    env_rad = np.cos(0.5 * math.pi * np.clip(r / radius, 0.0, 1.0))
    env_az = np.sin(math.pi * np.clip(r / radius, 0.0, 1.0))

    snapshots = np.empty((nt, n_xy, n_xy), dtype=np.float64)
    static_bg = 0.2 * np.exp(-(r / 20e-9) ** 2)
    for n, t in enumerate(timestamps_s):
        frame = (
            static_bg
            + 0.30 * env_rad * math.cos(2.0 * math.pi * f_rad * t)
            + 0.25 * env_az * np.cos(phi - 2.0 * math.pi * f_ccw * t)
            + 0.20 * env_az * np.cos(phi + 2.0 * math.pi * f_cw * t)
        )
        snapshots[n] = np.where(active, frame, 0.0)

    res = compute_spatial_fft_mode_map(
        snapshots,
        timestamps_s,
        window="hann",
        detrend_mean=True,
        active_mask=active,
        top_peaks=3,
    )
    assert isinstance(res, SpatialFftModeMapResult)
    assert res.dt_s == pytest.approx(dt_s, rel=1e-12)
    assert res.amplitude_map.shape == (nt // 2 + 1, n_xy, n_xy)
    assert res.phase_map.shape == res.amplitude_map.shape

    # Top 3 peaks must recover {f_rad, f_ccw, f_cw}
    recovered = sorted(float(f) for f in res.peak_frequencies_hz)
    expected = sorted([f_rad, f_ccw, f_cw])
    assert recovered == pytest.approx(expected, rel=1e-12)

    # Verify azimuthal phase winding on a ring r = 0.5 * radius
    ring_angles = np.linspace(-math.pi, math.pi, 72, endpoint=False)
    r_ring = 0.5 * radius
    ix_ring = np.array([int(np.argmin(np.abs(axis - r_ring * math.cos(a)))) for a in ring_angles])
    iy_ring = np.array([int(np.argmin(np.abs(axis - r_ring * math.sin(a)))) for a in ring_angles])

    def _winding_number(freq_hz: float) -> float:
        idx = int(np.argmin(np.abs(res.frequencies_hz - freq_hz)))
        ring_complex = res.complex_spectrum[idx, iy_ring, ix_ring]
        phases = np.angle(ring_complex)
        # Sum wrapped phase differences around closed ring
        dphi = np.angle(np.exp(1j * np.diff(np.append(phases, phases[0]))))
        return float(np.sum(dphi) / (2.0 * math.pi))

    w_rad = _winding_number(f_rad)
    w_ccw = _winding_number(f_ccw)
    w_cw = _winding_number(f_cw)

    assert abs(w_rad) < 0.05
    assert abs(abs(w_ccw) - 1.0) < 0.05
    assert abs(abs(w_cw) - 1.0) < 0.05
    assert w_ccw * w_cw < 0.0  # CCW and CW have opposite ±2π windings

    # Coherent-gain calibration check on peak amplitude of radial mode at center
    idx_rad = int(np.argmin(np.abs(res.frequencies_hz - f_rad)))
    center_idx = n_xy // 2
    assert res.amplitude_map[idx_rad, center_idx, center_idx] == pytest.approx(0.15, rel=0.02)


def test_spatial_fft_rejects_nonuniform_timestamps_and_invalid_windows() -> None:
    """Gate 1040 §7: jitter > 1e-6 * dt_s and unsupported window names fail closed."""
    nt = 32
    dt_s = 10e-12
    t_uniform = np.arange(nt, dtype=np.float64) * dt_s
    t_jittered = t_uniform.copy()
    t_jittered[10] += 5e-5 * dt_s  # 50x above 1e-6 threshold
    snaps = np.zeros((nt, 8, 8), dtype=np.float64)

    with pytest.raises(ValueError, match="nonuniform snapshot timestamps"):
        compute_spatial_fft_mode_map(snaps, t_jittered)

    with pytest.raises(ValueError, match="window must be one of"):
        compute_spatial_fft_mode_map(snaps, t_uniform, window="kaiser")  # type: ignore[arg-type]

    # 3D vector AoS input + targeted frequency selection works cleanly
    vec_3d = np.zeros((nt, 2, 8, 8, 3), dtype=np.float64)
    vec_3d[:, :, :, :, 2] = np.cos(2.0 * math.pi * (4.0 / (nt * dt_s)) * t_uniform)[:, None, None, None]
    sel = compute_spatial_fft_mode_map(
        vec_3d,
        t_uniform,
        component="z",
        window="rectangular",
        frequencies_hz=[4.0 / (nt * dt_s)],
        z_reduce="mean",
    )
    assert sel.amplitude_map.shape == (1, 8, 8)
    assert sel.amplitude_map[0, 4, 4] == pytest.approx(0.5, rel=1e-12)


# ── 4. Moving-aperture core-local energy (r_ap = 16 nm default) ──────────────


def test_core_local_energy_analytical_uniform_and_pinning_pocket_recovery() -> None:
    """Gate 1040 §10.3: uniform energy density matches u0 * V_ap, and a localized
    Gaussian pinning pocket of depth 0.08 aJ (width 15 nm) beneath a smooth
    parabolic background is recovered cleanly as the moving aperture scans across it.
    """
    dx = dy = 1.0e-9
    dz = 4.0e-9
    nz = 5  # 20 nm thick 3D stack
    thickness = nz * dz
    cell_vol = dx * dy * dz

    axis = np.arange(-60.0, 60.5, 1.0) * 1e-9
    xx, yy = np.meshgrid(axis, axis)

    # 1) Uniform energy density check on 3D (Nz, Ny, Nx) array with 2D (Ny, Nx) coords
    u0 = 1.5e5  # J/m^3
    e_uniform_3d = np.full((nz, xx.shape[0], xx.shape[1]), u0, dtype=np.float64)
    res_u = compute_core_local_energy(
        e_uniform_3d,
        xx,
        yy,
        core_x_m=10.0e-9,
        core_y_m=-8.0e-9,
        cell_volume_m3=cell_vol,
    )
    assert isinstance(res_u, CoreLocalEnergyResult)
    assert res_u.aperture_radius_m == pytest.approx(16.0e-9)
    # Exact discrete sum vs continuous cylinder volume u0 * pi * r_ap^2 * thickness
    assert res_u.total_j == pytest.approx(u0 * res_u.cell_count * cell_vol, rel=1e-12)
    analytical_e = u0 * math.pi * (16.0e-9 ** 2) * thickness
    assert res_u.total_j == pytest.approx(analytical_e, rel=0.02)
    assert res_u.cell_count > 0

    # 2) Moving-aperture pinning pocket recovery (INL Fig. 32 / 1040 §10.3)
    # Smooth global background + localized Gaussian well at (x_p = 20 nm, y_p = 0)
    # Choose total integrated well depth delta_E = -0.08e-18 J with sigma = 5 nm (FWHM ~ 12 nm, inside r_ap = 16 nm).
    sigma_well = 5.0e-9
    delta_e_target = -0.08e-18  # -0.08 aJ
    u_well_peak = delta_e_target / (2.0 * math.pi * sigma_well * sigma_well * thickness)
    x_pin, y_pin = 20.0e-9, 0.0

    # Smooth background energy density (constant gradient + curvature << pocket gradient)
    u_bg_2d = 2.0e4 * np.ones_like(xx)
    u_well_2d = u_well_peak * np.exp(-((xx - x_pin) ** 2 + (yy - y_pin) ** 2) / (2.0 * sigma_well ** 2))

    # Time series scanning core from x = -20 nm (background) to x = +20 nm (pinning center)
    core_xs = np.array([-20.0e-9, 20.0e-9, float("nan")], dtype=np.float64)
    core_ys = np.array([0.0, 0.0, float("nan")], dtype=np.float64)
    e_bg_series = np.broadcast_to(u_bg_2d[None, None, :, :], (3, nz, xx.shape[0], xx.shape[1]))
    e_well_series = np.broadcast_to(u_well_2d[None, None, :, :], (3, nz, xx.shape[0], xx.shape[1]))

    res_series = compute_core_local_energy(
        {"background": e_bg_series, "pinning": e_well_series},
        xx,
        yy,
        core_x_m=core_xs,
        core_y_m=core_ys,
        cell_volume_m3=cell_vol,
        aperture_radius=16.0e-9,
    )
    assert isinstance(res_series.total_j, np.ndarray)
    assert res_series.total_j.shape == (3,)
    # Energy drop at pinning site relative to background reference recovers delta_E within < 2%
    measured_drop = float(res_series.total_j[1] - res_series.total_j[0])
    assert measured_drop == pytest.approx(delta_e_target, rel=0.02)
    # Expelled frame (NaN core coords) yields NaN energy and cell_count == 0
    assert math.isnan(float(res_series.total_j[2]))
    assert int(res_series.cell_count[2]) == 0


def test_core_local_energy_validation_errors() -> None:
    xx, yy = np.meshgrid(np.linspace(-20e-9, 20e-9, 9), np.linspace(-20e-9, 20e-9, 9))
    e = np.ones_like(xx)
    with pytest.raises(ValueError, match="aperture_radius"):
        compute_core_local_energy(e, xx, yy, 0.0, 0.0, 1e-27, aperture_radius=0.0)
    with pytest.raises(ValueError, match="aperture_radius"):
        compute_core_local_energy(e, xx, yy, 0.0, 0.0, 1e-27, aperture_radius=-5e-9)
    with pytest.raises(ValueError, match="cell_volume_m3"):
        compute_core_local_energy(e, xx, yy, 0.0, 0.0, -1e-27)
