"""Measure local magnetization changes from authorized texture frame streams."""
from __future__ import annotations

from collections.abc import Mapping
from typing import Any
import math

import numpy as np

from .periodic import PeriodicDomain2D


def _quadrature(support: Any) -> tuple[np.ndarray, np.ndarray]:
    """Cell-center quadrature for FDM and lumped P1 area weights for FEM."""
    if support.discretization == "fdm":
        if not support.grid_shape_uv or not support.cell_size_uv_m:
            raise ValueError("FDM field measurement requires grid geometry")
        nu, nv = support.grid_shape_uv
        du, dv = support.cell_size_uv_m
        u0, v0 = PeriodicDomain2D.from_support(support).origin_uv_m
        u, v = np.meshgrid(u0 + (np.arange(nu) + .5)*du, v0 + (np.arange(nv) + .5)*dv)
        xy = np.column_stack((u.ravel(), v.ravel()))
        weights = np.full(nu * nv, du * dv)
        if support.active_mask is not None:
            mask = np.asarray(support.active_mask, dtype=bool)
            if mask.shape != (nv, nu):
                raise ValueError("FDM active mask does not match the grid")
            weights[~mask.ravel()] = 0
    elif support.discretization == "fem_p1":
        if support.vertices_uv_m is None or support.triangles is None:
            raise ValueError("FEM field measurement requires cut triangles")
        xy = np.asarray(support.vertices_uv_m, dtype=float)
        tri = np.asarray(support.triangles, dtype=np.int64)
        if xy.ndim != 2 or xy.shape[1] != 2 or tri.ndim != 2 or tri.shape[1] != 3:
            raise ValueError("Invalid FEM cut geometry")
        e1, e2 = xy[tri[:, 1]] - xy[tri[:, 0]], xy[tri[:, 2]] - xy[tri[:, 0]]
        areas = .5 * np.abs(e1[:, 0]*e2[:, 1] - e1[:, 1]*e2[:, 0])
        weights = np.zeros(len(xy))
        np.add.at(weights, tri.ravel(), np.repeat(areas / 3, 3))
    else:
        raise ValueError("Unsupported field measurement discretization")
    bounds = support.roi_bounds_uv_m
    if bounds is not None:
        u0, u1, v0, v1 = bounds
        weights *= (xy[:, 0] >= u0) & (xy[:, 0] <= u1) & (xy[:, 1] >= v0) & (xy[:, 1] <= v1)
    if not np.all(np.isfinite(xy)) or not np.all(np.isfinite(weights)) or np.any(weights < 0):
        raise ValueError("Invalid field quadrature")
    return xy, weights


def _distance_squared(xy: np.ndarray, center: np.ndarray, support: Any) -> np.ndarray:
    delta = xy - center
    domain = PeriodicDomain2D.from_support(support)
    if not domain.is_periodic:
        return np.sum(delta**2, axis=1)
    periods = []
    for axis, periodic in enumerate(support.periodic_axes):
        if periodic:
            vec = support.period_vectors_uv_m[axis]
            if vec is None and support.grid_shape_uv and support.cell_size_uv_m:
                vec = ((support.grid_shape_uv[0]*support.cell_size_uv_m[0], 0.) if axis == 0 else
                       (0., support.grid_shape_uv[1]*support.cell_size_uv_m[1]))
            if vec is None:
                raise ValueError("Periodic field support lacks a period vector")
            periods.append(np.asarray(vec, dtype=float))
    if len(periods) == 1 or abs(float(periods[0] @ periods[1])) <= (
            1e-12 * float(np.linalg.norm(periods[0]) * np.linalg.norm(periods[1]))):
        for p in periods:
            delta -= np.rint((delta @ p) / float(p @ p))[:, None] * p
        return np.sum(delta**2, axis=1)
    # The domain implementation handles skew cells and their exact minimum images.
    if len(xy) > 200_000:
        raise ValueError("ERR_CODE:delta_m_work_limit: skew periodic support is too large")
    return np.array([domain.minimum_image_displacement(center, point).distance_m**2 for point in xy])


def measure_delta_m(stream: Any, result: Any, options: Mapping[str, Any], *,
                    reference_stream: Any = None) -> tuple[np.ndarray, dict[str, Any]]:
    """Return area-averaged m(t)-m_baseline at fixed ROI or moving core disks.

    The baseline is sampled at the same spatial points as each current frame.
    ROI edges use cell-center or lumped P1 quadrature, with coverage checks.
    """
    if not isinstance(options, Mapping) or set(options) - {"baseline", "region"}:
        raise ValueError("delta_m_measurement requires baseline and region")
    baseline = options.get("baseline")
    if baseline not in ("first_frame", "reference"):
        raise ValueError("delta_m_measurement baseline must be first_frame or reference")
    region = options.get("region")
    if not isinstance(region, Mapping):
        raise ValueError("delta_m_measurement requires an explicit region")
    kind = region.get("kind")
    if kind == "roi":
        if set(region) != {"kind", "bounds_uv_m"}:
            raise ValueError("ROI requires bounds_uv_m")
        bounds = np.asarray(region["bounds_uv_m"], dtype=float)
        if bounds.shape != (4,) or not np.all(np.isfinite(bounds)) or bounds[1] <= bounds[0] or bounds[3] <= bounds[2]:
            raise ValueError("ROI bounds must be finite [u0,u1,v0,v1]")
        track_ids = []
    elif kind == "cores":
        if set(region) != {"kind", "track_ids", "radius_m"}:
            raise ValueError("Core measurement requires track_ids and radius_m")
        track_ids = region["track_ids"]
        if (not isinstance(track_ids, (list, tuple)) or not 1 <= len(track_ids) <= 64
                or any(not isinstance(t, str) or not t for t in track_ids) or len(set(track_ids)) != len(track_ids)):
            raise ValueError("Select 1 to 64 unique track IDs")
        radius = float(region["radius_m"])
        if not math.isfinite(radius) or radius <= 0:
            raise ValueError("Core radius must be positive and finite")
    else:
        raise ValueError("delta_m_measurement region must be roi or cores")
    support = result.support
    fingerprint = support.space_fingerprint()
    if stream.support.space_fingerprint() != fingerprint or stream.source.source_id != result.source.source_id:
        raise ValueError("Measured field must match the tracked source and geometry")
    frames = result.frame_summaries
    if (len(frames) < 2 or any(f.time_kind != "physical_s" or f.time_s is None for f in frames)):
        raise ValueError("Physical frame timestamps are required for delta m")
    times = np.asarray([f.time_s for f in frames], dtype=float)
    dt = np.diff(times)
    if (not np.all(np.isfinite(times)) or np.any(dt <= 0)
            or np.max(np.abs(dt - np.median(dt))) > 1e-6 * np.median(dt)):
        raise ValueError("delta m spectra require a uniform physical clock")
    if baseline == "reference":
        if reference_stream is None or reference_stream.source.source_id == stream.source.source_id:
            raise ValueError("A distinct authorized reference field is required")
        if reference_stream.support.space_fingerprint() != fingerprint:
            raise ValueError("Reference field geometry differs from the measured field")
        iterator = iter(reference_stream)
        base_frame = next(iterator, None)
        if base_frame is None or next(iterator, None) is not None:
            raise ValueError("Reference baseline must contain exactly one frame")
        baseline_source = reference_stream.source
    else:
        base_frame = next(iter(stream), None)
        baseline_source = stream.source
    if (base_frame is None or base_frame.magnetization is None or base_frame.quality != "ok"
            or base_frame.units != "unit_direction" or base_frame.support.space_fingerprint() != fingerprint):
        raise ValueError("Baseline requires a valid unit-direction field on the same support")
    xy, weights = _quadrature(support)
    base_values = np.asarray(base_frame.magnetization, dtype=float).reshape(-1, 3)
    active = weights > 0
    if base_values.shape != (len(xy), 3) or not np.all(np.isfinite(base_values[active])):
        raise ValueError("Invalid baseline magnetization")
    if np.max(np.abs(np.linalg.norm(base_values[active], axis=1) - 1), initial=0.) > 1e-2:
        raise ValueError("Baseline must contain unit-direction magnetization")
    centers: dict[str, dict[str, tuple[float, float]]] = {}
    if kind == "cores":
        for tid in track_ids:
            samples = result.get_track(tid)
            if len(samples) != len(frames) or len({s.segment_id for s in samples}) != 1:
                raise ValueError("Selected cores must have complete continuous tracks")
            centers[tid] = {s.frame_id: s.wrapped_m for s in samples
                            if s.quality == "ok" and s.wrapped_m is not None}
            if len(centers[tid]) != len(frames):
                raise ValueError("Selected cores require unambiguous wrapped positions")
        for axis, periodic in enumerate(support.periodic_axes):
            if periodic:
                vec = support.period_vectors_uv_m[axis]
                if vec is None and support.grid_shape_uv and support.cell_size_uv_m:
                    length = support.grid_shape_uv[axis]*support.cell_size_uv_m[axis]
                elif vec is not None:
                    length = float(np.linalg.norm(vec))
                else:
                    raise ValueError("Periodic support lacks a period vector")
                if radius * 2 >= length:
                    raise ValueError("Core disk must be smaller than half the period")
    count = len(track_ids) if kind == "cores" else 1
    if len(frames) * count * len(xy) > 50_000_000 or len(frames) * count * 3 > 250_000:
        raise ValueError("ERR_CODE:delta_m_work_limit: select fewer cores or a shorter field series")
    output, coverage = [], []
    for index, frame in enumerate(stream):
        if index >= len(frames):
            raise ValueError("Field stream has extra frames")
        expected = frames[index]
        if (frame.frame_id != expected.frame_id or frame.source_time_s != expected.time_s
                or frame.time_kind != "physical_s" or frame.quality != "ok" or frame.units != "unit_direction"
                or frame.magnetization is None or frame.support.space_fingerprint() != fingerprint):
            raise ValueError("Field frame identity, units or geometry differs from tracked result")
        values = np.asarray(frame.magnetization, dtype=float).reshape(-1, 3)
        if values.shape != base_values.shape or not np.all(np.isfinite(values[active])):
            raise ValueError("Invalid measured magnetization")
        if np.max(np.abs(np.linalg.norm(values[active], axis=1) - 1), initial=0.) > 1e-2:
            raise ValueError("Measured field must contain unit-direction magnetization")
        difference = values - base_values
        row = []
        windows = [((xy[:, 0] >= bounds[0]) & (xy[:, 0] <= bounds[1]) &
                    (xy[:, 1] >= bounds[2]) & (xy[:, 1] <= bounds[3]),
                    float((bounds[1]-bounds[0])*(bounds[3]-bounds[2])))] if kind == "roi" else [
            (_distance_squared(xy, np.asarray(centers[tid][frame.frame_id]), support) <= radius**2,
             math.pi*radius**2) for tid in track_ids]
        for selected, nominal_area in windows:
            w = weights * selected
            area = float(np.sum(w))
            ratio = area / nominal_area
            if np.count_nonzero(w) < 3 or not .8 <= ratio <= 1.2:
                raise ValueError("ERR_CODE:delta_m_under_resolved: window is clipped or under-resolved")
            # Ignore inactive cells, which may contain NaNs.
            mask = w > 0
            row.append(np.sum(difference[mask] * w[mask, None], axis=0) / area)
            coverage.append(ratio)
        output.append(row)
    if len(output) != len(frames):
        raise ValueError("Field stream is shorter than the tracked result")
    metadata = {"source_id": stream.source.source_id, "source_content_hash": stream.source.content_hash,
                "baseline": baseline, "baseline_source_id": baseline_source.source_id,
                "baseline_content_hash": baseline_source.content_hash, "baseline_frame_id": base_frame.frame_id,
                "support_fingerprint": fingerprint, "region": dict(region),
                "quadrature": "fdm_cell_center" if support.discretization == "fdm" else "fem_p1_lumped_area",
                "coverage_ratio_min": min(coverage), "coverage_ratio_max": max(coverage), "units": "1"}
    return np.asarray(output, dtype=float), metadata
