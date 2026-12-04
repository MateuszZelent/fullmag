from __future__ import annotations

from ._stl_shells import ShellTopology
from ._gmsh_stl_shells import shell_surface_loops, StlTopologyError

from collections.abc import Sequence
import itertools
import math
import warnings
from pathlib import Path
from typing import Any

import numpy as np

from fullmag._progress import emit_progress
from ._airbox_feature_fields import (
    add_airbox_feature_fields,
    require_no_airbox_feature_refinement,
)
from ._airbox_grading import (
    _add_airbox_grading_field,
    _airbox_boundary_distance_from_bbox,
)
from fullmag.model.geometry import (
    ArchWaveguide,
    Box,
    Cone,
    Cylinder,
    Difference,
    Ellipse,
    Ellipsoid,
    Geometry,
    ImportedGeometry,
    Intersection,
    Translate,
    Union,
)
from ._gmsh_waveguides import add_arch_waveguide_to_occ

from ._gmsh_types import (
    AirboxOptions,
    MeshData,
    MeshOptions,
    MeshQualityReport,
    MeshValidationError,
    MixedLayerTopologyCertificate,
    _PREVALIDATED_MIXED_CERTIFICATE_TOKEN,
    MIXED_INTERFACE_MARKER,
    MIXED_QUALITY_METRIC,
    MIXED_SHARED_GEO_STRATEGY,
    MIXED_SHARED_GMSH_VERSION,
    SUPPORTED_VOLUME_ELEMENTS,
    _build_mixed_topology_workspace,
    _build_mixed_topology_workspace_from_native,
    _bind_mixed_certificate_evidence,
    _bounds_relative_error,
    _cluster_coordinate_planes,
    _mixed_mesh_conformity_diagnostics,
    _mixed_certificate_evidence_payload,
    _mixed_deterministic_inputs,
    _recompute_and_bind_mixed_certificate_evidence,
    _require_mixed_topology_workspace,
    _validate_and_create_prevalidated_mixed_certificate,
)
from ._gmsh_infra import _import_gmsh, _configure_gmsh_threads, _GmshProgressLogger
from ._gmsh_extraction import _extract_quality_metrics


_MIXED_SHARED_GEO_STRATEGY = MIXED_SHARED_GEO_STRATEGY
_MIXED_SHARED_GMSH_VERSION = MIXED_SHARED_GMSH_VERSION

# A thin transition shell at the film target can make a large airbox target
# pathological: the geometric field then keeps the fine target over most of
# the far-air volume before it is allowed to grow.  Only a genuinely large
# jump is eligible for the bounded shell expansion below.  Smaller jumps keep
# the historical shell dimensions and therefore retain their existing mesh
# contract.
_MIXED_TRANSITION_SHELL_EXPANSION_RATIO = 4.0


def _mixed_transition_shell_parameters(
    *,
    h_outer: float,
    h_inner: float,
    hmax: float,
    clearance_limit: float,
    grading_ratio: float,
) -> tuple[float, float]:
    """Resolve the mixed-domain shell thickness and outer target size.

    When the far-air target is at least four times the film/interface target,
    absorb that jump in the conforming shell and start the far-air field one
    requested grading step below ``h_outer``.  The expansion is disabled when
    the airbox cannot contain the shell; then the pre-existing thin-shell
    policy is preserved exactly.
    """
    base_target = max(float(h_inner), float(hmax))
    if (
        math.isfinite(float(h_outer))
        and math.isfinite(base_target)
        and math.isfinite(float(clearance_limit))
        and base_target > 0.0
        and float(h_outer) >= _MIXED_TRANSITION_SHELL_EXPANSION_RATIO * base_target
        and float(h_outer) <= float(clearance_limit)
    ):
        growth = float(grading_ratio)
        if not math.isfinite(growth) or growth <= 1.0:
            growth = 1.0
        return float(h_outer), max(base_target, float(h_outer) / growth)
    return min(base_target, float(clearance_limit)), base_target


def _add_geo_box_surface_loop(
    gmsh: Any,
    *,
    bounds_min: np.ndarray,
    bounds_max: np.ndarray,
    mesh_size: float,
) -> tuple[list[int], int]:
    points: dict[tuple[int, int, int], int] = {}
    for iz, z in enumerate((bounds_min[2], bounds_max[2])):
        for iy, y in enumerate((bounds_min[1], bounds_max[1])):
            for ix, x in enumerate((bounds_min[0], bounds_max[0])):
                points[(ix, iy, iz)] = gmsh.model.geo.addPoint(
                    float(x), float(y), float(z), float(mesh_size)
                )

    p000 = points[(0, 0, 0)]
    p100 = points[(1, 0, 0)]
    p110 = points[(1, 1, 0)]
    p010 = points[(0, 1, 0)]
    p001 = points[(0, 0, 1)]
    p101 = points[(1, 0, 1)]
    p111 = points[(1, 1, 1)]
    p011 = points[(0, 1, 1)]
    bottom = [
        gmsh.model.geo.addLine(p000, p100),
        gmsh.model.geo.addLine(p100, p110),
        gmsh.model.geo.addLine(p110, p010),
        gmsh.model.geo.addLine(p010, p000),
    ]
    top = [
        gmsh.model.geo.addLine(p001, p101),
        gmsh.model.geo.addLine(p101, p111),
        gmsh.model.geo.addLine(p111, p011),
        gmsh.model.geo.addLine(p011, p001),
    ]
    vertical = [
        gmsh.model.geo.addLine(p000, p001),
        gmsh.model.geo.addLine(p100, p101),
        gmsh.model.geo.addLine(p110, p111),
        gmsh.model.geo.addLine(p010, p011),
    ]
    loops = [
        gmsh.model.geo.addCurveLoop(bottom),
        gmsh.model.geo.addCurveLoop(top),
        gmsh.model.geo.addCurveLoop([bottom[0], vertical[1], -top[0], -vertical[0]]),
        gmsh.model.geo.addCurveLoop([bottom[1], vertical[2], -top[1], -vertical[1]]),
        gmsh.model.geo.addCurveLoop([bottom[2], vertical[3], -top[2], -vertical[2]]),
        gmsh.model.geo.addCurveLoop([bottom[3], vertical[0], -top[3], -vertical[3]]),
    ]
    surfaces = [gmsh.model.geo.addPlaneSurface([loop]) for loop in loops]
    return surfaces, int(gmsh.model.geo.addSurfaceLoop(surfaces))


def _add_partitioned_transition_shell_geo(
    gmsh: Any,
    *,
    magnetic_volume: int,
    shell_min: np.ndarray,
    body_min: np.ndarray,
    body_max: np.ndarray,
    shell_max: np.ndarray,
    mesh_size: float,
) -> tuple[list[int], list[int]]:
    """Build 26 convex GEO blocks around an existing magnetic Box volume."""
    axes = tuple(
        np.asarray(values, dtype=np.float64)
        for values in zip(shell_min, body_min, body_max, shell_max, strict=True)
    )
    tolerance = np.finfo(np.float64).eps * max(
        1.0, *(float(np.max(np.abs(values))) for values in axes)
    ) * 64.0

    def point_key(coordinates: object) -> tuple[int, int, int]:
        values = np.asarray(coordinates, dtype=np.float64).reshape(3)
        result = tuple(
            int(np.argmin(np.abs(axis_values - values[axis])))
            for axis, axis_values in enumerate(axes)
        )
        if any(
            abs(float(values[axis] - axes[axis][result[axis]])) > tolerance
            for axis in range(3)
        ):
            raise RuntimeError("magnetic GEO entity is not aligned to transition lattice")
        return result

    gmsh.model.geo.synchronize()
    signed_magnetic_boundary = gmsh.model.getBoundary(
        [(3, int(magnetic_volume))], combined=False, oriented=True
    )
    if len(signed_magnetic_boundary) != 6:
        raise RuntimeError("magnetic GEO Box must have exactly six boundary surfaces")

    points: dict[tuple[int, int, int], int] = {}
    edges: dict[
        frozenset[tuple[int, int, int]],
        tuple[int, tuple[int, int, int], tuple[int, int, int]],
    ] = {}
    faces: dict[tuple[int, int, int, int], int] = {}
    curve_tags: set[int] = set()
    for _dim, signed_surface in signed_magnetic_boundary:
        surface = abs(int(signed_surface))
        bounds = np.asarray(gmsh.model.getBoundingBox(2, surface), dtype=np.float64)
        extents = bounds[3:] - bounds[:3]
        normal_axis = int(np.argmin(np.abs(extents)))
        if abs(float(extents[normal_axis])) > tolerance:
            raise RuntimeError("magnetic GEO boundary is not an axis-aligned plane")
        coordinate = 0.5 * float(bounds[normal_axis] + bounds[normal_axis + 3])
        plane_index = int(np.argmin(np.abs(axes[normal_axis] - coordinate)))
        if plane_index not in (1, 2):
            raise RuntimeError("magnetic GEO boundary does not match body lattice planes")
        canonical_surface = int(signed_surface) * (-1 if plane_index == 1 else 1)
        faces[(normal_axis, plane_index, 1, 1)] = canonical_surface
        for curve_dim, curve_tag in gmsh.model.getBoundary(
            [(2, surface)], combined=False, oriented=False
        ):
            if curve_dim == 1:
                curve_tags.add(abs(int(curve_tag)))

    for curve in sorted(curve_tags):
        point_dimtags = gmsh.model.getBoundary(
            [(1, curve)], combined=False, oriented=False
        )
        for point_dim, point_tag in point_dimtags:
            if point_dim != 0:
                continue
            key = point_key(gmsh.model.getValue(0, abs(int(point_tag)), []))
            points[key] = abs(int(point_tag))
        lower, upper = gmsh.model.getParametrizationBounds(1, curve)
        start = point_key(gmsh.model.getValue(1, curve, [float(lower[0])]))
        end = point_key(gmsh.model.getValue(1, curve, [float(upper[0])]))
        edges[frozenset((start, end))] = (curve, start, end)

    if len(points) != 8 or len(edges) != 12 or len(faces) != 6:
        raise RuntimeError(
            "magnetic GEO Box entity recovery did not produce 8 points, 12 curves, and 6 surfaces"
        )

    for i, j, k in itertools.product(range(4), repeat=3):
        key = (i, j, k)
        if key not in points:
            points[key] = gmsh.model.geo.addPoint(
                float(axes[0][i]),
                float(axes[1][j]),
                float(axes[2][k]),
                float(mesh_size),
            )

    for axis in range(3):
        other_axes = [value for value in range(3) if value != axis]
        for interval in range(3):
            for first, second in itertools.product(range(4), repeat=2):
                start = [0, 0, 0]
                start[axis] = interval
                start[other_axes[0]] = first
                start[other_axes[1]] = second
                end = list(start)
                end[axis] += 1
                start_key = tuple(start)
                end_key = tuple(end)
                edge_key = frozenset((start_key, end_key))
                if edge_key not in edges:
                    tag = gmsh.model.geo.addLine(points[start_key], points[end_key])
                    edges[edge_key] = (int(tag), start_key, end_key)

    def signed_edge(
        start: tuple[int, int, int], end: tuple[int, int, int]
    ) -> int:
        tag, stored_start, stored_end = edges[frozenset((start, end))]
        if (stored_start, stored_end) == (start, end):
            return int(tag)
        if (stored_start, stored_end) == (end, start):
            return -int(tag)
        raise RuntimeError("transition lattice edge direction is inconsistent")

    def face_ring(
        axis: int, plane: int, first: int, second: int
    ) -> tuple[tuple[int, int, int], ...]:
        if axis == 0:
            return (
                (plane, first, second),
                (plane, first + 1, second),
                (plane, first + 1, second + 1),
                (plane, first, second + 1),
            )
        if axis == 1:
            return (
                (first, plane, second),
                (first, plane, second + 1),
                (first + 1, plane, second + 1),
                (first + 1, plane, second),
            )
        return (
            (first, second, plane),
            (first + 1, second, plane),
            (first + 1, second + 1, plane),
            (first, second + 1, plane),
        )

    for axis in range(3):
        for plane in range(4):
            for first, second in itertools.product(range(3), repeat=2):
                key = (axis, plane, first, second)
                if key in faces:
                    continue
                ring = face_ring(axis, plane, first, second)
                loop = [
                    signed_edge(ring[index], ring[(index + 1) % 4])
                    for index in range(4)
                ]
                curve_loop = gmsh.model.geo.addCurveLoop(loop)
                faces[key] = int(gmsh.model.geo.addPlaneSurface([curve_loop]))

    transition_volumes: list[int] = []
    for i, j, k in itertools.product(range(3), repeat=3):
        if (i, j, k) == (1, 1, 1):
            continue
        volume_faces = [
            -faces[(0, i, j, k)],
            faces[(0, i + 1, j, k)],
            -faces[(1, j, i, k)],
            faces[(1, j + 1, i, k)],
            -faces[(2, k, i, j)],
            faces[(2, k + 1, i, j)],
        ]
        transition_volumes.append(
            int(gmsh.model.geo.addVolume([gmsh.model.geo.addSurfaceLoop(volume_faces)]))
        )

    shell_outward: list[int] = []
    for axis in range(3):
        for first, second in itertools.product(range(3), repeat=2):
            shell_outward.extend(
                [
                    -faces[(axis, 0, first, second)],
                    faces[(axis, 3, first, second)],
                ]
            )
    return transition_volumes, shell_outward


def _add_conforming_swept_box_airbox_geo(
    gmsh: Any,
    *,
    body_size_scaled: tuple[float, float, float],
    source_surface: int,
    extrusion_entities: list[tuple[int, int]],
    airbox: AirboxOptions,
    hmax_scaled: float,
    scale: float,
) -> tuple[
    tuple[int, tuple[int, ...], int],
    list[int],
    tuple[float, float, float],
    float,
    list[int],
    int | None,
]:
    """Add dedicated transition-shell and far-air GEO volumes."""
    require_no_airbox_feature_refinement(airbox, route="conforming swept Box")
    if str(airbox.shape).strip().lower() != "bbox":
        raise ValueError("mixed shared-domain swept meshing supports only a bbox airbox")
    magnetic_volumes = [int(tag) for dim, tag in extrusion_entities if int(dim) == 3]
    extruded_surfaces = [int(tag) for dim, tag in extrusion_entities if int(dim) == 2]
    if len(magnetic_volumes) != 1 or len(extruded_surfaces) != 5:
        raise RuntimeError(
            "Gmsh GEO extrusion did not return one prism volume and five boundary surfaces"
        )
    interface_surfaces = [int(source_surface), *extruded_surfaces]

    body_size = np.asarray(body_size_scaled, dtype=np.float64)
    if airbox.size is None:
        if not math.isfinite(float(airbox.padding_factor)) or airbox.padding_factor <= 1.0:
            raise ValueError("mixed shared-domain airbox padding_factor must be greater than 1")
        outer_size = body_size * float(airbox.padding_factor)
    else:
        outer_size = np.asarray(airbox.size, dtype=np.float64) * float(scale)
    center = (
        np.zeros(3, dtype=np.float64)
        if airbox.center is None
        else np.asarray(airbox.center, dtype=np.float64) * float(scale)
    )
    if outer_size.shape != (3,) or center.shape != (3,) or not np.all(
        np.isfinite(outer_size)
    ) or not np.all(np.isfinite(center)) or np.any(outer_size <= 0.0):
        raise ValueError("mixed shared-domain airbox size/center must be finite 3-vectors")
    outer_min = center - 0.5 * outer_size
    outer_max = center + 0.5 * outer_size
    body_min = -0.5 * body_size
    body_max = 0.5 * body_size
    containment_tolerance = np.finfo(np.float64).eps * max(
        1.0, float(np.max(outer_size))
    )
    if np.any(body_min <= outer_min + containment_tolerance) or np.any(
        body_max >= outer_max - containment_tolerance
    ):
        raise ValueError(
            "mixed shared-domain airbox must strictly contain the magnetic Box"
        )

    h_outer = (
        float(airbox.maximum_element_size) * float(scale)
        if airbox.maximum_element_size is not None
        else hmax_scaled * max(float(airbox.grading_ratio) ** 4, 1.0)
    )
    if not math.isfinite(h_outer) or h_outer <= 0.0:
        raise ValueError("mixed shared-domain airbox maximum element size must be positive")
    h_inner = (
        float(airbox.minimum_element_size) * float(scale)
        if airbox.minimum_element_size is not None
        else hmax_scaled
    )
    if not math.isfinite(h_inner) or h_inner <= 0.0:
        raise ValueError("mixed shared-domain airbox minimum element size must be positive")
    clearance = 0.5 * (outer_size - body_size)
    shell_thickness, shell_outer_mesh_size = _mixed_transition_shell_parameters(
        h_outer=h_outer,
        h_inner=h_inner,
        hmax=hmax_scaled,
        clearance_limit=0.5 * float(np.min(clearance)),
        grading_ratio=float(airbox.grading_ratio),
    )
    if not math.isfinite(shell_thickness) or shell_thickness <= 0.0:
        raise ValueError("mixed shared-domain transition shell has no positive thickness")
    shell_min = body_min - shell_thickness
    shell_max = body_max + shell_thickness

    outer_surfaces, outer_loop = _add_geo_box_surface_loop(
        gmsh,
        bounds_min=outer_min,
        bounds_max=outer_max,
        mesh_size=h_outer,
    )
    transition_air_volumes, shell_outward = _add_partitioned_transition_shell_geo(
        gmsh,
        magnetic_volume=magnetic_volumes[0],
        shell_min=shell_min,
        body_min=body_min,
        body_max=body_max,
        shell_max=shell_max,
        mesh_size=shell_outer_mesh_size,
    )
    shell_surfaces = sorted({abs(tag) for tag in shell_outward})
    shell_inner_loop = gmsh.model.geo.addSurfaceLoop([-tag for tag in shell_outward])
    far_air_volume = gmsh.model.geo.addVolume([outer_loop, shell_inner_loop])
    gmsh.model.geo.synchronize()

    gmsh.model.addPhysicalGroup(3, magnetic_volumes, tag=1)
    gmsh.model.setPhysicalName(3, 1, "magnetic")
    gmsh.model.addPhysicalGroup(
        3, [*transition_air_volumes, far_air_volume], tag=2
    )
    gmsh.model.setPhysicalName(3, 2, "air")
    gmsh.model.addPhysicalGroup(2, interface_surfaces, tag=10)
    gmsh.model.setPhysicalName(2, 10, "mag_air_interface")
    gmsh.model.addPhysicalGroup(2, outer_surfaces, tag=int(airbox.boundary_marker))
    gmsh.model.setPhysicalName(2, int(airbox.boundary_marker), "Gamma_out")

    airbox_grading_field: int | None = None
    if float(airbox.grading_ratio) > 1.0:
        airbox_grading_field = _add_airbox_grading_field(
            gmsh,
            surface_tags=shell_surfaces,
            h_inner=shell_outer_mesh_size,
            h_outer=h_outer,
            grading_ratio=float(airbox.grading_ratio),
            grading_mode=str(airbox.grading_mode),
            dist_max=max(
                float(np.min(0.5 * (outer_size - (shell_max - shell_min)))),
                shell_outer_mesh_size,
            ),
            object_bounds_min=tuple(float(value) for value in shell_min),
            object_bounds_max=tuple(float(value) for value in shell_max),
            airbox_bounds_min=tuple(float(value) for value in outer_min),
            airbox_bounds_max=tuple(float(value) for value in outer_max),
            airbox_shape="bbox",
            air_volume_tags=[far_air_volume],
        )
        if airbox_grading_field is not None:
            gmsh.model.mesh.field.setAsBackgroundMesh(airbox_grading_field)
    return (
        (magnetic_volumes[0], tuple(transition_air_volumes), far_air_volume),
        outer_surfaces,
        tuple(float(value / scale) for value in outer_size),
        float(shell_thickness / scale),
        shell_surfaces,
        airbox_grading_field,
    )


def _gmsh_cell_family_counts_for_entities(
    gmsh: Any,
    entities: list[int],
) -> dict[str, int]:
    counts: dict[str, int] = {}
    for entity in entities:
        element_types, element_tags, _ = gmsh.model.mesh.getElements(3, int(entity))
        for element_type, tags in zip(element_types, element_tags, strict=True):
            family = SUPPORTED_VOLUME_ELEMENTS[int(element_type)][0]
            counts[family] = counts.get(family, 0) + len(tags)
    return dict(sorted(counts.items()))


def _gmsh_cell_parts_in_extraction_order(
    gmsh: Any,
    entities_by_part: dict[str, list[int]],
) -> np.ndarray:
    entity_to_part = {
        int(entity): part
        for part, entities in entities_by_part.items()
        for entity in entities
    }
    result: list[str] = []
    for _dim, physical_tag in gmsh.model.getPhysicalGroups(dim=3):
        for entity in gmsh.model.getEntitiesForPhysicalGroup(3, physical_tag):
            if int(entity) not in entity_to_part:
                raise RuntimeError("mixed shared-domain Gmsh entity is missing mesh-part identity")
            _element_types, element_tags, _ = gmsh.model.mesh.getElements(3, int(entity))
            result.extend(
                [entity_to_part[int(entity)]] * sum(len(tags) for tags in element_tags)
            )
    return np.asarray(result, dtype=np.str_)


def _gmsh_require_triangular_shell_interface(
    gmsh: Any,
    surface_tags: list[int],
) -> int:
    count = 0
    for surface_tag in surface_tags:
        element_types, element_tags, _ = gmsh.model.mesh.getElements(
            2, int(surface_tag)
        )
        for element_type, tags in zip(element_types, element_tags, strict=True):
            family = gmsh.model.mesh.getElementProperties(int(element_type))[0]
            if family != "Triangle 3":
                raise RuntimeError(
                    "mixed shared-domain transition shell outer interface must be tri3; "
                    f"Gmsh produced {family}"
                )
            count += len(tags)
    if count == 0:
        raise RuntimeError("mixed shared-domain transition shell interface is empty")
    return count


def _native_mixed_certificate_evidence(
    mesh: MeshData,
    *,
    workspace: Any | None = None,
    requested_axis: int,
    requested_layers: int,
    magnetic_bounds_min_m: tuple[float, float, float],
    magnetic_bounds_max_m: tuple[float, float, float],
    airbox_bounds_min_m: tuple[float, float, float],
    airbox_bounds_max_m: tuple[float, float, float],
    outer_boundary_marker: int,
) -> tuple[dict[str, object], str] | None:
    """Run the optional Rust/Rayon certifier and bind authored CAD values."""
    from fullmag import _core

    native = _core.certify_mixed_mesh_arrays(
        mesh=mesh,
        metadata={"mesh_name": "mixed-shared-domain"},
        certificate=None,
        require_native=False,
    )
    if native is None:
        return None
    if workspace is not None and (
        native.topology_fingerprint_v3 != workspace.topology_fingerprint_v3
    ):
        raise RuntimeError("native mixed certificate topology fingerprint is stale")

    role_markers = {
        str(role): {
            int(marker)
            for role_value, marker in zip(
                mesh.facet_roles.tolist(),
                mesh.boundary_markers.tolist(),
                strict=True,
            )
            if str(role_value) == role
        }
        for role in ("material_interface", "exterior")
    }
    if role_markers["material_interface"] != {MIXED_INTERFACE_MARKER}:
        raise RuntimeError(
            "native mixed certificate requires material-interface marker "
            f"{MIXED_INTERFACE_MARKER}"
        )
    if role_markers["exterior"] != {int(outer_boundary_marker)}:
        raise RuntimeError(
            "native mixed certificate outer-boundary marker disagrees with authored mesh"
        )

    evidence = dict(native.evidence)
    count_fields = (
        "cell_family_counts_by_marker",
        "cell_family_counts_by_part",
        "facet_family_counts_by_role_marker",
    )
    for field in count_fields:
        value = evidence.get(field)
        if not isinstance(value, dict):
            raise RuntimeError(f"native mixed certificate field {field} is invalid")
        evidence[field] = {
            str(outer_key): {
                str(inner_key): int(inner_value)
                for inner_key, inner_value in inner_value_map.items()
            }
            for outer_key, inner_value_map in value.items()
            if isinstance(inner_value_map, dict)
        }

    planes = tuple(float(value) for value in evidence["magnetic_plane_coordinates_m"])
    plane_tolerance = float(evidence["plane_tolerance_m"])
    # Compare native plane clustering against the compact Python geometric
    # view.  This touches only nodes belonging to the magnetic prism region;
    # it does not materialize per-cell Python records.
    # Expand only boolean ownership masks over the CSR connectivity.  The
    # previous implementation repeated the variable-length UTF-32 part names
    # for every node entry, creating a large temporary string array solely to
    # select magnetic/transition nodes.  The masks preserve the exact entry
    # ordering while avoiding that allocation and its string comparisons.
    cell_node_counts = np.diff(mesh.cell_offsets)
    magnetic_entries = np.repeat(mesh.cell_mesh_parts == "magnetic", cell_node_counts)
    transition_entries = np.repeat(
        mesh.cell_mesh_parts == "transition_air", cell_node_counts
    )
    magnetic_nodes = np.unique(
        mesh.cell_nodes[magnetic_entries]
    )
    if not len(magnetic_nodes):
        raise RuntimeError("native mixed certificate mesh has no magnetic nodes")
    python_planes, python_plane_tolerance = _cluster_coordinate_planes(
        mesh.nodes[magnetic_nodes], requested_axis
    )
    workspace_planes = (
        tuple(float(value) for value in workspace.magnetic_layer_coordinates)
        if workspace is not None
        else tuple(float(value) for value in python_planes)
    )
    workspace_plane_tolerance = (
        float(workspace.magnetic_layer_tolerance)
        if workspace is not None
        else float(python_plane_tolerance)
    )
    if len(planes) != requested_layers + 1 or not np.allclose(
        planes,
        workspace_planes,
        rtol=0.0,
        atol=max(plane_tolerance, workspace_plane_tolerance),
    ):
        raise RuntimeError(
            "native mixed certificate magnetic planes disagree with requested sweep axis"
        )
    if not math.isclose(
        plane_tolerance,
        workspace_plane_tolerance,
        rel_tol=1.0e-12,
        abs_tol=1.0e-30,
    ):
        raise RuntimeError("native mixed certificate plane tolerance is stale")

    transition_nodes = np.unique(
        mesh.cell_nodes[transition_entries]
    )
    if not len(transition_nodes):
        raise RuntimeError("native mixed certificate mesh parts are incomplete")
    realized_magnetic_min = np.min(mesh.nodes[magnetic_nodes], axis=0)
    realized_magnetic_max = np.max(mesh.nodes[magnetic_nodes], axis=0)
    realized_airbox_min = np.min(mesh.nodes, axis=0)
    realized_airbox_max = np.max(mesh.nodes, axis=0)
    magnetic_bounds_error = _bounds_relative_error(
        realized_magnetic_min,
        realized_magnetic_max,
        magnetic_bounds_min_m,
        magnetic_bounds_max_m,
    )
    airbox_bounds_error = _bounds_relative_error(
        realized_airbox_min,
        realized_airbox_max,
        airbox_bounds_min_m,
        airbox_bounds_max_m,
    )
    if magnetic_bounds_error > 1.0e-8 or airbox_bounds_error > 1.0e-8:
        raise RuntimeError(
            "native mixed certificate realized bounds do not match authored CAD bounds"
        )
    expected_magnetic_volume = float(
        np.prod(np.asarray(magnetic_bounds_max_m) - np.asarray(magnetic_bounds_min_m))
    )
    expected_shared_volume = float(
        np.prod(np.asarray(airbox_bounds_max_m) - np.asarray(airbox_bounds_min_m))
    )
    magnetic_volume = float(evidence["magnetic_volume_m3"])
    shared_volume = float(evidence["shared_domain_volume_m3"])
    evidence.update(
        {
            "magnetic_plane_coordinates_m": planes,
            "plane_tolerance_m": plane_tolerance,
            "expected_magnetic_volume_m3": expected_magnetic_volume,
            "magnetic_relative_volume_error": abs(
                magnetic_volume - expected_magnetic_volume
            )
            / expected_magnetic_volume,
            "expected_shared_domain_volume_m3": expected_shared_volume,
            "shared_domain_relative_volume_error": abs(
                shared_volume - expected_shared_volume
            )
            / expected_shared_volume,
            "magnetic_bounds_relative_error": magnetic_bounds_error,
            "airbox_bounds_relative_error": airbox_bounds_error,
        }
    )
    shell_offsets = np.concatenate(
        [
            realized_magnetic_min
            - np.min(mesh.nodes[transition_nodes], axis=0),
            np.max(mesh.nodes[transition_nodes], axis=0)
            - realized_magnetic_max,
        ]
    )
    shell_thickness = float(np.mean(shell_offsets))
    if np.any(shell_offsets <= 0.0) or not np.allclose(
        shell_offsets, shell_thickness, rtol=1.0e-10, atol=1.0e-15
    ):
        raise RuntimeError("native mixed certificate transition shell is not uniform")
    if not math.isclose(
        float(evidence["transition_shell_thickness_m"]),
        shell_thickness,
        rel_tol=1.0e-12,
        abs_tol=1.0e-30,
    ):
        raise RuntimeError("native mixed certificate transition shell evidence is stale")
    if requested_axis not in (0, 1, 2):
        raise ValueError("mixed certificate requested sweep axis must be 0, 1, or 2")
    # Keep the Rust-computed fingerprint alongside the evidence.  Recomputing
    # the v3 fingerprint in Python would serialize millions of CSR scalars
    # one-by-one and undo the native fast path's performance gain.
    return evidence, str(native.topology_fingerprint_v3)


def _attach_mixed_layer_topology_certificate(
    mesh: MeshData,
    *,
    body_size_m: tuple[float, float, float],
    airbox_bounds_min_m: tuple[float, float, float],
    airbox_bounds_max_m: tuple[float, float, float],
    requested_axis: int,
    requested_layers: int,
    gmsh_version: str,
    cell_mesh_parts: np.ndarray,
    outer_boundary_marker: int,
    effective_gmsh_thread_count: int,
    requested_direction: str | None = None,
) -> MeshData:
    """Validate and bind ``mixed_layer_topology_certificate.v1``."""
    mesh = MeshData(
        nodes=mesh.nodes,
        cell_types=mesh.cell_types,
        cell_offsets=mesh.cell_offsets,
        cell_nodes=mesh.cell_nodes,
        element_markers=mesh.element_markers,
        facet_types=mesh.facet_types,
        facet_roles=mesh.facet_roles,
        facet_offsets=mesh.facet_offsets,
        facet_nodes=mesh.facet_nodes,
        boundary_markers=mesh.boundary_markers,
        cell_global_ordinals=mesh.cell_global_ordinals,
        facet_global_ordinals=mesh.facet_global_ordinals,
        cell_mesh_parts=cell_mesh_parts,
        quality=mesh.quality,
        per_domain_quality=mesh.per_domain_quality,
    )
    families = set(mesh.cell_types.tolist())
    if families != {"prism6", "pyramid5", "tet4"}:
        raise RuntimeError(
            "mixed shared-domain realization requires prism6/pyramid5/tet4; "
            f"Gmsh produced {sorted(families)}"
        )
    if any(
        (family == "prism6" and int(marker) != 1)
        or (family in {"pyramid5", "tet4"} and int(marker) != 0)
        for family, marker in zip(
            mesh.cell_types.tolist(), mesh.element_markers.tolist(), strict=True
        )
    ):
        raise RuntimeError("mixed shared-domain realization violated magnetic/air markers")

    magnetic_bounds_min_m = tuple(float(-0.5 * value) for value in body_size_m)
    magnetic_bounds_max_m = tuple(float(0.5 * value) for value in body_size_m)

    # Prefer one native pass.  It validates structural/geometry/conformity
    # evidence in Rayon and avoids constructing millions of Python face and
    # volume objects.  If an older/source-only runtime has no extension (or
    # Gmsh returned a cell orientation that needs the historical repair), the
    # fully checked Python path below remains fail-closed.
    native_evidence: dict[str, object] | None = None
    native_fingerprint: str | None = None
    native_error: Exception | None = None
    try:
        native_result = _native_mixed_certificate_evidence(
            mesh,
            requested_axis=requested_axis,
            requested_layers=requested_layers,
            magnetic_bounds_min_m=magnetic_bounds_min_m,
            magnetic_bounds_max_m=magnetic_bounds_max_m,
            airbox_bounds_min_m=airbox_bounds_min_m,
            airbox_bounds_max_m=airbox_bounds_max_m,
            outer_boundary_marker=outer_boundary_marker,
        )
        if native_result is not None:
            native_evidence, native_fingerprint = native_result
    except (RuntimeError, ValueError) as exc:
        native_error = exc

    if native_evidence is None:
        # Preserve the existing orientation repair and strict Python fallback
        # for source-only runtimes and meshes rejected by the first native
        # preflight because of an invertible entity ordering.
        mesh = mesh.oriented_copy()
        mesh.validate_strict(require_positive_orientation=True)
        workspace = _build_mixed_topology_workspace(
            mesh,
            sweep_axis=requested_axis,
            interface_marker=MIXED_INTERFACE_MARKER,
        )
        context = _require_mixed_topology_workspace(
            mesh,
            workspace,
            sweep_axis=requested_axis,
            interface_marker=MIXED_INTERFACE_MARKER,
            _actual_topology_fingerprint_v3=workspace.topology_fingerprint_v3,
        )
        planes = workspace.magnetic_layer_coordinates
        plane_tolerance = workspace.magnetic_layer_tolerance
        realized_layers = len(planes) - 1
        if realized_layers != requested_layers:
            raise RuntimeError(
                f"mixed shared-domain realization requested {requested_layers} layers "
                f"but resolved {realized_layers}"
            )
        # Retry native certification after the orientation repair.  A genuine
        # semantic/geometry error is allowed to propagate from this second
        # call; only a missing extension selects the Python recomputation.
        if native_error is not None:
            native_result = _native_mixed_certificate_evidence(
                mesh,
                workspace=workspace,
                requested_axis=requested_axis,
                requested_layers=requested_layers,
                magnetic_bounds_min_m=magnetic_bounds_min_m,
                magnetic_bounds_max_m=magnetic_bounds_max_m,
                airbox_bounds_min_m=airbox_bounds_min_m,
                airbox_bounds_max_m=airbox_bounds_max_m,
                outer_boundary_marker=outer_boundary_marker,
            )
            if native_result is not None:
                native_evidence, native_fingerprint = native_result
        if native_evidence is None:
            try:
                canonical_evidence = _recompute_and_bind_mixed_certificate_evidence(
                    mesh,
                    sweep_axis=requested_axis,
                    interface_marker=MIXED_INTERFACE_MARKER,
                    outer_boundary_marker=outer_boundary_marker,
                    magnetic_bounds_min_m=magnetic_bounds_min_m,
                    magnetic_bounds_max_m=magnetic_bounds_max_m,
                    airbox_bounds_min_m=airbox_bounds_min_m,
                    airbox_bounds_max_m=airbox_bounds_max_m,
                    workspace=workspace,
                    _bound_context=context,
                )
            except ValueError as exc:
                raise RuntimeError(
                    f"mixed shared-domain authored CAD bounds validation failed: {exc}"
                ) from exc
        else:
            canonical_evidence = _bind_mixed_certificate_evidence(
                mesh,
                native_evidence,
                workspace=workspace,
                _bound_context=context,
            )
    else:
        planes = tuple(
            float(value) for value in native_evidence["magnetic_plane_coordinates_m"]
        )
        plane_tolerance = float(native_evidence["plane_tolerance_m"])
        realized_layers = len(planes) - 1
        if realized_layers != requested_layers:
            raise RuntimeError(
                f"mixed shared-domain realization requested {requested_layers} layers "
                f"but resolved {realized_layers}"
            )
        if native_fingerprint is None:
            raise RuntimeError("native mixed certificate fingerprint is missing")
        workspace = _build_mixed_topology_workspace_from_native(
            mesh,
            sweep_axis=requested_axis,
            interface_marker=MIXED_INTERFACE_MARKER,
            topology_fingerprint_v3=native_fingerprint,
            magnetic_layer_coordinates=planes,
            magnetic_layer_tolerance=plane_tolerance,
        )
        context = _require_mixed_topology_workspace(
            mesh,
            workspace,
            sweep_axis=requested_axis,
            interface_marker=MIXED_INTERFACE_MARKER,
            _actual_topology_fingerprint_v3=native_fingerprint,
        )
        canonical_evidence = _bind_mixed_certificate_evidence(
            mesh,
            native_evidence,
            workspace=workspace,
            _bound_context=context,
        )
    evidence = canonical_evidence.evidence
    conformity = {
        name: int(evidence[name])
        for name in (
            "nonconforming_face_count",
            "orphan_face_count",
            "nonmanifold_face_count",
            "coincident_interface_face_count",
        )
    }
    if any(conformity.values()):
        diagnostics = _mixed_mesh_conformity_diagnostics(
            mesh,
            tolerance=plane_tolerance,
            interface_marker=MIXED_INTERFACE_MARKER,
            outer_boundary_marker=outer_boundary_marker,
        )
        raise MeshValidationError(
            "mixed shared-domain conformity validation failed: "
            f"{conformity}; diagnostics={diagnostics}"
        )
    topology_fingerprint_v3 = workspace.topology_fingerprint_v3
    authored_direction = (
        requested_direction
        if requested_direction in {"auto", "x", "y", "z"}
        else "xyz"[requested_axis]
    )
    if requested_direction is not None and requested_direction not in {
        "auto", "x", "y", "z"
    }:
        raise ValueError(
            "mixed layer topology requested direction must be one of "
            "'auto', 'x', 'y', or 'z'"
        )
    if authored_direction != "auto" and authored_direction != "xyz"[requested_axis]:
        raise ValueError(
            "mixed layer topology requested direction disagrees with resolved axis"
        )
    certificate = MixedLayerTopologyCertificate(
        certificate_status="accepted",
        requested_sweep_direction=authored_direction,
        resolved_sweep_direction="xyz"[requested_axis],
        requested_layer_count=requested_layers,
        realized_layer_count=realized_layers,
        interface_marker=MIXED_INTERFACE_MARKER,
        outer_boundary_marker=outer_boundary_marker,
        magnetic_bounds_min_m=magnetic_bounds_min_m,
        magnetic_bounds_max_m=magnetic_bounds_max_m,
        airbox_bounds_min_m=airbox_bounds_min_m,
        airbox_bounds_max_m=airbox_bounds_max_m,
        quality_metric=MIXED_QUALITY_METRIC,
        topology_fingerprint_version="v3",
        topology_fingerprint=topology_fingerprint_v3,
        gmsh_version=gmsh_version,
        strategy=_MIXED_SHARED_GEO_STRATEGY,
        effective_gmsh_thread_count=effective_gmsh_thread_count,
        deterministic_inputs=_mixed_deterministic_inputs(),
        fallbacks_triggered=(),
        **_mixed_certificate_evidence_payload(evidence),
    )
    validation = _validate_and_create_prevalidated_mixed_certificate(
        mesh,
        certificate=certificate,
        canonical_evidence=canonical_evidence,
    )
    return MeshData._from_prevalidated_mixed_certificate(
        mesh_without_certificate=mesh,
        validation=validation,
        token=_PREVALIDATED_MIXED_CERTIFICATE_TOKEN,
    )


def _radius_from_center_to_bbox_corner(
    center: tuple[float, float, float],
    bounds_min: tuple[float, float, float],
    bounds_max: tuple[float, float, float],
) -> float:
    return max(
        math.dist(center, corner)
        for corner in itertools.product(
            [float(bounds_min[0]), float(bounds_max[0])],
            [float(bounds_min[1]), float(bounds_max[1])],
            [float(bounds_min[2]), float(bounds_max[2])],
        )
    )


def _entity_bounds(
    gmsh: Any,
    dimtags: list[tuple[int, int]],
) -> tuple[tuple[float, float, float], tuple[float, float, float]] | None:
    bounds: list[tuple[float, float, float, float, float, float]] = []
    for dim, tag in dimtags:
        try:
            raw = gmsh.model.getBoundingBox(int(dim), int(tag))
        except Exception:
            continue
        if len(raw) == 6:
            bounds.append(tuple(float(value) for value in raw))  # type: ignore[arg-type]
    if not bounds:
        return None

    return (
        (
            min(bound[0] for bound in bounds),
            min(bound[1] for bound in bounds),
            min(bound[2] for bound in bounds),
        ),
        (
            max(bound[3] for bound in bounds),
            max(bound[4] for bound in bounds),
            max(bound[5] for bound in bounds),
        ),
    )


def _component_interface_size_targets(options: MeshOptions | None) -> dict[str, float]:
    if options is None:
        return {}
    targets: dict[str, float] = {}
    for field in options.size_fields:
        if not isinstance(field, dict):
            continue
        kind = field.get("kind")
        params = field.get("params", {})
        if not isinstance(params, dict):
            continue
        geometry_name = params.get("GeometryName")
        if not isinstance(geometry_name, str) or not geometry_name.strip():
            continue
        value = None
        if kind in {"SurfaceDistanceThreshold", "InterfaceShellThreshold"}:
            value = params.get("SizeMin")
        if not isinstance(value, (int, float)) or value <= 0.0:
            continue
        previous = targets.get(geometry_name)
        targets[geometry_name] = (
            float(value) if previous is None else min(previous, float(value))
        )
    return targets


def _add_airbox_geo(
    gmsh: Any,
    body_vol_tags: list[int],
    body_surf_tags: list[int],
    airbox: AirboxOptions,
    hmax: float,
    *,
    component_volume_groups: dict[str, list[int]] | None = None,
    component_surface_groups: dict[str, list[int]] | None = None,
    mesh_options: MeshOptions | None = None,
    shell_topology: ShellTopology | None = None,
) -> int | None:
    """Add an airbox around a GEO-kernel body using pure GEO primitives.

    This is the GEO-kernel equivalent of :func:`_add_airbox_and_fragment`.
    It is required for STL-imported bodies whose entities live in the GEO
    kernel and are invisible to OCC boolean operations.

    The airbox volume is defined as the box (or sphere-approximation)
    bounded externally by six planar faces and internally by the body
    surface.  The body surface loop is reused as a *hole* in the airbox
    shell, producing a conforming interface without OCC ``fragment``.

    After return the model has physical groups:
      - volume physical groups 1..N = magnetic bodies,
      - volume physical group N+1 = air,
      - surface physical group ``airbox.boundary_marker`` = Γ_out,
      - surface physical group 10 = magnetic–air interface.
    """
    # 1 — bounding box of magnetic body
    xmin, ymin, zmin, xmax, ymax, zmax = gmsh.model.getBoundingBox(-1, -1)
    dx, dy, dz = xmax - xmin, ymax - ymin, zmax - zmin
    cx, cy, cz = (xmin + xmax) / 2, (ymin + ymax) / 2, (zmin + zmax) / 2
    pf = airbox.padding_factor

    # 2 — compute outer box dimensions
    explicit_size = airbox.size
    explicit_center = airbox.center
    if explicit_size is not None:
        ox, oy, oz = explicit_size
        if min(ox, oy, oz) <= 0.0:
            raise ValueError("airbox.size components must be positive")
        if explicit_center is not None:
            cx, cy, cz = explicit_center
    elif airbox.shape == "sphere":
        # Approximate sphere with bounding box for the GEO path
        emit_progress("Gmsh: spherical airbox requested on GEO path; approximating with bbox airbox")
        R = max(dx, dy, dz) / 2 * pf
        ox = oy = oz = 2.0 * R
    else:  # bbox
        ox, oy, oz = dx * pf, dy * pf, dz * pf

    x0, y0, z0 = cx - ox / 2, cy - oy / 2, cz - oz / 2
    x1, y1, z1 = cx + ox / 2, cy + oy / 2, cz + oz / 2
    if shell_topology is not None:
        lower = np.array([x0,y0,z0])
        upper = np.array([x1,y1,z1])
        tolerance = 256*np.finfo(float).eps*max(ox,oy,oz)
        for shell in shell_topology.shells:
            if np.any(shell.triangles.min(axis=(0,1)) <= lower+tolerance) or np.any(shell.triangles.max(axis=(0,1)) >= upper-tolerance):
                raise StlTopologyError('STL shell touches or lies outside the declared airbox universe')
    h_outer = (
        airbox.maximum_element_size
        if airbox.maximum_element_size is not None
        else hmax * max(airbox.grading_ratio ** 4, 1.0)
    )

    # 3 — build box geometry using GEO points/lines/surfaces
    p = []
    for z in [z0, z1]:
        for y in [y0, y1]:
            for x in [x0, x1]:
                p.append(gmsh.model.geo.addPoint(x, y, z, h_outer))
    # p[0..7]: bottom-face (z0) then top-face (z1), each in order (x0y0, x1y0, x0y1, x1y1)

    # Bottom face edges
    lb = [
        gmsh.model.geo.addLine(p[0], p[1]),
        gmsh.model.geo.addLine(p[1], p[3]),
        gmsh.model.geo.addLine(p[3], p[2]),
        gmsh.model.geo.addLine(p[2], p[0]),
    ]
    # Top face edges
    lt = [
        gmsh.model.geo.addLine(p[4], p[5]),
        gmsh.model.geo.addLine(p[5], p[7]),
        gmsh.model.geo.addLine(p[7], p[6]),
        gmsh.model.geo.addLine(p[6], p[4]),
    ]
    # Vertical edges
    lv = [
        gmsh.model.geo.addLine(p[0], p[4]),
        gmsh.model.geo.addLine(p[1], p[5]),
        gmsh.model.geo.addLine(p[2], p[6]),
        gmsh.model.geo.addLine(p[3], p[7]),
    ]

    # 6 planar faces
    cl_bot = gmsh.model.geo.addCurveLoop([lb[0], lb[1], lb[2], lb[3]])
    cl_top = gmsh.model.geo.addCurveLoop([lt[0], lt[1], lt[2], lt[3]])
    cl_front = gmsh.model.geo.addCurveLoop([lb[0], lv[1], -lt[0], -lv[0]])
    cl_back = gmsh.model.geo.addCurveLoop([lb[2], lv[2], -lt[2], -lv[3]])
    cl_left = gmsh.model.geo.addCurveLoop([lb[3], lv[0], -lt[3], -lv[2]])
    cl_right = gmsh.model.geo.addCurveLoop([lb[1], lv[3], -lt[1], -lv[1]])

    s_bot = gmsh.model.geo.addPlaneSurface([cl_bot])
    s_top = gmsh.model.geo.addPlaneSurface([cl_top])
    s_front = gmsh.model.geo.addPlaneSurface([cl_front])
    s_back = gmsh.model.geo.addPlaneSurface([cl_back])
    s_left = gmsh.model.geo.addPlaneSurface([cl_left])
    s_right = gmsh.model.geo.addPlaneSurface([cl_right])
    outer_surf_tags = [s_bot, s_top, s_front, s_back, s_left, s_right]

    # Reuse the exact imported wall surfaces for both sides of every
    # material/air interface. A cavity is an air volume, not another solid.
    outer_sl = gmsh.model.geo.addSurfaceLoop(outer_surf_tags)
    if shell_topology is not None:
        loops = shell_surface_loops(gmsh,shell_topology)
        roots = [loops[i] for i,parent in enumerate(shell_topology.parent_indices) if parent is None]
        air_volumes = [gmsh.model.geo.addVolume([outer_sl,*roots])]
        for i,depth in enumerate(shell_topology.depths):
            if depth%2:
                children = [loops[j] for j,parent in enumerate(shell_topology.parent_indices) if parent == i]
                air_volumes.append(gmsh.model.geo.addVolume([loops[i],*children]))
    elif component_surface_groups is not None and len(component_surface_groups)>1:
        body_sls = [gmsh.model.geo.addSurfaceLoop(list(surfs))
                    for surfs in component_surface_groups.values() if surfs]
        air_volumes = [gmsh.model.geo.addVolume([outer_sl,*body_sls])]
    else:
        hole_sl = gmsh.model.geo.addSurfaceLoop(body_surf_tags)
        air_volumes = [gmsh.model.geo.addVolume([outer_sl,hole_sl])]
    gmsh.model.geo.synchronize()

    # 5 — physical groups (same convention as the OCC path)
    if component_volume_groups:
        for index, (geometry_name, volume_tags) in enumerate(component_volume_groups.items(), start=1):
            gmsh.model.addPhysicalGroup(3, list(volume_tags), tag=index)
            gmsh.model.setPhysicalName(3, index, geometry_name)
        air_tag = len(component_volume_groups) + 1
    else:
        for index, body_vol_tag in enumerate(body_vol_tags, start=1):
            gmsh.model.addPhysicalGroup(3, [body_vol_tag], tag=index)
            gmsh.model.setPhysicalName(3, index, f"magnetic_{index}")
        air_tag = len(body_vol_tags) + 1
    gmsh.model.addPhysicalGroup(3, air_volumes, tag=air_tag)
    gmsh.model.setPhysicalName(3, air_tag, "air")
    gmsh.model.addPhysicalGroup(2, outer_surf_tags, tag=airbox.boundary_marker)
    gmsh.model.setPhysicalName(2, airbox.boundary_marker, "Gamma_out")
    gmsh.model.addPhysicalGroup(2, body_surf_tags, tag=10)
    gmsh.model.setPhysicalName(2, 10, "mag_air_interface")

    feature_field_ids = add_airbox_feature_fields(
        gmsh,
        airbox,
        air_volume_tags=air_volumes,
        body_surface_groups=(
            component_surface_groups
            if component_surface_groups
            else {"magnetic": body_surf_tags}
        ),
        outer_surface_tags=outer_surf_tags,
    )
    grading_field = _add_airbox_geo_grading_field(
        gmsh,
        airbox,
        hmax,
        h_outer=h_outer,
        body_surf_tags=body_surf_tags,
        bounds=((xmin, ymin, zmin), (xmax, ymax, zmax)),
        airbox_bounds=((x0, y0, z0), (x1, y1, z1)),
        component_volume_groups=component_volume_groups,
        component_surface_groups=component_surface_groups,
        mesh_options=mesh_options,
    )
    return _min_of_fields(
        gmsh,
        ([grading_field] if grading_field is not None else []) + feature_field_ids,
    )


def _min_of_fields(gmsh: Any, field_ids: list[int]) -> int | None:
    if not field_ids:
        return None
    if len(field_ids) == 1:
        return field_ids[0]
    combined = gmsh.model.mesh.field.add("Min")
    gmsh.model.mesh.field.setNumbers(combined, "FieldsList", field_ids)
    return combined


def _add_airbox_geo_grading_field(
    gmsh: Any,
    airbox: AirboxOptions,
    hmax: float,
    *,
    h_outer: float,
    body_surf_tags: list[int],
    bounds: tuple[tuple[float, float, float], tuple[float, float, float]],
    airbox_bounds: tuple[tuple[float, float, float], tuple[float, float, float]],
    component_volume_groups: dict[str, list[int]] | None,
    component_surface_groups: dict[str, list[int]] | None,
    mesh_options: MeshOptions | None,
) -> int | None:
    (xmin, ymin, zmin), (xmax, ymax, zmax) = bounds
    (x0, y0, z0), (x1, y1, z1) = airbox_bounds
    # Mesh grading: fine at interface, coarse at outer boundary.
    if airbox.grading_ratio > 1.0:
        default_h_inner = (
            airbox.minimum_element_size
            if airbox.minimum_element_size is not None
            else hmax
        )
        global_d_outer = _airbox_boundary_distance_from_bbox(
            object_bounds_min=(xmin, ymin, zmin),
            object_bounds_max=(xmax, ymax, zmax),
            airbox_bounds_min=(x0, y0, z0),
            airbox_bounds_max=(x1, y1, z1),
        )
        field_ids: list[int] = []
        covered_surfaces: set[int] = set()
        component_size_targets = _component_interface_size_targets(mesh_options)
        if component_surface_groups:
            for geometry_name, surface_tags in component_surface_groups.items():
                if not surface_tags:
                    continue
                covered_surfaces.update(int(tag) for tag in surface_tags)
                target = component_size_targets.get(geometry_name)
                h_inner = (
                    default_h_inner
                    if target is None
                    else min(default_h_inner, float(target))
                )
                component_bounds = None
                if component_volume_groups is not None:
                    component_bounds = _entity_bounds(
                        gmsh,
                        [(3, tag) for tag in component_volume_groups.get(geometry_name, [])],
                    )
                bounds_min, bounds_max = component_bounds or (
                    (xmin, ymin, zmin),
                    (xmax, ymax, zmax),
                )
                d_outer = _airbox_boundary_distance_from_bbox(
                    object_bounds_min=bounds_min,
                    object_bounds_max=bounds_max,
                    airbox_bounds_min=(x0, y0, z0),
                    airbox_bounds_max=(x1, y1, z1),
                )
                field_id = _add_airbox_grading_field(
                    gmsh,
                    surface_tags=surface_tags,
                    h_inner=h_inner,
                    h_outer=h_outer,
                    grading_ratio=airbox.grading_ratio,
                    grading_mode=airbox.grading_mode,
                    dist_max=max(d_outer, hmax, default_h_inner, h_inner),
                    object_bounds_min=bounds_min,
                    object_bounds_max=bounds_max,
                    airbox_bounds_min=(x0, y0, z0),
                    airbox_bounds_max=(x1, y1, z1),
                    airbox_shape="bbox",
                )
                if field_id is not None:
                    field_ids.append(field_id)

        remaining_surfaces = [
            tag for tag in body_surf_tags if int(tag) not in covered_surfaces
        ]
        if remaining_surfaces or not field_ids:
            field_id = _add_airbox_grading_field(
                gmsh,
                surface_tags=remaining_surfaces or body_surf_tags,
                h_inner=default_h_inner,
                h_outer=h_outer,
                grading_ratio=airbox.grading_ratio,
                grading_mode=airbox.grading_mode,
                dist_max=max(global_d_outer, hmax, default_h_inner),
                object_bounds_min=(xmin, ymin, zmin),
                object_bounds_max=(xmax, ymax, zmax),
                airbox_bounds_min=(x0, y0, z0),
                airbox_bounds_max=(x1, y1, z1),
                airbox_shape="bbox",
            )
            if field_id is not None:
                field_ids.append(field_id)
        if not field_ids:
            return None
        if len(field_ids) == 1:
            return field_ids[0]
        combined = gmsh.model.mesh.field.add("Min")
        gmsh.model.mesh.field.setNumbers(combined, "FieldsList", field_ids)
        return combined
    return None


def _add_airbox_and_fragment(
    gmsh: Any,
    magnetic_tags: list[tuple[int, int]],
    airbox: AirboxOptions,
    hmax: float,
) -> int | None:
    """Add an airbox around the magnetic body and fragment for a conforming mesh.

    After this call the Gmsh model has physical groups:
      - volume tag 1 = magnetic, volume tag 2 = air,
      - surface tag ``airbox.boundary_marker`` = Γ_out,
      - surface tag 10 = magnetic–air interface.

    A graded ``Threshold`` size field is set so that element size equals
    ``hmax`` at the interface and grows by ``grading_ratio`` toward the outer
    boundary.

    .. note::

       This function requires all *magnetic_tags* to be OCC entities.
       For GEO-kernel bodies (e.g. STL imports), use :func:`_add_airbox_geo`
       instead.
    """
    # 1 — bounding box of magnetic body
    xmin, ymin, zmin, xmax, ymax, zmax = gmsh.model.getBoundingBox(-1, -1)
    dx, dy, dz = xmax - xmin, ymax - ymin, zmax - zmin
    cx, cy, cz = (xmin + xmax) / 2, (ymin + ymax) / 2, (zmin + zmax) / 2
    pf = airbox.padding_factor

    # 2 — outer shell geometry
    explicit_size = airbox.size
    explicit_center = airbox.center
    airbox_radius: float | None = None
    if explicit_size is not None:
        ox, oy, oz = explicit_size
        if min(ox, oy, oz) <= 0.0:
            raise ValueError("airbox.size components must be positive")
        if explicit_center is not None:
            cx, cy, cz = explicit_center
        if airbox.shape == "sphere":
            radius = max(ox, oy, oz) / 2.0
            airbox_radius = float(radius)
            outer_tag = gmsh.model.occ.addSphere(cx, cy, cz, radius)
        else:  # bbox
            outer_tag = gmsh.model.occ.addBox(
                cx - ox / 2, cy - oy / 2, cz - oz / 2, ox, oy, oz,
            )
    elif airbox.shape == "sphere":
        R = max(dx, dy, dz) / 2 * pf
        airbox_radius = float(R)
        outer_tag = gmsh.model.occ.addSphere(cx, cy, cz, R)
        ox = oy = oz = 2.0 * R
    else:  # bbox
        ox, oy, oz = dx * pf, dy * pf, dz * pf
        outer_tag = gmsh.model.occ.addBox(
            cx - ox / 2, cy - oy / 2, cz - oz / 2, ox, oy, oz,
        )
    outer_dimtags = [(3, outer_tag)]

    # 3 — OCC fragment: conforming interface between magnetic body and airbox
    result, result_map = gmsh.model.occ.fragment(outer_dimtags, magnetic_tags)
    gmsh.model.occ.synchronize()

    if not result_map:
        raise RuntimeError(
            "OCC fragment returned an empty result_map — the magnetic body "
            "entities are likely not in the OCC kernel.  If the geometry was "
            "built from an STL file via the GEO kernel (classifySurfaces / "
            "createGeometry / geo.addVolume), use _add_airbox_geo() instead."
        )

    # 4 — identify magnetic vs air volumes via result_map
    #     result_map[0]  → children of outer_dimtags  (air + overlap)
    #     result_map[1:] → children of magnetic_tags  (the magnetic region)
    magnetic_vol_tags: list[int] = []
    for parent_idx in range(1, len(result_map)):
        for dim, tag in result_map[parent_idx]:
            if dim == 3 and tag not in magnetic_vol_tags:
                magnetic_vol_tags.append(tag)
    air_vol_tags: list[int] = []
    for dim, tag in result_map[0]:
        if dim == 3 and tag not in magnetic_vol_tags:
            air_vol_tags.append(tag)

    if not magnetic_vol_tags:
        raise RuntimeError(
            "airbox fragment produced no magnetic volumes — check geometry"
        )
    if not air_vol_tags:
        raise RuntimeError(
            "airbox fragment produced no air volumes — padding_factor too small?"
        )

    # 5 — physical groups → element_markers
    gmsh.model.addPhysicalGroup(3, magnetic_vol_tags, tag=1)
    gmsh.model.setPhysicalName(3, 1, "magnetic")
    gmsh.model.addPhysicalGroup(3, air_vol_tags, tag=2)
    gmsh.model.setPhysicalName(3, 2, "air")

    # 6 — boundary tags
    #     outer surfaces of air that are NOT the mag–air interface → Γ_out
    air_boundary = gmsh.model.getBoundary(
        [(3, t) for t in air_vol_tags], oriented=False,
    )
    mag_boundary = gmsh.model.getBoundary(
        [(3, t) for t in magnetic_vol_tags], oriented=False,
    )
    interface_tags = {abs(tag) for _, tag in mag_boundary}
    gamma_out = sorted({abs(tag) for _, tag in air_boundary} - interface_tags)
    interface_list = sorted(interface_tags)

    if gamma_out:
        gmsh.model.addPhysicalGroup(2, gamma_out, tag=airbox.boundary_marker)
        gmsh.model.setPhysicalName(2, airbox.boundary_marker, "Gamma_out")
    if interface_list:
        gmsh.model.addPhysicalGroup(2, interface_list, tag=10)
        gmsh.model.setPhysicalName(2, 10, "mag_air_interface")

    feature_field_ids = add_airbox_feature_fields(
        gmsh,
        airbox,
        air_volume_tags=air_vol_tags,
        body_surface_groups={"magnetic": interface_list},
        outer_surface_tags=gamma_out,
    )

    # 7 — mesh grading: fine at interface, coarse at outer boundary
    grading_field: int | None = None
    if airbox.grading_ratio > 1.0:
        h_outer = (
            airbox.maximum_element_size
            if airbox.maximum_element_size is not None
            else hmax * airbox.grading_ratio ** 4
        )
        h_inner = (
            airbox.minimum_element_size
            if airbox.minimum_element_size is not None
            else hmax
        )
        d_outer = _airbox_boundary_distance_from_bbox(
            object_bounds_min=(xmin, ymin, zmin),
            object_bounds_max=(xmax, ymax, zmax),
            airbox_bounds_min=(cx - ox / 2, cy - oy / 2, cz - oz / 2),
            airbox_bounds_max=(cx + ox / 2, cy + oy / 2, cz + oz / 2),
        )
        grading_field = _add_airbox_grading_field(
            gmsh,
            surface_tags=interface_list,
            h_inner=h_inner,
            h_outer=h_outer,
            grading_ratio=airbox.grading_ratio,
            grading_mode=airbox.grading_mode,
            dist_max=max(d_outer, hmax),
            object_bounds_min=(xmin, ymin, zmin),
            object_bounds_max=(xmax, ymax, zmax),
            airbox_bounds_min=(cx - ox / 2, cy - oy / 2, cz - oz / 2),
            airbox_bounds_max=(cx + ox / 2, cy + oy / 2, cz + oz / 2),
            airbox_shape=airbox.shape,
            airbox_center=(cx, cy, cz),
            object_radius=(
                _radius_from_center_to_bbox_corner(
                    (cx, cy, cz),
                    (xmin, ymin, zmin),
                    (xmax, ymax, zmax),
                )
                if airbox.shape == "sphere"
                else None
            ),
            airbox_radius=airbox_radius,
        )
    return _min_of_fields(
        gmsh,
        ([grading_field] if grading_field is not None else []) + feature_field_ids,
    )




def add_air_box(
    geometry: Geometry,
    hmax: float | None = None,
    factor: float = 3.0,
    grading: float = 0.3,
    order: int = 1,
    boundary_marker: int = 99,
    options: MeshOptions | None = None,
    maximum_element_size: float | None = None,
) -> MeshData:
    """Generate a tetrahedral mesh with an air-box surrounding the magnetic region.

    The magnetic volume gets ``element_marker=1``, the air region gets
    ``element_marker=0``.  Boundary faces on the outer air-box surface get
    ``boundary_marker`` (default 99) for Dirichlet/Robin BC application.

    The air-box extends ``factor`` times the magnetic bounding box in each
    direction (centered on the magnet centroid).  ``grading`` controls how
    much the mesh coarsens between the magnet surface and the outer boundary
    (0 = uniform, 1 = maximum grading).

    Args:
        geometry: Magnetic body geometry (Box, Cylinder, Sphere, etc.).
        maximum_element_size: Maximum element size on the magnetic body
            (SI metres). ``hmax`` is accepted as a compatibility alias.
        factor: Air-box size as a multiple of the magnetic bounding-box diagonal.
        grading: Mesh grading factor (0–1).  Higher = coarser air far from magnet.
        order: FE order (1 = linear P1, 2 = quadratic P2).
        boundary_marker: Marker assigned to outer air-box boundary faces.
        options: Advanced Gmsh meshing options.

    Returns:
        MeshData with both magnetic (marker=1) and air (marker=0) elements.
    """
    warnings.warn(
        "add_air_box() is deprecated; use FEM shared-domain meshing with "
        "AirboxOptions/universe mesh configuration instead.",
        DeprecationWarning,
        stacklevel=2,
    )
    if factor < 1.5:
        raise ValueError(f"air_box factor must be >= 1.5, got {factor}")
    if not 0.0 <= grading <= 1.0:
        raise ValueError(f"grading must be in [0, 1], got {grading}")
    resolved_hmax = maximum_element_size if maximum_element_size is not None else hmax
    if resolved_hmax is None:
        raise TypeError("add_air_box() requires maximum_element_size")
    hmax = float(resolved_hmax)

    opts = options or MeshOptions()
    gmsh = _import_gmsh()
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        _configure_gmsh_threads(gmsh)
        gmsh.model.add("fullmag_airbox")

        # ── Create magnetic volume via Gmsh OCC ──
        magnetic_tags = _create_occ_geometry(gmsh, geometry)
        if not magnetic_tags:
            raise RuntimeError("air-box generation failed: geometry produced no OCC volumes")
        gmsh.model.occ.synchronize()

        # Get bounding box of magnetic volume
        mins = np.array([math.inf, math.inf, math.inf], dtype=np.float64)
        maxs = np.array([-math.inf, -math.inf, -math.inf], dtype=np.float64)
        for dim, tag in magnetic_tags:
            if dim != 3:
                continue
            xmin, ymin, zmin, xmax, ymax, zmax = gmsh.model.occ.getBoundingBox(dim, tag)
            mins = np.minimum(mins, np.array([xmin, ymin, zmin], dtype=np.float64))
            maxs = np.maximum(maxs, np.array([xmax, ymax, zmax], dtype=np.float64))
        if not np.all(np.isfinite(mins)) or not np.all(np.isfinite(maxs)):
            raise RuntimeError("air-box generation failed: magnetic OCC bounds are not finite")
        xmin, ymin, zmin = float(mins[0]), float(mins[1]), float(mins[2])
        xmax, ymax, zmax = float(maxs[0]), float(maxs[1]), float(maxs[2])
        cx, cy, cz = (xmin + xmax) / 2, (ymin + ymax) / 2, (zmin + zmax) / 2
        dx, dy, dz = xmax - xmin, ymax - ymin, zmax - zmin
        diag = math.sqrt(dx * dx + dy * dy + dz * dz)

        # ── Create air-box as a larger box ──
        half = factor * diag / 2.0
        air_tag = gmsh.model.occ.addBox(
            cx - half, cy - half, cz - half,
            2 * half, 2 * half, 2 * half,
        )

        # ── Boolean cut: air = box - magnet, preserving both ──
        # Fragment produces non-overlapping volumes sharing interfaces
        _, result_map = gmsh.model.occ.fragment([(3, air_tag)], magnetic_tags)
        gmsh.model.occ.synchronize()

        # ── Identify which fragment is the magnet and which is air ──
        if not result_map:
            raise RuntimeError(
                "air-box generation failed: OCC fragment returned an empty result map"
            )
        mag_volumes: list[int] = []
        for parent_idx in range(1, len(result_map)):
            for dim, tag in result_map[parent_idx]:
                if dim == 3 and tag not in mag_volumes:
                    mag_volumes.append(tag)
        air_volumes: list[int] = []
        mag_set = set(mag_volumes)
        for dim, tag in result_map[0]:
            if dim == 3 and tag not in mag_set:
                air_volumes.append(tag)

        if not mag_volumes:
            raise RuntimeError(
                "air-box generation failed: could not identify magnetic volume after fragment"
            )
        if not air_volumes:
            raise RuntimeError(
                "air-box generation failed: could not identify air volume after fragment"
            )

        # ── Physical groups: magnetic=1, air=0 ──
        gmsh.model.addPhysicalGroup(3, mag_volumes, tag=1)
        gmsh.model.setPhysicalName(3, 1, "magnetic")
        gmsh.model.addPhysicalGroup(3, air_volumes, tag=2)
        gmsh.model.setPhysicalName(3, 2, "air")

        # ── Outer boundary: faces on the air-box exterior ──
        air_boundary = gmsh.model.getBoundary(
            [(3, tag) for tag in air_volumes],
            oriented=False,
        )
        mag_boundary = gmsh.model.getBoundary(
            [(3, tag) for tag in mag_volumes],
            oriented=False,
        )
        interface_tags = {abs(tag) for _, tag in mag_boundary}
        outer_faces = sorted({abs(tag) for _, tag in air_boundary} - interface_tags)
        if outer_faces:
            gmsh.model.addPhysicalGroup(2, outer_faces, tag=boundary_marker)
            gmsh.model.setPhysicalName(2, boundary_marker, "outer_boundary")

        # ── Mesh size: fine near magnet surface, coarser in air ──
        gmsh.option.setNumber("Mesh.MeshSizeMax", hmax * factor * (1.0 + 2.0 * grading))
        gmsh.option.setNumber("Mesh.MeshSizeMin", hmax * 0.1)

        # Size field: distance from magnetic surface + threshold
        mag_surfaces = sorted(interface_tags)

        f_dist = gmsh.model.mesh.field.add("Distance")
        gmsh.model.mesh.field.setNumbers(f_dist, "SurfacesList", mag_surfaces)

        f_thresh = gmsh.model.mesh.field.add("Threshold")
        gmsh.model.mesh.field.setNumber(f_thresh, "InField", f_dist)
        gmsh.model.mesh.field.setNumber(f_thresh, "SizeMin", hmax)
        gmsh.model.mesh.field.setNumber(f_thresh, "SizeMax", hmax * factor * (1.0 + 2.0 * grading))
        gmsh.model.mesh.field.setNumber(f_thresh, "DistMin", 0.0)
        gmsh.model.mesh.field.setNumber(f_thresh, "DistMax", half * grading + hmax)

        f_min = gmsh.model.mesh.field.add("Min")
        gmsh.model.mesh.field.setNumbers(f_min, "FieldsList", [f_thresh])
        gmsh.model.mesh.field.setAsBackgroundMesh(f_min)

        gmsh.option.setNumber("Mesh.MeshSizeExtendFromBoundary", 0)
        gmsh.option.setNumber("Mesh.MeshSizeFromPoints", 0)
        gmsh.option.setNumber("Mesh.MeshSizeFromCurvature", 0)
        gmsh.option.setNumber("Mesh.Algorithm3D", opts.algorithm_3d)

        if order > 1:
            gmsh.option.setNumber("Mesh.ElementOrder", order)

        # ── Generate ──
        emit_progress("Gmsh: generating air-box 3D mesh")
        with _GmshProgressLogger(gmsh):
            gmsh.model.mesh.generate(3)
        quality, _pdq = _extract_quality_metrics(gmsh, opts) if opts.compute_quality else (None, None)

        # ── Extract mesh data ──
        mesh = _extract_airbox_mesh_data(gmsh, mag_volumes, air_volumes, boundary_marker, quality, per_domain_quality=_pdq)
        emit_progress(
            f"Gmsh: air-box mesh ready — {mesh.n_nodes} nodes, {mesh.n_elements} elements "
            f"(magnetic: {int((mesh.element_markers == 1).sum())}, "
            f"air: {int((mesh.element_markers == 0).sum())})"
        )
        return mesh
    finally:
        gmsh.finalize()


def _create_occ_geometry(gmsh: Any, geometry: Geometry) -> list[tuple[int, int]]:
    """Create OCC entities from a fullmag ``Geometry`` tree.

    Returns a list of OCC ``(dim, tag)`` tuples for downstream boolean ops.
    """
    if isinstance(geometry, Box):
        sx, sy, sz = geometry.size
        tag = gmsh.model.occ.addBox(-sx / 2, -sy / 2, -sz / 2, sx, sy, sz)
        return [(3, tag)]
    if isinstance(geometry, Cylinder):
        axis = geometry.axis
        base = tuple(-0.5 * geometry.height * component for component in axis)
        direction = tuple(geometry.height * component for component in axis)
        tag = gmsh.model.occ.addCylinder(
            base[0], base[1], base[2],
            direction[0], direction[1], direction[2], geometry.radius
        )
        return [(3, tag)]
    if isinstance(geometry, Cone):
        axis = geometry.axis
        base = tuple(-0.5 * geometry.height * component for component in axis)
        direction = tuple(geometry.height * component for component in axis)
        tag = gmsh.model.occ.addCone(
            base[0], base[1], base[2],
            direction[0], direction[1], direction[2],
            geometry.radius_bottom,
            geometry.radius_top,
        )
        return [(3, tag)]
    if isinstance(geometry, Ellipsoid):
        tag = gmsh.model.occ.addSphere(0, 0, 0, 1.0)
        rx, ry, rz = geometry.rx, geometry.ry, geometry.rz
        gmsh.model.occ.dilate([(3, tag)], 0, 0, 0, rx, ry, rz)
        return [(3, tag)]
    if isinstance(geometry, Ellipse):
        rmax = max(geometry.rx, geometry.ry)
        tag = gmsh.model.occ.addCylinder(
            0.0,
            0.0,
            -geometry.height / 2.0,
            0.0,
            0.0,
            geometry.height,
            rmax,
        )
        gmsh.model.occ.dilate(
            [(3, tag)],
            0.0,
            0.0,
            0.0,
            geometry.rx / rmax,
            geometry.ry / rmax,
            1.0,
        )
        return [(3, tag)]
    if isinstance(geometry, ArchWaveguide):
        return add_arch_waveguide_to_occ(gmsh, geometry)
    if isinstance(geometry, Difference):
        base_tags = _create_occ_geometry(gmsh, geometry.base)
        tool_tags = _create_occ_geometry(gmsh, geometry.tool)
        result, _ = gmsh.model.occ.cut(base_tags, tool_tags)
        return list(result)
    if isinstance(geometry, Union):
        a_tags = _create_occ_geometry(gmsh, geometry.a)
        b_tags = _create_occ_geometry(gmsh, geometry.b)
        result, _ = gmsh.model.occ.fuse(a_tags, b_tags)
        return list(result)
    if isinstance(geometry, Intersection):
        a_tags = _create_occ_geometry(gmsh, geometry.a)
        b_tags = _create_occ_geometry(gmsh, geometry.b)
        result, _ = gmsh.model.occ.intersect(a_tags, b_tags)
        return list(result)
    if isinstance(geometry, Translate):
        inner_tags = _create_occ_geometry(gmsh, geometry.geometry)
        ox, oy, oz = geometry.offset
        gmsh.model.occ.translate(inner_tags, ox, oy, oz)
        return inner_tags
    if isinstance(geometry, ImportedGeometry):
        source = Path(geometry.source)
        suffix = source.suffix.lower()
        if suffix not in {".step", ".stp", ".iges", ".igs", ".brep"}:
            raise TypeError(
                f"add_air_box only supports CAD ImportedGeometry sources in OCC "
                f"(STEP/IGES/BREP), got '{source.name}'"
            )
        tags = list(gmsh.model.occ.importShapes(str(source)))
        if isinstance(geometry.scale, (int, float)):
            sx = sy = sz = float(geometry.scale)
        else:
            sx, sy, sz = (float(component) for component in geometry.scale)
        if not (math.isclose(sx, 1.0) and math.isclose(sy, 1.0) and math.isclose(sz, 1.0)):
            gmsh.model.occ.dilate(tags, 0.0, 0.0, 0.0, sx, sy, sz)
        return tags
    raise TypeError(f"add_air_box does not yet support {type(geometry).__name__} geometry")


def _extract_airbox_mesh_data(
    gmsh: Any,
    mag_volumes: list[int],
    air_volumes: list[int],
    boundary_marker: int,
    quality: MeshQualityReport | None,
    per_domain_quality: dict[int, MeshQualityReport] | None = None,
) -> MeshData:
    """Extract mesh data with correct element markers from an air-box mesh.

    magnetic volumes → element_marker=1, air volumes → element_marker=0.
    """
    # Get all nodes
    node_tags, node_coords, _ = gmsh.model.mesh.getNodes()
    n_gmsh_nodes = len(node_tags)
    # Build tag→index mapping
    tag_to_idx: dict[int, int] = {}
    max_tag = int(node_tags.max()) if n_gmsh_nodes > 0 else 0
    coords_3d = node_coords.reshape(-1, 3)
    # Renumber into contiguous array
    reindex = np.full(max_tag + 1, -1, dtype=np.int32)
    for i, tag in enumerate(node_tags):
        reindex[int(tag)] = i

    nodes = coords_3d.copy()

    # Collect elements with markers
    all_elements: list[np.ndarray] = []
    all_markers: list[np.ndarray] = []

    mag_set = set(mag_volumes)
    for dim, vol_tag in gmsh.model.getEntities(3):
        elem_types, elem_tags, elem_node_tags = gmsh.model.mesh.getElements(dim, vol_tag)
        for et, etags, enodes in zip(elem_types, elem_tags, elem_node_tags):
            props = gmsh.model.mesh.getElementProperties(et)
            if props[0] != "Tetrahedron":
                continue
            n_per = props[3]
            if n_per < 4:
                continue
            node_array = np.array(enodes, dtype=np.int64).reshape(-1, n_per)
            # Take first 4 nodes (linear P1 corners)
            tets = node_array[:, :4]
            n_tets = tets.shape[0]
            marker = 1 if vol_tag in mag_set else 0
            reindexed = reindex[tets.ravel()].reshape(-1, 4)
            all_elements.append(reindexed)
            all_markers.append(np.full(n_tets, marker, dtype=np.uint32))

    if not all_elements:
        raise RuntimeError("air-box mesh generation produced zero tetrahedra")

    elements = np.concatenate(all_elements, axis=0)
    element_markers = np.concatenate(all_markers, axis=0)

    # Collect boundary faces
    all_bnd_faces: list[np.ndarray] = []
    all_bnd_markers: list[np.ndarray] = []
    for dim, surf_tag in gmsh.model.getEntities(2):
        elem_types, elem_tags, elem_node_tags = gmsh.model.mesh.getElements(dim, surf_tag)
        for et, etags, enodes in zip(elem_types, elem_tags, elem_node_tags):
            props = gmsh.model.mesh.getElementProperties(et)
            if props[0] != "Triangle":
                continue
            n_per = props[3]
            node_array = np.array(enodes, dtype=np.int64).reshape(-1, n_per)
            tris = node_array[:, :3]
            n_tris = tris.shape[0]
            reindexed = reindex[tris.ravel()].reshape(-1, 3)
            all_bnd_faces.append(reindexed)
            # Check if this surface belongs to the outer boundary physical group
            phys_groups = gmsh.model.getPhysicalGroupsForEntity(2, surf_tag)
            bm = boundary_marker if boundary_marker in phys_groups else 1
            all_bnd_markers.append(np.full(n_tris, bm, dtype=np.uint32))

    if all_bnd_faces:
        boundary_faces = np.concatenate(all_bnd_faces, axis=0)
        boundary_markers_arr = np.concatenate(all_bnd_markers, axis=0)
    else:
        boundary_faces = np.zeros((0, 3), dtype=np.int32)
        boundary_markers_arr = np.zeros(0, dtype=np.uint32)

    return MeshData.from_legacy_tet4(
        nodes=nodes,
        elements=elements,
        element_markers=element_markers,
        boundary_faces=boundary_faces,
        boundary_markers=boundary_markers_arr,
        quality=quality,
        per_domain_quality=per_domain_quality,
    )


def _tie_pair_canonical_map(tie_pairs: Sequence[tuple[int, int]] | None) -> dict[int, int]:
    """Return union-find minimum-index representative map for coincident tie pairs."""
    if not tie_pairs:
        return {}
    parent: dict[int, int] = {}

    def find_root(node: int) -> int:
        cur = node
        while parent[cur] != cur:
            parent[cur] = parent[parent[cur]]
            cur = parent[cur]
        return cur

    for raw_a, raw_b in tie_pairs:
        a = int(raw_a)
        b = int(raw_b)
        parent.setdefault(a, a)
        parent.setdefault(b, b)
        ra = find_root(a)
        rb = find_root(b)
        if ra != rb:
            lo, hi = (ra, rb) if ra < rb else (rb, ra)
            parent[hi] = lo
    return {node: find_root(node) for node in parent}


def _add_conforming_frustum_stack_airbox_gmsh(
    *,
    pillar_nodes: np.ndarray,
    pillar_bottom_cap_tris: np.ndarray,
    pillar_top_cap_tris: np.ndarray,
    pillar_lateral_quads: np.ndarray,
    airbox: AirboxOptions,
    hmax: float,
    tetrahedral_algorithm_3d: int = 1,
    optimizer: str | None = None,
    optimizer_iterations: int = 0,
    tie_pairs: Sequence[tuple[int, int]] | None = None,
) -> dict[str, Any]:
    """Wrap a swept frustum/cylinder pillar with conforming pyramid5 + tet4 airbox.

    Preserves all ``pillar_nodes`` indices ``0..len(pillar_nodes)-1`` verbatim so
    magnetic/spacer cells and named interface facet indices never shift.  Each
    lateral ``quad4`` wall facet is capped by one positively oriented ``pyramid5``
    cell (``transition_air``, marker 0), producing a watertight ``tri3``-only
    outer shell that Gmsh meshes into conforming ``tet4`` far-air cells.
    """
    require_no_airbox_feature_refinement(airbox, route="conforming swept frustum stack")
    if str(airbox.shape).strip().lower() != "bbox":
        raise ValueError("swept frustum stack airbox supports only a bbox airbox")
    if tetrahedral_algorithm_3d not in (1, 10):
        raise ValueError("swept frustum stack airbox tetrahedral_algorithm_3d must be 1 or 10")
    if optimizer is not None and optimizer != "Gmsh":
        raise ValueError("swept frustum stack airbox optimizer must be None or 'Gmsh'")

    nodes_arr = np.asarray(pillar_nodes, dtype=np.float64)
    bot_tris = np.asarray(pillar_bottom_cap_tris, dtype=np.int32).reshape((-1, 3))
    top_tris = np.asarray(pillar_top_cap_tris, dtype=np.int32).reshape((-1, 3))
    lat_quads = np.asarray(pillar_lateral_quads, dtype=np.int32).reshape((-1, 4))
    tie_canon = _tie_pair_canonical_map(tie_pairs)
    if tie_canon:
        bot_tris = np.asarray(
            [[tie_canon.get(int(v), int(v)) for v in tri] for tri in bot_tris.tolist()],
            dtype=np.int32,
        ).reshape((-1, 3))
        top_tris = np.asarray(
            [[tie_canon.get(int(v), int(v)) for v in tri] for tri in top_tris.tolist()],
            dtype=np.int32,
        ).reshape((-1, 3))
        lat_quads = np.asarray(
            [[tie_canon.get(int(v), int(v)) for v in quad] for quad in lat_quads.tolist()],
            dtype=np.int32,
        ).reshape((-1, 4))
    if len(nodes_arr) == 0 or len(bot_tris) == 0 or len(top_tris) == 0 or len(lat_quads) == 0:
        raise ValueError("swept frustum stack airbox requires non-empty pillar surface mesh")

    body_min = np.min(nodes_arr, axis=0)
    body_max = np.max(nodes_arr, axis=0)
    body_size = body_max - body_min
    body_center = 0.5 * (body_min + body_max)
    if airbox.size is None:
        if not math.isfinite(float(airbox.padding_factor)) or float(airbox.padding_factor) <= 1.0:
            raise ValueError("swept frustum stack airbox padding_factor must be > 1")
        outer_size = body_size * float(airbox.padding_factor)
    else:
        outer_size = np.asarray(airbox.size, dtype=np.float64)
    center = (
        body_center
        if airbox.center is None
        else np.asarray(airbox.center, dtype=np.float64)
    )
    if (
        outer_size.shape != (3,)
        or center.shape != (3,)
        or not np.all(np.isfinite(outer_size))
        or not np.all(np.isfinite(center))
        or np.any(outer_size <= 0.0)
    ):
        raise ValueError("swept frustum stack airbox size/center must be finite positive 3-vectors")
    air_min = center - 0.5 * outer_size
    air_max = center + 0.5 * outer_size
    containment_tol = np.finfo(np.float64).eps * max(1.0, float(np.max(outer_size)))
    if np.any(body_min <= air_min + containment_tol) or np.any(body_max >= air_max - containment_tol):
        raise ValueError("swept frustum stack airbox must strictly contain the pillar")

    radial_clearance = float(
        min(
            body_min[0] - air_min[0],
            air_max[0] - body_max[0],
            body_min[1] - air_min[1],
            air_max[1] - body_max[1],
        )
    )
    if not math.isfinite(radial_clearance) or radial_clearance <= 0.0:
        raise ValueError("swept frustum stack airbox requires positive lateral clearance")

    # Build a conformal splayed transition collar (1 pyramid5 + 4 tet4 per
    # lateral slab quad, zero extra Steiner nodes) so thin-film 1-4 nm spacer
    # quads transition cleanly into ~O(h_inner) tri3 faces with high scaled Jacobian.
    def _normalize_slab_quad(quad: list[int]) -> tuple[int, int, int, int]:
        v0, v1, v2, v3 = (int(quad[0]), int(quad[1]), int(quad[2]), int(quad[3]))
        pts = nodes_arr[[v0, v1, v2, v3]]
        c_q = np.mean(pts, axis=0)
        n_q = np.cross(pts[1] - pts[0], pts[3] - pts[0]) + np.cross(pts[2] - pts[1], pts[0] - pts[1])
        norm_len = float(np.linalg.norm(n_q))
        if not math.isfinite(norm_len) or norm_len <= 0.0:
            raise ValueError("degenerate lateral quad on swept frustum stack")
        rad = np.array([c_q[0] - body_center[0], c_q[1] - body_center[1], 0.0], dtype=np.float64)
        if float(np.dot(n_q, rad)) < 0.0:
            v0, v1, v2, v3 = v0, v3, v2, v1
        cyc = [v0, v1, v2, v3]
        for rot in range(4):
            ca, cb, cc, cd = cyc[rot], cyc[(rot + 1) % 4], cyc[(rot + 2) % 4], cyc[(rot + 3) % 4]
            if (
                max(nodes_arr[ca, 2], nodes_arr[cb, 2]) + 1.0e-13
                < min(nodes_arr[cc, 2], nodes_arr[cd, 2])
            ):
                # Ensure (ca -> cb) runs CCW radially so (cb-ca) x (cd-ca) points outward.
                n_check = np.cross(nodes_arr[cb] - nodes_arr[ca], nodes_arr[cd] - nodes_arr[ca])
                if float(np.dot(n_check, rad)) < 0.0:
                    return cb, ca, cd, cc
                return ca, cb, cc, cd
        raise ValueError("lateral quad is not partitioned into bottom/top z edges")

    def _det3_tet(nlist: list[np.ndarray], tet: tuple[int, int, int, int]) -> float:
        p0, p1, p2, p3 = nlist[tet[0]], nlist[tet[1]], nlist[tet[2]], nlist[tet[3]]
        return float(np.linalg.det(np.stack((p1 - p0, p2 - p0, p3 - p0), axis=1)))

    def _det_pyr(nlist: list[np.ndarray], pyr: tuple[int, int, int, int, int]) -> float:
        # Match _cell_jacobian_determinants_batch orientation at pyramid center:
        # (p1 - p0) x (p3 - p0) . (apex - base_center) > 0.
        p0, p1, p2, p3, apex = nlist[pyr[0]], nlist[pyr[1]], nlist[pyr[2]], nlist[pyr[3]], nlist[pyr[4]]
        base_c = 0.25 * (p0 + p1 + p2 + p3)
        n_b = np.cross(p1 - p0, p3 - p0) + np.cross(p2 - p1, p0 - p1)
        return float(np.dot(n_b, apex - base_c))

    slabs_by_z: dict[tuple[float, float], list[tuple[int, int, int, int]]] = {}
    for q_raw in lat_quads.tolist():
        cq = _normalize_slab_quad(q_raw)
        z_lo = round(float(0.5 * (nodes_arr[cq[0], 2] + nodes_arr[cq[1], 2])), 13)
        z_hi = round(float(0.5 * (nodes_arr[cq[2], 2] + nodes_arr[cq[3], 2])), 13)
        slabs_by_z.setdefault((z_lo, z_hi), []).append(cq)

    sorted_slab_keys = sorted(slabs_by_z.keys())
    if not sorted_slab_keys:
        raise ValueError("swept frustum stack has no lateral quads")
    n_slabs = len(sorted_slab_keys)
    n_sectors = len(slabs_by_z[sorted_slab_keys[0]])
    if n_sectors < 3 or any(len(slabs_by_z[k]) != n_sectors for k in sorted_slab_keys):
        raise ValueError(
            "swept frustum stack conforming airbox requires uniform sector count across all slabs"
        )

    ordered_slabs: list[list[tuple[int, int, int, int]]] = []
    for s_idx, skey in enumerate(sorted_slab_keys):
        quads_s = slabs_by_z[skey]
        by_a = {q[0]: q for q in quads_s}
        if len(by_a) != n_sectors:
            raise ValueError(
                "swept frustum stack conforming airbox requires closed single-ring lateral wall (use body-only for split slits)"
            )
        start_a = min(by_a.keys()) if s_idx == 0 else ordered_slabs[s_idx - 1][0][3]
        if start_a not in by_a:
            raise ValueError(
                "swept frustum stack conforming airbox requires conformal slab-to-slab perimeter vertices (use body-only for split slits)"
            )
        ring_q: list[tuple[int, int, int, int]] = []
        cur = start_a
        for _ in range(n_sectors):
            q = by_a[cur]
            ring_q.append(q)
            cur = q[1]
        if cur != start_a or len(ring_q) != n_sectors:
            raise ValueError("swept frustum stack lateral perimeter ring failed closure")
        if s_idx > 0:
            prev_q = ordered_slabs[s_idx - 1]
            for it, (pq, cq) in enumerate(zip(prev_q, ring_q, strict=True)):
                if cq[0] != pq[3] or cq[1] != pq[2]:
                    raise ValueError(
                        f"swept frustum stack lateral perimeter mismatch at slab {s_idx} sector {it}"
                    )
        ordered_slabs.append(ring_q)

    inner_rings: list[list[int]] = [[q[0] for q in ordered_slabs[0]]]
    for ring_q in ordered_slabs:
        inner_rings.append([q[3] for q in ring_q])

    center_xy = body_center[:2]
    perim_edge_lengths = [
        float(np.linalg.norm(nodes_arr[q[1]] - nodes_arr[q[0]]))
        for ring_q in ordered_slabs
        for q in ring_q
    ]
    mean_w = float(np.mean(perim_edge_lengths))
    ring_radii = [
        float(np.mean(np.linalg.norm(nodes_arr[ring, :2] - center_xy[np.newaxis, :], axis=1)))
        for ring in inner_rings
    ]
    ring_z = [float(np.mean(nodes_arr[ring, 2])) for ring in inner_rings]
    r_pillar_max = max(ring_radii)
    dr_collar = min(0.75 * mean_w, 0.45 * radial_clearance)
    r_mid = r_pillar_max + dr_collar

    use_bottom_apex = bool(ring_radii[-1] > ring_radii[0] + 1.0e-15)
    z_clear_lo = float(body_min[2] - air_min[2])
    z_clear_hi = float(air_max[2] - body_max[2])
    pillar_height = float(body_max[2] - body_min[2])
    desired_dz = 0.65 * mean_w
    desired_total_h = max(pillar_height, float(n_slabs) * desired_dz)
    extra_total = max(0.0, desired_total_h - pillar_height)
    taper_ratio = abs(ring_radii[0] - ring_radii[-1]) / max(pillar_height, 1.0e-18)
    if ring_radii[0] > ring_radii[-1] + 1.0e-15:
        lo_frac = 0.15 if taper_ratio > 0.25 else 0.35
    elif ring_radii[-1] > ring_radii[0] + 1.0e-15:
        lo_frac = 0.85 if taper_ratio > 0.25 else 0.65
    else:
        lo_frac = 0.50
    hi_frac = 1.0 - lo_frac
    z_outer_min = float(body_min[2]) - min(lo_frac * extra_total, 0.55 * z_clear_lo)
    z_outer_max = float(body_max[2]) + min(hi_frac * extra_total, 0.65 * z_clear_hi)
    z_outer = np.linspace(z_outer_min, z_outer_max, n_slabs + 1, dtype=np.float64)

    for _ in range(3):
        max_deficit = 0.0
        for s in range(n_slabs):
            if not use_bottom_apex:
                dr_s = ring_radii[s] - ring_radii[s + 1]
                if dr_s > 0.0:
                    dz_s = ring_z[s + 1] - ring_z[s]
                    n_norm = math.hypot(dz_s, dr_s)
                    req_z = ring_z[s + 1] + (
                        0.20 * dr_collar * n_norm - (r_mid - ring_radii[s + 1]) * dz_s
                    ) / dr_s
                    max_deficit = max(max_deficit, req_z - float(z_outer[s + 1]))
            else:
                dr_s = ring_radii[s + 1] - ring_radii[s]
                if dr_s > 0.0:
                    dz_s = ring_z[s + 1] - ring_z[s]
                    n_norm = math.hypot(dz_s, dr_s)
                    req_z = ring_z[s] - (
                        0.20 * dr_collar * n_norm - (r_mid - ring_radii[s]) * dz_s
                    ) / dr_s
                    max_deficit = max(max_deficit, float(z_outer[s]) - req_z)
        if max_deficit <= 0.0:
            break
        if not use_bottom_apex:
            z_outer_min = min(float(body_min[2]), z_outer_min + max_deficit)
            z_outer_max = min(float(body_max[2]) + 0.70 * z_clear_hi, z_outer_max + max_deficit)
        else:
            z_outer_max = max(float(body_max[2]), z_outer_max - max_deficit)
            z_outer_min = max(float(body_min[2]) - 0.70 * z_clear_lo, z_outer_min - max_deficit)
        z_outer = np.linspace(z_outer_min, z_outer_max, n_slabs + 1, dtype=np.float64)

    # Use the deepest outward radial extent as the transition shell thickness.
    transition_shell_thickness_m = float(
        max(dr_collar, float(body_min[2]) - z_outer_min, z_outer_max - float(body_max[2]))
    )

    extra_collar_nodes: list[np.ndarray] = []
    n_pillar_nodes = len(nodes_arr)
    outer_rings: list[list[int]] = []
    for s in range(n_slabs + 1):
        ring_ids: list[int] = []
        for nid in inner_rings[s]:
            d_xy = nodes_arr[nid, :2] - center_xy
            d_len = float(np.linalg.norm(d_xy))
            if d_len <= 1.0e-18:
                raise ValueError("degenerate perimeter radius in swept frustum collar")
            p_xy = center_xy + r_mid * (d_xy / d_len)
            outer_id = n_pillar_nodes + len(extra_collar_nodes)
            extra_collar_nodes.append(np.array([p_xy[0], p_xy[1], float(z_outer[s])], dtype=np.float64))
            ring_ids.append(outer_id)
        outer_rings.append(ring_ids)

    collar_nodes_view: list[np.ndarray] = [nodes_arr[i] for i in range(n_pillar_nodes)] + extra_collar_nodes
    pyramid_cells_list: list[tuple[int, int, int, int, int]] = []
    transition_tet_cells_list: list[tuple[int, int, int, int]] = []
    collar_outer_tris: list[tuple[int, int, int]] = []

    def _append_shell_tri(tri: tuple[int, int, int], interior_ref_id: int) -> None:
        p_a, p_b, p_c = (
            collar_nodes_view[tri[0]],
            collar_nodes_view[tri[1]],
            collar_nodes_view[tri[2]],
        )
        n_f = np.cross(p_b - p_a, p_c - p_a)
        if float(np.dot(n_f, collar_nodes_view[interior_ref_id] - p_a)) > 0.0:
            collar_outer_tris.append((tri[0], tri[2], tri[1]))
        else:
            collar_outer_tris.append(tri)

    for s in range(n_slabs):
        for it in range(n_sectors):
            itn = (it + 1) % n_sectors
            a, b, c, d = ordered_slabs[s][it]
            ap = outer_rings[s][it]
            bp = outer_rings[s][itn]
            cp = outer_rings[s + 1][itn]
            dp = outer_rings[s + 1][it]

            if use_bottom_apex:
                pyr_apex = bp
                tet_candidates = (
                    (d, c, cp, bp),
                    (d, cp, dp, bp),
                    (d, ap, a, bp),
                    (d, dp, ap, bp),
                )
                outer_shell = (((ap, bp, dp), d), ((bp, cp, dp), d))
                bottom_shell = (((a, b, bp), d), ((a, bp, ap), d))
                top_shell = (((d, c, cp), bp), ((d, cp, dp), bp))
            else:
                pyr_apex = cp
                tet_candidates = (
                    (a, bp, b, cp),
                    (a, ap, bp, cp),
                    (a, d, dp, cp),
                    (a, dp, ap, cp),
                )
                outer_shell = (((ap, bp, cp), a), ((ap, cp, dp), a))
                bottom_shell = (((a, b, bp), cp), ((a, bp, ap), cp))
                top_shell = (((d, c, cp), a), ((d, cp, dp), a))

            pyr = (a, b, c, d, pyr_apex)
            if (
                _det_pyr(collar_nodes_view, pyr) <= 0.0
                or _det3_tet(collar_nodes_view, (a, b, c, pyr_apex)) <= 0.0
                or _det3_tet(collar_nodes_view, (a, c, d, pyr_apex)) <= 0.0
            ):
                raise RuntimeError("degenerate or inverted transition pyramid5 in frustum collar")
            pyramid_cells_list.append(pyr)

            for tet in tet_candidates:
                if _det3_tet(collar_nodes_view, tet) <= 0.0:
                    raise RuntimeError("degenerate or inverted transition tet4 in frustum collar")
                transition_tet_cells_list.append(tet)

            for tri, ref_id in outer_shell:
                _append_shell_tri(tri, ref_id)
            if s == 0:
                for tri, ref_id in bottom_shell:
                    _append_shell_tri(tri, ref_id)
            if s == n_slabs - 1:
                for tri, ref_id in top_shell:
                    _append_shell_tri(tri, ref_id)

    base_nodes = np.vstack([nodes_arr, np.asarray(extra_collar_nodes, dtype=np.float64)])
    pyramid_cells = np.asarray(pyramid_cells_list, dtype=np.int32)
    transition_tet_cells = np.asarray(transition_tet_cells_list, dtype=np.int32)

    # Assemble the watertight tri3 inner shell (bottom cap + top cap + collar outer surface).
    shell_tris_list: list[tuple[int, int, int]] = []
    for tri in bot_tris.tolist():
        a, b, c = int(tri[0]), int(tri[1]), int(tri[2])
        n_vec = np.cross(base_nodes[b] - base_nodes[a], base_nodes[c] - base_nodes[a])
        # Outward normal of bottom cap points along -z.
        shell_tris_list.append((a, b, c) if float(n_vec[2]) < 0.0 else (a, c, b))
    for tri in top_tris.tolist():
        a, b, c = int(tri[0]), int(tri[1]), int(tri[2])
        n_vec = np.cross(base_nodes[b] - base_nodes[a], base_nodes[c] - base_nodes[a])
        # Outward normal of top cap points along +z.
        shell_tris_list.append((a, b, c) if float(n_vec[2]) > 0.0 else (a, c, b))
    shell_tris_list.extend(collar_outer_tris)
    shell_tris = np.asarray(shell_tris_list, dtype=np.int32)

    # Verify watertight closed 2-manifold before passing to Gmsh.
    edge_counts: dict[tuple[int, int], int] = {}
    for a, b, c in shell_tris_list:
        for u, v in ((a, b), (b, c), (c, a)):
            key = (u, v) if u < v else (v, u)
            edge_counts[key] = edge_counts.get(key, 0) + 1
    bad_edges = sum(1 for count in edge_counts.values() if count != 2)
    if bad_edges > 0:
        raise ValueError(
            "swept frustum stack conforming airbox requires a watertight closed outer shell "
            f"(found {bad_edges} non-manifold/open shell edges; use body-only for split slits)"
        )

    h_outer = (
        float(airbox.maximum_element_size)
        if airbox.maximum_element_size is not None
        else min(
            float(hmax) * max(float(airbox.grading_ratio) ** 4, 1.0),
            0.40 * float(np.min(outer_size)),
        )
    )
    h_inner = (
        float(airbox.minimum_element_size)
        if airbox.minimum_element_size is not None
        else float(hmax)
    )
    if not math.isfinite(h_outer) or h_outer <= 0.0 or not math.isfinite(h_inner) or h_inner <= 0.0:
        raise ValueError("swept frustum stack airbox element sizes must be finite and positive")

    scale = 1.0e6
    gmsh = _import_gmsh()
    gmsh_version = str(getattr(gmsh, "__version__", "unknown"))
    if gmsh_version != _MIXED_SHARED_GMSH_VERSION:
        raise RuntimeError(
            f"swept frustum stack airbox requires Gmsh {_MIXED_SHARED_GMSH_VERSION}; detected {gmsh_version}"
        )
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        effective_threads = _configure_gmsh_threads(gmsh, requested_threads=1, honor_environment=False)
        if effective_threads != 1:
            raise RuntimeError("swept frustum stack airbox requires one effective Gmsh thread")
        gmsh.model.add("fullmag_swept_frustum_stack_airbox_v3")

        shell_node_ids = np.unique(shell_tris.reshape(-1)).astype(np.int64)
        node_to_gmsh_tag = {int(nid): idx + 1 for idx, nid in enumerate(shell_node_ids.tolist())}
        inner_surf = 1000
        gmsh.model.addDiscreteEntity(2, inner_surf)
        gmsh.model.mesh.addNodes(
            2,
            inner_surf,
            list(range(1, len(shell_node_ids) + 1)),
            (base_nodes[shell_node_ids] * scale).ravel().tolist(),
        )
        mapped_tris = np.vectorize(node_to_gmsh_tag.__getitem__, otypes=[np.int64])(shell_tris)
        gmsh.model.mesh.addElementsByType(
            inner_surf,
            2,
            list(range(1, len(shell_tris) + 1)),
            mapped_tris.ravel().tolist(),
        )

        outer_surfaces, outer_loop = _add_geo_box_surface_loop(
            gmsh,
            bounds_min=air_min * scale,
            bounds_max=air_max * scale,
            mesh_size=h_outer * scale,
        )
        inner_loop = gmsh.model.geo.addSurfaceLoop([inner_surf])
        far_air_vol = gmsh.model.geo.addVolume([outer_loop, inner_loop])
        gmsh.model.geo.synchronize()

        if float(airbox.grading_ratio) > 1.0:
            grading_field = _add_airbox_grading_field(
                gmsh,
                surface_tags=[inner_surf],
                h_inner=h_inner * scale,
                h_outer=h_outer * scale,
                grading_ratio=float(airbox.grading_ratio),
                grading_mode=str(airbox.grading_mode),
                dist_max=max(float(np.min(0.5 * (outer_size - body_size))) * scale, h_inner * scale),
                object_bounds_min=tuple(float(v * scale) for v in body_min),
                object_bounds_max=tuple(float(v * scale) for v in body_max),
                airbox_bounds_min=tuple(float(v * scale) for v in air_min),
                airbox_bounds_max=tuple(float(v * scale) for v in air_max),
                airbox_shape="bbox",
                air_volume_tags=[far_air_vol],
            )
            if grading_field is not None:
                gmsh.model.mesh.field.setAsBackgroundMesh(grading_field)
        gmsh.option.setNumber("Mesh.MeshSizeMax", h_outer * scale)
        gmsh.option.setNumber("Mesh.MeshSizeExtendFromBoundary", 0)
        gmsh.option.setNumber("Mesh.Algorithm", 6)
        gmsh.option.setNumber("Mesh.Algorithm3D", int(tetrahedral_algorithm_3d))
        gmsh.option.setNumber("Mesh.RandomFactor", 0.0)
        gmsh.option.setNumber("Mesh.ElementOrder", 1)

        with _GmshProgressLogger(gmsh):
            gmsh.model.mesh.generate(3)
        if optimizer == "Gmsh" and optimizer_iterations > 0:
            gmsh.model.mesh.optimize("Gmsh", niter=int(optimizer_iterations))

        # Gmsh 3D meshing renumbers node tags sequentially, so rebuild the inner-shell
        # tag map from post-mesh discrete-surface nodes while preserving base_nodes.
        inner_tags_post, inner_coords_post, _ = gmsh.model.mesh.getNodes(2, inner_surf)
        if len(inner_tags_post) != len(shell_node_ids):
            raise RuntimeError(
                f"swept frustum stack airbox inner shell node count mismatch: expected {len(shell_node_ids)}, got {len(inner_tags_post)}"
            )
        post_xyz = np.asarray(inner_coords_post, dtype=np.float64).reshape((-1, 3)) / scale
        expected_xyz = base_nodes[shell_node_ids]
        shell_tol = 1.0e-12 * max(float(np.max(outer_size)), 1.0e-12)
        if np.all(np.linalg.norm(post_xyz - expected_xyz, axis=1) <= shell_tol):
            post_shell_tag_to_node = {
                int(tag_raw): int(nid)
                for tag_raw, nid in zip(inner_tags_post, shell_node_ids.tolist(), strict=True)
            }
        else:
            from scipy.spatial import cKDTree

            dists, idxs = cKDTree(expected_xyz).query(post_xyz, k=1)
            if float(np.max(dists)) > shell_tol or len(set(idxs.tolist())) != len(shell_node_ids):
                raise RuntimeError(
                    "swept frustum stack airbox inner shell nodes shifted or lost bijection after 3D meshing"
                )
            post_shell_tag_to_node = {
                int(tag_raw): int(shell_node_ids[int(idx)])
                for tag_raw, idx in zip(inner_tags_post, idxs.tolist(), strict=True)
            }

        # Merge new far-air nodes while preserving base_nodes[0..len(base_nodes)-1] verbatim.
        all_gmsh_tags, all_gmsh_coords, _ = gmsh.model.mesh.getNodes()
        coords_3d = np.asarray(all_gmsh_coords, dtype=np.float64).reshape((-1, 3)) / scale
        merged_nodes_list: list[np.ndarray] = [base_nodes]
        extra_coords: list[np.ndarray] = []
        full_tag_map = dict(post_shell_tag_to_node)
        next_node_id = len(base_nodes)
        for tag_raw, coord in zip(all_gmsh_tags, coords_3d, strict=True):
            tag = int(tag_raw)
            if tag not in full_tag_map:
                full_tag_map[tag] = next_node_id
                extra_coords.append(coord)
                next_node_id += 1
        if extra_coords:
            merged_nodes_list.append(np.asarray(extra_coords, dtype=np.float64))
        merged_nodes = np.vstack(merged_nodes_list)

        tet_tags, tet_node_tags = gmsh.model.mesh.getElementsByType(4, far_air_vol)
        if len(tet_tags) == 0:
            raise RuntimeError("swept frustum stack airbox generated zero far-air tetrahedra")
        raw_tets = np.asarray(tet_node_tags, dtype=np.int64).reshape((-1, 4))
        far_air_tets = np.vectorize(full_tag_map.__getitem__, otypes=[np.int32])(raw_tets)
        # Ensure strictly positive tet4 orientation.
        p0 = merged_nodes[far_air_tets[:, 0]]
        p1 = merged_nodes[far_air_tets[:, 1]]
        p2 = merged_nodes[far_air_tets[:, 2]]
        p3 = merged_nodes[far_air_tets[:, 3]]
        dets = np.linalg.det(np.stack((p1 - p0, p2 - p0, p3 - p0), axis=2))
        neg_mask = dets < 0.0
        if np.any(neg_mask):
            far_air_tets[neg_mask, 2], far_air_tets[neg_mask, 3] = (
                far_air_tets[neg_mask, 3].copy(),
                far_air_tets[neg_mask, 2].copy(),
            )

        outer_tris_blocks: list[np.ndarray] = []
        for surf_tag in outer_surfaces:
            f_tags, f_nodes = gmsh.model.mesh.getElementsByType(2, int(surf_tag))
            if len(f_tags) == 0:
                continue
            raw_f = np.asarray(f_nodes, dtype=np.int64).reshape((-1, 3))
            outer_tris_blocks.append(np.vectorize(full_tag_map.__getitem__, otypes=[np.int32])(raw_f))
        if not outer_tris_blocks:
            raise RuntimeError("swept frustum stack airbox generated zero outer boundary triangles")
        outer_boundary_tris = np.vstack(outer_tris_blocks)

        return {
            "nodes": merged_nodes,
            "pyramid_cells": pyramid_cells,
            "transition_tet_cells": transition_tet_cells,
            "far_air_tet_cells": far_air_tets,
            "outer_boundary_tris": outer_boundary_tris,
            "airbox_bounds_min_m": tuple(float(v) for v in air_min),
            "airbox_bounds_max_m": tuple(float(v) for v in air_max),
            "transition_shell_thickness_m": transition_shell_thickness_m,
            "transition_shell_interface_tri3_count": int(len(collar_outer_tris)),
            "gmsh_version": gmsh_version,
            "effective_gmsh_thread_count": int(effective_threads),
        }
    finally:
        gmsh.finalize()
