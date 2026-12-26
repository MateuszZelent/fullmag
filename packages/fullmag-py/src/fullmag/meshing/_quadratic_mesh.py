"""One quadratic geometry for every domain sharing a tetrahedral mesh."""
from __future__ import annotations

from dataclasses import dataclass
import hashlib
from itertools import combinations
import struct

import numpy as np
from numpy.typing import NDArray

from ._quadratic_geometry import Tet10Quality, tet10_quality

_TET = np.array(list(combinations(range(4), 2))).T
_TRI = np.array(list(combinations(range(3), 2))).T
_CHUNK = 16384
_U32_MAX = np.iinfo(np.uint32).max


def _positions(raw: object, shape: tuple[int, ...], name: str) -> NDArray[np.float64]:
    values = np.asarray(raw)
    if values.dtype.kind not in "fiu" or values.shape != shape:
        raise ValueError(f"{name} must be real positions in metres with shape {shape}")
    array = np.asarray(values, dtype=np.float64)
    if not np.isfinite(array).all():
        raise ValueError(f"{name} contains nonfinite positions")
    return array


def _indices(raw: object, width: int, limit: int, name: str) -> NDArray[np.uint32]:
    values = np.asarray(raw)
    if (values.ndim != 2 or not len(values) or values.shape[1] != width
            or values.dtype.kind not in "iu" or values.min() < 0
            or values.max() >= limit or values.max() > _U32_MAX):
        raise ValueError(f"{name} needs {width} in-range vertex indices per row")
    return values.astype(np.uint32, copy=False)


def _node_ids(raw: object, shape: tuple[int, int], name: str) -> NDArray[np.uint64]:
    tags = np.asarray(raw)
    if tags.shape != shape or tags.dtype.kind not in "iu" or tags.min() < 0:
        raise ValueError(f"{name} needs integer node identifiers with shape {shape}")
    return tags.astype(np.uint64, copy=False)


def _keys(a: NDArray[np.uint32], b: NDArray[np.uint32]) -> NDArray[np.uint64]:
    """Pack a lexicographic pair into one sortable integer, without hashing."""
    return (a.astype(np.uint64) << np.uint64(32)) | b


def _local_keys(items: NDArray[np.uint32], pairs: NDArray) -> NDArray[np.uint64]:
    a, b = items[:, pairs[0]], items[:, pairs[1]]
    if np.any(a == b):
        raise ValueError("A geometry edge cannot repeat a vertex")
    return _keys(np.minimum(a, b), np.maximum(a, b))


def _lookup(keys: NDArray[np.uint64], query: NDArray[np.uint64], name: str) -> NDArray:
    positions = np.searchsorted(keys, query)
    if np.any(positions == len(keys)) or np.any(keys[positions] != query):
        raise ValueError(f"{name} is missing a required edge in the quadratic geometry")
    return positions


def _mesh(nodes_m: object, elements: object) -> tuple[NDArray[np.float64], NDArray[np.uint32]]:
    nodes = np.asarray(nodes_m)
    if nodes.ndim != 2 or not len(nodes):
        raise ValueError("Expected a nonempty vertex array")
    return (_positions(nodes, (len(nodes), 3), "Tet10 vertices"),
            _indices(elements, 4, len(nodes), "Tet10 cells"))


@dataclass(frozen=True, slots=True, eq=False)
class QuadraticGeometry:
    """Lagrange edge points in metres, keyed solely by sorted global vertex pairs."""

    edges: NDArray[np.uint32]
    points_m: NDArray[np.float64]

    def __post_init__(self) -> None:
        edges = _indices(self.edges, 2, _U32_MAX + 1, "Geometry edges")
        if np.any(edges[:, 0] >= edges[:, 1]):
            raise ValueError("Geometry edge endpoints must be strictly increasing")
        keys = _keys(edges[:, 0], edges[:, 1])
        if np.any(keys[1:] <= keys[:-1]):
            raise ValueError("Geometry edges must be unique and lexicographically sorted")
        points = _positions(self.points_m, (len(edges), 3), "Geometry edge points")
        # A read-only view over immutable bytes protects validated geometry from
        # aliases to mutable input arrays and subsequent setflags(write=True).
        for name, array in (("edges", edges), ("points_m", points)):
            frozen = np.frombuffer(array.tobytes(), dtype=array.dtype).reshape(array.shape)
            object.__setattr__(self, name, frozen)

    def fingerprint(self, linear: str) -> str:
        """Bind the parent topology digest and the complete little-endian geometry."""
        parent = linear.removeprefix("sha256:")
        if len(parent) != 64 or len(bytes.fromhex(parent)) != 32:
            raise ValueError("Expected a SHA-256 mesh digest")
        digest = hashlib.sha256(b"fullmag.quadratic_geometry.v1\0")
        digest.update(bytes.fromhex(parent))
        digest.update(struct.pack("<Q", len(self.edges)))
        digest.update(self.edges.astype("<u4", copy=False))
        digest.update(self.points_m.astype("<f8", copy=False))
        return ("sha256:" if linear.startswith("sha256:") else "") + digest.hexdigest()

    def quality(self, nodes_m: object, elements: object) -> Tet10Quality:
        """Assess all incident cells in input order without expanding the whole mesh."""
        vertices, cells = _mesh(nodes_m, elements)
        keys = _keys(self.edges[:, 0], self.edges[:, 1])
        used = np.zeros(len(keys), dtype=bool)
        results = np.empty((4, len(cells)))
        for start in range(0, len(cells), _CHUNK):
            batch = cells[start:start + _CHUNK]
            idx = _lookup(keys, _local_keys(batch, _TET), "Tet10")
            used[idx] = True
            local = np.concatenate((vertices[batch], self.points_m[idx]), axis=1)
            try:
                q = tet10_quality(local)
            except ValueError as exc:
                raise ValueError(f"Tet10 block starting at cell {start}: {exc}") from exc
            results[:, start:start + len(batch)] = (
                q.lower_bound, q.minimum_corner, q.roundoff_margin, q.volume_m3
            )
        if not used.all():
            raise ValueError("Quadratic geometry contains unused edges")
        return Tet10Quality(*results)

    def validate(self, nodes_m: object, elements: object, markers: object) -> Tet10Quality:
        """Fail on an inverted or uncertified cell in any material, including air."""
        q = self.quality(nodes_m, elements)
        labels = np.asarray(markers)
        if labels.shape != q.lower_bound.shape:
            raise ValueError("Expected one marker per Tet10 cell")
        failed = np.flatnonzero(~q.positive)
        if failed.size:
            i = failed[0]
            cause = ("inverted at a corner" if q.minimum_corner[i] < 0
                     else "positive orientation not established")
            raise ValueError(
                f"Tet10 cell {i} (marker {labels[i]}): {cause}, "
                f"relative determinant bound {q.lower_bound[i]:.6g}, "
                f"{len(failed)} cells failed. Check CAD projection and refine locally."
            )
        return q


def quadratic_geometry_from_tet10(
    nodes_m: object,
    elements: object,
    edge_node_ids: object,
    edge_points_m: object,
    *,
    boundary_faces: object | None = None,
    boundary_edge_node_ids: object | None = None,
) -> QuadraticGeometry:
    """Join all domains by global corner indices, checking source node identities.

    Local orders are 01 02 03 12 13 23 for tetrahedra and 01 02 12 for triangles.
    Edge tags refer to the uncompressed source mesh. No tolerance-based welding
    or averaging is performed. Call validate before accepting a candidate.
    """
    vertices, cells = _mesh(nodes_m, elements)
    keys = _local_keys(cells, _TET)
    ids = _node_ids(edge_node_ids, keys.shape, "Tet10").ravel()
    points = _positions(edge_points_m, (*keys.shape, 3), "Tet10").reshape(-1, 3)
    unique, first, index = np.unique(keys.ravel(), return_index=True, return_inverse=True)
    representatives = ids[first]
    if np.any(representatives[index] != ids):
        raise ValueError("One Tet10 edge has multiple node identifiers")
    if len(np.unique(representatives)) != len(unique):
        raise ValueError("One Tet10 node identifier was reused for distinct edges")
    positions = points[first]
    for start in range(0, len(index), _CHUNK):
        part = slice(start, start + _CHUNK)
        if np.any(positions[index[part]] != points[part]):
            raise ValueError("One Tet10 edge has conflicting positions")

    if (boundary_faces is None) != (boundary_edge_node_ids is None):
        raise ValueError("Tri6 requires both faces and edge node identifiers")
    if boundary_faces is not None:
        faces = _indices(boundary_faces, 3, len(vertices), "Tri6")
        face_ids = _node_ids(boundary_edge_node_ids, (len(faces), 3), "Tri6")
        found = _lookup(unique, _local_keys(faces, _TRI), "Tri6")
        if np.any(representatives[found] != face_ids):
            raise ValueError("Tri6 edge node identifiers disagree with the Tet10 volume")

    edges = np.column_stack((unique >> np.uint64(32), unique & np.uint64(_U32_MAX)))
    return QuadraticGeometry(edges.astype(np.uint32), positions)
