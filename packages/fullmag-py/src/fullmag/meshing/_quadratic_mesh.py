"""One quadratic geometry for every domain sharing a tetrahedral mesh."""
from __future__ import annotations

from collections.abc import Mapping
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


class QuadraticJacobianError(ValueError):
    """Only this failure warrants regenerating a new OCC candidate."""

    def __init__(self, message: str, failed_cells: NDArray) -> None:
        super().__init__(message)
        self.failed_cells = failed_cells

    def __reduce__(self) -> tuple:
        return type(self), (str(self), self.failed_cells)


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

    @classmethod
    def from_ir(cls, payload: object) -> QuadraticGeometry:
        if not isinstance(payload, Mapping) or set(payload) != {"edges", "points_m"}:
            raise ValueError("quadratic_geometry requires exactly edges and points_m")
        return cls(payload["edges"], payload["points_m"])

    def to_ir(self) -> dict[str, object]:
        return {"edges": self.edges.tolist(), "points_m": self.points_m.tolist()}

    def subset(
        self, elements: object, *, parent_vertices: object | None = None,
    ) -> QuadraticGeometry:
        """Restrict to edges of retained cells, optionally mapping new vertices to old."""
        cells = _indices(elements, 4, _U32_MAX + 1, "Tet10 subset")
        keys = np.unique(_local_keys(cells, _TET))
        edges = _decode(keys)
        if parent_vertices is not None:
            parent = np.asarray(parent_vertices)
            if (parent.ndim != 1 or parent.dtype.kind not in "iu" or edges.max() >= len(parent)
                    or parent.min() < 0 or parent.max() > _U32_MAX
                    or len(np.unique(parent)) != len(parent)):
                raise ValueError("Invalid Tet10 subset vertex map")
            mapped = np.sort(parent[edges].astype(np.uint32), axis=1)
            keys = _keys(mapped[:, 0], mapped[:, 1])
        index = _lookup(_keys(self.edges[:, 0], self.edges[:, 1]), keys, "Tet10 subset")
        return QuadraticGeometry(edges, self.points_m[index])

    def transformed(self, *, scale: object = 1.0, shift: object = 0.0) -> QuadraticGeometry:
        """Apply the diagonal scale and translation used for the corner vertices."""
        return QuadraticGeometry(self.edges, self.points_m * np.asarray(scale) + np.asarray(shift))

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
        minimum_det_j = float("inf")
        for start in range(0, len(cells), _CHUNK):
            batch = cells[start:start + _CHUNK]
            idx = _lookup(keys, _local_keys(batch, _TET), "Tet10")
            used[idx] = True
            local = np.concatenate((vertices[batch], self.points_m[idx]), axis=1)
            try:
                q = tet10_quality(local)
            except ValueError as exc:
                raise ValueError(f"Tet10 block starting at cell {start}: {exc}") from exc
            minimum_det_j = min(minimum_det_j, q.minimum_det_j_m3)
            results[:, start:start + len(batch)] = (
                q.lower_bound, q.minimum_corner, q.roundoff_margin, q.volume_m3
            )
        if not used.all():
            raise ValueError("Quadratic geometry contains unused edges")
        return Tet10Quality(*results, minimum_det_j_m3=minimum_det_j)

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
            worst = failed[np.argmin(q.lower_bound[failed])]
            raise QuadraticJacobianError(
                f"Tet10 cell {i} (marker {labels[i]}): {cause}, "
                f"relative determinant bound {q.lower_bound[i]:.6g}, "
                f"{len(failed)} cells failed. Worst bound {q.lower_bound[worst]:.6g} "
                f"at cell {worst} (marker {labels[worst]}), "
                f"margin {q.roundoff_margin[worst]:.6g}. Check CAD projection and refine locally.",
                failed,
            )
        return q


def _decode(keys: NDArray[np.uint64]) -> NDArray[np.uint32]:
    return np.column_stack((keys >> np.uint64(32), keys & np.uint64(_U32_MAX))).astype(np.uint32)


def join_quadratic_geometry(
    nodes_m: object, elements: object,
    body: QuadraticGeometry | None, air: QuadraticGeometry | None, air_map: NDArray,
) -> QuadraticGeometry | None:
    """Merge a conformal air mesh appended to the original body vertex table.

    A linear part contributes straight edges except where a curved neighbour
    already determines the common trace. Two explicit traces must agree.
    """
    if body is None and air is None:
        return None
    vertices, cells = _mesh(nodes_m, elements)
    keys = np.unique(_local_keys(cells, _TET))
    edges = _decode(keys)
    points = 0.5 * (vertices[edges[:, 0]] + vertices[edges[:, 1]])
    claimed = np.zeros(len(edges), dtype=bool)
    for geometry, remap in ((body, None), (air, air_map)):
        if geometry is None:
            continue
        source = geometry.edges
        if remap is not None:
            source = np.sort(remap[source], axis=1).astype(np.uint32)
        target = _lookup(keys, _keys(source[:, 0], source[:, 1]), "Merged Tet10 mesh")
        if remap is not None and len(np.unique(target)) != len(target):
            raise ValueError("Ambiguous air remapping of quadratic edges")
        shared = claimed[target]
        if not np.array_equal(points[target[shared]], geometry.points_m[shared]):
            raise ValueError("Shared material and air edges have conflicting geometry")
        points[target] = geometry.points_m
        claimed[target] = True
    return QuadraticGeometry(edges, points)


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

    return QuadraticGeometry(_decode(unique), positions)
