"""Geometry-only normal probes for automatic shared Tet4 mesh sizing.

This module deliberately depends only on NumPy and SciPy-free data structures.
The spatial BVH bounds ray work for meshes with large tetrahedron counts while
keeping probe selection deterministic.
"""
from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING, Sequence

import numpy as np

if TYPE_CHECKING:
    from ._gmsh_types import MeshData


AIR_GAP_CELLS = 4
MAGNETIC_LAYER_CELLS = 3


@dataclass(frozen=True, slots=True)
class Feature:
    """A measured normal segment that bounds a local element size, in SI units."""

    start_m: tuple[float, float, float]
    end_m: tuple[float, float, float]
    marker: int
    target_element_size_m: float
    kind: str
    same_body_marker: int | None = None

    def __post_init__(self) -> None:
        start = tuple(float(value) for value in self.start_m)
        end = tuple(float(value) for value in self.end_m)
        if len(start) != 3 or len(end) != 3:
            raise ValueError("feature endpoints must be three-dimensional")
        if not np.all(np.isfinite((*start, *end))):
            raise ValueError("feature endpoints must be finite")
        if isinstance(self.marker, (bool, np.bool_)) or not isinstance(self.marker, (int, np.integer)):
            raise ValueError("feature marker must be a non-negative integer")
        marker = int(self.marker)
        if marker < 0:
            raise ValueError("feature marker must be a non-negative integer")
        if not np.isfinite(self.target_element_size_m) or self.target_element_size_m <= 0.0:
            raise ValueError("feature target element size must be finite and positive")
        if not isinstance(self.kind, str) or self.kind not in {"air_gap", "ferromagnet"}:
            raise ValueError("feature kind must be 'air_gap' or 'ferromagnet'")
        if self.kind == "air_gap" and marker != 0:
            raise ValueError("air-gap features must use marker 0")
        if self.kind == "ferromagnet" and marker == 0:
            raise ValueError("ferromagnetic features must use a positive marker")
        wall = self.same_body_marker
        if wall is not None:
            if (self.kind != "air_gap" or isinstance(wall, (bool, np.bool_))
                    or not isinstance(wall, (int, np.integer)) or wall <= 0):
                raise ValueError("same-body air clearances require a positive wall marker")
            object.__setattr__(self, "same_body_marker", int(wall))
        if np.linalg.norm(np.asarray(end) - np.asarray(start)) <= 0.0:
            raise ValueError("feature endpoints must not coincide")
        object.__setattr__(self, "start_m", start)
        object.__setattr__(self, "end_m", end)
        object.__setattr__(self, "marker", marker)
        object.__setattr__(self, "target_element_size_m", float(self.target_element_size_m))


@dataclass(frozen=True, slots=True)
class _Surface:
    nodes: tuple[int, int, int]
    marker: int
    triangle: np.ndarray
    normal: np.ndarray


class _AABBTree:
    """Stable median-split BVH for ray/segment queries against AABBs."""

    def __init__(self, lower: np.ndarray, upper: np.ndarray, *, leaf_size: int = 12) -> None:
        self.lower = np.asarray(lower, dtype=np.float64)
        self.upper = np.asarray(upper, dtype=np.float64)
        if self.lower.shape != self.upper.shape or self.lower.ndim != 2 or self.lower.shape[1] != 3:
            raise ValueError("AABB tree bounds must both have shape (n, 3)")
        if len(self.lower) == 0:
            self.nodes: list[tuple[np.ndarray, np.ndarray, int, int, int, int]] = []
            self.order: list[int] = []
            return
        self.centers = (self.lower + self.upper) * 0.5
        self.leaf_size = max(1, int(leaf_size))
        self.nodes = []
        self.order = []
        self._build(np.arange(len(self.lower), dtype=np.int64))

    def _build(self, indices: np.ndarray) -> int:
        node_index = len(self.nodes)
        node_lower = self.lower[indices].min(axis=0)
        node_upper = self.upper[indices].max(axis=0)
        self.nodes.append((node_lower, node_upper, -1, -1, -1, -1))
        if len(indices) <= self.leaf_size:
            start = len(self.order)
            self.order.extend(int(index) for index in indices)
            self.nodes[node_index] = (node_lower, node_upper, -1, -1, start, len(self.order))
            return node_index
        spread = np.ptp(self.centers[indices], axis=0)
        axis = int(np.argmax(spread))
        stable_order = np.argsort(self.centers[indices, axis], kind="mergesort")
        sorted_indices = indices[stable_order]
        middle = len(sorted_indices) // 2
        left = self._build(sorted_indices[:middle])
        right = self._build(sorted_indices[middle:])
        self.nodes[node_index] = (node_lower, node_upper, left, right, -1, -1)
        return node_index

    @staticmethod
    def _ray_box(
        origin: np.ndarray,
        direction: np.ndarray,
        lower: np.ndarray,
        upper: np.ndarray,
        max_distance: float,
    ) -> tuple[bool, float]:
        near = 0.0
        far = float(max_distance)
        for axis in range(3):
            component = float(direction[axis])
            coordinate = float(origin[axis])
            if abs(component) <= 1e-300:
                if coordinate < lower[axis] or coordinate > upper[axis]:
                    return False, far
                continue
            first = (float(lower[axis]) - coordinate) / component
            second = (float(upper[axis]) - coordinate) / component
            if first > second:
                first, second = second, first
            near = max(near, first)
            far = min(far, second)
            if far < near:
                return False, far
        return far >= max(near, 0.0), near

    def query_ray(
        self, origin: np.ndarray, direction: np.ndarray, max_distance: float
    ) -> np.ndarray:
        """Return stable IDs of boxes intersecting the forward ray segment."""
        if not self.nodes or max_distance <= 0.0:
            return np.empty(0, dtype=np.int64)
        found: list[int] = []
        stack = [0]
        while stack:
            node_id = stack.pop()
            lower, upper, left, right, start, end = self.nodes[node_id]
            intersects, _ = self._ray_box(origin, direction, lower, upper, max_distance)
            if not intersects:
                continue
            if left < 0:
                found.extend(self.order[start:end])
            else:
                # Push right first so traversal and diagnostics are stable left-first.
                stack.append(right)
                stack.append(left)
        if not found:
            return np.empty(0, dtype=np.int64)
        return np.asarray(sorted(found), dtype=np.int64)


def _tet4_data(mesh: "MeshData") -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    types = np.asarray(mesh.cell_types, dtype=np.str_)
    offsets = np.asarray(mesh.cell_offsets, dtype=np.int64)
    flat_cells = np.asarray(mesh.cell_nodes, dtype=np.int64)
    markers = np.asarray(mesh.element_markers, dtype=np.int64)
    if nodes.ndim != 2 or nodes.shape[1] != 3 or not np.all(np.isfinite(nodes)):
        raise ValueError("mesh nodes must be finite three-dimensional coordinates")
    if types.ndim != 1 or offsets.shape != (len(types) + 1,):
        raise ValueError("mesh cell CSR arrays have inconsistent lengths")
    if len(types) == 0 or np.any(types != "tet4"):
        raise ValueError("feature discovery requires a non-empty Tet4 mesh")
    if np.any(np.diff(offsets) != 4) or offsets[0] != 0 or offsets[-1] != len(flat_cells):
        raise ValueError("feature discovery requires four-node Tet4 cell connectivity")
    cells = flat_cells.reshape(-1, 4)
    if markers.shape != (len(cells),):
        raise ValueError("element markers must contain one entry per tetrahedron")
    if np.any(cells < 0) or np.any(cells >= len(nodes)):
        raise ValueError("tetrahedron references a node outside mesh.nodes")
    return nodes, cells, markers


def _surface(
    nodes: np.ndarray,
    cells: np.ndarray,
    face_nodes: Sequence[int],
    owner: int,
    marker: int,
) -> _Surface:
    ids = tuple(int(value) for value in face_nodes)
    triangle = nodes[np.asarray(ids, dtype=np.int64)]
    normal = np.cross(triangle[1] - triangle[0], triangle[2] - triangle[0])
    norm = float(np.linalg.norm(normal))
    if norm <= np.finfo(np.float64).tiny:
        raise ValueError("degenerate triangle in Tet4 face topology")
    normal /= norm
    face_center = triangle.mean(axis=0)
    cell_center = nodes[cells[owner]].mean(axis=0)
    if float(np.dot(normal, cell_center - face_center)) > 0.0:
        ids = (ids[0], ids[2], ids[1])
        triangle = nodes[np.asarray(ids, dtype=np.int64)]
        normal = -normal
    return _Surface(ids, int(marker), triangle, normal)


def _extract_surfaces(
    nodes: np.ndarray, cells: np.ndarray, markers: np.ndarray
) -> tuple[list[_Surface], dict[int, list[_Surface]]]:
    """Return oriented body/air faces and each marker's boundary faces."""
    local_faces = np.asarray(((1, 2, 3), (0, 2, 3), (0, 1, 3), (0, 1, 2)), dtype=np.int64)
    raw_faces = cells[:, local_faces].reshape(-1, 3)
    owners = np.repeat(np.arange(len(cells), dtype=np.int64), 4)
    canonical_faces = np.sort(raw_faces, axis=1)
    order = np.lexsort((owners, canonical_faces[:, 2], canonical_faces[:, 1], canonical_faces[:, 0]))
    canonical_faces = canonical_faces[order]
    owners = owners[order]

    starts = np.r_[0, np.flatnonzero(np.any(canonical_faces[1:] != canonical_faces[:-1], axis=1)) + 1]
    ends = np.r_[starts[1:], len(canonical_faces)]
    all_body_air: list[_Surface] = []
    by_marker: dict[int, list[_Surface]] = {}
    for begin, end in zip(starts, ends, strict=True):
        count = int(end - begin)
        if count > 2:
            raise ValueError("non-manifold Tet4 face has more than two incident cells")
        face_ids = canonical_faces[begin]
        owner_ids = owners[begin:end]
        owner_markers = markers[owner_ids]
        if count == 1:
            marker = int(owner_markers[0])
            if marker == 0:
                continue
            item = _surface(nodes, cells, face_ids, int(owner_ids[0]), marker)
            by_marker.setdefault(marker, []).append(item)
            continue
        if int(owner_markers[0]) == int(owner_markers[1]):
            continue
        for local_index in range(2):
            marker = int(owner_markers[local_index])
            other_marker = int(owner_markers[1 - local_index])
            if marker == 0:
                continue
            item = _surface(nodes, cells, face_ids, int(owner_ids[local_index]), marker)
            by_marker.setdefault(marker, []).append(item)
            if other_marker == 0:
                all_body_air.append(item)
    return all_body_air, by_marker


def _face_arrays(surfaces: Sequence[_Surface]) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    if not surfaces:
        return (
            np.empty((0, 3, 3), dtype=np.float64),
            np.empty((0, 3), dtype=np.float64),
            np.empty(0, dtype=np.int64),
            np.empty((0, 3), dtype=np.int64),
        )
    triangles = np.asarray([item.triangle for item in surfaces], dtype=np.float64)
    normals = np.asarray([item.normal for item in surfaces], dtype=np.float64)
    markers = np.asarray([item.marker for item in surfaces], dtype=np.int64)
    face_nodes = np.asarray([item.nodes for item in surfaces], dtype=np.int64)
    return triangles, normals, markers, face_nodes


def _morton3(points: np.ndarray, bounds: tuple[np.ndarray, np.ndarray]) -> np.ndarray:
    """Quantize points into a stable 20-bit Morton key for stratified probes."""
    low, high = bounds
    span = np.maximum(high - low, np.finfo(np.float64).tiny)
    q = np.clip((points - low) / span, 0.0, 1.0)
    coords = np.floor(q * ((1 << 20) - 1)).astype(np.uint32)
    key = np.zeros(len(points), dtype=np.uint64)
    for bit in range(20):
        key |= ((coords[:, 0].astype(np.uint64) >> bit) & 1) << (3 * bit)
        key |= ((coords[:, 1].astype(np.uint64) >> bit) & 1) << (3 * bit + 1)
        key |= ((coords[:, 2].astype(np.uint64) >> bit) & 1) << (3 * bit + 2)
    return key


def _sample_surface_ids(
    ids: np.ndarray,
    triangles: np.ndarray,
    normals: np.ndarray,
    max_probes: int,
    bounds: tuple[np.ndarray, np.ndarray],
) -> np.ndarray:
    """Select spatially and directionally stratified IDs without randomness."""
    ids = np.asarray(ids, dtype=np.int64)
    if len(ids) <= max_probes:
        return np.sort(ids)
    centers = triangles[ids].mean(axis=1)
    local_normals = normals[ids]
    dominant = np.argmax(np.abs(local_normals), axis=1)
    direction_bins = dominant * 2 + (local_normals[np.arange(len(ids)), dominant] < 0.0).astype(np.int64)
    groups = [(int(key), np.flatnonzero(direction_bins == key)) for key in np.unique(direction_bins)]
    if len(groups) > max_probes:
        groups = sorted(groups, key=lambda entry: (-len(entry[1]), entry[0]))[:max_probes]
        groups.sort(key=lambda entry: entry[0])
    remaining = max_probes - len(groups)
    total = sum(len(indices) for _, indices in groups)
    allocations = [1 + (remaining * len(indices)) // total for _, indices in groups]
    remainder = max_probes - sum(allocations)
    fractional = sorted(
        range(len(groups)),
        key=lambda index: (-(remaining * len(groups[index][1]) % total), groups[index][0]),
    )
    for index in fractional[:remainder]:
        allocations[index] += 1
    selected: list[int] = []
    for (_, local_ids), allocation in zip(groups, allocations, strict=True):
        allocation = min(allocation, len(local_ids))
        group_ids = ids[local_ids]
        group_centers = centers[local_ids]
        keys = _morton3(group_centers, bounds)
        spatial_order = np.lexsort((group_ids, keys))
        positions = np.floor((np.arange(allocation, dtype=np.float64) + 0.5) * len(local_ids) / allocation)
        selected.extend(int(group_ids[spatial_order[int(position)]]) for position in positions)
    return np.asarray(sorted(set(selected)), dtype=np.int64)


def _allocate_probe_budgets(counts: dict[int, int], max_probes: int) -> dict[int, int]:
    """Allocate one bounded, deterministic probe budget across body markers."""
    nonempty = [(int(marker), int(count)) for marker, count in counts.items() if count > 0]
    if not nonempty:
        return {}
    if sum(count for _, count in nonempty) <= max_probes:
        return {marker: count for marker, count in nonempty}
    active = sorted(nonempty, key=lambda entry: (-entry[1], entry[0]))[:max_probes]
    budgets = {marker: 1 for marker, _ in active}
    remaining = max_probes - len(active)
    capacities = {marker: count - 1 for marker, count in active}
    while remaining > 0 and any(capacity > 0 for capacity in capacities.values()):
        available = sum(capacity for capacity in capacities.values())
        allocations = {
            marker: min(
                capacity,
                (remaining * capacity) // available,
            )
            for marker, capacity in capacities.items()
        }
        allocated = sum(allocations.values())
        for marker, count in allocations.items():
            budgets[marker] += count
            capacities[marker] -= count
        remaining -= allocated
        if remaining == 0:
            break
        fractional_order = sorted(
            capacities,
            key=lambda marker: (-(remaining * capacities[marker] % max(available, 1)), marker),
        )
        progressed = False
        for marker in fractional_order:
            if remaining == 0:
                break
            if capacities[marker] > 0:
                budgets[marker] += 1
                capacities[marker] -= 1
                remaining -= 1
                progressed = True
        if not progressed:
            break
    return budgets


def _ray_triangle_hits(
    origin: np.ndarray,
    direction: np.ndarray,
    max_distance: float,
    candidate_ids: np.ndarray,
    triangles: np.ndarray,
) -> tuple[np.ndarray, np.ndarray]:
    """Vectorized two-sided Moller-Trumbore hits, returned in stable order."""
    if len(candidate_ids) == 0:
        return np.empty(0, dtype=np.int64), np.empty(0, dtype=np.float64)
    tri = triangles[candidate_ids]
    edge1 = tri[:, 1] - tri[:, 0]
    edge2 = tri[:, 2] - tri[:, 0]
    pvec = np.cross(np.broadcast_to(direction, edge2.shape), edge2)
    determinant = np.einsum("ij,ij->i", edge1, pvec)
    determinant_scale = np.linalg.norm(edge1, axis=1) * np.linalg.norm(edge2, axis=1)
    nonsingular = np.abs(determinant) > np.maximum(determinant_scale * 1e-13, np.finfo(float).tiny)
    safe_det = np.where(nonsingular, determinant, 1.0)
    inverse_det = 1.0 / safe_det
    tvec = origin - tri[:, 0]
    u = np.einsum("ij,ij->i", tvec, pvec) * inverse_det
    qvec = np.cross(tvec, edge1)
    v = np.einsum("j,ij->i", direction, qvec) * inverse_det
    distance = np.einsum("ij,ij->i", edge2, qvec) * inverse_det
    tolerance = 2e-10
    valid = (
        nonsingular
        & (u >= -tolerance)
        & (v >= -tolerance)
        & (u + v <= 1.0 + tolerance)
        & (distance >= 0.0)
        & (distance <= max_distance)
    )
    hit_ids = candidate_ids[valid]
    hit_distances = distance[valid]
    order = np.lexsort((hit_ids, hit_distances))
    return hit_ids[order], hit_distances[order]


def _probe_epsilon(point: np.ndarray, triangle: np.ndarray, global_scale: float) -> float:
    edge_scale = float(np.max(np.linalg.norm(triangle - np.roll(triangle, 1, axis=0), axis=1)))
    coordinate_scale = max(float(np.max(np.abs(point))), global_scale, np.finfo(float).tiny)
    return max(edge_scale * 1e-9, coordinate_scale * np.finfo(float).eps * 64.0)


def _surface_curvature_radii(surfaces: Sequence[_Surface], span: float) -> np.ndarray:
    """Estimate bounded radii from smooth neighboring triangle normals.

    Edges with a large normal jump are treated as geometric creases rather than
    smooth curvature. The radius estimate is clipped by the local edge scale
    and body span so a coarse or noisy faceting cannot create an unbounded
    refinement request.
    """
    radii = np.full(len(surfaces), np.inf, dtype=np.float64)
    if len(surfaces) < 2 or span <= 0.0:
        return radii
    edges: dict[tuple[int, int], list[int]] = {}
    centers = np.asarray([surface.triangle.mean(axis=0) for surface in surfaces])
    for surface_index, surface in enumerate(surfaces):
        a, b, c = surface.nodes
        for edge in ((min(a, b), max(a, b)), (min(b, c), max(b, c)), (min(c, a), max(c, a))):
            edges.setdefault(edge, []).append(surface_index)
    maximum_smooth_angle = np.deg2rad(45.0)
    for edge, adjacent in edges.items():
        if len(adjacent) != 2:
            continue
        first, second = adjacent
        dot = float(np.clip(np.dot(surfaces[first].normal, surfaces[second].normal), -1.0, 1.0))
        angle = float(np.arccos(dot))
        if angle <= 1e-5 or angle > maximum_smooth_angle:
            continue
        center_distance = float(np.linalg.norm(centers[first] - centers[second]))
        if center_distance <= np.finfo(float).tiny:
            continue
        first_vertices = dict(zip(surfaces[first].nodes, surfaces[first].triangle, strict=True))
        edge_length = float(np.linalg.norm(first_vertices[edge[0]] - first_vertices[edge[1]]))
        radius = min(span, max(center_distance / angle, edge_length / np.pi))
        radii[first] = min(radii[first], radius)
        radii[second] = min(radii[second], radius)
    return radii


def _curvature_limited_size(base_size: float, radius: float, span: float) -> float:
    """Apply a conservative chord limit at 5% of the local target sagitta."""
    if not np.isfinite(radius) or radius <= 0.0 or base_size <= 0.0 or span <= 0.0:
        return base_size
    sagitta = min(0.05 * base_size, 1e-3 * span)
    if sagitta <= 0.0 or sagitta >= radius:
        return base_size
    chord = 2.0 * np.sqrt(max(0.0, 2.0 * radius * sagitta - sagitta * sagitta))
    return min(base_size, float(chord))


def discover_features(
    mesh: "MeshData",
    *,
    air: bool,
    bodies: set[int],
    max_probes: int = 4096,
) -> list[Feature]:
    """Find air clearances or magnetic thicknesses from shared Tet4 geometry.

    Air probes start at selected body/air facets and follow their outward normal.
    Only the first material-entry intersection is accepted, so the open segment
    is classified as air and later walls behind intervening material are ignored.
    Ferro probes start on each selected marker boundary and follow its inward
    normal until the first exit from that same marked material.
    """
    if not isinstance(air, bool):
        raise TypeError("air must be a bool")
    if not isinstance(bodies, set) or any(
        isinstance(marker, (bool, np.bool_))
        or not isinstance(marker, (int, np.integer))
        or int(marker) <= 0
        for marker in bodies
    ):
        raise ValueError("bodies must be a set of positive material markers")
    bodies = {int(marker) for marker in bodies}
    if isinstance(max_probes, (bool, np.bool_)) or not isinstance(max_probes, (int, np.integer)) or max_probes <= 0:
        raise ValueError("max_probes must be a positive integer")
    max_probes = int(max_probes)
    if not bodies:
        return []
    nodes, cells, markers = _tet4_data(mesh)
    known_markers = set(int(value) for value in np.unique(markers) if int(value) != 0)
    unknown = bodies - known_markers
    if unknown:
        raise ValueError(f"selected body markers are absent from the mesh: {sorted(unknown)}")

    all_body_air, by_marker = _extract_surfaces(nodes, cells, markers)
    scale = float(np.linalg.norm(np.ptp(nodes, axis=0)))
    if scale <= 0.0:
        return []
    body_points = nodes[np.unique(cells[markers != 0])]
    body_lower = body_points.min(axis=0)
    body_upper = body_points.max(axis=0)
    body_span = float(np.linalg.norm(body_upper - body_lower))

    if air:
        target_surfaces = all_body_air
        source_ids = np.asarray(
            [index for index, item in enumerate(target_surfaces) if item.marker in bodies],
            dtype=np.int64,
        )
        source_markers = np.asarray(
            [target_surfaces[index].marker for index in source_ids], dtype=np.int64
        )
        triangles, normals, _, _ = _face_arrays(target_surfaces)
        if not len(source_ids):
            return []
        tree = _AABBTree(triangles.min(axis=1), triangles.max(axis=1))
        marker_budgets = _allocate_probe_budgets(
            {
                marker: int(np.count_nonzero(
                    source_markers == marker
                ))
                for marker in bodies
            },
            max_probes,
        )
        selected_parts = []
        for marker, budget in sorted(marker_budgets.items()):
            marker_ids = source_ids[source_markers == marker]
            selected_parts.append(_sample_surface_ids(
                marker_ids, triangles, normals, budget, (body_lower, body_upper)
            ))
        selected = np.sort(np.concatenate(selected_parts)) if selected_parts else np.empty(0, dtype=np.int64)
        feature_records: list[tuple[tuple[int, int], Feature]] = []
        seen_pairs: set[tuple[int, int]] = set()
        for source_id in selected:
            triangle = triangles[source_id]
            normal = normals[source_id]
            point = triangle.mean(axis=0)
            epsilon = _probe_epsilon(point, triangle, scale)
            origin = point + epsilon * normal
            candidate_ids = tree.query_ray(origin, normal, body_span)
            hit_ids, hit_distances = _ray_triangle_hits(
                origin, normal, body_span, candidate_ids, triangles
            )
            entering_positions = [
                position for position, (index, distance) in enumerate(
                    zip(hit_ids, hit_distances, strict=True)
                )
                if index != source_id
                and distance > 2.0 * epsilon
                and float(np.dot(normals[index], normal)) < -1e-9
            ]
            if not entering_positions:
                continue
            first_distance = float(hit_distances[entering_positions[0]])
            tie_tolerance = max(4.0 * epsilon, body_span * 1e-12)
            coincident = [
                position for position in entering_positions
                if float(hit_distances[position]) <= first_distance + tie_tolerance
            ]
            target_position = min(
                coincident,
                key=lambda position: (
                    float(np.dot(normals[hit_ids[position]], normal)),
                    int(hit_ids[position]),
                ),
            )
            target_id = int(hit_ids[target_position])
            opposing = float(np.dot(normals[target_id], normal))
            # A nearly grazing side wall is not an opposing normal clearance.
            if opposing > -0.15:
                continue
            pair = (min(int(source_id), int(target_id)), max(int(source_id), int(target_id)))
            if pair in seen_pairs:
                continue
            seen_pairs.add(pair)
            endpoint = origin + normal * float(hit_distances[target_position])
            distance = float(np.linalg.norm(endpoint - point))
            if distance <= epsilon:
                continue
            source_marker = target_surfaces[source_id].marker
            target_marker = target_surfaces[target_id].marker
            feature_records.append((pair, Feature(
                start_m=tuple(float(value) for value in point),
                end_m=tuple(float(value) for value in endpoint),
                marker=0,
                target_element_size_m=distance / AIR_GAP_CELLS,
                kind="air_gap",
                same_body_marker=source_marker if source_marker == target_marker else None,
            )))
        feature_records.sort(key=lambda record: record[0])
        return [feature for _, feature in feature_records]

    surfaces_by_marker: dict[int, list[_Surface]] = {
        marker: by_marker.get(marker, []) for marker in sorted(bodies)
    }
    marker_budgets = _allocate_probe_budgets(
        {marker: len(surfaces) for marker, surfaces in surfaces_by_marker.items()},
        max_probes,
    )
    all_features: list[Feature] = []
    for marker, surfaces in surfaces_by_marker.items():
        budget = marker_budgets.get(marker, 0)
        if not surfaces or budget <= 0:
            continue
        triangles, normals, _, _ = _face_arrays(surfaces)
        tree = _AABBTree(triangles.min(axis=1), triangles.max(axis=1))
        body_nodes = np.unique(cells[markers == marker])
        marker_lower = nodes[body_nodes].min(axis=0)
        marker_upper = nodes[body_nodes].max(axis=0)
        marker_span = float(np.linalg.norm(marker_upper - marker_lower))
        curvature_radii = _surface_curvature_radii(surfaces, marker_span)
        ids = np.arange(len(surfaces), dtype=np.int64)
        selected = _sample_surface_ids(
            ids, triangles, normals, budget, (marker_lower, marker_upper)
        )
        seen_pairs: set[tuple[int, int]] = set()
        marker_features: list[tuple[tuple[int, int], Feature]] = []
        for source_id in selected:
            triangle = triangles[source_id]
            outward = normals[source_id]
            point = triangle.mean(axis=0)
            inward = -outward
            epsilon = _probe_epsilon(point, triangle, scale)
            origin = point + epsilon * inward
            candidate_ids = tree.query_ray(origin, inward, marker_span)
            hit_ids, hit_distances = _ray_triangle_hits(
                origin, inward, marker_span, candidate_ids, triangles
            )
            exit_positions = [
                position for position, (index, distance) in enumerate(
                    zip(hit_ids, hit_distances, strict=True)
                )
                if index != source_id
                and distance > 2.0 * epsilon
                and float(np.dot(normals[index], inward)) > 1e-9
            ]
            if not exit_positions:
                continue
            first_distance = float(hit_distances[exit_positions[0]])
            tie_tolerance = max(4.0 * epsilon, marker_span * 1e-12)
            coincident = [
                position for position in exit_positions
                if float(hit_distances[position]) <= first_distance + tie_tolerance
            ]
            target_position = max(
                coincident,
                key=lambda position: (
                    float(np.dot(normals[hit_ids[position]], inward)),
                    -int(hit_ids[position]),
                ),
            )
            target_id = int(hit_ids[target_position])
            pair = (min(int(source_id), int(target_id)), max(int(source_id), int(target_id)))
            if pair in seen_pairs:
                continue
            seen_pairs.add(pair)
            endpoint = origin + inward * float(hit_distances[target_position])
            distance = float(np.linalg.norm(endpoint - point))
            if distance <= epsilon:
                continue
            thickness_target = distance / MAGNETIC_LAYER_CELLS
            curvature_target = min(
                _curvature_limited_size(thickness_target, float(curvature_radii[source_id]), marker_span),
                _curvature_limited_size(thickness_target, float(curvature_radii[target_id]), marker_span),
            )
            marker_features.append((pair, Feature(
                start_m=tuple(float(value) for value in point),
                end_m=tuple(float(value) for value in endpoint),
                marker=int(marker),
                target_element_size_m=curvature_target,
                kind="ferromagnet",
            )))
        marker_features.sort(key=lambda record: record[0])
        all_features.extend(feature for _, feature in marker_features)
    return all_features


def _segment_tet_intervals(
    start: np.ndarray,
    end: np.ndarray,
    cells: np.ndarray,
    nodes: np.ndarray,
    markers: np.ndarray,
    material_marker: int,
    tree: _AABBTree,
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    direction_vector = end - start
    length = float(np.linalg.norm(direction_vector))
    if length <= 0.0:
        return np.empty(0, dtype=np.int64), np.empty(0), np.empty(0)
    direction = direction_vector / length
    candidates = tree.query_ray(start, direction, length)
    candidates = candidates[markers[candidates] == material_marker]
    if len(candidates) == 0:
        return candidates, np.empty(0), np.empty(0)
    tetra = nodes[cells[candidates]]
    base = tetra[:, 0]
    basis = np.swapaxes(tetra[:, 1:] - base[:, None, :], 1, 2)
    try:
        inverse = np.linalg.inv(basis)
    except np.linalg.LinAlgError as error:
        raise ValueError("degenerate Tet4 encountered during segment measurement") from error
    local_start = np.einsum("nij,nj->ni", inverse, start - base)
    local_rate = np.einsum("nij,j->ni", inverse, direction_vector)
    bary_start = np.column_stack((1.0 - local_start.sum(axis=1), local_start))
    bary_rate = np.column_stack((-local_rate.sum(axis=1), local_rate))
    lower = np.zeros(len(candidates), dtype=np.float64)
    upper = np.ones(len(candidates), dtype=np.float64)
    valid = np.ones(len(candidates), dtype=bool)
    bary_tolerance = 1e-10
    slope_epsilon = 1e-14
    for coordinate in range(4):
        value = bary_start[:, coordinate]
        slope = bary_rate[:, coordinate]
        rising = slope > slope_epsilon
        falling = slope < -slope_epsilon
        parallel = ~(rising | falling)
        valid &= ~(parallel & (value < -bary_tolerance))
        lower[rising] = np.maximum(
            lower[rising], (-bary_tolerance - value[rising]) / slope[rising]
        )
        upper[falling] = np.minimum(
            upper[falling], (-bary_tolerance - value[falling]) / slope[falling]
        )
    lower = np.maximum(lower, 0.0)
    upper = np.minimum(upper, 1.0)
    valid &= upper > lower + 1e-12
    hit_ids = candidates[valid]
    hit_lower = lower[valid]
    hit_upper = upper[valid]
    order = np.lexsort((hit_ids, hit_lower))
    return hit_ids[order], hit_lower[order], hit_upper[order]


def _merged_intervals(lower: np.ndarray, upper: np.ndarray, tolerance: float = 0.0) -> list[list[float]]:
    merged: list[list[float]] = []
    for lo, hi in zip(lower, upper, strict=True):
        if not merged or lo > merged[-1][1] + tolerance:
            merged.append([float(lo), float(hi)])
        elif hi > merged[-1][1]:
            merged[-1][1] = float(hi)
    return merged


def retrace_same_body_clearances(
    mesh: "MeshData", anchors: Sequence[Feature],
) -> tuple[list[Feature], list[Feature]]:
    """Locate previously sampled air passages on their physical lines in a new Tet4 mesh."""
    if not anchors:
        return [], []
    nodes, cells, markers = _tet4_data(mesh)
    vertices = nodes[cells]
    tree = _AABBTree(vertices.min(axis=1), vertices.max(axis=1), leaf_size=16)
    recovered, missing = [], []
    for anchor in anchors:
        if anchor.same_body_marker is None:
            raise ValueError("clearance tracking requires a same-body air probe")
        start, end = np.asarray(anchor.start_m), np.asarray(anchor.end_m)
        span = end - start
        width = float(np.linalg.norm(span))
        # The old walls are at 1/3 and 2/3 on the extended segment. Require an
        # unbroken air interval containing the old centre, bounded on both sides
        # by this magnet. A remote slit or two pieces of air cannot replace it.
        first, last = start - span, end + span
        coordinate_scale = max(float(np.max(np.abs([first, last]))), width)
        tolerance = max(1e-8, 64.0 * np.finfo(float).eps * coordinate_scale / (3.0 * width))
        _, air_lo, air_hi = _segment_tet_intervals(first, last, cells, nodes, markers, 0, tree)
        _, wall_lo, wall_hi = _segment_tet_intervals(
            first, last, cells, nodes, markers, anchor.same_body_marker, tree,
        )
        for lo, hi in _merged_intervals(air_lo, air_hi, tolerance):
            if not (lo < 0.5 - tolerance and hi > 0.5 + tolerance):
                continue
            # Allow faceting to move each wall by at most half the old width,
            # and require at least half the old aperture to remain open.
            if (abs(lo - 1 / 3) > 1 / 6 + tolerance or abs(hi - 2 / 3) > 1 / 6 + tolerance
                    or hi - lo < 1 / 6 - tolerance):
                continue
            touches_left = np.any((wall_lo < lo - tolerance) & (np.abs(wall_hi - lo) <= tolerance))
            touches_right = np.any((wall_hi > hi + tolerance) & (np.abs(wall_lo - hi) <= tolerance))
            if not (touches_left and touches_right):
                continue
            if abs(lo - 1 / 3) <= tolerance and abs(hi - 2 / 3) <= tolerance:
                recovered.append(anchor)
            else:
                recovered.append(Feature(
                    tuple(first + (3 * lo) * span), tuple(first + (3 * hi) * span),
                    0, 3 * (hi - lo) * width / AIR_GAP_CELLS, "air_gap", anchor.same_body_marker,
                ))
            break
        else:
            missing.append(anchor)
    return recovered, missing


def measure_features(
    mesh: "MeshData",
    features: Sequence[Feature],
    *,
    geometry_tolerance_m: float | None = None,
) -> dict[str, object]:
    """Measure final Tet4 chord resolution and coverage for each normal probe."""
    nodes, cells, markers = _tet4_data(mesh)
    if not isinstance(features, Sequence):
        raise TypeError("features must be a sequence of Feature values")
    if any(not isinstance(feature, Feature) for feature in features):
        raise TypeError("features must contain only Feature values")
    if not features:
        return {
            "feature_count": 0,
            "passed_features": 0,
            "failed_features": 0,
            "pass": False,
            "maximum_normalized_chord": None,
            "minimum_coverage_fraction": None,
            "minimum_distinct_tetrahedra": 0,
            "features": [],
        }

    cell_vertices = nodes[cells]
    tree = _AABBTree(cell_vertices.min(axis=1), cell_vertices.max(axis=1), leaf_size=16)
    mesh_scale = float(np.linalg.norm(np.ptp(nodes, axis=0)))
    if geometry_tolerance_m is not None:
        if not np.isfinite(geometry_tolerance_m) or geometry_tolerance_m < 0.0:
            raise ValueError("geometry_tolerance_m must be finite and non-negative")
        requested_geometry_tolerance = float(geometry_tolerance_m)
    else:
        # A conservative default for OCC/model roundoff; callers with a known
        # CAD tolerance can supply it explicitly. The per-feature 2% cap below
        # prevents this mesh-scale estimate from consuming a meaningful share
        # of a narrow feature.
        requested_geometry_tolerance = mesh_scale * 1e-5
    reports: list[dict[str, object]] = []
    for feature_index, feature in enumerate(features):
        start = np.asarray(feature.start_m, dtype=np.float64)
        end = np.asarray(feature.end_m, dtype=np.float64)
        length = float(np.linalg.norm(end - start))
        cell_ids, lower, upper = _segment_tet_intervals(
            start, end, cells, nodes, markers, feature.marker, tree
        )
        chords = (upper - lower) * length
        if len(chords):
            merged = _merged_intervals(lower, upper)
            start_deficit_fraction = max(0.0, merged[0][0]) if merged else 1.0
            end_deficit_fraction = max(0.0, 1.0 - merged[-1][1]) if merged else 0.0
            internal_gap_fraction = sum(
                max(0.0, next_interval[0] - previous_interval[1])
                for previous_interval, next_interval in zip(merged, merged[1:])
            )
            covered = sum(max(0.0, hi - lo) for lo, hi in merged)
            coverage = min(1.0, max(0.0, covered))
            coverage_deficit_m = (start_deficit_fraction + end_deficit_fraction) * length
            internal_gap_m = internal_gap_fraction * length
            max_chord = float(chords.max())
            normalized = max_chord / feature.target_element_size_m
            distinct = int(len(np.unique(cell_ids)))
            chord_rows = [
                {
                    "tetrahedron_index": int(cell_id),
                    "start_fraction": float(lo),
                    "end_fraction": float(hi),
                    "length_m": float(chord),
                }
                for cell_id, lo, hi, chord in zip(cell_ids, lower, upper, chords, strict=True)
            ]
        else:
            coverage = 0.0
            max_chord = None
            normalized = None
            distinct = 0
            coverage_deficit_m = length
            internal_gap_m = 0.0
            chord_rows = []
        required_cells = AIR_GAP_CELLS if feature.kind == "air_gap" else MAGNETIC_LAYER_CELLS
        coverage_allowance_m = min(requested_geometry_tolerance, 0.02 * length)
        numerical_coverage_tolerance_m = max(
            length * 1e-10,
            mesh_scale * np.finfo(np.float64).eps * 64.0,
        )
        passed = (
            coverage_deficit_m <= coverage_allowance_m + numerical_coverage_tolerance_m
            and internal_gap_m <= numerical_coverage_tolerance_m
            and distinct >= required_cells
            and normalized is not None
            and normalized <= 1.0 + 1e-8
        )
        reports.append({
            "feature_index": feature_index,
            "kind": feature.kind,
            "marker": feature.marker,
            "same_body_marker": feature.same_body_marker,
            "start_m": list(feature.start_m),
            "end_m": list(feature.end_m),
            "feature_length_m": length,
            "target_element_size_m": feature.target_element_size_m,
            "distinct_tetrahedra": distinct,
            "required_tetrahedra": required_cells,
            "covered_length_m": float(coverage * length),
            "coverage_fraction": coverage,
            "coverage_deficit_m": float(coverage_deficit_m),
            "coverage_allowance_m": float(coverage_allowance_m),
            "internal_gap_m": float(internal_gap_m),
            "maximum_chord_m": max_chord,
            "maximum_normalized_chord": float(normalized) if normalized is not None else None,
            "cell_lengths_m": chord_rows,
            "pass": bool(passed),
        })
    normalized_values = [
        float(report["maximum_normalized_chord"])
        for report in reports
        if report["maximum_normalized_chord"] is not None
    ]
    coverages = [float(report["coverage_fraction"]) for report in reports]
    counts = [int(report["distinct_tetrahedra"]) for report in reports]
    passed_count = sum(bool(report["pass"]) for report in reports)
    return {
        "feature_count": len(reports),
        "passed_features": passed_count,
        "failed_features": len(reports) - passed_count,
        "pass": passed_count == len(reports),
        "maximum_normalized_chord": max(normalized_values, default=None),
        "minimum_coverage_fraction": min(coverages, default=0.0),
        "minimum_distinct_tetrahedra": min(counts, default=0),
        "features": reports,
    }
