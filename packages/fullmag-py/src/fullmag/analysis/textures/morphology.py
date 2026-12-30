"""Exact sub-triangle marching-contour morphology, ellipse moments, wall width, and subpixel core fit."""

from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass
import math
from typing import Sequence

import numpy as np
from numpy.typing import NDArray

from .support import SupportTriangulation


@dataclass(frozen=True)
class ContourLoop:
    """One chained marching-triangles isoline polyline."""

    points_uv_m: NDArray[np.float64]  # (K, 2)
    perimeter_m: float
    signed_shoelace_area_m2: float
    is_closed: bool
    touches_boundary: bool


@dataclass(frozen=True)
class RegionMorphologyResult:
    """Sub-cell geometric descriptors of an extracted core/domain region."""

    area_m2: float
    equivalent_radius_m: float
    centroid_uv_m: tuple[float, float] | None
    semi_axes_m: tuple[float, float] | None
    orientation_rad: float | None
    perimeter_m: float | None
    circularity: float | None
    outer_contour: ContourLoop | None
    inner_contour: ContourLoop | None
    is_clipped: bool


def _clip_triangle_positive(
    pts: NDArray[np.float64],  # (3, 2) CCW
    vals: NDArray[np.float64],  # (3,) scalar f >= 0 inside
) -> tuple[list[NDArray[np.float64]], tuple[tuple[float, float], tuple[float, float]] | None]:
    """Clip one CCW triangle to ``f >= 0``.

    Returns ``(positive_subtriangles, isoline_segment)`` where each subtriangle has shape ``(3, 2)``
    and ``isoline_segment`` is ``(p_start, p_end)`` oriented with ``f > 0`` on its left!
    """
    pos = vals >= 0.0
    n_pos = int(np.sum(pos))
    if n_pos == 0:
        return [], None
    if n_pos == 3:
        return [pts], None

    def _interp(i: int, j: int) -> NDArray[np.float64]:
        fi, fj = float(vals[i]), float(vals[j])
        denom = fi - fj
        t = 0.5 if abs(denom) <= 1.0e-30 else max(0.0, min(1.0, fi / denom))
        return (1.0 - t) * pts[i] + t * pts[j]

    if n_pos == 1:
        # Rotate indices so vertex 0 is positive, 1 and 2 are negative
        i0 = int(np.flatnonzero(pos)[0])
        i1 = (i0 + 1) % 3
        i2 = (i0 + 2) % 3
        p01 = _interp(i0, i1)
        p20 = _interp(i2, i0)
        sub_tri = np.vstack((pts[i0], p01, p20))
        # Isoline directed p01 -> p20 keeps pts[i0] (f >= 0) on the left of p01 -> p20!
        seg = ((float(p01[0]), float(p01[1])), (float(p20[0]), float(p20[1])))
        return [sub_tri], seg

    # n_pos == 2: rotate indices so vertex 0 is negative, 1 and 2 are positive
    i0 = int(np.flatnonzero(~pos)[0])
    i1 = (i0 + 1) % 3
    i2 = (i0 + 2) % 3
    p01 = _interp(i0, i1)
    p20 = _interp(i2, i0)
    # Convex quad (p01, pts[i1], pts[i2], p20) -> two CCW subtriangles
    sub1 = np.vstack((p01, pts[i1], pts[i2]))
    sub2 = np.vstack((p01, pts[i2], p20))
    # Isoline directed p20 -> p01 keeps pts[i1], pts[i2] (f >= 0) on the left!
    seg = ((float(p20[0]), float(p20[1])), (float(p01[0]), float(p01[1])))
    return [sub1, sub2], seg


def _clip_mixed_triangles(
    pts: NDArray[np.float64], vals: NDArray[np.float64],
) -> tuple[NDArray[np.float64], NDArray[np.int64], NDArray[np.float64], NDArray[np.float64]]:
    """Clip finite triangles with one or two nonnegative vertices in original order.

    Each row contains up to two output triangles and one directed isoline.
    The second triangle is valid only when the returned count is two.
    """
    positive = vals >= 0.0
    count = np.sum(positive, axis=1)
    one = count == 1
    i0 = np.where(one, np.argmax(positive, axis=1), np.argmax(~positive, axis=1))
    i1, i2 = (i0 + 1) % 3, (i0 + 2) % 3
    rows = np.arange(len(pts))
    p0, p1, p2 = pts[rows, i0], pts[rows, i1], pts[rows, i2]
    f0, f1, f2 = vals[rows, i0], vals[rows, i1], vals[rows, i2]

    def interp(pa, pb, fa, fb):
        denominator = fa - fb
        t = np.full_like(denominator, 0.5)
        np.divide(fa, denominator, out=t, where=np.abs(denominator) > 1.0e-30)
        t = np.clip(t, 0.0, 1.0)[:, None]
        return (1.0 - t) * pa + t * pb

    p01 = interp(p0, p1, f0, f1)
    p20 = interp(p2, p0, f2, f0)
    sub = np.empty((len(pts), 2, 3, 2), dtype=np.float64)
    sub[:, 0, 0] = np.where(one[:, None], p0, p01)
    sub[:, 0, 1] = np.where(one[:, None], p01, p1)
    sub[:, 0, 2] = np.where(one[:, None], p20, p2)
    sub[:, 1, 0] = p01
    sub[:, 1, 1] = p2
    sub[:, 1, 2] = p20
    start = np.where(one[:, None], p01, p20)
    end = np.where(one[:, None], p20, p01)
    return sub, count, start, end


def _chain_directed_segments(
    segments: list[tuple[tuple[float, float], tuple[float, float], bool]],
    *,
    snap_tol_m: float,
) -> list[ContourLoop]:
    """Chain directed marching-triangle segments into closed loops and open boundary-clipped arcs."""
    if not segments:
        return []

    inv_tol = 1.0 / max(snap_tol_m, 1.0e-18)

    def _qkey(pt: tuple[float, float]) -> tuple[int, int]:
        return (int(round(pt[0] * inv_tol)), int(round(pt[1] * inv_tol)))

    # Filter zero-length segments
    clean_segs: list[tuple[tuple[float, float], tuple[float, float], bool, tuple[int, int], tuple[int, int]]] = []
    for p_a, p_b, on_bnd in segments:
        if math.hypot(p_b[0] - p_a[0], p_b[1] - p_a[1]) <= 1.0e-16:
            continue
        ka, kb = _qkey(p_a), _qkey(p_b)
        if ka == kb:
            continue
        clean_segs.append((p_a, p_b, on_bnd, ka, kb))

    if not clean_segs:
        return []

    out_edges: dict[tuple[int, int], list[int]] = defaultdict(list)
    in_degree: dict[tuple[int, int], int] = defaultdict(int)
    for idx, (_pa, _pb, _bnd, ka, kb) in enumerate(clean_segs):
        out_edges[ka].append(idx)
        in_degree[kb] += 1

    used = [False] * len(clean_segs)
    loops: list[ContourLoop] = []

    # First trace open chains starting at nodes with in_degree < out_degree
    start_order = sorted(
        range(len(clean_segs)),
        key=lambda i: (0 if in_degree[clean_segs[i][3]] < len(out_edges[clean_segs[i][3]]) else 1, i),
    )

    for seed_idx in start_order:
        if used[seed_idx]:
            continue
        used[seed_idx] = True
        pa, pb, bnd0, start_k, curr_k = clean_segs[seed_idx]
        pts = [pa, pb]
        touches_bnd = bnd0

        while True:
            candidates = [e for e in out_edges.get(curr_k, ()) if not used[e]]
            if not candidates:
                break
            nxt = candidates[0]
            used[nxt] = True
            _npa, npb, nbnd, _nka, nkb = clean_segs[nxt]
            touches_bnd = touches_bnd or nbnd
            pts.append(npb)
            curr_k = nkb
            if curr_k == start_k:
                break

        is_closed = (curr_k == start_k) and len(pts) >= 4
        pts_arr = np.asarray(pts, dtype=np.float64)
        diffs = np.diff(pts_arr, axis=0)
        perim = float(np.sum(np.hypot(diffs[:, 0], diffs[:, 1])))
        if is_closed:
            xs = pts_arr[:-1, 0]
            ys = pts_arr[:-1, 1]
            shoelace = 0.5 * float(np.sum(xs * np.roll(ys, -1) - np.roll(xs, -1) * ys))
        else:
            shoelace = 0.0
            touches_bnd = True

        loops.append(
            ContourLoop(
                points_uv_m=pts_arr,
                perimeter_m=perim,
                signed_shoelace_area_m2=shoelace,
                is_closed=is_closed,
                touches_boundary=touches_bnd,
            )
        )
    return loops


def compute_region_morphology(
    *,
    triangle_indices: Sequence[int] | NDArray[np.int64],
    unwrapped_triangle_corners_uv_m: NDArray[np.float64],  # (M, 3, 2)
    triangle_vertex_scalar: NDArray[np.float64],  # (M, 3) scalar f where f >= 0 is inside contour
    triangle_on_boundary: NDArray[np.bool_],  # (M,)
    characteristic_h_m: float,
) -> RegionMorphologyResult:
    """Compute exact P1 clipped area, centroid, 2nd-moment semi-axes, circularity, and contours."""
    m_count = len(triangle_indices)
    if m_count == 0:
        return RegionMorphologyResult(
            area_m2=0.0,
            equivalent_radius_m=0.0,
            centroid_uv_m=None,
            semi_axes_m=None,
            orientation_rad=None,
            perimeter_m=None,
            circularity=None,
            outer_contour=None,
            inner_contour=None,
            is_clipped=False,
        )

    sub_tris: list[NDArray[np.float64]] = []
    segments: list[tuple[tuple[float, float], tuple[float, float], bool]] = []
    clipped_boundary = False

    # Full triangles are already clipped. Batch finite mixed triangles, retaining
    # the original order of all subtriangles and directed segments.
    positive = triangle_vertex_scalar >= 0.0
    counts = np.sum(positive, axis=1)
    mixed = (counts > 0) & (counts < 3)
    mixed_indices = np.flatnonzero(mixed)
    batched = len(mixed_indices) >= 16 and np.all(np.isfinite(triangle_vertex_scalar[mixed]))
    if batched:
        sub, nsub, starts, ends = _clip_mixed_triangles(
            unwrapped_triangle_corners_uv_m[mixed], triangle_vertex_scalar[mixed],
        )
        mixed_slot = 0
    for k in np.flatnonzero(counts > 0):
        pts = unwrapped_triangle_corners_uv_m[k]
        on_bnd = bool(triangle_on_boundary[k])
        if counts[k] == 3:
            sub_tris.append(pts)
            clipped_boundary = clipped_boundary or on_bnd
            continue
        if batched:
            sub_tris.extend(sub[mixed_slot, :nsub[mixed_slot]])
            segments.append((tuple(starts[mixed_slot]), tuple(ends[mixed_slot]), on_bnd))
            mixed_slot += 1
        else:
            subs, seg = _clip_triangle_positive(pts, triangle_vertex_scalar[k])
            sub_tris.extend(subs)
            if seg is not None:
                segments.append((seg[0], seg[1], on_bnd))
        clipped_boundary = clipped_boundary or on_bnd

    if not sub_tris:
        return RegionMorphologyResult(
            area_m2=0.0,
            equivalent_radius_m=0.0,
            centroid_uv_m=None,
            semi_axes_m=None,
            orientation_rad=None,
            perimeter_m=None,
            circularity=None,
            outer_contour=None,
            inner_contour=None,
            is_clipped=False,
        )

    sub_arr = np.asarray(sub_tris, dtype=np.float64)  # (S, 3, 2)
    p0 = sub_arr[:, 0, :]
    p1 = sub_arr[:, 1, :]
    p2 = sub_arr[:, 2, :]
    areas = 0.5 * np.abs(
        (p1[:, 0] - p0[:, 0]) * (p2[:, 1] - p0[:, 1])
        - (p1[:, 1] - p0[:, 1]) * (p2[:, 0] - p0[:, 0])
    )
    total_area = float(np.sum(areas))
    if total_area <= 1.0e-36:
        return RegionMorphologyResult(
            area_m2=0.0,
            equivalent_radius_m=0.0,
            centroid_uv_m=None,
            semi_axes_m=None,
            orientation_rad=None,
            perimeter_m=None,
            circularity=None,
            outer_contour=None,
            inner_contour=None,
            is_clipped=clipped_boundary,
        )

    tri_centroids = (p0 + p1 + p2) / 3.0
    uc = float(np.sum(areas * tri_centroids[:, 0]) / total_area)
    vc = float(np.sum(areas * tri_centroids[:, 1]) / total_area)
    centroid = (uc, vc)

    # Exact second-moment covariance over triangles:
    # For triangle with shifted vertices q0, q1, q2:
    # (1/A_t) int q q^T dA = (1/12) (q0 q0^T + q1 q1^T + q2 q2^T + (q0+q1+q2)(q0+q1+q2)^T)
    q0 = p0 - np.array([[uc, vc]])
    q1 = p1 - np.array([[uc, vc]])
    q2 = p2 - np.array([[uc, vc]])
    qs = q0 + q1 + q2

    iuu = float(
        np.sum(areas * (q0[:, 0] ** 2 + q1[:, 0] ** 2 + q2[:, 0] ** 2 + qs[:, 0] ** 2))
        / (12.0 * total_area)
    )
    ivv = float(
        np.sum(areas * (q0[:, 1] ** 2 + q1[:, 1] ** 2 + q2[:, 1] ** 2 + qs[:, 1] ** 2))
        / (12.0 * total_area)
    )
    iuv = float(
        np.sum(
            areas
            * (
                q0[:, 0] * q0[:, 1]
                + q1[:, 0] * q1[:, 1]
                + q2[:, 0] * q2[:, 1]
                + qs[:, 0] * qs[:, 1]
            )
        )
        / (12.0 * total_area)
    )

    cov = np.array([[iuu, iuv], [iuv, ivv]], dtype=np.float64)
    eigvals = np.sort(np.maximum(0.0, np.linalg.eigvalsh(cov)))[::-1]
    semi_major = float(2.0 * math.sqrt(eigvals[0]))
    semi_minor = float(2.0 * math.sqrt(eigvals[1]))
    orientation = float(0.5 * math.atan2(2.0 * iuv, iuu - ivv))

    loops = _chain_directed_segments(segments, snap_tol_m=1.0e-7 * characteristic_h_m)
    outer_loop: ContourLoop | None = None
    inner_loop: ContourLoop | None = None

    if loops:
        # Outer contour has positive shoelace area (or largest perimeter if open);
        # inner hole contour (skyrmionium!) is closed with negative shoelace area!
        pos_loops = [lp for lp in loops if not lp.is_closed or lp.signed_shoelace_area_m2 >= 0.0]
        neg_loops = [lp for lp in loops if lp.is_closed and lp.signed_shoelace_area_m2 < 0.0]
        if pos_loops:
            outer_loop = max(pos_loops, key=lambda lp: lp.perimeter_m)
        else:
            outer_loop = max(loops, key=lambda lp: lp.perimeter_m)
        if neg_loops:
            inner_loop = max(neg_loops, key=lambda lp: abs(lp.signed_shoelace_area_m2))

    is_clipped = clipped_boundary or (outer_loop is not None and not outer_loop.is_closed)
    r_eq = float(math.sqrt(total_area / math.pi))

    if outer_loop is not None and outer_loop.is_closed and outer_loop.perimeter_m > 0.0 and inner_loop is None:
        perim: float | None = outer_loop.perimeter_m
        circ: float | None = min(
            1.0,
            float(4.0 * math.pi * total_area / (outer_loop.perimeter_m ** 2)),
        )
    elif outer_loop is not None and outer_loop.perimeter_m > 0.0:
        perim = outer_loop.perimeter_m + (inner_loop.perimeter_m if inner_loop is not None else 0.0)
        circ = (
            float(4.0 * math.pi * total_area / (perim ** 2))
            if (outer_loop.is_closed and not is_clipped)
            else None
        )
    else:
        perim = None
        circ = None

    # Do not report closed-ellipse semi-axes without warning when clipped (Task 03)
    axes_out = (semi_major, semi_minor) if not is_clipped else None
    orient_out = orientation if not is_clipped else None

    return RegionMorphologyResult(
        area_m2=total_area,
        equivalent_radius_m=r_eq,
        centroid_uv_m=centroid,
        semi_axes_m=axes_out,
        orientation_rad=orient_out,
        perimeter_m=perim,
        circularity=circ,
        outer_contour=outer_loop,
        inner_contour=inner_loop,
        is_clipped=is_clipped,
    )


def estimate_wall_width_m(
    *,
    center_uv_m: tuple[float, float],
    contour_radius_m: float,
    vertex_uv_m: NDArray[np.float64],  # (N_local, 2) unwrapped around center
    vertex_mn: NDArray[np.float64],  # (N_local,) m_n in [-1, 1]
    characteristic_h_m: float,
) -> tuple[float | None, str | None]:
    """Estimate domain-wall width ``w`` from ``theta(r) = arccos(clamp(m_n, -1, 1))`` slope around ``m_n = 0``.

    For ``theta(r) = 2 * atan(exp((R - r) / w))`` (Lilley / standard 360-wall profile),
    ``|d theta / d r|_{r=R} = 1 / w``, so ``w = 1 / |slope|``.
    """
    if contour_radius_m <= 0.0 or len(vertex_uv_m) < 6:
        return None, None
    r = np.hypot(vertex_uv_m[:, 0] - center_uv_m[0], vertex_uv_m[:, 1] - center_uv_m[1])
    band = (np.abs(vertex_mn) <= 0.65) & (
        np.abs(r - contour_radius_m) <= max(3.5 * characteristic_h_m, 0.45 * contour_radius_m)
    )
    if int(np.sum(band)) < 4:
        band = np.abs(vertex_mn) <= 0.80
    if int(np.sum(band)) < 4:
        return None, None

    r_sel = r[band]
    r_span = float(np.max(r_sel) - np.min(r_sel))
    if r_span <= 0.25 * characteristic_h_m:
        return None, None

    theta_sel = np.arccos(np.clip(vertex_mn[band], -1.0, 1.0))
    # Linear least-squares fit theta(r) = a * (r - r_mean) + b
    r_mean = float(np.mean(r_sel))
    dr = r_sel - r_mean
    denom = float(np.sum(dr * dr))
    if denom <= 1.0e-36:
        return None, None
    slope = abs(float(np.sum(dr * (theta_sel - float(np.mean(theta_sel)))) / denom))
    if slope <= 1.0e-12:
        return None, None

    # In preset_eval_v2 sinh profile: |d theta / dr|_{r=R} = coth(R / w) / w ~= 1 / w
    w_est = 1.0 / slope
    # Refine 1 fixed-point iteration for coth(R / w) when R / w is moderate:
    ratio = contour_radius_m / max(w_est, 1.0e-30)
    if 0.2 < ratio < 20.0:
        coth_val = 1.0 / math.tanh(ratio)
        w_est = coth_val / slope
    if not math.isfinite(w_est) or w_est <= 0.0:
        return None, None
    return float(w_est), "theta_slope_at_zero_mn"


def fit_vortex_core_subpixel(
    *,
    peak_uv_m: tuple[float, float],
    polarity: int,
    vertex_uv_m: NDArray[np.float64],  # (N_local, 2) unwrapped around peak
    vertex_mn: NDArray[np.float64],  # (N_local,)
    characteristic_h_m: float,
    weight_power: float | None = None,
) -> tuple[float, float]:
    """Fit 2D quadratic paraboloid to ``log(max(P * m_n, eps))`` around a vortex core peak.

    Note: for a Gaussian vortex core ``P * m_n(r) = exp(-((r - r_0) / r_c)^2)``,
    ``log(P * m_n)`` is an EXACT quadratic paraboloid ``-((u - u_0)^2 + (v - v_0)^2) / r_c^2``!
    Fitting ``log(P * m_n)`` recovers the exact subpixel Gaussian vortex center on BOTH
    structured FDM grids and unstructured FEM P1 triangulations!
    """
    du = vertex_uv_m[:, 0] - peak_uv_m[0]
    dv = vertex_uv_m[:, 1] - peak_uv_m[1]
    r = np.hypot(du, dv)
    signed_mn = float(polarity) * vertex_mn

    # Select high-SNR core neighborhood around peak
    win_r = 2.6 * characteristic_h_m
    sel = (r <= win_r) & (signed_mn > 0.25)
    if int(np.sum(sel)) < 6:
        sel = (r <= 4.0 * characteristic_h_m) & (signed_mn > 0.15)
    if int(np.sum(sel)) < 6:
        # Weighted centroid fallback
        w = np.maximum(signed_mn, 0.0) ** (4 if weight_power is None else weight_power)
        tw = float(np.sum(w))
        if tw <= 1.0e-30:
            return peak_uv_m
        return (
            float(np.sum(vertex_uv_m[:, 0] * w) / tw),
            float(np.sum(vertex_uv_m[:, 1] * w) / tw),
        )

    scale = max(float(np.max(r[sel])), 1.0e-30)
    u_n = du[sel] / scale
    v_n = dv[sel] / scale
    y_log = np.log(np.clip(signed_mn[sel], 1.0e-12, 1.0))
    weights = signed_mn[sel] ** (2 if weight_power is None else weight_power)

    A = np.column_stack((u_n * u_n, v_n * v_n, u_n * v_n, u_n, v_n, np.ones(len(u_n))))
    Aw = A * weights[:, None]
    yw = y_log * weights
    coeffs, _, rank, _ = np.linalg.lstsq(Aw, yw, rcond=None)
    a, b, e, c, d, _f = coeffs
    # Concave peak requires a < 0, b < 0, and 4*a*b - e^2 > 0
    denom = 4.0 * a * b - e * e
    if rank < 6 or a >= -1.0e-10 or b >= -1.0e-10 or denom <= 1.0e-12:
        w = np.maximum(signed_mn[sel], 0.0) ** (4 if weight_power is None else weight_power)
        tw = float(np.sum(w))
        if tw <= 1.0e-30:
            return peak_uv_m
        return (
            float(np.sum(vertex_uv_m[sel, 0] * w) / tw),
            float(np.sum(vertex_uv_m[sel, 1] * w) / tw),
        )

    uc = float((e * d - 2.0 * b * c) / denom) * scale
    vc = float((e * c - 2.0 * a * d) / denom) * scale
    max_shift = 1.5 * characteristic_h_m
    if math.hypot(uc, vc) > max_shift:
        factor = max_shift / math.hypot(uc, vc)
        uc *= factor
        vc *= factor
    return (peak_uv_m[0] + uc, peak_uv_m[1] + vc)
