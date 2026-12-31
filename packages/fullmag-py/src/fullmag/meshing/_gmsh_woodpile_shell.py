"""Generate one conforming curved Tet4/P2 mesh from two authored woodpile stacks."""
from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass
import math
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray

from fullmag._progress import emit_progress
from fullmag.model.geometry import (
    MAX_ARRAY_INSTANCES_FEM_OCC, Difference, Geometry, Transform, Translate, Union, Woodpile,
)

from ._curved_operations import _length, normalize_operation
from ._gmsh_extraction import recertify_tet4_quality_reports
from ._gmsh_infra import _GmshProgressLogger, _import_gmsh
from ._gmsh_quadratic import _NodeRows, _quadratic_block, _tetrahedron_edges
from ._gmsh_types import MeshData, _tri_face_keys
from ._quadratic_mesh import QuadraticGeometry, _TET, _TRI, _decode, _local_keys, _lookup
from ._shell_correction import correct_edges_nm
from ._shell_topology import ShellGeometry, shell_facets
from ._woodpile import DimTag, WoodpileSpec, _capsule_occ

_NM = 1.e-9
_SEED = 42


@dataclass(frozen=True, slots=True)
class _Rod:
    axis: Literal["x", "y"]
    center_nm: tuple[float, float, float]


def _nm(metres: float) -> float:
    """Remove only roundoff at integral nm when reversing the script's SI scaling."""
    value = metres / _NM
    nearest = round(value)
    return float(nearest) if abs(value - nearest) <= 2 * math.ulp(value) else value


def _stack_rods(shape: Geometry) -> tuple[WoodpileSpec, tuple[_Rod, ...]]:
    """Flatten the Union in authoring order, including each layer's rigid placement."""
    prototype = None
    rods = []

    def visit(node: Geometry, offset: NDArray, rotation: NDArray) -> None:
        nonlocal prototype
        if isinstance(node, Union):
            visit(node.a, offset, rotation)
            visit(node.b, offset, rotation)
            return
        if isinstance(node, Translate):
            visit(node.geometry, offset + rotation @ node.offset, rotation)
            return
        if isinstance(node, Transform):
            if node.scale != (1., 1., 1.):
                raise ValueError("woodpile_shell does not support a layer scale")
            x, y, z, w = node.rotation_quat
            angle = 2 * math.atan2(z, w)
            quarter = round(angle / (math.pi / 2))
            if x or y or abs(angle - quarter * (math.pi / 2)) > 1e-14:
                raise ValueError("woodpile_shell requires quarter turns about the Z axis")
            # Exact signed permutations keep the nominally parallel axes parallel.
            turn = np.linalg.matrix_power(np.array([[0, -1, 0], [1, 0, 0], [0, 0, 1]]), quarter % 4)
            translation = np.asarray(node.translation) + (np.eye(3) - turn) @ node.pivot
            visit(node.child, offset + rotation @ translation, rotation @ turn)
            return
        if (not isinstance(node, Woodpile) or node.layers != 1
                or node.mode != "union" or node.shell_thickness != 0.):
            raise ValueError("woodpile_shell expects a union of solid single-layer Woodpile shapes")
        spec = node.spec
        if prototype is None:
            prototype = spec
        elif (spec.length, spec.radius, spec.half_height) != (
            prototype.length, prototype.radius, prototype.half_height
        ):
            raise ValueError("woodpile_shell requires identical rod dimensions within each stack")
        if len(rods) + spec.rods_per_layer > MAX_ARRAY_INSTANCES_FEM_OCC:
            raise ValueError("woodpile_shell exceeds the FEM OCC rod limit")
        axis = "x" if rotation[0, 0] else "y"
        centers = [tuple(map(_nm, offset + rotation @ rod.center)) for rod in spec.rods()]
        # A quarter turn reverses the order of parallel rods. Traverse the world
        # transverse coordinate in ascending order for both orientations.
        rods.extend(_Rod(axis, center) for center in sorted(centers))

    visit(shape, np.zeros(3), np.eye(3))
    if prototype is None or len(set(rods)) != len(rods):
        raise ValueError("woodpile_shell requires distinct rods in each stack")
    return prototype, tuple(rods)


def _fuse_stack(occ: Any, spec: WoodpileSpec, rods: tuple[_Rod, ...]) -> DimTag:
    # Each stack is solid. The inner profile is its own ellipse, not the
    # normal-offset surface of Woodpile.shell_thickness.
    template = _capsule_occ(occ, spec, 1.e9, inner=False)
    parts = []
    for rod in rods:
        copy = occ.copy([template])
        if rod.axis == "y":
            occ.rotate(copy, 0., 0., 0., 0., 0., 1., math.pi / 2)
        occ.translate(copy, *rod.center_nm)
        parts.extend(copy)
    occ.remove([template], recursive=True)
    if len(parts) > 1:
        parts, _ = occ.fuse(parts[:1], parts[1:])
    if len(parts) != 1 or parts[0][0] != 3:
        raise ValueError("woodpile_shell requires a connected union of rods in each stack")
    return parts[0]


def _volumes(
    model: Any, outer: WoodpileSpec, inner: WoodpileSpec, rods: tuple[_Rod, ...],
    box_low: NDArray, box_size: NDArray,
) -> tuple[list[DimTag], float]:
    occ = model.occ
    coating = _fuse_stack(occ, outer, rods)
    core = _fuse_stack(occ, inner, rods)
    shell, _ = occ.cut([coating], [core])
    if len(shell) != 1 or shell[0][0] != 3:
        raise ValueError("woodpile_shell requires one material volume after Difference")
    box = occ.addBox(*box_low, *box_size)
    # The cavity and the surrounding air must both share the material's CAD
    # surfaces. Keep the fragment order within the two air volumes.
    entities, owners = occ.fragment(shell, [(3, box)])
    occ.synchronize()
    if (len(entities) != 3 or len(owners) != 2 or len(owners[0]) != 1
            or owners[0][0] not in entities or set(model.getEntities(3)) != set(entities)):
        raise ValueError("Expected one shell and two air volumes after OCC fragmentation")
    material = owners[0][0]
    air = [v for v in entities if v != material]
    volume_m3 = float(occ.getMass(*material)) * 1.e-27
    if not math.isfinite(volume_m3) or volume_m3 <= 0.:
        raise ValueError("The OCC material volume must be positive and finite")
    return [material, *air], volume_m3


def _size_expression(rule: dict, hmax: float, growth: float) -> str:
    """The cap transition and the air grading box are in world coordinates."""
    start, distance = _nm(rule["cap_start"]), _nm(rule["transition_distance"])
    cap, bulk = _nm(rule["cap_maximum_element_size"]), _nm(hmax)
    x, y, z = map(_nm, rule["grading_half_size"])
    r = "Max(Fabs(x),Fabs(y))"
    horizontal = f"{r}-{x}" if x == y else f"Max(Fabs(x)-{x},Fabs(y)-{y})"
    return (
        f"{cap}+({bulk}-{cap})*Min(1,Max(0,({start}-{r})/{distance}))"
        f"+{growth - 1.}*Max(0,Max({horizontal},Fabs(z)-{z}))"
    )


@dataclass(slots=True)
class _Candidate:
    vertices_nm: NDArray
    cells: NDArray
    markers: NDArray
    interface: NDArray
    exterior: NDArray
    edges: NDArray
    edge_ids: NDArray
    points_nm: NDArray
    skin: NDArray
    fixed: NDArray


def _extract(api: Any, volumes: list[DimTag], vertex_count: int) -> _Candidate:
    """Resolve sparse Gmsh tags after elevation, preserving the OCC volume order."""
    tags, xyz, _ = api.getNodes()
    rows = _NodeRows(np.asarray(tags))
    positions = np.asarray(xyz, dtype=np.float64).reshape(-1, 3)
    blocks = []
    for _, tag in volumes:
        _, connectivity = api.getElementsByType(11, tag)
        if not len(connectivity):
            raise ValueError(f"No Tet10 cells for OCC volume {tag}")
        blocks.append(np.asarray(connectivity).reshape(-1, 10)[:, :4])
    vertex_tags, inverse = np.unique(np.vstack(blocks), return_inverse=True)
    if len(vertex_tags) != vertex_count:
        raise ValueError("Shell P2 elevation changed the number of Tet4 vertices")
    corners = _NodeRows(vertex_tags)
    cells = inverse.reshape(-1, 4).astype(np.int32)
    markers = (np.arange(len(cells)) < len(blocks[0])).astype(np.uint32)
    interface, exterior = shell_facets(cells, markers, require_closed_shell=True)

    # Reuse the reference-element edge permutation and verify both CAD traces.
    tet, edge_tags = _quadratic_block(api, 3, corners)
    if not np.array_equal(tet, cells):
        edge_tags = _tetrahedron_edges(tet, edge_tags, cells)
    tri, face_tags = _quadratic_block(api, 2, corners)
    expected, actual = _tri_face_keys(np.vstack((interface, exterior)), tri)
    if not np.array_equal(np.sort(expected), np.sort(actual)):
        raise ValueError("Shell CAD triangles differ from the shared-domain traces")

    # Retain OCC coordinates in nm until correction. The edge keys are the
    # canonical Fullmag global keys, independent of the Gmsh node numbering.
    local = _local_keys(cells.astype(np.uint32), _TET)
    keys, first, ids = np.unique(local.ravel(), return_index=True, return_inverse=True)
    point_tags = edge_tags.ravel()[first]
    if (not np.array_equal(point_tags[ids], edge_tags.ravel())
            or len(np.unique(point_tags)) != len(keys)
            or len(keys) + vertex_count != len(tags)
            or np.intersect1d(point_tags, vertex_tags).size):
        raise ValueError("Expected one unique Gmsh node per shell edge")

    def edge_indices(faces: NDArray) -> NDArray:
        return _lookup(keys, _local_keys(faces.astype(np.uint32), _TRI), "Shell Tri6")

    if not np.array_equal(point_tags[edge_indices(tri)], face_tags):
        raise ValueError("Shell Tri6 and Tet10 nodes disagree on a shared edge")
    skin = np.zeros(len(keys), dtype=bool)
    fixed = np.zeros(len(keys), dtype=bool)
    skin[edge_indices(interface)] = True
    fixed[edge_indices(exterior)] = True
    return _Candidate(
        positions[rows.get(vertex_tags)], cells, markers, interface, exterior,
        _decode(keys), ids.reshape(-1, 6), positions[rows.get(point_tags)], skin, fixed,
    )


def _certify(mesh: _Candidate, tolerance_m: float) -> tuple[MeshData, dict, NDArray]:
    midpoint = mesh.vertices_nm[mesh.edges].mean(axis=1)
    points, report = correct_edges_nm(
        mesh.vertices_nm, mesh.cells, mesh.edge_ids, midpoint, mesh.points_nm,
        mesh.skin, mesh.fixed, tolerance_nm=tolerance_m / _NM,
    )
    nodes = mesh.vertices_nm * _NM
    quality, per_domain = recertify_tet4_quality_reports(nodes, mesh.cells, mesh.markers)
    boundary = np.vstack((mesh.interface, mesh.exterior))
    is_interface = np.arange(len(boundary)) < len(mesh.interface)
    result = MeshData.from_legacy_tet4(
        nodes=nodes, elements=mesh.cells, element_markers=mesh.markers,
        boundary_faces=boundary,
        boundary_markers=np.where(is_interface, 200, 100),
        facet_roles=np.where(is_interface, "material_interface", "exterior"),
        quadratic_geometry=QuadraticGeometry(mesh.edges, points * _NM),
        quality=quality, per_domain_quality=per_domain,
    )
    # MeshData has checked all twenty Bernstein coefficients in every cell.
    measures = result._det_bounds
    if measures is None or measures[2] <= .1:
        raise ValueError("woodpile_shell requires relative Jacobian bounds above 0.10")
    _, _, lower_bound, volumes = measures
    report.update(
        min_relative_det_j=lower_bound, magnetic_volume_m3=float(volumes[mesh.markers == 1].sum()),
        total_volume_m3=float(volumes.sum()), cells_after=len(mesh.cells),
        magnetic_cells=int(mesh.markers.sum()), vertices=len(nodes), edge_nodes=len(points),
        interface_faces=len(mesh.interface), exterior_faces=len(mesh.exterior),
    )
    return result, report, points


def generate_woodpile_shell(
    geometry: Geometry, *, universe_size: Sequence[float], universe_center: Sequence[float],
    air_hmax: float, growth_rate: float, hmax: float, hmin: float, params: Mapping[str, object],
    work_geometry: ShellGeometry | None = None,
) -> tuple[MeshData, dict]:
    """Build the opt-in quadratic profile, with all authored lengths in metres."""
    rule = normalize_operation("woodpile_shell", params)
    hmin = _length(hmin, "minimum_element_size")
    hmax = _length(hmax, "maximum_element_size")
    air_hmax = _length(air_hmax, "air_hmax")
    if not hmin <= rule["cap_maximum_element_size"] <= hmax <= air_hmax:
        raise ValueError("Expected minimum <= cap_maximum_element_size <= maximum <= air_hmax")
    if (not isinstance(growth_rate, (int, float)) or not math.isfinite(growth_rate)
            or growth_rate <= 1.):
        raise ValueError("Air growth_rate must be finite and greater than 1")
    if not isinstance(geometry, Difference):
        raise ValueError("woodpile_shell requires a Difference of two Woodpile stacks")
    outer, rods = _stack_rods(geometry.base)
    inner, cores = _stack_rods(geometry.tool)
    if (rods != cores or outer.radius <= inner.radius or outer.half_height <= inner.half_height
            or not math.isclose(outer.straight_half_length, inner.straight_half_length, rel_tol=1.e-14)):
        raise ValueError("woodpile_shell requires aligned coated rods and smaller aligned cores")
    size, center = np.asarray(universe_size), np.asarray(universe_center)
    if (any(v.shape != (3,) or v.dtype.kind not in "iuf" or not np.isfinite(v).all()
            for v in (size, center)) or np.any(size <= 0.)):
        raise ValueError("Expected finite universe center and positive universe size")
    box_size, box_center = np.array(list(map(_nm, size))), np.array(list(map(_nm, center)))
    half = np.array(list(map(_nm, (outer.length / 2, outer.radius, outer.half_height))))
    for rod in rods:
        extent = half if rod.axis == "x" else half[[1, 0, 2]]
        if np.any(np.abs(rod.center_nm - box_center) + extent >= box_size / 2):
            raise ValueError("The universe must strictly enclose the entire shell")

    emit_progress("Gmsh: building the woodpile shell and both air volumes")
    gmsh = _import_gmsh()
    gmsh.initialize(readConfigFiles=False)
    try:
        # This profile fixes the serial OCC and mesh algorithms independently
        # of host thread preferences and of options in user configuration files.
        for key, value in {
            "General.Terminal": 0, "General.NumThreads": 1, "Geometry.OCCParallel": 0,
            "Mesh.MaxNumThreads1D": 1, "Mesh.MaxNumThreads2D": 1, "Mesh.MaxNumThreads3D": 1,
            "Mesh.RandomSeed": _SEED,
        }.items():
            gmsh.option.setNumber(key, value)
        gmsh.model.add("woodpile_shell")
        api = gmsh.model.mesh
        with _GmshProgressLogger(gmsh):
            volumes, cad_volume = _volumes(
                gmsh.model, outer, inner, rods, box_center - box_size / 2, box_size,
            )
            for key, value in {
                "MeshSizeFromPoints": 0, "MeshSizeExtendFromBoundary": 0,
                "MeshSizeFromCurvature": 0, "MeshSizeMax": _nm(air_hmax), "MeshSizeMin": _nm(hmin),
                "Algorithm": 6, "Algorithm3D": 1, "Optimize": 1, "OptimizeThreshold": .3,
                "MinimumCirclePoints": 9, "MinimumCurvePoints": 3,
            }.items():
                gmsh.option.setNumber("Mesh." + key, value)
            field = api.field.add("MathEval")
            api.field.setString(field, "F", _size_expression(rule, hmax, growth_rate))
            api.field.setAsBackgroundMesh(field)
            api.generate(2)
            api.generate(3)
            vertex_count = len(api.getNodes()[0])
            api.setOrder(2)
        candidate = _extract(api, volumes, vertex_count)
    finally:
        gmsh.finalize()

    emit_progress("Gmsh: checking the curved shell and correcting shared P2 nodes")
    mesh, report, points_nm = _certify(candidate, rule["interface_tolerance"])
    if not math.isclose(report["total_volume_m3"], float(np.prod(size)), rel_tol=1.e-10):
        raise ValueError("Shell and air cell volumes do not sum to the universe volume")
    report.update(
        gmsh_version=str(gmsh.__version__), gmsh_threads=1, random_seed=_SEED,
        rod_count=len(rods), cad_volume_m3=cad_volume, air_components=2, material_components=1,
    )
    if work_geometry is not None:
        work_geometry.positions_nm = np.vstack((candidate.vertices_nm, points_nm))
    return mesh, report
