"""Berg-Lüscher oriented triangle solid-angle density, boundary qualification, and phase winding."""

from __future__ import annotations

from dataclasses import dataclass
import math
from typing import Sequence

import numpy as np
from numpy.typing import NDArray

from .models import TextureSupportV1
from .support import SupportTriangulation

MIN_VECTOR_NORM: float = 1.0e-12
EXCEPTION_EPSILON: float = 1.0e-14
ANTIPODAL_ANGLE_EPSILON_RAD: float = 1.0e-8
UNDER_RESOLVED_EDGE_ANGLE_RAD: float = math.pi / 2.0


@dataclass(frozen=True)
class OrientedChargeQuality:
    """Exact Python counterpart of ``topological_charge.rs::OrientedChargeQuality``."""

    total_vertex_count: int
    valid_vertex_count: int
    total_triangle_count: int
    valid_triangle_count: int
    invalid_triangle_count: int
    exceptional_triangle_count: int
    max_edge_angle_rad: float
    min_abs_solid_angle_denominator: float
    under_resolved: bool


@dataclass(frozen=True)
class OrientedChargeResult:
    """Exact Python counterpart of ``topological_charge.rs::OrientedChargeResult``."""

    charge: float | None
    triangle_charges: NDArray[np.float64]
    triangle_under_resolved: NDArray[np.bool_]
    triangle_valid: NDArray[np.bool_]
    triangle_exceptional: NDArray[np.bool_]
    quality: OrientedChargeQuality


@dataclass(frozen=True)
class BoundaryQualification:
    """Boundary uniformity check matching ``0940`` §3.3 (10-degree geodesic deviation gate)."""

    mean_direction_uvn: tuple[float, float, float] | None
    max_deviation_rad: float | None
    in_plane_coherence: float
    is_uniform: bool


@dataclass(frozen=True)
class LoopWindingResult:
    """Azimuthal phase winding ``W``, helicity ``gamma_hel``, and circulation ``C`` around a core."""

    winding: int | None
    winding_raw: float | None
    helicity_rad: float | None
    circulation: int | None
    circulation_raw: float
    is_stable_across_radii: bool


def normalize_unit_vectors(
    vectors: NDArray[np.floating],
) -> tuple[NDArray[np.float64], NDArray[np.bool_]]:
    """Normalize 3-vectors with ``0940`` §3.1 overflow/underflow-safe scaled Euclidean norm.

    Returns ``(unit_vectors, valid_mask)`` where invalid entries (non-finite or norm <= 1e-12)
    are zeroed and marked ``False`` in ``valid_mask``.
    """
    if np.iscomplexobj(vectors):
        arr = np.zeros(vectors.shape, dtype=np.float64)
        return arr, np.zeros(vectors.shape[:-1], dtype=bool)
    arr = np.asarray(vectors, dtype=np.float64)
    if arr.ndim < 1 or arr.shape[-1] != 3:
        raise ValueError(f"Expected trailing dimension of size 3, got shape {arr.shape}")

    orig_shape = arr.shape
    flat = arr.reshape((-1, 3))
    finite = np.all(np.isfinite(flat), axis=-1)
    scale = np.max(np.where(finite[:, None], np.abs(flat), 0.0), axis=-1)
    nonzero = finite & (scale > 0.0)

    unit_flat = np.zeros_like(flat, dtype=np.float64)
    valid_flat = np.zeros(len(flat), dtype=bool)
    if np.any(nonzero):
        scaled = flat[nonzero] / scale[nonzero, None]
        snorm = np.sqrt(np.einsum("ij,ij->i", scaled, scaled))
        good = np.isfinite(snorm) & (scale[nonzero] > MIN_VECTOR_NORM / np.maximum(snorm, 1.0e-30))
        if np.any(good):
            nz_idx = np.flatnonzero(nonzero)
            good_idx = nz_idx[good]
            unit_flat[good_idx] = scaled[good] / snorm[good, None]
            valid_flat[good_idx] = True
    return unit_flat.reshape(orig_shape), valid_flat.reshape(orig_shape[:-1])


def project_world_vectors_to_uvn(
    vectors_world: NDArray[np.float64],
    support: TextureSupportV1,
) -> NDArray[np.float64]:
    """Project world ``(m_x, m_y, m_z)`` vectors onto canonical ``(m_u, m_v, m_n)`` support axes."""
    basis = np.array(
        [support.u_axis, support.v_axis, support.normal_axis],
        dtype=np.float64,
    )  # (3, 3) rows are e_u, e_v, e_n
    return np.einsum("...j,ij->...i", vectors_world, basis)


def _neumaier_sum(values: NDArray[np.float64]) -> float:
    return math.fsum(float(v) for v in values.flat)


def compute_oriented_charge(
    samples: NDArray[np.floating],
    triangles: NDArray[np.integer] | Sequence[Sequence[int]],
    *,
    strict: bool = False,
    active_vertex_mask: NDArray[np.bool_] | None = None,
) -> OrientedChargeResult:
    """Compute Berg-Lüscher signed solid-angle charge ``dQ_k = Omega_k / (4*pi)`` matching ``0940`` §3.1.

    When ``strict=True``, raises ``ValueError`` on any invalid active vertex or exceptional/antipodal
    triangle (exact behavior of Rust ``compute_oriented_charge``). When ``strict=False``, records
    per-triangle validity and returns ``charge=None`` if any active vertex or triangle is invalid.
    """
    tris = np.asarray(triangles, dtype=np.int64)
    if tris.ndim != 2 or tris.shape[1] != 3 or len(tris) == 0:
        raise ValueError("triangles must be a non-empty array of shape (N_tri, 3)")

    raw_samples = np.asarray(samples, dtype=np.float64)
    if raw_samples.ndim != 2 or raw_samples.shape[1] != 3:
        raise ValueError(f"samples must have shape (N_vert, 3), got {raw_samples.shape}")
    if np.any(tris < 0) or np.any(tris >= len(raw_samples)):
        raise ValueError("triangle vertex index out of bounds")

    unit, valid_verts = normalize_unit_vectors(raw_samples)
    if active_vertex_mask is not None:
        act_mask = np.asarray(active_vertex_mask, dtype=bool).ravel()
        if len(act_mask) != len(raw_samples):
            raise ValueError("active_vertex_mask length must match samples")
        total_v = int(np.sum(act_mask))
        valid_v = int(np.sum(valid_verts & act_mask))
        all_active_verts_ok = bool(np.all(valid_verts[act_mask]))
    else:
        act_mask = None
        total_v = len(raw_samples)
        valid_v = int(np.sum(valid_verts))
        all_active_verts_ok = valid_v == total_v

    total_t = len(tris)

    tri_vert_valid = (
        valid_verts[tris[:, 0]] & valid_verts[tris[:, 1]] & valid_verts[tris[:, 2]]
    )
    if strict and not all_active_verts_ok:
        bad_candidates = (~valid_verts) if act_mask is None else ((~valid_verts) & act_mask)
        bad_idx = int(np.flatnonzero(bad_candidates)[0])
        raise ValueError(f"Invalid magnetization sample at vertex {bad_idx}")

    a = unit[tris[:, 0]]
    b = unit[tris[:, 1]]
    c = unit[tris[:, 2]]

    ab = np.einsum("ij,ij->i", a, b)
    bc = np.einsum("ij,ij->i", b, c)
    ca = np.einsum("ij,ij->i", c, a)

    ang_ab = np.arccos(np.clip(ab, -1.0, 1.0))
    ang_bc = np.arccos(np.clip(bc, -1.0, 1.0))
    ang_ca = np.arccos(np.clip(ca, -1.0, 1.0))
    tri_max_ang = np.maximum(ang_ab, np.maximum(ang_bc, ang_ca))

    numerator = np.einsum("ij,ij->i", a, np.cross(b, c))
    denominator = 1.0 + ab + bc + ca

    antipodal = (
        (math.pi - ang_ab <= ANTIPODAL_ANGLE_EPSILON_RAD)
        | (math.pi - ang_bc <= ANTIPODAL_ANGLE_EPSILON_RAD)
        | (math.pi - ang_ca <= ANTIPODAL_ANGLE_EPSILON_RAD)
    )
    zero_over_zero = (np.abs(numerator) <= EXCEPTION_EPSILON) & (
        np.abs(denominator) <= EXCEPTION_EPSILON
    )
    tri_exceptional = tri_vert_valid & (antipodal | zero_over_zero)
    tri_valid = tri_vert_valid & (~tri_exceptional)

    if strict and np.any(tri_exceptional):
        bad_t = int(np.flatnonzero(tri_exceptional)[0])
        raise ValueError(f"Exceptional/antipodal spherical triangle at index {bad_t}")

    tri_charges = np.zeros(total_t, dtype=np.float64)
    if np.any(tri_valid):
        omega = 2.0 * np.arctan2(numerator[tri_valid], denominator[tri_valid])
        tri_charges[tri_valid] = omega / (4.0 * math.pi)

    tri_under_resolved = tri_valid & (tri_max_ang >= UNDER_RESOLVED_EDGE_ANGLE_RAD)
    max_edge_ang = float(np.max(tri_max_ang[tri_valid])) if np.any(tri_valid) else 0.0
    min_abs_denom = (
        float(np.min(np.abs(denominator[tri_valid]))) if np.any(tri_valid) else float("inf")
    )

    all_ok = (valid_v == total_v) and bool(np.all(tri_valid))
    total_charge: float | None = None
    if all_ok:
        # Sum 2*atan2 first and divide by 4*pi at the end so rounding matches skyrmion.py & Rust
        omega_all = 2.0 * np.arctan2(numerator, denominator)
        q_val = _neumaier_sum(omega_all) / (4.0 * math.pi)
        total_charge = q_val if math.isfinite(q_val) else None

    qual = OrientedChargeQuality(
        total_vertex_count=total_v,
        valid_vertex_count=valid_v,
        total_triangle_count=total_t,
        valid_triangle_count=int(np.sum(tri_valid)),
        invalid_triangle_count=int(np.sum(~tri_vert_valid)),
        exceptional_triangle_count=int(np.sum(tri_exceptional)),
        max_edge_angle_rad=max_edge_ang,
        min_abs_solid_angle_denominator=min_abs_denom,
        under_resolved=bool(np.any(tri_under_resolved)),
    )
    return OrientedChargeResult(
        charge=total_charge,
        triangle_charges=tri_charges,
        triangle_under_resolved=tri_under_resolved,
        triangle_valid=tri_valid,
        triangle_exceptional=tri_exceptional,
        quality=qual,
    )


def qualify_boundary_magnetization(
    triangulation: SupportTriangulation,
    unit_m_uvn: NDArray[np.float64],
    valid_vertices: NDArray[np.bool_],
) -> BoundaryQualification:
    """Length-weighted boundary direction & deviation check matching ``0940`` §3.3."""
    b_edges = triangulation.boundary_edges
    pts = triangulation.vertices_uv_m
    if len(b_edges) == 0:
        # Periodic domain without physical boundary: measure far-field coherence on low-gradient vertices
        if not np.any(valid_vertices):
            return BoundaryQualification(None, None, 0.0, False)
        valid_m = unit_m_uvn[valid_vertices]
        mean_raw = np.array([_neumaier_sum(valid_m[:, i]) for i in range(3)], dtype=np.float64) / len(valid_m)
        ip_coh = float(math.hypot(mean_raw[0], mean_raw[1]))
        norm_m, ok_m = normalize_unit_vectors(mean_raw)
        if not bool(ok_m):
            return BoundaryQualification(None, None, ip_coh, False)
        return BoundaryQualification((float(norm_m[0]), float(norm_m[1]), float(norm_m[2])), None, ip_coh, False)

    sums = [0.0, 0.0, 0.0]
    total_len = 0.0
    b_verts: set[int] = set()
    for edge in b_edges:
        u_idx, v_idx = int(edge[0]), int(edge[1])
        if not (valid_vertices[u_idx] and valid_vertices[v_idx]):
            return BoundaryQualification(None, None, 0.0, False)
        dx = float(pts[v_idx, 0] - pts[u_idx, 0])
        dy = float(pts[v_idx, 1] - pts[u_idx, 1])
        seg_len = math.hypot(dx, dy)
        if not math.isfinite(seg_len) or seg_len <= 0.0:
            continue
        b_verts.add(u_idx)
        b_verts.add(v_idx)
        total_len += 2.0 * seg_len
        for c in range(3):
            sums[c] += seg_len * (float(unit_m_uvn[u_idx, c]) + float(unit_m_uvn[v_idx, c]))

    if total_len <= 0.0 or not b_verts:
        return BoundaryQualification(None, None, 0.0, False)

    ip_coherence = math.hypot(sums[0], sums[1]) / total_len
    mean_vec = np.asarray(sums, dtype=np.float64)
    norm_mean, ok = normalize_unit_vectors(mean_vec)
    if not bool(ok):
        return BoundaryQualification(None, None, ip_coherence, False)

    mean_dir = (float(norm_mean[0]), float(norm_mean[1]), float(norm_mean[2]))
    b_idx_arr = np.array(sorted(b_verts), dtype=np.int64)
    dots = np.clip(unit_m_uvn[b_idx_arr] @ norm_mean, -1.0, 1.0)
    max_dev = float(np.max(np.arccos(dots)))
    return BoundaryQualification(
        mean_direction_uvn=mean_dir,
        max_deviation_rad=max_dev,
        in_plane_coherence=ip_coherence,
        is_uniform=max_dev <= math.radians(10.0),
    )


def _sample_uvn_on_circle(
    center_uv_m: tuple[float, float],
    radius_m: float,
    *,
    triangulation: SupportTriangulation,
    unit_m_uvn: NDArray[np.float64],
    n_angles: int = 128,
) -> tuple[NDArray[np.float64], NDArray[np.float64], bool]:
    """Interpolate ``(m_u, m_v)`` on a CCW circle of radius ``radius_m`` around ``center_uv_m``."""
    angles = np.linspace(0.0, 2.0 * math.pi, n_angles, endpoint=False, dtype=np.float64)
    cu, cv = center_uv_m
    sample_u = cu + radius_m * np.cos(angles)
    sample_v = cv + radius_m * np.sin(angles)
    support = triangulation.support
    pdom = triangulation.periodic_domain

    if (
        support.discretization == "fdm"
        and support.grid_shape_uv is not None
        and support.cell_size_uv_m is not None
    ):
        nu, nv = support.grid_shape_uv
        du, dv = support.cell_size_uv_m
        u0, v0 = pdom.origin_uv_m
        grid_m = unit_m_uvn.reshape((nv, nu, 3))
        mask = support.active_mask

        mu_out = np.empty(n_angles, dtype=np.float64)
        mv_out = np.empty(n_angles, dtype=np.float64)
        for k in range(n_angles):
            uk, vk = float(sample_u[k]), float(sample_v[k])
            if pdom.is_periodic:
                (uk, vk), _ = pdom.wrap_point((uk, vk))
            fx = (uk - u0) / du - 0.5
            fy = (vk - v0) / dv - 0.5
            if not pdom.periodic_axes[0] and (fx < -0.5 or fx > nu - 0.5):
                return angles, np.empty((0, 2)), False
            if not pdom.periodic_axes[1] and (fy < -0.5 or fy > nv - 0.5):
                return angles, np.empty((0, 2)), False

            if pdom.periodic_axes[0]:
                i0 = int(math.floor(fx)) % nu
                i1 = (i0 + 1) % nu
                tx = fx - math.floor(fx)
            else:
                fx_c = max(0.0, min(float(nu - 1), fx))
                i0 = min(nu - 2, int(math.floor(fx_c)))
                i1 = i0 + 1
                tx = fx_c - i0

            if pdom.periodic_axes[1]:
                j0 = int(math.floor(fy)) % nv
                j1 = (j0 + 1) % nv
                ty = fy - math.floor(fy)
            else:
                fy_c = max(0.0, min(float(nv - 1), fy))
                j0 = min(nv - 2, int(math.floor(fy_c)))
                j1 = j0 + 1
                ty = fy_c - j0

            if mask is not None and not (
                mask[j0, i0] and mask[j0, i1] and mask[j1, i0] and mask[j1, i1]
            ):
                return angles, np.empty((0, 2)), False

            v00 = grid_m[j0, i0, :2]
            v10 = grid_m[j0, i1, :2]
            v01 = grid_m[j1, i0, :2]
            v11 = grid_m[j1, i1, :2]
            interp = (
                (1.0 - ty) * ((1.0 - tx) * v00 + tx * v10)
                + ty * ((1.0 - tx) * v01 + tx * v11)
            )
            mu_out[k] = interp[0]
            mv_out[k] = interp[1]
        return angles, np.column_stack((mu_out, mv_out)), True

    # General triangulated (FEM P1) vectorized barycentric point-in-triangle interpolation
    corners = triangulation.triangle_corners_uv_m  # (N_t, 3, 2)
    tris = triangulation.triangles
    x0, y0 = corners[:, 0, 0], corners[:, 0, 1]
    x1, y1 = corners[:, 1, 0], corners[:, 1, 1]
    x2, y2 = corners[:, 2, 0], corners[:, 2, 1]
    det = (y1 - y2) * (x0 - x2) + (x2 - x1) * (y0 - y2)
    valid_det = np.abs(det) > 1.0e-30
    t_min_x = np.min(corners[:, :, 0], axis=1) - 1.0e-15
    t_max_x = np.max(corners[:, :, 0], axis=1) + 1.0e-15
    t_min_y = np.min(corners[:, :, 1], axis=1) - 1.0e-15
    t_max_y = np.max(corners[:, :, 1], axis=1) + 1.0e-15

    mu_out = np.empty(n_angles, dtype=np.float64)
    mv_out = np.empty(n_angles, dtype=np.float64)
    for k in range(n_angles):
        px, py = float(sample_u[k]), float(sample_v[k])
        cand = np.flatnonzero(
            valid_det & (t_min_x <= px) & (px <= t_max_x) & (t_min_y <= py) & (py <= t_max_y)
        )
        if cand.size == 0:
            return angles, np.empty((0, 2)), False
        dc = det[cand]
        l0 = ((y1[cand] - y2[cand]) * (px - x2[cand]) + (x2[cand] - x1[cand]) * (py - y2[cand])) / dc
        l1 = ((y2[cand] - y0[cand]) * (px - x2[cand]) + (x0[cand] - x2[cand]) * (py - y2[cand])) / dc
        l2 = 1.0 - l0 - l1
        min_bary = np.minimum(l0, np.minimum(l1, l2))
        best_local = int(np.argmax(min_bary))
        if float(min_bary[best_local]) < -1.0e-6:
            return angles, np.empty((0, 2)), False
        t_hit = int(cand[best_local])
        b0, b1, b2 = float(l0[best_local]), float(l1[best_local]), float(l2[best_local])
        m_hit = (
            b0 * unit_m_uvn[tris[t_hit, 0], :2]
            + b1 * unit_m_uvn[tris[t_hit, 1], :2]
            + b2 * unit_m_uvn[tris[t_hit, 2], :2]
        )
        mu_out[k] = m_hit[0]
        mv_out[k] = m_hit[1]
    return angles, np.column_stack((mu_out, mv_out)), True


def evaluate_loop_winding_and_helicity(
    center_uv_m: tuple[float, float],
    base_radius_m: float,
    *,
    triangulation: SupportTriangulation,
    unit_m_uvn: NDArray[np.float64],
    min_in_plane_norm: float = 0.08,
) -> LoopWindingResult:
    """Compute ``W = sum Arg(exp(i dphi)) / (2*pi)``, ``gamma_hel``, and ``C`` with multi-radius stability check."""
    h = triangulation.support.characteristic_cell_size_m
    r0 = max(float(base_radius_m), 1.5 * h)
    test_radii = [r0, max(1.25 * h, 0.8 * r0), 1.2 * r0]

    windings: list[int] = []
    primary_data: tuple[int, float, float, int | None, float] | None = None

    for idx_r, rad in enumerate(test_radii):
        angles, m_ip, inside = _sample_uvn_on_circle(
            center_uv_m, rad, triangulation=triangulation, unit_m_uvn=unit_m_uvn
        )
        if not inside or len(m_ip) == 0:
            continue
        m_perp = np.hypot(m_ip[:, 0], m_ip[:, 1])
        if float(np.min(m_perp)) < min_in_plane_norm:
            continue

        phi = np.arctan2(m_ip[:, 1], m_ip[:, 0])
        dphi = np.angle(np.exp(1j * (np.roll(phi, -1) - phi)))
        w_raw = float(np.sum(dphi) / (2.0 * math.pi))
        w_int = int(round(w_raw))
        if abs(w_raw - w_int) > 0.25:
            continue

        windings.append(w_int)
        if primary_data is None:
            # Helicity (1080 Eq. eq-1080-topological-invariants): arg(oint exp(i (phi_0 - W varphi)) dvarphi)
            phase_diff = phi - w_int * angles
            z_hel = np.sum(m_perp * np.exp(1j * phase_diff))
            gamma_hel = float(np.angle(z_hel))
            # Tangential circulation projection (-sin(varphi) m_u + cos(varphi) m_v)
            tangential = -np.sin(angles) * m_ip[:, 0] + np.cos(angles) * m_ip[:, 1]
            c_raw = float(np.sum(tangential) / max(float(np.sum(m_perp)), 1.0e-30))
            if w_int == 1:
                circ: int | None = (1 if c_raw > 0.0 else -1) if abs(c_raw) > 0.35 else 0
            else:
                circ = None
            primary_data = (w_int, w_raw, gamma_hel, circ, c_raw)

    if primary_data is None:
        return LoopWindingResult(
            winding=None,
            winding_raw=None,
            helicity_rad=None,
            circulation=None,
            circulation_raw=0.0,
            is_stable_across_radii=False,
        )

    w_int, w_raw, gamma_hel, circ, c_raw = primary_data
    is_stable = len(windings) >= 2 and all(w == w_int for w in windings)
    return LoopWindingResult(
        winding=w_int,
        winding_raw=w_raw,
        helicity_rad=gamma_hel,
        circulation=circ,
        circulation_raw=c_raw,
        is_stable_across_radii=is_stable,
    )
