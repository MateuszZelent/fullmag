"""Seam-aware connected-component and marker-seeded watershed segmentation for multi-core textures."""

from __future__ import annotations

from collections import deque
from dataclasses import dataclass
import heapq
import math
from typing import Literal

import numpy as np
from numpy.typing import NDArray

from .models import TextureConfigV1
from .support import SupportTriangulation
from .topology import BoundaryQualification


@dataclass(frozen=True)
class BackgroundEstimate:
    """Estimated background magnetization regime of a planar support."""

    regime: Literal["uniform", "out_of_plane", "in_plane"]
    normal_sign: int  # +1 or -1 for out_of_plane, 0 for in_plane
    in_plane_coherence: float  # |<(m_u, m_v)>| in calm/boundary region (high for bimeron, low for vortex disk)
    mean_direction_uvn: tuple[float, float, float]


@dataclass(frozen=True)
class SegmentedCoreBasin:
    """One disjoint core region with seam-unwrapped triangle coordinates and local peak metadata."""

    basin_index: int
    core_polarity: int  # +1 or -1 (for skyrmionium: center polarity = background sign)
    is_ring_candidate: bool
    is_ambiguous_split: bool
    peak_uv_m: tuple[float, float]  # unwrapped peak coordinate
    peak_abs_mn: float
    core_triangle_indices: NDArray[np.int64]  # core interior triangles (f >= 0)
    basin_triangle_indices: NDArray[np.int64]  # full topological basin (core + tail, disjoint across basins)
    basin_triangle_shifts: NDArray[np.int64]  # (M, 2) periodic image shift relative to seed triangle
    unwrapped_basin_corners_uv_m: NDArray[np.float64]  # (M, 3, 2) seam-stitched triangle corners
    unwrapped_basin_centroids_uv_m: NDArray[np.float64]  # (M, 2) seam-stitched triangle centroids


@dataclass(frozen=True)
class SegmentationPartitionResult:
    """Complete disjoint partition of a support into localized basins plus unassigned residual."""

    background: BackgroundEstimate
    basins: tuple[SegmentedCoreBasin, ...]
    assigned_triangle_mask: NDArray[np.bool_]
    total_area_m2: float
    assigned_area_m2: float
    unassigned_area_m2: float
    q_total: float | None
    q_assigned: float | None
    q_unassigned_residual: float | None


def estimate_background_state(
    *,
    triangulation: SupportTriangulation,
    unit_m_uvn: NDArray[np.float64],
    triangle_charges: NDArray[np.float64],
    boundary_qual: BoundaryQualification,
    config: TextureConfigV1,
) -> BackgroundEstimate:
    """Classify the frame's background regime as uniform, out-of-plane (+n/-n), or in-plane."""
    tris = triangulation.triangles
    areas = triangulation.triangle_areas_m2
    total_area = max(float(np.sum(areas)), 1.0e-36)
    tri_m = np.mean(unit_m_uvn[tris], axis=1)  # (N_t, 3)
    tri_m_norm = np.linalg.norm(tri_m, axis=1, keepdims=True)
    tri_m_unit = np.where(tri_m_norm > 1.0e-12, tri_m / np.maximum(tri_m_norm, 1.0e-30), tri_m)

    mean_m = np.sum(tri_m_unit * areas[:, None], axis=0) / total_area
    mean_norm = float(np.linalg.norm(mean_m))
    mean_dir = (
        (float(mean_m[0] / mean_norm), float(mean_m[1] / mean_norm), float(mean_m[2] / mean_norm))
        if mean_norm > 1.0e-12
        else (0.0, 0.0, 1.0)
    )

    # Uniform check: all active vertices close to mean_dir and negligible total/local charge
    active_v = np.unique(tris)
    dots = np.clip(unit_m_uvn[active_v] @ np.asarray(mean_dir, dtype=np.float64), -1.0, 1.0)
    max_ang_dev = float(np.max(np.arccos(dots))) if active_v.size > 0 else 0.0
    total_abs_q = float(np.sum(np.abs(triangle_charges)))
    if max_ang_dev <= math.radians(10.0) and total_abs_q < 0.05:
        return BackgroundEstimate(
            regime="uniform",
            normal_sign=1 if mean_dir[2] >= 0.0 else -1,
            in_plane_coherence=math.hypot(mean_dir[0], mean_dir[1]),
            mean_direction_uvn=mean_dir,
        )

    if config.background_mode == "plus_n":
        return BackgroundEstimate("out_of_plane", 1, 0.0, (0.0, 0.0, 1.0))
    if config.background_mode == "minus_n":
        return BackgroundEstimate("out_of_plane", -1, 0.0, (0.0, 0.0, -1.0))
    if config.background_mode == "in_plane":
        return BackgroundEstimate(
            "in_plane",
            0,
            boundary_qual.in_plane_coherence,
            mean_dir,
        )

    if config.texture_family == "vortex":
        return BackgroundEstimate("in_plane", 0, boundary_qual.in_plane_coherence, mean_dir)

    # Auto background detection from boundary edges (if open) + calm low-|q| triangles
    q_density = np.abs(triangle_charges) / np.maximum(areas, 1.0e-36)
    q_cutoff = float(np.quantile(q_density, 0.50))
    calm_mask = q_density <= max(q_cutoff, 1.0e-30)
    if not np.any(calm_mask):
        calm_mask = np.ones(len(tris), dtype=bool)

    calm_areas = areas[calm_mask]
    calm_area_sum = max(float(np.sum(calm_areas)), 1.0e-36)
    calm_mn = tri_m[calm_mask, 2]
    calm_abs_mn = float(np.sum(np.abs(calm_mn) * calm_areas) / calm_area_sum)
    calm_signed_mn = float(np.sum(calm_mn * calm_areas) / calm_area_sum)
    calm_ip_vec = np.sum(tri_m[calm_mask, :2] * calm_areas[:, None], axis=0) / calm_area_sum
    calm_ip_coh = float(math.hypot(calm_ip_vec[0], calm_ip_vec[1]))

    # Also check physical boundary vertices when available
    if len(triangulation.boundary_edges) > 0:
        b_verts = np.unique(triangulation.boundary_edges)
        b_abs_mn = float(np.mean(np.abs(unit_m_uvn[b_verts, 2])))
        b_signed_mn = float(np.mean(unit_m_uvn[b_verts, 2]))
        ip_coh = max(boundary_qual.in_plane_coherence, calm_ip_coh)
        eff_abs_mn = 0.6 * b_abs_mn + 0.4 * calm_abs_mn
        eff_signed_mn = b_signed_mn if abs(b_signed_mn) > 0.1 else calm_signed_mn
    else:
        ip_coh = calm_ip_coh
        eff_abs_mn = calm_abs_mn
        eff_signed_mn = calm_signed_mn

    if eff_abs_mn < 0.42:
        return BackgroundEstimate(
            regime="in_plane",
            normal_sign=0,
            in_plane_coherence=ip_coh,
            mean_direction_uvn=mean_dir,
        )

    bg_sign = 1 if eff_signed_mn >= 0.0 else -1
    return BackgroundEstimate(
        regime="out_of_plane",
        normal_sign=bg_sign,
        in_plane_coherence=ip_coh,
        mean_direction_uvn=(0.0, 0.0, float(bg_sign)),
    )


def _find_connected_triangle_components(
    active_tri_mask: NDArray[np.bool_],
    triangulation: SupportTriangulation,
) -> list[tuple[list[int], dict[int, tuple[int, int]]]]:
    """Find connected triangle components on ``active_tri_mask`` with BFS periodic seam unwrapping."""
    n_tri = len(active_tri_mask)
    visited = np.zeros(n_tri, dtype=bool)
    neighbors = triangulation.triangle_neighbors
    components: list[tuple[list[int], dict[int, tuple[int, int]]]] = []

    for seed in np.flatnonzero(active_tri_mask):
        s_idx = int(seed)
        if visited[s_idx]:
            continue
        visited[s_idx] = True
        comp_tris = [s_idx]
        shifts: dict[int, tuple[int, int]] = {s_idx: (0, 0)}
        queue = deque([s_idx])
        while queue:
            curr = queue.popleft()
            c_s0, c_s1 = shifts[curr]
            for nb, (ds0, ds1) in neighbors[curr]:
                if not active_tri_mask[nb] or visited[nb]:
                    continue
                visited[nb] = True
                shifts[nb] = (c_s0 + ds0, c_s1 + ds1)
                comp_tris.append(nb)
                queue.append(nb)
        components.append((comp_tris, shifts))
    return components


def _unwrap_component_geometry(
    comp_tris: list[int],
    shifts: dict[int, tuple[int, int]],
    triangulation: SupportTriangulation,
) -> tuple[NDArray[np.int64], NDArray[np.int64], NDArray[np.float64], NDArray[np.float64]]:
    idx_arr = np.asarray(comp_tris, dtype=np.int64)
    shift_arr = np.asarray([shifts[t] for t in comp_tris], dtype=np.int64)
    corners = triangulation.triangle_corners_uv_m[idx_arr].copy()
    centroids = triangulation.triangle_centroids_uv_m[idx_arr].copy()
    pdom = triangulation.periodic_domain
    if pdom.is_periodic and np.any(shift_arr != 0):
        for k in range(len(comp_tris)):
            s0, s1 = int(shift_arr[k, 0]), int(shift_arr[k, 1])
            if s0 != 0 or s1 != 0:
                dx, dy = pdom.shift_to_uv((s0, s1))
                corners[k, :, 0] += dx
                corners[k, :, 1] += dy
                centroids[k, 0] += dx
                centroids[k, 1] += dy
    return idx_arr, shift_arr, corners, centroids


def _detect_local_peaks_in_component(
    comp_tris: list[int],
    unwrapped_centroids: NDArray[np.float64],
    tri_scores: NDArray[np.float64],
    *,
    min_peak_score: float,
    nms_radius_m: float,
    min_saddle_prominence: float = 0.08,
) -> tuple[list[int], bool]:
    """Find distinct core markers inside one connected component, merging flat plateaus."""
    m = len(comp_tris)
    if m == 0:
        return [], False
    scores = tri_scores[np.asarray(comp_tris, dtype=np.int64)]
    max_s = float(np.max(scores))
    if max_s < min_peak_score:
        return [], False

    # Sort candidate triangles descending by score (deterministic tie-break on coordinates)
    order = sorted(
        range(m),
        key=lambda k: (
            -float(scores[k]),
            round(float(unwrapped_centroids[k, 0]), 15),
            round(float(unwrapped_centroids[k, 1]), 15),
        ),
    )

    selected_local: list[int] = []
    nms_r2 = nms_radius_m * nms_radius_m
    for k in order:
        if float(scores[k]) < min_peak_score:
            break
        ck = unwrapped_centroids[k]
        too_close = False
        for prev in selected_local:
            cp = unwrapped_centroids[prev]
            if (ck[0] - cp[0]) ** 2 + (ck[1] - cp[1]) ** 2 <= nms_r2:
                too_close = True
                break
        if not too_close:
            selected_local.append(k)

    if len(selected_local) <= 1:
        return [comp_tris[selected_local[0]]] if selected_local else [comp_tris[order[0]]], False

    # Verify saddle prominence between multiple peaks inside the component via widest-path bottleneck
    comp_set = {t: loc_i for loc_i, t in enumerate(comp_tris)}
    neighbors = triangulation.triangle_neighbors if False else None  # evaluated below via caller graph
    _ = comp_set, neighbors
    # Compute minimum score along straight segment between pairs of peaks as fast saddle check:
    kept_local: list[int] = [selected_local[0]]
    ambiguous = False
    for cand in selected_local[1:]:
        p_cand = unwrapped_centroids[cand]
        distinct_from_all = True
        for ref in kept_local:
            p_ref = unwrapped_centroids[ref]
            # Sample triangles near the midpoint band between p_ref and p_cand
            seg_vec = p_cand - p_ref
            seg_len = float(np.linalg.norm(seg_vec))
            if seg_len <= nms_radius_m:
                distinct_from_all = False
                break
            unit_seg = seg_vec / seg_len
            rel = unwrapped_centroids - p_ref[None, :]
            proj = rel @ unit_seg
            perp = np.abs(rel[:, 0] * (-unit_seg[1]) + rel[:, 1] * unit_seg[0])
            # True minimax mountain-pass saddle estimate: max across corridor in longitudinal bins, min across bins
            bin_edges = np.linspace(0.20 * seg_len, 0.80 * seg_len, 6)
            bin_maxima: list[float] = []
            for b_lo, b_hi in zip(bin_edges[:-1], bin_edges[1:]):
                in_bin = (proj >= b_lo) & (proj <= b_hi) & (perp <= 0.85 * nms_radius_m)
                if np.any(in_bin):
                    bin_maxima.append(float(np.max(scores[in_bin])))
            if bin_maxima:
                saddle_val = min(bin_maxima)
                peak_min = min(float(scores[cand]), float(scores[ref]))
                prominence = peak_min - saddle_val
                if prominence < min_saddle_prominence:
                    distinct_from_all = False
                    if prominence > 0.015 and seg_len > 1.6 * nms_radius_m:
                        ambiguous = True
                    break
        if distinct_from_all:
            kept_local.append(cand)

    return [comp_tris[k] for k in kept_local], ambiguous


def _check_skyrmionium_ring_component(
    comp_tris: list[int],
    shifts: dict[int, tuple[int, int]],
    triangulation: SupportTriangulation,
    bg_sign: int,
    unit_m_uvn: NDArray[np.float64],
) -> tuple[bool, list[int], dict[int, tuple[int, int]], tuple[float, float] | None]:
    """Detect if an out-of-plane reversed component is an annular skyrmionium ring enclosing an inner hole.

    If so, absorbs the enclosed inner hole triangles (with coherent periodic seam shifts!) into
    the ring's topological basin so ``Q_local = Q_inner + Q_outer ~= 0``.
    """
    if not comp_tris:
        return False, comp_tris, shifts, None
    comp_set = set(comp_tris)
    visited = set(comp_tris)
    n_tri = len(triangulation.triangles)
    neighbors = triangulation.triangle_neighbors
    b_mask = triangulation.boundary_triangle_mask
    pdom = triangulation.periodic_domain
    h = triangulation.support.characteristic_cell_size_m
    tris = triangulation.triangles
    _, _, component_corners, _ = _unwrap_component_geometry(comp_tris, shifts, triangulation)
    low = np.min(component_corners, axis=(0, 1))
    high = np.max(component_corners, axis=(0, 1))
    tol = max(float(np.max(high - low)), h, 1e-30) * 1e-10
    enclosed_holes: list[tuple[list[int], dict[int, tuple[int, int]]]] = []

    def exterior(t: int, shift: tuple[int, int]) -> bool:
        # A hole enclosed by this component cannot extend beyond its bounding
        # box in the same unwrapped chart. Stop as soon as exterior is reached.
        if b_mask[t]:
            return True
        center = triangulation.triangle_centroids_uv_m[t]
        dx, dy = pdom.shift_to_uv(shift) if pdom.is_periodic else (0.0, 0.0)
        x, y = float(center[0]) + dx, float(center[1]) + dy
        return x < low[0] - tol or x > high[0] + tol or y < low[1] - tol or y > high[1] + tol

    for c_tri in comp_tris:
        c_s0, c_s1 = shifts[c_tri]
        for nb, (ds0, ds1) in neighbors[c_tri]:
            if nb in visited:
                continue
            initial_shift = (c_s0 + ds0, c_s1 + ds1)
            visited.add(nb)
            hole_tris = [nb]
            hole_shifts = {nb: initial_shift}
            queue = deque([nb])
            outside = exterior(nb, initial_shift)
            max_hole_tris = max(int(0.45 * n_tri), 16)
            while queue and not outside:
                curr = queue.popleft()
                hs0, hs1 = hole_shifts[curr]
                for h_nb, (hds0, hds1) in neighbors[curr]:
                    if h_nb in comp_set:
                        continue
                    next_shift = (hs0 + hds0, hs1 + hds1)
                    if h_nb in hole_shifts:
                        if hole_shifts[h_nb] != next_shift:
                            outside = True
                            break
                        continue
                    if h_nb in visited:
                        # An earlier search reached exterior in this component.
                        outside = True
                        break
                    visited.add(h_nb)
                    hole_shifts[h_nb] = next_shift
                    hole_tris.append(h_nb)
                    if len(hole_tris) > max_hole_tris or exterior(h_nb, next_shift):
                        outside = True
                        break
                    queue.append(h_nb)

            if not outside and len(hole_tris) >= 2:
                hole_idx = np.asarray(hole_tris, dtype=np.int64)
                peak_inner_bg = float(np.max(bg_sign * np.mean(unit_m_uvn[tris[hole_idx], 2], axis=1)))
                hole_area = float(np.sum(triangulation.triangle_areas_m2[hole_idx]))
                if peak_inner_bg > 0.35 and hole_area >= 1.5 * h * h:
                    enclosed_holes.append((hole_tris, hole_shifts))

    if len(enclosed_holes) != 1:
        return False, comp_tris, shifts, None

    hole_tris, hole_shifts = enclosed_holes[0]
    merged_tris = list(comp_tris) + hole_tris
    merged_shifts = {**shifts, **hole_shifts}
    _, _, _, hole_centroids = _unwrap_component_geometry(hole_tris, hole_shifts, triangulation)
    hole_areas = triangulation.triangle_areas_m2[np.asarray(hole_tris, dtype=np.int64)]
    ha_sum = max(float(np.sum(hole_areas)), 1.0e-36)
    center_uv = (
        float(np.sum(hole_centroids[:, 0] * hole_areas) / ha_sum),
        float(np.sum(hole_centroids[:, 1] * hole_areas) / ha_sum),
    )
    return True, merged_tris, merged_shifts, center_uv


def _expand_proven_nonperiodic_watershed(
    seed_owner: NDArray[np.int64],
    tail_mask: NDArray[np.bool_],
    neighbors: tuple[tuple[tuple[int, tuple[int, int]], ...], ...],
    centroids: NDArray[np.float64],
    peaks: list[tuple[float, float]],
) -> NDArray[np.int64] | None:
    """Certify nearest ownership where possible, then run the exact queue elsewhere.

    A unique nearest owner is certified only if there is a path from one of
    its immutable seed triangles with strictly increasing distances. Every
    nonseed on this path is therefore released at its own nearest distance
    in the original priority queue. Only certified triangles adjacent to an
    unresolved triangle need a release event in the reduced queue.
    """
    if len(peaks) < 2:
        return None
    peak_array = np.asarray(peaks, dtype=np.float64)
    if not np.all(np.isfinite(centroids)) or not np.all(np.isfinite(peak_array)):
        return None
    try:
        from scipy.sparse import coo_matrix
        from scipy.sparse.csgraph import breadth_first_order
        from scipy.spatial import cKDTree
    except ImportError:
        return None

    n = len(seed_owner)
    target = (seed_owner < 0) & tail_mask
    if not np.any(target):
        return seed_owner.copy()
    distances, indices = cKDTree(peak_array).query(centroids, k=2)
    if not np.all(np.isfinite(distances[target])):
        return None
    nearest = indices[:, 0].astype(np.int64)
    tolerance = 64.0 * np.finfo(np.float64).eps
    # Tree distances square coordinate differences. Avoid certifying any
    # ordering where underflow could make them disagree with math.hypot.
    unique = (distances[:, 1] - distances[:, 0]) > tolerance * distances[:, 1]
    unique &= distances[:, 0] >= math.sqrt(np.finfo(np.float64).tiny)
    # The original seed ownership is immutable even when not nearest.
    nearest[seed_owner >= 0] = seed_owner[seed_owner >= 0]
    distance = distances[:, 0]
    lengths = np.fromiter(map(len, neighbors), dtype=np.int64, count=n)
    source = np.repeat(np.arange(n, dtype=np.int64), lengths)
    try:
        # A nonzero image shift belongs to the general periodic algorithm.
        dest = np.fromiter((j for row in neighbors for j, sh in row if sh == (0, 0)),
                           dtype=np.int64, count=len(source))
    except ValueError:
        return None

    # Edges are directed from a proven predecessor to a new triangle.
    # A seed can release any adjacent triangle belonging to its owner.
    same_owner = nearest[source] == nearest[dest]
    margin = tolerance * np.maximum(distance[source], distance[dest])
    increasing = distance[dest] - distance[source] > margin
    can_release = (seed_owner[source] >= 0) | (target[source] & unique[source] & increasing)
    edge = target[dest] & unique[dest] & same_owner & can_release
    seeds = np.flatnonzero(seed_owner >= 0)
    graph_source = np.concatenate((source[edge], np.full(len(seeds), n, dtype=np.int64)))
    graph_dest = np.concatenate((dest[edge], seeds))
    graph = coo_matrix((np.ones(len(graph_source), dtype=np.uint8), (graph_source, graph_dest)),
                       shape=(n + 1, n + 1)).tocsr()
    reached = breadth_first_order(graph, n, directed=True, return_predecessors=False)
    proven = np.zeros(n, dtype=bool)
    proven[reached[reached < n]] = True
    proven &= target
    if not np.any(proven):
        return None
    unresolved = target & ~proven
    boundary = proven[source] & unresolved[dest]
    release = np.unique(source[boundary])
    owners = np.where(proven, nearest, seed_owner).tolist()
    is_proven = proven.tolist()
    is_unresolved = unresolved.tolist()
    # The graph and edge arrays are no longer needed during the residual queue.
    del graph, graph_source, graph_dest, source, dest, lengths
    del same_owner, margin, increasing, can_release, edge, boundary, distances, indices
    queue: list[tuple[float, int, int]] = []

    def enqueue_neighbors(current: int, owner: int) -> None:
        u, v = peaks[owner]
        for neighbor, _shift in neighbors[current]:
            if not is_unresolved[neighbor] or owners[neighbor] >= 0:
                continue
            x, y = centroids[neighbor]
            heapq.heappush(queue, (math.hypot(float(x) + 0.0 - u, float(y) + 0.0 - v), owner, neighbor))

    for t in seeds:
        enqueue_neighbors(int(t), owners[int(t)])
    for t in release:
        t = int(t)
        owner = owners[t]
        x, y = centroids[t]
        u, v = peaks[owner]
        heapq.heappush(queue, (math.hypot(float(x) + 0.0 - u, float(y) + 0.0 - v), owner, t))
    while queue:
        _distance, owner, current = heapq.heappop(queue)
        if is_proven[current]:
            enqueue_neighbors(current, owner)
        elif owners[current] < 0:
            owners[current] = owner
            enqueue_neighbors(current, owner)
    return np.asarray(owners, dtype=np.int64)


def segment_texture_basins(
    *,
    triangulation: SupportTriangulation,
    unit_m_uvn: NDArray[np.float64],
    triangle_charges: NDArray[np.float64],
    q_total: float | None,
    boundary_qual: BoundaryQualification,
    config: TextureConfigV1,
) -> SegmentationPartitionResult:
    """Partition support triangles into disjoint core basins via seam-aware watershed."""
    areas = triangulation.triangle_areas_m2
    total_area = float(np.sum(areas))
    n_tri = len(triangulation.triangles)
    bg = estimate_background_state(
        triangulation=triangulation,
        unit_m_uvn=unit_m_uvn,
        triangle_charges=triangle_charges,
        boundary_qual=boundary_qual,
        config=config,
    )

    if bg.regime == "uniform" or n_tri == 0:
        return SegmentationPartitionResult(
            background=bg,
            basins=(),
            assigned_triangle_mask=np.zeros(n_tri, dtype=bool),
            total_area_m2=total_area,
            assigned_area_m2=0.0,
            unassigned_area_m2=total_area,
            q_total=q_total,
            q_assigned=0.0 if q_total is not None else None,
            q_unassigned_residual=q_total,
        )

    tris = triangulation.triangles
    tri_mn = np.mean(unit_m_uvn[tris, 2], axis=1)
    v_mn = unit_m_uvn[:, 2]
    h = triangulation.support.characteristic_cell_size_m
    neighbors = triangulation.triangle_neighbors
    pdom = triangulation.periodic_domain

    # Seed specification: (seed_triangles, seed_shifts_dict, polarity, is_ring, is_ambiguous, peak_uv, peak_abs_mn)
    seed_specs: list[
        tuple[list[int], dict[int, tuple[int, int]], int, bool, bool, tuple[float, float], float]
    ] = []

    if bg.regime == "out_of_plane":
        B = bg.normal_sign
        # Vertex foreground scalar s_v = -B * m_n - contour_level
        s_vert = -float(B) * v_mn - config.contour_level_mn
        tri_s_max = np.max(s_vert[tris], axis=1)
        tri_score = -float(B) * tri_mn

        core_mask = tri_s_max >= 0.0
        raw_comps = _find_connected_triangle_components(core_mask, triangulation)

        for comp_tris, comp_shifts in raw_comps:
            comp_idx_arr = np.asarray(comp_tris, dtype=np.int64)
            comp_area = float(np.sum(areas[comp_idx_arr]))
            peak_score = float(np.max(tri_score[comp_idx_arr]))
            if comp_area < 0.20 * h * h or peak_score < 0.15:
                continue

            # 1. Check skyrmionium ring first
            is_ring, ring_tris, ring_shifts, ring_center = _check_skyrmionium_ring_component(
                comp_tris, comp_shifts, triangulation, B, unit_m_uvn
            )
            if is_ring and ring_center is not None:
                seed_specs.append(
                    (ring_tris, ring_shifts, B, True, False, ring_center, peak_score)
                )
                continue

            # 2. Check for multi-core splitting inside touching component via marker-seeded watershed
            _, _, _, unw_centroids = _unwrap_component_geometry(comp_tris, comp_shifts, triangulation)
            nms_r = max(2.5 * h, math.sqrt(comp_area / math.pi) * 0.28)
            markers, is_ambig = _detect_local_peaks_in_component(
                comp_tris,
                unw_centroids,
                tri_score,
                min_peak_score=max(0.25, config.core_threshold_mn * 0.7),
                nms_radius_m=nms_r,
                min_saddle_prominence=0.04,
            )
            if len(markers) <= 1:
                best_t = markers[0] if markers else comp_tris[0]
                loc_pos = comp_tris.index(best_t)
                p_uv = (float(unw_centroids[loc_pos, 0]), float(unw_centroids[loc_pos, 1]))
                seed_specs.append(
                    (comp_tris, comp_shifts, -B, False, is_ambig, p_uv, float(tri_score[best_t]))
                )
            else:
                # Marker-seeded priority watershed inside comp_tris!
                comp_set = set(comp_tris)
                owner_in_comp: dict[int, int] = {}
                shift_in_marker: dict[int, tuple[int, int]] = {}
                pq: list[tuple[float, float, int, int, tuple[int, int]]] = []
                marker_centers: list[tuple[float, float]] = []
                for m_id, m_tri in enumerate(markers):
                    loc_m = comp_tris.index(m_tri)
                    mc = (float(unw_centroids[loc_m, 0]), float(unw_centroids[loc_m, 1]))
                    marker_centers.append(mc)
                    # Push with (-score, dist_to_marker, m_id, tri, shift_rel_to_marker=(0,0))
                    heapq.heappush(pq, (-float(tri_score[m_tri]), 0.0, m_id, m_tri, (0, 0)))

                while pq:
                    _neg_sc, _dist, m_id, curr_t, curr_sh = heapq.heappop(pq)
                    if curr_t in owner_in_comp:
                        continue
                    owner_in_comp[curr_t] = m_id
                    shift_in_marker[curr_t] = curr_sh
                    mc = marker_centers[m_id]
                    for nb, (ds0, ds1) in neighbors[curr_t]:
                        if nb not in comp_set or nb in owner_in_comp:
                            continue
                        nxt_sh = (curr_sh[0] + ds0, curr_sh[1] + ds1)
                        sx, sy = pdom.shift_to_uv(nxt_sh) if pdom.is_periodic else (0.0, 0.0)
                        nb_c = triangulation.triangle_centroids_uv_m[nb]
                        # Distance in comp's unwrapped frame: convert nxt_sh relative to marker's comp_shift
                        m_base_sh = comp_shifts[markers[m_id]]
                        abs_sh = (m_base_sh[0] + nxt_sh[0], m_base_sh[1] + nxt_sh[1])
                        asx, asy = pdom.shift_to_uv(abs_sh) if pdom.is_periodic else (0.0, 0.0)
                        d_m = math.hypot(float(nb_c[0]) + asx - mc[0], float(nb_c[1]) + asy - mc[1])
                        heapq.heappush(pq, (-float(tri_score[nb]), d_m, m_id, nb, nxt_sh))

                for m_id, m_tri in enumerate(markers):
                    sub_tris = [t for t, ow in owner_in_comp.items() if ow == m_id]
                    sub_shifts = {t: shift_in_marker[t] for t in sub_tris}
                    # Express peak_uv in marker's own shift=(0,0) frame!
                    m_cent = triangulation.triangle_centroids_uv_m[m_tri]
                    p_uv = (float(m_cent[0]), float(m_cent[1]))
                    seed_specs.append(
                        (sub_tris, sub_shifts, -B, False, is_ambig, p_uv, float(tri_score[m_tri]))
                    )

        # Tail mask for out-of-plane background: 1 - B * m_n > 1e-4 or non-trivial charge density
        q_dens = np.abs(triangle_charges) / np.maximum(areas, 1.0e-36)
        max_qd = float(np.max(q_dens)) if q_dens.size > 0 else 0.0
        tail_mask = ((1.0 - float(B) * tri_mn) > 1.0e-4) | (q_dens > 1.0e-4 * max_qd)

    else:
        # In-plane background (vortex, antivortex, vortex array, bimeron):
        # Detect positive (+m_n) and negative (-m_n) out-of-plane core peaks separately!
        core_floor = min(0.18, 0.5 * config.vortex_min_abs_mn)
        for pol in (1, -1):
            pol_score = float(pol) * tri_mn
            pol_mask = np.max(float(pol) * v_mn[tris], axis=1) >= core_floor
            pol_comps = _find_connected_triangle_components(pol_mask, triangulation)
            for comp_tris, comp_shifts in pol_comps:
                comp_idx_arr = np.asarray(comp_tris, dtype=np.int64)
                peak_val = float(np.max( float(pol) * v_mn[tris[comp_idx_arr]] ))
                if peak_val < config.vortex_min_abs_mn:
                    continue
                _, _, _, unw_centroids = _unwrap_component_geometry(
                    comp_tris, comp_shifts, triangulation
                )
                nms_r = 2.8 * h
                markers, is_ambig = _detect_local_peaks_in_component(
                    comp_tris,
                    unw_centroids,
                    pol_score,
                    min_peak_score=0.75 * config.vortex_min_abs_mn,
                    nms_radius_m=nms_r,
                )
                if len(markers) <= 1:
                    best_t = markers[0] if markers else comp_tris[0]
                    # Re-zero shifts around best_t so seed triangle has shift (0, 0)
                    base_sh = comp_shifts[best_t]
                    norm_shifts = {
                        t: (sh[0] - base_sh[0], sh[1] - base_sh[1])
                        for t, sh in comp_shifts.items()
                    }
                    b_cent = triangulation.triangle_centroids_uv_m[best_t]
                    seed_specs.append(
                        (comp_tris, norm_shifts, pol, False, is_ambig, (float(b_cent[0]), float(b_cent[1])), peak_val)
                    )
                else:
                    comp_set = set(comp_tris)
                    owner_in_comp = {}
                    shift_in_marker = {}
                    pq = []
                    marker_centers = []
                    for m_id, m_tri in enumerate(markers):
                        loc_m = comp_tris.index(m_tri)
                        marker_centers.append(
                            (float(unw_centroids[loc_m, 0]), float(unw_centroids[loc_m, 1]))
                        )
                        heapq.heappush(pq, (-float(pol_score[m_tri]), 0.0, m_id, m_tri, (0, 0)))
                    while pq:
                        _neg_sc, _dist, m_id, curr_t, curr_sh = heapq.heappop(pq)
                        if curr_t in owner_in_comp:
                            continue
                        owner_in_comp[curr_t] = m_id
                        shift_in_marker[curr_t] = curr_sh
                        mc = marker_centers[m_id]
                        m_base_sh = comp_shifts[markers[m_id]]
                        for nb, (ds0, ds1) in neighbors[curr_t]:
                            if nb not in comp_set or nb in owner_in_comp:
                                continue
                            nxt_sh = (curr_sh[0] + ds0, curr_sh[1] + ds1)
                            abs_sh = (m_base_sh[0] + nxt_sh[0], m_base_sh[1] + nxt_sh[1])
                            asx, asy = pdom.shift_to_uv(abs_sh) if pdom.is_periodic else (0.0, 0.0)
                            nb_c = triangulation.triangle_centroids_uv_m[nb]
                            d_m = math.hypot(float(nb_c[0]) + asx - mc[0], float(nb_c[1]) + asy - mc[1])
                            heapq.heappush(pq, (-float(pol_score[nb]), d_m, m_id, nb, nxt_sh))
                    for m_id, m_tri in enumerate(markers):
                        sub_tris = [t for t, ow in owner_in_comp.items() if ow == m_id]
                        sub_shifts = {t: shift_in_marker[t] for t in sub_tris}
                        m_cent = triangulation.triangle_centroids_uv_m[m_tri]
                        sub_peak = float(np.max(float(pol) * v_mn[tris[np.asarray(sub_tris, dtype=np.int64)]]))
                        seed_specs.append(
                            (sub_tris, sub_shifts, pol, False, is_ambig, (float(m_cent[0]), float(m_cent[1])), sub_peak)
                        )

        q_dens = np.abs(triangle_charges) / np.maximum(areas, 1.0e-36)
        max_qd = float(np.max(q_dens)) if q_dens.size > 0 else 0.0
        tail_mask = (np.abs(tri_mn) > 0.01) | (q_dens > 1.0e-3 * max_qd)

    if not seed_specs:
        return SegmentationPartitionResult(
            background=bg,
            basins=(),
            assigned_triangle_mask=np.zeros(n_tri, dtype=bool),
            total_area_m2=total_area,
            assigned_area_m2=0.0,
            unassigned_area_m2=total_area,
            q_total=q_total,
            q_assigned=0.0 if q_total is not None else None,
            q_unassigned_residual=q_total,
        )

    # Sort seed_specs deterministically by wrapped peak coordinates so basin numbering is permutation-invariant!
    def _seed_sort_key(item: tuple[list[int], dict[int, tuple[int, int]], int, bool, bool, tuple[float, float], float]) -> tuple[float, float, int]:
        w_uv, _ = pdom.wrap_point(item[5])
        return (round(w_uv[0], 15), round(w_uv[1], 15), item[2])

    seed_specs.sort(key=_seed_sort_key)

    # Multi-source geodesic/Euclidean Voronoi-watershed expansion of tail triangles from core interiors!
    tri_owner = np.full(n_tri, -1, dtype=np.int64)
    tri_shift = np.zeros((n_tri, 2), dtype=np.int64)
    expand_pq: list[tuple[float, int, int, tuple[int, int]]] = []

    for b_idx, (c_tris, c_shifts, _pol, _ring, _amb, _puv, _pmn) in enumerate(seed_specs):
        for t in c_tris:
            if tri_owner[t] == -1:
                tri_owner[t] = b_idx
                sh = c_shifts[t]
                tri_shift[t, 0] = sh[0]
                tri_shift[t, 1] = sh[1]

    accelerated = None
    # Bound temporary edge storage in the live worker. For larger meshes
    # and under memory pressure use the original queue directly.
    if (not pdom.is_periodic and 50_000 <= n_tri <= 1_048_576
            and len(seed_specs) >= 8 and not np.any(tri_shift)):
        try:
            accelerated = _expand_proven_nonperiodic_watershed(
                tri_owner, tail_mask, neighbors, triangulation.triangle_centroids_uv_m,
                [spec[5] for spec in seed_specs],
            )
        except MemoryError:
            accelerated = None
    if accelerated is not None:
        tri_owner = accelerated
    else:
        for b_idx, (c_tris, c_shifts, _pol, _ring, _amb, peak_uv, _pmn) in enumerate(seed_specs):
            for t in c_tris:
                if tri_owner[t] != b_idx:
                    continue
                sh = (int(tri_shift[t, 0]), int(tri_shift[t, 1]))
                for nb, (ds0, ds1) in neighbors[t]:
                    if tri_owner[nb] != -1 or not tail_mask[nb]:
                        continue
                    nxt_sh = (sh[0] + ds0, sh[1] + ds1)
                    sx, sy = pdom.shift_to_uv(nxt_sh) if pdom.is_periodic else (0.0, 0.0)
                    nb_c = triangulation.triangle_centroids_uv_m[nb]
                    dist = math.hypot(float(nb_c[0]) + sx - peak_uv[0], float(nb_c[1]) + sy - peak_uv[1])
                    heapq.heappush(expand_pq, (dist, b_idx, nb, nxt_sh))

        while expand_pq:
            dist, b_idx, curr_t, curr_sh = heapq.heappop(expand_pq)
            if tri_owner[curr_t] != -1:
                continue
            tri_owner[curr_t] = b_idx
            tri_shift[curr_t, 0] = curr_sh[0]
            tri_shift[curr_t, 1] = curr_sh[1]
            peak_uv = seed_specs[b_idx][5]
            for nb, (ds0, ds1) in neighbors[curr_t]:
                if tri_owner[nb] != -1 or not tail_mask[nb]:
                    continue
                nxt_sh = (curr_sh[0] + ds0, curr_sh[1] + ds1)
                sx, sy = pdom.shift_to_uv(nxt_sh) if pdom.is_periodic else (0.0, 0.0)
                nb_c = triangulation.triangle_centroids_uv_m[nb]
                nxt_d = math.hypot(float(nb_c[0]) + sx - peak_uv[0], float(nb_c[1]) + sy - peak_uv[1])
                heapq.heappush(expand_pq, (nxt_d, b_idx, nb, nxt_sh))

    # Stable grouping preserves the ascending triangle order used by each
    # basin without rescanning the entire mesh once per seed.
    assigned_indices = np.flatnonzero(tri_owner >= 0)
    assigned_owners = tri_owner[assigned_indices]
    counts = np.bincount(assigned_owners, minlength=len(seed_specs))
    grouped = assigned_indices[np.argsort(assigned_owners, kind="stable")]
    cuts = np.concatenate(([0], np.cumsum(counts)))
    basins: list[SegmentedCoreBasin] = []
    for b_idx, (c_tris, _c_shifts, pol, is_ring, is_ambig, peak_uv, peak_mn) in enumerate(seed_specs):
        b_tris_list = grouped[cuts[b_idx]:cuts[b_idx + 1]].tolist()
        if not b_tris_list:
            continue
        b_shifts_dict = {t: (int(tri_shift[t, 0]), int(tri_shift[t, 1])) for t in b_tris_list}
        b_idx_arr, b_sh_arr, unw_corners, unw_centroids = _unwrap_component_geometry(
            b_tris_list, b_shifts_dict, triangulation
        )
        core_owned = [t for t in c_tris if tri_owner[t] == b_idx]
        basins.append(
            SegmentedCoreBasin(
                basin_index=b_idx,
                core_polarity=pol,
                is_ring_candidate=is_ring,
                is_ambiguous_split=is_ambig,
                peak_uv_m=peak_uv,
                peak_abs_mn=peak_mn,
                core_triangle_indices=np.asarray(core_owned, dtype=np.int64),
                basin_triangle_indices=b_idx_arr,
                basin_triangle_shifts=b_sh_arr,
                unwrapped_basin_corners_uv_m=unw_corners,
                unwrapped_basin_centroids_uv_m=unw_centroids,
            )
        )

    assigned_mask = tri_owner >= 0
    assigned_area = float(np.sum(areas[assigned_mask]))
    unassigned_area = max(0.0, total_area - assigned_area)

    if q_total is not None:
        q_ass = math.fsum(float(v) for v in triangle_charges[assigned_mask])
        q_res: float | None = float(q_total - q_ass)
    else:
        q_ass = None
        q_res = None

    return SegmentationPartitionResult(
        background=bg,
        basins=tuple(basins),
        assigned_triangle_mask=assigned_mask,
        total_area_m2=total_area,
        assigned_area_m2=assigned_area,
        unassigned_area_m2=unassigned_area,
        q_total=q_total,
        q_assigned=q_ass,
        q_unassigned_residual=q_res,
    )
