"""Curvilinear waveguide transport, pulse/depinning analysis, and Hall angle v1 (Task 13).

Projects 2D Cartesian core trajectories onto straight, curved, constricted, and
branched waveguide centerlines, preserving Cartesian coordinates and distinguishing
``ds/dt`` from physical tangential velocity ``v_parallel = (1 - kappa * u) * ds/dt``
on curved tracks. Implements the exact ``skyrmion_hall_angle.v1`` weighted GLS
qualification gates matching ``crates/fullmag-api/src/analysis/skyrmion_trajectory.rs``.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
import math
from typing import Any, Literal, Union

import numpy as np
from numpy.typing import NDArray


SKYRMION_HALL_ARTIFACT_SCHEMA_V1: str = "skyrmion_hall_angle.v1"
SKYRMION_HALL_ALGORITHM_VERSION_V1: str = "weighted_gls.v1"
MIN_WINDOW_SAMPLES_V1: int = 21
MIN_WINDOW_DURATION_S: float = 100.0e-12
MIN_EDGE_DISTANCE_M: float = 16.0e-9
MIN_DISPLACEMENT_M: float = 4.0e-9
MIN_MEAN_SPEED_M_PER_S: float = 1.0
MAX_SPEED_CV_V1: float = 0.10
MIN_ABS_TOPOLOGICAL_CHARGE_V1: float = 0.5
MAX_RELATIVE_CHARGE_DEVIATION_V1: float = 0.05
MAX_REDUCED_CHI_SQUARE_V1: float = 4.0
MIN_DIRECTIONAL_COHERENCE_V1: float = 0.95

SkyrmionHallReasonCode = Literal[
    "no_motion",
    "topology_lost",
    "edge_contaminated",
    "no_stationary_window",
    "insufficient_samples",
]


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


@dataclass(frozen=True)
class StraightWaveguide:
    """Straight planar waveguide with constant width."""

    origin_m: tuple[float, float] = (0.0, 0.0)
    direction: tuple[float, float] = (1.0, 0.0)
    length_m: float = 1.0e-6
    width_m: float = 100.0e-9

    def __post_init__(self) -> None:
        d = np.asarray(self.direction, dtype=np.float64)
        if d.size != 2 or float(np.linalg.norm(d)) <= 0.0:
            raise ValueError("StraightWaveguide direction must be non-zero")
        if self.length_m <= 0.0 or self.width_m <= 0.0:
            raise ValueError("StraightWaveguide length_m and width_m must be positive")

    def width_at(self, s_m: NDArray[np.float64] | float) -> NDArray[np.float64]:
        s_arr = np.asarray(s_m, dtype=np.float64)
        return np.full_like(s_arr, float(self.width_m), dtype=np.float64)


@dataclass(frozen=True)
class ConstrictedWaveguide:
    """Straight waveguide with a smooth cosine-bell constriction around ``neck_s_m``."""

    origin_m: tuple[float, float] = (0.0, 0.0)
    direction: tuple[float, float] = (1.0, 0.0)
    length_m: float = 1.0e-6
    nominal_width_m: float = 120.0e-9
    neck_width_m: float = 40.0e-9
    neck_s_m: float = 500.0e-9
    neck_length_m: float = 100.0e-9

    def __post_init__(self) -> None:
        d = np.asarray(self.direction, dtype=np.float64)
        if d.size != 2 or float(np.linalg.norm(d)) <= 0.0:
            raise ValueError("ConstrictedWaveguide direction must be non-zero")
        if (
            self.length_m <= 0.0
            or self.nominal_width_m <= 0.0
            or self.neck_width_m <= 0.0
            or self.neck_length_m <= 0.0
        ):
            raise ValueError("ConstrictedWaveguide geometric scales must be positive")

    def width_at(self, s_m: NDArray[np.float64] | float) -> NDArray[np.float64]:
        s_arr = np.asarray(s_m, dtype=np.float64)
        half_span = 0.5 * self.neck_length_m
        rel = s_arr - self.neck_s_m
        inside = np.abs(rel) <= half_span
        w = np.full_like(s_arr, float(self.nominal_width_m), dtype=np.float64)
        phase = math.pi * rel[inside] / half_span
        w[inside] = 0.5 * (self.nominal_width_m + self.neck_width_m) - 0.5 * (
            self.nominal_width_m - self.neck_width_m
        ) * np.cos(phase)
        return w


@dataclass(frozen=True)
class CircularArcWaveguide:
    """Circular-arc waveguide of centerline radius ``radius_m`` and signed sweep ``arc_angle_rad``."""

    center_m: tuple[float, float]
    radius_m: float
    start_angle_rad: float
    arc_angle_rad: float
    width_m: float

    def __post_init__(self) -> None:
        if self.radius_m <= 0.0 or self.width_m <= 0.0 or abs(self.arc_angle_rad) <= 0.0:
            raise ValueError("CircularArcWaveguide radius_m, width_m, and |arc_angle_rad| must be positive")

    @property
    def length_m(self) -> float:
        return float(self.radius_m * abs(self.arc_angle_rad))


@dataclass(frozen=True)
class PolylineWaveguide:
    """General smooth/piecewise centerline waveguide defined by ``centerline_points_m``."""

    centerline_points_m: tuple[tuple[float, float], ...]
    width_m: float = 100.0e-9

    def __post_init__(self) -> None:
        pts = np.asarray(self.centerline_points_m, dtype=np.float64)
        if pts.ndim != 2 or pts.shape[1] != 2 or len(pts) < 2 or not np.all(np.isfinite(pts)):
            raise ValueError("centerline_points_m must contain at least 2 finite 2D points")
        seg_lens = np.linalg.norm(np.diff(pts, axis=0), axis=1)
        if float(np.sum(seg_lens)) <= 0.0 or np.any(seg_lens <= 0.0):
            raise ValueError("centerline_points_m must have positive segment arc lengths")
        if self.width_m <= 0.0:
            raise ValueError("width_m must be positive")
        object.__setattr__(
            self,
            "centerline_points_m",
            tuple((float(p[0]), float(p[1])) for p in pts),
        )

    @property
    def length_m(self) -> float:
        pts = np.asarray(self.centerline_points_m, dtype=np.float64)
        return float(np.sum(np.linalg.norm(np.diff(pts, axis=0), axis=1)))


@dataclass(frozen=True)
class WaveguideTransportConfig:
    """Transport projection & Hall qualification parameters matching physics note 1083."""

    centerline_points_m: Sequence[tuple[float, float]]
    min_edge_clearance_m: float = MIN_EDGE_DISTANCE_M
    width_m: float = 100.0e-9

    def __post_init__(self) -> None:
        _ = PolylineWaveguide(tuple((float(p[0]), float(p[1])) for p in self.centerline_points_m), self.width_m)
        if self.min_edge_clearance_m < 0.0:
            raise ValueError("min_edge_clearance_m must be >= 0.0")

    def to_waveguide(self) -> PolylineWaveguide:
        return PolylineWaveguide(
            tuple((float(p[0]), float(p[1])) for p in self.centerline_points_m),
            width_m=self.width_m,
        )


SingleWaveguideSpec = Union[
    StraightWaveguide,
    ConstrictedWaveguide,
    CircularArcWaveguide,
    PolylineWaveguide,
]


@dataclass(frozen=True)
class WaveguideJunction:
    """Multi-branch waveguide intersection detecting ambiguous centerline projections."""

    branches: Mapping[str, SingleWaveguideSpec]
    ambiguity_tolerance_m: float = 10.0e-9

    def __post_init__(self) -> None:
        if len(self.branches) < 2:
            raise ValueError("WaveguideJunction requires at least 2 named branches")
        if self.ambiguity_tolerance_m < 0.0:
            raise ValueError("ambiguity_tolerance_m must be non-negative")


WaveguideSpec = Union[SingleWaveguideSpec, WaveguideJunction]


@dataclass(frozen=True)
class WaveguideProjectionResult:
    """Curvilinear (s, u) projection, velocities, clearances, and ambiguity flags."""

    times_s: NDArray[np.float64] | None
    x_m: NDArray[np.float64]
    y_m: NDArray[np.float64]
    vx_m_s: NDArray[np.float64]
    vy_m_s: NDArray[np.float64]
    s_m: NDArray[np.float64]
    u_m: NDArray[np.float64]
    curvature_per_m: NDArray[np.float64]
    metric_scale_factor: NDArray[np.float64]
    ds_dt_m_s: NDArray[np.float64]
    v_tangent_m_s: NDArray[np.float64]
    v_normal_m_s: NDArray[np.float64]
    local_width_m: NDArray[np.float64]
    center_edge_clearance_m: NDArray[np.float64]
    contour_edge_clearance_m: NDArray[np.float64]
    projection_ambiguous: NDArray[np.bool_]
    selected_branch_ids: tuple[str, ...]
    reason_codes: tuple[str, ...]


def _point_to_polyline_min_dist(
    points: NDArray[np.float64],
    polyline: NDArray[np.float64],
) -> NDArray[np.float64]:
    """Shortest Euclidean distance from each 2D point in ``points`` (M, 2) to ``polyline`` (K, 2)."""
    seg_a = polyline[:-1]  # (K-1, 2)
    seg_b = polyline[1:]
    ab = seg_b - seg_a  # (K-1, 2)
    ab_len2 = np.sum(ab**2, axis=1)  # (K-1,)
    # Broadcast (M, K-1, 2)
    ap = points[:, None, :] - seg_a[None, :, :]
    t = np.divide(
        np.sum(ap * ab[None, :, :], axis=-1),
        ab_len2[None, :],
        out=np.zeros((len(points), len(seg_a)), dtype=np.float64),
        where=ab_len2[None, :] > 1.0e-36,
    )
    t = np.clip(t, 0.0, 1.0)
    proj = seg_a[None, :, :] + t[:, :, None] * ab[None, :, :]
    d = np.linalg.norm(points[:, None, :] - proj, axis=-1)
    return np.min(d, axis=1)


def _project_single_branch(
    coords: NDArray[np.float64],
    wg: SingleWaveguideSpec,
    contours_m: Sequence[NDArray[np.floating] | None] | None,
) -> tuple[
    NDArray[np.float64],
    NDArray[np.float64],
    NDArray[np.float64],
    NDArray[np.float64],
    NDArray[np.float64],
    NDArray[np.float64],
    NDArray[np.float64],
    NDArray[np.float64],
]:
    """Return (s, u, tangent[N,2], normal[N,2], kappa, width, center_clear, contour_clear)."""
    n = len(coords)
    if isinstance(wg, (StraightWaveguide, ConstrictedWaveguide)):
        orig = np.asarray(wg.origin_m, dtype=np.float64)
        d = np.asarray(wg.direction, dtype=np.float64)
        t_hat = d / float(np.linalg.norm(d))
        n_hat = np.array([-t_hat[1], t_hat[0]], dtype=np.float64)
        rel = coords - orig[None, :]
        s = rel @ t_hat
        u = rel @ n_hat
        tangents = np.broadcast_to(t_hat[None, :], (n, 2)).copy()
        normals = np.broadcast_to(n_hat[None, :], (n, 2)).copy()
        kappa = np.zeros(n, dtype=np.float64)
        w_loc = wg.width_at(np.clip(s, 0.0, wg.length_m))

        if isinstance(wg, StraightWaveguide):
            center_clear = 0.5 * w_loc - np.abs(u)
            contour_clear = np.full(n, np.nan, dtype=np.float64)
            if contours_m is not None:
                for i, cnt in enumerate(contours_m):
                    if cnt is not None:
                        c_arr = np.asarray(cnt, dtype=np.float64)
                        u_cnt = (c_arr - orig[None, :]) @ n_hat
                        contour_clear[i] = float(np.min(0.5 * w_loc[i] - np.abs(u_cnt)))
        else:
            # Sample upper and lower curved constriction walls finely for exact wall distance
            s_grid = np.linspace(0.0, wg.length_m, 401, dtype=np.float64)
            half_w_grid = 0.5 * wg.width_at(s_grid)
            center_line = orig[None, :] + s_grid[:, None] * t_hat[None, :]
            upper_wall = center_line + half_w_grid[:, None] * n_hat[None, :]
            lower_wall = center_line - half_w_grid[:, None] * n_hat[None, :]
            d_up = _point_to_polyline_min_dist(coords, upper_wall)
            d_lo = _point_to_polyline_min_dist(coords, lower_wall)
            sign_in = np.where(np.abs(u) <= 0.5 * w_loc, 1.0, -1.0)
            center_clear = sign_in * np.minimum(d_up, d_lo)

            contour_clear = np.full(n, np.nan, dtype=np.float64)
            if contours_m is not None:
                for i, cnt in enumerate(contours_m):
                    if cnt is not None:
                        c_arr = np.asarray(cnt, dtype=np.float64)
                        s_c = np.clip((c_arr - orig[None, :]) @ t_hat, 0.0, wg.length_m)
                        u_c = (c_arr - orig[None, :]) @ n_hat
                        hw_c = 0.5 * wg.width_at(s_c)
                        sgn_c = np.where(np.abs(u_c) <= hw_c, 1.0, -1.0)
                        d_c = np.minimum(
                            _point_to_polyline_min_dist(c_arr, upper_wall),
                            _point_to_polyline_min_dist(c_arr, lower_wall),
                        )
                        contour_clear[i] = float(np.min(sgn_c * d_c))
        return s, u, tangents, normals, kappa, w_loc, center_clear, contour_clear

    if isinstance(wg, PolylineWaveguide):
        poly = np.asarray(wg.centerline_points_m, dtype=np.float64)
        seg = np.diff(poly, axis=0)
        seg_len = np.linalg.norm(seg, axis=1)
        cum_s = np.concatenate([[0.0], np.cumsum(seg_len)])
        seg_t = seg / seg_len[:, None]
        # Vertex tangents and finite-difference curvature kappa(s)
        vert_t = np.empty_like(poly)
        vert_t[0] = seg_t[0]
        vert_t[-1] = seg_t[-1]
        if len(poly) > 2:
            mid_t = seg_t[:-1] + seg_t[1:]
            mid_n = np.linalg.norm(mid_t, axis=1, keepdims=True)
            vert_t[1:-1] = np.divide(mid_t, mid_n, out=seg_t[:-1].copy(), where=mid_n > 1.0e-12)
        vert_ang = np.unwrap(np.arctan2(vert_t[:, 1], vert_t[:, 0]))
        vert_kappa = np.gradient(vert_ang, cum_s)

        ap = coords[:, None, :] - poly[None, :-1, :]
        t_frac = np.clip(
            np.sum(ap * seg[None, :, :], axis=-1) / (seg_len[None, :] ** 2),
            0.0,
            1.0,
        )
        foot = poly[None, :-1, :] + t_frac[:, :, None] * seg[None, :, :]
        dists = np.linalg.norm(coords[:, None, :] - foot, axis=-1)
        best_seg = np.argmin(dists, axis=1)
        idx_n = np.arange(n)
        tf_win = t_frac[idx_n, best_seg]
        s = cum_s[best_seg] + tf_win * seg_len[best_seg]
        tangents = seg_t[best_seg]
        normals = np.column_stack([-tangents[:, 1], tangents[:, 0]])
        foot_win = foot[idx_n, best_seg]
        u = np.sum((coords - foot_win) * normals, axis=1)
        kappa = np.interp(s, cum_s, vert_kappa)
        if np.any(1.0 - kappa * u <= 0.0):
            raise ValueError("Curvilinear metric singularity 1 - kappa * u <= 0 encountered")
        w_loc = np.full(n, float(wg.width_m), dtype=np.float64)
        center_clear = 0.5 * w_loc - np.abs(u)
        contour_clear = np.full(n, np.nan, dtype=np.float64)
        if contours_m is not None:
            for i, cnt in enumerate(contours_m):
                if cnt is not None:
                    c_arr = np.asarray(cnt, dtype=np.float64)
                    d_c = _point_to_polyline_min_dist(c_arr, poly)
                    contour_clear[i] = float(np.min(0.5 * wg.width_m - d_c))
        return s, u, tangents, normals, kappa, w_loc, center_clear, contour_clear

    # CircularArcWaveguide
    center = np.asarray(wg.center_m, dtype=np.float64)
    rc = float(wg.radius_m)
    sigma = 1.0 if wg.arc_angle_rad >= 0.0 else -1.0
    rel = coords - center[None, :]
    r = np.linalg.norm(rel, axis=1)
    raw_phi = np.arctan2(rel[:, 1], rel[:, 0])
    # Unwrap angle relative to start_angle_rad in direction sigma
    dphi = (raw_phi - wg.start_angle_rad) * sigma
    dphi = np.mod(dphi + math.pi, 2.0 * math.pi) - math.pi
    # Allow sweeps > pi when arc_angle_rad > pi
    if abs(wg.arc_angle_rad) > math.pi:
        dphi = np.where(dphi < -0.25 * math.pi, dphi + 2.0 * math.pi, dphi)
    dphi_clamped = np.clip(dphi, 0.0, abs(wg.arc_angle_rad))
    s = rc * dphi_clamped
    phi_s = wg.start_angle_rad + sigma * (s / rc)

    tangents = np.column_stack([-sigma * np.sin(phi_s), sigma * np.cos(phi_s)])
    normals = np.column_stack([-tangents[:, 1], tangents[:, 0]])
    gamma_s = center[None, :] + rc * np.column_stack([np.cos(phi_s), np.sin(phi_s)])
    u = np.sum((coords - gamma_s) * normals, axis=1)
    kappa = np.full(n, sigma / rc, dtype=np.float64)
    w_loc = np.full(n, float(wg.width_m), dtype=np.float64)
    center_clear = 0.5 * w_loc - np.abs(u)

    contour_clear = np.full(n, np.nan, dtype=np.float64)
    if contours_m is not None:
        for i, cnt in enumerate(contours_m):
            if cnt is not None:
                c_arr = np.asarray(cnt, dtype=np.float64)
                r_cnt = np.linalg.norm(c_arr - center[None, :], axis=1)
                u_cnt = -sigma * (r_cnt - rc)
                contour_clear[i] = float(np.min(0.5 * wg.width_m - np.abs(u_cnt)))

    return s, u, tangents, normals, kappa, w_loc, center_clear, contour_clear


def _is_texture_result_v1(obj: Any) -> bool:
    if hasattr(obj, "tracks") and hasattr(obj, "track_ids") and not isinstance(obj, np.ndarray):
        return True
    return isinstance(obj, Mapping) and obj.get("schema") == "fullmag.magnetic_textures.v1"


def _support_edge_distance_m(uv_m: tuple[float, float], support: Any) -> float:
    """Compute finite physical material edge clearance from TextureSupportV1."""
    if support is None:
        return float("nan")
    p_axes = tuple(bool(x) for x in (_get_field(support, "periodic_axes") or (False, False)))
    roi = _get_field(support, "roi_bounds_uv_m")
    u, v = float(uv_m[0]), float(uv_m[1])

    grid_shape = _get_field(support, "grid_shape_uv")
    cell_size = _get_field(support, "cell_size_uv_m")
    if grid_shape is not None and cell_size is not None:
        nu, nv = int(grid_shape[0]), int(grid_shape[1])
        du, dv = float(cell_size[0]), float(cell_size[1])
        if roi is not None and len(roi) == 4:
            u0, u_max, v0, v_max = float(roi[0]), float(roi[1]), float(roi[2]), float(roi[3])
        else:
            orig = _get_field(support, "origin_m") or (0.0, 0.0, 0.0)
            u_ax = _get_field(support, "u_axis") or (1.0, 0.0, 0.0)
            v_ax = _get_field(support, "v_axis") or (0.0, 1.0, 0.0)
            u0 = float(orig[0] * u_ax[0] + orig[1] * u_ax[1] + orig[2] * u_ax[2])
            v0 = float(orig[0] * v_ax[0] + orig[1] * v_ax[1] + orig[2] * v_ax[2])
            u_max = u0 + nu * du
            v_max = v0 + nv * dv
        dists: list[float] = []
        if not p_axes[0]:
            dists.extend((max(0.0, u - u0), max(0.0, u_max - u)))
        if not p_axes[1]:
            dists.extend((max(0.0, v - v0), max(0.0, v_max - v)))
        active_mask = _get_field(support, "active_mask")
        if active_mask is not None:
            mask_arr = np.asarray(active_mask, dtype=bool)
            if not np.all(mask_arr):
                inact_j, inact_i = np.nonzero(~mask_arr)
                iu = u0 + (inact_i.astype(np.float64) + 0.5) * du
                iv = v0 + (inact_j.astype(np.float64) + 0.5) * dv
                d_inact = float(np.min(np.hypot(iu - u, iv - v)))
                dists.append(max(0.0, d_inact - 0.5 * math.hypot(du, dv)))
        if dists:
            return float(min(dists))
        return float(0.5 * min(nu * du, nv * dv))

    verts = _get_field(support, "vertices_uv_m")
    tris = _get_field(support, "triangles")
    if verts is not None and tris is not None:
        v_arr = np.asarray(verts, dtype=np.float64)
        t_arr = np.asarray(tris, dtype=np.int64)
        edge_counts: dict[tuple[int, int], int] = {}
        for tri in t_arr:
            ia, ib, ic = int(tri[0]), int(tri[1]), int(tri[2])
            for p, q in ((ia, ib), (ib, ic), (ic, ia)):
                key = (p, q) if p < q else (q, p)
                edge_counts[key] = edge_counts.get(key, 0) + 1
        b_keys = [k for k, cnt in edge_counts.items() if cnt == 1]
        if b_keys:
            seg_pts_a = v_arr[[k[0] for k in b_keys]]
            seg_pts_b = v_arr[[k[1] for k in b_keys]]
            ab = seg_pts_b - seg_pts_a
            len2 = np.sum(ab**2, axis=1)
            ap = np.array([u, v], dtype=np.float64)[None, :] - seg_pts_a
            tf = np.divide(
                np.sum(ap * ab, axis=1),
                len2,
                out=np.zeros(len(b_keys), dtype=np.float64),
                where=len2 > 1.0e-36,
            )
            tf = np.clip(tf, 0.0, 1.0)
            proj = seg_pts_a + tf[:, None] * ab
            return float(np.min(np.linalg.norm(proj - np.array([u, v])[None, :], axis=1)))
        span = np.ptp(v_arr, axis=0) if len(v_arr) else np.array([1.0, 1.0])
        return float(0.5 * np.min(span))

    if roi is not None and len(roi) == 4:
        return float(max(0.0, min(u - roi[0], roi[1] - u, v - roi[2], roi[3] - v)))
    return 1.0


def _unwrap_transport_tracks(
    obj: Any,
    *,
    track_id: str | None = None,
    require_single_track: bool = False,
) -> tuple[Any, Any | None]:
    """Unwrap TextureResultV1 into (samples_sequence, parent_result_or_None)."""
    if not _is_texture_result_v1(obj):
        return obj, None

    all_tracks = list(_get_field(obj, "tracks", default=()) or ())
    if hasattr(obj, "track_ids"):
        tids = list(obj.track_ids())
    else:
        tids = list(dict.fromkeys(str(_get_field(s, "track_id")) for s in all_tracks))

    if track_id is not None:
        selected = (
            list(obj.get_track(track_id))
            if hasattr(obj, "get_track")
            else [s for s in all_tracks if str(_get_field(s, "track_id")) == track_id]
        )
        if not selected and all_tracks:
            raise ValueError(f"Unknown track_id {track_id!r} in TextureResultV1 (available: {tids})")
        return selected, obj

    if len(tids) == 1:
        selected = (
            list(obj.get_track(tids[0]))
            if hasattr(obj, "get_track")
            else [s for s in all_tracks if str(_get_field(s, "track_id")) == tids[0]]
        )
        return selected, obj

    if require_single_track and len(tids) > 1:
        raise ValueError(
            f"TextureResultV1 contains {len(tids)} tracks {tids}; pass track_id=... explicitly"
        )
    return all_tracks, obj


def project_trajectory_to_waveguide(
    samples_or_positions: Any,
    waveguide: WaveguideSpec,
    *,
    track_id: str | None = None,
    times_s: Sequence[float] | NDArray[np.floating] | None = None,
    velocities_m_s: Sequence[Sequence[float]] | NDArray[np.floating] | None = None,
    contours_m: Sequence[NDArray[np.floating] | None] | None = None,
) -> WaveguideProjectionResult:
    """Project Cartesian trajectory onto curvilinear waveguide coordinates (s, u)."""
    samples_or_positions, parent_res = _unwrap_transport_tracks(
        samples_or_positions, track_id=track_id, require_single_track=False
    )
    det_contour_map: dict[str, NDArray[np.float64]] = {}
    if parent_res is not None and contours_m is None:
        for d in _get_field(parent_res, "detections", default=()) or ():
            did = _get_field(d, "detection_id")
            c_uv = _get_field(d, "contour_uv_m", "contour_m", "contour")
            if did is not None and c_uv is not None:
                det_contour_map[str(did)] = np.asarray(c_uv, dtype=np.float64)

    sample_track_ids: list[str] = []
    if isinstance(samples_or_positions, np.ndarray) and samples_or_positions.ndim == 2:
        coords = np.asarray(samples_or_positions, dtype=np.float64)
        if coords.shape[1] != 2:
            raise ValueError("Positions array must have shape (N, 2)")
        n = len(coords)
        t_arr = np.asarray(times_s, dtype=np.float64) if times_s is not None else None
        v_arr = (
            np.asarray(velocities_m_s, dtype=np.float64)
            if velocities_m_s is not None
            else None
        )
        cnt_list = list(contours_m) if contours_m is not None else None
    else:
        seq = list(samples_or_positions)
        n = len(seq)
        coords = np.empty((n, 2), dtype=np.float64)
        t_extracted: list[float] = []
        v_extracted: list[tuple[float, float] | None] = []
        cnt_extracted: list[NDArray[np.float64] | None] = []
        for item in seq:
            pt = _get_field(item, "unwrapped_m", "center_m", "centre_m", "wrapped_m")
            if pt is not None:
                coords[len(t_extracted) if t_extracted else 0] = (float(pt[0]), float(pt[1]))
            t_val = _get_field(item, "time_s", "source_time_s")
            t_extracted.append(float(t_val) if t_val is not None else float("nan"))
            vel = _get_field(item, "velocity_m_s")
            if vel is not None:
                v_extracted.append((float(vel[0]), float(vel[1])))
            else:
                vx = _get_field(item, "vx_m_s")
                vy = _get_field(item, "vy_m_s")
                v_extracted.append(
                    (float(vx), float(vy)) if (vx is not None and vy is not None) else None
                )
            cnt = _get_field(item, "contour_m", "contour_uv_m", "contour")
            if cnt is None and det_contour_map:
                did = _get_field(item, "detection_id")
                if did is not None and str(did) in det_contour_map:
                    cnt = det_contour_map[str(did)]
            cnt_extracted.append(np.asarray(cnt, dtype=np.float64) if cnt is not None else None)
            sample_track_ids.append(str(_get_field(item, "track_id", default="__single__")))
        # Re-fill coords cleanly by index
        for idx, item in enumerate(seq):
            pt = _get_field(item, "unwrapped_m", "center_m", "centre_m", "wrapped_m")
            if pt is not None:
                coords[idx] = (float(pt[0]), float(pt[1]))
            elif isinstance(item, Sequence) and len(item) == 2:
                coords[idx] = (float(item[0]), float(item[1]))
            else:
                coords[idx] = (float(_get_field(item, "x_m")), float(_get_field(item, "y_m")))

        t_arr = (
            np.asarray(times_s, dtype=np.float64)
            if times_s is not None
            else (
                np.asarray(t_extracted, dtype=np.float64)
                if any(math.isfinite(tv) for tv in t_extracted)
                else None
            )
        )
        if velocities_m_s is not None:
            v_arr = np.asarray(velocities_m_s, dtype=np.float64)
        elif any(v is not None for v in v_extracted):
            v_arr = np.array(
                [v if v is not None else (np.nan, np.nan) for v in v_extracted],
                dtype=np.float64,
            )
        else:
            v_arr = None
        cnt_list = (
            list(contours_m)
            if contours_m is not None
            else (cnt_extracted if any(c is not None for c in cnt_extracted) else None)
        )

    if v_arr is None:
        v_arr = np.full((n, 2), np.nan, dtype=np.float64)
        if t_arr is not None and n >= 2:
            unique_tids = set(sample_track_ids) if sample_track_ids else {"__single__"}
            if len(unique_tids) <= 1:
                dt = np.diff(t_arr)
                if np.any(dt <= 0.0):
                    raise ValueError("times_s must be strictly increasing")
                v_arr[1:] = np.diff(coords, axis=0) / dt[:, None]
            else:
                for tid in unique_tids:
                    rows = [idx for idx, st in enumerate(sample_track_ids) if st == tid]
                    if len(rows) >= 2:
                        t_sub = t_arr[rows]
                        order_t = np.argsort(t_sub)
                        sorted_rows = [rows[int(o)] for o in order_t]
                        dt_sub = np.diff(t_arr[sorted_rows])
                        valid_dt = dt_sub > 0.0
                        for k_sub in np.flatnonzero(valid_dt):
                            r_prev = sorted_rows[int(k_sub)]
                            r_curr = sorted_rows[int(k_sub) + 1]
                            v_arr[r_curr] = (coords[r_curr] - coords[r_prev]) / float(dt_sub[int(k_sub)])

    if isinstance(waveguide, WaveguideJunction):
        branch_names = list(waveguide.branches.keys())
        branch_projs = [
            _project_single_branch(coords, waveguide.branches[bname], cnt_list)
            for bname in branch_names
        ]
        # Rank branches at each sample by |u| when s lies inside branch [0, L], else Euclidean distance to endpoint
        dist_matrix = np.empty((len(branch_names), n), dtype=np.float64)
        inside_matrix = np.zeros((len(branch_names), n), dtype=np.bool_)
        for ib, bname in enumerate(branch_names):
            b_wg = waveguide.branches[bname]
            s_b, u_b, _, _, _, w_b, _, _ = branch_projs[ib]
            b_len = b_wg.length_m
            s_excess = np.maximum(0.0, -s_b) + np.maximum(0.0, s_b - b_len)
            dist_matrix[ib] = np.hypot(u_b, s_excess)
            inside_matrix[ib] = (s_b >= -0.5 * w_b) & (s_b <= b_len + 0.5 * w_b) & (
                np.abs(u_b) <= 0.5 * w_b
            )

        order = np.argsort(dist_matrix, axis=0)
        best_idx = order[0]
        second_idx = order[1]
        best_d = dist_matrix[best_idx, np.arange(n)]
        second_d = dist_matrix[second_idx, np.arange(n)]
        both_inside = np.sum(inside_matrix, axis=0) >= 2
        ambiguous = both_inside | ((second_d - best_d) <= waveguide.ambiguity_tolerance_m)

        s = np.empty(n, dtype=np.float64)
        u = np.empty(n, dtype=np.float64)
        tangents = np.empty((n, 2), dtype=np.float64)
        normals = np.empty((n, 2), dtype=np.float64)
        kappa = np.empty(n, dtype=np.float64)
        w_loc = np.empty(n, dtype=np.float64)
        center_clear = np.empty(n, dtype=np.float64)
        contour_clear = np.empty(n, dtype=np.float64)
        selected_ids: list[str] = []
        reasons: list[str] = []

        for i in range(n):
            b_win = int(best_idx[i])
            selected_ids.append(branch_names[b_win])
            reasons.append("ambiguous_projection" if ambiguous[i] else "ok")
            s[i] = branch_projs[b_win][0][i]
            u[i] = branch_projs[b_win][1][i]
            tangents[i] = branch_projs[b_win][2][i]
            normals[i] = branch_projs[b_win][3][i]
            kappa[i] = branch_projs[b_win][4][i]
            w_loc[i] = branch_projs[b_win][5][i]
            center_clear[i] = branch_projs[b_win][6][i]
            contour_clear[i] = branch_projs[b_win][7][i]
    else:
        s, u, tangents, normals, kappa, w_loc, center_clear, contour_clear = (
            _project_single_branch(coords, waveguide, cnt_list)
        )
        ambiguous = np.zeros(n, dtype=np.bool_)
        selected_ids = ["main"] * n
        reasons = ["edge_clipped" if center_clear[i] < 0.0 else "ok" for i in range(n)]

    metric_scale = 1.0 - kappa * u
    v_tan = np.sum(v_arr * tangents, axis=1)
    v_norm = np.sum(v_arr * normals, axis=1)
    ds_dt = np.divide(
        v_tan,
        metric_scale,
        out=np.full(n, np.nan, dtype=np.float64),
        where=np.abs(metric_scale) > 1.0e-12,
    )

    return WaveguideProjectionResult(
        times_s=t_arr,
        x_m=coords[:, 0].copy(),
        y_m=coords[:, 1].copy(),
        vx_m_s=v_arr[:, 0].copy(),
        vy_m_s=v_arr[:, 1].copy(),
        s_m=s,
        u_m=u,
        curvature_per_m=kappa,
        metric_scale_factor=metric_scale,
        ds_dt_m_s=ds_dt,
        v_tangent_m_s=v_tan,
        v_normal_m_s=v_norm,
        local_width_m=w_loc,
        center_edge_clearance_m=center_clear,
        contour_edge_clearance_m=contour_clear,
        projection_ambiguous=ambiguous,
        selected_branch_ids=tuple(selected_ids),
        reason_codes=tuple(reasons),
    )


@dataclass(frozen=True)
class PulseTransportWindowResult:
    """Pulse, post-pulse relaxation, and steady-motion transport observables."""

    pulse_start_s: float
    pulse_end_s: float
    pre_pulse_indices: tuple[int, int] | None
    pulse_indices: tuple[int, int] | None
    steady_indices: tuple[int, int] | None
    relaxation_indices: tuple[int, int] | None
    start_delay_s: float | None
    post_off_displacement_m: float | None
    transit_time_s: float | None
    steady_velocity_m_s: float | None
    relative_velocity: float | None
    is_stopped_at_end: bool


def analyze_pulse_transport_windows(
    *,
    times_s: Sequence[float] | NDArray[np.floating],
    s_m: Sequence[float] | NDArray[np.floating],
    u_m: Sequence[float] | NDArray[np.floating] | None = None,
    pulse_start_s: float,
    pulse_end_s: float,
    motion_threshold_m: float = 1.0e-9,
    stop_speed_threshold_m_s: float = 0.25,
    transit_gate_s_m: tuple[float, float] | None = None,
    reference_speed_m_s: float | None = None,
) -> PulseTransportWindowResult:
    """Partition trajectory into pre-pulse, pulse/steady, and post-pulse relaxation windows."""
    if pulse_end_s <= pulse_start_s:
        raise ValueError("pulse_end_s must be strictly greater than pulse_start_s")
    t = np.asarray(times_s, dtype=np.float64)
    s = np.asarray(s_m, dtype=np.float64)
    if t.ndim != 1 or s.shape != t.shape or t.size < 3:
        raise ValueError("times_s and s_m must be matching 1D arrays with at least 3 samples")
    if np.any(np.diff(t) <= 0.0):
        raise ValueError("times_s must be strictly increasing")
    _ = u_m

    pre_idx = np.flatnonzero(t <= pulse_start_s)
    pulse_idx = np.flatnonzero((t >= pulse_start_s) & (t <= pulse_end_s))
    relax_idx = np.flatnonzero(t >= pulse_end_s)

    pre_span = (int(pre_idx[0]), int(pre_idx[-1])) if pre_idx.size else None
    pulse_span = (int(pulse_idx[0]), int(pulse_idx[-1])) if pulse_idx.size else None
    relax_span = (int(relax_idx[0]), int(relax_idx[-1])) if relax_idx.size else None

    s_at_start = float(np.interp(pulse_start_s, t, s))
    s_at_end = float(np.interp(pulse_end_s, t, s))

    start_delay: float | None = None
    steady_span: tuple[int, int] | None = None
    steady_vel: float | None = None
    if pulse_idx.size >= 2:
        disp_in_pulse = np.abs(s[pulse_idx] - s_at_start)
        moved = np.flatnonzero(disp_in_pulse >= motion_threshold_m)
        if moved.size:
            first_moved_global = int(pulse_idx[int(moved[0])])
            start_delay = float(t[first_moved_global] - pulse_start_s)
            steady_candidates = pulse_idx[int(moved[0]) :]
            if steady_candidates.size >= 2:
                steady_span = (int(steady_candidates[0]), int(steady_candidates[-1]))
                slope, _ = np.polyfit(t[steady_candidates], s[steady_candidates], 1)
                steady_vel = float(slope)

    post_off_disp = float(s[-1] - s_at_end) if relax_idx.size >= 2 else None

    transit_time: float | None = None
    if transit_gate_s_m is not None:
        s_a, s_b = float(transit_gate_s_m[0]), float(transit_gate_s_m[1])
        # Linear crossing interpolation for s_a and s_b
        def _first_crossing_time(target_s: float) -> float | None:
            for k in range(len(s) - 1):
                if (s[k] - target_s) * (s[k + 1] - target_s) <= 0.0 and s[k + 1] != s[k]:
                    frac = (target_s - s[k]) / (s[k + 1] - s[k])
                    return float(t[k] + frac * (t[k + 1] - t[k]))
            return None

        ta = _first_crossing_time(s_a)
        tb = _first_crossing_time(s_b)
        if ta is not None and tb is not None and tb >= ta:
            transit_time = tb - ta

    rel_vel = (
        steady_vel / float(reference_speed_m_s)
        if (steady_vel is not None and reference_speed_m_s not in (None, 0.0))
        else None
    )

    tail_speed = abs(float((s[-1] - s[-2]) / (t[-1] - t[-2])))
    is_stopped = tail_speed <= stop_speed_threshold_m_s

    return PulseTransportWindowResult(
        pulse_start_s=pulse_start_s,
        pulse_end_s=pulse_end_s,
        pre_pulse_indices=pre_span,
        pulse_indices=pulse_span,
        steady_indices=steady_span,
        relaxation_indices=relax_span,
        start_delay_s=start_delay,
        post_off_displacement_m=post_off_disp,
        transit_time_s=transit_time,
        steady_velocity_m_s=steady_vel,
        relative_velocity=rel_vel,
        is_stopped_at_end=is_stopped,
    )


@dataclass(frozen=True)
class SweepTransportCase:
    """One case in a drive-amplitude sweep sharing a fixed observation protocol."""

    drive_value: float
    observation_duration_s: float
    net_displacement_m: float
    steady_speed_m_s: float = 0.0


@dataclass(frozen=True)
class DepinningIntervalResult:
    """Depinning interval reported between adjacent pinned and depinned sweep runs."""

    status: Literal["bracketed", "all_pinned", "all_depinned", "non_monotonic"]
    lower_pinned_drive: float | None
    upper_depinned_drive: float | None
    observation_duration_s: float
    pinned_flags: tuple[bool, ...]
    sorted_drives: tuple[float, ...]


def estimate_depinning_interval(
    cases: Sequence[SweepTransportCase],
    *,
    displacement_threshold_m: float = 4.0e-9,
    min_steady_speed_m_s: float = 0.5,
    protocol_rel_tol: float = 1.0e-3,
) -> DepinningIntervalResult:
    """Bracket the depinning interval across a sweep with a constant observation window."""
    if len(cases) < 2:
        raise ValueError("estimate_depinning_interval requires at least 2 sweep cases")
    ref_dur = float(cases[0].observation_duration_s)
    if ref_dur <= 0.0:
        raise ValueError("observation_duration_s must be positive")
    for c in cases[1:]:
        if abs(float(c.observation_duration_s) - ref_dur) > protocol_rel_tol * ref_dur:
            raise ValueError(
                "All sweep cases must share the same observation_duration_s protocol "
                "to report a valid depinning interval."
            )

    ordered = sorted(cases, key=lambda c: abs(c.drive_value))
    # Slow steady motion that exceeds displacement_threshold_m is NOT pinned!
    depinned = [
        (abs(c.net_displacement_m) >= displacement_threshold_m)
        or (abs(c.steady_speed_m_s) >= min_steady_speed_m_s)
        for c in ordered
    ]
    pinned = tuple(not d for d in depinned)
    drives = tuple(float(c.drive_value) for c in ordered)

    if all(pinned):
        return DepinningIntervalResult("all_pinned", drives[-1], None, ref_dur, pinned, drives)
    if not any(pinned):
        return DepinningIntervalResult("all_depinned", None, drives[0], ref_dur, pinned, drives)

    # Check monotonicity of pinned -> depinned transition
    first_depin = depinned.index(True)
    if not all(depinned[first_depin:]):
        return DepinningIntervalResult(
            "non_monotonic",
            drives[first_depin - 1],
            drives[first_depin],
            ref_dur,
            pinned,
            drives,
        )
    return DepinningIntervalResult(
        "bracketed",
        drives[first_depin - 1],
        drives[first_depin],
        ref_dur,
        pinned,
        drives,
    )


@dataclass(frozen=True)
class KinematicAngleResult:
    """Unqualified trajectory kinematic angle relative to a drive axis (distinct from Hall v1)."""

    kinematic_angle_rad: float | None
    kinematic_angle_deg: float | None
    mean_velocity_parallel_m_s: float | None
    mean_velocity_perp_m_s: float | None
    minimum_edge_distance_m: float | None
    edge_confined: bool


def compute_kinematic_angle(
    samples_or_positions: Any,
    *,
    track_id: str | None = None,
    times_s: Sequence[float] | NDArray[np.floating] | None = None,
    drive_axis: tuple[float, float] = (1.0, 0.0),
    edge_distance_threshold_m: float = MIN_EDGE_DISTANCE_M,
) -> KinematicAngleResult:
    """Compute geometric trajectory angle relative to ``drive_axis`` without intrinsic Hall promotion."""
    samples_or_positions, parent_res = _unwrap_transport_tracks(
        samples_or_positions, track_id=track_id, require_single_track=True
    )
    ax = np.asarray(drive_axis, dtype=np.float64)
    norm_ax = float(np.linalg.norm(ax))
    if norm_ax <= 0.0:
        raise ValueError("drive_axis must be non-zero")
    e_par = ax / norm_ax
    e_perp = np.array([-e_par[1], e_par[0]], dtype=np.float64)

    if isinstance(samples_or_positions, np.ndarray):
        pts = np.asarray(samples_or_positions, dtype=np.float64)
        t_arr = (
            np.asarray(times_s, dtype=np.float64)
            if times_s is not None
            else np.arange(len(pts), dtype=np.float64)
        )
        min_edge: float | None = None
    else:
        seq = list(samples_or_positions)
        pts = np.array(
            [
                _get_field(s, "unwrapped_m", "centre_m", "center_m", "wrapped_m")[:2]
                for s in seq
            ],
            dtype=np.float64,
        )
        t_arr = (
            np.asarray(times_s, dtype=np.float64)
            if times_s is not None
            else np.array([float(_get_field(s, "time_s", "source_time_s")) for s in seq])
        )
        edges = [
            float(ed)
            for s in seq
            if (ed := _get_field(s, "minimum_edge_distance_m", "edge_distance_m")) is not None
        ]
        if not edges and parent_res is not None and len(pts) > 0:
            sup = _get_field(parent_res, "support")
            if sup is not None:
                edges = [_support_edge_distance_m((float(p[0]), float(p[1])), sup) for p in pts]
        min_edge = min(edges) if edges else None

    edge_confined = (min_edge is not None) and (min_edge < edge_distance_threshold_m)
    if len(pts) < 2 or float(t_arr[-1] - t_arr[0]) <= 0.0:
        return KinematicAngleResult(None, None, None, None, min_edge, edge_confined)

    slope_x, _ = np.polyfit(t_arr, pts[:, 0], 1)
    slope_y, _ = np.polyfit(t_arr, pts[:, 1], 1)
    v_vec = np.array([float(slope_x), float(slope_y)], dtype=np.float64)
    if float(np.linalg.norm(v_vec)) <= 0.0:
        return KinematicAngleResult(None, None, 0.0, 0.0, min_edge, edge_confined)

    v_par = float(np.dot(v_vec, e_par))
    v_perp = float(np.dot(v_vec, e_perp))
    ang = math.atan2(v_perp, v_par)
    return KinematicAngleResult(
        kinematic_angle_rad=ang,
        kinematic_angle_deg=math.degrees(ang),
        mean_velocity_parallel_m_s=v_par,
        mean_velocity_perp_m_s=v_perp,
        minimum_edge_distance_m=min_edge,
        edge_confined=edge_confined,
    )


@dataclass(frozen=True)
class SkyrmionHallAngleV1Result:
    """Qualified ``skyrmion_hall_angle.v1`` weighted GLS estimator result."""

    time_s: tuple[float, ...]
    x_m: tuple[float, ...]
    y_m: tuple[float, ...]
    q: tuple[float, ...]
    edge_distance_m: tuple[float, ...]
    v_parallel_m_per_s: float | None
    v_perp_m_per_s: float | None
    angle_rad: float | None
    angle_deg: float | None
    angle_variance_rad2: float | None
    velocity_covariance_m2_per_s2: tuple[tuple[float, float], tuple[float, float]] | None
    residuals_m: tuple[tuple[float, float], ...] | None
    accepted_interval: tuple[int, int, int] | None
    mean_signed_current_a_per_m2: float | None
    reduced_chi_square: float | None
    directional_coherence: float | None
    reason_code: SkyrmionHallReasonCode | None
    source: dict[str, Any] | None = None
    provenance: dict[str, Any] | None = None

    def artifact_v1(self) -> dict[str, Any]:
        """Serialize to the stable ``skyrmion_hall_angle.v1`` on-disk schema."""
        interval_dict = (
            {
                "start_index": self.accepted_interval[0],
                "end_index": self.accepted_interval[1],
                "sample_count": self.accepted_interval[2],
            }
            if self.accepted_interval is not None
            else None
        )
        return {
            "schema_version": SKYRMION_HALL_ARTIFACT_SCHEMA_V1,
            "algorithm_version": SKYRMION_HALL_ALGORITHM_VERSION_V1,
            "trajectory": {
                "time_s": list(self.time_s),
                "x_m": list(self.x_m),
                "y_m": list(self.y_m),
                "q": list(self.q),
                "edge_distance_m": list(self.edge_distance_m),
                "source": self.source,
                "provenance": self.provenance,
            },
            "hall_angle": {
                "v_parallel_m_per_s": self.v_parallel_m_per_s,
                "v_perp_m_per_s": self.v_perp_m_per_s,
                "angle_rad": self.angle_rad,
                "angle_deg": self.angle_deg,
                "angle_variance_rad2": self.angle_variance_rad2,
                "velocity_covariance_m2_per_s2": (
                    [list(row) for row in self.velocity_covariance_m2_per_s2]
                    if self.velocity_covariance_m2_per_s2 is not None
                    else None
                ),
                "residuals_m": (
                    [list(r) for r in self.residuals_m] if self.residuals_m is not None else None
                ),
                "accepted_interval": interval_dict,
                "mean_signed_current_a_per_m2": self.mean_signed_current_a_per_m2,
                "reduced_chi_square": self.reduced_chi_square,
                "directional_coherence": self.directional_coherence,
                "provenance": self.provenance,
                "reason_code": self.reason_code,
            },
        }


def _cov_is_spd_2x2(cov: NDArray[np.float64]) -> bool:
    if cov.shape != (2, 2) or not np.all(np.isfinite(cov)):
        return False
    if abs(float(cov[0, 1] - cov[1, 0])) > 1.0e-30:
        return False
    det = float(cov[0, 0] * cov[1, 1] - cov[0, 1] * cov[1, 0])
    return float(cov[0, 0]) > 0.0 and float(cov[1, 1]) > 0.0 and det > 0.0


def _source_is_complete(source: Mapping[str, Any] | Any) -> bool:
    if source is None:
        return False
    required = (
        "magnetization_quantity_id",
        "magnetization_series_id",
        "object_id",
        "geometry_id",
        "grid_or_mesh_id",
        "support_id",
        "topological_charge_method_version",
    )
    for key in required:
        val = _get_field(source, key)
        if not isinstance(val, str) or not val.strip():
            return False
    return True


def _charges_are_stable(charges: NDArray[np.float64]) -> bool:
    sorted_q = np.sort(charges)
    mid = len(sorted_q) // 2
    median_q = (
        0.5 * float(sorted_q[mid - 1] + sorted_q[mid])
        if len(sorted_q) % 2 == 0
        else float(sorted_q[mid])
    )
    if median_q == 0.0:
        return False
    return bool(np.all(np.abs(charges - median_q) <= MAX_RELATIVE_CHARGE_DEVIATION_V1 * abs(median_q)))


def analyze_skyrmion_hall_angle_v1(
    series_or_samples: Any,
    *,
    track_id: str | None = None,
    reverse_transverse_axis: bool = False,
    source: Mapping[str, Any] | None = None,
) -> SkyrmionHallAngleV1Result:
    """Exact Python realization of ``crates/fullmag-api/src/analysis/skyrmion_trajectory.rs``."""
    parent_res: Any | None = None
    if _is_texture_result_v1(series_or_samples):
        unwrapped_samples, parent_res = _unwrap_transport_tracks(
            series_or_samples, track_id=track_id, require_single_track=True
        )
        raw_samples = list(unwrapped_samples)
        rev_flag = reverse_transverse_axis
        if source is not None:
            src_obj: Any = source
        else:
            res_src = _get_field(parent_res, "source")
            res_sup = _get_field(parent_res, "support")
            sid = str(_get_field(res_src, "dataset_id", "source_id", default="") or "")
            oid = str(_get_field(res_sup, "object_id", default="") or "")
            sup_id = str(_get_field(res_sup, "support_id", default="") or "")
            meth = str(_get_field(res_sup, "method_id", default="") or "")
            mesh_id = str(
                _get_field(res_sup, "mesh_revision", "discretization", default="fdm") or "fdm"
            )
            src_obj = {
                "magnetization_quantity_id": "m",
                "magnetization_series_id": sid,
                "object_id": oid,
                "geometry_id": oid,
                "grid_or_mesh_id": mesh_id,
                "support_id": sup_id,
                "topological_charge_method_version": meth,
            }
    elif hasattr(series_or_samples, "samples") or (
        isinstance(series_or_samples, Mapping) and "samples" in series_or_samples
    ):
        raw_samples = list(_get_field(series_or_samples, "samples"))
        rev_flag = bool(_get_field(series_or_samples, "reverse_transverse_axis", default=reverse_transverse_axis))
        src_obj = _get_field(series_or_samples, "source", default=source)
    else:
        raw_samples = list(series_or_samples)
        rev_flag = reverse_transverse_axis
        src_obj = source

    parent_sup = _get_field(parent_res, "support") if parent_res is not None else None
    parent_prov: Any = None
    if parent_res is not None:
        f_sums = _get_field(parent_res, "frame_summaries", default=()) or ()
        if any(_get_field(fs, "time_kind") == "assumed_1ps" for fs in f_sums):
            parent_prov = None  # Fail-closed on synthetic assumed_1ps timestamps
        else:
            raw_p = _get_field(parent_res, "provenance")
            parent_prov = (
                dict(raw_p)
                if raw_p
                else {
                    "analysis_id": str(_get_field(parent_res, "analysis_id", default="v1")),
                    "support_id": str(_get_field(parent_sup, "support_id", default="sup")),
                }
            )

    transverse_sign = -1.0 if rev_flag else 1.0

    times: list[float] = []
    xs: list[float] = []
    ys_raw: list[float] = []
    qs: list[float] = []
    edges: list[float] = []
    currents: list[float] = []
    seqs: list[int] = []
    covs: list[NDArray[np.float64]] = []
    provs: list[Any] = []

    parse_failed = False
    for idx, s in enumerate(raw_samples):
        try:
            seq_val = _get_field(s, "accepted_sequence", "sequence", default=idx)
            seqs.append(int(seq_val))
            t_val = float(_get_field(s, "time_s", "source_time_s"))
            pt = _get_field(s, "centre_m", "unwrapped_m", "center_m")
            cx, cy = float(pt[0]), float(pt[1])
            q_val = float(_get_field(s, "topological_charge", "q_local", "q"))
            ed_raw = _get_field(s, "minimum_edge_distance_m", "edge_distance_m")
            if ed_raw is not None:
                ed_val = float(ed_raw)
            elif parent_sup is not None:
                w_pt = _get_field(s, "wrapped_m", "unwrapped_m", "center_m", default=(cx, cy))
                ed_val = _support_edge_distance_m((float(w_pt[0]), float(w_pt[1])), parent_sup)
            else:
                ed_val = float("nan")
            j_val = float(_get_field(s, "signed_current_a_per_m2", default=0.0))
            cov_raw = _get_field(s, "centre_covariance_m2", "center_covariance_m2")
            cov_arr = np.asarray(cov_raw, dtype=np.float64) if cov_raw is not None else np.zeros((0, 0))
            prov_val = _get_field(s, "provenance", default=parent_prov)
        except (TypeError, ValueError, IndexError):
            parse_failed = True
            break
        times.append(t_val)
        xs.append(cx)
        ys_raw.append(cy)
        qs.append(q_val)
        edges.append(ed_val)
        currents.append(j_val)
        covs.append(cov_arr)
        provs.append(prov_val)

    ys_pub = tuple(y * transverse_sign for y in ys_raw)
    src_dict = dict(src_obj) if isinstance(src_obj, Mapping) else None
    first_prov = provs[0] if provs else None
    prov_dict = dict(first_prov) if isinstance(first_prov, Mapping) else first_prov

    def _unavailable(code: SkyrmionHallReasonCode) -> SkyrmionHallAngleV1Result:
        return SkyrmionHallAngleV1Result(
            time_s=tuple(times),
            x_m=tuple(xs),
            y_m=ys_pub,
            q=tuple(qs),
            edge_distance_m=tuple(edges),
            v_parallel_m_per_s=None,
            v_perp_m_per_s=None,
            angle_rad=None,
            angle_deg=None,
            angle_variance_rad2=None,
            velocity_covariance_m2_per_s2=None,
            residuals_m=None,
            accepted_interval=None,
            mean_signed_current_a_per_m2=None,
            reduced_chi_square=None,
            directional_coherence=None,
            reason_code=code,
            source=src_dict,
            provenance=prov_dict,
        )

    if parse_failed or not raw_samples or not _source_is_complete(src_obj):
        return _unavailable("topology_lost")

    q0_sign = math.copysign(1.0, qs[0]) if qs[0] != 0.0 else 0.0
    for i in range(len(raw_samples)):
        if i > 0 and (seqs[i - 1] >= seqs[i] or times[i - 1] >= times[i]):
            return _unavailable("topology_lost")
        if not (
            math.isfinite(times[i])
            and math.isfinite(xs[i])
            and math.isfinite(ys_raw[i])
            and math.isfinite(qs[i])
            and abs(qs[i]) >= MIN_ABS_TOPOLOGICAL_CHARGE_V1
            and math.copysign(1.0, qs[i]) == q0_sign
            and math.isfinite(edges[i])
            and edges[i] >= 0.0
            and math.isfinite(currents[i])
            and _cov_is_spd_2x2(covs[i])
            and provs[i] == first_prov
            and first_prov is not None
        ):
            return _unavailable("topology_lost")

    if any(ed < MIN_EDGE_DISTANCE_M for ed in edges):
        return _unavailable("edge_contaminated")

    n_total = len(raw_samples)
    if n_total < MIN_WINDOW_SAMPLES_V1:
        return _unavailable("insufficient_samples")

    t_np = np.asarray(times, dtype=np.float64)
    c_np = np.column_stack([xs, ys_raw])
    q_np = np.asarray(qs, dtype=np.float64)
    j_np = np.asarray(currents, dtype=np.float64)

    step_disp = np.linalg.norm(np.diff(c_np, axis=0), axis=1)
    step_dt = np.diff(t_np)
    step_speeds = step_disp / step_dt
    motion_exists = bool(
        np.any((step_disp >= MIN_DISPLACEMENT_M) & (step_speeds >= MIN_MEAN_SPEED_M_PER_S))
        or float(np.linalg.norm(c_np[-1] - c_np[0])) >= MIN_DISPLACEMENT_M
    )

    best_fit: dict[str, Any] | None = None

    for start_idx in range(n_total):
        for end_idx in range(start_idx + MIN_WINDOW_SAMPLES_V1 - 1, n_total):
            sl = slice(start_idx, end_idx + 1)
            t_w = t_np[sl]
            dur = float(t_w[-1] - t_w[0])
            if dur < MIN_WINDOW_DURATION_S or not _charges_are_stable(q_np[sl]):
                continue
            sp_w = step_speeds[start_idx:end_idx]
            mean_sp = float(np.mean(sp_w))
            speed_cv = math.sqrt(float(np.mean((sp_w - mean_sp) ** 2))) / max(
                mean_sp, MIN_MEAN_SPEED_M_PER_S
            )
            net_disp = float(np.linalg.norm(c_np[end_idx] - c_np[start_idx]))
            if (
                net_disp < MIN_DISPLACEMENT_M
                or mean_sp < MIN_MEAN_SPEED_M_PER_S
                or speed_cv > MAX_SPEED_CV_V1
            ):
                continue

            # Coupled 2D weighted GLS regression matching skyrmion_trajectory.rs::fit
            normal = np.zeros((4, 4), dtype=np.float64)
            rhs = np.zeros(4, dtype=np.float64)
            inv_covs: list[NDArray[np.float64]] = []
            singular = False
            for k in range(start_idx, end_idx + 1):
                rep_cov = covs[k].copy()
                rep_cov[0, 1] *= transverse_sign
                rep_cov[1, 0] *= transverse_sign
                det = float(rep_cov[0, 0] * rep_cov[1, 1] - rep_cov[0, 1] * rep_cov[1, 0])
                if det <= 0.0:
                    singular = True
                    break
                inv_c = np.array(
                    [
                        [rep_cov[1, 1] / det, -rep_cov[0, 1] / det],
                        [-rep_cov[1, 0] / det, rep_cov[0, 0] / det],
                    ],
                    dtype=np.float64,
                )
                inv_covs.append(inv_c)
                tk = float(t_np[k])
                design = np.array([[1.0, 0.0, tk, 0.0], [0.0, 1.0, 0.0, tk]], dtype=np.float64)
                obs = np.array([c_np[k, 0], c_np[k, 1] * transverse_sign], dtype=np.float64)
                normal += design.T @ inv_c @ design
                rhs += design.T @ (inv_c @ obs)
            if singular:
                continue

            try:
                param_cov = np.linalg.inv(normal)
            except np.linalg.LinAlgError:
                continue
            if not np.all(np.isfinite(param_cov)):
                continue

            params = param_cov @ rhs
            icx, icy, vx_fit, vy_fit = (float(params[0]), float(params[1]), float(params[2]), float(params[3]))
            speed_sq = vx_fit * vx_fit + vy_fit * vy_fit
            if speed_sq <= 0.0:
                continue

            residuals_list: list[tuple[float, float]] = []
            norm_res_sum = 0.0
            for offset, k in enumerate(range(start_idx, end_idx + 1)):
                rx = float(c_np[k, 0] - (icx + vx_fit * t_np[k]))
                ry = float(c_np[k, 1] * transverse_sign - (icy + vy_fit * t_np[k]))
                residuals_list.append((rx, ry))
                inv_c = inv_covs[offset]
                norm_res_sum += rx * (inv_c[0, 0] * rx + inv_c[0, 1] * ry) + ry * (
                    inv_c[1, 0] * rx + inv_c[1, 1] * ry
                )

            dof = float((end_idx - start_idx + 1) - 2)
            red_chi2 = norm_res_sum / (2.0 * dof)
            if not math.isfinite(red_chi2) or red_chi2 > MAX_REDUCED_CHI_SQUARE_V1:
                continue

            speed_fit = math.hypot(vx_fit, vy_fit)
            dir_x, dir_y = vx_fit / speed_fit, vy_fit / speed_fit
            deltas_x = np.diff(c_np[sl, 0])
            deltas_y = np.diff(c_np[sl, 1]) * transverse_sign
            total_dist = float(np.sum(np.hypot(deltas_x, deltas_y)))
            if total_dist <= 0.0:
                continue
            coh = float(np.sum(deltas_x * dir_x + deltas_y * dir_y)) / total_dist
            if coh < MIN_DIRECTIONAL_COHERENCE_V1:
                continue

            vel_cov = (
                (float(param_cov[2, 2]), float(param_cov[2, 3])),
                (float(param_cov[3, 2]), float(param_cov[3, 3])),
            )
            ang_var = (
                vy_fit * vy_fit * vel_cov[0][0]
                + vx_fit * vx_fit * vel_cov[1][1]
                - 2.0 * vx_fit * vy_fit * vel_cov[0][1]
            ) / (speed_sq * speed_sq)

            replace = best_fit is None or (
                dur > best_fit["duration_s"]
                or (
                    dur == best_fit["duration_s"]
                    and (start_idx, end_idx) < (best_fit["start_idx"], best_fit["end_idx"])
                )
            )
            if replace:
                best_fit = {
                    "start_idx": start_idx,
                    "end_idx": end_idx,
                    "duration_s": dur,
                    "vx": vx_fit,
                    "vy": vy_fit,
                    "vel_cov": vel_cov,
                    "residuals": tuple(residuals_list),
                    "angle_rad": math.atan2(vy_fit, vx_fit),
                    "angle_var": ang_var,
                    "mean_j": float(np.mean(j_np[sl])),
                    "red_chi2": red_chi2,
                    "coherence": coh,
                }

    if best_fit is None:
        return _unavailable("no_stationary_window" if motion_exists else "no_motion")

    s_i, e_i = int(best_fit["start_idx"]), int(best_fit["end_idx"])
    return SkyrmionHallAngleV1Result(
        time_s=tuple(times),
        x_m=tuple(xs),
        y_m=ys_pub,
        q=tuple(qs),
        edge_distance_m=tuple(edges),
        v_parallel_m_per_s=best_fit["vx"],
        v_perp_m_per_s=best_fit["vy"],
        angle_rad=best_fit["angle_rad"],
        angle_deg=best_fit["angle_rad"] * 180.0 / math.pi,
        angle_variance_rad2=best_fit["angle_var"],
        velocity_covariance_m2_per_s2=best_fit["vel_cov"],
        residuals_m=best_fit["residuals"],
        accepted_interval=(s_i, e_i, e_i - s_i + 1),
        mean_signed_current_a_per_m2=best_fit["mean_j"],
        reduced_chi_square=best_fit["red_chi2"],
        directional_coherence=best_fit["coherence"],
        reason_code=None,
        source=src_dict,
        provenance=prov_dict,
    )
