"""Reconstruct spatial phasors from an authorized, tracked FDM field history."""
from __future__ import annotations

from dataclasses import dataclass
import math
from typing import Any, Mapping

import numpy as np

from fullmag.analysis.topological_modes import TopologicalModeInput
from .models import TextureResultV1
from .sources import TextureFrameStream, validate_physical_time_axis

MAX_FREQUENCIES = 8
MAX_FRAMES = 20_000
MAX_WORK_BYTES = 512 * 1024**2


@dataclass
class RecordedFdmModes:
    equilibrium: np.ndarray
    x_coords_m: np.ndarray
    y_coords_m: np.ndarray
    active_mask: np.ndarray
    modes: list[TopologicalModeInput]
    provenance: dict[str, Any]
    equilibrium_frame_id: str


def reconstruct_recorded_fdm_modes(
    options: Mapping[str, Any], result: TextureResultV1, stream: TextureFrameStream,
    *, phasor_convention: str,
) -> RecordedFdmModes:
    """Joint least-squares fit with offset, using only the tracked source and geometry.

    The selected frame is a reference snapshot, not evidence of a stationary
    equilibrium. The returned fields are forced/observed phase reconstructions.
    """
    if not isinstance(options, Mapping) or set(options) != {"frequencies_hz", "equilibrium_frame_index"}:
        raise ValueError("recorded_modes requires frequencies_hz and equilibrium_frame_index only")
    if phasor_convention not in ("exp_plus_i_omega_t", "exp_minus_i_omega_t"):
        raise ValueError("Unsupported phasor convention")
    raw = options["frequencies_hz"]
    if not isinstance(raw, (list, tuple)) or not 1 <= len(raw) <= MAX_FREQUENCIES:
        raise ValueError("recorded_modes requires 1 to 8 frequencies")
    if any(isinstance(v, bool) or not isinstance(v, (int, float)) for v in raw):
        raise ValueError("recorded frequencies must be finite positive numbers")
    frequencies = np.asarray(raw, dtype=float)
    if not np.all(np.isfinite(frequencies)) or np.any(frequencies <= 0) or len(set(raw)) != len(raw):
        raise ValueError("recorded frequencies must be unique, finite and positive")
    eq_index = options["equilibrium_frame_index"]
    if type(eq_index) is not int or eq_index < 0:
        raise ValueError("equilibrium_frame_index must be a nonnegative source index")
    if result.source.source_kind not in ("zarr", "zarr_zip", "hdf5"):
        raise ValueError("ERR_CODE:recorded_modes_unavailable: a full native field history is required")
    if (stream.source.source_id != result.source.source_id
            or stream.source.content_hash != result.source.content_hash
            or stream.support.space_fingerprint() != result.support.space_fingerprint()):
        raise ValueError("ERR_CODE:source_mismatch: field history differs from tracked result")
    if not result.complete or result.gaps:
        raise ValueError("ERR_CODE:recorded_modes_unavailable: the tracked history is incomplete")
    support = stream.support
    evidence = stream.source.manifest_meta.get("fdm_support")
    if (not isinstance(evidence, Mapping) or evidence.get("object_id") != support.object_id
            or any(evidence.get(k) != "source" for k in ("ownership", "mask", "periodicity"))):
        raise ValueError("ERR_CODE:unverified_support: source ownership, mask and periodicity are required")
    if (support.discretization != "fdm" or support.plane != "xy" or support.orientation_sign != 1
            or support.grid_shape_uv is None or support.cell_size_uv_m is None):
        raise ValueError("Recorded FDM modes require an oriented xy FDM plane")
    nu, nv = support.grid_shape_uv
    du, dv = support.cell_size_uv_m
    if min(nu, nv) < 3 or not all(math.isfinite(v) and v > 0 for v in (du, dv)):
        raise ValueError("Invalid FDM geometry")
    mask = (np.ones((nv, nu), dtype=bool) if support.active_mask is None
            else np.asarray(support.active_mask, dtype=bool))
    if mask.shape != (nv, nu) or np.count_nonzero(mask) < 9:
        raise ValueError("Invalid or insufficient active FDM mask")
    summaries = result.frame_summaries
    n = len(summaries)
    p = 2 * len(frequencies) + 1
    if n < max(8, 2 * p) or n > MAX_FRAMES or eq_index >= n:
        raise ValueError("ERR_CODE:insufficient_sampling: invalid frame count or reference frame")
    if stream.frame_count is not None and stream.frame_count != n:
        raise ValueError("Recorded field history and tracked frame counts differ")
    if any(s.sequence != i or s.object_id != support.object_id or s.quality != "ok"
           for i, s in enumerate(summaries)):
        raise ValueError("Recorded field history contains gaps or unqualified frames")
    times = validate_physical_time_axis(
        [s.time_s for s in summaries], time_kinds=[s.time_kind for s in summaries],
        purpose="recorded FDM modes", require_uniform=True)
    dt = float(np.median(np.diff(times)))
    duration = float(times[-1] - times[0])
    if np.max(frequencies) * dt > 0.2 or np.min(frequencies) * duration < 4.0:
        raise ValueError("ERR_CODE:insufficient_sampling: need five samples per period and four periods")
    resolution = 1.0 / duration
    if len(frequencies) > 1 and np.min(np.diff(np.sort(frequencies))) < 2 * resolution:
        raise ValueError("ERR_CODE:insufficient_resolution: frequencies are too close for the time window")
    active = int(np.count_nonzero(mask))
    # Bound simultaneous coefficient, field, phasor and temporary arrays before allocation.
    estimate = 8 * 3 * ((4 * p + 4) * active + (4 * len(frequencies) + 8) * nu * nv)
    if estimate > MAX_WORK_BYTES:
        raise ValueError("ERR_CODE:recorded_modes_memory: estimated working memory exceeds 512 MiB")
    tau = times - times[0]
    phase = 2 * np.pi * tau[:, None] * frequencies[None, :]
    design = np.column_stack((np.ones(n), np.cos(phase), np.sin(phase)))
    singular = np.linalg.svd(design, compute_uv=False)
    condition = float(singular[0] / singular[-1])
    if not math.isfinite(condition) or condition > 100:
        raise ValueError("ERR_CODE:insufficient_resolution: ill-conditioned harmonic fit")
    xty = np.zeros((p, active, 3), dtype=np.float64)
    sum_sq = 0.0
    reference = None
    first = None
    count = 0
    for i, frame in enumerate(stream):
        if i >= n or frame.sequence != i or frame.frame_id != summaries[i].frame_id:
            raise ValueError("ERR_CODE:source_mismatch: frame identity differs from tracked result")
        if (frame.quality != "ok" or frame.time_kind != "physical_s"
                or frame.source_time_s != times[i] or frame.space_fingerprint != support.space_fingerprint()
                or frame.source_id != stream.source.source_id or frame.magnetization is None):
            raise ValueError("Unqualified or inconsistent recorded FDM frame")
        m = np.asarray(frame.magnetization, dtype=np.float64)
        if m.shape != (nv, nu, 3):
            raise ValueError("Recorded FDM field shape differs from support")
        values = m[mask]
        if not np.all(np.isfinite(values)) or np.any(np.abs(np.linalg.norm(values, axis=-1) - 1) > 0.05):
            raise ValueError("Recorded active magnetization must be finite and normalized")
        if first is None:
            first = values.copy()
        if i == eq_index:
            reference = np.zeros_like(m)
            reference[mask] = values
        # Removing the first frame reduces cancellation for weak oscillations.
        delta = values - first
        xty += design[i, :, None, None] * delta[None, :, :]
        sum_sq += float(np.sum(delta * delta))
        count += 1
    if count != n or reference is None:
        raise ValueError("Recorded field history ended before the tracked result")
    coeff = np.linalg.solve(design.T @ design, xty.reshape(p, -1)).reshape(xty.shape)
    residual = max(0.0, sum_sq - float(np.sum(coeff * xty)))
    mean = xty[0] / n
    dynamic = max(0.0, sum_sq - n * float(np.sum(mean * mean)))
    if dynamic <= 1e-14 * active * n or residual > 0.5 * dynamic:
        raise ValueError("ERR_CODE:insufficient_signal: harmonic fit explains less than half the dynamic signal")
    gram_inv = np.linalg.inv(design.T @ design)
    noise_variance = residual / ((n - p) * active * 3)
    modes = []
    mode_quality = []
    nf = len(frequencies)
    for j, frequency in enumerate(frequencies):
        # Re[(a - i b) exp(+i omega tau)] = a cos(omega tau) + b sin(omega tau).
        a, b = coeff[1 + j], coeff[1 + nf + j]
        power = float(np.sum(a * a + b * b))
        noise_floor = float(noise_variance * active * 3 *
                            (gram_inv[1 + j, 1 + j] + gram_inv[1 + nf + j, 1 + nf + j]))
        if power <= max(1e-14 * active, 9.0 * noise_floor):
            raise ValueError(f"ERR_CODE:insufficient_signal: frequency {frequency:g} Hz is unresolved above residual")
        field = np.zeros((nv, nu, 3), dtype=np.complex128)
        field[mask] = a - 1j * b if phasor_convention == "exp_plus_i_omega_t" else a + 1j * b
        modes.append(TopologicalModeInput(mode_id=f"recorded_{j}", frequency_hz=float(frequency),
                                          mode_field=field, source_kind="phase_reconstruction"))
        mode_quality.append({"mode_id": f"recorded_{j}", "frequency_hz": float(frequency),
                             "phasor_rms": math.sqrt(power / active),
                             "residual_noise_power_estimate": noise_floor})
    x0 = float(np.dot(support.origin_m, support.u_axis))
    y0 = float(np.dot(support.origin_m, support.v_axis))
    x = x0 + (np.arange(nu) + 0.5) * du
    y = y0 + (np.arange(nv) + 0.5) * dv
    provenance = {
        "source_kind": "phase_reconstruction", "source_id": stream.source.source_id,
        "source_content_hash": stream.source.content_hash, "support_id": support.support_id,
        "periodic_axes": list(support.periodic_axes),
        "equilibrium_frame_index": eq_index, "equilibrium_frame_id": summaries[eq_index].frame_id,
        "time_origin_s": float(times[0]), "duration_s": duration, "sample_count": n,
        "frequency_resolution_hz": resolution, "design_condition": condition,
        "explained_dynamic_fraction": max(0.0, 1.0 - residual / dynamic),
        "phasor_convention": phasor_convention, "reference_is_verified_equilibrium": False,
        "normalization": "dimensionless_unit_m_peak_phasor", "modes": mode_quality,
        "limitations": "Joint harmonic regression; residual noise estimate assumes independent samples. "
                       "A reference snapshot and driven response do not establish an eigenmode.",
    }
    return RecordedFdmModes(reference, x, y, mask, modes, provenance, summaries[eq_index].frame_id)
