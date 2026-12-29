"""Recover oriented Tet4 surface traces after OCC generation or local subdivision."""
from __future__ import annotations

from dataclasses import dataclass

import numpy as np
from numpy.typing import NDArray

from ._gmsh_types import _tri_face_keys

# Face opposite each local vertex, outward for a positive affine determinant.
_OUTWARD = np.array([[1, 2, 3], [0, 3, 2], [0, 1, 3], [0, 2, 1]])


@dataclass(slots=True)
class ShellGeometry:
    """Transient OCC coordinates for ordered subdivisions before publishing the SI mesh."""

    positions_nm: NDArray | None = None


def shell_facets(
    elements: NDArray,
    element_markers: NDArray,
    *,
    require_closed_shell: bool = False,
) -> tuple[NDArray, NDArray]:
    """Return material-to-air and exterior faces in lexicographic vertex-key order."""
    cells = np.asarray(elements)
    markers = np.asarray(element_markers)
    if (cells.ndim != 2 or cells.shape[1] != 4 or not len(cells)
            or cells.dtype.kind not in "iu" or cells.min() < 0
            or markers.shape != (len(cells),)):
        raise ValueError("Expected Tet4 connectivity and one region marker per cell")

    faces = cells[:, _OUTWARD].reshape(-1, 3)
    keys, = _tri_face_keys(faces)
    order = np.argsort(keys)
    ordered = keys[order]
    shared = ordered[1:] == ordered[:-1]
    if np.any(shared[:-1] & shared[1:]):
        raise ValueError("A nonmanifold Tet4 face has more than two owners")
    single = np.ones(len(faces), dtype=bool)
    single[:-1] &= ~shared
    single[1:] &= ~shared
    outside = order[single]
    left, right = order[:-1][shared], order[1:][shared]
    a, b, c = faces.T
    parity = (a > b) ^ (a > c) ^ (b > c)
    if np.any(parity[left] == parity[right]):
        raise ValueError("Adjacent tetrahedra have inconsistent face orientation")
    lm, rm = markers[left // 4], markers[right // 4]
    jump = lm != rm
    interface = faces[np.where(lm[jump] != 0, left[jump], right[jump])]
    exterior = faces[outside]

    if require_closed_shell:
        from scipy.sparse import coo_matrix
        from scipy.sparse.csgraph import connected_components

        if (not len(interface) or not len(exterior) or np.any(markers[outside // 4] != 0)
                or np.intersect1d(interface, exterior).size):
            raise ValueError("The material must be enclosed by air and disjoint from the exterior")
        # A corner or an edge in common is insufficient to connect two volumes.
        rows, cols = left[~jump] // 4, right[~jump] // 4
        graph = coo_matrix((np.ones(len(rows), dtype=np.int8), (rows, cols)),
                           shape=(len(cells), len(cells)))
        _, labels = connected_components(graph, directed=False)
        material = np.unique(labels[markers != 0])
        air = np.unique(labels[markers == 0])
        if (len(material) != 1 or len(air) != 2
                or len(np.unique(labels[outside // 4])) != 1):
            raise ValueError(
                "Expected one connected shell and two air volumes (inside and outside), "
                f"found {len(material)} material and {len(air)} air components"
            )
        # Face connectivity alone misses a pinhole through an edge or
        # vertex, which would give the air components shared potential DOFs.
        if np.intersect1d(cells[labels == air[0]], cells[labels == air[1]]).size:
            raise ValueError("Inner and outer air must not share any FEM node")
        skin_edges = interface[:, [[0, 1], [1, 2], [2, 0]]].reshape(-1, 2)
        keys = np.sort(skin_edges.astype(np.uint64), axis=1)
        _, counts = np.unique((keys[:, 0] << 32) | keys[:, 1], return_counts=True)
        if np.any(counts != 2):
            raise ValueError("The closed material interface requires two incident triangles per edge")
    return interface, exterior
