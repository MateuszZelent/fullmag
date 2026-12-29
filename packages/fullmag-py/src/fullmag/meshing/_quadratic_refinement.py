"""Conforming bisection of complete Tet4 edge stars with quadratic geometry."""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import replace
import hashlib
from numbers import Integral

import numpy as np
from numpy.typing import NDArray

from ._curved_operations import normalize_operation
from ._gmsh_extraction import recertify_tet4_quality_reports
from ._gmsh_types import MeshData
from ._quadratic_mesh import QuadraticGeometry, _TET, _decode, _keys, _local_keys, _lookup
from ._shell_topology import ShellGeometry, shell_facets

_MODEL_UNIT_M = 1e-9
_MIN_BOUND = 0.10
_MIN_AFFINE_RATIO = 0.23
_SPLIT_BOUND = 0.102
_Child = tuple[list[int], int]  # Parent Tet10 node IDs of the corners, bisection depth.


def _ranked_edges(
    positions_nm: NDArray, geometry: QuadraticGeometry, active: NDArray, rule: dict,
) -> NDArray:
    """Rank the selected *original* material edges, breaking ties by global key."""
    midpoints = geometry.points_m[active]
    radius = np.max(np.abs(midpoints[:, :2]), axis=1)
    if "outside_xy" in rule:
        selected = radius > rule["outside_xy"]
    else:
        lower, upper = rule["bounds"]
        selected = np.all((midpoints >= lower) & (midpoints <= upper), axis=1)
    candidates = active[selected]
    if len(candidates) < rule["splits"]:
        raise ValueError(
            f"refine_region selected {len(candidates)} material edges "
            f"for {rule['splits']} requested splits"
        )
    i, j = geometry.edges[candidates].T
    # Compare chords in the original OCC length scale. Subtracting shifted
    # coordinates in metres can break ties between equivalent copies of a rod.
    priority = np.linalg.norm(positions_nm[i] - positions_nm[j], axis=1)
    if "priority_ramp" in rule:
        lo, hi = np.asarray(rule["priority_ramp"]) / _MODEL_UNIT_M
        nv = len(positions_nm) - len(geometry.edges)
        r = np.max(np.abs(positions_nm[nv + candidates, :2]), axis=1)
        priority *= 1 + 0.25 * np.clip((r - lo) / (hi - lo), 0, 1)
    return candidates[np.lexsort((candidates, -priority))]


def _affine_det(corners: NDArray) -> NDArray:
    return np.linalg.det(corners[:, 1:] - corners[:, :1])


def _bisect_stars(
    cells: NDArray, edge_ids: NDArray, edges: NDArray, positions: NDArray,
    bounds: NDArray, candidates: NDArray, splits: int,
) -> tuple[dict[int, list[_Child]], list[int], int]:
    """Stage each star atomically. Children stay grouped under their input parent."""
    nv = len(positions) - len(edges)
    determinants = _affine_det(positions[cells])
    # Build the edge-to-parent incidence once, including all air tetrahedra.
    refs = edge_ids.ravel()
    incidence = np.argsort(refs, kind="stable") // 6
    offsets = np.r_[0, np.cumsum(np.bincount(refs))]
    changed: dict[int, list[_Child]] = {}
    accepted: list[int] = []
    rejected = 0
    for edge in candidates:
        i, j = edges[edge].tolist()
        midpoint = nv + int(edge)
        updates: dict[int, list[_Child]] = {}
        parents, proposed, depths = [], [], []
        for parent in incidence[offsets[edge]:offsets[edge + 1]]:
            parent = int(parent)
            current = changed.get(parent)
            if current is None:
                current = [(cells[parent].tolist(), 0)]
            kept, added = [], []
            for corners, depth in current:
                if i not in corners or j not in corners:
                    kept.append((corners, depth))
                    continue
                # Replace a corner in place to retain positive orientation.
                for endpoint in (i, j):
                    child = corners.copy()
                    child[corners.index(endpoint)] = midpoint
                    added.append((child, depth + 1))
                    parents.append(parent)
                    proposed.append(child)
                    depths.append(depth + 1)
            if not added:
                raise ValueError("Missing descendant in a refinement edge star")
            updates[parent] = kept + added

        # The reference volume shrinks by 2**(-depth). A parent Bernstein
        # certificate transfers to each restriction after rescaling by this
        # child's affine determinant. Reject the entire star on any failure.
        ratio = _affine_det(positions[proposed]) / determinants[parents] * np.exp2(depths)
        if (not np.isfinite(ratio).all() or np.any(ratio < _MIN_AFFINE_RATIO)
                or np.any(bounds[parents] < _SPLIT_BOUND * ratio)):
            rejected += 1
            continue
        changed.update(updates)
        accepted.append(int(edge))
        if len(accepted) == splits:
            return changed, accepted, rejected
    raise ValueError(
        f"refine_region found only {len(accepted)} admissible edges for {splits} splits "
        f"({rejected} rejected by the geometry checks)"
    )


def _child_cells(
    cells: NDArray, changed: dict[int, list[_Child]], promoted: NDArray, nv: int,
) -> tuple[NDArray, NDArray]:
    """Keep input element order and number promoted nodes by original edge ID."""
    counts = np.ones(len(cells), dtype=np.int64)
    for parent, pieces in changed.items():
        counts[parent] = len(pieces)
    owner = np.repeat(np.arange(len(cells)), counts)
    starts = np.r_[0, counts.cumsum()]
    children = cells[owner].astype(np.int64)
    for parent, pieces in changed.items():
        children[starts[parent]:starts[parent + 1]] = [corners for corners, _ in pieces]
    new = children >= nv
    children[new] = nv + np.searchsorted(promoted, children[new] - nv)
    return children.astype(np.int32), owner


def _restrict_geometry(
    geometry: QuadraticGeometry, positions: NDArray, children: NDArray,
    promoted: NDArray, accepted: list[int],
) -> tuple[NDArray, NDArray, NDArray]:
    """Restrict the P2 map once per global edge, preserving unchanged points."""
    nv = len(positions) - len(geometry.edges)
    vertices = np.vstack((positions[:nv], positions[nv + promoted]))
    keys = np.unique(_local_keys(children.astype(np.uint32), _TET))
    edges = _decode(keys)
    source_keys = _keys(*geometry.edges.T)
    points = np.empty((len(edges), 3))
    old = edges[:, 1] < nv
    points[old] = positions[nv + _lookup(source_keys, keys[old], "Unchanged Tet10 edge")]

    # In the parent, each child vertex is either an original corner (i=i)
    # or the parametric midpoint M(i,j). For a quadratic map F,
    # M(M(i,j),k) = (M(i,k)+M(j,k))/2 + (M(i,j)-(F(i)+F(j))/2)/4.
    # Applying this twice also handles an edge between two promoted nodes.
    corners = np.arange(nv, dtype=np.uint32)
    pairs = np.vstack((np.column_stack((corners, corners)), geometry.edges[promoted]))
    i, j = pairs.T
    shift = 0.25 * (vertices - 0.5 * (positions[i] + positions[j]))

    def midpoint(u: NDArray, v: NDArray) -> NDArray:
        different = u != v
        left, right = u[different], v[different]
        key = _keys(np.minimum(left, right), np.maximum(left, right))
        ids = u.astype(np.int64)
        ids[different] = nv + _lookup(source_keys, key, "Parent Tet10 edge")
        return positions[ids]

    # Evaluate in bisection order even when compact vertex IDs run backwards.
    order = np.full(len(vertices), -1)
    order[nv + np.searchsorted(promoted, accepted)] = np.arange(len(accepted))
    a, b = edges[~old].T
    reverse = order[a] > order[b]
    earlier, later = np.where(reverse, b, a), np.where(reverse, a, b)
    p, q = pairs[earlier].T
    r, s = pairs[later].T
    first = 0.5 * (midpoint(p, r) + midpoint(q, r)) + shift[earlier]
    second = 0.5 * (midpoint(p, s) + midpoint(q, s)) + shift[earlier]
    points[~old] = 0.5 * (first + second) + shift[later]
    return vertices, edges, points


def refine_region(
    mesh: MeshData, *, marker: int, params: Mapping[str, object],
    work_geometry: ShellGeometry | None = None,
) -> tuple[MeshData, dict]:
    """Apply one ordered edge budget to a shared material/air mesh in SI units."""
    rule = normalize_operation("refine_region", params)
    if (isinstance(marker, bool) or not isinstance(marker, Integral) or marker <= 0
            or set(np.unique(mesh.element_markers)) != {0, marker}):
        raise ValueError("refine_region requires one magnetic marker and air marker 0")
    geometry = mesh.quadratic_geometry
    if geometry is None:
        raise ValueError("refine_region requires quadratic Tet4 geometry")
    if np.any(mesh.boundary_markers != np.where(mesh.facet_roles == "material_interface", 200, 100)):
        raise ValueError("Expected material_interface marker 200 and exterior marker 100")
    cells = mesh.elements
    quality = geometry.validate(mesh.nodes, cells, mesh.element_markers)
    bounds = quality.lower_bound - quality.roundoff_margin
    if bounds.min() <= _MIN_BOUND:
        raise ValueError("refine_region requires input relative Jacobian bounds above 0.10")

    edge_ids = _lookup(
        _keys(*geometry.edges.T), _local_keys(cells.astype(np.uint32), _TET), "Tet10",
    )
    active = np.unique(edge_ids[mesh.element_markers == marker])
    if work_geometry is None:
        # A standalone MeshData has only SI coordinates. Avoid a round trip
        # through model units on its original vertices and unsplit edges.
        positions = np.vstack((mesh.nodes, geometry.points_m))
        positions_nm = positions / _MODEL_UNIT_M
        unit_m = 1.0
    else:
        positions_nm = work_geometry.positions_nm
        if (positions_nm is None
                or not np.array_equal(positions_nm[:mesh.n_nodes] * _MODEL_UNIT_M, mesh.nodes)
                or not np.array_equal(positions_nm[mesh.n_nodes:] * _MODEL_UNIT_M, geometry.points_m)):
            raise ValueError("OCC coordinates do not match the input quadratic mesh")
        positions = positions_nm
        unit_m = _MODEL_UNIT_M
    candidates = _ranked_edges(positions_nm, geometry, active, rule)
    changed, accepted, rejected = _bisect_stars(
        cells, edge_ids, geometry.edges, positions, bounds, candidates, rule["splits"],
    )
    promoted = np.sort(accepted)
    children, owner = _child_cells(cells, changed, promoted, mesh.n_nodes)
    vertices, edges, points = _restrict_geometry(geometry, positions, children, promoted, accepted)
    child_geometry = QuadraticGeometry(edges, points * unit_m)
    markers = mesh.element_markers[owner]
    interface, exterior = shell_facets(children, markers)
    is_interface = np.arange(len(interface) + len(exterior)) < len(interface)
    nodes = vertices * unit_m
    report, domains = recertify_tet4_quality_reports(nodes, children, markers)
    refined = MeshData.from_legacy_tet4(
        nodes=nodes, elements=children, element_markers=markers,
        boundary_faces=np.vstack((interface, exterior)),
        boundary_markers=np.where(is_interface, 200, 100),
        facet_roles=np.where(is_interface, "material_interface", "exterior"),
        quadratic_geometry=child_geometry, quality=report, per_domain_quality=domains,
    )
    if mesh.cell_mesh_parts.size:
        refined = replace(refined, cell_mesh_parts=mesh.cell_mesh_parts[owner])
    # Construction validates the complete curved determinants of *both*
    # domains and stores the corresponding signed volumes for this geometry.
    measures = refined._det_bounds
    if measures is None or measures[2] <= _MIN_BOUND:
        raise ValueError("refine_region requires child relative Jacobian bounds above 0.10")
    _, _, lower_bound, volumes = measures
    if not np.allclose(np.bincount(owner, weights=volumes), quality.volume_m3, rtol=1e-10, atol=0):
        raise ValueError("Quadratic refinement changed a parent volume")
    if work_geometry is not None:
        work_geometry.positions_nm = np.vstack((vertices, points))
    return refined, {
        "candidates": len(candidates), "splits": len(accepted), "rejected": rejected,
        "split_hash": hashlib.sha256(np.asarray(accepted, dtype="<u8").tobytes()).hexdigest(),
        "cells_before": len(cells), "cells_after": len(children),
        "min_relative_det_j": lower_bound,
        "magnetic_volume_m3": float(volumes[markers == marker].sum()),
    }
