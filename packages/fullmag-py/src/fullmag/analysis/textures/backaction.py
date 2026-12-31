"""Bidirectional spin-wave / magnetic-texture backaction and W0-W5 protocol analysis (Task 15).

Implements:
- W0-W5 causal control protocol alignment relative to wave-packet arrival at the core,
  allowing transient velocity sign reversals and withholding magnonic-force claims
  unless momentum-flux balance is independently verified.
- Comoving-frame field decomposition around the moving core via bicubic spline
  interpolation, ensuring pure rigid subpixel translation generates zero spurious
  breathing mode artifacts.
- Sliding-window STFT spectrograms, probe-collision window rejection, stationarity
  gating, and input-output sideband power extraction.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
import math
from typing import Any

import numpy as np
from numpy.typing import NDArray

map_coordinates: Any = None
hilbert: Any = None


def _require_scipy() -> None:
    global map_coordinates, hilbert
    if map_coordinates is not None and hilbert is not None:
        return
    try:
        from scipy.ndimage import map_coordinates as _map_coordinates
        from scipy.signal import hilbert as _hilbert
    except ImportError as exc:
        raise RuntimeError(
            "fullmag.analysis.textures.backaction requires scipy (install optional "
            "dependency group 'fullmag[textures]')."
        ) from exc
    map_coordinates = _map_coordinates
    hilbert = _hilbert


@dataclass(frozen=True)
class BackactionConfig:
    """Comoving-frame and wave-backaction analysis configuration (note 1083)."""

    comoving_aperture_m: float = 45.0e-9
    probe_exclusion_margin_m: float = 10.0e-9
    stationarity_cv_max: float = 0.08

    def __post_init__(self) -> None:
        if self.comoving_aperture_m <= 0.0:
            raise ValueError("comoving_aperture_m must be > 0.0")
        if self.probe_exclusion_margin_m < 0.0:
            raise ValueError("probe_exclusion_margin_m must be >= 0.0")


@dataclass(frozen=True)
class WaveguideControlRun:
    """One run from the W0-W5 causal waveguide control matrix."""

    case_id: str
    times_s: NDArray[np.float64]
    upstream_probe_signal: NDArray[np.float64] | None = None
    downstream_probe_signal: NDArray[np.float64] | None = None
    trajectory_s_m: NDArray[np.float64] | None = None
    trajectory_u_m: NDArray[np.float64] | None = None
    radii_m: NDArray[np.float64] | None = None
    charges_q: NDArray[np.float64] | None = None
    orientations_rad: NDArray[np.float64] | None = None
    local_energy_j: NDArray[np.float64] | None = None
    drive_frequency_hz: float | None = None
    drive_direction: int = 1
    has_pinning_trap: bool = False
    direct_drive_field_at_core_t: float | None = None


@dataclass(frozen=True)
class ControlProtocolAlignmentResult:
    """Synchronized W0-W5 wave-arrival timeline and causal motion difference W4 - W2."""

    times_s: NDArray[np.float64]
    wave_arrival_time_s: float | None
    aligned_times_s: NDArray[np.float64] | None
    present_cases: tuple[str, ...]
    background_subtracted_incident: NDArray[np.float64] | None
    net_wave_displacement_s_m: NDArray[np.float64] | None
    net_wave_displacement_u_m: NDArray[np.float64] | None
    net_wave_velocity_s_m_s: NDArray[np.float64] | None
    magnonic_force_attributed: bool
    warnings: tuple[str, ...]


def align_waveguide_control_protocol(
    runs: Mapping[str, WaveguideControlRun],
    *,
    core_initial_s_m: float = 0.0,
    upstream_probe_s_m: float | None = None,
    group_velocity_m_s: float | None = None,
    momentum_flux_balance_verified: bool = False,
    direct_drive_field_warning_threshold_t: float = 1.0e-6,
) -> ControlProtocolAlignmentResult:
    """Align W0-W5 control runs against wave arrival time and isolate W4 - W2 motion."""
    _require_scipy()
    if not runs:
        raise ValueError("runs mapping must be non-empty")

    ref_run = runs.get("W4") or runs.get("W5") or runs.get("W1") or next(iter(runs.values()))
    t = np.asarray(ref_run.times_s, dtype=np.float64)
    if t.ndim != 1 or t.size < 3 or np.any(np.diff(t) <= 0.0):
        raise ValueError("Reference times_s must be strictly increasing with >= 3 samples")

    # Interpolate only inside the common measured interval. np.interp would
    # otherwise extend endpoint values beyond a control run's recorded time.
    for key, run in runs.items():
        rt = np.asarray(run.times_s, dtype=np.float64)
        if rt.ndim != 1 or len(rt) < 3 or not np.all(np.isfinite(rt)) or np.any(np.diff(rt) <= 0):
            raise ValueError(f"{key}: control times must be finite and strictly increasing")
    start = max(float(run.times_s[0]) for run in runs.values())
    stop = min(float(run.times_s[-1]) for run in runs.values())
    t = t[(t >= start) & (t <= stop)]
    if len(t) < 3:
        raise ValueError("Control runs require at least three samples in their common time interval")
    warnings: list[str] = []

    w0 = runs.get("W0")
    w1 = runs.get("W1")
    w2 = runs.get("W2")
    w3 = runs.get("W3")
    w4 = runs.get("W4") or runs.get("W5")

    bg_inc: NDArray[np.float64] | None = None
    if w1 is not None and w1.upstream_probe_signal is not None:
        inc_raw = np.interp(t, w1.times_s, w1.upstream_probe_signal)
        if w0 is not None and w0.upstream_probe_signal is not None:
            w0_interp = np.interp(t, w0.times_s, w0.upstream_probe_signal)
            bg_inc = inc_raw - w0_interp
        else:
            bg_inc = inc_raw
            warnings.append("missing_w0_numerical_baseline")

    # Estimate wave packet arrival time at core_initial_s_m
    if bg_inc is not None and float(np.max(np.abs(bg_inc))) > 0.0:
        env = np.abs(hilbert(bg_inc - np.mean(bg_inc)))
        t_probe_peak = float(t[int(np.argmax(env))])
        if (upstream_probe_s_m is not None and group_velocity_m_s is not None
            and math.isfinite(group_velocity_m_s) and abs(group_velocity_m_s) > 0):
            transit = abs(core_initial_s_m - upstream_probe_s_m) / abs(group_velocity_m_s)
            arrival_s = t_probe_peak + transit
        else:
            arrival_s = None
            warnings.append("wave_arrival_uncalibrated_no_group_velocity")
    else:
        arrival_s = None
        warnings.append("wave_arrival_uncalibrated_no_w1_probe")

    if w3 is not None and w3.has_pinning_trap and "W1_trap" not in runs:
        warnings.append("unmatched_w3_pinning_trap")

    if (w4 is not None and w4.direct_drive_field_at_core_t is not None and
        abs(w4.direct_drive_field_at_core_t) > direct_drive_field_warning_threshold_t):
        warnings.append("direct_drive_source_field_at_core")

    net_ds: NDArray[np.float64] | None = None
    net_du: NDArray[np.float64] | None = None
    net_vs: NDArray[np.float64] | None = None

    if w4 is not None and w4.trajectory_s_m is not None:
        s4 = np.interp(t, w4.times_s, w4.trajectory_s_m)
        if w2 is not None and w2.trajectory_s_m is not None:
            s2 = np.interp(t, w2.times_s, w2.trajectory_s_m)
            net_ds = (s4 - s4[0]) - (s2 - s2[0])
            net_vs = np.gradient(net_ds, t)
            if w4.trajectory_u_m is not None and w2.trajectory_u_m is not None:
                u4 = np.interp(t, w4.times_s, w4.trajectory_u_m)
                u2 = np.interp(t, w2.times_s, w2.trajectory_u_m)
                net_du = (u4 - u4[0]) - (u2 - u2[0])
        else:
            warnings.append("missing_w2_no_wave_drift_control")

    force_ok = bool(
        momentum_flux_balance_verified
        and w4 is not None
        and w4.trajectory_s_m is not None
        and w4.direct_drive_field_at_core_t is not None
        and w2 is not None
        and w2.trajectory_s_m is not None
        and w1 is not None
        and w1.upstream_probe_signal is not None
        and w0 is not None
        and ("direct_drive_source_field_at_core" not in warnings)
    )

    return ControlProtocolAlignmentResult(
        times_s=t,
        wave_arrival_time_s=arrival_s,
        aligned_times_s=t - arrival_s if arrival_s is not None else None,
        present_cases=tuple(sorted(runs.keys())),
        background_subtracted_incident=bg_inc,
        net_wave_displacement_s_m=net_ds,
        net_wave_displacement_u_m=net_du,
        net_wave_velocity_s_m_s=net_vs,
        magnonic_force_attributed=force_ok,
        warnings=tuple(warnings),
    )


@dataclass(frozen=True)
class ComovingCoreDecompositionResult:
    """Comoving-frame core decomposition separating translation, breathing, and quadrupole modes."""

    interpolation_method: str
    valid_aperture_radius_m: float
    aperture_valid_mask: NDArray[np.bool_]
    core_positions_m: NDArray[np.float64]
    residual_translation_shift_m: NDArray[np.float64]
    comoving_radii_m: NDArray[np.float64]
    comoving_radius_delta_m: NDArray[np.float64]
    breathing_amplitude: NDArray[np.float64]
    quadrupolar_amplitude: NDArray[np.float64]
    orthogonal_remainder_l2: NDArray[np.float64]


def _interp_zero_crossing_radius(
    rho_m: NDArray[np.float64],
    mz_profile: NDArray[np.float64],
) -> float:
    """Sub-grid linear/cubic root of azimuthally averaged mz(rho) = 0."""
    for k in range(len(rho_m) - 1):
        y0, y1 = float(mz_profile[k]), float(mz_profile[k + 1])
        if y0 == 0.0:
            return float(rho_m[k])
        if y0 * y1 <= 0.0 and y1 != y0:
            frac = -y0 / (y1 - y0)
            return float(rho_m[k] + frac * (rho_m[k + 1] - rho_m[k]))
    return float("nan")


def decompose_comoving_core_field(
    snapshots: NDArray[np.floating],
    core_positions_m: Sequence[Sequence[float]] | NDArray[np.floating],
    *,
    grid_x_m: NDArray[np.floating],
    grid_y_m: NDArray[np.floating],
    valid_aperture_radius_m: float,
    reference_frame: int = 0,
    polar_nr: int = 64,
    polar_nphi: int = 96,
) -> ComovingCoreDecompositionResult:
    """Decompose field around a moving core in the comoving frame without spurious breathing."""
    _require_scipy()
    snaps = np.asarray(snapshots, dtype=np.float64)
    centers = np.asarray(core_positions_m, dtype=np.float64)
    gx = np.asarray(grid_x_m, dtype=np.float64).ravel()
    gy = np.asarray(grid_y_m, dtype=np.float64).ravel()

    if snaps.ndim != 4 or snaps.shape[3] != 3:
        raise ValueError("snapshots must have shape (Nt, Ny, Nx, 3)")
    nt, ny, nx, _ = snaps.shape
    if gy.size != ny or gx.size != nx:
        raise ValueError("grid_x_m and grid_y_m must match snapshots (Ny, Nx)")
    if centers.shape != (nt, 2):
        raise ValueError("core_positions_m must have shape (Nt, 2)")
    if valid_aperture_radius_m <= 0.0:
        raise ValueError("valid_aperture_radius_m must be positive")
    if not (0 <= reference_frame < nt):
        raise ValueError("reference_frame out of range")

    dx = float(np.median(np.diff(gx)))
    dy = float(np.median(np.diff(gy)))
    x0, y0 = float(gx[0]), float(gy[0])

    # Comoving polar mesh (nr, nphi)
    rho = np.linspace(0.0, float(valid_aperture_radius_m), polar_nr, dtype=np.float64)
    phi = np.linspace(0.0, 2.0 * math.pi, polar_nphi, endpoint=False, dtype=np.float64)
    drho = float(rho[1] - rho[0]) if polar_nr > 1 else 1.0
    dphi = 2.0 * math.pi / float(polar_nphi)
    xi_x = rho[:, None] * np.cos(phi)[None, :]  # (Nr, Nphi)
    xi_y = rho[:, None] * np.sin(phi)[None, :]
    area_weights = (rho[:, None] * drho * dphi) / (math.pi * valid_aperture_radius_m**2)

    # Check domain validity margin (at least 1 spline guard cell inside bounds)
    x_lo, x_hi = float(gx[1]), float(gx[-2])
    y_lo, y_hi = float(gy[1]), float(gy[-2])
    ap_valid = (
        (centers[:, 0] - valid_aperture_radius_m >= x_lo)
        & (centers[:, 0] + valid_aperture_radius_m <= x_hi)
        & (centers[:, 1] - valid_aperture_radius_m >= y_lo)
        & (centers[:, 1] + valid_aperture_radius_m <= y_hi)
    )

    comoving_patches = np.empty((nt, polar_nr, polar_nphi, 3), dtype=np.float64)
    radii = np.full(nt, np.nan, dtype=np.float64)

    for k in range(nt):
        qx = (centers[k, 0] + xi_x - x0) / dx
        qy = (centers[k, 1] + xi_y - y0) / dy
        coords_2d = np.array([qy.ravel(), qx.ravel()], dtype=np.float64)
        patch = np.empty((polar_nr, polar_nphi, 3), dtype=np.float64)
        for comp in range(3):
            vals = map_coordinates(snaps[k, :, :, comp], coords_2d, order=3, mode="nearest")
            patch[:, :, comp] = vals.reshape((polar_nr, polar_nphi))
        norms = np.linalg.norm(patch, axis=-1, keepdims=True)
        patch = np.divide(patch, norms, out=patch, where=norms > 1.0e-12)
        comoving_patches[k] = patch
        mz_ring = np.mean(patch[:, :, 2], axis=1)
        radii[k] = _interp_zero_crossing_radius(rho, mz_ring)

    m_ref = comoving_patches[reference_frame]  # (Nr, Nphi, 3)
    r_ref = radii[reference_frame]

    # Build orthonormalized Goldstone translation modes (gx, gy) and m=0 breathing mode on polar patch
    dm_drho = np.gradient(m_ref, rho, axis=0)  # (Nr, Nphi, 3)
    dm_dphi = np.gradient(m_ref, dphi, axis=1)
    inv_rho = np.divide(1.0, rho, out=np.zeros_like(rho), where=rho > 1.0e-15)[:, None, None]

    cos_p = np.cos(phi)[None, :, None]
    sin_p = np.sin(phi)[None, :, None]
    g_tx = -(cos_p * dm_drho - sin_p * inv_rho * dm_dphi)
    g_ty = -(sin_p * dm_drho + cos_p * inv_rho * dm_dphi)
    # Pure azimuthally symmetric m=0 radial dilation mode: -rho * d(<m_ref>_phi)/drho
    m_ref_m0 = np.mean(m_ref, axis=1, keepdims=True)
    dm0_drho = np.gradient(m_ref_m0, rho, axis=0)
    g_breath_raw = -np.broadcast_to(rho[:, None, None] * dm0_drho, m_ref.shape).copy()

    def _inner(a: NDArray[np.float64], b: NDArray[np.float64]) -> float:
        return float(np.sum(np.sum(a * b, axis=-1) * area_weights))

    n_tx = math.sqrt(max(_inner(g_tx, g_tx), 1.0e-30))
    n_ty = math.sqrt(max(_inner(g_ty, g_ty), 1.0e-30))
    e_tx = g_tx / n_tx
    e_ty = g_ty - _inner(g_ty, e_tx) * e_tx
    e_ty /= math.sqrt(max(_inner(e_ty, e_ty), 1.0e-30))

    # Orthogonalize breathing mode against Goldstone translation modes
    e_br = g_breath_raw - _inner(g_breath_raw, e_tx) * e_tx - _inner(g_breath_raw, e_ty) * e_ty
    n_br = math.sqrt(max(_inner(e_br, e_br), 1.0e-30))
    e_br /= n_br

    res_shift = np.zeros((nt, 2), dtype=np.float64)
    breath_amp = np.zeros(nt, dtype=np.float64)
    quad_amp = np.zeros(nt, dtype=np.float64)
    rem_l2 = np.zeros(nt, dtype=np.float64)

    exp_m2 = np.exp(-2j * phi)[None, :]  # (1, Nphi)

    for k in range(nt):
        dm = comoving_patches[k] - m_ref
        c_tx = _inner(dm, e_tx)
        c_ty = _inner(dm, e_ty)
        res_shift[k] = (c_tx / n_tx, c_ty / n_ty)
        dm_no_trans = dm - c_tx * e_tx - c_ty * e_ty

        c_br = _inner(dm_no_trans, e_br)
        breath_amp[k] = c_br

        # m = +-2 azimuthal harmonic power of mz fluctuation for elliptical/quadrupolar distortion
        dmz_m2 = np.sum(dm_no_trans[:, :, 2] * exp_m2 * dphi, axis=1) / (2.0 * math.pi)
        quad_amp[k] = math.sqrt(2.0 * float(np.sum((np.abs(dmz_m2) ** 2) * rho * drho)) / (valid_aperture_radius_m**2))

        rem = dm_no_trans - c_br * e_br
        rem_l2[k] = math.sqrt(max(_inner(rem, rem), 0.0))

    return ComovingCoreDecompositionResult(
        interpolation_method="bicubic_spline",
        valid_aperture_radius_m=float(valid_aperture_radius_m),
        aperture_valid_mask=ap_valid,
        core_positions_m=centers,
        residual_translation_shift_m=res_shift,
        comoving_radii_m=radii,
        comoving_radius_delta_m=radii - r_ref,
        breathing_amplitude=breath_amp,
        quadrupolar_amplitude=quad_amp,
        orthogonal_remainder_l2=rem_l2,
    )


@dataclass(frozen=True)
class ScatteringTimeWindow:
    """One STFT window evaluated for probe-collision and wave-separation validity."""

    window_index: int
    t_start_s: float
    t_end_s: float
    core_s_range_m: tuple[float, float]
    minimum_probe_clearance_m: float
    accepted: bool
    reason_code: str | None
    carrier_transmission_ratio: float | None


@dataclass(frozen=True)
class MovingScatteringBackactionResult:
    """Time-windowed STFT spectrograms, collision gating, and inelastic sideband power."""

    frequencies_hz: NDArray[np.float64]
    windows: tuple[ScatteringTimeWindow, ...]
    transmitted_spectrogram: NDArray[np.float64]
    reflected_spectrogram: NDArray[np.float64]
    is_stationary: bool
    stationary_transmission: NDArray[np.float64] | None
    stationary_reason_code: str | None
    elastic_power: float | None
    sideband_power: float | None
    sideband_ratio: float | None
    dominant_sideband_offsets_hz: NDArray[np.float64]
    frequency_transfer_matrix: NDArray[np.float64] | None
    wave_separation_evidence: str = "unavailable"


def analyze_moving_texture_scattering(
    *,
    times_s: Sequence[float] | NDArray[np.floating],
    incident_signal: Sequence[float] | NDArray[np.floating],
    transmitted_signal: Sequence[float] | NDArray[np.floating],
    reflected_signal: Sequence[float] | NDArray[np.floating],
    core_s_m: Sequence[float] | NDArray[np.floating],
    core_radius_m: Sequence[float] | NDArray[np.floating] | float,
    probe_positions_s_m: Sequence[float],
    window_duration_s: float,
    window_step_s: float | None = None,
    probe_exclusion_margin_m: float = 10.0e-9,
    wave_separation_valid: Sequence[bool] | NDArray[np.bool_] | None = None,
    stationarity_cv_max: float = 0.08,
    carrier_frequency_hz: float | None = None,
    carrier_half_bandwidth_hz: float | None = None,
    top_sidebands: int = 4,
) -> MovingScatteringBackactionResult:
    """Analyze non-stationary scattering from a moving core, rejecting probe-collision windows."""
    t = np.asarray(times_s, dtype=np.float64)
    inc = np.asarray(incident_signal, dtype=np.float64)
    trans = np.asarray(transmitted_signal, dtype=np.float64)
    refl = np.asarray(reflected_signal, dtype=np.float64)
    cs = np.asarray(core_s_m, dtype=np.float64)

    nt = len(t)
    if t.ndim != 1 or any(arr.shape != (nt,) for arr in (inc, trans, refl, cs)) or nt < 8:
        raise ValueError("All signals and core_s_m must be 1D arrays of identical length >= 8")
    if not all(np.all(np.isfinite(arr)) for arr in (t, inc, trans, refl, cs)):
        raise ValueError("Times, signals and core positions must be finite")
    if not math.isfinite(window_duration_s) or window_duration_s <= 0:
        raise ValueError("window_duration_s must be finite and positive")
    if window_step_s is not None and (not math.isfinite(window_step_s) or window_step_s <= 0):
        raise ValueError("window_step_s must be finite and positive")
    if not math.isfinite(probe_exclusion_margin_m) or probe_exclusion_margin_m < 0:
        raise ValueError("probe_exclusion_margin_m must be finite and nonnegative")
    if not math.isfinite(stationarity_cv_max) or stationarity_cv_max < 0:
        raise ValueError("stationarity_cv_max must be finite and nonnegative")
    diffs = np.diff(t)
    if np.any(diffs <= 0.0):
        raise ValueError("times_s must be strictly increasing")
    dt = float(np.median(diffs))
    if float(np.max(np.abs(diffs - dt))) > 1.0e-6 * dt:
        raise ValueError("times_s must be uniformly sampled")

    cr = (
        np.full(nt, float(core_radius_m), dtype=np.float64)
        if np.ndim(core_radius_m) == 0
        else np.asarray(core_radius_m, dtype=np.float64)
    )
    if cr.shape != (nt,) or not np.all(np.isfinite(cr)) or np.any(cr < 0):
        raise ValueError("Core radii must be finite, nonnegative and match the time axis")
    if wave_separation_valid is None:
        sep_ok = np.zeros(nt, dtype=np.bool_)
        separation_evidence = "unavailable"
    else:
        sep_ok = np.asarray(wave_separation_valid)
        if sep_ok.shape != (nt,) or sep_ok.dtype.kind != "b":
            raise ValueError("wave_separation_valid must be a boolean mask matching the time axis")
        separation_evidence = "operator_declared_mask"
    probes_s = np.asarray(list(probe_positions_s_m), dtype=np.float64)
    if probes_s.ndim != 1 or probes_s.size == 0 or not np.all(np.isfinite(probes_s)):
        raise ValueError("probe_positions_s_m must contain finite probe stations")

    n_win = max(4, int(round(window_duration_s / dt)))
    if n_win > nt:
        n_win = nt
    step_s = window_step_s if window_step_s is not None else 0.5 * window_duration_s
    n_step = max(1, int(round(step_s / dt)))

    w_hann = 0.5 - 0.5 * np.cos(2.0 * math.pi * np.arange(n_win, dtype=np.float64) / float(n_win))
    w_hann /= float(np.mean(w_hann))
    freqs = np.fft.rfftfreq(n_win, d=dt)
    nf = len(freqs)

    starts = list(range(0, nt - n_win + 1, n_step))
    windows_meta: list[ScatteringTimeWindow] = []
    trans_spec_rows: list[NDArray[np.float64]] = []
    refl_spec_rows: list[NDArray[np.float64]] = []
    accepted_t_ratios: list[NDArray[np.float64]] = []
    accepted_carrier_t: list[float] = []

    scale = 2.0 / float(n_win)

    for w_idx, i0 in enumerate(starts):
        i1 = i0 + n_win
        sl = slice(i0, i1)
        # Clearance between core edge and nearest probe plane
        dist_to_probes = np.abs(cs[sl, None] - probes_s[None, :]) - cr[sl, None]
        min_clear = float(np.min(dist_to_probes))

        if min_clear < probe_exclusion_margin_m:
            accepted = False
            reason: str | None = "probe_core_collision"
        elif not bool(np.all(sep_ok[sl])):
            accepted = False
            reason = "insufficient_wave_separation"
        else:
            accepted = True
            reason = None

        inc_f = np.fft.rfft((inc[sl] - np.mean(inc[sl])) * w_hann) * scale
        tr_f = np.fft.rfft((trans[sl] - np.mean(trans[sl])) * w_hann) * scale
        rf_f = np.fft.rfft((refl[sl] - np.mean(refl[sl])) * w_hann) * scale

        p_inc = np.abs(inc_f) ** 2
        p_tr = np.abs(tr_f) ** 2
        p_rf = np.abs(rf_f) ** 2
        trans_spec_rows.append(p_tr)
        refl_spec_rows.append(p_rf)

        c_idx = (
            int(np.argmin(np.abs(freqs - carrier_frequency_hz)))
            if carrier_frequency_hz is not None
            else int(np.argmax(p_inc))
        )
        c_ratio: float | None = None
        if accepted and p_inc[c_idx] > 1.0e-24:
            c_ratio = float(p_tr[c_idx] / p_inc[c_idx])
            accepted_carrier_t.append(c_ratio)
            ratio_curve = np.divide(
                p_tr,
                p_inc,
                out=np.full(nf, np.nan, dtype=np.float64),
                where=p_inc > 1.0e-12 * float(np.max(p_inc)),
            )
            accepted_t_ratios.append(ratio_curve)

        windows_meta.append(
            ScatteringTimeWindow(
                window_index=w_idx,
                t_start_s=float(t[i0]),
                t_end_s=float(t[i1 - 1]),
                core_s_range_m=(float(np.min(cs[sl])), float(np.max(cs[sl]))),
                minimum_probe_clearance_m=min_clear,
                accepted=accepted,
                reason_code=reason,
                carrier_transmission_ratio=c_ratio,
            )
        )

    trans_spec = np.vstack(trans_spec_rows)
    refl_spec = np.vstack(refl_spec_rows)

    # Stationarity gate on accepted windows
    if len(accepted_carrier_t) >= 2:
        arr_c = np.asarray(accepted_carrier_t, dtype=np.float64)
        mean_c = float(np.mean(arr_c))
        cv_c = float(np.std(arr_c)) / max(mean_c, 1.0e-12)
        is_stat = cv_c <= stationarity_cv_max
    else:
        is_stat = False

    if is_stat and accepted_t_ratios:
        stack_t = np.vstack(accepted_t_ratios)
        cnt_t = np.sum(np.isfinite(stack_t), axis=0)
        stat_t: NDArray[np.float64] | None = np.divide(
            np.nansum(stack_t, axis=0),
            cnt_t,
            out=np.full(nf, np.nan, dtype=np.float64),
            where=cnt_t > 0,
        )
        stat_reason: str | None = None
    else:
        stat_t = None
        stat_reason = (
            "no_accepted_collision_free_windows"
            if not accepted_carrier_t
            else "non_stationary_scattering"
        )

    # Only accepted windows contribute to scientific estimates. Raw spectrograms
    # retain all windows alongside their quality flags for diagnostic inspection.
    accepted_indices = [w.window_index for w in windows_meta if w.accepted]
    sample_valid = (
        np.min(np.abs(cs[:, None] - probes_s[None, :]) - cr[:, None], axis=1)
        >= probe_exclusion_margin_m
    ) & sep_ok
    best_s0, best_s1 = 0, 0
    cur_s0 = None
    for idx_s, ok_flag in enumerate(sample_valid):
        if ok_flag and cur_s0 is None:
            cur_s0 = idx_s
        elif not ok_flag and cur_s0 is not None:
            if idx_s - cur_s0 > best_s1 - best_s0:
                best_s0, best_s1 = cur_s0, idx_s
            cur_s0 = None
    if cur_s0 is not None and nt - cur_s0 > best_s1 - best_s0:
        best_s0, best_s1 = cur_s0, nt

    elastic_p: float | None = None
    sideband_p: float | None = None
    sb_ratio: float | None = None
    sb_offsets = np.zeros(0, dtype=np.float64)
    transfer_mat: NDArray[np.float64] | None = None
    if accepted_indices:
        if best_s1 - best_s0 >= max(16, n_win):
            n_seg = best_s1 - best_s0
            w_seg = 0.5 - 0.5 * np.cos(2.0 * math.pi * np.arange(n_seg) / n_seg)
            w_seg /= float(np.mean(w_seg))
            tr_seg = trans[best_s0:best_s1]
            psd_freqs = np.fft.rfftfreq(n_seg, d=dt)
            eval_psd = np.abs(np.fft.rfft((tr_seg - np.mean(tr_seg)) * w_seg) * (2.0 / n_seg)) ** 2
        else:
            psd_freqs = freqs
            eval_psd = np.mean(trans_spec[accepted_indices], axis=0)
        f_car = (float(carrier_frequency_hz) if carrier_frequency_hz is not None
                 else float(psd_freqs[int(np.argmax(eval_psd))]))
        df_psd = float(psd_freqs[1] - psd_freqs[0]) if len(psd_freqs) > 1 else 1.0
        half_bw = float(carrier_half_bandwidth_hz) if carrier_half_bandwidth_hz is not None else 1.6 * df_psd
        carrier_mask = np.abs(psd_freqs - f_car) <= half_bw
        sideband_mask = (~carrier_mask) & (psd_freqs > 0.0)
        elastic_p = float(np.sum(eval_psd[carrier_mask]))
        sideband_p = float(np.sum(eval_psd[sideband_mask]))
        total = elastic_p + sideband_p
        sb_ratio = sideband_p / total if total > 0.0 else None
        indices = np.flatnonzero(sideband_mask)
        if indices.size:
            peaks = [int(i) for i in indices if
                     (i == 0 or eval_psd[i] >= eval_psd[i-1]) and
                     (i == len(eval_psd)-1 or eval_psd[i] >= eval_psd[i+1])]
            candidates = np.asarray(peaks if peaks else indices, dtype=np.int64)
            order = candidates[np.argsort(eval_psd[candidates])[::-1][:top_sidebands]]
            sb_offsets = psd_freqs[order] - f_car
        # A single measured input cannot identify a general frequency-transfer
        # matrix. Report only a driven carrier column when input is narrowband.
        if carrier_frequency_hz is not None:
            c_bin = int(np.argmin(np.abs(freqs - carrier_frequency_hz)))
            inc_p = np.mean([
                np.abs(np.fft.rfft((inc[i:i+n_win] - np.mean(inc[i:i+n_win])) * w_hann) * scale) ** 2
                for i in (starts[j] for j in accepted_indices)
            ], axis=0)
            carrier_region = np.abs(freqs - carrier_frequency_hz) <= (carrier_half_bandwidth_hz or 1.6 * (freqs[1] - freqs[0]))
            total_input = float(np.sum(inc_p[1:]))
            if inc_p[c_bin] > 1e-24 and total_input > 0 and float(np.sum(inc_p[carrier_region])) >= 0.95 * total_input:
                transfer_mat = np.full((nf, nf), np.nan, dtype=np.float64)
                transfer_mat[:, c_bin] = np.mean(trans_spec[accepted_indices], axis=0) / inc_p[c_bin]

    return MovingScatteringBackactionResult(
        frequencies_hz=freqs,
        windows=tuple(windows_meta),
        transmitted_spectrogram=trans_spec,
        reflected_spectrogram=refl_spec,
        is_stationary=is_stat,
        stationary_transmission=stat_t,
        stationary_reason_code=stat_reason,
        elastic_power=elastic_p,
        sideband_power=sideband_p,
        sideband_ratio=sb_ratio,
        dominant_sideband_offsets_hz=sb_offsets,
        frequency_transfer_matrix=transfer_mat,
        wave_separation_evidence=separation_evidence,
    )
