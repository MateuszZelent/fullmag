"""Local size refinement on the same disposable, fragmented OCC model."""

from __future__ import annotations

from collections.abc import Callable
from hashlib import sha256
from typing import TYPE_CHECKING, Any

import numpy as np
from numpy.typing import NDArray

from fullmag._progress import emit_progress

from ._gmsh_cad_distance import measure_cad_deviation
from ._gmsh_quadratic import GeometryOrder, apply_occ_geometry
from ._gmsh_types import ALGO_3D_MMG3D, MeshData
from ._quadratic_mesh import QuadraticJacobianError

if TYPE_CHECKING:
    from ._gmsh_fields import MeshOptionsApplicationReport

_MAX_RETRIES = 2
_MAX_PATCHES = 512


def _cell_cap(initial: int) -> int:
    return initial + max(initial, 4096)


def _ownership(model: Any, mesh: MeshData) -> tuple:
    """Compare CAD identities, populated entities and groups, never mesh IDs."""
    entities = tuple(sorted(
        (int(d), int(t), bool(len(model.mesh.getElementTypes(d, t))))
        for d, t in model.getEntities()
    ))
    groups = tuple(sorted(
        (int(d), int(t), model.getPhysicalName(d, t),
         tuple(sorted(map(int, model.getEntitiesForPhysicalGroup(d, t)))))
        for d, t in model.getPhysicalGroups()
    ))
    return (entities, groups, tuple(np.unique(mesh.element_markers)),
            tuple(np.unique(mesh.boundary_markers)))


def _patches(
    gmsh: Any, mesh: MeshData, failed: NDArray, scale: NDArray,
) -> tuple[bytes, list[tuple[NDArray, float, float]], float]:
    """Group nearby failed cells by diameter octave in native OCC coordinates."""
    get = gmsh.option.getNumber
    low, high, factor = map(float, (
        get("Mesh.MeshSizeMin"), get("Mesh.MeshSizeMax"), get("Mesh.MeshSizeFactor"),
    ))
    if (not np.isfinite([low, high, factor]).all() or low < 0 or high <= 0
            or low > high or factor <= 0):
        raise ValueError(f"invalid OCC size limits min={low}, max={high}, factor={factor}")
    cells = mesh.nodes[mesh.elements[failed]] / scale
    # Compare exact failed cells independently of Gmsh renumbering and orientation.
    point_bytes = cells.dtype.itemsize * 3
    points = np.ascontiguousarray(cells).view(f"V{point_bytes}").reshape(-1, 4)
    ordered = np.sort(points, axis=1).view(f"V{4 * point_bytes}").ravel()
    signature = sha256(np.sort(ordered)).digest()
    a, b = np.triu_indices(4, 1)
    lengths = np.linalg.norm(cells[:, a] - cells[:, b], axis=2)
    diameter = lengths.max(axis=1)
    centers = cells.mean(axis=1)
    upper = np.minimum(high, diameter / factor)
    if not np.isfinite(upper).all() or np.any(upper <= 0):
        raise ValueError("nonfinite or zero failed-cell diameter in OCC coordinates")
    if np.any(upper <= low):
        blocked = int(failed[np.argmin(upper)])
        raise ValueError(
            f"MeshSizeMin={low:.6g} in model units prevents refinement of cell {blocked} "
            f"(minimum spacing per axis {(low * factor * scale).tolist()} m)"
        )
    target = np.maximum(low, upper * 0.5)
    _, octave = np.frexp(diameter)
    step = np.ldexp(np.ones_like(diameter), octave)
    bins = np.floor((centers - centers.min(axis=0)) / step[:, None])
    if not np.isfinite(bins).all() or np.any(bins >= 2**52):
        raise ValueError("OCC scale or coordinate separation prevents local refinement in FP64")
    _, labels = np.unique(np.column_stack((octave, bins)), axis=0, return_inverse=True)
    labels = labels.ravel()
    order = np.argsort(labels)
    count = int(labels.max()) + 1
    if count > _MAX_PATCHES:
        raise ValueError(
            f"{count} local fields exceed the per-attempt limit {_MAX_PATCHES}. "
            "Reduce the initial CAD mesh size in the affected regions."
        )
    patches = []
    for group in np.split(order, np.flatnonzero(np.diff(labels[order])) + 1):
        center = centers[group].mean(axis=0)
        radius = np.max(diameter[group] + np.linalg.norm(centers[group] - center, axis=1))
        patches.append((center, float(radius), float(target[group].min())))
    return signature, patches, high


def _install(
    gmsh: Any, patches: list[tuple[NDArray, float, float]], outside: float,
    previous: int | None, minimum: int | None,
) -> int:
    """Keep earlier upper targets, then reapply all scoped lower bounds."""
    field = gmsh.model.mesh.field
    upper = [] if previous is None else [previous]
    for center, radius, size in patches:
        tag = field.add("Ball")
        for axis, value in zip("XYZ", center):
            field.setNumber(tag, axis + "Center", float(value))
        field.setNumber(tag, "Radius", radius)
        field.setNumber(tag, "VIn", size)
        field.setNumber(tag, "VOut", outside)
        upper.append(tag)
    background = field.add("Min")
    field.setNumbers(background, "FieldsList", upper)
    if minimum is not None:
        lower = field.add("Max")
        field.setNumbers(lower, "FieldsList", [background, minimum])
        background = lower
    field.setAsBackgroundMesh(background)
    return int(background)


def generate_certified_occ_mesh(
    gmsh: Any, generate_linear: Callable[[], MeshData], *,
    geometry_order: GeometryOrder, scale_to_m: float | NDArray,
    sizing: MeshOptionsApplicationReport, cad_tolerance_m: float | None = None,
) -> MeshData:
    """Regenerate only failed candidates. The caller owns Gmsh finalization."""
    mesh = generate_linear()
    if geometry_order == "linear":
        return mesh.with_occ_build(1)
    cap = _cell_cap(mesh.n_elements)
    seen: set[bytes] = set()
    background = None
    scale = np.broadcast_to(np.asarray(scale_to_m, dtype=float), (3,))
    for attempt in range(_MAX_RETRIES + 1):
        try:
            accepted = apply_occ_geometry(
                gmsh, mesh, geometry_order=geometry_order, scale_to_m=scale_to_m,
            )
        except QuadraticJacobianError as exc:
            # Drop the exception (and the rejected Tet10 arrays reachable
            # through its traceback) before asking Gmsh to remesh.
            failed = exc.failed_cells
            reason = str(exc)
        else:
            if accepted.quadratic_geometry is None:
                return accepted.with_occ_build(attempt + 1)
            samples = measure_cad_deviation(
                gmsh, accepted, scale_to_m=scale_to_m, tolerance_m=cad_tolerance_m,
            )
            # Same resolution as the sampling gate. The estimate applies only
            # to the measured points, never to the complete CAD boundary.
            resolution_m = None
            if samples:
                coordinate = max(abs(float(accepted.nodes.min())), abs(float(accepted.nodes.max())))
                resolution_m = max(
                    float(gmsh.option.getNumber("Geometry.Tolerance")) * float(scale.max()),
                    64 * float(np.finfo(float).eps) * coordinate,
                )
            distances = {}
            for sample in samples:
                distances[sample.dimension] = (int(sample.samples), float(sample.maximum_m))
                emit_progress(f"Gmsh: {sample}")
            return accepted.with_occ_build(
                attempt + 1, resolution_m=resolution_m,
                curve=distances.get(1), surface=distances.get(2),
            )

        if attempt == _MAX_RETRIES:
            raise ValueError(f"Tet10 retry limit {_MAX_RETRIES} reached. {reason}")
        try:
            if sizing.algorithm_3d_effective == ALGO_3D_MMG3D:
                raise ValueError("MMG3D cannot consume background fields. Choose HXT for OCC.")
            signature, patches, high = _patches(gmsh, mesh, failed, scale)
            if signature in seen:
                raise ValueError("no progress at failed cells. Check local size floors and CAD.")
            seen.add(signature)
            if attempt == 0:
                ownership = _ownership(gmsh.model, mesh)
                background = sizing.background_field
            emit_progress(
                f"Gmsh: Tet10 retry {attempt+1}/{_MAX_RETRIES}, "
                f"{len(patches)} local size fields. {reason}"
            )
            del mesh
            gmsh.model.mesh.clear()
            gmsh.option.setNumber("Mesh.ElementOrder", 1)
            background = _install(gmsh, patches, high, background, sizing.minimum_field)
            mesh = generate_linear()
            if mesh.n_elements > cap:
                raise ValueError(f"cell budget {cap} exceeded after remeshing ({mesh.n_elements})")
            if _ownership(gmsh.model, mesh) != ownership:
                raise ValueError("CAD ownership, physical groups or mesh markers changed")
        except Exception as exc:
            detail = str(exc) or type(exc).__name__
            raise ValueError(f"Tet10 retry {attempt+1} failed: {detail}. {reason}") from exc
    raise AssertionError("unreachable Tet10 retry state")
