"""Fast, explicitly partial FDM preview for isolated, out-of-plane skyrmions.

The full detector remains authoritative for morphology, winding and complex
textures. Unsupported inputs raise PreviewUnavailable so callers can use it.
"""
from __future__ import annotations

import math

import numpy as np
from scipy import ndimage

from .models import (
    TextureConfigV1, TextureDetectionV1, TextureFrameResultV1, TextureFrameV1, deterministic_id,
)
from .topology import ANTIPODAL_ANGLE_EPSILON_RAD


class PreviewUnavailable(ValueError):
    """The fast preview cannot qualify this field."""


def _dot(a, b):
    return a[..., 0] * b[..., 0] + a[..., 1] * b[..., 1] + a[..., 2] * b[..., 2]


def _charge(a, b, c, *, ab=None, ca=None):
    if ab is None:
        ab = _dot(a, b)
    bc = _dot(b, c)
    if ca is None:
        ca = _dot(c, a)
    # A nonpositive dot product means an edge reaches the full detector's
    # under-resolution threshold of pi/2.
    resolved = (ab > 0) & (bc > 0) & (ca > 0)
    # Compute the scalar triple product directly without an array of cross vectors.
    numerator = (a[..., 0] * (b[..., 1] * c[..., 2] - b[..., 2] * c[..., 1])
                 + a[..., 1] * (b[..., 2] * c[..., 0] - b[..., 0] * c[..., 2])
                 + a[..., 2] * (b[..., 0] * c[..., 1] - b[..., 1] * c[..., 0]))
    return np.arctan2(numerator, 1 + ab + bc + ca) / (2 * math.pi), resolved


def _local_components(unit, axes):
    # The common canonical planes are signed permutations. Check the actual
    # basis exactly, then use a view for identity. All other bases use the
    # general projection, including oblique or numerically approximate axes.
    if np.array_equal(axes, np.eye(3)):
        return unit
    indices = np.argmax(np.abs(axes), axis=1)
    signs = axes[np.arange(3), indices]
    if len(set(indices.tolist())) == 3 and np.all(np.abs(signs) == 1):
        permutation = np.zeros((3, 3), dtype=axes.dtype)
        permutation[np.arange(3), indices] = signs
        if np.array_equal(axes, permutation):
            return unit[..., indices] * signs
    return np.einsum("...j,ij->...i", unit, axes)


def _active_boundary(active):
    # Default binary erosion uses a four-connected cross with a zero border.
    # This computes the same boundary without a full morphology pass.
    boundary = active.copy()
    boundary[1:-1, 1:-1] &= ~(active[1:-1, :-2] & active[1:-1, 2:]
                               & active[:-2, 1:-1] & active[2:, 1:-1])
    return boundary


def _has_holes(core):
    # A hole is a four-connected background component with no domain-edge
    # vertex. Match scipy's default binary_fill_holes connectivity.
    labels, count = ndimage.label(~core)
    if count == 0:
        return False
    edges = np.concatenate((labels[0], labels[-1], labels[1:-1, 0], labels[1:-1, -1]))
    return np.count_nonzero(np.unique(edges)) != count


def detect_textures_preview(frame: TextureFrameV1, *, config: TextureConfigV1) -> TextureFrameResultV1:
    """Return partial isolated-core measurements or raise for full analysis."""
    support = frame.support
    if (support.discretization != "fdm" or support.grid_shape_uv is None
            or support.cell_size_uv_m is None or any(support.periodic_axes)
            or config.texture_family not in ("auto", "skyrmion", "lattice")
            or config.background_mode not in ("auto", "plus_n", "minus_n")
            or frame.magnetization is None or frame.quality != "ok" or frame.reason_codes):
        raise PreviewUnavailable("Preview requires a resolved nonperiodic FDM skyrmion plane")
    nu, nv = support.grid_shape_uv
    if min(nu, nv) < 3 or frame.magnetization.shape != (nv, nu, 3):
        raise PreviewUnavailable("Preview requires a rectangular plane of at least 3 by 3 cells")
    raw = np.asarray(frame.magnetization, dtype=np.float64)
    active = np.ones((nv, nu), dtype=bool) if support.active_mask is None else np.asarray(support.active_mask, dtype=bool)
    if active.shape != (nv, nu):
        raise PreviewUnavailable("Invalid preview mask")
    norms = np.linalg.norm(raw, axis=-1)
    if not np.all(np.isfinite(norms[active])) or np.any(norms[active] < 1e-12):
        raise PreviewUnavailable("Preview requires finite nonzero active magnetization")
    unit = np.zeros_like(raw)
    np.divide(raw, norms[..., None], out=unit, where=active[..., None] & (norms[..., None] > 1e-12))
    axes = np.asarray((support.u_axis, support.v_axis, support.normal_axis))
    local = _local_components(unit, axes)
    mn = local[..., 2]
    valid = active[:-1, :-1] & active[:-1, 1:] & active[1:, 1:] & active[1:, :-1]
    if not np.any(valid):
        raise PreviewUnavailable("No owned plaquettes")
    boundary = _active_boundary(active)
    boundary_values = mn[boundary]
    bg = 1 if float(np.mean(boundary_values)) > 0 else -1
    if (abs(float(np.mean(boundary_values))) < 0.85
            or float(np.mean(bg * boundary_values > 0.75)) < 0.95
            or (config.background_mode == "plus_n" and bg != 1)
            or (config.background_mode == "minus_n" and bg != -1)):
        raise PreviewUnavailable("Preview requires a uniform out-of-plane boundary")
    a, b, c, d = local[:-1, :-1], local[:-1, 1:], local[1:, 1:], local[1:, :-1]
    # Bounded tiles keep the intermediate dot and triple products in cache.
    # The same two oriented triangles are evaluated for every plaquette.
    q0 = np.empty(valid.shape, dtype=np.float64)
    q1 = np.empty(valid.shape, dtype=np.float64)
    for start in range(0, nv - 1, 32):
        rows = slice(start, min(start + 32, nv - 1))
        aa, bb, cc, dd = a[rows], b[rows], c[rows], d[rows]
        diagonal = _dot(aa, cc)
        q0[rows], ok0 = _charge(aa, bb, cc, ca=diagonal)
        q1[rows], ok1 = _charge(aa, cc, dd, ab=diagonal)
        if np.any(valid[rows] & ~(ok0 & ok1)):
            raise PreviewUnavailable("Preview encountered an under-resolved edge")
    q0 = np.where(valid, q0, 0)
    q1 = np.where(valid, q1, 0)
    q_total = float(np.sum(q0) + np.sum(q1))
    core = active & (-bg * mn >= config.contour_level_mn)
    labels, count = ndimage.label(core, structure=np.array([[1, 1, 0], [1, 1, 1], [0, 1, 1]]))
    if count > 4096 or np.any(core & boundary) or _has_holes(core):
        raise PreviewUnavailable("Preview cannot resolve clipped, ring or crowded textures")
    if count:
        # Only core cells have nonzero labels. Avoid sorting the entire grid
        # for a per-label reduction when the cores occupy a small area.
        peaks = np.full(count + 1, -np.inf)
        np.maximum.at(peaks, labels[core], -bg * mn[core])
        if np.any(peaks[1:] < config.min_core_abs_mn):
            raise PreviewUnavailable("Core threshold requires full segmentation")
    if config.max_cores is not None and count > config.max_cores:
        raise PreviewUnavailable("Core limit requires full segmentation")
    if count == 0:
        if abs(q_total) > 0.1:
            raise PreviewUnavailable("Charge without an identifiable core")
        return TextureFrameResultV1(
            frame_id=frame.frame_id, sequence=frame.sequence, time_s=frame.source_time_s,
            time_kind=frame.time_kind, object_id=support.object_id, scene_class="uniform",
            q_total=q_total, q_assigned=0.0, q_unassigned_residual=q_total,
            total_area_m2=float(np.sum(valid) * support.cell_size_uv_m[0] * support.cell_size_uv_m[1]),
            assigned_area_m2=0.0,
            unassigned_area_m2=float(np.sum(valid) * support.cell_size_uv_m[0] * support.cell_size_uv_m[1]),
            detections=(), reason_codes=("insufficient_reference",), quality="insufficient_reference",
        )
    # Assign the weak tails by nearest core in the pixel metric. Anisotropic
    # cell spacing is passed to the distance transform in physical units.
    du, dv = support.cell_size_uv_m
    nearest = ndimage.distance_transform_edt(labels == 0, sampling=(dv, du),
                                            return_distances=False, return_indices=True)
    owner = labels[nearest[0], nearest[1]][:-1, :-1]
    mean0 = (a[..., 2] + b[..., 2] + c[..., 2]) / 3
    mean1 = (a[..., 2] + c[..., 2] + d[..., 2]) / 3
    max_q = max(float(np.max(np.abs(q0))), float(np.max(np.abs(q1))), 1e-30)
    tail0 = valid & (((1 - bg * mean0) > 1e-4) | (np.abs(q0) > 1e-4 * max_q))
    tail1 = valid & (((1 - bg * mean1) > 1e-4) | (np.abs(q1) > 1e-4 * max_q))
    jj, ii = np.nonzero(tail0)
    kk, ll = np.nonzero(tail1)
    ids = np.concatenate((owner[jj, ii], owner[kk, ll]))
    charges = np.concatenate((q0[jj, ii], q1[kk, ll]))
    # Use the same physical origin as PeriodicDomain2D.from_support.
    from .periodic import PeriodicDomain2D
    u0, v0 = PeriodicDomain2D.from_support(support).origin_uv_m
    us = np.concatenate((u0 + (ii + 0.5 + 2/3) * du, u0 + (ll + 0.5 + 1/3) * du))
    vs = np.concatenate((v0 + (jj + 0.5 + 1/3) * dv, v0 + (kk + 0.5 + 2/3) * dv))
    qs = np.bincount(ids, weights=charges, minlength=count + 1)
    qu = np.bincount(ids, weights=charges * us, minlength=count + 1)
    qv = np.bincount(ids, weights=charges * vs, minlength=count + 1)
    detections = []
    for label in range(1, count + 1):
        q = float(qs[label])
        if not 0.6 <= abs(q) <= 1.4 or abs(q) < config.min_local_charge:
            raise PreviewUnavailable("Preview cannot qualify a nonunit or below-threshold charge")
        center = (float(qu[label] / q), float(qv[label] / q))
        detections.append((center, q))
    detections.sort(key=lambda item: (round(item[0][0], 15), round(item[0][1], 15)))
    detections = tuple(TextureDetectionV1(
        detection_id=deterministic_id("det", frame.frame_id, support.object_id, i, "skyrmion", center),
        frame_id=frame.frame_id, object_id=support.object_id, texture_class="skyrmion",
        center_m=center, center_xyz_m=support.uv_to_xyz(*center),
        center_method="signed_charge_moment", q_local=q, polarity=-bg,
        confidence=0.5, topology_quality="insufficient_reference",
        fit_quality="insufficient_reference", quality="insufficient_reference",
        reason_codes=("insufficient_reference",),
    ) for i, (center, q) in enumerate(detections))
    assigned = float(np.sum(qs[1:]))
    area = float(np.sum(valid) * du * dv)
    assigned_area = float((np.sum(tail0) + np.sum(tail1)) * du * dv / 2)
    return TextureFrameResultV1(
        frame_id=frame.frame_id, sequence=frame.sequence, time_s=frame.source_time_s,
        time_kind=frame.time_kind, object_id=support.object_id, scene_class="localized_textures",
        q_total=q_total, q_assigned=assigned, q_unassigned_residual=q_total - assigned,
        total_area_m2=area, assigned_area_m2=assigned_area, unassigned_area_m2=max(0.0, area - assigned_area), detections=detections,
        quality="insufficient_reference", reason_codes=("insufficient_reference",),
    )
