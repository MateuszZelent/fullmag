"""Local interpolation indicators for the isolated Tet4 meshing preparation."""

from itertools import combinations

import numpy as np

from ._gmsh_types import _MIXED_CELL_LOCAL_FACETS
from ._mixed_face_incidence import build_mixed_face_incidence

_TET_EDGES = np.asarray(list(combinations(range(4), 2)))
_QUADRATURE = np.full((4, 4), (5.0 - np.sqrt(5.0)) / 20.0)
np.fill_diagonal(_QUADRATURE, (5.0 + 3.0 * np.sqrt(5.0)) / 20.0)


def tetrahedra_barycentric_gradients(vertices):
    inverse = np.linalg.inv(vertices[:, 1:] - vertices[:, :1]).transpose(0, 2, 1)
    return np.concatenate((-inverse.sum(axis=1, keepdims=True), inverse), axis=1)


def field_error_on_tetrahedra(reference, vertices):
    """Measure vector H interpolation in P2 on first-order geometric tetrahedra."""
    n = len(vertices)
    bary_grad = tetrahedra_barycentric_gradients(vertices)
    quadrature_m = np.einsum("qv,cvd->cqd", _QUADRATURE, vertices)
    midpoints_m = vertices[:, _TET_EDGES].mean(axis=2)
    dofs = np.concatenate((vertices, midpoints_m), axis=1)
    sample_potential = getattr(reference, "potential", None)
    if sample_potential is None:
        potential, _ = reference.sample(dofs.reshape(-1, 3))
    else:
        potential = sample_potential(dofs.reshape(-1, 3))
    _, field = reference.sample(quadrature_m.reshape(-1, 3))
    field = field.reshape(n, 4, 3)
    potential = potential.reshape(n, 10)
    # Subtract a cell-local constant before multiplying by inverse edge lengths.
    potential -= potential[:, :1].copy()
    i, j = _TET_EDGES.T
    corner_grad = (4.0 * _QUADRATURE[None, :, :, None] - 1.0) * bary_grad[:, None]
    edge_grad = 4.0 * (
        _QUADRATURE[None, :, i, None] * bary_grad[:, None, j]
        + _QUADRATURE[None, :, j, None] * bary_grad[:, None, i]
    )
    phi_grad = np.einsum("cqiD,ci->cqD", np.concatenate((corner_grad, edge_grad), axis=2), potential)
    error = np.sqrt(np.mean(np.sum((field + phi_grad) ** 2, axis=2), axis=1))
    scale = np.sqrt(np.mean(np.sum(field**2, axis=2), axis=1))
    return error, scale


def texture_error_on_tetrahedra(sample, vertices, exchange_jpm):
    """Compare nodal P1 texture and its exchange energy with interior samples."""
    nodal = sample(vertices.reshape(-1, 3)).reshape(len(vertices), 4, 3)
    coordinates = np.einsum("qv,cvd->cqd", _QUADRATURE, vertices)
    exact = sample(coordinates.reshape(-1, 3)).reshape(len(vertices), 4, 3)
    linear = np.einsum("qv,cvd->cqd", _QUADRATURE, nodal)
    norm = np.linalg.norm(linear, axis=2)
    direction = np.einsum("cqd,cqd->cq", exact, linear) / np.maximum(norm, 1e-14)
    degrees = np.degrees(np.arccos(np.clip(direction, -1.0, 1.0))).max(axis=1)
    volume = np.abs(np.linalg.det(vertices[:, 1:] - vertices[:, :1])) / 6.0
    gradients = tetrahedra_barycentric_gradients(vertices)
    density = exchange_jpm * np.sum(np.einsum("cvi,cvj->cij", nodal, gradients) ** 2, axis=(1, 2))
    # Central difference scale follows the local geometric inradius.
    faces = vertices[:, [[0, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]]]
    areas = np.linalg.norm(np.cross(faces[:, :, 1] - faces[:, :, 0], faces[:, :, 2] - faces[:, :, 0]), axis=2)
    step = (0.01 * 6.0 * volume / areas.sum(axis=1))[:, None, None]
    derivatives = []
    for axis in np.eye(3):
        plus = sample((coordinates + step * axis).reshape(-1, 3)).reshape(len(vertices), 4, 3)
        minus = sample((coordinates - step * axis).reshape(-1, 3)).reshape(len(vertices), 4, 3)
        derivatives.append((plus - minus) / (2.0 * step))
    exact_density = exchange_jpm * np.mean(np.sum(np.square(derivatives), axis=(0, 3)), axis=1)
    return degrees, np.abs(density - exact_density) * volume, exact_density * volume


def potential_dofs(mesh):
    """Count all P2 H1 degrees of freedom before applying essential constraints."""
    tets = mesh.cell_nodes.reshape(-1, 4)
    edges = np.sort(tets[:, _TET_EDGES].reshape(-1, 2), axis=1).astype(np.int64)
    encoded = edges[:, 0] * np.int64(mesh.n_nodes) + edges[:, 1]
    return int(mesh.n_nodes + len(np.unique(encoded)))


def air_neighbor_growth(mesh):
    """Summarize adjacent_size_growth.v1 on full air/air faces of a Tet4 mesh."""
    air = mesh.element_markers == 0
    tets = mesh.cell_nodes.reshape(-1, 4)[air]
    incidence = build_mixed_face_incidence(
        node_count=mesh.n_nodes,
        cell_types=mesh.cell_types[air],
        cell_offsets=np.arange(len(tets) + 1, dtype=np.int64) * 4,
        cell_nodes=tets.ravel(),
        local_facets=_MIXED_CELL_LOCAL_FACETS,
        facet_offsets=np.zeros(1, dtype=np.int64),
        facet_nodes=np.empty(0, dtype=np.int32),
    )
    if np.any(incidence.cell_owner_counts > 2):
        raise ValueError("non-manifold air mesh in automatic grading")
    starts = incidence.offsets[:-1][incidence.cell_owner_counts == 2]
    if not len(starts):
        return {"pairs": 0, "p50": None, "p95": None, "maximum": None}

    longest = np.zeros(len(tets))
    for i, j in _TET_EDGES:
        edge = mesh.nodes[tets[:, i]] - mesh.nodes[tets[:, j]]
        np.maximum(longest, np.linalg.norm(edge, axis=1), out=longest)
    if not np.all(np.isfinite(longest) & (longest > 0)):
        raise ValueError("invalid air tetrahedron edge length in automatic grading")
    left = longest[incidence.members[starts]]
    right = longest[incidence.members[starts + 1]]
    ratios = np.maximum(left, right) / np.minimum(left, right)
    median, p95 = np.percentile(ratios, [50, 95])
    return {"pairs": int(len(ratios)), "p50": float(median), "p95": float(p95),
            "maximum": float(ratios.max())}
