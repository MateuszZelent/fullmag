"""Extract a common Lagrange geometry from a disposable, post-fragment OCC model."""

from __future__ import annotations

from dataclasses import replace
from itertools import combinations
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray

from ._gmsh_types import MeshData
from ._quadratic_mesh import QuadraticGeometry, quadratic_geometry_from_tet10

_CHUNK = 16384
CAD_SUFFIXES = frozenset({".step", ".stp", ".iges", ".igs", ".brep"})
GeometryOrder = Literal["linear", "auto", "quadratic"]


def geometry_order_options(geometry_order: GeometryOrder) -> dict[str, GeometryOrder]:
    """Pass the optional geometry request without altering legacy generator calls."""
    if not isinstance(geometry_order, str) or geometry_order not in ("linear", "auto", "quadratic"):
        raise ValueError("geometry_order must be 'linear', 'auto', or 'quadratic'")
    return {} if geometry_order == "linear" else {"geometry_order": geometry_order}


def apply_occ_geometry(
    gmsh: Any,
    mesh: MeshData,
    *,
    geometry_order: GeometryOrder,
    scale_to_m: float | NDArray,
) -> MeshData:
    """Finish the SI mesh after all work requiring the original linear Gmsh model."""
    if not geometry_order_options(geometry_order):
        return mesh
    data = _occ_quadratic_data(
        gmsh, mesh, scale_to_m=scale_to_m, force=geometry_order == "quadratic",
    )
    if data is None:  # Affine CAD in automatic mode.
        return mesh
    from ._quadratic_projection import certify_quadratic_candidate

    candidate, cad_faces = data
    # Global edge keys survive local orientation changes. Keep every CAD face
    # fixed during repair, including unmarked faces inside one material.
    mesh = mesh.oriented_copy()
    certified = certify_quadratic_candidate(mesh, candidate, cad_faces=cad_faces)
    if not isinstance(certified, QuadraticGeometry):
        raise ValueError("Quadratic CAD projection did not return a certified geometry")
    return replace(mesh, quadratic_geometry=certified)


def is_collapsed_occ_curve(gmsh: Any, tag: int) -> bool:
    """Distinguish a pole from a real closed curve without dropping a mesh trace."""
    model = gmsh.model
    length = float(model.occ.getMass(1, tag))
    tolerance = float(gmsh.option.getNumber("Geometry.Tolerance"))
    if not (0.0 <= length <= tolerance and np.isfinite(tolerance)):
        return False
    ends = model.getBoundary([(1, tag)], combined=False, oriented=False)
    if not ends or any(dim != 0 for dim, _ in ends) or len({abs(t) for _, t in ends}) != 1:
        return False
    types, cells, nodes = model.mesh.getElements(1, tag)
    return not (len(types) or len(cells) or len(nodes))


def curved_occ_entities(gmsh: Any) -> tuple[tuple[int, int], ...]:
    """Find potentially curved CAD entities, including internal and air-only faces.

    A trimmed plane can still have circular edges. A spline is a candidate even
    if a few sampled points happen to have zero curvature.
    """
    model = gmsh.model
    entities = model.getEntities(3)
    if not entities:
        raise ValueError("Expected CAD volumes after OCC fragmentation")
    curved = []
    for dim, affine in ((2, "Plane"), (1, "Line")):
        boundary = model.getBoundary(entities, combined=False, oriented=False)
        entities = sorted({(int(d), abs(int(tag))) for d, tag in boundary if d == dim})
        if dim == 2 and not entities:
            raise ValueError("No CAD faces on the OCC volumes")
        for entity in entities:
            kind = model.getType(*entity)
            if dim == 1 and kind == "Unknown" and is_collapsed_occ_curve(gmsh, entity[1]):
                continue
            if not kind or kind.startswith(("Discrete", "Unknown")):
                raise ValueError(f"No CAD parameterization for entity {entity} ({kind})")
            if kind != affine:
                curved.append(entity)
    return tuple(curved)


class _NodeRows:
    """Map persistent Gmsh tags to row indices without allocating by sparse IDs."""

    def __init__(self, tags: NDArray):
        if tags.ndim != 1 or not tags.size or tags.dtype.kind not in "iu" or tags.min() <= 0:
            raise ValueError("Expected positive integer Gmsh node tags")
        self.tags = tags.astype(np.uint64, copy=False)
        self.dense = int(tags.max()) <= 4 * len(tags)
        if self.dense:
            self.rows = np.full(int(tags.max()) + 1, -1, dtype=np.intp)
            self.rows[self.tags] = np.arange(len(tags))
            duplicate = np.any(self.rows[self.tags] != np.arange(len(tags)))
        else:
            self.rows = np.argsort(self.tags)
            self.tags = self.tags[self.rows]
            duplicate = np.any(self.tags[1:] == self.tags[:-1])
        if duplicate:
            raise ValueError("Duplicate Gmsh node tags")

    def get(self, tags: NDArray) -> NDArray:
        if self.dense:
            if tags.size and int(tags.max()) < len(self.rows):
                rows = self.rows[tags]
                if np.all(rows >= 0):
                    return rows
        else:
            indices = np.searchsorted(self.tags, tags)
            if np.all(indices < len(self.tags)) and np.array_equal(self.tags[indices], tags):
                return self.rows[indices]
        raise ValueError("Missing or renumbered Gmsh node tags after order elevation")


def _block(api: Any, dim: int, expected: int, width: int) -> NDArray:
    types, element_tags, blocks = api.getElements(dim)
    if list(types) != [expected] or len(blocks) != 1 or len(element_tags) != 1:
        raise ValueError(f"Expected only Gmsh element type {expected} in dimension {dim}")
    data = np.asarray(blocks[0])
    if (data.dtype.kind not in "iu" or not data.size or data.min() <= 0
            or data.size != width * len(element_tags[0])):
        raise ValueError(f"Invalid Gmsh connectivity for element type {expected}")
    return data.astype(np.uint64, copy=False).reshape(-1, width)


def _quadratic_block(api: Any, dim: int, corners: _NodeRows) -> tuple[NDArray, NDArray]:
    """Derive edge slots from reference locations, never from physical proximity."""
    kind, width = (11, 10) if dim == 3 else (9, 6)
    _, actual_dim, degree, count, local, primary = api.getElementProperties(kind)
    if (actual_dim, degree, count, primary) != (dim, 2, width, dim + 1):
        raise ValueError(f"Unexpected Gmsh properties for element type {kind}")
    ref = np.asarray(local).reshape(width, dim)
    pairs = np.array(list(combinations(range(primary), 2)))
    midpoints = ref[pairs].mean(axis=1)
    matches = np.all(midpoints[:, None] == ref[None, primary:], axis=2)
    if not (np.all(matches.sum(axis=0) == 1) and np.all(matches.sum(axis=1) == 1)):
        raise ValueError(f"Ambiguous Gmsh reference edge numbering for type {kind}")
    block = _block(api, dim, kind, width)
    return corners.get(block[:, :primary]), block[:, primary + matches.argmax(axis=1)]


def _simplex_keys(rows: NDArray) -> NDArray:
    """Exact unordered keys for topology comparisons, independent of orientation."""
    ordered = np.ascontiguousarray(np.sort(rows, axis=1), dtype=np.int64)
    width = ordered.shape[1] * ordered.itemsize
    return ordered.view(np.dtype((np.void, width))).ravel()


def _surface_keys(elements: NDArray, faces: NDArray, node_count: int) -> NDArray:
    """Check all CAD triangles, including those outside physical groups."""
    keys = np.sort(_simplex_keys(faces))
    if np.any(keys[1:] == keys[:-1]):
        raise ValueError("Duplicate triangle on the linear OCC mesh")
    # Three valid volume edges need not bound a tetrahedron face. Only query
    # triples made of CAD surface vertices and bound memory on large airboxes.
    on_surface = np.zeros(node_count, dtype=bool)
    on_surface[faces] = True
    incidence = np.zeros(len(keys), dtype=np.int64)
    local_faces = np.array(list(combinations(range(4), 3)))
    for start in range(0, len(elements), _CHUNK):
        batch = elements[start:start + _CHUNK]
        triangles = batch[:, local_faces]
        query = _simplex_keys(triangles[on_surface[triangles].all(axis=2)])
        index = np.searchsorted(keys, query).clip(max=len(keys) - 1)
        np.add.at(incidence, index[keys[index] == query], 1)
    if np.any((incidence == 0) | (incidence > 2)):
        raise ValueError("An OCC triangle is not a tetrahedron face with one or two owners")
    return keys


def _tetrahedron_edges(corners: NDArray, tags: NDArray, elements: NDArray) -> NDArray:
    """Reorder both cells and local edges into the linear MeshData convention."""
    actual = _simplex_keys(corners)
    expected = _simplex_keys(elements)
    order = np.argsort(actual)
    sorted_keys = actual[order]
    target = np.argsort(expected)
    if (not np.array_equal(sorted_keys, expected[target])
            or np.any(sorted_keys[:-1] == sorted_keys[1:])):
        raise ValueError("Tet10 connectivity differs from the original Tet4 cells or repeats a cell")
    source = np.empty_like(order)
    source[target] = order
    i, j = np.triu_indices(4, k=1)
    slot = np.zeros((4, 4), dtype=int)
    slot[i, j] = slot[j, i] = np.arange(6)
    result = np.empty_like(tags)
    for start in range(0, len(source), _CHUNK):
        part = slice(start, start + _CHUNK)
        rows = source[part]
        local = (elements[part, :, None] == corners[rows, None, :]).argmax(axis=2)
        result[part] = np.take_along_axis(
            tags[rows], slot[local[:, i], local[:, j]], axis=1
        )
    return result


def _elevate(gmsh: Any) -> None:
    # Preserve the linear corner identities. Do not optimize the linear vertices
    # or inherit a request to create midpoints by straight interpolation.
    options = ("Mesh.SecondOrderLinear", "Mesh.Renumber", "Mesh.HighOrderOptimize")
    previous = {name: gmsh.option.getNumber(name) for name in options}
    try:
        for name in options:
            gmsh.option.setNumber(name, 0)
        gmsh.model.mesh.setOrder(2)
    finally:
        for name, value in previous.items():
            gmsh.option.setNumber(name, value)


def occ_quadratic_candidate(
    gmsh: Any, mesh_m: MeshData, *, scale_to_m: float | NDArray
) -> QuadraticGeometry | None:
    """Call last, after ordinary extraction and scaling, before gmsh.finalize().

    The current Gmsh model is elevated in place. The extracted MeshData stays
    untouched. Supply the same scalar or XYZ multiplier used for the vertices,
    e.g. 1 / SCALE for micrometre-scaled OCC. Returns None for planar models.
    This is a candidate only. Before use call geometry.validate(mesh_m.nodes,
    mesh_m.elements, mesh_m.element_markers) on the final oriented mesh.
    """
    data = _occ_quadratic_data(gmsh, mesh_m, scale_to_m=scale_to_m, force=False)
    return data[0] if data is not None else None


def _occ_quadratic_data(
    gmsh: Any, mesh_m: MeshData, *, scale_to_m: float | NDArray, force: bool,
) -> tuple[QuadraticGeometry, NDArray] | None:
    if not curved_occ_entities(gmsh) and not force:
        return None
    if (mesh_m.periodic_boundary_pairs or mesh_m.periodic_node_pairs
            or mesh_m.periodic_mesh_certificate is not None
            or np.any(mesh_m.facet_roles == "periodic_seam")):
        raise ValueError("Quadratic CAD geometry does not support periodic topology")
    scale = np.asarray(scale_to_m)
    if (scale.shape not in ((), (3,)) or scale.dtype.kind not in "fiu"
            or not np.isfinite(scale).all() or np.any(scale <= 0)):
        raise ValueError("Expected a finite positive scalar or XYZ scale to metres")
    identity = mesh_m.vertex_identity
    if identity is None or identity["issuer"] != "gmsh_node_tags.v1":
        raise ValueError("Quadratic OCC geometry requires original Gmsh vertex identities")
    elements, marked = mesh_m.elements, mesh_m.boundary_faces
    vertex_tags = np.asarray(identity["vertex_ids"], dtype=np.uint64)
    corners = _NodeRows(vertex_tags)
    api = gmsh.model.mesh
    # Physical groups can select only a subset. Also check the unmarked faces
    # on material interfaces and the exterior of the surrounding air.
    linear_faces = _surface_keys(elements, corners.get(_block(api, 2, 2, 3)), len(vertex_tags))
    if len(marked) and not np.isin(_simplex_keys(marked), linear_faces).all():
        raise ValueError("Missing marked triangle on the linear OCC mesh")
    _elevate(gmsh)
    tags, xyz, _ = api.getNodes()
    all_nodes = _NodeRows(np.asarray(tags))
    positions = np.asarray(xyz, dtype=np.float64).reshape(len(tags), 3) * scale
    vertices = all_nodes.get(vertex_tags)
    if not np.allclose(positions[vertices], mesh_m.nodes, rtol=8 * np.finfo(float).eps, atol=0):
        raise ValueError("Gmsh vertex positions changed or scale_to_m disagrees with MeshData")
    tri, face_tags = _quadratic_block(api, 2, corners)
    if not np.array_equal(np.sort(_simplex_keys(tri)), linear_faces):
        raise ValueError("Tri6 connectivity differs from the original OCC faces")
    tet, volume_tags = _quadratic_block(api, 3, corners)
    edge_tags = _tetrahedron_edges(tet, volume_tags, elements)
    del tet, volume_tags
    edge_rows = all_nodes.get(edge_tags)
    is_vertex = np.zeros(len(tags), dtype=bool)
    is_vertex[vertices] = True
    if np.any(is_vertex[edge_rows]):
        raise ValueError("Gmsh reused a vertex as an edge node")
    geometry = quadratic_geometry_from_tet10(
        mesh_m.nodes, elements, edge_tags, positions[edge_rows],
        boundary_faces=tri, boundary_edge_node_ids=face_tags,
    )
    return geometry, tri
