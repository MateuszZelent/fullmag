"""Nonlinear spin-texture spectroscopy: Hilbert instantaneous frequency, Driven-FRC foldover,
certified Floquet stability integration, Welch 3MS bicoherence, and V-AV core-energy correlation.

Implements Task 18 of the Magnetic Textures master plan, ``docs/physics/1080`` (§2.7–2.8, §4.3,
§5.2, §10.5), ``docs/physics/0843``, ``docs/physics/0844``, ``docs/physics/0853``,
``docs/physics/1040``, and ``docs/specs/frontend-v2/35`` (§2.6, §4.1).
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
import json
import math
from pathlib import Path
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray

from fullmag.analysis.parametric_stability import (
    FloquetStabilityCrossing,
    FloquetStabilitySample,
    floquet_stability_crossings,
)

DEFAULT_MAX_DT_JITTER_REL: float = 1.0e-6
_VALID_WINDOWS = ("hann", "hamming", "blackman", "rectangular")

PointStabilityLiteral = Literal[
    "stable",
    "unstable",
    "unresolved_within_band",
    "unverified_no_floquet",
]
ThreeMagnonChannelKindLiteral = Literal[
    "spontaneous_3ms_candidate",
    "phase_coupled_candidate",
    "driven_harmonic_artifact",
]


# ── 1. Strict Uniform Time-Axis Validation & Explicit Resampling ──────────────


@dataclass(frozen=True)
class UniformTimeAxisInfo:
    """Validated uniform temporal sampling summary."""

    sample_count: int
    dt_s: float
    duration_s: float
    nyquist_hz: float
    rayleigh_df_hz: float
    max_relative_jitter: float


@dataclass(frozen=True)
class ResampledUniformSeries:
    """Explicitly resampled uniform series preserving true source-limited Nyquist bound."""

    timestamps_s: NDArray[np.float64]
    values: NDArray[np.float64]
    dt_s: float
    grid_nyquist_hz: float
    effective_nyquist_hz: float
    max_source_gap_s: float
    is_resampled: Literal[True] = True


def validate_uniform_time_axis(
    timestamps_s: Sequence[float] | NDArray[np.floating],
    *,
    min_samples: int = 4,
    max_dt_jitter_rel: float = DEFAULT_MAX_DT_JITTER_REL,
) -> UniformTimeAxisInfo:
    """Validate strictly increasing, uniform timestamps within ``max_dt_jitter_rel``."""
    if not math.isfinite(max_dt_jitter_rel) or max_dt_jitter_rel < 0.0:
        raise ValueError("max_dt_jitter_rel must be finite and non-negative")
    t_arr = np.asarray(timestamps_s, dtype=np.float64)
    if t_arr.ndim != 1 or t_arr.size < min_samples:
        raise ValueError(
            f"timestamps_s must be a 1D sequence with at least {min_samples} samples, got {t_arr.shape}"
        )
    if not np.all(np.isfinite(t_arr)):
        raise ValueError("timestamps_s must contain only finite timestamps")

    dts = np.diff(t_arr)
    if np.any(dts <= 0.0):
        raise ValueError("timestamps_s must be strictly monotonically increasing")
    dt_med = float(np.median(dts))
    rel_jit = float(np.max(np.abs(dts - dt_med))) / dt_med
    if rel_jit > max_dt_jitter_rel:
        raise ValueError(
            f"nonuniform timestamps: max |dt - dt_s| / dt_s = {rel_jit:.3e} exceeds {max_dt_jitter_rel:.3e}"
        )
    duration = float(t_arr[-1] - t_arr[0])
    return UniformTimeAxisInfo(
        sample_count=int(t_arr.size),
        dt_s=dt_med,
        duration_s=duration,
        nyquist_hz=0.5 / dt_med,
        rayleigh_df_hz=1.0 / (float(t_arr.size) * dt_med),
        max_relative_jitter=rel_jit,
    )


def resample_to_uniform_grid(
    timestamps_s: Sequence[float] | NDArray[np.floating],
    values: Sequence[float] | NDArray[np.floating],
    *,
    dt_s: float | None = None,
) -> ResampledUniformSeries:
    """Explicitly resample a variable-step series onto a new uniform grid.

    Never claims to recover bandwidth lost across large adaptive steps:
    ``effective_nyquist_hz = min(0.5 / dt_s, 0.5 / max_source_gap_s)``.
    """
    t_src = np.asarray(timestamps_s, dtype=np.float64)
    v_src = np.asarray(values, dtype=np.float64)
    if t_src.ndim != 1 or t_src.size < 4 or not np.all(np.isfinite(t_src)):
        raise ValueError("timestamps_s must be a finite 1D array with >= 4 samples")
    dts = np.diff(t_src)
    if np.any(dts <= 0.0):
        raise ValueError("timestamps_s must be strictly increasing")
    if v_src.shape[0] != t_src.size or not np.all(np.isfinite(v_src)):
        raise ValueError("values must be finite with leading length matching timestamps_s")

    max_gap = float(np.max(dts))
    target_dt = float(np.median(dts)) if dt_s is None else float(dt_s)
    if not math.isfinite(target_dt) or target_dt <= 0.0:
        raise ValueError("dt_s must be finite and positive")

    n_out = int(math.floor((float(t_src[-1] - t_src[0])) / target_dt)) + 1
    if n_out < 4:
        raise ValueError("resampled grid has fewer than 4 samples")
    t_uni = float(t_src[0]) + np.arange(n_out, dtype=np.float64) * target_dt

    if v_src.ndim == 1:
        v_uni = np.interp(t_uni, t_src, v_src)
    else:
        flat = v_src.reshape(t_src.size, -1)
        cols = [np.interp(t_uni, t_src, flat[:, j]) for j in range(flat.shape[1])]
        v_uni = np.column_stack(cols).reshape((n_out, *v_src.shape[1:]))

    grid_nyq = 0.5 / target_dt
    eff_nyq = min(grid_nyq, 0.5 / max_gap)
    return ResampledUniformSeries(
        timestamps_s=t_uni,
        values=v_uni,
        dt_s=target_dt,
        grid_nyquist_hz=grid_nyq,
        effective_nyquist_hz=eff_nyq,
        max_source_gap_s=max_gap,
    )


# ── 2. Slavin–Tiberkevich Backbone & Hilbert Instantaneous Frequency ──────────


@dataclass(frozen=True)
class SlavinTiberkevichBackboneFit:
    """Linear-in-power nonlinear frequency shift ``omega_NL(p) = omega_0 + N * p``."""

    omega_0_rad_s: float
    f_0_hz: float
    nonlinear_shift_n_rad_s: float
    nonlinear_shift_n_hz: float
    r_squared: float
    residuals_rad_s: NDArray[np.float64]
    valid_power_range: tuple[float, float]
    power_definition: str


@dataclass(frozen=True)
class HilbertSpectroscopyResult:
    """Analytic Hilbert envelope, masked instantaneous frequency, and optional backbone fit."""

    timestamps_s: NDArray[np.float64]
    analytic_signal: NDArray[np.complex128]
    envelope: NDArray[np.float64]
    unwrapped_phase_rad: NDArray[np.float64]
    f_inst_hz: NDArray[np.float64]
    f_inst_masked_hz: NDArray[np.float64]
    valid_mask: NDArray[np.bool_]
    backbone_fit: SlavinTiberkevichBackboneFit | None = None


def _fit_linear_backbone(
    power_p: NDArray[np.float64],
    omega_rad_s: NDArray[np.float64],
    power_definition: str,
) -> SlavinTiberkevichBackboneFit:
    if power_p.size < 3:
        raise ValueError("Backbone fit requires at least 3 valid power samples")
    design = np.column_stack([np.ones_like(power_p), power_p])
    coeffs, _, _, _ = np.linalg.lstsq(design, omega_rad_s, rcond=None)
    omega_0 = float(coeffs[0])
    n_shift = float(coeffs[1])
    pred = omega_0 + n_shift * power_p
    res = omega_rad_s - pred
    ss_tot = float(np.sum((omega_rad_s - np.mean(omega_rad_s)) ** 2))
    ss_res = float(np.sum(res ** 2))
    r2 = (1.0 - ss_res / ss_tot) if ss_tot > 1e-30 else 1.0
    return SlavinTiberkevichBackboneFit(
        omega_0_rad_s=omega_0,
        f_0_hz=omega_0 / (2.0 * math.pi),
        nonlinear_shift_n_rad_s=n_shift,
        nonlinear_shift_n_hz=n_shift / (2.0 * math.pi),
        r_squared=r2,
        residuals_rad_s=res,
        valid_power_range=(float(np.min(power_p)), float(np.max(power_p))),
        power_definition=power_definition,
    )


def _analytic_hilbert_fft(signal_1d: NDArray[np.float64]) -> NDArray[np.complex128]:
    """Pure-NumPy exact FFT analytic signal matching ``scipy.signal.hilbert``."""
    n = signal_1d.size
    xf = np.fft.fft(signal_1d)
    h = np.zeros(n, dtype=np.float64)
    if n % 2 == 0:
        h[0] = 1.0
        h[n // 2] = 1.0
        h[1 : n // 2] = 2.0
    else:
        h[0] = 1.0
        h[1 : (n + 1) // 2] = 2.0
    return np.fft.ifft(xf * h).astype(np.complex128, copy=False)


def compute_hilbert_instantaneous_frequency(
    timestamps_s: Sequence[float] | NDArray[np.floating],
    signal: Sequence[float] | NDArray[np.floating],
    *,
    min_amplitude_rel: float = 0.05,
    edge_trim_fraction: float = 0.03,
    detrend_mean: bool = True,
    fit_slavin_tiberkevich: bool = False,
    power_scale: float = 1.0,
    power_definition: str = "envelope_squared_p = |s_a(t)|^2 / power_scale",
    max_dt_jitter_rel: float = DEFAULT_MAX_DT_JITTER_REL,
) -> HilbertSpectroscopyResult:
    """Compute Hilbert envelope ``A(t)`` and instantaneous frequency ``f_inst(t)`` (1080 §2.7)."""
    if not math.isfinite(min_amplitude_rel) or not (0.0 <= min_amplitude_rel < 1.0):
        raise ValueError("min_amplitude_rel must lie in [0.0, 1.0)")
    if not math.isfinite(edge_trim_fraction) or not (0.0 <= edge_trim_fraction < 0.45):
        raise ValueError("edge_trim_fraction must lie in [0.0, 0.45)")
    if not math.isfinite(power_scale) or power_scale <= 0.0:
        raise ValueError("power_scale must be finite and positive")

    t_info = validate_uniform_time_axis(
        timestamps_s, min_samples=16, max_dt_jitter_rel=max_dt_jitter_rel
    )
    t_arr = np.asarray(timestamps_s, dtype=np.float64)
    s_arr = np.asarray(signal, dtype=np.float64)
    if s_arr.shape != (t_arr.size,) or not np.all(np.isfinite(s_arr)):
        raise ValueError("signal must be a finite 1D array matching timestamps_s")

    work = (s_arr - float(np.mean(s_arr))) if detrend_mean else s_arr.copy()
    s_a = _analytic_hilbert_fft(work)
    env = np.abs(s_a).astype(np.float64, copy=False)
    phase = np.unwrap(np.angle(s_a))
    f_inst = np.gradient(phase, t_info.dt_s) / (2.0 * math.pi)

    nt = t_arr.size
    trim = max(2, int(round(edge_trim_fraction * nt)))
    edge_ok = np.zeros(nt, dtype=bool)
    if 2 * trim < nt:
        edge_ok[trim : nt - trim] = True

    peak_env = float(np.max(env))
    amp_ok = env >= (min_amplitude_rel * peak_env) if peak_env > 1e-30 else np.zeros(nt, dtype=bool)
    valid = edge_ok & amp_ok
    f_masked = np.where(valid, f_inst, np.nan)

    backbone: SlavinTiberkevichBackboneFit | None = None
    if fit_slavin_tiberkevich and int(np.sum(valid)) >= 4:
        p_valid = (env[valid] ** 2) / power_scale
        omega_valid = 2.0 * math.pi * f_inst[valid]
        backbone = _fit_linear_backbone(p_valid, omega_valid, power_definition)

    return HilbertSpectroscopyResult(
        timestamps_s=t_arr.copy(),
        analytic_signal=s_a,
        envelope=env,
        unwrapped_phase_rad=phase,
        f_inst_hz=f_inst,
        f_inst_masked_hz=f_masked,
        valid_mask=valid,
        backbone_fit=backbone,
    )


# ── 3. Driven-FRC Foldover & Certified Floquet Stability (0843 / 0844 / 0853) ─


@dataclass(frozen=True)
class FloquetPointOverlay:
    """Single continuation point annotated with certified Floquet stability."""

    point_index: int
    pump_frequency_hz: float
    max_growth_per_s: float
    growth_sign_resolution_per_s: float
    classified_stability: PointStabilityLiteral


@dataclass(frozen=True)
class FloquetStabilityOverlay:
    """Certified Floquet stability overlay loaded from a ``fullmag.floquet_stability.v1`` artifact."""

    source_orbit_stage_id: str
    source_physics_sha256: str
    points: tuple[FloquetPointOverlay, ...]
    crossings: tuple[FloquetStabilityCrossing, ...]


@dataclass(frozen=True)
class DrivenFrcAnalysisResult:
    """Driven-FRC continuation curve with foldover limit points, stability tags, and backbone."""

    frequencies_hz: NDArray[np.float64]
    power_p: NDArray[np.float64]
    sweep_kind: Literal["up", "down", "palc_foldover"]
    limit_point_indices: tuple[int, ...]
    point_stability: tuple[PointStabilityLiteral, ...]
    backbone_fit: SlavinTiberkevichBackboneFit


def load_floquet_stability_overlay(
    artifact_folder: str | Path,
) -> FloquetStabilityOverlay:
    """Load certified Floquet exponents and crossings from ``fullmag.floquet_stability.v1``.

    Strictly respects ``growth_sign_resolution_per_s``: points inside ``[-res, +res]``
    are classified as ``"unresolved_within_band"`` rather than Stable/Unstable.
    """
    folder = Path(artifact_folder)
    crossings = floquet_stability_crossings(folder)
    manifest = json.loads((folder / "manifest.json").read_text(encoding="utf-8"))
    stage_id = str(manifest["source_orbit_stage_id"])
    phys_sha = str(manifest["source_physics_sha256"])

    # Aggregate worst-case max_growth across all Bloch Q sectors per source_point_index
    by_idx: dict[int, tuple[float, float, float, str]] = {}
    with (folder / "spectra.jsonl").open(encoding="utf-8") as handle:
        for line in handle:
            if not line.strip():
                continue
            rec = json.loads(line)
            p_idx = int(rec["source_point_index"])
            omega = float(rec["pump_angular_frequency_rad_s"])
            analysis = rec["analysis"]
            g = float(analysis["max_growth_per_s"])
            res = float(analysis["growth_sign_resolution_per_s"])
            sign_lbl = str(analysis["leading_exponent_sign"])
            if p_idx not in by_idx or g > by_idx[p_idx][1]:
                by_idx[p_idx] = (omega / (2.0 * math.pi), g, res, sign_lbl)

    pts: list[FloquetPointOverlay] = []
    for p_idx in sorted(by_idx.keys()):
        f_hz, g, res, sign_lbl = by_idx[p_idx]
        if sign_lbl == "near_neutral" or abs(g) <= res:
            stab: PointStabilityLiteral = "unresolved_within_band"
        elif g > res:
            stab = "unstable"
        else:
            stab = "stable"
        pts.append(
            FloquetPointOverlay(
                point_index=p_idx,
                pump_frequency_hz=f_hz,
                max_growth_per_s=g,
                growth_sign_resolution_per_s=res,
                classified_stability=stab,
            )
        )

    return FloquetStabilityOverlay(
        source_orbit_stage_id=stage_id,
        source_physics_sha256=phys_sha,
        points=tuple(pts),
        crossings=crossings,
    )


def analyze_driven_frc_backbone(
    *,
    frequencies_hz: Sequence[float] | NDArray[np.floating],
    power_p: Sequence[float] | NDArray[np.floating],
    power_definition: str,
    floquet_overlay: FloquetStabilityOverlay | None = None,
) -> DrivenFrcAnalysisResult:
    """Analyze a Driven-FRC curve (0843): detect foldover limit points LP and fit backbone.

    Never infers an unstable branch solely from a frequency jump/foldover without
    ``floquet_overlay`` (tags all points ``"unverified_no_floquet"`` when absent).
    """
    if not isinstance(power_definition, str) or not power_definition.strip():
        raise ValueError(
            "power_definition must be an explicit non-empty string documenting dimensionless precession power p"
        )
    f_arr = np.asarray(frequencies_hz, dtype=np.float64)
    p_arr = np.asarray(power_p, dtype=np.float64)
    if f_arr.ndim != 1 or f_arr.size < 5 or f_arr.shape != p_arr.shape:
        raise ValueError("frequencies_hz and power_p must be matching 1D arrays with >= 5 points")
    if not np.all(np.isfinite(f_arr)) or not np.all(np.isfinite(p_arr)) or np.any(p_arr < 0.0):
        raise ValueError("frequencies_hz must be finite and power_p finite & non-negative")

    df = np.diff(f_arr)
    limit_pts: list[int] = []
    for k in range(1, f_arr.size - 1):
        if df[k - 1] * df[k] < 0.0:
            limit_pts.append(k)

    if limit_pts:
        sweep_kind: Literal["up", "down", "palc_foldover"] = "palc_foldover"
    elif float(f_arr[-1] - f_arr[0]) >= 0.0:
        sweep_kind = "up"
    else:
        sweep_kind = "down"

    if floquet_overlay is None:
        stabilities: tuple[PointStabilityLiteral, ...] = tuple(
            "unverified_no_floquet" for _ in range(f_arr.size)
        )
    else:
        stab_by_idx = {pt.point_index: pt.classified_stability for pt in floquet_overlay.points}
        stabilities = tuple(
            stab_by_idx.get(i, "unverified_no_floquet") for i in range(f_arr.size)
        )

    # Extract ridge / midpoint backbone locus when curve has a resonance peak with two skirts
    omega_arr = 2.0 * math.pi * f_arr
    idx_peak = int(np.argmax(p_arr))
    if 2 <= idx_peak <= f_arr.size - 3:
        p_left = p_arr[: idx_peak + 1]
        w_left = omega_arr[: idx_peak + 1]
        p_right = p_arr[idx_peak:][::-1]
        w_right = omega_arr[idx_peak:][::-1]
        if np.all(np.diff(p_left) >= -1e-15) and np.all(np.diff(p_right) >= -1e-15):
            p_lo = max(float(np.min(p_left)), float(np.min(p_right)))
            p_hi = float(p_arr[idx_peak])
            if p_hi > p_lo * 1.05:
                p_levels = np.linspace(p_lo, p_hi, 32, dtype=np.float64)
                o_left = np.argsort(p_left)
                o_right = np.argsort(p_right)
                w_mid = 0.5 * (
                    np.interp(p_levels, p_left[o_left], w_left[o_left])
                    + np.interp(p_levels, p_right[o_right], w_right[o_right])
                )
                backbone = _fit_linear_backbone(p_levels, w_mid, power_definition.strip())
                return DrivenFrcAnalysisResult(
                    frequencies_hz=f_arr.copy(),
                    power_p=p_arr.copy(),
                    sweep_kind=sweep_kind,
                    limit_point_indices=tuple(limit_pts),
                    point_stability=stabilities,
                    backbone_fit=backbone,
                )

    backbone = _fit_linear_backbone(p_arr, omega_arr, power_definition.strip())
    return DrivenFrcAnalysisResult(
        frequencies_hz=f_arr.copy(),
        power_p=p_arr.copy(),
        sweep_kind=sweep_kind,
        limit_point_indices=tuple(limit_pts),
        point_stability=stabilities,
        backbone_fit=backbone,
    )


# ── 4. Multi-Segment Welch 3MS Bicoherence (1080 §2.8 & Spec 35 §4.1) ────────


@dataclass(frozen=True)
class BicoherenceConfig:
    """Configuration for Welch multi-segment three-magnon bicoherence (1080 §5.2)."""

    segment_samples: int = 256
    overlap_fraction: float = 0.50
    window: Literal["hann", "hamming", "blackman", "rectangular"] = "hann"
    min_segments: int = 6
    rng_seed: int = 1080
    surrogate_trials: int = 16
    max_dt_jitter_rel: float = DEFAULT_MAX_DT_JITTER_REL

    def __post_init__(self) -> None:
        if (
            isinstance(self.segment_samples, bool)
            or not isinstance(self.segment_samples, int)
            or self.segment_samples < 32
        ):
            raise ValueError(
                f"segment_samples must be an integer >= 32, got {self.segment_samples!r}"
            )
        if not math.isfinite(self.overlap_fraction) or not (
            0.0 <= self.overlap_fraction <= 0.75
        ):
            raise ValueError("overlap_fraction must lie in [0.0, 0.75]")
        if self.window not in _VALID_WINDOWS:
            raise ValueError(f"window must be one of {_VALID_WINDOWS}")
        if isinstance(self.min_segments, bool) or self.min_segments < 4:
            raise ValueError(
                "min_segments must be >= 4 (single-segment bicoherence is identically 1)"
            )
        if isinstance(self.surrogate_trials, bool) or self.surrogate_trials < 0:
            raise ValueError("surrogate_trials must be >= 0")


@dataclass(frozen=True)
class DetectedThreeMagnonChannel:
    """Candidate three-magnon splitting or driven-harmonic triad ``f_1 + f_2 = f_p``."""

    f_pump_hz: float
    f_1_hz: float
    f_2_hz: float
    b2_peak: float
    m_pump: int | None
    m_1: int | None
    m_2: int | None
    selection_rule_residual_hz: float
    angular_momentum_conserved: bool | None
    channel_kind: ThreeMagnonChannelKindLiteral
    confirmed_3ms: bool


@dataclass(frozen=True)
class ThreeMagnonBicoherenceResult:
    """Schema-versioned 3MS bicoherence matrix matching ``ThreeMagnonBicoherenceResourceV2``."""

    schema_version: Literal["bicoherence_3ms.v1"]
    f_axis_hz: NDArray[np.float64]
    bicoherence_sq: NDArray[np.float64]  # flattened row-major (n_f * n_f) in [0, 1]
    segment_count: int
    effective_segment_count: float
    significance_threshold_95: float
    multiple_comparison_threshold_95: float
    surrogate_null_95: float | None
    detected_channels: tuple[DetectedThreeMagnonChannel, ...]
    provenance: dict[str, Any] = field(default_factory=dict)


def _window_vector(name: str, length: int) -> NDArray[np.float64]:
    if name == "hann":
        return np.hanning(length).astype(np.float64, copy=False)
    if name == "hamming":
        return np.hamming(length).astype(np.float64, copy=False)
    if name == "blackman":
        return np.blackman(length).astype(np.float64, copy=False)
    return np.ones(length, dtype=np.float64)


def _eval_welch_b2_matrix(
    spec_segs: NDArray[np.complex128],
) -> NDArray[np.float64]:
    """Vectorized computation of normalized bicoherence ``b^2(k_1, k_2)`` from (N_seg, N_f) FFT rows."""
    n_seg, n_f = spec_segs.shape
    b2 = np.zeros((n_f, n_f), dtype=np.float64)
    abs_sq = np.abs(spec_segs) ** 2  # (n_seg, n_f)
    mean_abs_sq = np.mean(abs_sq, axis=0)  # (n_f,)

    for k1 in range(1, n_f):
        max_k2 = n_f - 1 - k1
        if max_k2 < k1:
            break
        k2_idx = np.arange(k1, max_k2 + 1, dtype=np.int64)
        kp_idx = k1 + k2_idx

        s1 = spec_segs[:, k1][:, None]           # (n_seg, 1)
        s2 = spec_segs[:, k2_idx]                # (n_seg, M)
        sp_conj = np.conj(spec_segs[:, kp_idx])  # (n_seg, M)

        prod12 = s1 * s2
        bispec = np.mean(prod12 * sp_conj, axis=0)
        d1 = np.mean(np.abs(prod12) ** 2, axis=0)
        d2 = mean_abs_sq[kp_idx]
        denom = d1 * d2
        valid = denom > 1e-30
        vals = np.zeros(k2_idx.size, dtype=np.float64)
        vals[valid] = np.clip((np.abs(bispec[valid]) ** 2) / denom[valid], 0.0, 1.0)

        b2[k1, k2_idx] = vals
        b2[k2_idx, k1] = vals

    return b2


def compute_three_magnon_bicoherence(
    timestamps_s: Sequence[float] | NDArray[np.floating],
    signal: Sequence[float] | NDArray[np.floating],
    *,
    config: BicoherenceConfig | None = None,
    drive_signal: Sequence[float] | NDArray[np.floating] | None = None,
    drive_frequencies_hz: Sequence[float] | None = None,
    mode_m_by_frequency_hz: Mapping[float, int] | None = None,
) -> ThreeMagnonBicoherenceResult:
    """Compute Welch multi-segment 3MS bicoherence ``b^2(f_1, f_2)`` with common-drive & FWER guards."""
    cfg = config if config is not None else BicoherenceConfig()
    seg_len = cfg.segment_samples
    step = max(1, int(round(seg_len * (1.0 - cfg.overlap_fraction))))

    t_info = validate_uniform_time_axis(
        timestamps_s,
        min_samples=seg_len + (cfg.min_segments - 1) * step,
        max_dt_jitter_rel=cfg.max_dt_jitter_rel,
    )
    s_arr = np.asarray(signal, dtype=np.float64)
    if s_arr.shape != (t_info.sample_count,) or not np.all(np.isfinite(s_arr)):
        raise ValueError("signal must be a finite 1D array matching timestamps_s")

    starts = list(range(0, t_info.sample_count - seg_len + 1, step))
    n_seg = len(starts)
    if n_seg < cfg.min_segments:
        raise ValueError(
            f"Signal yields only {n_seg} Welch segments (< min_segments={cfg.min_segments}); "
            "record a longer trajectory or decrease segment_samples."
        )

    win = _window_vector(cfg.window, seg_len)
    f_axis = np.fft.rfftfreq(seg_len, d=t_info.dt_s).astype(np.float64, copy=False)
    n_f = f_axis.size
    df_bin = float(f_axis[1] - f_axis[0])

    spec_segs = np.empty((n_seg, n_f), dtype=np.complex128)
    for r, st in enumerate(starts):
        chunk = s_arr[st : st + seg_len]
        chunk = (chunk - float(np.mean(chunk))) * win
        spec_segs[r] = np.fft.rfft(chunk)

    b2_mat = _eval_welch_b2_matrix(spec_segs)

    # Effective independent segments (Welch overlap correlation discount: 1 / (1 + 2 * c_ov^2))
    if step < seg_len:
        ov_len = seg_len - step
        w_ov = float(np.sum(win[:ov_len] * win[step:]) / max(float(np.sum(win * win)), 1e-30))
        k_eff = float(n_seg) / (1.0 + 2.0 * (w_ov ** 2) * (1.0 - 1.0 / n_seg))
    else:
        k_eff = float(n_seg)
    k_eff = max(2.0, k_eff)

    # Single-pair 95% null threshold and Family-Wise Error Rate (Šidák/Bonferroni) threshold across M_pairs
    n_pairs = sum(max(0, (n_f - 1 - k1) - k1 + 1) for k1 in range(1, n_f))
    n_pairs = max(1, n_pairs)
    sig_95 = float(1.0 - (0.05 ** (1.0 / (k_eff - 1.0))))
    fwer_alpha = 0.05 / float(n_pairs)
    fwer_95 = float(1.0 - (fwer_alpha ** (1.0 / (k_eff - 1.0))))

    # Deterministic phase-randomization null control (1080 / Task 18)
    surrogate_95: float | None = None
    if cfg.surrogate_trials > 0:
        rng = np.random.default_rng(cfg.rng_seed)
        max_nulls: list[float] = []
        amps = np.abs(spec_segs)
        for _ in range(cfg.surrogate_trials):
            rand_phases = np.exp(1j * rng.uniform(-math.pi, math.pi, size=spec_segs.shape))
            null_b2 = _eval_welch_b2_matrix(amps * rand_phases)
            max_nulls.append(float(np.max(null_b2)))
        surrogate_95 = float(np.percentile(max_nulls, 95.0))

    detection_gate = max(fwer_95, surrogate_95 or 0.0, 0.50)

    # Optional linear cross-coherence C_{s, drive}(f) to guard against directly driven frequencies!
    driven_bins = np.zeros(n_f, dtype=bool)
    if drive_signal is not None:
        d_arr = np.asarray(drive_signal, dtype=np.float64)
        if d_arr.shape != (t_info.sample_count,) or not np.all(np.isfinite(d_arr)):
            raise ValueError("drive_signal must be finite and match signal length")
        d_segs = np.empty((n_seg, n_f), dtype=np.complex128)
        for r, st in enumerate(starts):
            d_chunk = d_arr[st : st + seg_len]
            d_segs[r] = np.fft.rfft((d_chunk - float(np.mean(d_chunk))) * win)
        psd_d = np.mean(np.abs(d_segs) ** 2, axis=0)
        psd_s = np.mean(np.abs(spec_segs) ** 2, axis=0)
        csd_sd = np.mean(spec_segs * np.conj(d_segs), axis=0)
        max_psd_d = float(np.max(psd_d[1:])) if n_f > 1 else 0.0
        if max_psd_d > 1e-30:
            has_drive_power = psd_d >= 1e-3 * max_psd_d
            coh = np.zeros(n_f, dtype=np.float64)
            good_c = (psd_d * psd_s) > 1e-30
            coh[good_c] = (np.abs(csd_sd[good_c]) ** 2) / (psd_d[good_c] * psd_s[good_c])
            # Notice: for steady continuous-wave drive, segment-to-segment drive power is present!
            driven_bins |= has_drive_power & (coh > 0.40)

    drive_freqs = (
        [float(f) for f in drive_frequencies_hz if float(f) > 0.0]
        if drive_frequencies_hz is not None
        else []
    )

    def _lookup_m(freq_hz: float) -> int | None:
        if not mode_m_by_frequency_hz:
            return None
        best_f, best_m = min(
            mode_m_by_frequency_hz.items(),
            key=lambda kv: abs(float(kv[0]) - freq_hz),
        )
        if abs(float(best_f) - freq_hz) <= 1.25 * df_bin:
            return int(best_m)
        return None

    def _is_direct_drive_or_harmonic(f_hz: float) -> bool:
        for fd in drive_freqs:
            # Direct match to a drive tone, or integer harmonic p * fd (p = 1, 2, 3, 4)
            for mult in (1, 2, 3, 4):
                if abs(f_hz - mult * fd) <= 0.75 * df_bin:
                    return True
        return False

    psd_mean = np.mean(np.abs(spec_segs) ** 2, axis=0)
    psd_floor = 1e-4 * float(np.max(psd_mean[1:])) if n_f > 1 else 0.0

    # Extract local maxima in upper triangle (1 <= k1 <= k2, k1 + k2 < n_f) exceeding detection_gate
    candidates: list[DetectedThreeMagnonChannel] = []
    for k1 in range(1, n_f):
        for k2 in range(k1, n_f - k1):
            val = float(b2_mat[k1, k2])
            if val < detection_gate:
                continue
            kp = k1 + k2
            if psd_mean[k1] < psd_floor or psd_mean[k2] < psd_floor or psd_mean[kp] < psd_floor:
                continue
            # Local maximum in 3x3 neighborhood
            nb_r0, nb_r1 = max(1, k1 - 1), min(n_f, k1 + 2)
            nb_c0, nb_c1 = max(1, k2 - 1), min(n_f, k2 + 2)
            if val < float(np.max(b2_mat[nb_r0:nb_r1, nb_c0:nb_c1])) - 1e-12:
                continue

            f1_hz = float(f_axis[k1])
            f2_hz = float(f_axis[k2])
            fp_hz = float(f_axis[kp])

            any_daughter_driven = (
                bool(driven_bins[k1])
                or bool(driven_bins[k2])
                or _is_direct_drive_or_harmonic(f1_hz)
                or _is_direct_drive_or_harmonic(f2_hz)
            )

            m_p = _lookup_m(fp_hz)
            m_1 = _lookup_m(f1_hz)
            m_2 = _lookup_m(f2_hz)
            if m_p is not None and m_1 is not None and m_2 is not None:
                ang_ok: bool | None = (m_p == (m_1 + m_2))
            else:
                ang_ok = None

            if any_daughter_driven:
                ch_kind: ThreeMagnonChannelKindLiteral = "driven_harmonic_artifact"
                confirmed = False
            else:
                confirmed = (ang_ok is True)
                ch_kind = "spontaneous_3ms_candidate" if confirmed else "phase_coupled_candidate"

            candidates.append(
                DetectedThreeMagnonChannel(
                    f_pump_hz=fp_hz,
                    f_1_hz=f1_hz,
                    f_2_hz=f2_hz,
                    b2_peak=val,
                    m_pump=m_p,
                    m_1=m_1,
                    m_2=m_2,
                    selection_rule_residual_hz=abs(fp_hz - (f1_hz + f2_hz)),
                    angular_momentum_conserved=ang_ok,
                    channel_kind=ch_kind,
                    confirmed_3ms=confirmed,
                )
            )

    candidates.sort(key=lambda c: -c.b2_peak)

    return ThreeMagnonBicoherenceResult(
        schema_version="bicoherence_3ms.v1",
        f_axis_hz=f_axis.copy(),
        bicoherence_sq=b2_mat.ravel().copy(),
        segment_count=n_seg,
        effective_segment_count=k_eff,
        significance_threshold_95=sig_95,
        multiple_comparison_threshold_95=fwer_95,
        surrogate_null_95=surrogate_95,
        detected_channels=tuple(candidates),
        provenance={
            "segment_samples": cfg.segment_samples,
            "overlap_fraction": cfg.overlap_fraction,
            "window": cfg.window,
            "rng_seed": cfg.rng_seed,
            "surrogate_trials": cfg.surrogate_trials,
            "dt_s": t_info.dt_s,
            "drive_signal_supplied": drive_signal is not None,
            "drive_frequencies_hz": drive_freqs,
            "mode_indices_supplied": bool(mode_m_by_frequency_hz),
            "multiple_comparison_threshold_95": fwer_95,
            "surrogate_null_95": surrogate_95,
        },
    )


# ── 5. Moving-Aperture Core Energy E_core(t) & V-AV Polarity-Switch Events ───


@dataclass(frozen=True)
class PolaritySwitchEnergyEvent:
    """Correlated core-local energy peak/drop around a dynamic polarity reversal (1040 / 1080)."""

    switch_index: int
    switch_time_s: float
    polarity_before: int
    polarity_after: int
    peak_core_energy_j: float
    post_switch_core_energy_j: float
    energy_drop_j: float
    vav_triplet_observed: bool


@dataclass(frozen=True)
class CoreEnergyPolarityCorrelationResult:
    """Synchronized core-local energy, topological charge, and V-AV reversal diagnostics."""

    aperture_radius_m: float
    dt_s: float
    temporal_resolution_adequate_for_vav: bool
    switch_events: tuple[PolaritySwitchEnergyEvent, ...]
    warnings: tuple[str, ...]


def correlate_core_energy_and_polarity_events(
    timestamps_s: Sequence[float] | NDArray[np.floating],
    core_local_energy_j: Sequence[float] | NDArray[np.floating],
    *,
    polarity: Sequence[int] | NDArray[np.integer],
    q_trace: Sequence[float] | NDArray[np.floating] | None = None,
    core_counts: Sequence[int] | NDArray[np.integer] | None = None,
    aperture_radius_m: float = 16.0e-9,
    energy_scope: Literal["core_aperture"] = "core_aperture",
) -> CoreEnergyPolarityCorrelationResult:
    """Correlate moving-aperture ``E_core(t)`` (1040) with ``P(t)``, ``Q(t)``, and ``V-AV`` reversals.

    Explicitly rejects ``whole_sample`` energy (e.g. global FeGe sample energy) in place
    of localized moving-aperture core energy ``E_core(t)``.
    """
    if energy_scope != "core_aperture":
        raise ValueError(
            f"correlate_core_energy_and_polarity_events requires energy_scope='core_aperture' "
            f"(moving-aperture local core energy, 1040), got {energy_scope!r}; "
            "whole-sample energy must not substitute for E_core(t)."
        )
    if not math.isfinite(aperture_radius_m) or aperture_radius_m <= 0.0:
        raise ValueError("aperture_radius_m must be finite and positive")

    t_arr = np.asarray(timestamps_s, dtype=np.float64)
    e_arr = np.asarray(core_local_energy_j, dtype=np.float64)
    p_arr = np.asarray(polarity, dtype=np.int64)
    if t_arr.ndim != 1 or t_arr.size < 4 or np.any(np.diff(t_arr) <= 0.0):
        raise ValueError("timestamps_s must be strictly increasing with >= 4 samples")
    if e_arr.shape != t_arr.shape or p_arr.shape != t_arr.shape:
        raise ValueError("core_local_energy_j and polarity must match timestamps_s shape")
    if q_trace is not None and np.asarray(q_trace).shape != t_arr.shape:
        raise ValueError("q_trace must match timestamps_s shape")
    cc_arr = (
        np.asarray(core_counts, dtype=np.int64)
        if core_counts is not None
        else None
    )
    if cc_arr is not None and cc_arr.shape != t_arr.shape:
        raise ValueError("core_counts must match timestamps_s shape")

    dt_med = float(np.median(np.diff(t_arr)))
    vav_adequate = dt_med <= 5.0e-12
    warnings_list: list[str] = []
    if not vav_adequate:
        warnings_list.append(
            f"Frame cadence dt={dt_med*1e12:.2f} ps exceeds 5 ps V-AV pair resolution guideline (1080 §11)."
        )

    events_out: list[PolaritySwitchEnergyEvent] = []
    last_nonzero_idx: int | None = None
    for idx in range(t_arr.size):
        p_cur = int(p_arr[idx])
        if p_cur == 0:
            continue
        if last_nonzero_idx is not None:
            p_prev = int(p_arr[last_nonzero_idx])
            if p_cur != p_prev:
                w_lo = max(0, last_nonzero_idx - 5)
                w_hi = min(t_arr.size, idx + 6)
                e_win = e_arr[w_lo:w_hi]
                finite_e = e_win[np.isfinite(e_win)]
                peak_e = float(np.max(finite_e)) if finite_e.size else float("nan")
                post_win = e_arr[idx : min(t_arr.size, idx + 6)]
                finite_post = post_win[np.isfinite(post_win)]
                post_e = float(np.min(finite_post)) if finite_post.size else float("nan")
                vav_seen = bool(
                    cc_arr is not None and np.any(cc_arr[w_lo:w_hi] >= 3)
                )
                events_out.append(
                    PolaritySwitchEnergyEvent(
                        switch_index=idx,
                        switch_time_s=float(t_arr[idx]),
                        polarity_before=p_prev,
                        polarity_after=p_cur,
                        peak_core_energy_j=peak_e,
                        post_switch_core_energy_j=post_e,
                        energy_drop_j=(peak_e - post_e)
                        if (math.isfinite(peak_e) and math.isfinite(post_e))
                        else float("nan"),
                        vav_triplet_observed=vav_seen,
                    )
                )
        last_nonzero_idx = idx

    return CoreEnergyPolarityCorrelationResult(
        aperture_radius_m=float(aperture_radius_m),
        dt_s=dt_med,
        temporal_resolution_adequate_for_vav=vav_adequate,
        switch_events=tuple(events_out),
        warnings=tuple(warnings_list),
    )


__all__ = [
    "BicoherenceConfig",
    "CoreEnergyPolarityCorrelationResult",
    "DetectedThreeMagnonChannel",
    "DrivenFrcAnalysisResult",
    "FloquetPointOverlay",
    "FloquetStabilityOverlay",
    "HilbertSpectroscopyResult",
    "PolaritySwitchEnergyEvent",
    "ResampledUniformSeries",
    "SlavinTiberkevichBackboneFit",
    "ThreeMagnonBicoherenceResult",
    "UniformTimeAxisInfo",
    "analyze_driven_frc_backbone",
    "compute_hilbert_instantaneous_frequency",
    "compute_three_magnon_bicoherence",
    "correlate_core_energy_and_polarity_events",
    "load_floquet_stability_overlay",
    "resample_to_uniform_grid",
    "validate_uniform_time_axis",
]
