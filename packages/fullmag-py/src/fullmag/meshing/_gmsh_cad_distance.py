"""One-sided, sampled Line3/Tri6 deviations from the owning OCC entity."""

from __future__ import annotations

from dataclasses import dataclass
from numbers import Real
from typing import Any

import numpy as np
from numpy.typing import NDArray

from ._gmsh_quadratic import _NodeRows, is_collapsed_occ_curve
from ._gmsh_types import MeshData
from ._quadratic_mesh import _keys, _local_keys, _lookup

_CHUNK = 4096


@dataclass(frozen=True, slots=True)
class CadDeviation:
    dimension: int
    entity: int
    element: int
    maximum_m: float
    samples: int

    def __str__(self) -> str:
        kind = "curve" if self.dimension == 1 else "surface"
        return (f"sampled maximum CAD {kind} deviation {self.maximum_m:.6g} m "
                f"over {self.samples} samples, maximum at {kind} {self.entity}, "
                f"element {self.element}")


def _weights(dim: int) -> NDArray:
    coords = np.array([[0.75, 0.25], [0.5, 0.5], [0.25, 0.75]]) if dim == 1 else np.array([
        [1/3, 1/3, 1/3], [0.5, 0.25, 0.25], [0.25, 0.5, 0.25], [0.25, 0.25, 0.5],
    ])
    i, j = np.triu_indices(dim+1, k=1)
    return np.column_stack((coords * (2 * coords - 1), 4 * coords[:, i] * coords[:, j]))


def _distance(
    model: Any, dim: int, tag: int, samples: NDArray, scale: NDArray,
) -> NDArray:
    # getClosestPoint can project onto the extension of a trimmed surface.
    # An unverified point must not masquerade as a zero deviation.
    points = samples.reshape(-1, 3)
    try:
        xyz, params = model.getClosestPoint(dim, tag, (points / scale).ravel())
        xyz = np.asarray(xyz, dtype=float)
        params = np.asarray(params, dtype=float)
        if (xyz.size != points.size or params.size != len(points) * dim
                or not np.isfinite(xyz).all() or not np.isfinite(params).all()):
            raise ValueError("incomplete or nonfinite projection")
        if model.isInside(dim, tag, params.ravel(), parametric=True) != len(points):
            raise ValueError("projection outside the trimmed entity or trim unresolved")
        gap = np.linalg.norm(points - xyz.reshape(-1, 3) * scale, axis=1)
        if not np.isfinite(gap).all():
            raise ValueError("distance exceeds finite SI range")
    except Exception as exc:
        raise ValueError(f"OCC projection failed on entity ({dim}, {tag}): {exc}") from exc
    return gap.reshape(samples.shape[:2])


def measure_cad_deviation(
    gmsh: Any, mesh: MeshData, *, scale_to_m: float | NDArray,
    tolerance_m: float | None = None,
) -> tuple[CadDeviation, ...]:
    """Measure the accepted trace before finalization. This is not a Hausdorff bound."""
    if tolerance_m is not None and (
        isinstance(tolerance_m, bool) or not isinstance(tolerance_m, Real)
        or not np.isfinite(tolerance_m) or tolerance_m <= 0
    ):
        raise ValueError("CAD sample tolerance must be a positive finite distance in metres")
    scale = np.asarray(scale_to_m, dtype=float)
    if (scale.shape not in ((), (3,)) or not np.isfinite(scale).all() or np.any(scale <= 0)):
        raise ValueError("invalid OCC scale for CAD projection")
    geometry, identity = mesh.quadratic_geometry, mesh.vertex_identity
    if geometry is None or identity is None or identity["issuer"] != "gmsh_node_tags.v1":
        raise ValueError("CAD samples require quadratic geometry and live Gmsh vertex identities")
    tolerance = float(gmsh.option.getNumber("Geometry.Tolerance"))
    if not np.isfinite(tolerance) or tolerance < 0:
        raise ValueError("invalid OCC geometry tolerance")
    uncertainty = max(tolerance * float(scale.max()),
                      64 * np.finfo(float).eps * float(np.abs(mesh.nodes).max()))
    if not np.isfinite(uncertainty):
        raise ValueError("OCC geometry resolution outside finite SI range")
    if tolerance_m is not None and uncertainty >= tolerance_m:
        raise ValueError(
            f"CAD sample limit {tolerance_m:.6g} m unresolved at {uncertainty:.6g} m resolution"
        )
    rows = _NodeRows(np.asarray(identity["vertex_ids"], dtype=np.uint64))
    keys = _keys(*geometry.edges.T)
    model = gmsh.model
    entities = model.getEntities(3)
    reports = []
    for dim, kind, width in ((2, 9, 6), (1, 8, 3)):
        boundary = model.getBoundary(entities, combined=False, oriented=False)
        entities = sorted({(int(d), abs(int(t))) for d, t in boundary if d == dim})
        weights = _weights(dim)
        pairs = np.triu_indices(dim+1, k=1)
        maximum = -1.0
        count = 0
        for _, tag in entities:
            ids, node_tags = model.mesh.getElementsByType(kind, tag)
            nodes = np.asarray(node_tags)
            if not len(ids):
                # The poles of a sphere can be degenerate CAD curves.
                if dim == 1 and is_collapsed_occ_curve(gmsh, tag):
                    continue
                raise ValueError(f"missing order-two trace on CAD entity ({dim}, {tag})")
            if nodes.size != len(ids) * width or nodes.dtype.kind not in "iu" or nodes.min() <= 0:
                raise ValueError(f"invalid order-two trace on CAD entity ({dim}, {tag})")
            primary = nodes.reshape(-1, width)[:, :dim+1]
            for start in range(0, len(ids), _CHUNK):
                corners = rows.get(primary[start:start+_CHUNK].astype(np.uint64))
                local = _local_keys(corners.astype(np.uint32), pairs)
                edge = _lookup(keys, local, "CAD trace")
                coords = np.concatenate((mesh.nodes[corners], geometry.points_m[edge]), axis=1)
                samples = weights @ coords
                gaps = _distance(model, dim, tag, samples, scale)
                count += gaps.size
                peak = float(gaps.max())
                if peak > maximum:
                    maximum = peak
                    owner = tag
                    element = int(ids[start + int(gaps.argmax()) // gaps.shape[1]])
        if count:
            report = CadDeviation(dim, owner, element, maximum, count)
            if tolerance_m is not None and maximum + uncertainty > tolerance_m:
                raise ValueError(
                    f"{report}, deviation plus resolution {uncertainty:.6g} m "
                    f"exceeds limit {tolerance_m:.6g} m"
                )
            reports.append(report)
        elif dim == 2:
            raise ValueError("missing CAD surface trace for sampled deviation")
    return tuple(reports)
