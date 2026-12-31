"""Collective motion removal, MSD/diffusion qualification, and dynamic spectra (Task 12).

Separates population drift, rigid rotation, and affine deformation from internal
collective modes while retaining lab-frame observables. Handles missing/dropped
track IDs cleanly without introducing center-of-mass jumps.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
import math
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray


RemovalMethod = Literal["none", "drift", "rigid", "affine"]
WindowName = Literal["hann", "hamming", "blackman", "rectangular"]

DEFAULT_MAX_DT_JITTER_REL: float = 1.0e-6


def _get_field(item: Any, *names: str, default: Any = None) -> Any:
    if isinstance(item, Mapping):
        for name in names:
            if name in item and item[name] is not None:
                return item[name]
        return default
    for name in names:
        val = getattr(item, name, None)
        if val is not None:
            return val
    return default


def _make_temporal_window(name: WindowName, nt: int) -> NDArray[np.float64]:
    if nt <= 1 or name == "rectangular":
        if name not in ("hann", "hamming", "blackman", "rectangular"):
            raise ValueError(f"Unsupported temporal window {name!r}")
        return np.ones(nt, dtype=np.float64)
    phase = (2.0 * math.pi * np.arange(nt, dtype=np.float64)) / float(nt)
    if name == "hann":
        w = 0.5 - 0.5 * np.cos(phase)
    elif name == "hamming":
        w = 0.54 - 0.46 * np.cos(phase)
    elif name == "blackman":
        w = 0.42 - 0.5 * np.cos(phase) + 0.08 * np.cos(2.0 * phase)
    else:
        raise ValueError(f"Unsupported temporal window {name!r}")
    mean_w = float(np.mean(w))
    if mean_w <= 0.0:
        return np.ones(nt, dtype=np.float64)
    return (w / mean_w).astype(np.float64, copy=False)


def _validate_uniform_times(
    times_s: NDArray[np.float64],
    *,
    time_kind: str | None = None,
    max_dt_jitter_rel: float = DEFAULT_MAX_DT_JITTER_REL,
) -> float:
    if time_kind == "assumed_1ps":
        raise ValueError("assumed_1ps synthetic timestamps cannot be used for physical Hz spectra")
    if times_s.ndim != 1 or times_s.size < 2 or not np.all(np.isfinite(times_s)):
        raise ValueError("times_s must be a 1D finite array with at least 2 samples")
    diffs = np.diff(times_s)
    if np.any(diffs <= 0.0):
        raise ValueError("times_s must be strictly increasing")
    dt_med = float(np.median(diffs))
    if float(np.max(np.abs(diffs - dt_med))) > max_dt_jitter_rel * dt_med:
        raise ValueError("times_s must be uniformly sampled within max_dt_jitter_rel")
    return dt_med


def _extract_result_time_kind(tracks_or_positions: Any) -> str | None:
    f_sums = _get_field(tracks_or_positions, "frame_summaries")
    if f_sums:
        for fs in f_sums:
            tk = _get_field(fs, "time_kind")
            if tk == "assumed_1ps":
                return "assumed_1ps"
    return None


def _assemble_track_panel(
    tracks_or_positions: Any,
    *,
    times_s: Sequence[float] | NDArray[np.floating] | None = None,
    radii_m: NDArray[np.floating] | None = None,
) -> tuple[
    NDArray[np.float64],
    tuple[str, ...],
    tuple[str | None, ...],
    NDArray[np.float64],
    NDArray[np.bool_],
    NDArray[np.float64] | None,
    NDArray[np.int64],
]:
    """Normalize input into (times_s, track_ids, object_ids, pos[Nt, N, 2], valid[Nt, N], radii, polarities)."""
    # Unwrap TextureResultV1 objects or serialized TextureResultV1 dicts directly
    if hasattr(tracks_or_positions, "tracks") and not isinstance(
        tracks_or_positions, (np.ndarray, Mapping, list, tuple)
    ):
        tracks_or_positions = list(getattr(tracks_or_positions, "tracks"))
    elif (
        isinstance(tracks_or_positions, Mapping)
        and tracks_or_positions.get("schema") == "fullmag.magnetic_textures.v1"
    ):
        tracks_or_positions = list(tracks_or_positions.get("tracks") or ())

    if isinstance(tracks_or_positions, np.ndarray):
        pos = np.asarray(tracks_or_positions, dtype=np.float64)
        if pos.ndim != 3 or pos.shape[2] != 2:
            raise ValueError("Position array must have shape (Nt, N, 2)")
        nt, n_sites, _ = pos.shape
        t_arr = (
            np.asarray(times_s, dtype=np.float64)
            if times_s is not None
            else np.arange(nt, dtype=np.float64)
        )
        if len(t_arr) != nt:
            raise ValueError("times_s length must match axis 0 of position array")
        valid = np.all(np.isfinite(pos), axis=-1)
        t_ids = tuple(f"track_{i}" for i in range(n_sites))
        obj_ids = tuple([None] * n_sites)
        r_arr = np.asarray(radii_m, dtype=np.float64) if radii_m is not None else None
        if r_arr is not None and r_arr.shape != (nt, n_sites):
            raise ValueError("radii_m must have shape (Nt, N)")
        return t_arr, t_ids, obj_ids, pos, valid, r_arr, np.ones(n_sites, dtype=np.int64)

    # Flatten Mapping[track_id, samples] or flat Sequence[TextureTrackSampleV1]
    records: list[Any] = []
    if isinstance(tracks_or_positions, Mapping):
        for tid, samples in tracks_or_positions.items():
            for s in samples:
                records.append((str(tid), s))
    else:
        for s in tracks_or_positions:
            tid = str(_get_field(s, "track_id", "detection_id", "id"))
            records.append((tid, s))

    if not records:
        raise ValueError("No track samples provided")

    unique_tids: list[str] = []
    tid_to_col: dict[str, int] = {}
    unique_times_set: set[float] = set()
    obj_by_col: dict[int, str | None] = {}
    pol_by_col: dict[int, int] = {}

    parsed_rows: list[tuple[float, int, float, float, float | None]] = []
    for tid, s in records:
        if tid not in tid_to_col:
            tid_to_col[tid] = len(unique_tids)
            unique_tids.append(tid)
        col = tid_to_col[tid]
        t_raw = _get_field(s, "time_s", "source_time_s")
        t_val = float(t_raw) if t_raw is not None else float( _get_field(s, "sequence", default=0) )
        pt = _get_field(s, "unwrapped_m", "center_m", "centre_m", "wrapped_m")
        if pt is not None:
            x_val, y_val = float(pt[0]), float(pt[1])
        else:
            xr = _get_field(s, "x_m", "x")
            yr = _get_field(s, "y_m", "y")
            x_val = float(xr) if xr is not None else float("nan")
            y_val = float(yr) if yr is not None else float("nan")
        rad_val = _get_field(s, "radius_m")
        r_f = float(rad_val) if rad_val is not None else None
        oid = _get_field(s, "object_id")
        if oid is not None and col not in obj_by_col:
            obj_by_col[col] = str(oid)
        pol = _get_field(s, "polarity")
        if pol is not None and col not in pol_by_col:
            pol_by_col[col] = -1 if float(pol) < 0.0 else 1
        unique_times_set.add(t_val)
        parsed_rows.append((t_val, col, x_val, y_val, r_f))

    sorted_times = np.asarray(sorted(unique_times_set), dtype=np.float64)
    time_to_row = {float(t): idx for idx, t in enumerate(sorted_times)}
    nt = len(sorted_times)
    n_sites = len(unique_tids)

    pos = np.full((nt, n_sites, 2), np.nan, dtype=np.float64)
    valid = np.zeros((nt, n_sites), dtype=np.bool_)
    has_any_rad = any(r[4] is not None for r in parsed_rows)
    r_mat = np.full((nt, n_sites), np.nan, dtype=np.float64) if has_any_rad else None

    for t_val, col, x_val, y_val, r_f in parsed_rows:
        row = time_to_row[t_val]
        if math.isfinite(x_val) and math.isfinite(y_val):
            pos[row, col, 0] = x_val
            pos[row, col, 1] = y_val
            valid[row, col] = True
        if r_mat is not None and r_f is not None and math.isfinite(r_f):
            r_mat[row, col] = r_f

    if radii_m is not None:
        r_mat = np.asarray(radii_m, dtype=np.float64)

    obj_ids = tuple(obj_by_col.get(c) for c in range(n_sites))
    pols = np.array([pol_by_col.get(c, 1) for c in range(n_sites)], dtype=np.int64)
    return sorted_times, tuple(unique_tids), obj_ids, pos, valid, r_mat, pols


@dataclass(frozen=True)
class PopulationMotionDecomposition:
    """Separates global drift/rotation/affine strain from comoving residual displacements."""

    removal_method: RemovalMethod
    times_s: NDArray[np.float64]
    track_ids: tuple[str, ...]
    common_track_ids: tuple[str, ...]
    common_id_count: int
    per_frame_common_counts: NDArray[np.int64]
    lab_positions_m: NDArray[np.float64]
    lab_displacements_m: NDArray[np.float64]
    comoving_positions_m: NDArray[np.float64]
    residual_displacements_m: NDArray[np.float64]
    drift_m: NDArray[np.float64]
    rotation_angle_rad: NDArray[np.float64]
    affine_matrices: NDArray[np.float64]


@dataclass(frozen=True)
class DiffusionGateConfig:
    """Qualification criteria before reporting a diffusion coefficient D."""

    min_independent_samples: int = 10
    min_exponent: float = 0.80
    max_exponent: float = 1.20
    min_r_squared: float = 0.94
    max_relative_uncertainty: float = 0.50
    min_displacement_floor_m2: float = 1.0e-26


@dataclass(frozen=True)
class MsdAndDiffusionResult:
    """Ensemble/time-lagged MSD in lab and comoving frames with gated diffusion fit."""

    lag_times_s: NDArray[np.float64]
    dimension: int
    independent_sample_count: int
    lab_msd_m2: NDArray[np.float64]
    comoving_msd_m2: NDArray[np.float64]
    lab_scaling_exponent: float | None
    comoving_scaling_exponent: float | None
    lab_is_diffusive_qualified: bool
    comoving_is_diffusive_qualified: bool
    lab_diffusion_m2_s: float | None
    lab_diffusion_uncertainty_m2_s: float | None
    lab_reason_code: str | None
    comoving_diffusion_m2_s: float | None
    comoving_diffusion_uncertainty_m2_s: float | None
    comoving_reason_code: str | None


@dataclass(frozen=True)
class VortexOrbitPhaseResult:
    """Orbit phase distribution, Kuramoto coherence, and pairwise phase differences."""

    times_s: NDArray[np.float64]
    track_ids: tuple[str, ...]
    polarities: NDArray[np.int64]
    lab_phases_rad: NDArray[np.float64]
    chirality_aligned_phases_rad: NDArray[np.float64]
    kuramoto_coherence: NDArray[np.float64]
    chirality_kuramoto_coherence: NDArray[np.float64]
    mean_pairwise_phase_diff_rad: dict[tuple[str, str], float]


@dataclass(frozen=True)
class CollectiveAnalysisConfig:
    """Unified configuration for collective motion removal, MSD gate, and spectra (1082)."""

    remove_motion: RemovalMethod = "affine"
    msd_min_independent_windows: int = 16
    window: WindowName = "hann"
    chain_axis: tuple[float, float] = (1.0, 0.0)
    period_vectors_m: NDArray[np.float64] | Sequence[Sequence[float]] | None = None

    def __post_init__(self) -> None:
        if self.remove_motion not in ("none", "drift", "rigid", "affine"):
            raise ValueError(f"Unsupported remove_motion {self.remove_motion!r}")
        if self.msd_min_independent_windows < 8:
            raise ValueError("msd_min_independent_windows must be >= 8")


@dataclass(frozen=True)
class CollectiveSpectrumConfig:
    """Configuration for spatiotemporal collective excitation spectra."""

    window: WindowName = "hann"
    removal_method: RemovalMethod = "drift"
    chain_axis: tuple[float, float] = (1.0, 0.0)
    period_vectors_m: NDArray[np.float64] | Sequence[Sequence[float]] | None = None
    periodic_axes: tuple[bool, bool] = (False, False)
    crystal_primitive_vectors_m: NDArray[np.float64] | Sequence[Sequence[float]] | None = None
    bloch_wavevector_rad_m: tuple[float, float] | None = None
    brillouin_path_labels: tuple[str, ...] | None = None
    time_kind: str | None = None
    max_dt_jitter_rel: float = DEFAULT_MAX_DT_JITTER_REL


@dataclass(frozen=True)
class CollectiveModePeakReconstruction:
    """Per-core complex phasor, amplitude, and phase reconstructed at a selected (k, f) peak."""

    channel: str
    k_vector_rad_m: NDArray[np.float64]
    frequency_hz: float
    track_ids: tuple[str, ...]
    reference_positions_m: NDArray[np.float64]
    phasors: NDArray[np.complex128]
    amplitudes: NDArray[np.float64]
    phases_rad: NDArray[np.float64]


@dataclass(frozen=True)
class CollectiveSpectrumResult:
    """Versioned spatiotemporal dynamic response/dispersion spectra across cores."""

    schema_version: str
    spectrum_kind: Literal["periodic_crystal_dispersion", "finite_system_response"]
    times_s: NDArray[np.float64]
    frequencies_hz: NDArray[np.float64]
    k_vectors_rad_m: NDArray[np.float64]
    track_ids: tuple[str, ...]
    reference_positions_m: NDArray[np.float64]
    motion_decomposition: PopulationMotionDecomposition
    density_power: NDArray[np.float64]
    longitudinal_power: NDArray[np.float64]
    transverse_power: NDArray[np.float64]
    radius_power: NDArray[np.float64] | None
    delta_m_power: NDArray[np.float64] | None
    reciprocal_basis_rad_m: NDArray[np.float64] | None
    per_site_temporal_fft: dict[str, NDArray[np.complex128]] = field(default_factory=dict)
    metadata: dict[str, Any] = field(default_factory=dict)


def decompose_population_motion(
    tracks_or_positions: Sequence[Any] | Mapping[str, Sequence[Any]] | NDArray[np.floating],
    *,
    times_s: Sequence[float] | NDArray[np.floating] | None = None,
    method: RemovalMethod = "drift",
    reference_frame: int = 0,
) -> PopulationMotionDecomposition:
    """Separate population drift, rigid rotation, or affine deformation from internal motion."""
    if method not in ("none", "drift", "rigid", "affine"):
        raise ValueError(f"Unsupported motion removal method {method!r}")

    t_arr, track_ids, _, pos, valid, _, _ = _assemble_track_panel(
        tracks_or_positions, times_s=times_s
    )
    nt, n_sites, _ = pos.shape
    if not (0 <= reference_frame < nt):
        raise ValueError("reference_frame out of range")

    common_all_mask = np.all(valid, axis=0)
    common_ids = tuple(track_ids[i] for i in np.flatnonzero(common_all_mask))

    ref_pos = pos[reference_frame].copy()
    # Fill any missing reference_frame slot with first valid position of that track
    for i in range(n_sites):
        if not valid[reference_frame, i]:
            v_rows = np.flatnonzero(valid[:, i])
            if v_rows.size:
                ref_pos[i] = pos[int(v_rows[0]), i]

    lab_disp = pos - ref_pos[None, :, :]
    comoving_pos = np.full_like(pos, np.nan)
    residual_disp = np.full_like(pos, np.nan)
    drift = np.zeros((nt, 2), dtype=np.float64)
    rot_angles = np.zeros(nt, dtype=np.float64)
    affines = np.broadcast_to(np.eye(2, dtype=np.float64), (nt, 2, 2)).copy()
    frame_common_counts = np.zeros(nt, dtype=np.int64)

    ref_valid = valid[reference_frame]

    for k in range(nt):
        pair_mask = valid[k] & ref_valid
        # Prefer global common subset when non-empty so reference centroid stays completely fixed,
        # and even when an ID drops out, matching (pos[k, pair_mask] - mean_k) vs (ref[pair_mask] - mean_ref_subset)
        # gives zero jump!
        idx = np.flatnonzero(pair_mask)
        frame_common_counts[k] = idx.size
        if idx.size == 0:
            continue

        rk_sub = pos[k, idx]
        r0_sub = ref_pos[idx]
        c_k = np.mean(rk_sub, axis=0)
        c_0 = np.mean(r0_sub, axis=0)
        d_k = c_k - c_0
        drift[k] = d_k

        active_k = np.flatnonzero(valid[k])

        if method == "none":
            comoving_pos[k, active_k] = pos[k, active_k]
            residual_disp[k, active_k] = pos[k, active_k] - ref_pos[active_k]
            continue

        if method == "drift" or idx.size < 2:
            comoving_pos[k, active_k] = pos[k, active_k] - d_k[None, :]
            residual_disp[k, active_k] = comoving_pos[k, active_k] - ref_pos[active_k]
            continue

        xk = rk_sub - c_k[None, :]
        x0 = r0_sub - c_0[None, :]

        if method == "rigid":
            # 2D Kabsch proper rotation R in SO(2): xk ~= x0 @ R^T
            cov = xk.T @ x0
            u_svd, _, vt_svd = np.linalg.svd(cov)
            rot_m = u_svd @ vt_svd
            if np.linalg.det(rot_m) < 0.0:
                u_svd[:, -1] *= -1.0
                rot_m = u_svd @ vt_svd
            rot_angles[k] = math.atan2(float(rot_m[1, 0]), float(rot_m[0, 0]))
            affines[k] = rot_m
            mapped = c_0[None, :] + (pos[k, active_k] - c_k[None, :]) @ rot_m
            comoving_pos[k, active_k] = mapped
            residual_disp[k, active_k] = mapped - ref_pos[active_k]
            continue

        # method == "affine"
        gram = x0.T @ x0
        if idx.size >= 3 and abs(float(np.linalg.det(gram))) > 1.0e-36:
            f_mat = (xk.T @ x0) @ np.linalg.inv(gram)
            if abs(float(np.linalg.det(f_mat))) > 1.0e-30:
                f_inv = np.linalg.inv(f_mat)
            else:
                f_inv = np.linalg.pinv(f_mat)
        else:
            f_mat = np.eye(2, dtype=np.float64)
            f_inv = np.eye(2, dtype=np.float64)
        affines[k] = f_mat
        u_svd, _, vt_svd = np.linalg.svd(f_mat)
        rot_m = u_svd @ vt_svd
        if np.linalg.det(rot_m) < 0.0:
            u_svd[:, -1] *= -1.0
            rot_m = u_svd @ vt_svd
        rot_angles[k] = math.atan2(float(rot_m[1, 0]), float(rot_m[0, 0]))
        mapped = c_0[None, :] + (pos[k, active_k] - c_k[None, :]) @ f_inv.T
        comoving_pos[k, active_k] = mapped
        residual_disp[k, active_k] = mapped - ref_pos[active_k]

    return PopulationMotionDecomposition(
        removal_method=method,
        times_s=t_arr,
        track_ids=track_ids,
        common_track_ids=common_ids,
        common_id_count=len(common_ids),
        per_frame_common_counts=frame_common_counts,
        lab_positions_m=pos,
        lab_displacements_m=lab_disp,
        comoving_positions_m=comoving_pos,
        residual_displacements_m=residual_disp,
        drift_m=drift,
        rotation_angle_rad=rot_angles,
        affine_matrices=affines,
    )


def _compute_msd_curve(
    positions: NDArray[np.float64],
    valid: NDArray[np.bool_],
    max_lag_steps: int,
    dimension: int,
) -> NDArray[np.float64]:
    nt = len(positions)
    coords = positions[:, :, :dimension]
    msd = np.zeros(max_lag_steps, dtype=np.float64)
    for lag in range(1, max_lag_steps + 1):
        mask = valid[: nt - lag] & valid[lag:]
        if not np.any(mask):
            msd[lag - 1] = np.nan
            continue
        disp = coords[lag:] - coords[: nt - lag]
        sq = np.sum(disp**2, axis=-1)
        msd[lag - 1] = float(np.mean(sq[mask]))
    return msd


def _qualify_diffusion_fit(
    lags_s: NDArray[np.float64],
    msd_m2: NDArray[np.float64],
    *,
    dimension: int,
    n_independent: int,
    gate: DiffusionGateConfig,
) -> tuple[bool, float | None, float | None, float | None, str | None]:
    if n_independent < gate.min_independent_samples:
        return False, None, None, None, "insufficient_independent_samples"
    finite = np.isfinite(msd_m2) & (msd_m2 > gate.min_displacement_floor_m2) & (lags_s > 0.0)
    if int(np.sum(finite)) < 5:
        return False, None, None, None, "stationary_or_caged"

    tau = lags_s[finite]
    y = msd_m2[finite]

    # Log-log anomalous diffusion scaling check: MSD ~ tau^alpha
    log_tau = np.log(tau)
    log_y = np.log(y)
    alpha, _ = np.polyfit(log_tau, log_y, 1)
    alpha_f = float(alpha)
    if not (gate.min_exponent <= alpha_f <= gate.max_exponent):
        return False, alpha_f, None, None, "non_diffusive_scaling"

    # Linear regression MSD(tau) = slope * tau + intercept with non-overlapping block uncertainty
    slope, intercept = np.polyfit(tau, y, 1)
    y_pred = slope * tau + intercept
    ss_res = float(np.sum((y - y_pred) ** 2))
    ss_tot = float(np.sum((y - np.mean(y)) ** 2))
    r2 = 1.0 - ss_res / ss_tot if ss_tot > 0.0 else 0.0
    if slope <= 0.0 or r2 < gate.min_r_squared:
        return False, alpha_f, None, None, "non_diffusive_scaling"

    d_est = float(slope) / (2.0 * float(dimension))
    dof = max(1, len(tau) - 2)
    s_xx = float(np.sum((tau - np.mean(tau)) ** 2))
    slope_se_ols = math.sqrt((ss_res / dof) / max(s_xx, 1.0e-36))
    # Inflate OLS standard error by autocorrelation factor sqrt(len(tau) / n_independent)
    corr_inflation = math.sqrt(max(1.0, len(tau) / float(n_independent)))
    d_unc = (slope_se_ols * corr_inflation) / (2.0 * float(dimension))
    if d_unc / d_est > gate.max_relative_uncertainty:
        return False, alpha_f, None, None, "excessive_uncertainty"

    return True, alpha_f, d_est, d_unc, None


def compute_msd_and_diffusion(
    tracks_or_positions: Sequence[Any] | Mapping[str, Sequence[Any]] | NDArray[np.floating],
    *,
    times_s: Sequence[float] | NDArray[np.floating] | None = None,
    dimension: Literal[1, 2] = 2,
    removal_method: RemovalMethod = "drift",
    max_lag_fraction: float = 0.25,
    gate: DiffusionGateConfig | None = None,
) -> MsdAndDiffusionResult:
    """Compute MSD in lab and comoving frames and apply strict diffusion qualification."""
    if dimension not in (1, 2):
        raise ValueError("dimension must be 1 or 2")
    inferred_tk = _extract_result_time_kind(tracks_or_positions)
    cfg = gate or DiffusionGateConfig()
    dec = decompose_population_motion(
        tracks_or_positions,
        times_s=times_s,
        method=removal_method,
    )
    dt = _validate_uniform_times(dec.times_s, time_kind=inferred_tk)
    nt, n_sites, _ = dec.lab_positions_m.shape
    max_lag = max(1, min(nt - 1, int(round(max_lag_fraction * nt))))
    lags_s = np.arange(1, max_lag + 1, dtype=np.float64) * dt

    valid_lab = np.all(np.isfinite(dec.lab_positions_m), axis=-1)
    valid_com = np.all(np.isfinite(dec.comoving_positions_m), axis=-1)

    lab_msd = _compute_msd_curve(dec.lab_positions_m, valid_lab, max_lag, dimension)
    com_msd = _compute_msd_curve(dec.comoving_positions_m, valid_com, max_lag, dimension)

    # Independent realizations: non-overlapping segments of length max_lag across active tracks
    n_non_overlapping_windows = max(1, (nt - 1) // max_lag)
    eff_particles_com = (dec.common_id_count if removal_method == "none"
                         else max(0, dec.common_id_count - 1))
    n_indep_lab = n_non_overlapping_windows * max(1, dec.common_id_count)
    n_indep_com = n_non_overlapping_windows * eff_particles_com

    lab_ok, lab_alpha, lab_d, lab_unc, lab_reason = _qualify_diffusion_fit(
        lags_s, lab_msd, dimension=dimension, n_independent=n_indep_lab, gate=cfg
    )
    com_ok, com_alpha, com_d, com_unc, com_reason = _qualify_diffusion_fit(
        lags_s, com_msd, dimension=dimension, n_independent=n_indep_com, gate=cfg
    )

    return MsdAndDiffusionResult(
        lag_times_s=lags_s,
        dimension=dimension,
        independent_sample_count=n_indep_com,
        lab_msd_m2=lab_msd,
        comoving_msd_m2=com_msd,
        lab_scaling_exponent=lab_alpha,
        comoving_scaling_exponent=com_alpha,
        lab_is_diffusive_qualified=lab_ok,
        comoving_is_diffusive_qualified=com_ok,
        lab_diffusion_m2_s=lab_d,
        lab_diffusion_uncertainty_m2_s=lab_unc,
        lab_reason_code=lab_reason,
        comoving_diffusion_m2_s=com_d,
        comoving_diffusion_uncertainty_m2_s=com_unc,
        comoving_reason_code=com_reason,
    )


def analyze_vortex_orbit_phases(
    tracks_or_positions: Sequence[Any] | Mapping[str, Sequence[Any]] | NDArray[np.floating],
    *,
    times_s: Sequence[float] | NDArray[np.floating] | None = None,
    disk_centers_m: Mapping[str, Sequence[float]] | NDArray[np.floating] | None = None,
    polarities: Sequence[int] | NDArray[np.integer] | None = None,
) -> VortexOrbitPhaseResult:
    """Compute per-core gyration phases, Kuramoto order parameter, and neighbor phase lags."""
    t_arr, track_ids, obj_ids, pos, valid, _, parsed_pols = _assemble_track_panel(
        tracks_or_positions, times_s=times_s
    )
    nt, n_sites, _ = pos.shape
    pol_arr = (
        np.where(np.asarray(polarities) < 0, -1, 1).astype(np.int64)
        if polarities is not None
        else parsed_pols
    )

    centers = np.zeros((n_sites, 2), dtype=np.float64)
    if isinstance(disk_centers_m, Mapping):
        for i in range(n_sites):
            key = obj_ids[i] if (obj_ids[i] in disk_centers_m) else track_ids[i]
            if key in disk_centers_m:
                c = np.asarray(disk_centers_m[key], dtype=np.float64).ravel()
                centers[i] = c[:2]
            else:
                centers[i] = np.nanmean(pos[:, i, :], axis=0)
    elif disk_centers_m is not None:
        c_arr = np.asarray(disk_centers_m, dtype=np.float64)
        if c_arr.shape != (n_sites, 2):
            raise ValueError("disk_centers_m array must have shape (N, 2)")
        centers[:] = c_arr
    else:
        centers = np.nanmean(pos, axis=0)

    rel = pos - centers[None, :, :]
    lab_phases = np.arctan2(rel[:, :, 1], rel[:, :, 0])
    chir_phases = lab_phases * pol_arr[None, :]

    kuramoto_lab = np.zeros(nt, dtype=np.float64)
    kuramoto_chir = np.zeros(nt, dtype=np.float64)
    for k in range(nt):
        m = valid[k]
        if np.any(m):
            kuramoto_lab[k] = float(np.abs(np.mean(np.exp(1j * lab_phases[k, m]))))
            kuramoto_chir[k] = float(np.abs(np.mean(np.exp(1j * chir_phases[k, m]))))

    pairwise: dict[tuple[str, str], float] = {}
    for i in range(n_sites):
        for j in range(i + 1, n_sites):
            both = valid[:, i] & valid[:, j]
            if np.any(both):
                mean_phasor = np.mean(np.exp(1j * (chir_phases[both, i] - chir_phases[both, j])))
                pairwise[(track_ids[i], track_ids[j])] = float(np.angle(mean_phasor))

    return VortexOrbitPhaseResult(
        times_s=t_arr,
        track_ids=track_ids,
        polarities=pol_arr,
        lab_phases_rad=lab_phases,
        chirality_aligned_phases_rad=chir_phases,
        kuramoto_coherence=kuramoto_lab,
        chirality_kuramoto_coherence=kuramoto_chir,
        mean_pairwise_phase_diff_rad=pairwise,
    )


def analyze_collective_modes(
    tracks_or_positions: Sequence[Any] | Mapping[str, Sequence[Any]] | NDArray[np.floating],
    *,
    times_s: Sequence[float] | NDArray[np.floating] | None = None,
    k_vectors_rad_m: NDArray[np.floating] | Sequence[Sequence[float]],
    radii_m: NDArray[np.floating] | None = None,
    delta_m: NDArray[np.floating] | None = None,
    config: CollectiveSpectrumConfig | None = None,
) -> CollectiveSpectrumResult:
    """Compute directional spatiotemporal spectra S(k, f) of density, displacements, radii, and delta_m."""
    cfg = config or CollectiveSpectrumConfig()
    inferred_tk = cfg.time_kind or _extract_result_time_kind(tracks_or_positions)
    t_arr, track_ids, _, pos, valid, r_mat, _ = _assemble_track_panel(
        tracks_or_positions, times_s=times_s, radii_m=radii_m
    )
    dt = _validate_uniform_times(
        t_arr, time_kind=inferred_tk, max_dt_jitter_rel=cfg.max_dt_jitter_rel
    )

    k_arr = np.asarray(k_vectors_rad_m, dtype=np.float64)
    if k_arr.ndim != 2 or k_arr.shape[1] != 2:
        raise ValueError("k_vectors_rad_m must have shape (Nk, 2)")

    dec = decompose_population_motion(pos, times_s=t_arr, method=cfg.removal_method)
    common_cols = np.flatnonzero(np.all(valid, axis=0))
    if common_cols.size == 0:
        raise ValueError("Collective spectrum requires at least 1 continuous track across the window")

    r_ref = dec.lab_positions_m[0, common_cols, :]  # (Nc, 2)
    pos_eval = (
        dec.lab_positions_m[:, common_cols, :]
        if cfg.removal_method == "none"
        else dec.comoving_positions_m[:, common_cols, :]
    )
    u_eval = pos_eval - np.mean(pos_eval, axis=0, keepdims=True)  # (Nt, Nc, 2)
    active_ids = tuple(track_ids[int(c)] for c in common_cols)

    nt, nc, _ = u_eval.shape
    w_t = _make_temporal_window(cfg.window, nt)
    # Use full two-sided frequencies with exp(+i 2*pi f t) temporal phase so cos(k.R - 2*pi f0 t)
    # peaks at (+k, +f0) for f0 > 0!
    freqs = np.fft.fftfreq(nt, d=dt)

    # Temporal transform with exp(+i 2*pi f t_n) == conj(fft(conj(signal))) = ifft(signal) * nt
    def _time_transform_plus_iwt(sig_t_c: NDArray[np.float64 | np.complex128]) -> NDArray[np.complex128]:
        weighted = sig_t_c * w_t[:, None]
        # ifft multiplies by exp(+i 2*pi m n / Nt) / Nt!
        return np.asarray(np.fft.ifft(weighted, axis=0), dtype=np.complex128)

    u_x_f = _time_transform_plus_iwt(u_eval[:, :, 0])  # (Nf, Nc)
    u_y_f = _time_transform_plus_iwt(u_eval[:, :, 1])  # (Nf, Nc)

    ax_default = np.asarray(cfg.chain_axis, dtype=np.float64)
    ax_default = ax_default / max(float(np.linalg.norm(ax_default)), 1.0e-30)

    nk = len(k_arr)
    nf = len(freqs)
    spatial_exp = np.exp(-1j * (k_arr @ r_ref.T)) / math.sqrt(float(nc))  # (Nk, Nc)

    long_power = np.zeros((nk, nf), dtype=np.float64)
    trans_power = np.zeros((nk, nf), dtype=np.float64)
    dens_power = np.zeros((nk, nf), dtype=np.float64)

    for ik in range(nk):
        kv = k_arr[ik]
        knorm = float(np.linalg.norm(kv))
        e_par = (kv / knorm) if knorm > 1.0e-18 else ax_default
        e_perp = np.array([-e_par[1], e_par[0]], dtype=np.float64)

        u_par_f = e_par[0] * u_x_f + e_par[1] * u_y_f  # (Nf, Nc)
        u_perp_f = e_perp[0] * u_x_f + e_perp[1] * u_y_f  # (Nf, Nc)

        amp_par = u_par_f @ spatial_exp[ik]  # (Nf,)
        amp_perp = u_perp_f @ spatial_exp[ik]
        long_power[ik] = np.abs(amp_par) ** 2
        trans_power[ik] = np.abs(amp_perp) ** 2

        rho_t = np.sum(
            np.exp(-1j * (pos_eval @ kv)) - np.exp(-1j * (r_ref @ kv))[None, :],
            axis=1,
        ) / math.sqrt(float(nc))
        rho_f = np.fft.ifft(rho_t * w_t)
        dens_power[ik] = np.abs(rho_f) ** 2

    per_site_fft: dict[str, NDArray[np.complex128]] = {
        "ux": u_x_f,
        "uy": u_y_f,
    }

    rad_power: NDArray[np.float64] | None = None
    if r_mat is not None:
        r_sub = r_mat[:, common_cols]
        if np.all(np.isfinite(r_sub)):
            dr_t = r_sub - np.mean(r_sub, axis=0, keepdims=True)
            dr_f = _time_transform_plus_iwt(dr_t)  # (Nf, Nc)
            per_site_fft["radius"] = dr_f
            amp_rad = spatial_exp @ dr_f.T  # (Nk, Nf)
            rad_power = np.abs(amp_rad) ** 2

    dm_power: NDArray[np.float64] | None = None
    if delta_m is not None:
        dm_arr = np.asarray(delta_m, dtype=np.float64)
        if (dm_arr.shape[:2] != (nt, pos.shape[1]) or dm_arr.ndim not in (2, 3)
                or (dm_arr.ndim == 3 and dm_arr.shape[2] != 3) or not np.all(np.isfinite(dm_arr))):
            raise ValueError("delta_m must be finite with shape (Nt, N) or (Nt, N, 3)")
        dm_sub = dm_arr[:, common_cols]
        if dm_sub.ndim == 2:
            dm_f = _time_transform_plus_iwt(dm_sub - np.mean(dm_sub, axis=0, keepdims=True))
            per_site_fft["delta_m"] = dm_f
            dm_power = np.abs(spatial_exp @ dm_f.T) ** 2
        elif dm_sub.ndim == 3:
            dm_power = np.zeros((nk, nf), dtype=np.float64)
            components = []
            for comp in range(dm_sub.shape[2]):
                c_f = _time_transform_plus_iwt(
                    dm_sub[:, :, comp] - np.mean(dm_sub[:, :, comp], axis=0, keepdims=True)
                )
                components.append(c_f)
                dm_power += np.abs(spatial_exp @ c_f.T) ** 2
            # Retain all components, matching the power summed above.
            per_site_fft["delta_m"] = np.stack(components, axis=-1)

    from .crystal_qualification import qualify_periodic_crystal
    qualification = qualify_periodic_crystal(
        pos, valid, k_arr, periodic_axes=cfg.periodic_axes,
        period_vectors_m=cfg.period_vectors_m, primitive_vectors_m=cfg.crystal_primitive_vectors_m,
    )
    recip_basis: NDArray[np.float64] | None = None
    spectrum_kind: Literal["periodic_crystal_dispersion", "finite_system_response"] = "finite_system_response"
    if qualification["qualified"]:
        if qualification["dimension"] == 1:
            p = np.asarray(cfg.period_vectors_m[0 if cfg.periodic_axes[0] else 1], dtype=np.float64)
            recip_basis = (2.0 * math.pi * p / float(p @ p))[None, :]
        else:
            pmat = np.asarray(cfg.period_vectors_m, dtype=np.float64)
            recip_basis = 2.0 * math.pi * np.linalg.inv(pmat).T
        spectrum_kind = "periodic_crystal_dispersion"

    return CollectiveSpectrumResult(
        schema_version="texture_collective_spectrum.v1",
        spectrum_kind=spectrum_kind,
        times_s=t_arr,
        frequencies_hz=freqs,
        k_vectors_rad_m=k_arr,
        track_ids=active_ids,
        reference_positions_m=r_ref,
        motion_decomposition=dec,
        density_power=dens_power,
        longitudinal_power=long_power,
        transverse_power=trans_power,
        radius_power=rad_power,
        delta_m_power=dm_power,
        reciprocal_basis_rad_m=recip_basis,
        per_site_temporal_fft=per_site_fft,
        metadata={
            "window": cfg.window,
            "removal_method": cfg.removal_method,
            "bloch_wavevector_rad_m": cfg.bloch_wavevector_rad_m,
            "brillouin_path_labels": cfg.brillouin_path_labels,
            "chain_axis": ax_default,
            "crystal_qualification": qualification,
        },
    )


def reconstruct_collective_mode_at_peak(
    spectrum: CollectiveSpectrumResult,
    *,
    channel: Literal["longitudinal", "transverse", "radius", "delta_m"] = "longitudinal",
    k_index: int,
    frequency_index: int,
) -> CollectiveModePeakReconstruction:
    """Reconstruct per-core complex phasors (amplitude & phase) at a selected spectral peak."""
    if not (0 <= k_index < len(spectrum.k_vectors_rad_m)):
        raise ValueError("k_index out of range")
    if not (0 <= frequency_index < len(spectrum.frequencies_hz)):
        raise ValueError("frequency_index out of range")

    kv = spectrum.k_vectors_rad_m[k_index]
    knorm = float(np.linalg.norm(kv))
    ax_default = np.asarray(spectrum.metadata.get("chain_axis", (1.0, 0.0)), dtype=np.float64)
    e_par = (kv / knorm) if knorm > 1.0e-18 else ax_default
    e_perp = np.array([-e_par[1], e_par[0]], dtype=np.float64)

    # per_site_temporal_fft used exp(+i 2*pi f t_n), so its value at +f0 > 0 is directly
    # the spatial phasor A_j ~ exp(+i k . R_j) in u_j(t) = Re[ A_j exp(-i 2*pi f t) ].
    if channel == "longitudinal":
        ux = spectrum.per_site_temporal_fft["ux"][frequency_index]
        uy = spectrum.per_site_temporal_fft["uy"][frequency_index]
        phasors = e_par[0] * ux + e_par[1] * uy
    elif channel == "transverse":
        ux = spectrum.per_site_temporal_fft["ux"][frequency_index]
        uy = spectrum.per_site_temporal_fft["uy"][frequency_index]
        phasors = e_perp[0] * ux + e_perp[1] * uy
    elif channel == "radius":
        if "radius" not in spectrum.per_site_temporal_fft:
            raise ValueError("Radius channel was not computed in this CollectiveSpectrumResult")
        phasors = spectrum.per_site_temporal_fft["radius"][frequency_index]
    elif channel == "delta_m":
        if "delta_m" not in spectrum.per_site_temporal_fft:
            raise ValueError("delta_m channel was not computed in this CollectiveSpectrumResult")
        phasors = spectrum.per_site_temporal_fft["delta_m"][frequency_index]
    else:
        raise ValueError(f"Unsupported channel {channel!r}")

    # Multiply by 2 for single-sided physical cosine amplitude when f != 0
    scale = 2.0 if spectrum.frequencies_hz[frequency_index] != 0.0 else 1.0
    phasors = np.asarray(scale * phasors, dtype=np.complex128)
    return CollectiveModePeakReconstruction(
        channel=channel,
        k_vector_rad_m=kv,
        frequency_hz=float(spectrum.frequencies_hz[frequency_index]),
        track_ids=spectrum.track_ids,
        reference_positions_m=spectrum.reference_positions_m,
        phasors=phasors,
        amplitudes=np.abs(phasors),
        phases_rad=np.angle(phasors),
    )
