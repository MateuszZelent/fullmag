"""Static local sizing proposals from a single, identified mesh snapshot."""
from __future__ import annotations

import math
from typing import Any

import numpy as np

from ._local_rules import validate_rule


def _identity(*values: str) -> None:
    if any(not isinstance(value, str) or not value.strip() for value in values):
        raise ValueError("A nonempty mesh or field identity is required")


def suggest_magnetization_angle(
    mesh: Any, values: Any, *, id: str, marker: int, part_id: str, field_revision: str,
    generation_id: str, field_generation_id: str, topology_hash: str, field_topology_hash: str,
) -> dict:
    """Return local_rule arguments for the largest nodal angle in one magnetic part.

    Vectors must be in global node order. The caller supplies generation IDs
    and topology hashes from the two snapshots. No mesh or field is modified.
    """
    _identity(id, generation_id, field_revision, part_id, topology_hash)
    if generation_id != field_generation_id or topology_hash != field_topology_hash:
        raise ValueError("Field and mesh identity mismatch")
    if type(marker) is not int or marker <= 0:
        raise ValueError("Select one magnetic marker")
    m = np.asarray(values)
    nodes = np.asarray(mesh.nodes)
    if (m.shape != nodes.shape or m.ndim != 2 or m.shape[1] != 3 or m.dtype.kind not in "iuf"
            or np.any(np.asarray(mesh.cell_types) != "tet4")):
        raise ValueError("Expected complete three-component nodal data and a Tet4 mesh")
    cells = np.asarray(mesh.elements)
    markers = np.asarray(mesh.element_markers)
    if cells.shape != (len(markers), 4) or cells.dtype.kind not in "ui":
        raise ValueError("Inconsistent Tet4 indexing")
    # Keep the edge traversal and tie breaking identical to Control Room.
    a = [0, 0, 1, 0, 1, 2]
    b = [1, 2, 2, 3, 3, 3]
    best, pair = 1., None
    for start in range(0, len(cells), 32768):
        end = start + 32768
        ids = cells[start:end][markers[start:end] == marker]
        if not len(ids):
            continue
        if ids.min() < 0 or ids.max() >= len(nodes):
            raise ValueError("Invalid Tet4 connectivity")
        unit = np.asarray(m[ids], dtype=np.float64)
        magnitude = np.linalg.norm(unit, axis=2)
        if not np.all(np.isfinite(magnitude) & (magnitude > 0)):
            raise ValueError("Undefined magnetization direction")
        unit /= magnitude[:, :, None]
        dot = np.einsum("ijk,ijk->ij", unit[:, a], unit[:, b])
        row, edge = divmod(int(dot.argmin()), 6)
        if dot[row, edge] < best:
            best = float(dot[row, edge])
            pair = ids[row, [a[edge], b[edge]]]
    if pair is None or best >= 1. - 8 * np.finfo(float).eps:
        raise ValueError("No resolved direction change on the selected part")
    endpoints = np.asarray(nodes[pair], dtype=np.float64)
    length = float(np.linalg.norm(endpoints[0] - endpoints[1]))
    angle = math.acos(max(-1., best))
    rule = dict(
        id=id, name=f"Magnetization · {math.degrees(angle):.2f}°",
        target=dict(kind="point", center=endpoints.mean(axis=0).tolist(), radius=length),
        enabled=True, frame="world", transition=length, hmax=length / 2,
        field_origin=dict(metric="max_neighbor_angle", generation_id=generation_id,
                          part_id=part_id, field_revision=field_revision,
                          angle_rad=angle, edge_length_m=length),
    )
    validate_rule(rule)
    return rule


def suggest_quality(mesh: Any, *, id: str, generation_id: str) -> dict | None:
    """Return local_rule arguments for a quality breach, or None if both checks pass."""
    _identity(id, generation_id)
    if np.any(np.asarray(mesh.cell_types) != "tet4"):
        raise ValueError("Quality refinement requires a Tet4 mesh")
    report = mesh.statistics_ir(generation_id) or {}
    scope = report.get("global") or {}
    missing = False
    for metric, stat, threshold in (("gamma", "min", .08), ("sicn", "p05", .1)):
        value = (scope.get(metric) or {}).get(stat)
        if value is None or not math.isfinite(value):
            missing = True
        elif value < threshold:
            break
    else:
        if missing:
            raise ValueError("Incomplete quality statistics")
        return None
    ranked = (report.get("worst_elements_by_metric") or {}).get(metric)
    if not ranked and metric == "gamma":
        ranked = report.get("worst_elements")
    mean = (scope.get("edge_length") or {}).get("mean")
    if not ranked or mean is None or not math.isfinite(mean) or mean <= 0:
        raise ValueError("Require per-element statistics and a positive mean edge length")
    index = ranked[0].get("element_index")
    if type(index) is not int or not 0 <= index < len(mesh.cell_types):
        raise ValueError("Stale quality element")
    centroid = np.asarray(ranked[0].get("centroid"), dtype=float)
    expected = mesh.nodes[mesh.elements[index]].mean(axis=0)
    if centroid.shape != (3,) or not np.allclose(centroid, expected, rtol=32*np.finfo(float).eps,
                                                 atol=mean * 5e-6):
        raise ValueError("Quality centroid does not match the mesh")
    rule = dict(
        id=id, name=f"Quality · element {index}", enabled=True, frame="world",
        target=dict(kind="box", center=centroid.tolist(), size=[4 * float(mean)] * 3),
        hmax=float(mean) / 2, transition=0.,
        origin=dict(metric=metric, generation_id=generation_id, element_index=index),
    )
    validate_rule(rule)
    return rule
