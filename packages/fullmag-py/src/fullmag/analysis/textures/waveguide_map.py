"""Measured longitudinal waveguide maps and windowed local power spectra.

The map is a transverse mean of one Cartesian component of m(t)-m_eq.
Only complete transverse sections and complete temporal windows are valid.
"""
from __future__ import annotations

import hashlib
import itertools
from collections.abc import Mapping
from pathlib import Path
from typing import Any

import numpy as np

from .transport import PolylineWaveguide, StraightWaveguide
from .waveguide_sources import _section_geometry

MAX_BLOCK_BYTES = 8 * 1024 * 1024
MAX_TOTAL_BYTES = 16 * 1024 * 1024
MAX_TIME_SAMPLES = 4096
MAX_WINDOWS = 128


def _integer(options: Mapping[str, Any], key: str, default: int, low: int, high: int) -> int:
    value = options.get(key, default)
    if type(value) is not int or not low <= value <= high:
        raise ValueError(f"{key} must be an integer in [{low}, {high}]")
    return value


def _sample_geometry(support: Any, guide: Any, positions: np.ndarray, count: int):
    if support.plane != "xy" or support.orientation_sign != 1:
        raise ValueError("Waveguide map requires an oriented XY plane")
    if support.discretization not in ("fdm", "fem_p1"):
        raise ValueError("Waveguide map requires FDM or a FEM P1 cut")
    if not isinstance(guide, (StraightWaveguide, PolylineWaveguide)):
        raise ValueError("Waveguide map requires a straight guide or an explicit polyline")
    if isinstance(guide, StraightWaveguide) and (np.any(positions < 0) or np.any(positions > guide.length_m)):
        raise ValueError("Waveguide map positions lie outside the guide")
    transverse = ((np.arange(count) + 0.5) / count - 0.5) * guide.width_m
    xy = _section_geometry(guide, positions, transverse)
    if xy.shape[0] * xy.shape[1] > 65536:
        raise ValueError("Waveguide map exceeds the spatial sampling budget")
    if support.discretization == "fem_p1":
        return _fem_geometry(support, xy)
    if support.grid_shape_uv is None or support.cell_size_uv_m is None:
        raise ValueError("Waveguide map requires explicit FDM grid geometry")
    nx, ny = support.grid_shape_uv
    dx, dy = support.cell_size_uv_m
    ox, oy, _ = support.origin_m
    if nx < 2 or ny < 2 or not np.isfinite([dx, dy, ox, oy]).all() or min(dx, dy) <= 0:
        raise ValueError("Invalid FDM geometry")
    x = (xy[..., 0] - ox) / dx - 0.5
    y = (xy[..., 1] - oy) / dy - 0.5
    inside = (x >= 0) & (x <= nx - 1) & (y >= 0) & (y <= ny - 1)
    if support.roi_bounds_uv_m is not None:
        u0, u1, v0, v1 = support.roi_bounds_uv_m
        inside &= (xy[..., 0] >= u0) & (xy[..., 0] <= u1) & (xy[..., 1] >= v0) & (xy[..., 1] <= v1)
    x = np.clip(x, 0, nx - 1)
    y = np.clip(y, 0, ny - 1)
    x0 = np.floor(x).astype(np.intp)
    y0 = np.floor(y).astype(np.intp)
    x1, y1 = np.minimum(x0 + 1, nx - 1), np.minimum(y0 + 1, ny - 1)
    wx, wy = x - x0, y - y0
    mask = support.active_mask
    if mask is not None:
        mask = np.asarray(mask, dtype=bool)
        if mask.shape != (ny, nx):
            raise ValueError("Active mask differs from the selected FDM plane")
        # Require the entire interpolation stencil to belong to the selected object.
        inside &= mask[y0, x0] & mask[y0, x1] & mask[y1, x0] & mask[y1, x1]
    return ("fdm", y0, y1, x0, x1, wy, wx), inside.all(axis=1), (ny, nx)


def _fem_geometry(support: Any, xy: np.ndarray):
    """Locate samples on the actual cut triangles, preserving holes and boundaries."""
    from scipy.spatial import cKDTree

    if (any(support.periodic_axes) or support.vertices_uv_m is None or support.triangles is None
            or support.quality != "ok"):
        raise ValueError("FEM map requires a qualified nonperiodic P1 cut")
    vertices = np.asarray(support.vertices_uv_m, dtype=float)
    triangles = np.asarray(support.triangles)
    if (vertices.ndim != 2 or vertices.shape[1] != 2 or not np.isfinite(vertices).all()
            or triangles.ndim != 2 or triangles.shape[1] != 3 or triangles.dtype.kind not in "iu"
            or not 1 <= len(triangles) <= 250000 or np.any(triangles < 0)
            or np.any(triangles >= len(vertices))):
        raise ValueError("Invalid or oversized FEM cut")
    corners = vertices[triangles]
    edge1, edge2 = corners[:, 1] - corners[:, 0], corners[:, 2] - corners[:, 0]
    det = edge1[:, 0] * edge2[:, 1] - edge1[:, 1] * edge2[:, 0]
    scale = np.linalg.norm(edge1, axis=1) * np.linalg.norm(edge2, axis=1)
    if np.any(np.abs(det) <= 1e-14 * scale) or np.any(scale == 0):
        raise ValueError("Degenerate FEM cut triangle")
    centers = corners.mean(axis=1)
    radius = np.nextafter(np.linalg.norm(corners - centers[:, None], axis=2).max(), np.inf)
    tree = cKDTree(centers)
    points = xy.reshape(-1, 2)
    counts = tree.query_ball_point(points, radius, return_length=True)
    if int(counts.sum()) > 4_000_000:
        raise ValueError("FEM map exceeds the triangle lookup budget")
    indices = np.zeros((len(points), 3), dtype=np.intp)
    weights = np.zeros((len(points), 3), dtype=float)
    inside = np.zeros(len(points), dtype=bool)
    for i, point in enumerate(points):
        candidates = sorted(tree.query_ball_point(point, radius))
        found = []
        for j in candidates:
            delta = point - corners[j, 0]
            a = (delta[0] * edge2[j, 1] - delta[1] * edge2[j, 0]) / det[j]
            b = (edge1[j, 0] * delta[1] - edge1[j, 1] * delta[0]) / det[j]
            w = np.array([1 - a - b, a, b])
            if np.all(w >= -1e-12):
                found.append((j, w))
        if not found:
            continue
        if sum(bool(np.all(w > 1e-12)) for _, w in found) > 1:
            raise ValueError("Overlapping FEM cut triangles")
        j, w = found[0]
        indices[i] = triangles[j]
        weights[i] = w
        inside[i] = True
    if support.roi_bounds_uv_m is not None:
        u0, u1, v0, v1 = support.roi_bounds_uv_m
        inside &= ((points[:, 0] >= u0) & (points[:, 0] <= u1)
                   & (points[:, 1] >= v0) & (points[:, 1] <= v1))
    return ("fem", indices, weights, xy.shape[:2]), inside.reshape(xy.shape[:2]).all(axis=1), (len(vertices),)


def _component_mean(frame: Any, coords: tuple, valid: np.ndarray, shape: tuple, component: int):
    result = np.zeros(len(valid), dtype=np.float64)
    if frame.magnetization is None or getattr(frame, "quality", "ok") != "ok":
        return result, np.zeros(len(valid), dtype=bool)
    field = np.asarray(frame.magnetization)
    if field.shape != (*shape, 3) or frame.units != "unit_direction":
        raise ValueError("Waveguide map requires Cartesian unit-direction magnetization on the selected plane")
    a = field[..., component]
    if coords[0] == "fem":
        _, indices, weights, sample_shape = coords
        values = np.sum(a[indices] * weights, axis=1).reshape(sample_shape)
    else:
        _, y0, y1, x0, x1, wy, wx = coords
        values = ((1 - wy) * ((1 - wx) * a[y0, x0] + wx * a[y0, x1])
                  + wy * ((1 - wx) * a[y1, x0] + wx * a[y1, x1]))
    good = valid & np.isfinite(values).all(axis=1)
    result[good] = values[good].mean(axis=1)
    return result, good


def measure_waveguide_map(stream: Any, guide: Any, options: Mapping[str, Any]):
    """Return bounded metadata and arrays for a source-bound FDM stream.

    Times and positions are physical SI coordinates. Power is one-sided
    mean-square per Fourier bin, using a Hann window and no temporal resampling.
    """
    if not isinstance(options, Mapping):
        raise ValueError("waveguide_map must be an object")
    allowed = {"s_range_m", "s_samples", "transverse_samples", "component", "start_index",
               "sample_count", "equilibrium_frame_index", "window_samples", "hop_samples",
               "propagation_direction"}
    if set(options) - allowed:
        raise ValueError(f"Unknown waveguide_map options: {sorted(set(options) - allowed)}")
    extent = options.get("s_range_m")
    if (not isinstance(extent, (list, tuple)) or len(extent) != 2 or
            any(isinstance(v, bool) or not isinstance(v, (int, float)) for v in extent) or
            not np.isfinite(extent).all() or extent[0] >= extent[1]):
        raise ValueError("s_range_m must be a finite increasing pair")
    ns = _integer(options, "s_samples", 128, 2, 2048)
    nu = _integer(options, "transverse_samples", 16, 2, 256)
    start = _integer(options, "start_index", 0, 0, 2**31 - 1)
    available = stream.frame_count
    if available is None and "sample_count" not in options:
        raise ValueError("sample_count is required for a stream of unknown length")
    default_count = min(256, max(0, available - start)) if available is not None else 0
    nt = _integer(options, "sample_count", default_count, 4, MAX_TIME_SAMPLES)
    if available is not None and start + nt > available:
        raise ValueError("Requested time range exceeds the source")
    eq = _integer(options, "equilibrium_frame_index", -1, start, start + nt - 1)
    win = _integer(options, "window_samples", min(64, nt), 4, nt)
    hop = _integer(options, "hop_samples", max(1, win // 2), 1, win)
    starts = range(0, nt - win + 1, hop)
    nw, nf = len(starts), win // 2 + 1
    shapes = [(nt,), (ns,), (nf,), (nt, ns), (nt, ns), (nw, ns, nf), (nw, ns, nf)]
    sizes = [8 * int(np.prod(shape, dtype=np.int64)) for shape in shapes]
    encoded_sizes = [size + 48 + 8 * len(shape) for size, shape in zip(sizes, shapes)]
    if nw > MAX_WINDOWS or max(encoded_sizes) > MAX_BLOCK_BYTES or sum(encoded_sizes) > MAX_TOTAL_BYTES:
        raise ValueError("Waveguide map exceeds the 8 MiB block or 16 MiB total budget")
    if nt * ns * nu > 8_000_000:
        raise ValueError("Waveguide map exceeds the transverse sampling budget")
    component = options.get("component", "z")
    if component not in ("x", "y", "z"):
        raise ValueError("component must be x, y or z")
    direction = options.get("propagation_direction")
    if direction is not None and (type(direction) is not int or direction not in (-1, 1)):
        raise ValueError("propagation_direction must be null, -1 or +1")

    positions = np.linspace(*extent, ns, dtype=np.float64)
    coords, spatial_valid, shape = _sample_geometry(stream.support, guide, positions, nu)
    measured = np.zeros((nt, ns), dtype=np.float64)
    valid = np.zeros((nt, ns), dtype=bool)
    times = np.empty(nt, dtype=np.float64)
    fingerprint = None
    count = 0
    for i, frame in enumerate(itertools.islice(iter(stream), start, start + nt)):
        if frame.time_kind != "physical_s" or frame.source_time_s is None or not np.isfinite(frame.source_time_s):
            raise ValueError("Waveguide map requires recorded physical times")
        identity = (frame.source_id, frame.space_fingerprint)
        if fingerprint is None:
            fingerprint = identity
        elif identity != fingerprint:
            raise ValueError("Waveguide map source geometry changed")
        times[i] = frame.source_time_s
        measured[i], valid[i] = _component_mean(frame, coords, spatial_valid, shape, "xyz".index(component))
        count += 1
    if count != nt:
        raise ValueError("Source ended before the requested waveguide map interval")
    dt = np.diff(times)
    if np.any(dt <= 0) or not np.allclose(dt, dt[0], rtol=1e-6, atol=abs(dt[0]) * 1e-9):
        raise ValueError("Local FFT requires strictly increasing, uniformly sampled physical times")
    baseline = eq - start
    if not np.any(valid[baseline]):
        raise ValueError("Equilibrium frame has no valid waveguide sections")
    valid &= valid[baseline].copy()[None, :]
    measured -= measured[baseline].copy()[None, :]
    measured[~valid] = 0.0
    window = np.hanning(win)
    norm = win * float(np.dot(window, window))
    spectra = np.zeros((nw, ns, nf), dtype=np.float64)
    spectral_valid = np.zeros((nw, ns, nf), dtype=np.float64)
    windows = []
    for w, first in enumerate(starts):
        end = first + win
        complete = valid[first:end].all(axis=0)
        fft = np.fft.rfft(measured[first:end] * window[:, None], axis=0)
        power = (np.abs(fft) ** 2 / norm).T
        power[:, 1:-1 if win % 2 == 0 else None] *= 2
        spectra[w, complete] = power[complete]
        spectral_valid[w, complete] = 1.0
        windows.append({"start_index": first, "end_index_exclusive": end,
                        "center_time_s": float((times[first] + times[end - 1]) / 2)})
    arrays = {
        "waveguide_map_times": ("s", times),
        "waveguide_map_s": ("m", positions),
        "waveguide_map_frequencies": ("Hz", np.fft.rfftfreq(win, d=float(dt[0]))),
        "waveguide_map_values": ("1", measured),
        "waveguide_map_valid": ("1", valid.astype(np.float64)),
        "waveguide_map_spectra": ("1", spectra),
        "waveguide_map_spectra_valid": ("1", spectral_valid),
    }
    meta = {"schema": "waveguide_map.v1", "times_block_id": "waveguide_map_times",
            "s_block_id": "waveguide_map_s", "frequencies_block_id": "waveguide_map_frequencies",
            "map_block_id": "waveguide_map_values", "map_valid_block_id": "waveguide_map_valid",
            "spectra_block_id": "waveguide_map_spectra", "spectra_valid_block_id": "waveguide_map_spectra_valid",
            "windows": windows, "component": component, "units": "1", "s_unit": "m", "time_unit": "s",
            "frequency_unit": "Hz", "s_range_m": list(extent), "source_id": stream.source.source_id,
            "object_id": stream.support.object_id, "equilibrium_frame_index": eq,
            "propagation_direction": direction, "direction_evidence": "declared" if direction else None,
            "spectral_normalization": "one_sided_mean_square_per_bin", "window_function": "hann",
            "transverse_samples": nu, "start_index": start}
    return meta, arrays


def write_waveguide_map(stream: Any, guide: Any, options: Mapping[str, Any], path: Path):
    """Write a private, exclusive little-endian sidecar and return bounded descriptors."""
    meta, arrays = measure_waveguide_map(stream, guide, options)
    descriptors = []
    created = False
    try:
        with path.open("xb") as output:
            created = True
            for name, (unit, array) in arrays.items():
                data = np.ascontiguousarray(array, dtype="<f8")
                raw = memoryview(data).cast("B")
                offset = output.tell()
                output.write(raw)
                descriptors.append({"block_id": name, "kind": name, "units": unit,
                                    "shape": list(data.shape), "storage": "binary_sidecar_v1",
                                    "offset": offset, "byte_length": len(raw),
                                    "sha256": hashlib.sha256(raw).hexdigest()})
    except BaseException:
        if created:
            path.unlink(missing_ok=True)
        raise
    return meta, descriptors
