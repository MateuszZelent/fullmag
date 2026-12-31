"""Object-scoped FDM 4-corner plaquette supports and exact FEM Tet4 P1 planar sectioning."""

from __future__ import annotations

from collections import deque
from dataclasses import dataclass, replace
import math
from typing import Any, Literal, Mapping, Sequence

import numpy as np
from numpy.typing import NDArray

from .models import (
    QualityCode,
    TextureFrameV1,
    TextureSupportV1,
    array_sha256,
    deterministic_id,
    merge_reason_codes,
    primary_quality,
)
from .periodic import PeriodicDomain2D
from .sources import canonical_plane_frame


class UnsupportedGeometryError(ValueError):
    """Raised when a support violates object ownership, element-order, or discretization gates."""

    def __init__(self, message: str, *, reason_code: QualityCode = "unsupported_geometry") -> None:
        super().__init__(message)
        self.reason_code = reason_code


@dataclass(frozen=True)
class SupportTopologyQualification:
    """Pure combinatorial qualification matching ``topological_charge.rs::qualify_support_topology``."""

    connected_component_count: int
    boundary_edge_count: int
    boundary_loop_count: int
    euler_characteristic: int
    duplicate_triangle_count: int
    nonmanifold_edge_count: int
    orientation_mismatch_count: int
    invalid_triangle_count: int

    @property
    def is_manifold(self) -> bool:
        return (
            self.duplicate_triangle_count == 0
            and self.nonmanifold_edge_count == 0
            and self.orientation_mismatch_count == 0
            and self.invalid_triangle_count == 0
        )

    @property
    def is_single_disk(self) -> bool:
        return (
            self.is_manifold
            and self.connected_component_count == 1
            and self.boundary_loop_count == 1
            and self.euler_characteristic == 1
        )


@dataclass(frozen=True)
class SupportTriangulation:
    """Explicitly oriented triangle mesh for unified FDM and FEM P1 measurement."""

    support: TextureSupportV1
    vertices_uv_m: NDArray[np.float64]  # (N_v, 2)
    vertices_xyz_m: NDArray[np.float64]  # (N_v, 3)
    triangles: NDArray[np.int64]  # (N_t, 3) indices into vertices
    # Local unwrapped triangle corner coordinates (N_t, 3, 2) so periodic seam triangles have exact local geometry
    triangle_corners_uv_m: NDArray[np.float64]
    triangle_areas_m2: NDArray[np.float64]  # (N_t,) positive areas
    triangle_centroids_uv_m: NDArray[np.float64]  # (N_t, 2)
    # Adjacency list: neighbors[t] = list of (neighbor_tri_idx, (d_shift_0, d_shift_1))
    # where neighbor_unwrapped = neighbor_local + shift_to_uv(acc_shift + d_shift)
    triangle_neighbors: tuple[tuple[tuple[int, tuple[int, int]], ...], ...]
    boundary_triangle_mask: NDArray[np.bool_]  # (N_t,) triangles incident to physical material boundary
    boundary_edges: NDArray[np.int64]  # (N_be, 2) directed boundary edges
    qualification: SupportTopologyQualification
    periodic_domain: PeriodicDomain2D


def qualify_support_topology(
    vertex_count: int,
    triangles: NDArray[np.int64] | Sequence[Sequence[int]],
) -> tuple[SupportTopologyQualification, NDArray[np.int64], list[list[int]]]:
    """Qualify triangle incidence, manifoldness, orientation, and boundary loops."""
    tris = np.asarray(triangles, dtype=np.int64)
    if tris.ndim != 2 or (tris.size > 0 and tris.shape[1] != 3):
        raise ValueError("triangles must have shape (N_tri, 3)")

    n_tri = len(tris)
    edges: dict[tuple[int, int], list[tuple[int, int, int]]] = {}
    tri_adj: list[list[int]] = [[] for _ in range(n_tri)]
    used_vertices: set[int] = set()
    canonical_tris: set[tuple[int, int, int]] = set()
    duplicate_count = 0
    invalid_count = 0

    for t_idx in range(n_tri):
        a, b, c = int(tris[t_idx, 0]), int(tris[t_idx, 1]), int(tris[t_idx, 2])
        if a < 0 or b < 0 or c < 0 or a >= vertex_count or b >= vertex_count or c >= vertex_count:
            invalid_count += 1
            continue
        if a == b or b == c or c == a:
            invalid_count += 1
            continue
        canon = tuple(sorted((a, b, c)))
        if canon in canonical_tris:
            duplicate_count += 1
        else:
            canonical_tris.add(canon)  # type: ignore[arg-type]
        used_vertices.update((a, b, c))
        for u, v in ((a, b), (b, c), (c, a)):
            key = (u, v) if u < v else (v, u)
            edges.setdefault(key, []).append((t_idx, u, v))

    boundary_edges_list: list[tuple[int, int]] = []
    nonmanifold_count = 0
    orientation_mismatch_count = 0

    for incidence in edges.values():
        if len(incidence) == 1:
            _, u, v = incidence[0]
            boundary_edges_list.append((u, v))
        elif len(incidence) == 2:
            (t1, u1, v1), (t2, u2, v2) = incidence
            tri_adj[t1].append(t2)
            tri_adj[t2].append(t1)
            if u1 != v2 or v1 != u2:
                orientation_mismatch_count += 1
        else:
            nonmanifold_count += 1
            for i in range(len(incidence)):
                for j in range(i + 1, len(incidence)):
                    t1 = incidence[i][0]
                    t2 = incidence[j][0]
                    tri_adj[t1].append(t2)
                    tri_adj[t2].append(t1)

    visited = [False] * n_tri
    comp_count = 0
    for t_idx in range(n_tri):
        if visited[t_idx]:
            continue
        a, b, c = int(tris[t_idx, 0]), int(tris[t_idx, 1]), int(tris[t_idx, 2])
        if a < 0 or b < 0 or c < 0 or a >= vertex_count or b >= vertex_count or c >= vertex_count:
            continue
        if a == b or b == c or c == a:
            continue
        comp_count += 1
        visited[t_idx] = True
        queue = deque([t_idx])
        while queue:
            curr = queue.popleft()
            for nb in tri_adj[curr]:
                if not visited[nb]:
                    visited[nb] = True
                    queue.append(nb)

    b_adj: dict[int, list[int]] = {}
    for u, v in boundary_edges_list:
        b_adj.setdefault(u, []).append(v)
        b_adj.setdefault(v, []).append(u)
    visited_bv: set[int] = set()
    b_loops = 0
    for bv in b_adj:
        if bv in visited_bv:
            continue
        b_loops += 1
        visited_bv.add(bv)
        q_bv = deque([bv])
        while q_bv:
            curr = q_bv.popleft()
            for nb in b_adj.get(curr, ()):
                if nb not in visited_bv:
                    visited_bv.add(nb)
                    q_bv.append(nb)

    euler = len(used_vertices) - len(edges) + (n_tri - invalid_count)
    qual = SupportTopologyQualification(
        connected_component_count=comp_count,
        boundary_edge_count=len(boundary_edges_list),
        boundary_loop_count=b_loops,
        euler_characteristic=euler,
        duplicate_triangle_count=duplicate_count,
        nonmanifold_edge_count=nonmanifold_count,
        orientation_mismatch_count=orientation_mismatch_count,
        invalid_triangle_count=invalid_count,
    )
    b_arr = (
        np.asarray(boundary_edges_list, dtype=np.int64)
        if boundary_edges_list
        else np.empty((0, 2), dtype=np.int64)
    )
    return qual, b_arr, tri_adj


# ---------------------------------------------------------------------------
# FDM 4-corner plaquette support builder
# ---------------------------------------------------------------------------


def bind_fdm_object_mask(
    support: TextureSupportV1,
    *,
    object_ids_grid: NDArray[Any] | Mapping[str, NDArray[np.bool_]] | None = None,
    multi_object_scene: bool = False,
) -> TextureSupportV1:
    """Bind an explicit ``object_id`` mask to an FDM support, failing closed if missing in multi-object scenes."""
    if support.discretization != "fdm" or support.grid_shape_uv is None:
        raise UnsupportedGeometryError("bind_fdm_object_mask requires an FDM grid support")
    nu, nv = support.grid_shape_uv

    if object_ids_grid is None:
        if multi_object_scene and support.active_mask is None:
            raise UnsupportedGeometryError(
                f"Multi-object FDM grid requires an explicit object mask for object_id={support.object_id!r}"
            )
        return support

    if isinstance(object_ids_grid, Mapping):
        if support.object_id not in object_ids_grid:
            raise UnsupportedGeometryError(
                f"object_id={support.object_id!r} not found in FDM object mask map"
            )
        mask = np.asarray(object_ids_grid[support.object_id], dtype=bool)
    else:
        arr = np.asarray(object_ids_grid)
        mask = arr == support.object_id

    if mask.shape != (nv, nu):
        raise UnsupportedGeometryError(
            f"Object mask shape {mask.shape} does not match support (nv, nu)={(nv, nu)}"
        )
    if support.active_mask is not None:
        mask = mask & np.asarray(support.active_mask, dtype=bool)
    if not np.any(mask):
        raise UnsupportedGeometryError(
            f"Object mask for object_id={support.object_id!r} contains zero active cells"
        )

    new_id = deterministic_id("sup", support.support_id, support.object_id, array_sha256(mask))
    return replace(support, support_id=new_id, active_mask=mask)


def build_fem_support_triangulation(
    support: TextureSupportV1, magnetization: NDArray[np.float64] | None = None,
) -> SupportTriangulation:
    """Build the cut-mesh graph, pairing translated boundary edges for explicit PBC."""
    if support.discretization != "fem_p1" or support.vertices_uv_m is None or support.triangles is None:
        raise UnsupportedGeometryError("FEM P1 support requires cut vertices and triangles")
    uv = np.asarray(support.vertices_uv_m, dtype=np.float64)
    tri = np.asarray(support.triangles, dtype=np.int64)
    xyz = (np.asarray(support.vertices_xyz_m, dtype=np.float64)
           if support.vertices_xyz_m is not None
           else np.asarray([support.uv_to_xyz(float(u), float(v)) for u, v in uv]))
    qual, edges, raw_adj = qualify_support_topology(len(uv), tri)
    if not qual.is_manifold:
        raise UnsupportedGeometryError("FEM P1 cut support is non-manifold")
    corners = uv[tri]
    areas = 0.5 * np.abs(
        (corners[:, 1, 0] - corners[:, 0, 0]) * (corners[:, 2, 1] - corners[:, 0, 1])
        - (corners[:, 1, 1] - corners[:, 0, 1]) * (corners[:, 2, 0] - corners[:, 0, 0])
    )
    neighbors = [[(nb, (0, 0)) for nb in row] for row in raw_adj]
    edge_owner = {}
    for ti, t in enumerate(tri):
        for a, b in ((t[0], t[1]), (t[1], t[2]), (t[2], t[0])):
            edge_owner.setdefault(tuple(sorted((int(a), int(b)))), []).append(ti)
    physical = {tuple(sorted(map(int, e))): tuple(map(int, e)) for e in edges}
    if any(support.periodic_axes) and len(uv):
        domain = PeriodicDomain2D.from_support(support)
        scale = max(float(np.max(np.ptp(uv, axis=0))), 1e-30)
        origin = np.min(uv, axis=0)
        tol = scale * 1e-8
        def point_key(point: NDArray[np.float64]) -> tuple[int, int]:
            return tuple(np.rint((point - origin) / tol).astype(np.int64))  # type: ignore[return-value]
        def edge_key(a: NDArray[np.float64], b: NDArray[np.float64]) -> tuple[Any, Any]:
            return tuple(sorted((point_key(a), point_key(b))))  # type: ignore[return-value]
        lookup = {edge_key(uv[a], uv[b]): (a, b) for a, b in physical.values()}
        paired = set()
        for key, (a, b) in list(physical.items()):
            if key in paired:
                continue
            for axis, enabled in enumerate(support.periodic_axes):
                if not enabled:
                    continue
                for sign in (-1, 1):
                    shift = (sign, 0) if axis == 0 else (0, sign)
                    delta = np.asarray(domain.shift_to_uv(shift))
                    other = lookup.get(edge_key(uv[a] + delta, uv[b] + delta))
                    if other is None:
                        continue
                    c, d = other
                    okey = tuple(sorted((c, d)))
                    if okey == key or okey in paired:
                        continue
                    if np.linalg.norm(uv[a] + delta - uv[c]) > tol:
                        c, d = d, c
                    if (np.linalg.norm(uv[a] + delta - uv[c]) > 2 * tol
                            or np.linalg.norm(uv[b] + delta - uv[d]) > 2 * tol):
                        continue
                    if magnetization is not None and not np.allclose(
                        magnetization[[a, b]], magnetization[[c, d]], atol=1e-6, rtol=1e-6
                    ):
                        raise UnsupportedGeometryError("Magnetization differs across a periodic FEM seam")
                    i, j = edge_owner[key][0], edge_owner[okey][0]
                    neighbors[i].append((j, (-shift[0], -shift[1])))
                    neighbors[j].append((i, shift))
                    paired.update((key, okey))
        physical = {key: edge for key, edge in physical.items() if key not in paired}
    b_edges = np.asarray(list(physical.values()), dtype=np.int64).reshape((-1, 2))
    b_mask = np.zeros(len(tri), dtype=bool)
    for key in physical:
        b_mask[edge_owner[key]] = True
    return SupportTriangulation(
        support=support, vertices_uv_m=uv, vertices_xyz_m=xyz, triangles=tri,
        triangle_corners_uv_m=corners, triangle_areas_m2=areas,
        triangle_centroids_uv_m=np.mean(corners, axis=1),
        triangle_neighbors=tuple(tuple(row) for row in neighbors),
        boundary_triangle_mask=b_mask, boundary_edges=b_edges, qualification=qual,
        periodic_domain=PeriodicDomain2D.from_support(support),
    )


def build_fdm_support_triangulation(support: TextureSupportV1) -> SupportTriangulation:
    """Build 4-corner-owned FDM plaquette triangulation matching ``0940`` §3.4 and ``skyrmion.py``."""
    if support.discretization != "fdm" or support.grid_shape_uv is None or support.cell_size_uv_m is None:
        raise UnsupportedGeometryError("FDM triangulation requires grid_shape_uv and cell_size_uv_m")

    nu, nv = support.grid_shape_uv
    du, dv = support.cell_size_uv_m
    if nu < 2 or nv < 2:
        raise UnsupportedGeometryError(f"FDM support requires at least 2x2 cells, got {(nu, nv)}")

    pdom = PeriodicDomain2D.from_support(support)
    u0, v0 = pdom.origin_uv_m
    u_coords = u0 + (np.arange(nu, dtype=np.float64) + 0.5) * du
    v_coords = v0 + (np.arange(nv, dtype=np.float64) + 0.5) * dv
    uu, vv = np.meshgrid(u_coords, v_coords)  # (nv, nu)
    vertices_uv = np.column_stack((uu.ravel(), vv.ravel()))

    s = support.slice_coordinate_m
    u_ax = np.asarray(support.u_axis, dtype=np.float64)
    v_ax = np.asarray(support.v_axis, dtype=np.float64)
    n_ax = np.asarray(support.normal_axis, dtype=np.float64)
    vertices_xyz = (
        vertices_uv[:, 0:1] * u_ax[None, :]
        + vertices_uv[:, 1:2] * v_ax[None, :]
        + s * n_ax[None, :]
    )

    p_u, p_v = support.periodic_axes
    max_i = nu if p_u else (nu - 1)
    max_j = nv if p_v else (nv - 1)

    mask = support.active_mask
    if mask is not None:
        mask_arr = np.asarray(mask, dtype=bool)
        if mask_arr.shape != (nv, nu):
            raise UnsupportedGeometryError(
                f"active_mask shape {mask_arr.shape} does not match (nv, nu)={(nv, nu)}"
            )
    else:
        mask_arr = None

    i_idx = np.arange(max_i, dtype=np.int64)
    j_idx = np.arange(max_j, dtype=np.int64)
    ii, jj = np.meshgrid(i_idx, j_idx)  # (max_j, max_i)
    ii_next = (ii + 1) % nu
    jj_next = (jj + 1) % nv

    if mask_arr is not None:
        # Strict 4-corner plaquette ownership (0940 §3.4)
        valid_plaq = (
            mask_arr[jj, ii]
            & mask_arr[jj, ii_next]
            & mask_arr[jj_next, ii_next]
            & mask_arr[jj_next, ii]
        )
    else:
        valid_plaq = np.ones((max_j, max_i), dtype=bool)

    valid_js, valid_is = np.nonzero(valid_plaq)
    n_plaq = len(valid_is)
    if n_plaq == 0:
        raise UnsupportedGeometryError(
            f"No valid 4-corner plaquettes owned by object_id={support.object_id!r}"
        )

    i0 = valid_is
    i1 = (valid_is + 1) % nu
    j0 = valid_js
    j1 = (valid_js + 1) % nv

    p00 = j0 * nu + i0
    p10 = j0 * nu + i1
    p11 = j1 * nu + i1
    p01 = j1 * nu + i0

    # Two CCW triangles per plaquette: t0 = (p00, p10, p11), t1 = (p00, p11, p01)
    n_tri = 2 * n_plaq
    triangles = np.empty((n_tri, 3), dtype=np.int64)
    triangles[0::2, 0] = p00
    triangles[0::2, 1] = p10
    triangles[0::2, 2] = p11
    triangles[1::2, 0] = p00
    triangles[1::2, 1] = p11
    triangles[1::2, 2] = p01

    # Local unwrapped corner coordinates for each plaquette so seam plaquettes have exact du x dv geometry!
    # Notice for oblique periodic vectors, wrapping i = nu-1 -> nu shifts by period_vector_0!
    wrap_u = (valid_is == nu - 1) & p_u
    wrap_v = (valid_js == nv - 1) & p_v

    c00 = vertices_uv[p00].copy()
    c10 = vertices_uv[p10].copy()
    c11 = vertices_uv[p11].copy()
    c01 = vertices_uv[p01].copy()

    if np.any(wrap_u):
        su_x, su_y = pdom.shift_to_uv((1, 0))
        c10[wrap_u, 0] += su_x
        c10[wrap_u, 1] += su_y
        c11[wrap_u, 0] += su_x
        c11[wrap_u, 1] += su_y
    if np.any(wrap_v):
        sv_x, sv_y = pdom.shift_to_uv((0, 1))
        c01[wrap_v, 0] += sv_x
        c01[wrap_v, 1] += sv_y
        c11[wrap_v, 0] += sv_x
        c11[wrap_v, 1] += sv_y

    corners = np.empty((n_tri, 3, 2), dtype=np.float64)
    corners[0::2, 0] = c00
    corners[0::2, 1] = c10
    corners[0::2, 2] = c11
    corners[1::2, 0] = c00
    corners[1::2, 1] = c11
    corners[1::2, 2] = c01

    areas = 0.5 * np.abs(
        (corners[:, 1, 0] - corners[:, 0, 0]) * (corners[:, 2, 1] - corners[:, 0, 1])
        - (corners[:, 1, 1] - corners[:, 0, 1]) * (corners[:, 2, 0] - corners[:, 0, 0])
    )
    centroids = np.mean(corners, axis=1)

    # Map (j, i) -> plaquette index k for O(1) exact neighbor & periodic-shift graph construction!
    plaq_lookup = np.full((max_j, max_i), -1, dtype=np.int64)
    plaq_lookup[valid_js, valid_is] = np.arange(n_plaq, dtype=np.int64)

    neighbors_list: list[tuple[tuple[int, tuple[int, int]], ...]] = [() for _ in range(n_tri)]
    boundary_tri_mask = np.zeros(n_tri, dtype=bool)
    b_edges: list[tuple[int, int]] = []

    for k in range(n_plaq):
        ci = int(valid_is[k])
        cj = int(valid_js[k])
        t_low = 2 * k      # (p00, p10, p11): bottom-right triangle (edges: bottom p00->p10, right p10->p11, diag p11->p00)
        t_high = 2 * k + 1  # (p00, p11, p01): top-left triangle (edges: diag p00->p11, top p11->p01, left p01->p00)

        nb_low: list[tuple[int, tuple[int, int]]] = [(t_high, (0, 0))]
        nb_high: list[tuple[int, tuple[int, int]]] = [(t_low, (0, 0))]

        # Bottom neighbor of t_low: (cj - 1, ci), triangle t_high of bottom plaquette
        if cj > 0:
            kb = int(plaq_lookup[cj - 1, ci])
            if kb >= 0:
                nb_low.append((2 * kb + 1, (0, 0)))
            else:
                boundary_tri_mask[t_low] = True
                b_edges.append((int(p00[k]), int(p10[k])))
        elif p_v:
            kb = int(plaq_lookup[max_j - 1, ci])
            if kb >= 0:
                nb_low.append((2 * kb + 1, (0, -1)))
            else:
                boundary_tri_mask[t_low] = True
                b_edges.append((int(p00[k]), int(p10[k])))
        else:
            boundary_tri_mask[t_low] = True
            b_edges.append((int(p00[k]), int(p10[k])))

        # Right neighbor of t_low: (cj, ci + 1), triangle t_high of right plaquette
        if ci + 1 < max_i:
            kr = int(plaq_lookup[cj, ci + 1])
            if kr >= 0:
                # Note: if ci == nu - 1 (only when p_u is True, since max_i == nu),
                # ci + 1 < max_i is False, handled in elif p_u below!
                nb_low.append((2 * kr + 1, (0, 0)))
            else:
                boundary_tri_mask[t_low] = True
                b_edges.append((int(p10[k]), int(p11[k])))
        elif p_u:
            kr = int(plaq_lookup[cj, 0])
            if kr >= 0:
                # Plaquettes k (at nu-1) has right edge at u=L_u; neighbor kr (at 0) is at u=0, so shift +1 along u!
                nb_low.append((2 * kr + 1, (1, 0)))
            else:
                boundary_tri_mask[t_low] = True
                b_edges.append((int(p10[k]), int(p11[k])))
        else:
            boundary_tri_mask[t_low] = True
            b_edges.append((int(p10[k]), int(p11[k])))

        # Top neighbor of t_high: (cj + 1, ci), triangle t_low of top plaquette
        if cj + 1 < max_j:
            kt = int(plaq_lookup[cj + 1, ci])
            if kt >= 0:
                nb_high.append((2 * kt, (0, 0)))
            else:
                boundary_tri_mask[t_high] = True
                b_edges.append((int(p11[k]), int(p01[k])))
        elif p_v:
            kt = int(plaq_lookup[0, ci])
            if kt >= 0:
                nb_high.append((2 * kt, (0, 1)))
            else:
                boundary_tri_mask[t_high] = True
                b_edges.append((int(p11[k]), int(p01[k])))
        else:
            boundary_tri_mask[t_high] = True
            b_edges.append((int(p11[k]), int(p01[k])))

        # Left neighbor of t_high: (cj, ci - 1), triangle t_low of left plaquette
        if ci > 0:
            kl = int(plaq_lookup[cj, ci - 1])
            if kl >= 0:
                nb_high.append((2 * kl, (0, 0)))
            else:
                boundary_tri_mask[t_high] = True
                b_edges.append((int(p01[k]), int(p00[k])))
        elif p_u:
            kl = int(plaq_lookup[cj, max_i - 1])
            if kl >= 0:
                nb_high.append((2 * kl, (-1, 0)))
            else:
                boundary_tri_mask[t_high] = True
                b_edges.append((int(p01[k]), int(p00[k])))
        else:
            boundary_tri_mask[t_high] = True
            b_edges.append((int(p01[k]), int(p00[k])))

        neighbors_list[t_low] = tuple(nb_low)
        neighbors_list[t_high] = tuple(nb_high)

    qual, _, _ = qualify_support_topology(len(vertices_uv), triangles)
    b_arr = np.asarray(b_edges, dtype=np.int64) if b_edges else np.empty((0, 2), dtype=np.int64)

    return SupportTriangulation(
        support=support,
        vertices_uv_m=vertices_uv,
        vertices_xyz_m=vertices_xyz,
        triangles=triangles,
        triangle_corners_uv_m=corners,
        triangle_areas_m2=areas,
        triangle_centroids_uv_m=centroids,
        triangle_neighbors=tuple(neighbors_list),
        boundary_triangle_mask=boundary_tri_mask,
        boundary_edges=b_arr,
        qualification=qual,
        periodic_domain=pdom,
    )


# ---------------------------------------------------------------------------
# FEM Tet4 P1 exact plane-tetrahedron section builder (0940 §3.5–3.6)
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class FemP1SectionCut:
    """Result of cutting an object-scoped Tet4 P1 mesh with an oriented plane."""

    support: TextureSupportV1
    triangulation: SupportTriangulation | None
    cut_magnetization: NDArray[np.float64] | None  # (N_cut_verts, 3) interpolated & normalized
    frame: TextureFrameV1
    status: QualityCode
    message: str | None = None


def _validate_fem_p1_inputs(
    *,
    nodes_xyz_m: NDArray[Any],
    elements: NDArray[Any],
    nodal_magnetization: NDArray[Any],
    fe_order: int | None,
    element_type: str = "tet4",
    node_global_ids: NDArray[Any] | Sequence[int] | None = None,
    field_global_node_ids: NDArray[Any] | Sequence[int] | None = None,
    element_object_ids: Sequence[str] | NDArray[Any] | None = None,
    object_id: str = "default",
) -> tuple[
    NDArray[np.float64],
    NDArray[np.int64],
    NDArray[np.int64],
    dict[int, int],
    NDArray[np.float64],
]:
    if fe_order is None:
        raise UnsupportedGeometryError(
            "Missing fe_order provenance: FEM planar sectioning requires explicit fe_order == 1"
        )
    if isinstance(fe_order, bool) or int(fe_order) != 1:
        raise UnsupportedGeometryError(
            f"Unsupported FEM polynomial order fe_order={fe_order!r}; only Tet4 P1 (fe_order=1) is qualified"
        )
    if str(element_type).lower() != "tet4":
        raise UnsupportedGeometryError(
            f"Unsupported FEM element_type={element_type!r}; only 'tet4' is qualified (Prism6/Hex8 require separate contract)"
        )

    coords = np.asarray(nodes_xyz_m, dtype=np.float64)
    if coords.ndim != 2 or coords.shape[1] != 3 or len(coords) == 0:
        raise UnsupportedGeometryError(f"nodes_xyz_m must have shape (N_nodes, 3), got {coords.shape}")
    if not np.all(np.isfinite(coords)):
        raise UnsupportedGeometryError("nodes_xyz_m contains non-finite coordinates")

    tets = np.asarray(elements, dtype=np.int64)
    if tets.ndim != 2 or tets.shape[1] != 4 or len(tets) == 0:
        raise UnsupportedGeometryError(
            f"Tet4 elements must have shape (N_tet, 4), got {tets.shape}"
        )
    if np.any(tets < 0) or np.any(tets >= len(coords)):
        raise UnsupportedGeometryError("Element node indices out of bounds for nodes_xyz_m")

    if node_global_ids is None:
        g_ids = np.arange(len(coords), dtype=np.int64)
    else:
        g_ids = np.asarray(node_global_ids, dtype=np.int64)
        if g_ids.shape != (len(coords),):
            raise UnsupportedGeometryError("node_global_ids length must match nodes_xyz_m")
        if len(np.unique(g_ids)) != len(g_ids):
            raise UnsupportedGeometryError("node_global_ids must be unique")

    mag = np.asarray(nodal_magnetization, dtype=np.float64)
    if mag.ndim != 2 or mag.shape[1] != 3:
        raise UnsupportedGeometryError(
            f"nodal_magnetization must have shape (N_samples, 3), got {mag.shape}"
        )

    if field_global_node_ids is None:
        if len(mag) != len(coords):
            raise UnsupportedGeometryError(
                "Compact magnetic_only nodal field requires explicit field_global_node_ids mapping "
                f"(got {len(mag)} field samples for {len(coords)} mesh nodes)"
            )
        field_g_ids = g_ids
    else:
        field_g_ids = np.asarray(field_global_node_ids, dtype=np.int64)
        if field_g_ids.shape != (len(mag),):
            raise UnsupportedGeometryError(
                "field_global_node_ids length must match nodal_magnetization"
            )
        if len(np.unique(field_g_ids)) != len(field_g_ids):
            raise UnsupportedGeometryError("field_global_node_ids contains duplicate global IDs")

    if element_object_ids is not None:
        obj_arr = np.asarray(element_object_ids)
        if len(obj_arr) != len(tets):
            raise UnsupportedGeometryError("element_object_ids length must match elements")
        owned_mask = obj_arr == object_id
        if not np.any(owned_mask):
            raise UnsupportedGeometryError(
                f"No tetrahedra owned by object_id={object_id!r}"
            )
        object_tets = tets[owned_mask]
    else:
        object_tets = tets

    global_to_field_row: dict[int, int] = {
        int(gid): idx for idx, gid in enumerate(field_g_ids)
    }

    # Verify every mesh node referenced by the selected object's tetrahedra has a field sample!
    referenced_local_nodes = np.unique(object_tets)
    for loc_n in referenced_local_nodes:
        gid = int(g_ids[int(loc_n)])
        if gid not in global_to_field_row:
            raise UnsupportedGeometryError(
                f"Object {object_id!r} references global mesh node {gid}, which is missing from field_global_node_ids"
            )

    # Deterministically sort object tetrahedra by canonical sorted global node IDs (0940 §3.5)
    tet_global_keys = [
        tuple(sorted(int(g_ids[int(v)]) for v in row))
        for row in object_tets
    ]
    order = sorted(range(len(object_tets)), key=lambda i: tet_global_keys[i])
    object_tets_sorted = object_tets[order]

    return coords, object_tets_sorted, g_ids, global_to_field_row, mag


def _cut_active_tetrahedra_at_s(
    *,
    s_cut: float,
    active_tet_indices: Sequence[int],
    coords: NDArray[np.float64],
    node_s: NDArray[np.float64],
    s_tol: float,
    object_tets: NDArray[np.int64],
    g_ids: NDArray[np.int64],
    global_to_field_row: Mapping[int, int],
    mag: NDArray[np.float64],
    u_ax: NDArray[np.float64],
    v_ax: NDArray[np.float64],
    n_ax: NDArray[np.float64],
    resolved_plane: Literal["xy", "xz", "yz"],
    requested_plane: Literal["xy", "xz", "yz", "auto"],
    orientation_sign: Literal[1, -1],
    object_id: str,
    fe_order: int,
    mesh_revision: int | str | None,
    thickness_weight_m: float | None,
    sequence: int,
    source_id: str,
    source_time_s: float | None,
    time_kind: Literal["physical_s", "static", "relaxation_iteration", "assumed_1ps"],
) -> FemP1SectionCut:
    cut_key_to_idx: dict[tuple[Any, ...], int] = {}
    cut_keys_by_idx: list[tuple[Any, ...]] = []
    cut_xyz_list: list[tuple[float, float, float]] = []
    cut_uv_list: list[tuple[float, float]] = []
    cut_mag_list: list[tuple[float, float, float]] = []

    def _get_or_create_node_vertex(local_node: int) -> int:
        gid = int(g_ids[local_node])
        key: tuple[Any, ...] = (0, gid)
        existing = cut_key_to_idx.get(key)
        if existing is not None:
            return existing
        xyz = coords[local_node]
        u_val = float(np.dot(xyz, u_ax))
        v_val = float(np.dot(xyz, v_ax))
        m_vec = mag[global_to_field_row[gid]]
        idx = len(cut_xyz_list)
        cut_key_to_idx[key] = idx
        cut_keys_by_idx.append(key)
        cut_xyz_list.append((float(xyz[0]), float(xyz[1]), float(xyz[2])))
        cut_uv_list.append((u_val, v_val))
        cut_mag_list.append((float(m_vec[0]), float(m_vec[1]), float(m_vec[2])))
        return idx

    def _get_or_create_edge_vertex(loc_a: int, loc_b: int, da: float, db: float) -> int:
        ga = int(g_ids[loc_a])
        gb = int(g_ids[loc_b])
        if ga < gb:
            loc_lo, loc_hi = loc_a, loc_b
            g_lo, g_hi = ga, gb
            d_lo, d_hi = da, db
        else:
            loc_lo, loc_hi = loc_b, loc_a
            g_lo, g_hi = gb, ga
            d_lo, d_hi = db, da
        key: tuple[Any, ...] = (1, g_lo, g_hi)
        existing = cut_key_to_idx.get(key)
        if existing is not None:
            return existing
        t = -d_lo / (d_hi - d_lo)
        t = max(0.0, min(1.0, float(t)))
        one_minus_t = 1.0 - t
        xyz = one_minus_t * coords[loc_lo] + t * coords[loc_hi]
        u_val = float(np.dot(xyz, u_ax))
        v_val = float(np.dot(xyz, v_ax))
        m_lo = mag[global_to_field_row[g_lo]]
        m_hi = mag[global_to_field_row[g_hi]]
        m_interp = one_minus_t * m_lo + t * m_hi
        idx = len(cut_xyz_list)
        cut_key_to_idx[key] = idx
        cut_keys_by_idx.append(key)
        cut_xyz_list.append((float(xyz[0]), float(xyz[1]), float(xyz[2])))
        cut_uv_list.append((u_val, v_val))
        cut_mag_list.append((float(m_interp[0]), float(m_interp[1]), float(m_interp[2])))
        return idx

    tet_edges = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))
    seen_canonical_tris: set[tuple[int, int, int]] = set()
    tri_list: list[tuple[int, int, int]] = []

    for tet_idx in active_tet_indices:
        tet_nodes = object_tets[tet_idx]
        dists: list[float] = []
        for a in range(4):
            d = float(node_s[int(tet_nodes[a])] - s_cut)
            if abs(d) <= s_tol:
                d = 0.0
            dists.append(d)

        poly_verts: list[int] = []
        for a in range(4):
            if dists[a] == 0.0:
                v_idx = _get_or_create_node_vertex(int(tet_nodes[a]))
                if v_idx not in poly_verts:
                    poly_verts.append(v_idx)

        for a, b in tet_edges:
            da, db = dists[a], dists[b]
            if (da < 0.0 and db > 0.0) or (da > 0.0 and db < 0.0):
                v_idx = _get_or_create_edge_vertex(int(tet_nodes[a]), int(tet_nodes[b]), da, db)
                if v_idx not in poly_verts:
                    poly_verts.append(v_idx)

        if len(poly_verts) < 3:
            continue

        # Order polygon vertices counter-clockwise in canonical (u, v) frame!
        uvs = [cut_uv_list[v] for v in poly_verts]
        cu = sum(p[0] for p in uvs) / len(uvs)
        cv = sum(p[1] for p in uvs) / len(uvs)
        ordered = sorted(
            poly_verts,
            key=lambda v: math.atan2(cut_uv_list[v][1] - cv, cut_uv_list[v][0] - cu),
        )

        # Deterministic triangulation: for convex quad, start diagonal at vertex with smallest canonical key
        if len(ordered) == 4:
            min_pos = min(range(4), key=lambda pos: cut_keys_by_idx[ordered[pos]])
            ordered = ordered[min_pos:] + ordered[:min_pos]
            cand_tris = [(ordered[0], ordered[1], ordered[2]), (ordered[0], ordered[2], ordered[3])]
        elif len(ordered) == 3:
            cand_tris = [(ordered[0], ordered[1], ordered[2])]
        else:
            # Convex polygon with >4 vertices shouldn't happen for Tet4, fan defensively
            min_pos = min(range(len(ordered)), key=lambda pos: cut_keys_by_idx[ordered[pos]])
            ordered = ordered[min_pos:] + ordered[:min_pos]
            cand_tris = [(ordered[0], ordered[k], ordered[k + 1]) for k in range(1, len(ordered) - 1)]

        for i0, i1, i2 in cand_tris:
            p0, p1, p2 = cut_uv_list[i0], cut_uv_list[i1], cut_uv_list[i2]
            signed_area2 = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0])
            if abs(signed_area2) <= 1.0e-30:
                continue
            if signed_area2 < 0.0:
                i1, i2 = i2, i1
            canon = tuple(sorted((i0, i1, i2)))
            if canon in seen_canonical_tris:
                # Coincident tetrahedral face shared by two owned tetrahedra: deterministic deduplication (0940 §3.5 step 7)
                continue
            seen_canonical_tris.add(canon)  # type: ignore[arg-type]
            tri_list.append((i0, i1, i2))

    if not tri_list:
        sup_empty = TextureSupportV1(
            support_id=deterministic_id("sup", object_id, "fem_p1", resolved_plane, orientation_sign, s_cut, mesh_revision, "empty"),
            object_id=object_id,
            discretization="fem_p1",
            plane=resolved_plane,
            requested_plane=requested_plane,
            orientation_sign=orientation_sign,
            u_axis=(float(u_ax[0]), float(u_ax[1]), float(u_ax[2])),
            v_axis=(float(v_ax[0]), float(v_ax[1]), float(v_ax[2])),
            normal_axis=(float(n_ax[0]), float(n_ax[1]), float(n_ax[2])),
            layer_index=None,
            slice_coordinate_m=float(s_cut),
            thickness_weight_m=thickness_weight_m,
            slice_mode="fem_exact_plane",
            fe_order=fe_order,
            mesh_revision=mesh_revision,
            quality="unsupported_geometry",
            reason_codes=("unsupported_geometry",),
        )
        frm = TextureFrameV1.build(
            sequence=sequence,
            magnetization=None,
            support=sup_empty,
            source_id=source_id,
            source_time_s=source_time_s,
            time_kind=time_kind,
            mesh_revision=mesh_revision,
            quality="unsupported_geometry",
            reason_codes=("unsupported_geometry",),
        )
        return FemP1SectionCut(
            support=sup_empty,
            triangulation=None,
            cut_magnetization=None,
            frame=frm,
            status="unsupported_geometry",
            message=f"Plane s={s_cut:.6e} m does not intersect any positive-area triangles of object {object_id!r}",
        )

    verts_uv = np.asarray(cut_uv_list, dtype=np.float64)
    verts_xyz = np.asarray(cut_xyz_list, dtype=np.float64)
    tris = np.asarray(tri_list, dtype=np.int64)
    raw_cut_mag = np.asarray(cut_mag_list, dtype=np.float64)

    # Normalize interpolated P1 vectors at cut vertices (0940 §3.5 step 4 & §3.1 scaled norm)
    scale = np.max(np.abs(raw_cut_mag), axis=-1)
    valid_norm = np.isfinite(raw_cut_mag).all(axis=-1) & (scale > 0.0)
    unit_cut_mag = np.zeros_like(raw_cut_mag)
    if np.any(valid_norm):
        scaled = raw_cut_mag[valid_norm] / scale[valid_norm, None]
        snorm = np.linalg.norm(scaled, axis=-1)
        ok_sub = np.isfinite(snorm) & (scale[valid_norm] > 1.0e-12 / np.maximum(snorm, 1.0e-30))
        valid_indices = np.flatnonzero(valid_norm)
        good_indices = valid_indices[ok_sub]
        bad_indices = valid_indices[~ok_sub]
        unit_cut_mag[good_indices] = scaled[ok_sub] / snorm[ok_sub, None]
        valid_norm[bad_indices] = False
    # Leave invalid vertices as (0,0,0) so topology.py strictly flags invalid_vertex_count > 0!

    qual, b_edges, raw_adj = qualify_support_topology(len(verts_uv), tris)
    r_codes_list: list[QualityCode] = []
    if not qual.is_manifold:
        r_codes_list.append("unsupported_geometry")
    if not np.all(valid_norm):
        r_codes_list.append("not_identifiable")
    codes = merge_reason_codes(r_codes_list)
    sup_qual = primary_quality(codes, default="ok")

    sup = TextureSupportV1(
        support_id=deterministic_id(
            "sup",
            object_id,
            "fem_p1",
            resolved_plane,
            orientation_sign,
            s_cut,
            mesh_revision,
            array_sha256(verts_uv),
            array_sha256(tris),
        ),
        object_id=object_id,
        discretization="fem_p1",
        plane=resolved_plane,
        requested_plane=requested_plane,
        orientation_sign=orientation_sign,
        u_axis=(float(u_ax[0]), float(u_ax[1]), float(u_ax[2])),
        v_axis=(float(v_ax[0]), float(v_ax[1]), float(v_ax[2])),
        normal_axis=(float(n_ax[0]), float(n_ax[1]), float(n_ax[2])),
        layer_index=None,
        slice_coordinate_m=float(s_cut),
        thickness_weight_m=thickness_weight_m,
        slice_mode="fem_exact_plane",
        fe_order=fe_order,
        mesh_revision=mesh_revision,
        vertices_uv_m=verts_uv,
        vertices_xyz_m=verts_xyz,
        triangles=tris,
        quality=sup_qual,
        reason_codes=codes,
    )

    corners = verts_uv[tris]  # (N_t, 3, 2)
    areas = 0.5 * np.abs(
        (corners[:, 1, 0] - corners[:, 0, 0]) * (corners[:, 2, 1] - corners[:, 0, 1])
        - (corners[:, 1, 1] - corners[:, 0, 1]) * (corners[:, 2, 0] - corners[:, 0, 0])
    )
    centroids = np.mean(corners, axis=1)

    b_vert_set = set(int(x) for x in b_edges.ravel()) if b_edges.size > 0 else set()
    b_tri_mask = np.array(
        [
            (int(tris[t, 0]) in b_vert_set)
            or (int(tris[t, 1]) in b_vert_set)
            or (int(tris[t, 2]) in b_vert_set)
            for t in range(len(tris))
        ],
        dtype=bool,
    )
    tri_neighbors = tuple(
        tuple((nb, (0, 0)) for nb in raw_adj[t]) for t in range(len(tris))
    )

    triangulation = SupportTriangulation(
        support=sup,
        vertices_uv_m=verts_uv,
        vertices_xyz_m=verts_xyz,
        triangles=tris,
        triangle_corners_uv_m=corners,
        triangle_areas_m2=areas,
        triangle_centroids_uv_m=centroids,
        triangle_neighbors=tri_neighbors,
        boundary_triangle_mask=b_tri_mask,
        boundary_edges=b_edges,
        qualification=qual,
        periodic_domain=PeriodicDomain2D.from_support(sup),
    )
    frm = TextureFrameV1.build(
        sequence=sequence,
        magnetization=unit_cut_mag,
        support=sup,
        source_id=source_id,
        source_time_s=source_time_s,
        time_kind=time_kind,
        mesh_revision=mesh_revision,
        quality=sup_qual,
        reason_codes=codes,
    )
    return FemP1SectionCut(
        support=sup,
        triangulation=triangulation,
        cut_magnetization=unit_cut_mag,
        frame=frm,
        status=sup_qual,
    )


def cut_fem_p1_plane(
    *,
    nodes_xyz_m: NDArray[Any],
    elements: NDArray[Any],
    nodal_magnetization: NDArray[Any],
    fe_order: int | None = 1,
    element_type: str = "tet4",
    plane: str = "xy",
    slice_coordinate_m: float | None = None,
    orientation_sign: Literal[1, -1] = 1,
    object_id: str = "default",
    element_object_ids: Sequence[str] | NDArray[Any] | None = None,
    node_global_ids: NDArray[Any] | Sequence[int] | None = None,
    field_global_node_ids: NDArray[Any] | Sequence[int] | None = None,
    mesh_revision: int | str | None = None,
    sequence: int = 0,
    source_id: str = "src_fem_p1",
    source_time_s: float | None = None,
    time_kind: Literal["physical_s", "static", "relaxation_iteration", "assumed_1ps"] = "static",
) -> FemP1SectionCut:
    """Cut an object-scoped Tet4 P1 mesh with an exact physical plane ``s = n . x``."""
    coords, object_tets, g_ids, global_to_field_row, mag = _validate_fem_p1_inputs(
        nodes_xyz_m=nodes_xyz_m,
        elements=elements,
        nodal_magnetization=nodal_magnetization,
        fe_order=fe_order,
        element_type=element_type,
        node_global_ids=node_global_ids,
        field_global_node_ids=field_global_node_ids,
        element_object_ids=element_object_ids,
        object_id=object_id,
    )

    obj_nodes = np.unique(object_tets)
    obj_xyz = coords[obj_nodes]
    extents = tuple(float(np.max(obj_xyz[:, ax]) - np.min(obj_xyz[:, ax])) for ax in range(3))
    resolved_plane, requested_plane, u_t, v_t, n_t = canonical_plane_frame(
        plane, extents_xyz_m=extents, orientation_sign=orientation_sign  # type: ignore[arg-type]
    )
    _, _, _, _, n_canon_t = canonical_plane_frame(
        resolved_plane, orientation_sign=1
    )
    u_ax = np.asarray(u_t, dtype=np.float64)
    v_ax = np.asarray(v_t, dtype=np.float64)
    n_ax = np.asarray(n_t, dtype=np.float64)
    n_canon = np.asarray(n_canon_t, dtype=np.float64)

    # Evaluate plane position along the canonical normal axis so orientation_sign=-1 reverses
    # triangle orientation on the exact same physical plane!
    node_s = coords @ n_canon
    obj_s = node_s[obj_nodes]
    s_min = float(np.min(obj_s))
    s_max = float(np.max(obj_s))
    span_s = max(s_max - s_min, 1.0e-15)
    s_tol = 1.0e-14 * max(1.0, span_s)
    s_cut = 0.5 * (s_min + s_max) if slice_coordinate_m is None else float(slice_coordinate_m)

    tet_s = node_s[object_tets]  # (N_tet, 4)
    tet_min = np.min(tet_s, axis=1) - s_tol
    tet_max = np.max(tet_s, axis=1) + s_tol
    active = np.flatnonzero((tet_min <= s_cut) & (s_cut <= tet_max)).tolist()

    return _cut_active_tetrahedra_at_s(
        s_cut=s_cut,
        active_tet_indices=active,
        coords=coords,
        node_s=node_s,
        s_tol=s_tol,
        object_tets=object_tets,
        g_ids=g_ids,
        global_to_field_row=global_to_field_row,
        mag=mag,
        u_ax=u_ax,
        v_ax=v_ax,
        n_ax=n_ax,
        resolved_plane=resolved_plane,
        requested_plane=requested_plane,
        orientation_sign=orientation_sign,
        object_id=object_id,
        fe_order=int(fe_order),  # type: ignore[arg-type]
        mesh_revision=mesh_revision,
        thickness_weight_m=s_max - s_min if s_max > s_min else None,
        sequence=sequence,
        source_id=source_id,
        source_time_s=source_time_s,
        time_kind=time_kind,
    )


def cut_fem_p1_profile(
    *,
    nodes_xyz_m: NDArray[Any],
    elements: NDArray[Any],
    nodal_magnetization: NDArray[Any],
    fe_order: int | None = 1,
    element_type: str = "tet4",
    plane: str = "xy",
    slice_coordinates_m: Sequence[float] | Literal["auto"] = "auto",
    auto_cut_count: int = 33,
    orientation_sign: Literal[1, -1] = 1,
    object_id: str = "default",
    element_object_ids: Sequence[str] | NDArray[Any] | None = None,
    node_global_ids: NDArray[Any] | Sequence[int] | None = None,
    field_global_node_ids: NDArray[Any] | Sequence[int] | None = None,
    mesh_revision: int | str | None = None,
    source_id: str = "src_fem_p1",
    source_time_s: float | None = None,
    time_kind: Literal["physical_s", "static", "relaxation_iteration", "assumed_1ps"] = "static",
) -> list[FemP1SectionCut]:
    """Sweep ``K`` exact FEM P1 cuts in ``O(T log T + K log K + I)`` matching ``0940`` §3.5."""
    coords, object_tets, g_ids, global_to_field_row, mag = _validate_fem_p1_inputs(
        nodes_xyz_m=nodes_xyz_m,
        elements=elements,
        nodal_magnetization=nodal_magnetization,
        fe_order=fe_order,
        element_type=element_type,
        node_global_ids=node_global_ids,
        field_global_node_ids=field_global_node_ids,
        element_object_ids=element_object_ids,
        object_id=object_id,
    )
    obj_nodes = np.unique(object_tets)
    obj_xyz = coords[obj_nodes]
    extents = tuple(float(np.max(obj_xyz[:, ax]) - np.min(obj_xyz[:, ax])) for ax in range(3))
    resolved_plane, requested_plane, u_t, v_t, n_t = canonical_plane_frame(
        plane, extents_xyz_m=extents, orientation_sign=orientation_sign  # type: ignore[arg-type]
    )
    _, _, _, _, n_canon_t = canonical_plane_frame(
        resolved_plane, orientation_sign=1
    )
    u_ax = np.asarray(u_t, dtype=np.float64)
    v_ax = np.asarray(v_t, dtype=np.float64)
    n_ax = np.asarray(n_t, dtype=np.float64)
    n_canon = np.asarray(n_canon_t, dtype=np.float64)

    node_s = coords @ n_canon
    obj_s = node_s[obj_nodes]
    s_min = float(np.min(obj_s))
    s_max = float(np.max(obj_s))
    thickness = s_max - s_min
    span_s = max(thickness, 1.0e-15)
    s_tol = 1.0e-14 * max(1.0, span_s)

    if slice_coordinates_m == "auto":
        if auto_cut_count <= 0:
            raise ValueError("auto_cut_count must be positive")
        cuts = [
            s_min + (i + 0.5) * thickness / float(auto_cut_count)
            for i in range(auto_cut_count)
        ]
        weight_m: float | None = thickness / float(auto_cut_count) if thickness > 0.0 else None
    else:
        cuts = [float(s) for s in slice_coordinates_m]
        if not cuts:
            raise ValueError("slice_coordinates_m must be non-empty")
        weight_m = thickness / float(len(cuts)) if thickness > 0.0 else None

    # Build projected intervals once and sweep sorted cuts in O(T log T + K log K + I)
    tet_s = node_s[object_tets]
    tet_min = np.min(tet_s, axis=1) - s_tol
    tet_max = np.max(tet_s, axis=1) + s_tol

    n_tet = len(object_tets)
    start_order = np.argsort(tet_min, kind="mergesort")
    end_order = np.argsort(tet_max, kind="mergesort")

    indexed_cuts = sorted(enumerate(cuts), key=lambda item: item[1])
    results: list[FemP1SectionCut | None] = [None] * len(cuts)
    active_set: set[int] = set()
    p_start = 0
    p_end = 0

    for orig_idx, s_val in indexed_cuts:
        while p_start < n_tet and float(tet_min[int(start_order[p_start])]) <= s_val:
            active_set.add(int(start_order[p_start]))
            p_start += 1
        while p_end < n_tet and float(tet_max[int(end_order[p_end])]) < s_val:
            active_set.discard(int(end_order[p_end]))
            p_end += 1

        active_sorted = sorted(active_set)
        results[orig_idx] = _cut_active_tetrahedra_at_s(
            s_cut=s_val,
            active_tet_indices=active_sorted,
            coords=coords,
            node_s=node_s,
            s_tol=s_tol,
            object_tets=object_tets,
            g_ids=g_ids,
            global_to_field_row=global_to_field_row,
            mag=mag,
            u_ax=u_ax,
            v_ax=v_ax,
            n_ax=n_ax,
            resolved_plane=resolved_plane,
            requested_plane=requested_plane,
            orientation_sign=orientation_sign,
            object_id=object_id,
            fe_order=int(fe_order),  # type: ignore[arg-type]
            mesh_revision=mesh_revision,
            thickness_weight_m=weight_m,
            sequence=orig_idx,
            source_id=source_id,
            source_time_s=source_time_s,
            time_kind=time_kind,
        )

    return [r for r in results if r is not None]
