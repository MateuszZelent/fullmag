"""Constrained repair of a CAD Tet10 candidate before publishing any mesh."""

from __future__ import annotations

from itertools import combinations
from numbers import Real
from typing import TYPE_CHECKING

import numpy as np
from numpy.typing import NDArray

from ._quadratic_mesh import (
    QuadraticGeometry, _TET, _TRI, _indices, _keys, _local_keys, _lookup,
)

if TYPE_CHECKING:
    from ._gmsh_types import MeshData

_FACES = np.array(list(combinations(range(4), 3)))
_SLOTS = np.zeros((4, 4), dtype=int)
_SLOTS[_TET[0], _TET[1]] = _SLOTS[_TET[1], _TET[0]] = np.arange(6)
_NEIGHBOURS = tuple(np.delete(np.arange(4), i) for i in range(4))
_TARGET = 0.125
_MAX_ITERATIONS = 96


def _constraints(
    mesh: MeshData, keys: NDArray, cad_faces: object | None,
) -> tuple[NDArray, NDArray]:
    """Recover every exterior and marker jump, even when physical tags are absent."""
    faces = np.sort(mesh.elements[:, _FACES].reshape(-1, 3), axis=1)
    order = np.lexsort(faces.T)
    ordered = faces[order]
    equal = np.all(ordered[1:] == ordered[:-1], axis=1)
    if np.any(equal[:-1] & equal[1:]):
        raise ValueError("Nonmanifold face in Tet10 repair")
    single = np.ones(len(faces), dtype=bool)
    single[1:] &= ~equal
    single[:-1] &= ~equal
    markers = mesh.element_markers[order // 4]
    jump = equal & (markers[1:] != markers[:-1])

    def mark(mask: NDArray, triangles: NDArray) -> None:
        if len(triangles):
            rows = _indices(triangles, 3, len(mesh.nodes), "Tet10 constrained faces")
            mask[_lookup(keys, _local_keys(rows, _TRI), "Tet10 constrained face")] = True

    exterior = np.zeros(len(keys), dtype=bool)
    mark(exterior, ordered[single])
    interface = np.zeros(len(keys), dtype=bool)
    mark(interface, ordered[:-1][jump])
    mark(interface, mesh.boundary_faces)
    if cad_faces is not None:
        mark(interface, np.asarray(cad_faces))
    return exterior, interface


def _det(rows: NDArray) -> NDArray:
    return np.einsum("ni,ni->n", np.cross(rows[:, 0], rows[:, 1]), rows[:, 2])


def _improve(
    vertices: NDArray, cells: NDArray, indices: NDArray, midpoint: NDArray,
    original: NDArray, mobility: NDArray, budget: NDArray, pool: NDArray,
) -> NDArray:
    """Project active corner constraints, then combine proposals per global edge."""
    points = original.copy()
    for _ in range(_MAX_ITERATIONS):
        change = np.zeros_like(points)
        count = np.zeros(len(points), dtype=np.int64)
        remaining = False
        for start in range(0, len(pool), 16384):
            active = pool[start:start + 16384]
            element = cells[active]
            for i, others in enumerate(_NEIGHBOURS):
                edge = indices[active][:, _SLOTS[i, others]]
                chord = vertices[element[:, others]] - vertices[element[:, i], None]
                outgoing = chord + 4*(points[edge] - midpoint[edge])
                reference = _det(chord)
                ratio = _det(outgoing) / reference
                selected = (ratio < _TARGET) & (mobility[edge] > 0).any(axis=1)
                if not selected.any():
                    continue
                r, e, z = ratio[selected], edge[selected], outgoing[selected]
                remaining |= bool(np.any(r < 0.1))
                gradient = np.cross(z[:, [1, 2, 0]], z[:, [2, 0, 1]])
                gradient *= (4 / reference[selected])[:, None, None]
                weighted = gradient * mobility[e, None]
                norm2 = np.einsum("nij,nij->n", gradient, weighted)
                movable = norm2 > 0
                step = (_TARGET-r[movable]) / norm2[movable]
                np.add.at(change, e[movable], step[:, None, None] * weighted[movable])
                np.add.at(count, e[movable], np.any(weighted[movable] != 0, axis=2))
        if not remaining:
            break
        ids = np.flatnonzero(count)
        if not len(ids):
            break
        proposed = points[ids] + 0.85 * change[ids] / count[ids, None]
        shift = proposed - original[ids]
        distance = np.linalg.norm(shift, axis=1)
        clipped = distance > budget[ids]
        if clipped.any():
            limited = ids[clipped]
            # Reserve the rounding error when adding a small shift to world coordinates.
            scale = np.max(np.abs(original[limited]), axis=1) + budget[limited]
            radius = np.maximum(0, budget[limited] - 8*np.finfo(float).eps*scale)
            shift[clipped] *= (radius / distance[clipped])[:, None]
            proposed[clipped] = original[limited] + shift[clipped]
        if np.array_equal(points[ids], proposed):
            break
        points[ids] = proposed
        # A move affects the entire star, including previously admissible cells.
        pool = np.flatnonzero((count[indices] > 0).any(axis=1))
    return points


def certify_quadratic_candidate(
    mesh: MeshData, geometry: QuadraticGeometry, *, cad_faces: object | None = None,
    interface_tolerance_m: float = 0.0,
) -> QuadraticGeometry:
    """Keep CAD traces fixed by default. An explicit tolerance is for internal interfaces.

    Never repair an imported mesh implicitly. This step belongs to candidate generation.
    The final check covers all Bernstein coefficients in all cells, including air.
    """
    if (isinstance(interface_tolerance_m, bool) or not isinstance(interface_tolerance_m, Real)
            or not np.isfinite(interface_tolerance_m) or interface_tolerance_m < 0):
        raise ValueError("interface_tolerance_m must be a nonnegative finite distance")
    vertices, cells = mesh.nodes, mesh.elements
    quality = geometry.quality(vertices, cells)
    if quality.positive.all():
        return geometry
    a, b = geometry.edges.T
    keys = _keys(a, b)
    indices = _lookup(keys, _local_keys(cells.astype(np.uint32, copy=False), _TET), "Tet10")
    exterior, interface = _constraints(mesh, keys, cad_faces)
    midpoint = vertices[a] + 0.5 * (vertices[b] - vertices[a])
    chord = np.linalg.norm(vertices[b] - vertices[a], axis=1)
    budget = np.where(interface, np.minimum(chord / 64, interface_tolerance_m), chord / 8)
    budget[exterior] = 0
    mobility = np.where(interface, 1 / 25, 1.)
    mobility[budget == 0] = 0
    # Include near-singular neighbours from the outset. Starting only at
    # inverted corners can leave almost folded cells just outside the active set.
    pool = np.flatnonzero((quality.minimum_corner < _TARGET) | ~quality.positive)
    with np.errstate(over="raise", divide="raise", invalid="raise"):
        try:
            points = _improve(vertices, cells, indices, midpoint, geometry.points_m,
                              mobility, budget, pool)
        except FloatingPointError as exc:
            raise ValueError("Tet10 repair outside FP64 range. Refine the CAD mesh.") from exc
    if np.any(np.linalg.norm(points - geometry.points_m, axis=1) > budget):
        raise ValueError("Tet10 repair exceeds displacement budget. Refine the CAD mesh.")
    result = QuadraticGeometry(geometry.edges, points)
    result.validate(vertices, cells, mesh.element_markers)
    return result
