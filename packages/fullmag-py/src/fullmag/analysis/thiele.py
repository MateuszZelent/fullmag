"""Inverse identification and forward prediction of massless and massive Thiele dynamics.

Implements Task 13 of the Magnetic Textures master plan, ``docs/physics/1080`` (§2.6, §4.3–4.4,
§5.2, §10.4), and ``docs/specs/frontend-v2/35`` (§4.1 ``ThieleTrajectoryFitResourceV2``):

.. math::

    \\mathcal{M}\\,\\ddot{\\mathbf{R}}_c(t)
    + \\mathbf{G} \\times (\\dot{\\mathbf{R}}_c(t) - \\mathbf{u}_s(t))
    + \\alpha\\hat{\\mathcal{D}}\\,(\\dot{\\mathbf{R}}_c(t) - \\mathbf{u}_s(t))
    + \\hat{\\kappa}\\,(\\mathbf{R}_c(t) - \\mathbf{R}_0)
    = \\mathbf{F}_{\\mathrm{ext}}(t)

Features:
- Strict uniform-sampling validation (relative timestamp jitter ``<= 1e-6``).
- Savitzky–Golay velocity and acceleration estimation with interior-window trimming.
- Column-equilibrated SVD rank and condition-number identifiability gate:
  separates identifiable dimensionless/normalized ratios (when neither an external
  force scale ``F_ext(t)`` nor topological ``G_z`` anchor is available) from full
  SI parameter identification (``kg``, ``N s/m``, ``N/m``).
- Calibrated covariance matrix, standard errors, 95% confidence intervals, residuals,
  Skyrmion Hall angle ``theta_SkHE``, and RK4 forward trajectory predictor for
  cross-validating independent runs.
- Automatic rejection of fitting windows containing topology loss, missing frames,
  core-count changes, core collisions, or ``V-AV`` pair creation/annihilation events.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
import math
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray

MU_0: float = 4.0e-7 * math.pi
DEFAULT_GAMMA_0: float = 2.211e5
DEFAULT_MAX_DT_JITTER_REL: float = 1.0e-6

ThieleModelLiteral = Literal["massless", "massive", "auto"]
ThieleFitRegimeLiteral = Literal[
    "massive_calibrated",
    "massless_steady_or_driven",
    "uncalibrated_ratios_only",
    "not_identifiable",
]

_DISQUALIFYING_EVENT_KINDS: frozenset[str] = frozenset(
    {
        "annihilation_candidate",
        "polarity_switch",
        "pair_creation",
        "pair_annihilation",
        "merged_detection",
        "lost",
        "edge_escape",
    }
)


def _require_savgol():
    try:
        from scipy.signal import savgol_filter
    except ModuleNotFoundError as exc:
        raise RuntimeError(
            "Thiele Savitzky–Golay differentiation requires SciPy; "
            "install optional group 'fullmag[textures]'."
        ) from exc
    return savgol_filter


@dataclass(frozen=True)
class ThieleFitConfig:
    """Configuration for massless / massive Thiele inverse identification (1080 §5.2)."""

    window_samples: int = 11
    polyorder: int = 4
    model: ThieleModelLiteral = "massive"
    include_trap: bool = True
    anisotropic_trap: bool = False
    anisotropic_dissipation: bool = False
    fit_equilibrium_offset: bool = False
    max_condition_number: float = 1.0e6
    max_dt_jitter_rel: float = DEFAULT_MAX_DT_JITTER_REL
    max_relative_q_deviation: float = 0.15

    def __post_init__(self) -> None:
        if (
            isinstance(self.window_samples, bool)
            or not isinstance(self.window_samples, int)
            or self.window_samples < 5
            or (self.window_samples % 2) == 0
        ):
            raise ValueError(
                f"window_samples must be an odd integer >= 5, got {self.window_samples!r}"
            )
        if (
            isinstance(self.polyorder, bool)
            or not isinstance(self.polyorder, int)
            or not (2 <= self.polyorder < self.window_samples)
        ):
            raise ValueError(
                f"polyorder must satisfy 2 <= polyorder < window_samples ({self.window_samples}), got {self.polyorder!r}"
            )
        if self.model not in {"massless", "massive", "auto"}:
            raise ValueError(
                f"model must be 'massless', 'massive', or 'auto', got {self.model!r}"
            )
        if not math.isfinite(self.max_condition_number) or self.max_condition_number <= 1.0:
            raise ValueError("max_condition_number must be finite and > 1")
        if not math.isfinite(self.max_dt_jitter_rel) or self.max_dt_jitter_rel < 0.0:
            raise ValueError("max_dt_jitter_rel must be finite and non-negative")
        if (
            not math.isfinite(self.max_relative_q_deviation)
            or self.max_relative_q_deviation <= 0.0
        ):
            raise ValueError("max_relative_q_deviation must be finite and positive")


@dataclass(frozen=True)
class ThieleTrajectoryFitResult:
    """Versioned inverse Thiele fit result matching Spec 35 ``ThieleTrajectoryFitResourceV2``."""

    schema_version: Literal["thiele_fit.v1"]
    fit_regime: ThieleFitRegimeLiteral
    identifiable: bool
    absolute_scale_identifiable: bool
    condition_number: float
    gyromagnetic_z: float | None
    mass_kg: float | None
    dissipation_tensor_2x2: NDArray[np.float64] | None
    spring_tensor_2x2: NDArray[np.float64] | None
    equilibrium_offset_xy_m: tuple[float, float]
    skyrmion_hall_angle_rad: float | None
    identifiable_ratios: dict[str, float]
    std_errors: dict[str, float]
    confidence_intervals_95: dict[str, tuple[float, float]]
    covariance_matrix: NDArray[np.float64]
    parameter_names: tuple[str, ...]
    r_squared: float
    residual_rms_n: float
    residuals_xy: NDArray[np.float64]
    sample_count_used: int
    dt_s: float
    provenance: dict[str, Any] = field(default_factory=dict)
    warnings: tuple[str, ...] = ()


def compute_topological_gyrocoupling_z(
    *,
    ms_a_per_m: float,
    thickness_m: float,
    q_top: float,
    gamma_0: float = DEFAULT_GAMMA_0,
) -> float:
    """Compute exact Thiele gyrovector component ``G_z = -(4*pi*mu_0*Ms*L_z/gamma_0)*Q`` [N s/m]."""
    for label, val in (
        ("ms_a_per_m", ms_a_per_m),
        ("thickness_m", thickness_m),
        ("gamma_0", gamma_0),
    ):
        if not math.isfinite(val) or val <= 0.0:
            raise ValueError(f"{label} must be finite and positive")
    if not math.isfinite(q_top) or abs(q_top) < 1e-6:
        raise ValueError("q_top must be finite and non-zero for topological G_z calibration")
    return float(-(4.0 * math.pi * MU_0 * ms_a_per_m * thickness_m / gamma_0) * q_top)


def _extract_track_arrays(
    timestamps_or_samples: Sequence[Any] | NDArray[np.floating],
    positions_xy_m: NDArray[np.floating] | None,
) -> tuple[
    NDArray[np.float64],
    NDArray[np.float64],
    list[str] | None,
    NDArray[np.float64] | None,
]:
    if positions_xy_m is not None:
        t_arr = np.asarray(timestamps_or_samples, dtype=np.float64)
        pos_arr = np.asarray(positions_xy_m, dtype=np.float64)
        return t_arr, pos_arr, None, None

    samples = list(timestamps_or_samples)
    if not samples:
        raise ValueError("track samples must be non-empty")

    times: list[float] = []
    coords: list[tuple[float, float]] = []
    statuses: list[str] = []
    qs: list[float] = []
    has_q = False
    segment_ids: set[str] = set()
    track_ids: set[str] = set()

    def _resolve_sample_status(
        status_raw: Any,
        quality_raw: Any,
        legacy_raw: Any,
    ) -> str:
        for candidate in (status_raw, quality_raw, legacy_raw):
            if candidate is not None:
                s = str(candidate).strip()
                if s and s != "ok":
                    return s
        return "ok"

    for item in samples:
        if isinstance(item, Mapping):
            t_val = item.get("source_time_s", item.get("time_s"))
            if item.get("unwrapped_m") is not None:
                xy = item["unwrapped_m"]
                x_val, y_val = xy[0], xy[1]
            elif item.get("wrapped_m") is not None:
                xy = item["wrapped_m"]
                x_val, y_val = xy[0], xy[1]
            elif item.get("center_m") is not None:
                xy = item["center_m"]
                x_val, y_val = xy[0], xy[1]
            else:
                x_val, y_val = item.get("x_m"), item.get("y_m")
            st_val = _resolve_sample_status(
                item.get("status"),
                item.get("quality"),
                item.get("legacy_status"),
            )
            seg_val = item.get("segment_id")
            trk_val = item.get("track_id")
            q_val = item.get("q_local", item.get("q"))
        else:
            t_val = getattr(item, "source_time_s", getattr(item, "time_s", None))
            xy = getattr(item, "unwrapped_m", None)
            if xy is None:
                xy = getattr(item, "wrapped_m", None)
            if xy is None:
                xy = getattr(item, "center_m", None)
            if xy is not None:
                x_val, y_val = xy[0], xy[1]
            else:
                x_val = getattr(item, "x_m", None)
                y_val = getattr(item, "y_m", None)
            st_val = _resolve_sample_status(
                getattr(item, "status", None),
                getattr(item, "quality", None),
                getattr(item, "legacy_status", None),
            )
            seg_val = getattr(item, "segment_id", None)
            trk_val = getattr(item, "track_id", None)
            q_val = getattr(item, "q_local", getattr(item, "q", None))

        if seg_val is not None and str(seg_val).strip():
            segment_ids.add(str(seg_val).strip())
        if trk_val is not None and str(trk_val).strip():
            track_ids.add(str(trk_val).strip())

        if t_val is None:
            raise ValueError("track sample is missing physical timestamp")
        if x_val is None or y_val is None:
            raise ValueError(
                f"track sample at t={t_val} has missing coordinates (status={st_val!r}); "
                "Thiele fit rejects windows containing gaps or topology loss"
            )
        times.append(float(t_val))
        coords.append((float(x_val), float(y_val)))
        statuses.append(st_val)
        if q_val is not None:
            has_q = True
            qs.append(float(q_val))
        else:
            qs.append(float("nan"))

    if len(track_ids) > 1:
        raise ValueError(
            f"Thiele fit window rejected: track samples mix multiple track_id values ({sorted(track_ids)})"
        )
    if len(segment_ids) > 1:
        raise ValueError(
            f"Thiele fit window rejected: track samples span multiple discontinuous segment_id values ({sorted(segment_ids)})"
        )

    return (
        np.asarray(times, dtype=np.float64),
        np.asarray(coords, dtype=np.float64),
        statuses,
        (np.asarray(qs, dtype=np.float64) if has_q else None),
    )


def _solve_equilibrated_ols(
    design: NDArray[np.float64],
    rhs: NDArray[np.float64],
    max_cond: float,
) -> tuple[NDArray[np.float64], NDArray[np.float64], float, bool, NDArray[np.float64]]:
    """Column-equilibrated SVD OLS solver returning (theta, cov_matrix, cond_num, full_rank, residuals)."""
    n_rows, n_cols = design.shape
    col_norms = np.linalg.norm(design, axis=0)
    if np.any(col_norms <= 1e-30):
        return (
            np.full(n_cols, np.nan),
            np.full((n_cols, n_cols), np.nan),
            float("inf"),
            False,
            rhs.copy(),
        )

    a_scaled = design / col_norms[None, :]
    u, s, vt = np.linalg.svd(a_scaled, full_matrices=False)
    cond = float(s[0] / s[-1]) if s[-1] > 1e-30 else float("inf")
    identifiable = bool(math.isfinite(cond) and cond <= max_cond and n_rows > n_cols)

    # Pseudo-inverse with singular value cutoff
    s_cut = 1e-12 * float(s[0])
    s_inv = np.where(s > s_cut, 1.0 / np.maximum(s, 1e-300), 0.0)
    theta_scaled = vt.T @ (s_inv * (u.T @ rhs))
    theta = theta_scaled / col_norms

    residuals = rhs - (design @ theta)
    dof = max(1, n_rows - n_cols)
    sigma2 = float(np.sum(residuals ** 2)) / float(dof)

    cov_scaled = sigma2 * (vt.T * (s_inv ** 2)[None, :]) @ vt
    inv_scale = 1.0 / col_norms
    cov = cov_scaled * np.outer(inv_scale, inv_scale)
    return theta, cov, cond, identifiable, residuals


def fit_thiele_trajectory(
    timestamps_or_samples: Sequence[Any] | NDArray[np.floating],
    positions_xy_m: NDArray[np.floating] | None = None,
    *,
    external_force_n: NDArray[np.floating] | None = None,
    spin_drift_velocity_m_s: NDArray[np.floating] | tuple[float, float] | None = None,
    known_gyrocoupling_z: float | None = None,
    ms_a_per_m: float | None = None,
    thickness_m: float | None = None,
    q_top: float | None = None,
    gamma_0: float = DEFAULT_GAMMA_0,
    statuses: Sequence[str] | None = None,
    q_trace: Sequence[float] | NDArray[np.floating] | None = None,
    core_counts: Sequence[int] | NDArray[np.integer] | None = None,
    events: Sequence[Mapping[str, Any] | Any] | None = None,
    config: ThieleFitConfig | None = None,
) -> ThieleTrajectoryFitResult:
    """Fit massless or massive Thiele equation parameters with identifiability gating."""
    savgol_filter = _require_savgol()
    cfg = config if config is not None else ThieleFitConfig()

    t_arr, pos_arr, extracted_statuses, extracted_q = _extract_track_arrays(
        timestamps_or_samples, positions_xy_m
    )
    if t_arr.ndim != 1 or t_arr.size < max(2 * cfg.window_samples + 3, 21):
        raise ValueError(
            f"Thiele trajectory fit requires at least {max(2 * cfg.window_samples + 3, 21)} uniform samples, got {t_arr.size}"
        )
    if pos_arr.shape != (t_arr.size, 2) or not np.all(np.isfinite(pos_arr)):
        raise ValueError(
            "positions_xy_m must be finite with shape (Nt, 2); windows with NaN/expelled cores are rejected"
        )
    if not np.all(np.isfinite(t_arr)):
        raise ValueError("timestamps_s must contain only finite values")

    dts = np.diff(t_arr)
    if np.any(dts <= 0.0):
        raise ValueError("timestamps_s must be strictly increasing")
    dt_med = float(np.median(dts))
    rel_jitter = float(np.max(np.abs(dts - dt_med))) / dt_med
    if rel_jitter > cfg.max_dt_jitter_rel:
        raise ValueError(
            f"nonuniform timestamps in Thiele fit: max relative jitter {rel_jitter:.3e} > {cfg.max_dt_jitter_rel:.3e}"
        )

    # Gate 1: Reject windows with topology loss, core-count changes, or collision/switch events
    eff_statuses = list(statuses) if statuses is not None else extracted_statuses
    if eff_statuses is not None:
        if len(eff_statuses) != t_arr.size:
            raise ValueError("statuses length must match timestamps_s")
        bad_st = [st for st in eff_statuses if st != "ok"]
        if bad_st:
            raise ValueError(
                f"Thiele fit window rejected due to non-ok topology/tracking status: {bad_st[0]!r}"
            )

    eff_q = (
        np.asarray(q_trace, dtype=np.float64)
        if q_trace is not None
        else extracted_q
    )
    if eff_q is not None:
        if eff_q.shape != (t_arr.size,) or not np.all(np.isfinite(eff_q)):
            raise ValueError("q_trace contains non-finite values indicating topology loss")
        q0 = float(eff_q[0])
        if abs(q0) < 0.20 or np.any(eff_q * q0 <= 0.0):
            raise ValueError("Thiele fit window rejected: topological charge collapsed or switched sign")
        if float(np.max(np.abs(eff_q - q0))) > cfg.max_relative_q_deviation * abs(q0):
            raise ValueError(
                "Thiele fit window rejected: topological charge deviates beyond quasi-rigid Thiele bound"
            )

    if core_counts is not None:
        cc = np.asarray(core_counts, dtype=np.int64)
        if cc.shape != (t_arr.size,) or np.any(cc < 1) or len(np.unique(cc)) > 1:
            raise ValueError(
                "Thiele fit window rejected: core count changed inside fitting window (nucleation/annihilation/collision)"
            )

    t_min, t_max = float(t_arr[0]), float(t_arr[-1])
    if events is not None:
        for ev in events:
            ev_kind = (
                str(ev.get("kind", ""))
                if isinstance(ev, Mapping)
                else str(getattr(ev, "kind", ""))
            )
            t_b = float(
                ev.get("t_begin_s", t_min)
                if isinstance(ev, Mapping)
                else getattr(ev, "t_begin_s", t_min)
            )
            t_e = float(
                ev.get("t_end_s", t_b)
                if isinstance(ev, Mapping)
                else getattr(ev, "t_end_s", t_b)
            )
            if ev_kind in _DISQUALIFYING_EVENT_KINDS and t_e >= t_min and t_b <= t_max:
                raise ValueError(
                    f"Thiele fit window [{t_min:.3e}, {t_max:.3e}] s overlaps disqualifying event {ev_kind!r}"
                )

    # Resolve topological G_z calibration when provided
    resolved_known_gz = known_gyrocoupling_z
    if resolved_known_gz is None and (
        ms_a_per_m is not None and thickness_m is not None and q_top is not None
    ):
        resolved_known_gz = compute_topological_gyrocoupling_z(
            ms_a_per_m=ms_a_per_m,
            thickness_m=thickness_m,
            q_top=q_top,
            gamma_0=gamma_0,
        )
    if resolved_known_gz is not None and (
        not math.isfinite(resolved_known_gz) or abs(resolved_known_gz) <= 1e-30
    ):
        raise ValueError("known_gyrocoupling_z must be finite and non-zero")

    # Prepare spin drift u_s(t) and external force F_ext(t)
    nt = t_arr.size
    if spin_drift_velocity_m_s is None:
        u_s = np.zeros((nt, 2), dtype=np.float64)
    else:
        us_raw = np.asarray(spin_drift_velocity_m_s, dtype=np.float64)
        if us_raw.shape == (2,):
            u_s = np.broadcast_to(us_raw[None, :], (nt, 2)).copy()
        elif us_raw.shape == (nt, 2):
            u_s = us_raw.copy()
        else:
            raise ValueError(
                f"spin_drift_velocity_m_s must have shape (2,) or ({nt}, 2)"
            )

    has_nonzero_force = False
    if external_force_n is None:
        f_ext = np.zeros((nt, 2), dtype=np.float64)
    else:
        f_ext = np.asarray(external_force_n, dtype=np.float64)
        if f_ext.shape == (2,):
            f_ext = np.broadcast_to(f_ext[None, :], (nt, 2)).copy()
        elif f_ext.shape != (nt, 2):
            raise ValueError(f"external_force_n must have shape (2,) or ({nt}, 2)")
        if not np.all(np.isfinite(f_ext)):
            raise ValueError("external_force_n must be finite")
        has_nonzero_force = bool(float(np.linalg.norm(f_ext)) > 1e-30)

    # Savitzky–Golay smoothed position, velocity, and acceleration on interior window
    half_w = cfg.window_samples // 2
    r_smooth = savgol_filter(
        pos_arr, window_length=cfg.window_samples, polyorder=cfg.polyorder, deriv=0, axis=0
    )
    v_est = savgol_filter(
        pos_arr,
        window_length=cfg.window_samples,
        polyorder=cfg.polyorder,
        deriv=1,
        delta=dt_med,
        axis=0,
    )
    a_est = savgol_filter(
        pos_arr,
        window_length=cfg.window_samples,
        polyorder=cfg.polyorder,
        deriv=2,
        delta=dt_med,
        axis=0,
    )

    sl = slice(half_w, nt - half_w)
    r_in = r_smooth[sl]
    v_in = v_est[sl]
    a_in = a_est[sl]
    us_in = u_s[sl]
    f_in = f_ext[sl]
    w_in = v_in - us_in  # relative velocity (dR/dt - u_s)
    n_used = r_in.shape[0]

    # Skyrmion Hall angle from mean steady velocity relative to mean drive direction (if nonzero mean drift)
    mean_v = np.mean(v_in, axis=0)
    speed_mean = float(np.hypot(mean_v[0], mean_v[1]))
    mean_drive_dir: NDArray[np.float64] | None = None
    mean_us = np.mean(us_in, axis=0)
    mean_f = np.mean(f_in, axis=0)
    if float(np.hypot(mean_us[0], mean_us[1])) > 1e-12:
        mean_drive_dir = mean_us / float(np.hypot(mean_us[0], mean_us[1]))
    elif float(np.hypot(mean_f[0], mean_f[1])) > 1e-30:
        mean_drive_dir = mean_f / float(np.hypot(mean_f[0], mean_f[1]))

    if mean_drive_dir is not None and speed_mean > 1e-9:
        v_par = float(mean_v[0] * mean_drive_dir[0] + mean_v[1] * mean_drive_dir[1])
        v_perp = float(-mean_v[0] * mean_drive_dir[1] + mean_v[1] * mean_drive_dir[0])
        hall_angle: float | None = float(math.atan2(v_perp, v_par))
    else:
        hall_angle = None

    use_mass = cfg.model in {"massive", "auto"}
    warnings_list: list[str] = []

    # Build regressor columns for stacked [x_0..x_{N-1}, y_0..y_{N-1}] equations (2 * n_used rows)
    def _assemble_columns(
        *,
        include_gz_unknown: bool,
        include_mass_col: bool,
    ) -> tuple[NDArray[np.float64], list[str]]:
        cols: list[NDArray[np.float64]] = []
        names: list[str] = []
        if include_mass_col:
            cols.append(np.concatenate([a_in[:, 0], a_in[:, 1]]))
            names.append("mass_kg")
        if include_gz_unknown:
            # G x w = (-G_z * w_y, +G_z * w_x)
            cols.append(np.concatenate([-w_in[:, 1], w_in[:, 0]]))
            names.append("gyromagnetic_z")
        if cfg.anisotropic_dissipation:
            cols.append(np.concatenate([w_in[:, 0], np.zeros(n_used)]))
            names.append("dissipation_xx")
            cols.append(np.concatenate([w_in[:, 1], w_in[:, 0]]))
            names.append("dissipation_xy")
            cols.append(np.concatenate([np.zeros(n_used), w_in[:, 1]]))
            names.append("dissipation_yy")
        else:
            cols.append(np.concatenate([w_in[:, 0], w_in[:, 1]]))
            names.append("dissipation_iso")

        if cfg.include_trap:
            if cfg.anisotropic_trap:
                cols.append(np.concatenate([r_in[:, 0], np.zeros(n_used)]))
                names.append("spring_xx")
                cols.append(np.concatenate([r_in[:, 1], r_in[:, 0]]))
                names.append("spring_xy")
                cols.append(np.concatenate([np.zeros(n_used), r_in[:, 1]]))
                names.append("spring_yy")
            else:
                cols.append(np.concatenate([r_in[:, 0], r_in[:, 1]]))
                names.append("spring_iso")

        if cfg.fit_equilibrium_offset and cfg.include_trap:
            cols.append(np.concatenate([-np.ones(n_used), np.zeros(n_used)]))
            names.append("force_offset_x")
            cols.append(np.concatenate([np.zeros(n_used), -np.ones(n_used)]))
            names.append("force_offset_y")

        return np.column_stack(cols), names

    # Case A: Neither external force nor known G_z scale -> homogeneous system!
    # Normalize by G_z = 1 (move G x w to RHS: M/G_z a + D/G_z w + kappa/G_z r = -(-w_y, +w_x) = (w_y, -w_x))
    if not has_nonzero_force and resolved_known_gz is None:
        design_r, names_r = _assemble_columns(
            include_gz_unknown=False, include_mass_col=use_mass
        )
        rhs_r = np.concatenate([w_in[:, 1], -w_in[:, 0]])
        theta_r, cov_r, cond_r, ident_r, res_r = _solve_equilibrated_ols(
            design_r, rhs_r, cfg.max_condition_number
        )
        if not ident_r and cfg.model == "auto" and use_mass:
            design_r, names_r = _assemble_columns(
                include_gz_unknown=False, include_mass_col=False
            )
            theta_r, cov_r, cond_r, ident_r, res_r = _solve_equilibrated_ols(
                design_r, rhs_r, cfg.max_condition_number
            )

        ratio_names_map = {
            "mass_kg": "mass_over_gz_s",
            "dissipation_iso": "dissipation_over_gz",
            "dissipation_xx": "dissipation_xx_over_gz",
            "dissipation_xy": "dissipation_xy_over_gz",
            "dissipation_yy": "dissipation_yy_over_gz",
            "spring_iso": "spring_over_gz_per_s",
            "spring_xx": "spring_xx_over_gz_per_s",
            "spring_xy": "spring_xy_over_gz_per_s",
            "spring_yy": "spring_yy_over_gz_per_s",
        }
        mapped_names = tuple(ratio_names_map.get(nm, nm) for nm in names_r)
        ratios: dict[str, float] = {}
        se_map: dict[str, float] = {}
        ci_map: dict[str, tuple[float, float]] = {}
        for idx, r_name in enumerate(mapped_names):
            val = float(theta_r[idx])
            se = math.sqrt(max(0.0, float(cov_r[idx, idx]))) if math.isfinite(cov_r[idx, idx]) else float("nan")
            ratios[r_name] = val
            se_map[r_name] = se
            ci_map[r_name] = (val - 1.96 * se, val + 1.96 * se)

        ss_tot = float(np.sum((rhs_r - np.mean(rhs_r)) ** 2))
        ss_res = float(np.sum(res_r ** 2))
        r2 = (1.0 - ss_res / ss_tot) if ss_tot > 1e-30 else 0.0
        res_2d = np.column_stack([res_r[:n_used], res_r[n_used:]])
        warnings_list.append(
            "Absolute force/gyrovector scale absent (F_ext == 0 and known_gyrocoupling_z is None); "
            "reporting identifiable parameter ratios divided by G_z."
        )
        return ThieleTrajectoryFitResult(
            schema_version="thiele_fit.v1",
            fit_regime="uncalibrated_ratios_only" if ident_r else "not_identifiable",
            identifiable=ident_r,
            absolute_scale_identifiable=False,
            condition_number=cond_r,
            gyromagnetic_z=None,
            mass_kg=None,
            dissipation_tensor_2x2=None,
            spring_tensor_2x2=None,
            equilibrium_offset_xy_m=(0.0, 0.0),
            skyrmion_hall_angle_rad=hall_angle,
            identifiable_ratios=ratios,
            std_errors=se_map,
            confidence_intervals_95=ci_map,
            covariance_matrix=cov_r,
            parameter_names=mapped_names,
            r_squared=r2,
            residual_rms_n=float(math.sqrt(np.mean(res_r ** 2))),
            residuals_xy=res_2d,
            sample_count_used=n_used,
            dt_s=dt_med,
            provenance={
                "window_samples": cfg.window_samples,
                "polyorder": cfg.polyorder,
                "model": cfg.model,
            },
            warnings=tuple(warnings_list),
        )

    # Case B: Calibrated SI scale via F_ext(t) and/or known topological G_z
    fit_gz = resolved_known_gz is None
    rhs = np.concatenate([f_in[:, 0], f_in[:, 1]])
    if not fit_gz:
        assert resolved_known_gz is not None
        rhs = rhs - np.concatenate(
            [-resolved_known_gz * w_in[:, 1], resolved_known_gz * w_in[:, 0]]
        )

    design, param_names = _assemble_columns(
        include_gz_unknown=fit_gz, include_mass_col=use_mass
    )
    theta, cov, cond, ident, res = _solve_equilibrated_ols(
        design, rhs, cfg.max_condition_number
    )
    used_mass_final = use_mass
    if not ident and cfg.model == "auto" and use_mass:
        design_ml, names_ml = _assemble_columns(
            include_gz_unknown=fit_gz, include_mass_col=False
        )
        theta_ml, cov_ml, cond_ml, ident_ml, res_ml = _solve_equilibrated_ols(
            design_ml, rhs, cfg.max_condition_number
        )
        if ident_ml:
            design, param_names = design_ml, names_ml
            theta, cov, cond, ident, res = theta_ml, cov_ml, cond_ml, ident_ml, res_ml
            used_mass_final = False
            warnings_list.append(
                "Inertial acceleration column rank-deficient in 'auto' mode; selected massless Thiele model."
            )

    p_map = {nm: float(theta[i]) for i, nm in enumerate(param_names)}
    se_map = {
        nm: (
            math.sqrt(max(0.0, float(cov[i, i])))
            if math.isfinite(cov[i, i])
            else float("nan")
        )
        for i, nm in enumerate(param_names)
    }
    ci_map = {
        nm: (p_map[nm] - 1.96 * se_map[nm], p_map[nm] + 1.96 * se_map[nm])
        for nm in param_names
    }

    gz_val = resolved_known_gz if not fit_gz else p_map["gyromagnetic_z"]
    mass_val = p_map["mass_kg"] if used_mass_final else 0.0

    if cfg.anisotropic_dissipation:
        d_mat = np.array(
            [
                [p_map["dissipation_xx"], p_map["dissipation_xy"]],
                [p_map["dissipation_xy"], p_map["dissipation_yy"]],
            ],
            dtype=np.float64,
        )
    else:
        d_iso = p_map["dissipation_iso"]
        d_mat = np.array([[d_iso, 0.0], [0.0, d_iso]], dtype=np.float64)

    if cfg.include_trap:
        if cfg.anisotropic_trap:
            k_mat = np.array(
                [
                    [p_map["spring_xx"], p_map["spring_xy"]],
                    [p_map["spring_xy"], p_map["spring_yy"]],
                ],
                dtype=np.float64,
            )
        else:
            k_iso = p_map["spring_iso"]
            k_mat = np.array([[k_iso, 0.0], [0.0, k_iso]], dtype=np.float64)
    else:
        k_mat = np.zeros((2, 2), dtype=np.float64)

    eq_offset = (0.0, 0.0)
    if cfg.fit_equilibrium_offset and cfg.include_trap and abs(np.linalg.det(k_mat)) > 1e-30:
        f_off = np.array([p_map["force_offset_x"], p_map["force_offset_y"]])
        r0_vec = np.linalg.solve(k_mat, f_off)
        eq_offset = (float(r0_vec[0]), float(r0_vec[1]))

    ratios_cal: dict[str, float] = {}
    if gz_val is not None and abs(gz_val) > 1e-30:
        if used_mass_final:
            ratios_cal["mass_over_gz_s"] = mass_val / gz_val
        ratios_cal["dissipation_over_gz"] = float(0.5 * (d_mat[0, 0] + d_mat[1, 1])) / gz_val
        if cfg.include_trap:
            ratios_cal["spring_over_gz_per_s"] = float(0.5 * (k_mat[0, 0] + k_mat[1, 1])) / gz_val

    ss_tot = float(np.sum((rhs - np.mean(rhs)) ** 2))
    ss_res = float(np.sum(res ** 2))
    r2 = (1.0 - ss_res / ss_tot) if ss_tot > 1e-30 else 0.0
    res_2d = np.column_stack([res[:n_used], res[n_used:]])

    if not ident:
        warnings_list.append(
            f"Design matrix condition number {cond:.3e} exceeds threshold {cfg.max_condition_number:.3e}."
        )
        regime: ThieleFitRegimeLiteral = "not_identifiable"
    elif used_mass_final:
        regime = "massive_calibrated"
    else:
        regime = "massless_steady_or_driven"

    return ThieleTrajectoryFitResult(
        schema_version="thiele_fit.v1",
        fit_regime=regime,
        identifiable=ident,
        absolute_scale_identifiable=ident,
        condition_number=cond,
        gyromagnetic_z=float(gz_val) if (ident and gz_val is not None) else None,
        mass_kg=(float(mass_val) if used_mass_final else 0.0) if ident else None,
        dissipation_tensor_2x2=d_mat if ident else None,
        spring_tensor_2x2=k_mat if ident else None,
        equilibrium_offset_xy_m=eq_offset,
        skyrmion_hall_angle_rad=hall_angle,
        identifiable_ratios=ratios_cal,
        std_errors=se_map,
        confidence_intervals_95=ci_map,
        covariance_matrix=cov,
        parameter_names=tuple(param_names),
        r_squared=r2,
        residual_rms_n=float(math.sqrt(np.mean(res ** 2))),
        residuals_xy=res_2d,
        sample_count_used=n_used,
        dt_s=dt_med,
        provenance={
            "window_samples": cfg.window_samples,
            "polyorder": cfg.polyorder,
            "model": "massive" if used_mass_final else "massless",
            "calibrated_by": "known_gyrocoupling_z" if not fit_gz else "external_force_n",
        },
        warnings=tuple(warnings_list),
    )


def predict_thiele_trajectory(
    fit: ThieleTrajectoryFitResult,
    timestamps_s: Sequence[float] | NDArray[np.floating],
    *,
    r0_xy_m: tuple[float, float],
    v0_xy_m_s: tuple[float, float] = (0.0, 0.0),
    external_force_n: NDArray[np.floating] | None = None,
    spin_drift_velocity_m_s: NDArray[np.floating] | tuple[float, float] | None = None,
) -> NDArray[np.float64]:
    """Forward-integrate a fitted calibrated Thiele model on an independent drive schedule."""
    if not fit.identifiable or not fit.absolute_scale_identifiable:
        raise ValueError(
            "predict_thiele_trajectory requires an identifiable calibrated ThieleTrajectoryFitResult"
        )
    assert fit.gyromagnetic_z is not None
    assert fit.dissipation_tensor_2x2 is not None
    assert fit.spring_tensor_2x2 is not None

    t_arr = np.asarray(timestamps_s, dtype=np.float64)
    nt = t_arr.size
    if t_arr.ndim != 1 or nt < 2 or np.any(np.diff(t_arr) <= 0.0):
        raise ValueError("timestamps_s must be a strictly increasing 1D array")

    f_arr = (
        np.zeros((nt, 2), dtype=np.float64)
        if external_force_n is None
        else np.broadcast_to(np.asarray(external_force_n, dtype=np.float64), (nt, 2)).copy()
    )
    us_arr = (
        np.zeros((nt, 2), dtype=np.float64)
        if spin_drift_velocity_m_s is None
        else np.broadcast_to(
            np.asarray(spin_drift_velocity_m_s, dtype=np.float64), (nt, 2)
        ).copy()
    )

    gz = fit.gyromagnetic_z
    d_mat = fit.dissipation_tensor_2x2
    k_mat = fit.spring_tensor_2x2
    r_eq = np.asarray(fit.equilibrium_offset_xy_m, dtype=np.float64)
    mass = float(fit.mass_kg or 0.0)

    pos = np.zeros((nt, 2), dtype=np.float64)
    pos[0] = r0_xy_m

    if mass > 1e-35:
        vel = np.asarray(v0_xy_m_s, dtype=np.float64).copy()
        for i in range(nt - 1):
            dt = float(t_arr[i + 1] - t_arr[i])
            f0, f1 = f_arr[i], f_arr[i + 1]
            f_mid = 0.5 * (f0 + f1)
            u0, u1 = us_arr[i], us_arr[i + 1]
            u_mid = 0.5 * (u0 + u1)
            r = pos[i]

            def _acc_at(r_c: NDArray[np.float64], v_c: NDArray[np.float64], f_c: NDArray[np.float64], u_c: NDArray[np.float64]) -> NDArray[np.float64]:
                w = v_c - u_c
                g_x_w = np.array([-gz * w[1], gz * w[0]], dtype=np.float64)
                return (f_c - g_x_w - (d_mat @ w) - (k_mat @ (r_c - r_eq))) / mass

            k1_r = vel
            k1_v = _acc_at(r, vel, f0, u0)
            k2_r = vel + 0.5 * dt * k1_v
            k2_v = _acc_at(r + 0.5 * dt * k1_r, vel + 0.5 * dt * k1_v, f_mid, u_mid)
            k3_r = vel + 0.5 * dt * k2_v
            k3_v = _acc_at(r + 0.5 * dt * k2_r, vel + 0.5 * dt * k2_v, f_mid, u_mid)
            k4_r = vel + dt * k3_v
            k4_v = _acc_at(r + dt * k3_r, vel + dt * k3_v, f1, u1)
            pos[i + 1] = r + (dt / 6.0) * (k1_r + 2.0 * k2_r + 2.0 * k3_r + k4_r)
            vel = vel + (dt / 6.0) * (k1_v + 2.0 * k2_v + 2.0 * k3_v + k4_v)
    else:
        # Massless 1st-order ODE: (G_mat + D_mat) (dR/dt - u_s) = F_ext - K (R - R_eq)
        g_mat = np.array([[0.0, -gz], [gz, 0.0]], dtype=np.float64)
        gd_inv = np.linalg.inv(g_mat + d_mat)
        for i in range(nt - 1):
            dt = float(t_arr[i + 1] - t_arr[i])
            r = pos[i]
            f0, f1 = f_arr[i], f_arr[i + 1]
            f_mid = 0.5 * (f0 + f1)
            u0, u1 = us_arr[i], us_arr[i + 1]
            u_mid = 0.5 * (u0 + u1)
            k1 = u0 + gd_inv @ (f0 - k_mat @ (r - r_eq))
            k2 = u_mid + gd_inv @ (f_mid - k_mat @ (r + 0.5 * dt * k1 - r_eq))
            k3 = u_mid + gd_inv @ (f_mid - k_mat @ (r + 0.5 * dt * k2 - r_eq))
            k4 = u1 + gd_inv @ (f1 - k_mat @ (r + dt * k3 - r_eq))
            pos[i + 1] = r + (dt / 6.0) * (k1 + 2.0 * k2 + 2.0 * k3 + k4)

    return pos


__all__ = [
    "ThieleFitConfig",
    "ThieleTrajectoryFitResult",
    "compute_topological_gyrocoupling_z",
    "fit_thiele_trajectory",
    "predict_thiele_trajectory",
]
